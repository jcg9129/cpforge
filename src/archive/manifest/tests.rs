mod restore;

use super::*;
use serde_json::json;
use std::io::{self, Read};
const SID: &str = "p-20261123T101500123Z-0123456789abcdef";
const FIXTURE: &[u8] = include_bytes!("../fixtures/manifest.json");

fn fixture() -> Value {
    wire::read::read_json(FIXTURE).unwrap()
}

fn worst() -> Value {
    let mut value = fixture();
    value["cpf_version"] = json!("v".repeat(32));
    value["profile"] = json!("p".repeat(64));
    value["source_object"] = json!("unix:18446744073709551615:18446744073709551615");
    value["contests"] = Value::Array((0..64).map(|i| json!({
        "dir": format!("c{i:02}{}", "x".repeat(61)), "identity": "i".repeat(256), "label": "L".repeat(16)
    })).collect());
    value["contests_dropped"] = json!(u32::MAX);
    let external = json!({"kind": "template", "value": {"head": {"utf8": "\"".repeat(512)}, "len": u64::MAX.to_string(), "truncated": true, "sha256": "a".repeat(64)}, "key": "\"".repeat(256)});
    value["externals"] = json!(vec![external; 256]);
    value["externals_dropped"] = json!(u32::MAX);
    value["omissions"] = json!(vec![
        json!({"what": "config_too_large", "count": u32::MAX, "bytes": u64::MAX.to_string()});
        16
    ]);
    value["config_sha256"] = json!("a".repeat(64));
    let mut entries = vec![value["entries"][0].clone()];
    let mut prefix = Vec::new();
    for (letter, length) in [("x", 255), ("y", 255), ("z", 255), ("w", 245)] {
        prefix.push(letter.repeat(length));
        entries.push(json!({"tree": "problem", "path": prefix.join("/"), "kind": "dir", "class": null, "size": "0", "sha256": null, "source_sha256": null, "exec": false}));
    }
    for i in 0..9995 {
        entries.push(json!({"tree": "problem", "path": format!("{}/entry{i:05}", prefix.join("/")), "kind": "file", "class": "tests:custom", "size": if i < 4 { payload::FILE_BYTES.to_string() } else { "0".into() }, "sha256": "a".repeat(64), "source_sha256": null, "exec": true}));
    }
    value["entries"] = Value::Array(entries);
    value
}

#[test]
fn canonical_fixture_and_independent_worst_case_vector() {
    let value = fixture();
    let encoded = encode(&value).unwrap();
    assert_eq!(encoded, &FIXTURE[..FIXTURE.len() - 1]);
    assert_eq!(decode(encoded.as_slice(), SID).unwrap(), value);
    let worst = worst();
    let bytes = encode(&worst).unwrap();
    let vector: Value = wire::read::read_json(include_bytes!("../fixtures/bounds.json")).unwrap();
    assert_eq!(
        bytes.len() as u64,
        vector["manifest_bytes"].as_u64().unwrap()
    );
    assert_eq!(
        super::super::hash(&bytes),
        vector["sha256"].as_str().unwrap()
    );
    assert!(bytes.len() <= BYTE_LIMIT);
    assert_eq!(decode(bytes.as_slice(), SID).unwrap(), worst);
    let largest = worst["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| wire::value::encode(&ordered(e, "entries").unwrap()).len())
        .max()
        .unwrap();
    assert!(largest <= 1293);
    assert_eq!(largest as u64, vector["entry_bytes"].as_u64().unwrap());
}

#[test]
fn cap_is_inclusive_and_cap_plus_one_is_refused_before_parse() {
    let mut value = fixture();
    value["extension"] = json!("");
    let base = serde_json::to_vec(&value).unwrap().len();
    value["extension"] = json!("x".repeat(BYTE_LIMIT - base));
    let mut bytes = serde_json::to_vec(&value).unwrap();
    assert_eq!(bytes.len(), BYTE_LIMIT);
    assert_eq!(decode(bytes.as_slice(), SID).unwrap(), value);
    bytes.push(b'!');
    assert_eq!(
        decode(bytes.as_slice(), SID).unwrap_err(),
        "manifest_too_large"
    );
    assert_eq!(
        decode(vec![b'!'; BYTE_LIMIT + 1].as_slice(), SID).unwrap_err(),
        "manifest_too_large"
    );
    // The supported writer refuses a deliberately oversized external, even if
    // a caller bypasses the plan's external-field bound.
    value["externals"] = json!([{"kind": "path", "key": "x".repeat(BYTE_LIMIT+1), "value": null}]);
    assert!(encode(&value).is_err());
}

#[test]
fn bounded_reader_does_not_consume_beyond_cap_plus_one() {
    struct Endless(usize);
    impl Read for Endless {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            bytes.fill(b'!');
            self.0 += bytes.len();
            Ok(bytes.len())
        }
    }
    let mut reader = Endless(0);
    assert_eq!(decode(&mut reader, SID).unwrap_err(), "manifest_too_large");
    assert_eq!(reader.0, BYTE_LIMIT + 1);
}

#[test]
fn known_fields_are_required_at_every_level_and_unknown_extensions_are_accepted() {
    let value = fixture();
    for key in value.as_object().unwrap().keys() {
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(encode(&missing).is_err(), "{key}");
    }
    for (parent, keys) in [
        ("/layout", vec!["template", "values", "path"]),
        ("/layout/values/0", vec!["name", "value"]),
        (
            "/entries/0",
            vec![
                "tree",
                "path",
                "kind",
                "class",
                "size",
                "sha256",
                "source_sha256",
                "exec",
            ],
        ),
    ] {
        for key in keys {
            let mut missing = value.clone();
            missing
                .pointer_mut(parent)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(key);
            assert!(encode(&missing).is_err(), "{parent}/{key}");
        }
    }
    let mut extended = value.clone();
    extended["extension"] = json!(true);
    extended["entries"][0]["extension"] = json!("future");
    assert_eq!(encode(&extended).unwrap(), encode(&value).unwrap());
    let newer = br#"{"schema":2,"document":"archive_manifest"}"#;
    assert_eq!(decode(&newer[..], SID).unwrap_err(), "manifest_too_new");
}

#[test]
fn malformed_types_hashes_names_and_order_are_refused() {
    let value = fixture();
    for (pointer, bad) in [
        ("/entries/0/size", json!("01")),
        ("/entries/0/size", json!(0)),
        ("/entries/0/size", json!("18446744073709551616")),
        (
            "/entries/0/size",
            json!((payload::FILE_BYTES + 1).to_string()),
        ),
        ("/entries/0/sha256", json!("A".repeat(64))),
        ("/entries/0/sha256", Value::Null),
        ("/entries/0/source_sha256", Value::Null),
        ("/entries/0/exec", json!("false")),
        ("/plan", json!("a".repeat(63))),
        ("/config_sha256", json!(true)),
        ("/summary_sha256", json!("A".repeat(64))),
        ("/identity", json!("local:q")),
        ("/created_at", json!("2026-02-30T00:00:00.000Z")),
        ("/source_object", json!("unix:01:2")),
        ("/cpf_version", json!("v".repeat(33))),
        ("/profile", json!("x".repeat(65))),
        ("/contests_dropped", json!("1")),
        ("/externals_dropped", json!(4294967296_u64)),
        ("/layout/path", json!("local/q")),
        ("/layout/values/0/name", json!("unknown")),
        ("/cleanup", json!("unknown")),
    ] {
        let mut malformed = value.clone();
        *malformed.pointer_mut(pointer).unwrap() = bad;
        assert!(encode(&malformed).is_err(), "{pointer}");
    }
    for path in [
        "/x",
        "C:\\x",
        "\\\\?\\x",
        "..",
        "a/./b",
        "a//b",
        "a:b",
        "a.",
        "CON",
        "missing/file",
        "",
    ] {
        let mut malformed = value.clone();
        malformed["entries"][0]["path"] = json!(path);
        assert!(encode(&malformed).is_err(), "{path}");
    }
    let bytes = String::from_utf8(encode(&value).unwrap()).unwrap();
    for duplicate in [
        bytes.replacen("\"schema\":1", "\"schema\":1,\"schema\":1", 1),
        bytes.replacen("\"size\":\"0\"", "\"size\":\"0\",\"size\":\"0\"", 1),
    ] {
        assert!(decode(duplicate.as_bytes(), SID).is_err());
    }
    assert!(decode(bytes.as_bytes(), "p-20261123T101500123Z-ffffffffffffffff").is_err());
    for (first, second) in [("A.txt", "a.txt"), ("é", "e\u{301}")] {
        let mut malformed = value.clone();
        let mut entry = malformed["entries"][0].clone();
        entry["source_sha256"] = Value::Null;
        let mut other = entry.clone();
        entry["path"] = json!(first);
        other["path"] = json!(second);
        let entries = malformed["entries"].as_array_mut().unwrap();
        entries.extend([entry, other]);
        entries.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
        assert!(encode(&malformed).is_err());
    }
    let mut malformed = value.clone();
    let duplicate = malformed["entries"][0].clone();
    malformed["entries"].as_array_mut().unwrap().push(duplicate);
    assert!(encode(&malformed).is_err());
    let mut malformed = value;
    malformed["entries"][0]["exec"] = json!(true);
    malformed["platform"] = json!("windows");
    assert!(encode(&malformed).is_err());
}

#[test]
fn each_population_limit_and_external_summary_rule_is_enforced() {
    let worst = worst();
    for key in ["entries", "contests", "externals", "omissions"] {
        let mut malformed = worst.clone();
        let items = malformed[key].as_array_mut().unwrap();
        items.push(items[0].clone());
        assert!(encode(&malformed).is_err(), "{key}");
    }
    let mut malformed = worst.clone();
    malformed["entries"][5]["size"] = json!((payload::FILE_BYTES + 1).to_string());
    assert!(encode(&malformed).is_err());
    let mut malformed = worst.clone();
    malformed["entries"][9]["size"] = json!("1");
    assert!(encode(&malformed).is_err());
    for (pointer, bad) in [
        ("/externals/0/value/head/utf8", json!("x".repeat(513))),
        ("/externals/0/key", json!("x".repeat(257))),
        ("/externals/0/value/truncated", json!(false)),
        ("/externals/0/value/len", json!("1")),
        ("/externals/0/value/sha256", json!("A".repeat(64))),
        ("/externals/0/kind", json!("unknown")),
        ("/omissions/0/count", json!("1")),
        ("/omissions/0/bytes", json!(1)),
        ("/contests/0/identity", json!("x".repeat(257))),
        ("/contests/0/label", json!("x".repeat(17))),
        ("/contests/0/dir", json!("x".repeat(65))),
    ] {
        let mut malformed = worst.clone();
        *malformed.pointer_mut(pointer).unwrap() = bad;
        assert!(encode(&malformed).is_err(), "{pointer}");
    }
}

#[test]
fn layout_path_depth_and_scalar_boundaries() {
    let mut value = fixture();
    let path = [
        "x".repeat(255),
        "y".repeat(255),
        "z".repeat(255),
        "w".repeat(245),
        "q".repeat(10),
    ]
    .join("/");
    assert_eq!(path.len(), 1024);
    value["layout"] = json!({"template": path, "path": path, "values": []});
    assert!(encode(&value).is_ok());
    value["layout"]["template"] = json!("x".repeat(1025));
    assert!(encode(&value).is_err());
    let mut value = fixture();
    let segment = "x".repeat(255);
    value["layout"] = json!({"template": "{site}", "values": [{"name":"site", "value": segment}], "path": segment});
    assert!(encode(&value).is_ok());
    value["layout"]["values"][0]["value"] = json!("x".repeat(256));
    assert!(encode(&value).is_err());
    let mut value = fixture();
    value["layout"] = json!({"template":"a/b/c/d/e/f/g/h", "values":[], "path":"a/b/c/d/e/f/g/h"});
    assert!(encode(&value).is_ok());
    value["layout"] =
        json!({"template":"a/b/c/d/e/f/g/h/i", "values":[], "path":"a/b/c/d/e/f/g/h/i"});
    assert!(encode(&value).is_err());
    let mut value = fixture();
    value["profile"] = json!("p".repeat(64));
    value["cpf_version"] = json!("v".repeat(32));
    value["identity"] = json!(format!("local:{}", "p".repeat(64)));
    value["dir"] = json!("p".repeat(64));
    assert!(encode(&value).is_ok());
    value["dir"] = json!("p".repeat(65));
    assert!(encode(&value).is_err());
    let mut value = fixture();
    let mut parent = String::new();
    for _ in 0..31 {
        if !parent.is_empty() {
            parent.push('/');
        }
        parent.push('a');
        value["entries"].as_array_mut().unwrap().push(json!({"tree":"problem", "path":parent, "kind":"dir", "class":null, "size":"0", "sha256":null, "source_sha256":null, "exec":false}));
    }
    let mut entry = value["entries"][0].clone();
    entry["path"] = json!(format!("{parent}/file"));
    entry["source_sha256"] = Value::Null;
    value["entries"].as_array_mut().unwrap().push(entry);
    value["entries"]
        .as_array_mut()
        .unwrap()
        .sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    assert!(encode(&value).is_ok());
    let last = value["entries"]
        .as_array()
        .unwrap()
        .iter()
        .position(|e| e["path"].as_str().unwrap().ends_with("/file"))
        .unwrap();
    value["entries"][last]["path"] = json!(format!("{parent}/extra/file"));
    assert!(encode(&value).is_err());
}

#[test]
fn worst_summary_uses_the_plans_bounded_encoder() {
    use wire::value::{array, b, document, obj, s};
    let manifest = worst();
    let time = manifest["created_at"].as_str().unwrap();
    let summary = document(
        "archive_summary",
        "unix",
        vec![
            ("snapshot", s(SID)),
            ("kind", s("problem")),
            ("identity", s(format!("local:{}", "p".repeat(64)))),
            ("dir", s("p".repeat(64))),
            ("title", s("\"".repeat(1024))),
            ("url", s("\"".repeat(2048))),
            (
                "tags",
                array(0..64, |i| s(format!("tag{i:02}{}", "x".repeat(27)))),
            ),
            ("status", s("s".repeat(32))),
            ("created_at", s(time)),
            ("updated_at", s(time)),
            ("solved_at", s(time)),
            ("archived_at", s(time)),
            (
                "contests",
                wire::value::Value::Array(
                    manifest["contests"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|v| ordered(v, "contests").unwrap())
                        .collect(),
                ),
            ),
            (
                "layout_path",
                s([
                    "a".repeat(255),
                    "b".repeat(255),
                    "c".repeat(255),
                    "d".repeat(245),
                    "e".repeat(10),
                ]
                .join("/")),
            ),
            ("title_truncated", b(true)),
            ("url_truncated", b(true)),
        ],
    )
    .unwrap();
    let bytes = payload::encode_summary(&summary).unwrap();
    let vector = wire::read::read_json(include_bytes!("../fixtures/bounds.json")).unwrap();
    assert_eq!(
        bytes.len() as u64,
        vector["summary_bytes"].as_u64().unwrap()
    );
    assert!(bytes.len() <= payload::SUMMARY_BYTES);
    assert!(
        payload::encode_summary(&obj([("oversized", s("x".repeat(payload::SUMMARY_BYTES)))]))
            .is_err()
    );
}

#[test]
fn summary_reader_classifies_schema_bounds_and_fields() {
    let bytes = include_bytes!("../fixtures/summary.json");
    let valid = decode_summary(bytes, SID).unwrap();
    for (bytes, expected) in [
        (b"{\"schema\":2}".to_vec(), "summary_too_new"),
        (b"{\"schema\":1,\"schema\":1}".to_vec(), "summary_malformed"),
        (b"{\"schema\":1.0}".to_vec(), "summary_malformed"),
        (vec![b' '; 65_537], "summary_too_large"),
        (vec![0xff], "summary_malformed"),
    ] {
        assert_eq!(decode_summary(&bytes, SID), Err(expected));
    }
    for field in [
        "schema",
        "document",
        "snapshot",
        "kind",
        "identity",
        "dir",
        "tags",
        "status",
        "archived_at",
        "layout_path",
    ] {
        let mut value = valid.clone();
        value[field] = json!({});
        assert_eq!(
            decode_summary(&serde_json::to_vec(&value).unwrap(), SID),
            Err("summary_malformed"),
            "{field}"
        );
    }
    let mut value = valid;
    value["extension"] = json!("ignored");
    assert!(decode_summary(&serde_json::to_vec(&value).unwrap(), SID).is_ok());
    value["extension"] = json!("");
    let base = serde_json::to_vec(&value).unwrap().len();
    value["extension"] = json!("x".repeat(65_536 - base));
    let boundary = serde_json::to_vec(&value).unwrap();
    assert_eq!(boundary.len(), 65_536);
    assert!(decode_summary(&boundary, SID).is_ok());
}
