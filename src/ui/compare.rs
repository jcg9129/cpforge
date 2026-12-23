//! Historical comparison. No current workspace files participate in identities.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[path = "compare_specs.rs"]
mod specs;

use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState},
};
use serde_json::Value;

use super::{documents::Result, theme::Theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    Regressed,
    Fixed,
    StillFailing,
    StillPassing,
    Added,
    Removed,
    ChangedTest,
    ChangedConfig,
    NotComparable,
}
impl Class {
    pub fn label(self) -> &'static str {
        match self {
            Self::Regressed => "regressed",
            Self::Fixed => "fixed",
            Self::StillFailing => "still failing",
            Self::StillPassing => "still passing",
            Self::Added => "added",
            Self::Removed => "removed",
            Self::ChangedTest => "changed test",
            Self::ChangedConfig => "changed limits/config",
            Self::NotComparable => "not comparable",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Row {
    pub id: String,
    pub class: Class,
    pub reason: String,
}
#[derive(Debug, Default)]
pub struct Comparison {
    pub problem: String,
    pub older: String,
    pub newer: String,
    pub rows: Vec<Row>,
    pub selected: usize,
}
impl Comparison {
    pub fn summary(&self) -> String {
        let counts = self.rows.iter().fold(BTreeMap::new(), |mut counts, row| {
            *counts.entry(row.class).or_insert(0usize) += 1;
            counts
        });
        counts
            .into_iter()
            .map(|(class, count)| format!("{count} {}", class.label()))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn tests(report: &Value) -> Result<BTreeMap<String, (&Value, bool)>> {
    let mut out = BTreeMap::new();
    for test in report["tests"].as_array().ok_or("missing tests")? {
        let id = test["id"].as_str().ok_or("missing test id")?;
        out.entry(id.to_owned())
            .and_modify(|(_, repeated)| *repeated = true)
            .or_insert((test, false));
    }
    Ok(out)
}
fn test_identity(test: &Value) -> Option<Value> {
    let input = test.get("input_sha256")?.as_str()?;
    let answer = test.get("answer")?.as_str()?;
    let digest = test.get("answer_sha256")?;
    if answer != "absent" && digest.as_str().is_none() {
        return None;
    }
    Some(serde_json::json!([input, answer, digest]))
}

/// Target holds the expanded effective configuration (§4.3). Judge fingerprint
/// covers role bytes, selected overrides and groups (§4.1 / appendix A.3).
/// There is no universal configuration hash in schema 1: an absent target or
/// missing judge evidence cannot be replaced by a guess from today's config.
fn config_identity(report: &Value, test: &Value) -> Option<Value> {
    let target = report.get("target").filter(|v| v.is_object())?;
    let check = target.get("check").filter(|v| v.is_object())?;
    let override_value = test.get("check_override")?;
    let roles = report.get("roles")?.as_array()?;
    let judge = report.get("fingerprints")?.get("judge")?;
    let kind = check.get("kind")?.as_str()?;
    if (kind != "compare"
        || !roles.is_empty()
        || !override_value.is_null()
        || check["scoring"]["kind"] == "groups"
        || check["scoring"]["aggregation"] == "groups")
        && judge.as_str().is_none()
    {
        return None;
    }
    let mut role_ids = Vec::new();
    for role in roles {
        if role["capture"]["check"]["kind"] != "checked" {
            return None;
        }
        let build = role.get("build")?;
        let artifact = if build.is_null() {
            None
        } else {
            Some(build.get("artifact_digest").filter(|v| v.is_object())?)
        };
        role_ids.push(serde_json::json!([
            role.get("role")?,
            role.get("name")?,
            role.get("profile")?,
            role.get("capture")?.get("content_sha256")?.as_str()?,
            artifact
        ]));
    }
    let range = test.get("executions")?;
    let first = range.get("first")?.as_u64()? as usize;
    let count = range.get("count")?.as_u64()? as usize;
    let executions = report.get("executions")?.as_array()?;
    let mut limits = Vec::new();
    for execution in executions.get(first..first.checked_add(count)?)? {
        let summary = execution.get("summary").filter(|v| v.is_object())?;
        limits.push(serde_json::json!([
            execution.get("stage")?,
            execution.get("role")?.get("kind")?,
            summary.get("deadline_us")?,
            summary.get("limits")?
        ]));
    }
    Some(serde_json::json!([
        report.get("platform")?,
        target,
        override_value,
        judge,
        role_ids,
        limits
    ]))
}
fn passed(test: &Value) -> Option<bool> {
    match test["verdict"]["kind"].as_str()? {
        "passed" => Some(true),
        "wrong_answer" | "presentation_error" | "scored" | "wall_deadline" | "cpu_time_limit"
        | "memory_limit" | "output_budget" | "output_rejected" | "signal" | "nonzero_exit"
        | "session_limit" | "idle" => Some(false),
        _ => None,
    }
}

fn verdict_change(a: &Value, b: &Value) -> (Class, &'static str) {
    match (passed(a), passed(b)) {
        (Some(true), Some(false)) => (Class::Regressed, "Passed -> failed"),
        (Some(false), Some(true)) => (Class::Fixed, "Failed -> passed"),
        (Some(false), Some(false)) => (Class::StillFailing, "Failed -> failed"),
        (Some(true), Some(true)) => (Class::StillPassing, "Passed -> passed"),
        _ => (Class::NotComparable, "A verdict is incomplete or undecided"),
    }
}

pub fn compare(runs: &Path, older: &Value, newer: &Value) -> Result<Comparison> {
    let problem = older["problem"]["identity"]
        .as_str()
        .ok_or("missing problem identity")?;
    if newer["problem"]["identity"].as_str() != Some(problem) {
        return Err("Cannot compare jobs from different problems".into());
    }
    let a = tests(older)?;
    let b = tests(newer)?;
    let ids: BTreeSet<_> = a.keys().chain(b.keys()).cloned().collect();
    let mut rows = Vec::new();
    for id in ids {
        let mut specs_differ = false;
        let (class, reason) = match (a.get(&id), b.get(&id)) {
            (None, Some(_)) => (Class::Added, "Only in newer job"),
            (Some(_), None) => (Class::Removed, "Only in older job"),
            (Some((_, true)), Some(_)) | (Some(_), Some((_, true))) => (
                Class::NotComparable,
                "Repeated test id has ambiguous occurrence identity",
            ),
            (Some((a, false)), Some((b, false))) => match (test_identity(a), test_identity(b)) {
                (Some(ai), Some(bi)) if ai != bi => {
                    (Class::ChangedTest, "Frozen input/answer identity differs")
                }
                (Some(_), Some(_)) => {
                    match (config_identity(older, a), config_identity(newer, b)) {
                        (Some(ac), Some(bc)) if ac != bc => (
                            Class::ChangedConfig,
                            "Effective limits, checker or configuration differs",
                        ),
                        // Equal test and configuration identity make the
                        // verdicts comparable; retained invocation differences
                        // only add a note.
                        (Some(_), Some(_)) => {
                            let older_specs = specs::invocations(runs, older, a);
                            specs_differ = older_specs.is_none()
                                || older_specs != specs::invocations(runs, newer, b);
                            verdict_change(a, b)
                        }
                        _ => (
                            Class::NotComparable,
                            "Report lacks effective configuration, checker or limits identity",
                        ),
                    }
                }
                _ => (
                    Class::NotComparable,
                    "Report lacks frozen input/answer identity",
                ),
            },
            (None, None) => continue,
        };
        let reason = if specs_differ && class != Class::NotComparable {
            format!("{reason} (run argv/env may differ)")
        } else {
            reason.into()
        };
        rows.push(Row { id, class, reason });
    }
    rows.sort_by(|a, b| (a.class, &a.id).cmp(&(b.class, &b.id)));
    Ok(Comparison {
        problem: problem.into(),
        older: older["job"]["id"].as_str().unwrap_or("").into(),
        newer: newer["job"]["id"].as_str().unwrap_or("").into(),
        rows,
        selected: 0,
    })
}

pub fn view(
    comparison: &Comparison,
    problems: &[super::documents::Problem],
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    hits: &crate::ui::mouse::Hits,
) {
    hits.add(area, super::mouse::Target::Comparison, None);
    let prefix = " Comparison | ";
    let jobs = format!(
        " | {} -> {} | ",
        super::format::short_id(&comparison.older),
        super::format::short_id(&comparison.newer),
    );
    let summary = super::view::clipped_line(
        Line::from(comparison.summary()),
        0,
        usize::from(area.width / 3),
        theme,
    );
    let problem = super::format::problem_label(
        &comparison.problem,
        problems,
        usize::from(area.width.saturating_sub(2))
            .saturating_sub(prefix.len() + jobs.len() + summary.width() + 1),
        theme,
    );
    let mut title = Line::from(prefix);
    title.spans.extend(problem.spans);
    title.spans.push(Span::raw(jobs));
    title.spans.extend(summary.spans);
    title.spans.push(Span::raw(" "));
    let items: Vec<_> = comparison
        .rows
        .iter()
        .map(|row| {
            ListItem::new(Line::from(vec![
                Span::styled(
                    format!(" {} ", row.class.label()),
                    theme.verdict(if matches!(row.class, Class::Fixed | Class::StillPassing) {
                        "passed"
                    } else {
                        "wrong_answer"
                    }),
                ),
                Span::raw(format!(
                    " {} | {}",
                    super::documents::clean(&row.id),
                    row.reason
                )),
            ]))
        })
        .collect();
    let mut selection = ListState::default().with_selected(Some(comparison.selected));
    frame.render_stateful_widget(
        List::new(items)
            .block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_set(theme.borders()),
            )
            .highlight_style(theme.selection()),
        area,
        &mut selection,
    );
    hits.rows(
        super::mouse::inner(area),
        super::mouse::Target::Comparison,
        selection.offset()..comparison.rows.len(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn compare(older: &Value, newer: &Value) -> Result<Comparison> {
        super::compare(Path::new("missing-retained-specs"), older, newer)
    }
    // These are comparison projections, not schema-1 wire fixtures.
    fn projection(verdict: &str) -> Value {
        json!({"platform":"unix", "problem":{"identity":"local:p"}, "job":{"id":"a"},
            "target":{"kind":"files", "check":{"kind":"compare","scoring":{"kind":"pass_fail"}}, "run_deadline":{"us":"10"}},
            "fingerprints":{"judge":null}, "roles":[], "build":null, "executions":[],
            "tests":[{"id":"a","input_sha256":"input","answer":"present","answer_sha256":"answer","check_override":null,"executions":{"first":0,"count":0},"verdict":{"kind":verdict}}]})
    }
    #[test]
    fn classification_table_and_identity_precedence() {
        for (a, b, class) in [
            ("passed", "wrong_answer", Class::Regressed),
            ("wrong_answer", "passed", Class::Fixed),
            ("wrong_answer", "wrong_answer", Class::StillFailing),
            ("passed", "passed", Class::StillPassing),
            ("not_run", "passed", Class::NotComparable),
        ] {
            assert_eq!(
                compare(&projection(a), &projection(b)).unwrap().rows[0].class,
                class
            );
        }
        let a = projection("passed");
        let mut b = projection("wrong_answer");
        b["tests"][0]["input_sha256"] = json!("changed");
        assert_eq!(compare(&a, &b).unwrap().rows[0].class, Class::ChangedTest);
        b = projection("wrong_answer");
        b["tests"][0]["answer_sha256"] = json!("changed");
        assert_eq!(compare(&a, &b).unwrap().rows[0].class, Class::ChangedTest);
        b = projection("wrong_answer");
        b["target"]["run_deadline"]["us"] = json!("20");
        assert_eq!(compare(&a, &b).unwrap().rows[0].class, Class::ChangedConfig);
        b = projection("passed");
        b["tests"][0]["id"] = json!("b");
        let c = compare(&a, &b).unwrap();
        assert!(c.rows.iter().any(|r| r.class == Class::Added));
        assert!(c.rows.iter().any(|r| r.class == Class::Removed));
        b = projection("passed");
        b["target"] = Value::Null;
        assert_eq!(compare(&a, &b).unwrap().rows[0].class, Class::NotComparable);
        b = projection("passed");
        b["tests"][0]
            .as_object_mut()
            .unwrap()
            .remove("input_sha256");
        assert_eq!(compare(&a, &b).unwrap().rows[0].class, Class::NotComparable);
        b["problem"]["identity"] = json!("local:other");
        assert!(compare(&a, &b).is_err());
    }
    #[test]
    fn installed_limits_checker_identity_and_ambiguous_repeats() {
        let mut a = projection("passed");
        a["executions"] = json!([{"stage":"run", "role":{"kind":"test"}, "spec":{"digest":"same effective spec"}, "summary":{"deadline_us":"10", "limits":[{"kind":"cpu_time", "installed":"2"}]}}]);
        a["tests"][0]["executions"]["count"] = json!(1);
        let mut b = a.clone();
        b["executions"][0]["summary"]["limits"][0]["installed"] = json!("3");
        assert_eq!(compare(&a, &b).unwrap().rows[0].class, Class::ChangedConfig);
        // Spec digests embed job-specific paths and never decide comparability.
        b = a.clone();
        b["executions"][0]["spec"]["digest"] = json!("different effective spec");
        let row = &compare(&a, &b).unwrap().rows[0];
        assert_eq!(row.class, Class::StillPassing);
        assert!(
            row.reason.ends_with("(run argv/env may differ)"),
            "{}",
            row.reason
        );
        assert!(
            compare(&a, &a).unwrap().rows[0]
                .reason
                .contains("may differ")
        );
        b = a.clone();
        b["fingerprints"]["judge"] = json!("changed");
        assert_eq!(compare(&a, &b).unwrap().rows[0].class, Class::ChangedConfig);
        b = a.clone();
        b["target"]["check"]["kind"] = json!("checker");
        assert_eq!(compare(&a, &b).unwrap().rows[0].class, Class::NotComparable);
        b = a.clone();
        let repeated = b["tests"][0].clone();
        b["tests"].as_array_mut().unwrap().push(repeated);
        assert_eq!(compare(&a, &b).unwrap().rows[0].class, Class::NotComparable);
        assert!(compare(&a, &b).unwrap().rows[0].reason.contains("Repeated"));
    }
    #[test]
    fn retained_invocations_ignore_job_paths_but_detect_changes_and_pruning() {
        use crate::report::wire;
        use crate::supervisor as p;
        let root = std::env::current_dir().unwrap().join(format!(
            ".ui-compare-specs-{}",
            crate::build::BuildId::generate().unwrap()
        ));
        std::fs::create_dir(&root).unwrap();
        struct Remove(std::path::PathBuf);
        impl Drop for Remove {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _remove = Remove(root.clone());
        let make = |job: &str, run: &str| {
            let job_dir = root.join(job);
            let run_dir = job_dir.join(run);
            std::fs::create_dir_all(run_dir.join("cwd")).unwrap();
            let policy = p::StreamPolicy {
                sink: p::Sink::Discard,
                budget: 1024,
                on_exceed: p::Exceed::Kill,
                events: false,
            };
            let spec = wire::Spec {
                configuration_origins: Vec::new(),
                stage_input: None,
                output_file: None,
                platform: if cfg!(windows) { "windows" } else { "unix" },
                stage: crate::jobs::engine::Stage::Run,
                program: job_dir.join("inputs").join("src").join("main.py"),
                args: vec![
                    job_dir.join("inputs").join("a.in").into_os_string(),
                    run.into(),
                ],
                cwd: run_dir.join("cwd"),
                env: vec![
                    ("JOB".into(), job.into()),
                    ("RUN_DIR".into(), run_dir.clone().into_os_string()),
                    ("PWD".into(), run_dir.join("cwd").into_os_string()),
                    ("FOO".into(), "same".into()),
                ],
                stdin: wire::SpecStdin::Null,
                stdout: policy.clone(),
                stderr: policy,
                wall_deadline: std::time::Duration::from_secs(1),
                deadline_group: None,
                limits: vec![],
                measure: vec![],
            };
            std::fs::write(run_dir.join("spec.json"), wire::encode_spec(&spec).unwrap()).unwrap();
            let mut report = projection("passed");
            report["job"]["id"] = json!(job);
            report["executions"] = json!([{
                "run":run, "stage":"run", "role":{"kind":"test"},
                "spec":{"path":format!("{run}/spec.json"), "digest":job},
                "summary":{"deadline_us":"10", "limits":[]}
            }]);
            report["tests"][0]["executions"]["count"] = json!(1);
            (report, spec, run_dir.join("spec.json"))
        };
        let (a, mut older_spec, older_path) = make("20260101000000000-0000000000000001", "r00000");
        let (b, spec, path) = make("20260101000000000-0000000000000002", "r00003");
        let check = |note| {
            let comparison = super::compare(&root, &a, &b).unwrap();
            assert_eq!(comparison.rows[0].class, Class::StillPassing);
            assert_eq!(comparison.rows[0].reason.contains("may differ"), note);
        };
        check(false);
        let mut reordered = spec.clone();
        reordered.env.reverse();
        std::fs::write(&path, wire::encode_spec(&reordered).unwrap()).unwrap();
        check(false);
        let mut terminal_spec = spec.clone();
        for name in [
            "OLDPWD",
            "SHLVL",
            "TMUX",
            "KITTY_WINDOW_ID",
            "ITERM_SESSION_ID",
            "WEZTERM_PANE",
            "VSCODE_PID",
            "TERM_PROGRAM",
            "TERM_PROGRAM_VERSION",
        ] {
            older_spec.env.push((name.into(), "older terminal".into()));
            terminal_spec
                .env
                .push((name.into(), "newer terminal".into()));
        }
        std::fs::write(&older_path, wire::encode_spec(&older_spec).unwrap()).unwrap();
        std::fs::write(&path, wire::encode_spec(&terminal_spec).unwrap()).unwrap();
        check(false);
        // Absence on one side is also ignored.
        std::fs::write(&path, wire::encode_spec(&spec).unwrap()).unwrap();
        check(false);
        for field in ["argv", "env", "PWD", "program", "cwd"] {
            let mut changed = spec.clone();
            match field {
                "argv" => changed.args.push("--different".into()),
                "env" | "PWD" => {
                    let name = if field == "env" { "FOO" } else { "PWD" };
                    changed.env.iter_mut().find(|(n, _)| n == name).unwrap().1 = "different".into();
                }
                "program" => changed.program = "different-program".into(),
                "cwd" => changed.cwd = changed.cwd.join("different"),
                _ => unreachable!(),
            }
            std::fs::write(&path, wire::encode_spec(&changed).unwrap()).unwrap();
            check(true);
        }
        // A run id inside user text is not normalised: r00000 vs r00003.
        let (embedded_a, mut spec_a, path_a) = make("20260101000000000-0000000000000003", "r00000");
        let (embedded_b, mut spec_b, path_b) = make("20260101000000000-0000000000000004", "r00003");
        let check_embedded = |note| {
            assert_eq!(
                super::compare(&root, &embedded_a, &embedded_b)
                    .unwrap()
                    .rows[0]
                    .reason
                    .contains("may differ"),
                note
            );
        };
        check_embedded(false);
        spec_a.args.push("--pattern=prefixr00000suffix".into());
        spec_b.args.push("--pattern=prefixr00003suffix".into());
        std::fs::write(&path_a, wire::encode_spec(&spec_a).unwrap()).unwrap();
        std::fs::write(&path_b, wire::encode_spec(&spec_b).unwrap()).unwrap();
        check_embedded(true);
        std::fs::write(&path, b"unreadable spec contents").unwrap();
        check(true);
        std::fs::remove_file(&path).unwrap();
        check(true);
        assert!(
            super::compare(&root, &b, &a).unwrap().rows[0]
                .reason
                .contains("may differ")
        );
        std::fs::create_dir(&path).unwrap();
        check(true);
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
        check(true);
    }

    #[test]
    fn compiled_checker_identity_changes_are_separate() {
        let mut a = projection("passed");
        a["fingerprints"]["judge"] = json!("same declaration");
        a["roles"] = json!([{"role":"checker","name":null,"profile":"simple", "capture":{"check":{"kind":"checked"},"content_sha256":"same source"}, "build":{"artifact_digest":{"kind":"file","sha256":"binary A","bytes":"12"}}}]);
        let mut b = a.clone();
        b["roles"][0]["build"]["artifact_digest"]["sha256"] = json!("binary B");
        assert_eq!(compare(&a, &b).unwrap().rows[0].class, Class::ChangedConfig);
    }
    #[test]
    fn summary_separates_changed_tests_from_regressions() {
        let comparison = Comparison {
            rows: [
                Class::Regressed,
                Class::Regressed,
                Class::Regressed,
                Class::Fixed,
                Class::Fixed,
                Class::ChangedTest,
            ]
            .into_iter()
            .map(|class| Row {
                id: "a".into(),
                class,
                reason: String::new(),
            })
            .collect(),
            ..Comparison::default()
        };
        assert_eq!(comparison.summary(), "3 regressed, 2 fixed, 1 changed test");
    }
    #[test]
    fn renders_at_supported_sizes() {
        for (w, h) in [(80, 24), (100, 30), (160, 48)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            let c = compare(&projection("passed"), &projection("wrong_answer")).unwrap();
            terminal
                .draw(|frame| {
                    view(
                        &c,
                        &[],
                        frame,
                        frame.area(),
                        Theme::new(true),
                        &Default::default(),
                    )
                })
                .unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(text.contains("1 regressed"));
        }
    }
}
