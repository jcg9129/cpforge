use super::*;
use crate::{
    fetch::{ProblemOutcome, SelectionOutcome},
    http::{
        Failure,
        dispatcher::Dispatcher,
        permit::{PermitStore, Timing},
    },
    sites::Availability,
};
use std::path::PathBuf;
const TXN: &str = "20261123101500123-0123456789abcdef";
fn outcome(kind: &str) -> SelectionOutcome {
    let mut storage = crate::fetch::Outcome::new(kind);
    if matches!(kind, "committed" | "rolled_back") {
        storage.txn = Some(TXN.into());
    }
    SelectionOutcome {
        kind: "problem",
        identity: Some("cses:1".into()),
        url: "https://cses.fi/problemset/task/1".into(),
        section: None,
        members: 1,
        problems: vec![ProblemOutcome {
            identity: "cses:1".into(),
            io: matches!(kind, "committed" | "unchanged").then(crate::report::FileIo::default),
            storage,
            failure: None,
            eligible: false,
            placeholder: None,
            provenance: matches!(kind, "committed" | "unchanged" | "conflict" | "rolled_back")
                .then(provenance),
            availability: Availability::default(),
            cache_warnings: vec![],
            http_warnings: vec![],
        }],
        cancelled: kind == "cancelled",
        membership_error: None,
        findings: vec![],
        warnings: vec![],
        provenance: None,
        cache_warnings: vec![],
        http_warnings: vec![],
    }
}
fn provenance() -> crate::sites::Provenance {
    crate::sites::Provenance {
        url: "https://cses.fi/problemset/task/1".into(),
        final_url: "https://cses.fi/problemset/task/1".into(),
        fetched_at: "2026-11-23T10:15:00Z".into(),
        status: Some(200),
        source: None,
        body_sha256: "0".repeat(64),
        from_cache: true,
    }
}
fn http() -> CachedDispatcher {
    CachedDispatcher::new(
        PathBuf::new(),
        Dispatcher::new(PermitStore::new(PathBuf::new(), Timing::default())),
        true,
    )
}
#[test]
fn every_outcome_and_site_class_has_a_document_vector() {
    for (kind, expected) in [
        (
            "committed",
            include_bytes!("fixtures/fetch.json").as_slice(),
        ),
        (
            "unchanged",
            include_bytes!("fixtures/fetch_unchanged.json").as_slice(),
        ),
        (
            "conflict",
            include_bytes!("fixtures/fetch_conflict.json").as_slice(),
        ),
        (
            "refused",
            include_bytes!("fixtures/fetch_refused.json").as_slice(),
        ),
        (
            "failed",
            include_bytes!("fixtures/fetch_failed.json").as_slice(),
        ),
        (
            "rolled_back",
            include_bytes!("fixtures/fetch_rolled_back.json").as_slice(),
        ),
    ] {
        assert_eq!(
            encode_fetch("unix", &outcome(kind), &http(), 0).unwrap(),
            expected
        );
    }
    let failures: serde_json::Value =
        serde_json::from_slice(include_bytes!("fixtures/fetch_failures.json")).unwrap();
    for (index, class) in [
        "auth_required",
        "challenge",
        "rate_limited",
        "not_found",
        "not_available",
        "unsupported",
        "unrecognized",
        "parser_failure",
        "network",
        "offline_miss",
    ]
    .into_iter()
    .enumerate()
    {
        let mut out = outcome("failed");
        out.problems[0].failure = Some(Failure {
            class,
            reason: if class == "network" { "timeout" } else { "" },
            retry_at_ms: None,
            http_status: None,
        });
        let bytes = encode_fetch("unix", &out, &http(), 0).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
            failures[index]
        );
        assert_eq!(out.exit_code(), 12);
    }
    let mut out = outcome("committed");
    out.kind = "contest";
    out.identity = Some("atcoder:abc400".into());
    out.url = "https://atcoder.jp/contests/abc400/tasks".into();
    out.members = 3;
    out.problems[0].identity = "atcoder:abc400_a".into();
    let first = out.problems[0].provenance.as_mut().unwrap();
    first.url = "https://atcoder.jp/contests/abc400/tasks/abc400_a".into();
    first.final_url.clone_from(&first.url);
    first.from_cache = false;
    let mut network = http();
    network.offline = false;
    network.dispatcher.counts.wire_requests = 3;
    network.dispatcher.counts.connection_attempts = 3;
    let mut failed = outcome("failed");
    failed.problems[0].failure = Some(Failure {
        class: "not_found",
        reason: "",
        retry_at_ms: None,
        http_status: Some(404),
    });
    failed.problems[0].identity = "atcoder:abc400_b".into();
    let mut response = provenance();
    response.url = "https://atcoder.jp/contests/abc400/tasks/abc400_b".into();
    response.final_url.clone_from(&response.url);
    response.status = Some(404);
    response.from_cache = false;
    failed.problems[0].provenance = Some(response);
    out.problems.extend(failed.problems);
    assert_eq!(out.exit_code(), 9);
    assert_eq!(
        encode_fetch("unix", &out, &network, 0).unwrap(),
        include_bytes!("fixtures/fetch_contest_partial.json")
    );
    out.problems[1].failure = None;
    out.problems[1].provenance = None;
    out.problems[1].storage.outcome = "cancelled".into();
    out.cancelled = true;
    assert_eq!(
        encode_fetch("unix", &out, &network, 0).unwrap(),
        include_bytes!("fixtures/fetch_cancelled.json")
    );
    assert_eq!(out.exit_code(), 130);
    out.cancelled = false;
    out.problems[1].storage.outcome = "refused".into();
    assert_eq!(out.exit_code(), 8);
}
#[test]
fn notes_keep_structured_fields_and_arbitrary_diagnostics() {
    for (input, kind, ordinal, test, detail) in [
        ("added:1:sample-1", "added", Some(1), Some("sample-1"), None),
        (
            "edited_sample_kept:sample-1:sample-1.r2",
            "edited_sample_kept",
            None,
            Some("sample-1"),
            Some("sample-1:sample-1.r2"),
        ),
        (
            "metadata_conflict:title",
            "metadata_conflict",
            None,
            None,
            Some("title"),
        ),
        ("no_samples", "no_samples", None, None, None),
        ("statement_pdf", "statement_pdf", None, None, None),
        ("samples_unparsed", "samples_unparsed", None, None, None),
        (
            "statement_language{en}",
            "statement_language",
            None,
            None,
            Some("en"),
        ),
        (
            "cannot open file",
            "storage_error",
            None,
            None,
            Some("cannot open file"),
        ),
    ] {
        let actual: serde_json::Value = serde_json::from_slice(&encode(&note(input))).unwrap();
        assert_eq!(
            actual,
            serde_json::json!({"kind":kind,"ordinal":ordinal,"test":test,"detail":detail})
        );
    }
}

#[test]
fn conflict_precedes_site_failure_in_bulk_fetch() {
    let mut out = outcome("committed");
    out.kind = "contest";
    out.members = 4;
    out.identity = Some("atcoder:abc400".into());
    out.url = "https://atcoder.jp/contests/abc400/tasks".into();
    out.problems.clear();
    for (i, kind) in ["committed", "conflict", "failed", "committed"]
        .into_iter()
        .enumerate()
    {
        let mut member = outcome(kind).problems.remove(0);
        let task = format!("abc400_t{}", i + 1);
        member.identity = format!("atcoder:{task}");
        let mut response = provenance();
        response.url = format!("https://atcoder.jp/contests/abc400/tasks/{task}");
        response.final_url.clone_from(&response.url);
        if i == 2 {
            response.status = Some(404);
            member.failure = Some(Failure {
                class: "not_found",
                reason: "",
                retry_at_ms: None,
                http_status: Some(404),
            });
        }
        member.provenance = Some(response);
        out.problems.push(member);
    }
    assert_eq!(out.exit_code(), 9);
    let bytes = encode_fetch("unix", &out, &http(), 0).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["problems"].as_array().unwrap().len(), 4);
    assert_eq!(value["problems"][1]["outcome"], "conflict");
    assert_eq!(value["problems"][2]["failure"]["class"], "not_found");
    for i in [0, 3] {
        assert_eq!(value["problems"][i]["outcome"], "committed");
    }
}

#[test]
fn adapter_limit_warnings_keep_their_wire_kind_and_field() {
    let crate::sites::Resolved::Problem(reference) =
        crate::sites::resolve("https://atcoder.jp/contests/abc400/tasks/abc400_a").unwrap()
    else {
        unreachable!()
    };
    let doc = crate::sites::Document::parse(
        b"<span class=h2>A - Example</span><main id=task-statement><span class=lang-en></span></main>", None,
    ).unwrap();
    let (_, warnings) =
        crate::sites::atcoder::parse(&doc, &reference, crate::sites::atcoder::Language::English)
            .unwrap();
    let limits: Vec<_> = warnings
        .into_iter()
        .filter(|w| w.starts_with("limits_unparsed"))
        .collect();
    assert_eq!(
        limits,
        ["limits_unparsed{time_ms}", "limits_unparsed{memory_bytes}"]
    );
    let mut out = outcome("committed");
    out.problems[0].storage.warnings = limits;
    let bytes = encode_fetch("unix", &out, &http(), 0).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        value["problems"][0]["warnings"],
        serde_json::json!([
            {"kind":"limits_unparsed","ordinal":null,"test":null,"detail":"time_ms"},
            {"kind":"limits_unparsed","ordinal":null,"test":null,"detail":"memory_bytes"},
        ])
    );
    assert_eq!(bytes, include_bytes!("fixtures/fetch_limits_unparsed.json"));
}

/// R-P01/R-P02: publication is partial without changing the failed attempt.
#[test]
fn placeholder_exit_precedence_and_wire_vectors() {
    use crate::fetch::PlaceholderState::*;
    fn failed(state: crate::fetch::PlaceholderState) -> SelectionOutcome {
        let mut out = outcome("failed");
        out.problems[0].failure = Some(Failure::classified("challenge"));
        out.problems[0].eligible = true;
        out.problems[0].placeholder = Some(state);
        out
    }
    for (state, code) in [
        (Created, 9),
        (NotRequested, 12),
        (Declined, 12),
        (Existing, 12),
        (Failed, 8),
    ] {
        assert_eq!(failed(state).exit_code(), code);
    }
    for (state, fixture) in [
        (
            Created,
            include_bytes!("fixtures/fetch_placeholder.json").as_slice(),
        ),
        (
            NotRequested,
            include_bytes!("fixtures/fetch_placeholder_not_requested.json").as_slice(),
        ),
    ] {
        assert_eq!(
            encode_fetch("unix", &failed(state), &http(), 0).unwrap(),
            fixture
        );
    }
    let mut out = failed(Created);
    out.membership_error = Some("refused".into());
    assert_eq!(out.exit_code(), 9);
    out.problems.push(outcome("committed").problems.remove(0));
    assert_eq!(out.exit_code(), 9);
    out.problems[1] = failed(Created).problems.remove(0);
    assert_eq!(out.exit_code(), 9);
    out.problems[1].placeholder = Some(Failed);
    assert_eq!(out.exit_code(), 8);
    out.cancelled = true;
    assert_eq!(out.exit_code(), 130);

    let mut contest = outcome("committed");
    contest.kind = "contest";
    contest.identity = Some("atcoder:abc400".into());
    contest.url = "https://atcoder.jp/contests/abc400/tasks".into();
    contest.members = 3;
    contest.problems[0].identity = "atcoder:abc400_a".into();
    let provenance = contest.problems[0].provenance.as_mut().unwrap();
    provenance.url = "https://atcoder.jp/contests/abc400/tasks/abc400_a".into();
    provenance.final_url.clone_from(&provenance.url);
    for (identity, state) in [("atcoder:abc400_b", Created), ("atcoder:abc400_c", Failed)] {
        let mut member = failed(state).problems.remove(0);
        member.identity = identity.into();
        if state == Failed {
            member
                .storage
                .findings
                .push("placeholder_failed:fetch_incomplete".into());
        }
        contest.problems.push(member);
    }
    assert_eq!(contest.exit_code(), 8);
    assert_eq!(
        encode_fetch("unix", &contest, &http(), 0).unwrap(),
        include_bytes!("fixtures/fetch_contest_placeholders.json")
    );
}

#[test]
fn placeholder_schema_extensions_are_versioned_and_validate_tokens() {
    for (fixture, key) in [
        (
            include_bytes!("fixtures/fetch_placeholder.json").as_slice(),
            "placeholder",
        ),
        (
            include_bytes!("fixtures/status_placeholder.json").as_slice(),
            "state",
        ),
        (
            include_bytes!("fixtures/ls_placeholder.json").as_slice(),
            "fetch",
        ),
    ] {
        assert!(crate::report::wire::read::read_document_kind(fixture).is_ok());
        let mut v: serde_json::Value = serde_json::from_slice(fixture).unwrap();
        v["schema"] = 1.into();
        assert!(
            crate::report::wire::read::read_document_kind(&serde_json::to_vec(&v).unwrap())
                .is_err()
        );
        let row = if key == "state" {
            &mut v["problems"][0]["fetch"]
        } else {
            &mut v["problems"][0]
        };
        let state = row.as_object_mut().unwrap().remove(key).unwrap();
        assert!(
            crate::report::wire::read::read_document_kind(&serde_json::to_vec(&v).unwrap()).is_ok()
        );
        v["schema"] = 2.into();
        assert!(
            crate::report::wire::read::read_document_kind(&serde_json::to_vec(&v).unwrap())
                .is_err()
        );
        let row = if key == "state" {
            &mut v["problems"][0]["fetch"]
        } else {
            &mut v["problems"][0]
        };
        row[key] = state;
        assert!(
            crate::report::wire::read::read_document_kind(&serde_json::to_vec(&v).unwrap()).is_ok()
        );
        let row = if key == "state" {
            &mut v["problems"][0]["fetch"]
        } else {
            &mut v["problems"][0]
        };
        row[key] = "future".into();
        assert!(
            crate::report::wire::read::read_document_kind(&serde_json::to_vec(&v).unwrap())
                .is_err()
        );
    }
}

#[test]
fn saved_page_provenance_is_versioned_and_omits_http_status() {
    let mut result = outcome("committed");
    let provenance = result.problems[0].provenance.as_mut().unwrap();
    provenance.source = Some("file");
    provenance.status = None;
    provenance.from_cache = false;
    let bytes = encode_fetch("unix", &result, &http(), 0).unwrap();
    assert_eq!(bytes, include_bytes!("fixtures/fetch_saved_page.json"));
    assert!(crate::report::wire::read::read_document_kind(&bytes).is_ok());
    let valid: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(valid["problems"][0]["provenance"].get("status").is_none());
    for (key, value) in [
        ("source", serde_json::json!("other")),
        ("status", serde_json::json!(200)),
        ("from_cache", serde_json::json!(true)),
        (
            "final_url",
            serde_json::json!("https://cses.fi/problemset/task/2"),
        ),
    ] {
        let mut bad = valid.clone();
        bad["problems"][0]["provenance"][key] = value;
        assert!(
            crate::report::wire::read::read_document_kind(&serde_json::to_vec(&bad).unwrap())
                .is_err()
        );
    }
    for schema in [1, 2, 5] {
        let mut bad = valid.clone();
        bad["schema"] = serde_json::json!(schema);
        assert!(
            crate::report::wire::read::read_document_kind(&serde_json::to_vec(&bad).unwrap())
                .is_err()
        );
    }
    let mut legacy_saved = valid.clone();
    legacy_saved["schema"] = serde_json::json!(3);
    legacy_saved["problems"][0]
        .as_object_mut()
        .unwrap()
        .remove("io");
    assert!(
        crate::report::wire::read::read_document_kind(&serde_json::to_vec(&legacy_saved).unwrap())
            .is_ok()
    );
    let online = encode_fetch("unix", &outcome("committed"), &http(), 0).unwrap();
    let mut online: serde_json::Value = serde_json::from_slice(&online).unwrap();
    for schema in [2, 3, 4] {
        online["schema"] = serde_json::json!(schema);
        if schema < 4 {
            online["problems"][0].as_object_mut().unwrap().remove("io");
        }
        assert!(
            crate::report::wire::read::read_document_kind(&serde_json::to_vec(&online).unwrap())
                .is_ok()
        );
    }
}

#[test]
fn file_io_schema_four_vectors_and_validation() {
    let vectors: serde_json::Value =
        serde_json::from_slice(include_bytes!("fixtures/fetch_file_io.json")).unwrap();
    for (index, kind, output, warning) in [
        (
            0,
            "committed",
            Some("paint.out"),
            "file_io_recorded:reads paint.in, writes paint.out (recorded in problem.toml)",
        ),
        (
            1,
            "unchanged",
            None,
            "file_io_changed:site reads paint.in, writes standard output, problem.toml reads mine.in, writes mine.out; set [config] io in problem.toml",
        ),
    ] {
        let mut result = outcome(kind);
        result.problems[0].io =
            Some(crate::config::file_io::description(Some("paint.in"), output).unwrap());
        result.problems[0].storage.warnings.push(warning.into());
        let bytes = encode_fetch("unix", &result, &http(), 0).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
            vectors[index]
        );
        assert!(crate::report::wire::read::read_document_kind(&bytes).is_ok());
        let valid: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        for (field, value) in [
            ("schema", serde_json::json!(3)),
            ("outcome", serde_json::json!("failed")),
            ("placeholder", serde_json::json!("created")),
            ("io", serde_json::json!({"input":"../x.in", "output":null})),
            ("io", serde_json::json!({"input":"a/b.in", "output":null})),
            (
                "io",
                serde_json::json!({"input":"paint.in", "output":"PAINT.IN"}),
            ),
            ("io", serde_json::json!({"input":"paint.in"})),
        ] {
            let mut bad = valid.clone();
            if field == "schema" {
                bad[field] = value;
            } else {
                bad["problems"][0][field] = value;
            }
            assert!(
                crate::report::wire::read::read_document_kind(&serde_json::to_vec(&bad).unwrap())
                    .is_err()
            );
        }
    }
}
