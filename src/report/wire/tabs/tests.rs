use super::*;

fn document() -> TabsDocument {
    let mut tabs = vec![
        TabEntry {
            n: 1,
            kind: Kind::Problem,
            reference: "local:A".into(),
            name: "A".into(),
            missing: false,
            status: Some("solved".into()),
        },
        TabEntry {
            n: 2,
            kind: Kind::Contest,
            reference: "round".into(),
            name: "round".into(),
            missing: false,
            status: None,
        },
        TabEntry {
            n: 3,
            kind: Kind::Problem,
            reference: "local:gone".into(),
            name: "local:gone".into(),
            missing: true,
            status: None,
        },
    ];
    for n in 4..=9 {
        tabs.push(TabEntry {
            n,
            kind: Kind::Problem,
            reference: format!("local:p{n}"),
            name: format!("p{n}"),
            missing: false,
            status: None,
        });
    }
    TabsDocument {
        schema: 1,
        document: DocumentKind::Tabs,
        platform: "unix".into(),
        current: Some(2),
        tabs,
    }
}

#[test]
fn round_trips_match_independent_empty_and_nine_entry_fixtures() {
    let full = document();
    let mut empty = full.clone();
    empty.current = None;
    empty.tabs.clear();
    let mut bytes = vec![b'['];
    for (i, doc) in [empty, full].into_iter().enumerate() {
        if i != 0 {
            bytes.push(b',');
        }
        let encoded = encode_tabs(&doc).unwrap();
        assert_eq!(crate::report::wire::read::read_tabs(&encoded).unwrap(), doc);
        assert_eq!(
            crate::report::wire::read::read_document_kind(&encoded).unwrap(),
            DocumentKind::Tabs
        );
        bytes.extend(encoded);
    }
    bytes.push(b']');
    assert_eq!(bytes, include_bytes!("../fixtures/tabs_documents.json"));
}

#[test]
fn malformed_envelopes_positions_duplicates_and_missing_members_are_rejected() {
    use serde_json::json;
    let value = serde_json::to_value(document()).unwrap();
    for (field, replacement) in [
        ("schema", json!(2)),
        ("document", json!("ls")),
        ("platform", json!("linux")),
        ("current", json!(0)),
        ("current", json!(10)),
        ("current", json!("2")),
    ] {
        let mut bad = value.clone();
        bad[field] = replacement;
        assert!(crate::report::wire::read::read_tabs(&serde_json::to_vec(&bad).unwrap()).is_err());
    }
    for (n, field, replacement) in [
        (0, "n", json!(2)),
        (0, "ref", json!("A")),
        (0, "kind", json!("other")),
        (0, "missing", json!(1)),
        (1, "status", json!("solved")),
        (2, "status", json!("solved")),
        (3, "ref", json!("local:A")),
    ] {
        let mut bad = value.clone();
        bad["tabs"][n][field] = replacement;
        assert!(crate::report::wire::read::read_tabs(&serde_json::to_vec(&bad).unwrap()).is_err());
    }
    for field in ["current", "tabs"] {
        let mut bad = value.clone();
        bad.as_object_mut().unwrap().remove(field);
        assert!(crate::report::wire::read::read_tabs(&serde_json::to_vec(&bad).unwrap()).is_err());
    }
    for field in ["n", "kind", "ref", "name", "missing", "status"] {
        let mut bad = value.clone();
        bad["tabs"][0].as_object_mut().unwrap().remove(field);
        assert!(crate::report::wire::read::read_tabs(&serde_json::to_vec(&bad).unwrap()).is_err());
    }
    let text = String::from_utf8(encode_tabs(&document()).unwrap())
        .unwrap()
        .replace("\"schema\":1", "\"schema\":1,\"schema\":1");
    assert!(crate::report::wire::read::read_tabs(text.as_bytes()).is_err());
    let mut too_many = document();
    let mut tenth = too_many.tabs[0].clone();
    tenth.n = 10;
    tenth.reference = "local:tenth".into();
    too_many.tabs.push(tenth);
    assert!(encode_tabs(&too_many).is_err());
}
