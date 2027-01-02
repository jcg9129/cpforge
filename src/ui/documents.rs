//! Small presentation models, read through the report's unique-member parser.
use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::Value;

use crate::report::wire::read;

pub type Result<T> = std::result::Result<T, String>;

pub fn member<'a>(v: &'a Value, key: &str) -> Result<&'a Value> {
    v.get(key).ok_or_else(|| format!("missing {key}"))
}
pub fn text(v: &Value) -> Result<&str> {
    v.as_str().ok_or_else(|| "expected string".into())
}
pub fn array(v: &Value) -> Result<&[Value]> {
    v.as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "expected array".into())
}
pub fn nullable_text(v: &Value) -> Result<Option<&str>> {
    if v.is_null() {
        Ok(None)
    } else {
        text(v).map(Some)
    }
}
pub fn envelope(v: &Value, kind: &str) -> Result<()> {
    if !(read::read_u32(member(v, "schema")?).map_err(|e| e.to_string())? == 1
        || matches!(kind, "job_report" | "fetch" | "status" | "ls" | "search") && v["schema"] == 2
        || matches!(kind, "status" | "ls" | "job_report") && v["schema"] == 3
        || kind == "job_report" && v["schema"] == 4
        || kind == "fetch" && (v["schema"] == 3 || v["schema"] == 4))
        || text(member(v, "document")?)? != kind
        || !matches!(text(member(v, "platform")?)?, "unix" | "windows")
    {
        return Err(format!("unsupported {kind} document"));
    }
    read::validate_fetch_extensions(v).map_err(|e| e.to_string())?;
    read::validate_query_extensions(v).map_err(|e| e.to_string())?;
    Ok(())
}

/// Escape terminal controls even when they come from otherwise valid documents.
pub fn clean(s: &str) -> String {
    s.chars()
        .flat_map(|c| {
            if c.is_control() {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}

#[derive(Clone, Debug, Default)]
pub struct Workspace {
    pub problems: Vec<Problem>,
    pub selection: Option<String>,
}
impl From<Vec<Problem>> for Workspace {
    fn from(problems: Vec<Problem>) -> Self {
        Self {
            problems,
            selection: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Problem {
    pub prepared: bool,
    pub judge: Option<crate::config::judge_limits::Policy>,
    pub id: String,
    pub name: String,
    pub title: Option<String>,
    pub url: Option<String>,
    pub fetch: Option<String>,
    pub site: String,
    pub contests: Vec<String>,
    pub tags: Vec<String>,
    pub workflow: String,
    pub workflow_invalid: bool,
    pub verdict: String,
    pub comparison: String,
    pub finished: String,
    pub created: Option<String>,
    pub updated: Option<String>,
    pub solved: Option<String>,
}
impl Problem {
    pub(crate) fn query_item(&self) -> crate::query::Item {
        let title = self.title.as_deref().unwrap_or("");
        let native = self
            .id
            .split_once(':')
            .map_or(self.id.as_str(), |(_, name)| name);
        let key = crate::names::ProblemIdentity::parse(&self.id)
            .map_or_else(|_| native.to_owned(), |id| id.name().to_string());
        let mut item = crate::query::Item::new(&format!(
            "{key} {} {title} {}",
            self.id,
            self.tags.join(" ")
        ));
        item.title(title);
        item.set("name", [self.id.clone(), key, native.to_owned()]);
        item.set("tag", self.tags.clone());
        item.set("site", [self.site.clone()]);
        item.set("contest", self.contests.clone());
        item.set(
            "status",
            (!self.workflow_invalid).then(|| self.workflow.clone()),
        );
        for (field, value) in [
            ("created", &self.created),
            ("updated", &self.updated),
            ("solved", &self.solved),
        ] {
            item.set(field, value.iter().cloned());
        }
        item
    }

    pub fn edited(&self) -> bool {
        matches!(
            self.comparison.as_str(),
            "source_changed" | "tests_changed" | "source_and_tests_changed"
        )
    }
}

pub fn listing(bytes: &[u8]) -> Result<Vec<Problem>> {
    let v = read::read_json(bytes).map_err(|e| e.to_string())?;
    envelope(&v, "ls")?;
    if text(member(&v, "kind")?)? != "problems" {
        return Err("expected problems listing".into());
    }
    array(member(&v, "problems")?)?
        .iter()
        .map(|p| {
            let id = text(member(p, "problem")?)?.to_owned();
            let title = nullable_text(member(p, "title")?)?.map(str::to_owned);
            let name = title.as_deref().unwrap_or(&id).to_owned();
            let strings = |key| -> Result<Vec<String>> {
                array(member(p, key)?)?
                    .iter()
                    .map(|v| text(v).map(str::to_owned))
                    .collect()
            };
            let date = |field: &str| {
                let value = p[field].as_str()?;
                let date_only = p["date_only"]
                    .as_array()
                    .is_some_and(|fields| fields.iter().any(|name| name.as_str() == Some(field)));
                Some(
                    if date_only {
                        value.get(..10).unwrap_or(value)
                    } else {
                        value
                    }
                    .to_owned(),
                )
            };
            Ok(Problem {
                site: id.split(':').next().unwrap_or("local").to_owned(),
                id,
                name,
                title,
                fetch: p
                    .get("fetch")
                    .filter(|v| !v.is_null())
                    .map(text)
                    .transpose()?
                    .map(str::to_owned),
                created: date("created_at"),
                updated: date("updated_at"),
                solved: date("solved_at"),
                contests: strings("contests")?,
                tags: strings("tags")?,
                workflow_invalid: member(p, "effective_status")?.is_null(),
                workflow: nullable_text(member(p, "effective_status")?)?
                    .unwrap_or("unknown")
                    .into(),
                ..Problem::default()
            })
        })
        .collect()
}

#[derive(Debug)]
pub struct Status {
    pub verdict: String,
    pub comparison: String,
    pub finished: String,
}
pub fn status(bytes: &[u8]) -> Result<BTreeMap<String, Status>> {
    let v = read::read_json(bytes).map_err(|e| e.to_string())?;
    envelope(&v, "status")?;
    let mut out = BTreeMap::new();
    for p in array(member(&v, "problems")?)? {
        let id = text(member(p, "problem")?)?;
        for t in array(member(p, "targets")?)? {
            if text(member(t, "target")?)? != "solution" {
                continue;
            }
            let verdict = nullable_text(member(t, "last_verdict")?)?.unwrap_or("");
            if !verdict.is_empty() && verdict.parse::<crate::report::JobVerdict>().is_err() {
                return Err("unknown status verdict".into());
            }
            let comparison = text(member(t, "comparison")?)?;
            if !matches!(
                comparison,
                "unknown"
                    | "unchanged"
                    | "source_changed"
                    | "tests_changed"
                    | "source_and_tests_changed"
            ) {
                return Err("unknown status comparison".into());
            }
            out.insert(
                id.into(),
                Status {
                    verdict: verdict.into(),
                    comparison: comparison.into(),
                    finished: nullable_text(member(t, "finished_at")?)?
                        .unwrap_or("")
                        .into(),
                },
            );
        }
    }
    Ok(out)
}

#[derive(Clone, Debug, Default)]
pub struct Run {
    pub class: String,
    pub wall_us: Option<u64>,
    pub limit_us: Option<u64>,
    pub memory: String,
    pub memory_limit: Option<u64>,
    pub exit: String,
}
impl Run {
    // Called only after the complete report/event RunSummary schema was checked.
    pub fn from_summary(v: &Value) -> Self {
        let micros = |v: &Value| read::read_u64(v).ok();
        let memory = v["measurements"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|m| {
                matches!(
                    m["kind"].as_str(),
                    Some("peak_memory" | "peak_rss" | "peak_working_set" | "peak_job_commit")
                ) && !m["value"].is_null()
            })
            .map(|m| {
                format!(
                    "{} bytes ({}, {})",
                    m["value"].as_str().unwrap_or("unavailable"),
                    m["scope"].as_str().unwrap_or("unknown scope"),
                    m["completeness"].as_str().unwrap_or("unknown completeness")
                )
            })
            .unwrap_or_else(|| "unavailable".into());
        Self {
            class: v["class"]["kind"].as_str().unwrap_or("unknown").into(),
            wall_us: micros(&v["timing"]["wall_us"]),
            limit_us: micros(&v["deadline_us"]),
            memory,
            memory_limit: v["limits"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|limit| {
                    matches!(
                        limit["kind"].as_str(),
                        Some("cgroup_memory" | "sampled_memory" | "address_space")
                    )
                })
                .and_then(|limit| read::read_u64(&limit["installed"]).ok()),
            exit: v["execution"]["status"].to_string(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Test {
    pub over_judge: Vec<crate::judge_limits::OverJudge>,
    pub position: Option<String>,
    pub session: Option<Box<super::transcript::Session>>,
    pub id: String,
    pub group: String,
    pub verdict: String,
    pub reason: String,
    pub diag: String,
    pub message: String,
    pub score: String,
    pub display: String,
    pub run: Run,
    pub stdout: Option<PathBuf>,
    pub stderr: Option<PathBuf>,
    pub first_difference: Value,
    pub rerunnable: bool,
}
impl Test {
    pub fn failed(&self) -> bool {
        self.verdict != "passed"
    }
}
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub judge: Option<crate::config::judge_limits::Policy>,
    pub deadline_source: String,
    pub playback: Option<Box<super::transcript::Playback>>,
    pub problem: String,
    pub job: String,
    pub verdict: String,
    pub summary: String,
    pub tests: Vec<Test>,
    pub scores: Vec<String>,
    pub elapsed_us: u64,
}
impl Report {
    pub fn parse(v: &Value) -> Result<Self> {
        envelope(v, "job_report")?;
        let outcome = text(member(v, "outcome")?)?;
        if outcome == "refused" {
            let refusal = member(v, "refusal")?;
            let message = text(member(member(refusal, "error")?, "message")?)?;
            return Ok(Self {
                verdict: "refused".into(),
                summary: format!("Refused: {message}"),
                ..Self::default()
            });
        }
        let size = serde_json::to_vec(v).map_err(|e| e.to_string())?.len();
        read::validate_job_source(v, size).map_err(|e| e.to_string())?;
        let mut result = Self {
            judge: serde_json::from_value(v["target"]["judge_limits"].clone()).ok(),
            deadline_source: v["target"]["run_deadline"]["source"]
                .as_str()
                .unwrap_or("default")
                .into(),
            playback: super::transcript::Playback::parse(v),
            problem: v["problem"]["identity"].as_str().unwrap_or("").into(),
            job: v["job"]["id"].as_str().unwrap_or("").into(),
            verdict: text(&v["result"]["verdict"])?.into(),
            elapsed_us: read::read_u64(&v["timing"]["duration_us"]).unwrap_or(0),
            ..Self::default()
        };
        if let Some(policy) = &result.judge {
            result.scores.extend(crate::judge_limits::notices(policy));
        }
        let groups = v["result"]["score"]["groups"].as_array();
        for (index, t) in array(&v["tests"])?.iter().enumerate() {
            let group = groups
                .and_then(|groups| {
                    groups.iter().find(|g| {
                        g["tests"].as_array().is_some_and(|tests| {
                            tests.iter().any(|n| n.as_u64() == Some(index as u64))
                        })
                    })
                })
                .and_then(|g| g["name"].as_str())
                .unwrap_or("Tests");
            let execution = t["solution"]
                .as_u64()
                .or_else(|| t["passes"]["run2"].as_u64())
                .or_else(|| t["passes"]["run1"].as_u64())
                .and_then(|n| v["executions"].get(n as usize));
            let run = execution
                .map(|e| Run::from_summary(&e["summary"]))
                .unwrap_or_default();
            let message = t["judges"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|j| {
                    format!(
                        "{}: {}\nstderr: {}",
                        j["role"].as_str().unwrap_or("judge"),
                        summary_head(&j["message"]),
                        summary_head(&j["stderr"])
                    )
                })
                .collect::<Vec<_>>()
                .join("; ");
            let position = v["sessions"].as_array().and_then(|sessions| {
                sessions.iter().find_map(|session| {
                    let members = session["tests"].as_array()?;
                    let position = members.iter().position(|id| id == &t["id"])?;
                    Some(format!("{}/{}", position + 1, members.len()))
                })
            });
            result.tests.push(Test {
                over_judge: serde_json::from_value(t["over_judge"].clone()).unwrap_or_default(),
                position,
                session: super::transcript::Session::from_report(t, &run, v),
                id: text(&t["id"])?.into(),
                group: group.into(),
                verdict: text(&t["verdict"]["kind"])?.into(),
                reason: t["verdict"]["reason"]
                    .as_str()
                    .or(t["check"]["reason"].as_str())
                    .unwrap_or_else(|| t["verdict"]["kind"].as_str().unwrap_or("unknown"))
                    .into(),
                diag: if t["check"]["diag"].is_null() {
                    "none".into()
                } else {
                    t["check"]["diag"].to_string()
                },
                message,
                score: t["score"].as_str().unwrap_or("").into(),
                display: if v["target"]["check"]["display"] == "judge_cf"
                    && t["verdict"]["kind"] == "presentation_error"
                {
                    "WA".into()
                } else {
                    label(text(&t["verdict"]["kind"])?).into()
                },
                stdout: execution
                    .and_then(|e| e["summary"]["stdout"]["file"].as_str())
                    .map(PathBuf::from),
                stderr: execution
                    .and_then(|e| e["summary"]["stderr"]["file"].as_str())
                    .map(PathBuf::from),
                first_difference: t["check"]["diag"].clone(),
                rerunnable: failed_session(&t["session"]),
                run,
            });
        }
        if let Some(score) = v["result"].get("score").filter(|s| !s.is_null()) {
            result.scores.push(format!(
                "Score: {}/{} ({})",
                score["value"].as_str().unwrap_or("incomplete"),
                score["max"].as_str().unwrap_or("?"),
                score["aggregation"].as_str().unwrap_or("?")
            ));
            if let Some(groups) = groups {
                for g in groups {
                    result.scores.push(format!(
                        "{}: {}/{}",
                        g["name"].as_str().unwrap_or("group"),
                        g["value"].as_str().unwrap_or("incomplete"),
                        g["points"]
                            .as_u64()
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| "?".into())
                    ));
                }
            }
        }
        if let Ok(debug) = serde_json::from_value::<crate::report::debug::DebugReport>(
            v["target"]["debug"].clone(),
        ) {
            for test in &mut result.tests {
                if let Some(raw) = v["tests"]
                    .as_array()
                    .and_then(|tests| tests.iter().find(|t| t["id"] == test.id))
                {
                    let indices = [
                        raw["solution"].as_u64(),
                        raw["passes"]["run1"].as_u64(),
                        raw["passes"]["run2"].as_u64(),
                    ];
                    if let Some(finding) = debug.findings.iter().find(|f| {
                        f.execution
                            .is_some_and(|index| indices.contains(&Some(u64::from(index))))
                    }) {
                        test.reason = finding.human();
                        test.message = finding.human();
                    } else if test.verdict == "wall_deadline" && debug.safety_deadline {
                        test.reason = "debug safety deadline".into();
                    }
                }
            }
        }
        result.tests.sort_by(|a, b| a.group.cmp(&b.group));
        result.summary = format!(
            "{} | {} tests | {}",
            label(&result.verdict),
            result.tests.len(),
            result.job
        );
        if let Some(playback) = &result.playback {
            result.summary = format!(
                "{} | {} | {}",
                label(&result.verdict),
                playback.summary,
                result.job
            );
        }
        if !v["target"]["debug"].is_null() {
            result.summary.push_str(" [debug]");
            if v["command"] == "stress" || result.tests.is_empty() {
                if let Ok(debug) = serde_json::from_value::<crate::report::debug::DebugReport>(
                    v["target"]["debug"].clone(),
                ) {
                    if let Some(finding) = debug.findings.first() {
                        result.summary.push_str(&format!(" | {}", finding.human()));
                    }
                }
            }
        }
        Ok(result)
    }
}

pub(super) fn failed_session(session: &Value) -> bool {
    match session["verdict"]["kind"].as_str() {
        None | Some("passed" | "cancelled" | "infrastructure" | "internal_policy_error") => false,
        Some("scored") => session["verdict"]["raw"]
            .as_str()
            .zip(session["verdict"]["scale"].as_str())
            .is_some_and(|(raw, scale)| !decimal_equal(raw, scale)),
        Some(_) => true,
    }
}

pub fn summary_head(v: &Value) -> String {
    let head = &v["head"];
    let bytes = if let Some(text) = head["utf8"].as_str() {
        text.as_bytes().to_vec()
    } else {
        head["bytes_b64"]
            .as_str()
            .and_then(|s| crate::report::wire::decode_base64(s).ok())
            .unwrap_or_default()
    };
    let mut result = bytes
        .split(|b| *b == b'\n')
        .map(|line| super::details::escape(line, false))
        .collect::<Vec<_>>()
        .join("\n");
    let more = read::read_u64(&v["len"])
        .unwrap_or(0)
        .saturating_sub(bytes.len() as u64);
    if more > 0 {
        result.push_str(&format!("\n... {} more", crate::human::size(more)));
    }
    crate::human::judge_message(&result)
}

/// A truncated summary is displayable, but must never open an incomplete URL.
pub fn submission_url(value: &Value) -> Result<Option<String>> {
    if value.is_null() || value["truncated"] == true {
        return Ok(None);
    }
    if value["truncated"] != false {
        return Err("invalid submit URL summary".into());
    }
    let head = serde_json::to_vec(member(value, "head")?).map_err(|e| e.to_string())?;
    let url = crate::report::wire::decode_native(&head).map_err(|e| e.to_string())?;
    Ok(url.into_string().ok())
}

/// Source-copy results and refusals use distinct schema-1 documents.
#[derive(Debug, Default)]
pub struct Submission {
    pub text: String,
    pub url: Option<String>,
}
impl From<String> for Submission {
    fn from(text: String) -> Self {
        Self { text, url: None }
    }
}
impl From<&str> for Submission {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}
impl std::ops::Deref for Submission {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}
pub fn submission(bytes: &[u8]) -> Result<Submission> {
    let v = read::read_json(bytes).map_err(|e| e.to_string())?;
    if v["document"] == "error" {
        envelope(&v, "error")?;
        return Ok(format!(
            "Refused: {}",
            text(member(member(&v, "error")?, "message")?)?
        )
        .into());
    }
    if v["outcome"] == "refused" {
        envelope(&v, "job_report")?;
        return Ok(format!("Refused: {}", text(&v["refusal"]["error"]["message"])?).into());
    }
    envelope(&v, "submit")?;
    let s = member(&v, "submission")?;
    if text(member(s, "mode")?)? != "source_copy" {
        return Err("expected source-copy submission".into());
    }
    let mut lines = vec![format!("Version: {}", text(member(s, "id")?)?)];
    for file in array(member(s, "files")?)? {
        lines.push(format!(
            "{} ({})",
            summary_head(member(file, "path")?),
            crate::human::memory_limit(read::read_u64(member(file, "bytes")?).ok())
        ));
    }
    let clipboard = member(s, "clipboard")?;
    if let Some(line) = crate::human::clipboard(
        text(member(clipboard, "kind")?)?,
        clipboard["reason"].as_str(),
        clipboard["message"].as_str(),
    ) {
        lines.push(line);
    }
    let summary = member(s, "submit_url")?;
    let url = submission_url(summary)?;
    if !summary.is_null() {
        lines.push(summary_head(summary));
    }
    Ok(Submission {
        text: lines.join("\n"),
        url,
    })
}

pub fn solution_source(bytes: &[u8]) -> Result<PathBuf> {
    let v = read::read_json(bytes).map_err(|e| e.to_string())?;
    envelope(&v, "config_show")?;
    let target = &v["config"]["target"];
    let source = target["solution_files"]
        .as_array()
        .and_then(|files| files.first())
        .or_else(|| target["sources"].as_array().and_then(|files| files.first()))
        .ok_or("No configured solution source")?;
    if let Some(path) = source.as_str() {
        return Ok(PathBuf::from(path));
    }
    let bytes = serde_json::to_vec(source).map_err(|e| e.to_string())?;
    crate::report::wire::decode_native(&bytes)
        .map(PathBuf::from)
        .map_err(|e| e.to_string())
}

fn decimal_equal(a: &str, b: &str) -> bool {
    let normalize = |s: &str| {
        let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
        (whole.to_owned(), fraction.trim_end_matches('0').to_owned())
    };
    normalize(a) == normalize(b)
}

pub use crate::human::verdict as label;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_listing_retains_fetch_marker() {
        let problems = listing(include_bytes!(
            "../report/wire/fixtures/ls_placeholder.json"
        ))
        .unwrap();
        assert_eq!(problems[0].fetch.as_deref(), Some("not_fetched"));
    }

    #[test]
    fn failed_selection_includes_every_nonpassed_verdict() {
        let value =
            read::read_json(include_bytes!("../report/wire/fixtures/passing.json")).unwrap();
        let mut test = Report::parse(&value).unwrap().tests.remove(0);
        assert!(!test.failed());
        for verdict in [
            "unchecked",
            "not_run",
            "cancelled",
            "diagnostic",
            "scored",
            "wrong_answer",
            "infrastructure",
        ] {
            test.verdict = verdict.into();
            assert!(test.failed(), "{verdict}");
        }
    }

    #[test]
    fn source_copy_success_and_both_refusal_documents() {
        let summary =
            submission(include_bytes!("../../tests/fixtures/submit/submit.json")).unwrap();
        assert!(summary.contains("v-20261124T153012345Z-1a2b3c4d"));
        assert!(summary.contains("main.cpp (7 bytes)"));
        assert!(!summary.contains("Clipboard:"));
        for bytes in [
            include_bytes!("../report/wire/fixtures/error.json").as_slice(),
            include_bytes!("../report/wire/fixtures/refusal.json").as_slice(),
        ] {
            assert!(submission(bytes).unwrap().starts_with("Refused: "));
        }
        let mut value =
            read::read_json(include_bytes!("../../tests/fixtures/submit/submit.json")).unwrap();
        value["submission"]["clipboard"] =
            serde_json::json!({"kind":"failed", "reason":"exit", "message":"Exited { code: 1 }"});
        let summary = submission(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(summary.contains("Clipboard: copy failed (tool exited with code 1)"));
        for forbidden in ["not_requested", "Exited {", "Some(", "None"] {
            assert!(!summary.contains(forbidden));
        }
        assert!(submission(b"{}").is_err());
    }

    #[test]
    fn editor_source_uses_configured_solution_files_and_native_paths() {
        let value = serde_json::json!({"schema":1,"document":"config_show","platform":"unix", "config":{"target":{"sources":[{"utf8":"grader.py"}],"solution_files":[{"utf8":"src/solve.py"}]}}});
        assert_eq!(
            solution_source(&serde_json::to_vec(&value).unwrap()).unwrap(),
            PathBuf::from("src").join("solve.py")
        );
        let mut value = value;
        value["config"]["target"]
            .as_object_mut()
            .unwrap()
            .remove("solution_files");
        assert_eq!(
            solution_source(&serde_json::to_vec(&value).unwrap()).unwrap(),
            PathBuf::from("grader.py")
        );
        value["config"]["target"]["sources"] = serde_json::json!([]);
        assert!(solution_source(&serde_json::to_vec(&value).unwrap()).is_err());
    }

    #[test]
    fn interactive_rerun_eligibility_uses_session_verdict_and_raw_score() {
        let sessions = read::read_json(include_bytes!(
            "../report/wire/fixtures/session_vectors.json"
        ))
        .unwrap();
        let mut eligible = 0;
        for session in sessions.as_array().unwrap() {
            if failed_session(session) {
                eligible += 1;
            }
            if matches!(
                session["verdict"]["kind"].as_str(),
                Some("passed" | "cancelled" | "infrastructure" | "internal_policy_error")
            ) {
                assert!(!failed_session(session));
            }
        }
        assert!(eligible > 0);
        assert!(!failed_session(&serde_json::Value::Null));
        // These are presentation inputs to the predicate, not job records.
        assert!(!failed_session(
            &serde_json::json!({"verdict":{"kind":"scored", "raw":"100.0", "scale":"100", "role":"interactor"}})
        ));
        assert!(failed_session(
            &serde_json::json!({"verdict":{"kind":"scored", "raw":"12.5", "scale":"100", "role":"interactor"}})
        ));
    }

    #[test]
    fn fixture_metadata_and_report_models() {
        let problems = listing(include_bytes!("../report/wire/fixtures/ls.json")).unwrap();
        assert_eq!(problems[0].id, "local:p");
        assert!(problems[0].title.is_none());
        let mut titled =
            read::read_json(include_bytes!("../report/wire/fixtures/ls.json")).unwrap();
        titled["problems"][0]["title"] = serde_json::json!("local:p");
        let titled = listing(&serde_json::to_vec(&titled).unwrap()).unwrap();
        assert_eq!(titled[0].title.as_deref(), Some("local:p"));
        assert_eq!(problems[0].contests, ["c"]);
        let statuses = status(include_bytes!("../report/wire/fixtures/status.json")).unwrap();
        assert_eq!(statuses["local:B"].verdict, "passed");
        assert_eq!(statuses["local:B"].comparison, "source_changed");
        let mut problem = problems[0].clone();
        problem.comparison = "source_and_tests_changed".into();
        assert!(problem.edited());
        let value = read::read_json(include_bytes!(
            "../report/wire/fixtures/batch_scored_report.json"
        ))
        .unwrap();
        let report = Report::parse(&value).unwrap();
        assert_eq!(report.tests[0].display, "SCORE");
        assert_eq!(
            report.tests[0].message,
            "checker: message\nstderr: diagnostic"
        );
        assert!(report.tests[0].failed());
        assert_eq!(report.tests[0].run.wall_us, Some(2));
        assert!(report.scores[0].contains("12.5/100"));
    }

    #[test]
    fn query_listing_retains_date_only_days_and_accepts_prior_schemas() {
        let bytes = include_bytes!("../report/wire/fixtures/ls.json");
        let problem = listing(bytes).unwrap().remove(0);
        let query = crate::query::Query::problems("created:2026-11-24").unwrap();
        let zone = jiff::tz::TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        assert_eq!(query.score(&problem.query_item(), &zone), Some(0));
        assert_eq!(
            crate::query::Query::problems("title:local")
                .unwrap()
                .score(&problem.query_item(), &zone),
            None
        );
        let mut document = read::read_json(bytes).unwrap();
        for schema in [1, 2, 3] {
            document["schema"] = schema.into();
            if schema == 1 {
                document["problems"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("fetch");
            } else {
                document["problems"][0]["fetch"] = serde_json::Value::Null;
            }
            assert!(listing(&serde_json::to_vec(&document).unwrap()).is_ok());
        }
        document["query"] = 1.into();
        assert!(listing(&serde_json::to_vec(&document).unwrap()).is_err());
        document["query"] = serde_json::Value::Null;
        document["problems"][0]["score"] = (-1).into();
        assert!(listing(&serde_json::to_vec(&document).unwrap()).is_err());
    }

    #[test]
    fn metadata_requires_used_members_and_rejects_duplicate_members_and_wrong_types() {
        for bytes in [
            br#"{"schema":1,"schema":1,"document":"ls","platform":"unix","kind":"problems","problems":[]}"#.as_slice(),
            br#"{"schema":4294967296,"document":"ls","platform":"unix","kind":"problems","problems":[]}"#.as_slice(),
            br#"{"schema":1,"document":"ls","platform":"unix","kind":"problems","problems":[{"problem":7}]}"#.as_slice(),
            br#"{"schema":1,"document":"ls","platform":"unix","kind":"problems"}"#.as_slice(),
        ] { assert!(listing(bytes).is_err()); }
        let mut v = read::read_json(include_bytes!("../report/wire/fixtures/ls.json")).unwrap();
        v["future"] = serde_json::json!({"ignored":true});
        assert_eq!(listing(&serde_json::to_vec(&v).unwrap()).unwrap().len(), 1);
        v["problems"][0]["tags"] = serde_json::json!([1]);
        assert!(listing(&serde_json::to_vec(&v).unwrap()).is_err());
        let mut v = read::read_json(include_bytes!("../report/wire/fixtures/status.json")).unwrap();
        v["problems"][0]["targets"][0]["comparison"] = serde_json::json!(null);
        assert!(status(&serde_json::to_vec(&v).unwrap()).is_err());
    }

    #[test]
    fn summary_bytes_and_terminal_controls_are_displayed_safely() {
        let v = serde_json::json!({"head":{"bytes_b64":"YQpi"}});
        assert_eq!(summary_head(&v), "a\nb");
        let mut truncated = v.clone();
        truncated["len"] = "3279".into();
        assert_eq!(summary_head(&truncated), "a\nb\n... 3.2 KiB more");
        assert_eq!(clean("a\x1b[31m\nb"), "a\\u{1b}[31m\\nb");
        assert!(decimal_equal("100.000", "100"));
        assert!(!decimal_equal("12.5", "100"));
    }

    #[test]
    fn two_pass_report_uses_the_recorded_second_solution_run() {
        let v = read::read_json(include_bytes!(
            "../report/wire/fixtures/run_twice_reports.json"
        ))
        .unwrap();
        let report = Report::parse(&v[0]).unwrap();
        assert!(report.tests[0].run.wall_us.is_some());
        assert_eq!(report.tests[0].display, "OK");
    }
}
