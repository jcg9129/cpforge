//! Contest listings use the command's download path, without the problem URL resolver.
use crate::{
    contests::ContestEntry, http::dispatcher::Dispatcher, sites::contest_list,
    supervisor::CancelToken,
};
use toml_edit::{DocumentMut, Item, TableLike};

fn keys(table: &dyn TableLike, allowed: &[&str]) {
    for (key, _) in table.iter() {
        assert!(
            allowed.contains(&key),
            "unknown contest_list expectation key"
        );
    }
}

pub(super) async fn run(document: &DocumentMut, dispatcher: &mut Dispatcher, cancel: &CancelToken) {
    let site = document["input"].as_str().unwrap();
    assert_eq!(site, document["adapter"].as_str().unwrap());
    let flag = |name| {
        document
            .get(name)
            .map(|value| value.as_bool().unwrap())
            .unwrap_or(false)
    };
    assert!(document.get("gym").is_none() || site == "codeforces");
    assert!(document.get("archive").is_none() || site == "atcoder");
    // Both sources map phases from response fields/table sections. Neither reads
    // the clock, so no time-dependent phase mapping needs an injected clock.
    let now = document["now"].as_str().unwrap();
    assert!(crate::contests::utc_timestamp(now), "invalid fixture now");
    let source = contest_list::source(site, flag("gym")).expect("contest list source");
    let expected = &document["expect"];
    let table = expected.as_table_like().unwrap();
    let failure = expected.get("failure").or_else(|| expected.get("error"));
    if failure.is_some() {
        keys(table, &["failure", "error", "reason"]);
        assert!(expected.get("failure").is_none() || expected.get("error").is_none());
    }
    let entries = contest_list::download(
        source.as_ref(),
        dispatcher,
        flag("archive").then_some(1),
        cancel,
    )
    .await;
    if let Some(class) = failure {
        let error = entries.unwrap_err();
        assert_eq!(error.failure.class, class.as_str().unwrap());
        if let Some(reason) = expected.get("reason") {
            assert_eq!(error.failure.reason, reason.as_str().unwrap());
        }
    } else {
        check(expected, &entries.unwrap());
    }
}

fn count(expected: &Item, got: usize) {
    assert_eq!(expected.as_integer().unwrap(), i64::try_from(got).unwrap());
}

fn check(expected: &Item, entries: &[ContestEntry]) {
    keys(
        expected.as_table_like().unwrap(),
        &["count", "phases", "fetchable", "entries"],
    );
    if let Some(value) = expected.get("count") {
        count(value, entries.len());
    }
    if let Some(value) = expected.get("fetchable") {
        count(
            value,
            entries.iter().filter(|entry| entry.fetchable).count(),
        );
    }
    if let Some(phases) = expected.get("phases") {
        let phases = phases.as_table_like().unwrap();
        keys(phases, &["running", "upcoming", "ended"]);
        for (phase, value) in phases.iter() {
            count(
                value,
                entries
                    .iter()
                    .filter(|entry| entry.phase.token() == phase)
                    .count(),
            );
        }
    }
    if let Some(rows) = expected.get("entries") {
        for row in rows.as_array().unwrap() {
            let row = row.as_inline_table().unwrap();
            keys(
                row,
                &[
                    "identity",
                    "title",
                    "phase",
                    "start",
                    "duration_seconds",
                    "fetchable",
                    "url",
                ],
            );
            let identity = row["identity"].as_str().unwrap();
            let entry = entries
                .iter()
                .find(|entry| entry.identity == identity)
                .expect("expected contest identity missing");
            for (key, value) in row.iter() {
                match key {
                    "identity" => assert_eq!(entry.identity, value.as_str().unwrap()),
                    "title" => assert_eq!(entry.title, value.as_str().unwrap()),
                    "phase" => assert_eq!(entry.phase.token(), value.as_str().unwrap()),
                    "start" => assert_eq!(entry.start.as_deref(), Some(value.as_str().unwrap())),
                    "duration_seconds" => {
                        assert_eq!(entry.duration_seconds, Some(value.as_integer().unwrap()));
                    }
                    "fetchable" => assert_eq!(entry.fetchable, value.as_bool().unwrap()),
                    "url" => assert_eq!(entry.url, value.as_str().unwrap()),
                    _ => unreachable!(),
                }
            }
        }
    }
}

#[test]
fn expectations_check_counts_fields_and_identity_membership() {
    let entries = contest_list::source("codeforces", false)
        .unwrap()
        .parse(
            include_bytes!("../contest_list/fixtures/codeforces.json"),
            false,
        )
        .unwrap();
    let valid: DocumentMut = r#"
expect = { count = 6, fetchable = 6, phases = { running = 3, upcoming = 2, ended = 1 }, entries = [
  { identity = "codeforces:105", phase = "ended" },
  { identity = "codeforces:101", title = "Future Round", phase = "upcoming", duration_seconds = 7200, fetchable = true, url = "https://codeforces.com/contest/101" },
] }
"#
    .parse()
    .unwrap();
    check(&valid["expect"], &entries);
    // Omitted phase keys and entry fields impose no assertion.
    let partial: DocumentMut = r#"expect = { phases = { ended = 1 } }"#.parse().unwrap();
    check(&partial["expect"], &entries);
    assert!(entries[5].start.is_none());
    for expectation in [
        "count = 5",
        "fetchable = 5",
        "phases = { running = 2 }",
        "phases = { upcoming = 1 }",
        "phases = { ended = 0 }",
        "unknown = 0",
        "phases = { unknown = 0 }",
        r#"entries = [{ identity = "codeforces:999" }]"#,
        r#"entries = [{ identity = "codeforces:101", unknown = 0 }]"#,
        r#"entries = [{ identity = "codeforces:101", title = "wrong" }]"#,
        r#"entries = [{ identity = "codeforces:101", phase = "ended" }]"#,
        r#"entries = [{ identity = "codeforces:101", start = "2026-12-28T00:00:00Z" }]"#,
        r#"entries = [{ identity = "codeforces:106", start = "2026-12-28T00:00:00Z" }]"#,
        r#"entries = [{ identity = "codeforces:101", duration_seconds = 0 }]"#,
        r#"entries = [{ identity = "codeforces:101", fetchable = false }]"#,
        r#"entries = [{ identity = "codeforces:101", url = "https://codeforces.com/contest/102" }]"#,
    ] {
        let document: DocumentMut = format!("expect = {{ {expectation} }}").parse().unwrap();
        assert!(
            std::panic::catch_unwind(|| check(&document["expect"], &entries)).is_err(),
            "incorrect expectation passed: {expectation}"
        );
    }
}
