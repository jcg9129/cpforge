//! Schema-3 active problem and contest listings.
use super::native::{native_bytes, ns};
use super::value::*;
use crate::organisation::{self, Finding};
use crate::organisation_read::{self as read, Contest, Problem, Source};

fn findings(values: &[Finding]) -> Value {
    array(values, |finding| {
        obj([
            ("field", s(finding.field)),
            ("reason", text(&finding.reason)),
        ])
    })
}
pub(super) fn source(value: &Source) -> Value {
    let mut bytes = Vec::new();
    if value.path.is_absolute() {
        bytes = native_bytes(value.path.as_os_str());
    } else {
        for component in value.path.components() {
            if !bytes.is_empty() {
                bytes.push(b'/');
            }
            bytes.extend(native_bytes(component.as_os_str()));
        }
    }
    obj([
        ("path", ns(&bytes)),
        ("kind", s(value.kind)),
        ("field", opt(value.field, s)),
        ("message", text(&value.message)),
    ])
}
fn problem(value: &Problem, contests: &[Contest], active: bool) -> Value {
    let fields = value.fields();
    let identity = value.selected.identity.to_string();
    obj([
        ("problem", s(&identity)),
        ("origin", s("active")),
        (
            "title",
            opt(
                fields
                    .and_then(|fields| fields.get("title"))
                    .and_then(toml_edit::Item::as_str),
                s,
            ),
        ),
        (
            "fetch",
            if active
                && matches!(
                    value.selected.identity,
                    crate::names::ProblemIdentity::Remote(_)
                )
            {
                s(crate::storage::fetch::fetch_state(&value.selected.dir).token())
            } else {
                Value::Null
            },
        ),
        (
            "tags",
            array(
                organisation::tags(fields.and_then(|fields| fields.get("tags")))
                    .unwrap_or_default(),
                s,
            ),
        ),
        (
            "user_status",
            opt(
                fields
                    .and_then(|fields| fields.get("status"))
                    .and_then(toml_edit::Item::as_str)
                    .filter(|status| crate::cli::status_name(status).is_ok()),
                s,
            ),
        ),
        ("effective_status", opt(value.status(), s)),
        ("created_at", opt(read::timestamp(fields, "created_at"), s)),
        ("updated_at", opt(read::timestamp(fields, "updated_at"), s)),
        ("solved_at", opt(read::timestamp(fields, "solved_at"), s)),
        (
            "archived_at",
            opt(read::timestamp(fields, "archived_at"), s),
        ),
        (
            "date_only",
            array(
                ["created_at", "updated_at", "solved_at", "archived_at"]
                    .into_iter()
                    .filter(|name| {
                        fields
                            .and_then(|fields| fields.get(name))
                            .and_then(toml_edit::Item::as_str)
                            .is_some_and(|text| {
                                text.len() == 10 && organisation::timestamp_valid(text)
                            })
                    }),
                s,
            ),
        ),
        (
            "contests",
            array(
                contests
                    .iter()
                    .filter(|contest| contest.members().contains(&identity.as_str())),
                |contest| s(&contest.name),
            ),
        ),
        ("findings", findings(&organisation::findings(fields))),
        ("snapshot", Value::Null),
    ])
}
fn contest(value: &Contest, problems: &[Problem]) -> Value {
    let (counts, unresolved, invalid) = read::counts(value, problems);
    let tags = organisation::tags(value.document.get("tags"));
    let invalid_tags = tags
        .as_ref()
        .err()
        .map(|reason| Finding {
            field: "tags",
            reason: reason.clone(),
        })
        .into_iter()
        .collect::<Vec<_>>();
    obj([
        ("contest", s(&value.name)),
        ("identity", opt(value.identity(), s)),
        ("tags", array(tags.unwrap_or_default(), s)),
        ("members", n(value.members().len() as u32)),
        (
            "counts",
            array(counts, |(status, count)| {
                obj([("status", s(status)), ("count", n(count))])
            }),
        ),
        ("unresolved", n(unresolved)),
        ("invalid", n(invalid)),
        ("findings", findings(&invalid_tags)),
        ("snapshot", Value::Null),
    ])
}

#[derive(Debug, Default)]
pub(crate) struct QueryOutput<'a> {
    pub text: Option<&'a str>,
    pub scores: &'a [i64],
}

pub(crate) fn encode_ls(
    platform: &str,
    contest_mode: bool,
    problems: &[&Problem],
    contests: &[Contest],
    all_problems: &[Problem],
    invalid: &[Source],
    query: QueryOutput<'_>,
) -> Result<Vec<u8>> {
    Ok(encode(&document(
        "ls",
        platform,
        vec![
            ("query", opt(query.text, s)),
            (
                "kind",
                s(if contest_mode { "contests" } else { "problems" }),
            ),
            (
                "problems",
                array(problems.iter().enumerate(), |(index, value)| {
                    with_score(
                        problem(value, contests, true),
                        query.scores.get(index).copied(),
                    )
                }),
            ),
            (
                "contests",
                array(
                    contests.iter().filter(|_| contest_mode).enumerate(),
                    |(index, value)| {
                        with_score(
                            contest(value, all_problems),
                            query.scores.get(index).copied(),
                        )
                    },
                ),
            ),
            ("invalid", array(invalid, source)),
        ],
    )?))
}

pub(crate) fn snapshot(value: &crate::archive::reader::Snapshot) -> Value {
    obj([
        ("id", s(&value.id)),
        ("kind", s(value.kind)),
        (
            "root",
            Value::Verbatim(super::encode_native(value.root.as_os_str())),
        ),
        ("path", s(&value.path)),
        ("complete", b(value.complete)),
    ])
}

pub(crate) fn encode_archived_ls(
    platform: &str,
    contests: bool,
    results: &crate::search::Results,
    query: Option<&str>,
) -> Vec<u8> {
    let rows = || {
        array(&results.snapshots, |summary| {
            let mut row = if let Some(value) = summary.problem() {
                problem(&value, &summary.contests(), false)
            } else {
                let value = &summary.value;
                obj([
                    (
                        "contest",
                        s(value["dir"].as_str().expect("validated directory")),
                    ),
                    ("identity", opt(value["identity"].as_str(), s)),
                    (
                        "tags",
                        array(value["tags"].as_array().expect("validated tags"), |tag| {
                            s(tag.as_str().expect("validated tag"))
                        }),
                    ),
                    (
                        "members",
                        n(value["members"].as_u64().expect("validated count") as u32),
                    ),
                    ("counts", Value::Array(Vec::new())),
                    ("unresolved", n(0)),
                    ("invalid", n(0)),
                    ("findings", Value::Array(Vec::new())),
                    ("snapshot", Value::Null),
                ])
            };
            if let Value::Object(members) = &mut row {
                for (name, value) in members {
                    if *name == "origin" {
                        *value = s("snapshot");
                    }
                    if *name == "snapshot" {
                        *value = snapshot(&summary.snapshot);
                    }
                }
            }
            with_score(row, summary.score)
        })
    };
    encode(&obj([
        ("schema", n(3)),
        ("document", s("ls")),
        ("query", opt(query, s)),
        ("platform", s(platform)),
        (
            "kind",
            s(if contests {
                "archived_contests"
            } else {
                "archived"
            }),
        ),
        (
            "problems",
            if contests {
                Value::Array(Vec::new())
            } else {
                rows()
            },
        ),
        (
            "contests",
            if contests {
                rows()
            } else {
                Value::Array(Vec::new())
            },
        ),
        ("invalid", array(&results.findings, source)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::ProblemIdentity;
    use crate::selection;

    #[test]
    fn placeholder_listing_vector() {
        let root = crate::storage::fetch::placeholder_tests::Directory::new();
        let problem = Problem {
            selected: selection::Problem {
                dir: root.0.clone(),
                identity: ProblemIdentity::parse("cses:1").unwrap(),
            },
            document: "schema=1\n[problem]\nid='cses:1'\ntags=['DP']\ncreated_at='2026-11-24'\n"
                .parse()
                .unwrap(),
        };
        let contest = Contest {
            name: "c".into(),
            document: "schema=1\n[[problem]]\nid='cses:1'\n".parse().unwrap(),
        };
        assert_eq!(
            encode_ls(
                "unix",
                false,
                &[&problem],
                &[contest],
                &[],
                &[],
                QueryOutput::default()
            )
            .unwrap(),
            include_bytes!("fixtures/ls_placeholder.json")
        );
    }

    #[test]
    fn listing_document_vectors() {
        let problem = Problem {
            selected: selection::Problem {
                dir: std::path::PathBuf::new(),
                identity: ProblemIdentity::parse("local:p").unwrap(),
            },
            document:
                "schema = 1\n[problem]\nid = 'local:p'\ntags = ['DP']\ncreated_at = '2026-11-24'\n"
                    .parse()
                    .unwrap(),
        };
        let contest = Contest {
            name: "c".into(),
            document: "schema = 1\ntags = ['rated']\n[[problem]]\nid = 'local:p'\n[[problem]]\nid = 'local:missing'\n".parse().unwrap(),
        };
        assert_eq!(
            encode_ls(
                "unix",
                false,
                &[&problem],
                &[contest],
                &[],
                &[],
                QueryOutput::default()
            )
            .unwrap(),
            include_bytes!("fixtures/ls.json")
        );
        let contest = Contest {
            name: "c".into(),
            document: "schema = 1\ntags = ['rated']\n[[problem]]\nid = 'local:p'\n[[problem]]\nid = 'local:missing'\n".parse().unwrap(),
        };
        assert_eq!(
            encode_ls(
                "unix",
                true,
                &[],
                &[contest],
                &[problem],
                &[],
                QueryOutput::default()
            )
            .unwrap(),
            include_bytes!("fixtures/ls_contests.json")
        );
        let invalid = Problem {
            selected: selection::Problem {
                dir: std::path::PathBuf::new(),
                identity: ProblemIdentity::parse("local:p").unwrap(),
            },
            document: "[problem]\nid = 'local:p'\ntags = ['dp', 'DP']\nstatus = 'Working on it'\n"
                .parse()
                .unwrap(),
        };
        let sources = [
            Source {
                path: std::path::Path::new("problems")
                    .join("broken")
                    .join("problem.toml"),
                kind: "metadata_malformed",
                field: None,
                message: "malformed".into(),
            },
            Source {
                path: std::path::Path::new("problems")
                    .join("p")
                    .join("problem.toml"),
                kind: "invalid_field",
                field: Some("status"),
                message: "invalid status".into(),
            },
        ];
        assert_eq!(
            encode_ls(
                "unix",
                false,
                &[&invalid],
                &[],
                &[],
                &sources,
                QueryOutput::default()
            )
            .unwrap(),
            include_bytes!("fixtures/ls_invalid_fields.json")
        );
    }
    #[test]
    fn archived_listing_document_vectors() {
        use crate::archive::reader::{Snapshot, Summary};
        let sid = "p-20261123T101500123Z-0123456789abcdef";
        let value = crate::archive::manifest::decode_summary(
            include_bytes!("../../archive/fixtures/summary.json"),
            sid,
        )
        .unwrap();
        let mut results = crate::search::Results::default();
        results.snapshots.push(Summary {
            score: None,
            snapshot: Snapshot {
                id: sid.into(),
                kind: "problem",
                root: "/archive".into(),
                path: format!("local/p/{sid}"),
                complete: true,
            },
            value,
        });
        assert_eq!(
            encode_archived_ls("unix", false, &results, None),
            include_bytes!("fixtures/ls_archived.json")
        );
        let summary = &mut results.snapshots[0];
        let sid = sid.replacen("p-", "c-", 1);
        summary.snapshot.id.clone_from(&sid);
        summary.snapshot.kind = "contest";
        summary.snapshot.path = format!("contests/c/{sid}");
        summary.snapshot.complete = false;
        summary.value["snapshot"] = sid.clone().into();
        summary.value["kind"] = "contest".into();
        summary.value["layout_path"] = "contests/c".into();
        summary.value["complete"] = false.into();
        summary.value["identity"] = "local:c".into();
        summary.value["dir"] = "c".into();
        summary.value["tags"] = serde_json::json!(["rated"]);
        summary.value["members"] = 2.into();
        assert_eq!(
            encode_archived_ls("unix", true, &results, None),
            include_bytes!("fixtures/ls_archived_contests.json")
        );
    }
}
