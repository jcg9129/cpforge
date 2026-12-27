//! Schema-2 search document, with counters and ordered incompleteness reasons.
use super::value::*;
use crate::search::Results;

pub(crate) fn encode_search(
    platform: &str,
    terms: &[String],
    notes: bool,
    archives: bool,
    result: &Results,
    query: Option<&str>,
) -> Vec<u8> {
    encode(&obj([
        ("schema", n(2)),
        ("document", s("search")),
        ("query", opt(query, s)),
        ("platform", s(platform)),
        ("terms", array(terms, s)),
        ("notes", b(notes)),
        ("archives", b(archives)),
        (
            "hits",
            array(&result.hits, |hit| {
                with_score(
                    obj([
                        ("problem", s(&hit.problem)),
                        ("origin", s(hit.origin)),
                        ("fields", array(&hit.fields, |field| s(*field))),
                        ("notes_lines", array(&hit.notes_lines, |line| n(*line))),
                        ("notes_lines_dropped", n(hit.notes_lines_dropped)),
                        ("notes_truncated", b(hit.notes_truncated)),
                        ("snapshot", opt(hit.snapshot.as_ref(), super::ls::snapshot)),
                    ]),
                    hit.score,
                )
            }),
        ),
        ("findings", array(&result.findings, super::ls::source)),
        ("incomplete", b(result.reasons.iter().any(|set| *set))),
        ("incomplete_reasons", array(result.reasons(), s)),
        ("entries", n(result.entries)),
        ("bytes_read", u(result.bytes_read)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::Hit;

    #[test]
    fn search_document_vectors() {
        let mut result = Results {
            hits: vec![Hit {
                score: None,
                problem: "local:p".into(),
                origin: "active",
                fields: vec!["tags", "notes"],
                notes_lines: vec![1, 3],
                notes_lines_dropped: 0,
                notes_truncated: false,
                snapshot: None,
            }],
            findings: Vec::new(),
            reasons: [false; 5],
            entries: 3,
            bytes_read: 96,
            ..Results::default()
        };
        let terms = vec!["DP".into()];
        assert_eq!(
            encode_search("unix", &terms, true, true, &result, None),
            include_bytes!("fixtures/search.json")
        );
        let mut archived = result.clone();
        archived.hits[0].origin = "snapshot";
        archived.hits[0].snapshot = Some(crate::archive::reader::Snapshot {
            id: "p-20261123T101500123Z-0123456789abcdef".into(),
            kind: "problem",
            root: "/archive".into(),
            path: "local/p/p-20261123T101500123Z-0123456789abcdef".into(),
            complete: true,
        });
        archived.entries = 20;
        archived.bytes_read = 1024;
        assert_eq!(
            encode_search("unix", &terms, true, true, &archived, None),
            include_bytes!("fixtures/search_archived.json")
        );
        result.hits[0].notes_truncated = true;
        result.findings.push(crate::search::source(
            &std::path::Path::new("problems")
                .join("broken")
                .join("problem.toml"),
            "metadata_malformed",
            "not TOML",
        ));
        result.reasons = [true; 5];
        result.entries = 100_000;
        result.bytes_read = 67_108_864;
        assert_eq!(
            encode_search("unix", &terms, true, true, &result, None),
            include_bytes!("fixtures/search_incomplete.json")
        );
    }
}
