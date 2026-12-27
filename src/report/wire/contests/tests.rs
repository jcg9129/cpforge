use super::*;
fn document() -> ContestsDocument {
    ContestsDocument {
        schema: 1,
        document: DocumentKind::Contests,
        platform: "unix".into(),
        site: "atcoder".into(),
        kind: "contest".into(),
        refreshed_at: Some("2026-12-27T12:00:00Z".into()),
        from_cache: true,
        query: None,
        entries: vec![ContestEntry {
            identity: "atcoder:abc400".into(),
            title: "Synthetic Contest".into(),
            url: "https://atcoder.jp/contests/abc400/tasks".into(),
            phase: crate::contests::Phase::Ended,
            start: None,
            duration_seconds: Some(6000),
            fetchable: true,
            score: None,
        }],
    }
}
#[test]
fn document_round_trips_and_registers_schema_one() {
    let mut doc = document();
    for query in [None, Some("phase:ended"), Some("synthetic")] {
        doc.query = query.map(str::to_owned);
        doc.entries[0].score = (query == Some("synthetic")).then_some(42);
        let bytes = encode_contests(&doc).unwrap();
        assert_eq!(
            crate::report::wire::read::read_contests(&bytes).unwrap(),
            doc
        );
        assert_eq!(
            crate::report::wire::read::read_document_kind(&bytes).unwrap(),
            DocumentKind::Contests
        );
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["entries"][0]["duration_seconds"].as_i64(), Some(6000));
        assert_eq!(
            value["entries"][0].get("score").is_some(),
            query == Some("synthetic")
        );
    }
}
#[test]
fn reader_rejects_bad_envelopes_entries_missing_fields_and_duplicate_members() {
    let value = serde_json::to_value(document()).unwrap();
    for (field, invalid) in [
        ("schema", serde_json::json!(2)),
        ("site", serde_json::json!("cses")),
        ("kind", serde_json::json!("gym")),
        ("platform", serde_json::json!("linux")),
        ("query", serde_json::json!("tag:dp")),
        ("refreshed_at", serde_json::json!("2026-12-27")),
    ] {
        let mut bad = value.clone();
        bad[field] = invalid;
        assert!(
            crate::report::wire::read::read_contests(&serde_json::to_vec(&bad).unwrap()).is_err()
        );
    }
    for (field, invalid) in [
        ("identity", serde_json::json!("atcoder:INVALID")),
        (
            "url",
            serde_json::json!("https://atcoder.jp/contests/other/tasks"),
        ),
        ("phase", serde_json::json!("before")),
        ("duration_seconds", serde_json::json!(-1)),
        ("start", serde_json::json!("tomorrow")),
        ("score", serde_json::json!(3)),
    ] {
        let mut bad = value.clone();
        bad["entries"][0][field] = invalid;
        assert!(
            crate::report::wire::read::read_contests(&serde_json::to_vec(&bad).unwrap()).is_err(),
            "{field}"
        );
    }
    let mut bad = value.clone();
    bad.as_object_mut().unwrap().remove("query");
    assert!(crate::report::wire::read::read_contests(&serde_json::to_vec(&bad).unwrap()).is_err());
    let mut bad = value;
    bad["entries"][0].as_object_mut().unwrap().remove("start");
    assert!(crate::report::wire::read::read_contests(&serde_json::to_vec(&bad).unwrap()).is_err());
    let text = String::from_utf8(encode_contests(&document()).unwrap())
        .unwrap()
        .replace("\"schema\":1", "\"schema\":1,\"schema\":1");
    assert!(crate::report::wire::read::read_contests(text.as_bytes()).is_err());
}
