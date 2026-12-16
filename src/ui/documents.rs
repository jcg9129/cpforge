//! Small presentation models, read through the report's unique-member parser.
use std::collections::BTreeMap;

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
    if read::read_u32(member(v, "schema")?).map_err(|e| e.to_string())? != 1
        || text(member(v, "document")?)? != kind
        || !matches!(text(member(v, "platform")?)?, "unix" | "windows")
    {
        return Err(format!("expected schema-1 {kind} document"));
    }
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
pub struct Problem {
    pub id: String,
    pub name: String,
    pub site: String,
    pub contests: Vec<String>,
    pub tags: Vec<String>,
    pub workflow: String,
    pub verdict: String,
    pub comparison: String,
    pub finished: String,
}
impl Problem {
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
            let name = nullable_text(member(p, "title")?)?
                .unwrap_or(&id)
                .to_owned();
            let strings = |key| -> Result<Vec<String>> {
                array(member(p, key)?)?
                    .iter()
                    .map(|v| text(v).map(str::to_owned))
                    .collect()
            };
            Ok(Problem {
                site: id.split(':').next().unwrap_or("local").to_owned(),
                id,
                name,
                contests: strings("contests")?,
                tags: strings("tags")?,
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
            if !verdict.is_empty() && crate::report::JobVerdict::try_from(verdict).is_err() {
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
            .find(|m| m["kind"] == "peak_memory")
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
    pub id: String,
    pub group: String,
    pub verdict: String,
    pub reason: String,
    pub diag: String,
    pub message: String,
    pub score: String,
    pub full_score: bool,
    pub display: String,
    pub run: Run,
}
impl Test {
    pub fn failed(&self) -> bool {
        match self.verdict.as_str() {
            "passed" | "unchecked" | "cancelled" | "not_run" | "diagnostic" => false,
            "scored" => !self.full_score,
            _ => true,
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub problem: String,
    pub job: String,
    pub verdict: String,
    pub summary: String,
    pub tests: Vec<Test>,
    pub scores: Vec<String>,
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
            problem: v["problem"]["identity"].as_str().unwrap_or("").into(),
            job: v["job"]["id"].as_str().unwrap_or("").into(),
            verdict: text(&v["result"]["verdict"])?.into(),
            ..Self::default()
        };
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
            let run = t["solution"]
                .as_u64()
                .or_else(|| t["passes"]["run2"].as_u64())
                .or_else(|| t["passes"]["run1"].as_u64())
                .and_then(|n| v["executions"].get(n as usize))
                .map(|e| Run::from_summary(&e["summary"]))
                .unwrap_or_default();
            let message = t["judges"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|j| {
                    format!(
                        "{}: {}",
                        j["role"].as_str().unwrap_or("judge"),
                        summary_head(&j["message"])
                    )
                })
                .collect::<Vec<_>>()
                .join("; ");
            result.tests.push(Test {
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
                full_score: t["score"].as_str().is_some_and(|score| {
                    t["check"]["scale"]
                        .as_str()
                        .is_some_and(|scale| decimal_equal(score, scale))
                }),
                display: if v["target"]["check"]["display"] == "judge_cf"
                    && t["verdict"]["kind"] == "presentation_error"
                {
                    "WA".into()
                } else {
                    label(text(&t["verdict"]["kind"])?).into()
                },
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
        result.tests.sort_by(|a, b| a.group.cmp(&b.group));
        result.summary = format!(
            "{} · {} tests · {}",
            label(&result.verdict),
            result.tests.len(),
            result.job
        );
        Ok(result)
    }
}

fn summary_head(v: &Value) -> String {
    let head = &v["head"];
    if let Some(text) = head["utf8"].as_str() {
        return text.into();
    }
    head["bytes_b64"]
        .as_str()
        .and_then(|s| crate::report::wire::decode_base64(s).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

fn decimal_equal(a: &str, b: &str) -> bool {
    let normalize = |s: &str| {
        let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
        (whole.to_owned(), fraction.trim_end_matches('0').to_owned())
    };
    normalize(a) == normalize(b)
}

pub fn label(verdict: &str) -> &str {
    match verdict {
        "passed" | "succeeded" => "OK",
        "wrong_answer" => "WA",
        "presentation_error" => "PE",
        "output_rejected" => "OUTPUT-REJECTED",
        "diagnostic" => "DIAGNOSTIC",
        "unchecked" => "UNCHECKED",
        "checker_failed" => "CHECKER-FAILED",
        "wall_deadline" | "cpu_time_limit" | "session_limit" => "TLE",
        "output_budget" => "OLE",
        "memory_limit" => "MLE",
        "signal" | "nonzero_exit" => "RE",
        "cancelled" => "CANCELLED",
        "infrastructure" => "INFRA",
        "internal_error" => "INTERNAL",
        "not_run" => "NOT RUN",
        "build_failed" => "CE",
        "scored" => "SCORE",
        "idle" => "IDLE",
        "no_tests" => "NO TESTS",
        "no_iterations" => "NO ITERATIONS",
        "refused" => "REFUSED",
        "" => "—",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_metadata_and_report_models() {
        let problems = listing(include_bytes!("../report/wire/fixtures/ls.json")).unwrap();
        assert_eq!(problems[0].id, "local:p");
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
        assert_eq!(report.tests[0].message, "checker: message");
        assert!(report.tests[0].failed());
        assert_eq!(report.tests[0].run.wall_us, Some(2));
        assert!(report.scores[0].contains("12.5/100"));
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
