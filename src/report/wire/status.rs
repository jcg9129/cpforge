//! Workspace status schema 3. Native paths use lossless report encoding.
use std::path::{Path, PathBuf};

use super::native::{native_bytes, ns};
use super::value::*;
use crate::storage::facts::FactRecord;

#[derive(Debug)]
pub(crate) struct ProblemStatus {
    pub problem: String,
    pub score: Option<i64>,
    pub tags: Vec<String>,
    pub user_status: Option<String>,
    pub missing: Vec<PathBuf>,
    pub untracked: Vec<PathBuf>,
    pub diagnostics: Vec<String>,
    pub findings: Vec<crate::organisation::Finding>,
    pub fact_state: &'static str,
    pub comparison: &'static str,
    pub judge: &'static str,
    pub fact: Option<FactRecord>,
    pub submit: crate::submit::inspect::Status,
    pub fetch: Option<crate::storage::fetch::FetchState>,
}

/// A problem-relative path as `ns` of its native components joined by `/`
/// on every platform (workspace design §3.2 path convention).
fn problem_path(path: &Path) -> Value {
    let mut bytes = Vec::new();
    for component in path.components() {
        if !bytes.is_empty() {
            bytes.push(b'/');
        }
        bytes.extend(native_bytes(component.as_os_str()));
    }
    ns(&bytes)
}

/// Report §6.1 `status` document. Lists are workspace-sized and not capped:
/// the document is never persisted (like `config_show`).
pub(crate) fn encode_status(
    platform: &str,
    problems: &[ProblemStatus],
    query: Option<&str>,
) -> Result<Vec<u8>> {
    let mut encoded = Vec::with_capacity(problems.len());
    for problem in problems {
        let capture = match &problem.fact {
            Some(fact) => super::schema::capture_check(&fact.capture_check)?,
            None => Value::Null,
        };
        encoded.push(with_score(
            obj([
                ("problem", s(&problem.problem)),
                ("tags", array(&problem.tags, s)),
                ("user_status", opt(problem.user_status.as_ref(), s)),
                (
                    "missing_registered",
                    array(&problem.missing, |p| problem_path(p)),
                ),
                ("untracked", array(&problem.untracked, |p| problem_path(p))),
                (
                    "targets",
                    Value::Array(vec![obj([
                        ("target", ident(crate::storage::facts::SOLUTION_TARGET)?),
                        ("fact_state", token(problem.fact_state)?),
                        ("comparison", token(problem.comparison)?),
                        (
                            "last_verdict",
                            opt(problem.fact.as_ref(), |f| s(f.verdict.wire_token())),
                        ),
                        (
                            "finished_at",
                            opt(problem.fact.as_ref(), |f| s(&f.finished_at)),
                        ),
                        ("capture_check", capture),
                        ("judge", token(problem.judge)?),
                    ])]),
                ),
                ("diagnostics", array(&problem.diagnostics, |m| text(m))),
                (
                    "findings",
                    array(&problem.findings, |finding| {
                        obj([
                            ("field", s(finding.field)),
                            ("reason", text(&finding.reason)),
                        ])
                    }),
                ),
                (
                    "submit",
                    obj([
                        ("state", token(problem.submit.state)?),
                        ("id", opt(problem.submit.id.as_ref(), s)),
                        ("mode", opt(problem.submit.mode.as_ref(), s)),
                        ("tested", opt(problem.submit.tested, b)),
                    ]),
                ),
                (
                    "fetch",
                    opt(problem.fetch.as_ref(), |fetch| {
                        obj([
                            ("record", s(fetch.record)),
                            (
                                "attempted_at",
                                opt(fetch.status.as_ref(), |status| s(&status.attempted_at)),
                            ),
                            (
                                "outcome",
                                opt(fetch.status.as_ref(), |status| s(&status.outcome)),
                            ),
                            (
                                "txn",
                                opt(
                                    fetch.status.as_ref().and_then(|status| status.txn.as_ref()),
                                    s,
                                ),
                            ),
                            (
                                "recovered",
                                opt(fetch.status.as_ref(), |status| b(status.recovered)),
                            ),
                            (
                                "incomplete",
                                opt(fetch.incomplete.as_ref(), |incomplete| s(incomplete.phase)),
                            ),
                            ("state", s(fetch.state.token())),
                        ])
                    }),
                ),
            ]),
            problem.score,
        ));
    }
    Ok(encode(&document(
        "status",
        platform,
        vec![
            ("query", opt(query, s)),
            ("problems", Value::Array(encoded)),
        ],
    )?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::{CaptureCheck, CaptureCheckReason};
    use crate::report::JobVerdict;
    use crate::storage::job::{Epoch, JobId};

    #[test]
    fn placeholder_status_vector() {
        let status = crate::storage::fetch::Status::from_bytes(b"schema=1\nattempted_at='2026-11-23T10:15:00Z'\noutcome='failed'\nrecovered=false\nreason='challenge'\n").unwrap();
        let problem = ProblemStatus {
            score: None,
            problem: "cses:1".into(),
            tags: vec![],
            user_status: None,
            missing: vec![],
            untracked: vec![],
            diagnostics: vec![],
            findings: vec![],
            fact_state: "missing",
            comparison: "unknown",
            judge: "unknown",
            fact: None,
            submit: crate::submit::inspect::Status::none(),
            fetch: Some(crate::storage::fetch::FetchState {
                record: "valid",
                status: Some(status),
                incomplete: None,
                state: crate::storage::fetch::FetchStateToken::NotFetched,
            }),
        };
        assert_eq!(
            encode_status("unix", &[problem], None).unwrap(),
            include_bytes!("fixtures/status_placeholder.json")
        );
    }

    #[test]
    fn status_lists_are_uncapped() {
        let minimal = || ProblemStatus {
            score: None,
            problem: "local:p".into(),
            tags: Vec::new(),
            user_status: None,
            missing: Vec::new(),
            untracked: Vec::new(),
            diagnostics: Vec::new(),
            findings: Vec::new(),
            fact_state: "missing",
            comparison: "unknown",
            judge: "unknown",
            fact: None,
            submit: crate::submit::inspect::Status::none(),
            fetch: None,
        };
        let problems: Vec<_> = (0..10_001)
            .map(|i| ProblemStatus {
                score: None,
                problem: format!("local:p{i}"),
                ..minimal()
            })
            .collect();
        let bytes = encode_status("unix", &problems, None).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["problems"].as_array().unwrap().len(), 10_001);
        assert_eq!(value["problems"][10_000]["problem"], "local:p10000");
        for (i, entry) in value["problems"].as_array().unwrap().iter().enumerate() {
            assert_eq!(entry["problem"], format!("local:p{i}"));
            assert_eq!(entry.as_object().unwrap().len(), 10);
        }
        assert!(value.get("truncated").is_none());
        let paths = |prefix| {
            (0..10_001)
                .map(|i| PathBuf::from(format!("{prefix}{}-{i}", "p".repeat(200))))
                .collect()
        };
        let problem = ProblemStatus {
            missing: paths("missing-"),
            untracked: paths("untracked-"),
            ..minimal()
        };
        let bytes = encode_status("unix", &[problem], None).unwrap();
        assert!(bytes.len() > 80 * 1024);
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        for (key, prefix) in [
            ("missing_registered", "missing-"),
            ("untracked", "untracked-"),
        ] {
            let entries = value["problems"][0][key].as_array().unwrap();
            assert_eq!(entries.len(), 10_001);
            for (i, entry) in entries.iter().enumerate() {
                assert_eq!(entry["utf8"], format!("{prefix}{}-{i}", "p".repeat(200)));
            }
        }
        assert_eq!(value["problems"][0].as_object().unwrap().len(), 10);
    }

    #[test]
    fn canonical_status_document_matches_fixture() {
        let fact = FactRecord {
            epoch: Epoch::parse("0123456789abcdef0123456789abcdef").unwrap(),
            n: 3,
            job: JobId::parse("20261120230104123-0000000000000001").unwrap(),
            finished_at: "2026-11-20T23:01:04.123Z".into(),
            verdict: JobVerdict::Passed,
            source: [0; 32],
            tests: [0; 32],
            judge: None,
            capture_check: CaptureCheck::Unchecked {
                reasons: vec![CaptureCheckReason::ShellStage],
            },
        };
        let bytes = encode_status(
            "unix",
            &[
                ProblemStatus {
                    score: None,
                    problem: "local:A".into(),
                    tags: Vec::new(),
                    user_status: None,
                    missing: Vec::new(),
                    untracked: Vec::new(),
                    findings: Vec::new(),
                    diagnostics: Vec::new(),
                    fact_state: "missing",
                    comparison: "unknown",
                    judge: "unknown",
                    fact: None,
                    submit: crate::submit::inspect::Status::none(),
                    fetch: None,
                },
                ProblemStatus {
                    score: None,
                    problem: "local:B".into(),
                    tags: vec!["dp".into()],
                    user_status: Some("solved".into()),
                    missing: vec![PathBuf::from("main.cpp")],
                    untracked: vec![["notes", "a.txt"].iter().collect()],
                    findings: Vec::new(),
                    diagnostics: vec!["note".into()],
                    fact_state: "valid",
                    comparison: "source_changed",
                    judge: "none",
                    fact: Some(fact),
                    submit: crate::submit::inspect::Status::none(),
                    fetch: None,
                },
            ],
            None,
        )
        .unwrap();
        assert_eq!(bytes, include_bytes!("fixtures/status.json"));
    }
    #[test]
    fn fetch_state_vectors_cover_every_record_outcome_and_incomplete_phase() {
        let expected: serde_json::Value =
            serde_json::from_slice(include_bytes!("fixtures/status_fetch_states.json")).unwrap();
        let rows = [
            ("missing", None, None),
            ("unreadable", None, None),
            ("malformed", None, None),
            ("too_new", None, None),
            ("valid", Some("committed"), None),
            ("valid", Some("unchanged"), None),
            ("valid", Some("conflict"), None),
            ("valid", Some("refused"), None),
            ("valid", Some("failed"), None),
            ("valid", Some("rolled_back"), None),
            ("missing", None, Some("pending")),
            ("missing", None, Some("committed")),
            ("missing", None, Some("finished")),
            ("missing", None, Some("undetermined")),
        ];
        for (index, (record, outcome, phase)) in rows.into_iter().enumerate() {
            let status = outcome.map(|outcome| crate::storage::fetch::Status::from_bytes(format!(
                "schema=1\nattempted_at='2026-11-23T10:15:00Z'\noutcome='{outcome}'\ntxn='20261123101500123-0123456789abcdef'\nrecovered=false\nreason=''\n"
            ).as_bytes()).unwrap());
            let problem = ProblemStatus {
                score: None,
                problem: "cses:1".into(),
                tags: vec![],
                user_status: None,
                missing: vec![],
                untracked: vec![],
                diagnostics: vec![],
                findings: vec![],
                fact_state: "missing",
                comparison: "unknown",
                judge: "unknown",
                fact: None,
                submit: crate::submit::inspect::Status::none(),
                fetch: Some(crate::storage::fetch::FetchState {
                    record,
                    state: crate::storage::fetch::FetchStateToken::Fetched,
                    status,
                    incomplete: phase.map(|phase| crate::storage::fetch::Incomplete {
                        phase,
                        reason: None,
                    }),
                }),
            };
            let bytes = encode_status("unix", &[problem], None).unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
                expected[index]
            );
            if index == 4 {
                assert_eq!(bytes, include_bytes!("fixtures/status_fetch.json"));
            }
            if index == 10 {
                assert_eq!(
                    bytes,
                    include_bytes!("fixtures/status_fetch_incomplete.json")
                );
            }
        }
    }

    #[test]
    fn organisation_document_vectors_match_the_encoders() {
        let document: toml_edit::DocumentMut =
            "[problem]\ntags = ['dp', 'DP']\nstatus = 'Working on it'\n"
                .parse()
                .unwrap();
        let problem = ProblemStatus {
            score: None,
            problem: "local:A".into(),
            tags: vec!["dp".into(), "DP".into()],
            user_status: Some("Working on it".into()),
            missing: Vec::new(),
            untracked: Vec::new(),
            diagnostics: Vec::new(),
            findings: crate::organisation::findings(document.get("problem")),
            fact_state: "missing",
            comparison: "unknown",
            judge: "unknown",
            fact: None,
            submit: crate::submit::inspect::Status::none(),
            fetch: None,
        };
        assert_eq!(
            encode_status("unix", &[problem], None).unwrap(),
            include_bytes!("fixtures/status_invalid_fields.json")
        );
        let vectors: serde_json::Value =
            serde_json::from_slice(include_bytes!("fixtures/notes.json")).unwrap();
        for vector in vectors.as_array().unwrap() {
            let bytes = crate::report::wire::encode_notes(
                "unix",
                "local:p",
                Path::new("/workspace/problems/p/notes.md"),
                vector["state"].as_str().unwrap(),
            )
            .unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
                *vector
            );
        }
    }
}
