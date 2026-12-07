use super::*;

fn entry(tree: &str, path: &str, directory: bool) -> Value {
    json!({
        "tree": tree, "path": path, "kind": if directory { "dir" } else { "file" },
        "class": if directory { Value::Null } else { json!("sources") },
        "size": "0", "sha256": if directory { Value::Null } else { json!("a".repeat(64)) },
        "source_sha256": null, "exec": false
    })
}

fn with_entries(additions: impl IntoIterator<Item = Value>) -> Value {
    let mut value = fixture();
    let entries = value["entries"].as_array_mut().unwrap();
    entries.extend(additions);
    entries.sort_by(|a, b| {
        let key = |entry: &Value| match entry["tree"].as_str().unwrap() {
            "problem" => 0,
            "fetch" => 1,
            "submit" => 2,
            _ => unreachable!(),
        };
        (key(a), a["path"].as_str()).cmp(&(key(b), b["path"].as_str()))
    });
    value
}

fn with_path(components: &[String]) -> Value {
    let mut entries = Vec::new();
    let mut path = String::new();
    for (index, component) in components.iter().enumerate() {
        if !path.is_empty() {
            path.push('/');
        }
        path.push_str(component);
        entries.push(entry("problem", &path, index + 1 < components.len()));
    }
    with_entries(entries)
}

fn refused(value: &Value, reason: &str, entry: &str) {
    let error = validate_restore_manifest(value, SID).unwrap_err();
    assert_eq!(error.reason, reason, "{error}");
    assert_eq!(error.entry, entry, "{error}");
    assert!(
        error
            .reason
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    );
}

#[test]
fn hostile_manifest_vectors_report_the_reason_and_entry() {
    let vectors =
        wire::read::read_json(include_bytes!("../../fixtures/restore_hostile.json")).unwrap();
    let raw = std::str::from_utf8(FIXTURE).unwrap();
    for vector in vectors["vectors"].as_array().unwrap() {
        let reason = vector["reason"].as_str().unwrap();
        let location = vector["entry"].as_str().unwrap();
        if let Some(replace) = vector.get("replace") {
            let bytes = raw.replacen(
                replace[0].as_str().unwrap(),
                replace[1].as_str().unwrap(),
                1,
            );
            let error = decode_restore_manifest(bytes.as_bytes(), SID).unwrap_err();
            assert_eq!(
                (error.reason, error.entry.as_str()),
                (reason, location),
                "{}",
                vector["name"]
            );
        } else {
            let mut value = fixture();
            for (pointer, replacement) in vector["set"].as_object().unwrap() {
                *value.pointer_mut(pointer).unwrap() = replacement.clone();
            }
            if let Some(pointer) = vector.get("remove").and_then(Value::as_str) {
                let (parent, member) = pointer.rsplit_once('/').unwrap();
                value
                    .pointer_mut(parent)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .remove(member);
            }
            refused(&value, reason, location);
            let bytes = serde_json::to_vec(&value).unwrap();
            let error = decode_restore_manifest(bytes.as_slice(), SID).unwrap_err();
            assert_eq!(
                (error.reason, error.entry.as_str()),
                (reason, location),
                "{}",
                vector["name"]
            );
        }
    }
}

#[test]
fn shared_entry_file_and_total_limits_are_inclusive() {
    for count in [payload::ENTRY_LIMIT, payload::ENTRY_LIMIT + 1] {
        let value =
            with_entries((0..count - 1).map(|i| entry("problem", &format!("f{i:05}"), false)));
        assert_eq!(value["entries"].as_array().unwrap().len(), count);
        if count == payload::ENTRY_LIMIT {
            assert!(validate_restore_manifest(&value, SID).is_ok());
        } else {
            refused(&value, "entry_limit", "entries");
        }
    }
    for size in [0, payload::FILE_BYTES, payload::FILE_BYTES + 1] {
        let mut value = fixture();
        value["entries"][0]["size"] = json!(size.to_string());
        if size <= payload::FILE_BYTES {
            let admitted = validate_restore_manifest(&value, SID).unwrap();
            assert_eq!(admitted.total_bytes(), size);
            assert!(std::ptr::eq(admitted.value(), &value));
        } else {
            refused(&value, "file_size_limit", "problem/problem.toml");
        }
    }
    for extra in [0, 1] {
        let mut additions: Vec<_> = (0..4)
            .map(|i| {
                let mut file = entry("problem", &format!("f{i}"), false);
                file["size"] = json!(payload::FILE_BYTES.to_string());
                file
            })
            .collect();
        let mut last = entry("problem", "z", false);
        last["size"] = json!(extra.to_string());
        additions.push(last);
        let value = with_entries(additions);
        if extra == 0 {
            assert_eq!(
                validate_restore_manifest(&value, SID)
                    .unwrap()
                    .total_bytes(),
                payload::TOTAL_BYTES
            );
        } else {
            refused(&value, "total_size_limit", "problem/z");
        }
    }
}

#[test]
fn path_byte_depth_and_component_boundaries() {
    for last in [5, 6] {
        let components = [
            "a".repeat(255),
            "b".repeat(255),
            "c".repeat(255),
            "d".repeat(250),
            "e".repeat(last),
        ];
        let path = components.join("/");
        assert_eq!(path.len(), 1019 + last);
        let value = with_path(&components);
        if last == 5 {
            assert!(validate_restore_manifest(&value, SID).is_ok());
        } else {
            refused(&value, "path_too_long", &format!("problem/{path}"));
        }
    }
    for count in [32, 33] {
        let components = vec!["a".to_owned(); count];
        let value = with_path(&components);
        if count == 32 {
            assert!(validate_restore_manifest(&value, SID).is_ok());
        } else {
            refused(
                &value,
                "path_too_deep",
                &format!("problem/{}", components.join("/")),
            );
        }
    }
    for (component, accepted) in [
        (format!("{}a", "é".repeat(127)), true),
        ("é".repeat(128), false),
    ] {
        let value = with_entries([entry("problem", &component, false)]);
        if accepted {
            assert!(validate_restore_manifest(&value, SID).is_ok());
        } else {
            refused(
                &value,
                "non_portable_component",
                &format!("problem/{component}"),
            );
        }
    }
}

#[test]
fn canonical_caseless_collisions_are_scoped_to_each_tree() {
    for (first, second) in [
        ("A.txt", "a.txt"),
        ("é", "e\u{301}"),
        ("ß", "ss"),
        ("ǅ", "ǆ"),
        ("K", "K"),
        ("a\u{301}\u{323}", "a\u{323}\u{301}"),
    ] {
        for tree in ["problem", "fetch", "submit"] {
            let value = with_entries([entry(tree, first, false), entry(tree, second, false)]);
            let later = if first < second { second } else { first };
            refused(&value, "entry_collision", &format!("{tree}/{later}"));
        }
        let value = with_entries([
            entry("problem", first, false),
            entry("fetch", second, false),
        ]);
        assert!(validate_restore_manifest(&value, SID).is_ok());
    }
    // Canonical folding is applied at each depth, with no compatibility folding.
    let value = with_entries([
        entry("problem", "a", true),
        entry("problem", "a/É", false),
        entry("problem", "a/e\u{301}", false),
    ]);
    refused(&value, "entry_collision", "problem/a/É");
    let value = with_entries([entry("problem", "①", false), entry("problem", "1", false)]);
    assert!(validate_restore_manifest(&value, SID).is_ok());
    let value = with_entries([entry("problem", "x", false), entry("problem", "x", false)]);
    refused(&value, "entry_collision", "problem/x");
    let value = with_entries([entry("problem", "x", true), entry("problem", "x", false)]);
    refused(&value, "entry_collision", "problem/x");
}

#[test]
fn parents_must_be_prior_directories_in_the_same_tree_with_exact_spelling() {
    let mut cases = Vec::new();
    let parent_file = with_entries([entry("problem", "a", false), entry("problem", "a/b", false)]);
    cases.push((parent_file, "problem/a/b"));
    let other_tree = with_entries([entry("problem", "a", true), entry("fetch", "a/b", false)]);
    cases.push((other_tree, "fetch/a/b"));
    let wrong_case = with_entries([entry("problem", "A", true), entry("problem", "a/b", false)]);
    cases.push((wrong_case, "problem/a/b"));
    let missing_ancestor = with_entries([
        entry("problem", "a/b", true),
        entry("problem", "a/b/c", false),
    ]);
    cases.push((missing_ancestor, "problem/a/b"));
    let mut late = fixture();
    late["entries"]
        .as_array_mut()
        .unwrap()
        .extend([entry("problem", "a/b", false), entry("problem", "a", true)]);
    cases.push((late, "problem/a/b"));
    for (value, location) in cases {
        refused(&value, "missing_parent_directory", location);
    }
    let value = with_entries([
        entry("problem", "a", true),
        entry("problem", "a/b", true),
        entry("problem", "a/b/c", false),
    ]);
    assert!(validate_restore_manifest(&value, SID).is_ok());
}

#[test]
fn directory_rules_and_source_hashes() {
    for (member, bad, reason) in [
        ("size", json!("1"), "directory_size"),
        ("size", json!(0), "invalid_size"),
        ("size", json!("00"), "invalid_size"),
        ("class", json!("sources"), "directory_class"),
        ("sha256", json!("a".repeat(64)), "directory_hash"),
        ("source_sha256", json!("a".repeat(64)), "directory_hash"),
    ] {
        let mut directory = entry("problem", "a", true);
        directory[member] = bad;
        refused(&with_entries([directory]), reason, "problem/a");
    }
    let value = with_entries([entry("problem", "a", true)]);
    assert!(validate_restore_manifest(&value, SID).is_ok());
    let mut file = entry("problem", "a", false);
    file["source_sha256"] = json!("a".repeat(64));
    refused(
        &with_entries([file]),
        "unexpected_source_sha256",
        "problem/a",
    );
    for tree in ["fetch", "submit"] {
        let value = with_entries([entry(tree, "problem.toml", false)]);
        assert!(validate_restore_manifest(&value, SID).is_ok());
    }
    let mut value = fixture();
    value["entries"][0]["tree"] = json!("fetch");
    value["entries"][0]["source_sha256"] = Value::Null;
    refused(&value, "missing_problem_metadata", "problem/problem.toml");
}

#[test]
fn identity_derivation_vocabularies_order_and_exec() {
    for (identity, directory) in [
        ("local:p", "p"),
        ("atcoder:abc400_a", "atcoder-abc400_a"),
        ("cses:1083", "cses-1083"),
    ] {
        let mut value = fixture();
        value["identity"] = json!(identity);
        value["dir"] = json!(directory);
        assert!(validate_restore_manifest(&value, SID).is_ok());
        value["dir"] = json!("other");
        refused(&value, "identity_directory_mismatch", "dir");
    }
    for class in CLASSES {
        for tree in ["problem", "fetch", "submit"] {
            let mut file = entry(tree, "a", false);
            file["class"] = json!(class);
            assert!(validate_restore_manifest(&with_entries([file]), SID).is_ok());
        }
    }
    for platform in ["unix", "windows"] {
        for exec in [false, true] {
            let mut value = fixture();
            value["platform"] = json!(platform);
            value["entries"][0]["exec"] = json!(exec);
            if platform == "windows" && exec {
                refused(&value, "invalid_windows_exec", "problem/problem.toml");
            } else {
                assert!(validate_restore_manifest(&value, SID).is_ok());
            }
        }
    }
    for other in [entry("problem", "a", false), entry("fetch", "a", false)] {
        let mut value = with_entries([other]);
        value["entries"].as_array_mut().unwrap().reverse();
        let location = format!(
            "{}/{}",
            value["entries"][1]["tree"].as_str().unwrap(),
            value["entries"][1]["path"].as_str().unwrap()
        );
        refused(&value, "invalid_entry_order", &location);
    }
}

#[test]
fn raw_reader_utf8_size_io_and_unknown_members() {
    let mut invalid_utf8 = FIXTURE.to_vec();
    let position = invalid_utf8.iter().position(|b| *b == b'p').unwrap();
    invalid_utf8[position] = 0xff;
    let error = decode_restore_manifest(invalid_utf8.as_slice(), SID).unwrap_err();
    assert_eq!(
        (error.reason, error.entry.as_str()),
        ("invalid_utf8", "manifest.json")
    );
    struct Unreadable;
    impl Read for Unreadable {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("unreadable"))
        }
    }
    assert_eq!(
        decode_restore_manifest(Unreadable, SID).unwrap_err().reason,
        "manifest_unreadable"
    );
    let mut value = fixture();
    value["unknown"] = json!("");
    value["entries"][0]["extension"] = json!({"future": [null, "value", 1]});
    let length = serde_json::to_vec(&value).unwrap().len();
    value["unknown"] = json!("x".repeat(BYTE_LIMIT - length));
    let mut bytes = serde_json::to_vec(&value).unwrap();
    assert_eq!(bytes.len(), BYTE_LIMIT);
    assert_eq!(
        decode_restore_manifest(bytes.as_slice(), SID).unwrap(),
        value
    );
    bytes.push(b' ');
    assert_eq!(
        decode_restore_manifest(bytes.as_slice(), SID)
            .unwrap_err()
            .reason,
        "manifest_too_large"
    );
    let mut reordered = serde_json::to_string(&fixture()).unwrap();
    // Object member order is not part of reader acceptance.
    reordered = reordered.replacen("{", "{\"future\":true,", 1);
    assert!(decode_restore_manifest(reordered.as_bytes(), SID).is_ok());
    let bytes = std::str::from_utf8(FIXTURE)
        .unwrap()
        .replace("local:p", "local:\\ud800");
    assert_eq!(
        decode_restore_manifest(bytes.as_bytes(), SID)
            .unwrap_err()
            .reason,
        "invalid_json"
    );
}

#[test]
fn structural_types_and_directory_name_are_checked_without_panics() {
    for root in [Value::Null, json!([]), json!(false), json!("manifest")] {
        refused(&root, "expected_object", "manifest.json");
    }
    for (pointer, bad, reason, location) in [
        ("/schema", json!(1.5), "invalid_schema", "schema"),
        ("/document", json!(1), "invalid_string", "document"),
        ("/entries", Value::Null, "invalid_entries", "entries"),
        ("/entries/0", Value::Null, "expected_object", "entries[0]"),
        ("/entries/0", json!([]), "expected_object", "entries[0]"),
        ("/entries/0/tree", json!(0), "invalid_string", "entries[0]"),
        (
            "/entries/0/path",
            json!(["a"]),
            "invalid_string",
            "entries[0]",
        ),
        (
            "/entries/0/kind",
            json!(true),
            "invalid_string",
            "problem/problem.toml",
        ),
    ] {
        let mut value = fixture();
        *value.pointer_mut(pointer).unwrap() = bad;
        refused(&value, reason, location);
    }
    for directory in [
        "other",
        "",
        "/snapshot",
        "p-20261123T101500123Z-ffffffffffffffff",
    ] {
        let value = fixture();
        let error = validate_restore_manifest(&value, directory).unwrap_err();
        assert_eq!(
            (error.reason, error.entry.as_str()),
            ("snapshot_mismatch", "snapshot")
        );
    }
    for snapshot in [
        "p-20260230T101500123Z-0123456789abcdef",
        "c-20261123T101500123Z-0123456789abcdef",
        "p-20261123T101500123Z-0123456789abcdeF",
        "p-x",
    ] {
        let mut value = fixture();
        value["snapshot"] = json!(snapshot);
        let error = validate_restore_manifest(&value, snapshot).unwrap_err();
        assert_eq!(
            (error.reason, error.entry.as_str()),
            ("invalid_snapshot", "snapshot")
        );
    }
}

#[test]
fn identity_grammar_boundaries_and_unicode_key_growth() {
    for (site, length, accepted) in [
        ("local", 64, true),
        ("local", 65, false),
        ("atcoder", 56, true),
        ("atcoder", 57, false),
        ("cses", 7, true),
        ("cses", 8, false),
    ] {
        let native = "1".repeat(length);
        let mut value = fixture();
        value["identity"] = json!(format!("{site}:{native}"));
        value["dir"] = json!(if site == "local" {
            native
        } else {
            format!("{site}-{native}")
        });
        if accepted {
            assert!(validate_restore_manifest(&value, SID).is_ok());
        } else {
            refused(&value, "invalid_identity", "identity");
        }
    }
    // The archive's identity byte cap is additional to the native-id grammar.
    for (length, reason) in [(256, "invalid_identity"), (257, "identity_too_long")] {
        let mut value = fixture();
        value["identity"] = json!(format!("local:{}", "p".repeat(length - 6)));
        refused(&value, reason, "identity");
    }
    let component = "ΐ".repeat(127);
    assert_eq!(component.len(), 254);
    assert!(crate::names::collision_key(&component).len() > 255);
    assert!(
        validate_restore_manifest(&with_entries([entry("problem", &component, false)]), SID)
            .is_ok()
    );
}

#[test]
fn layout_count_and_expanded_path_boundaries() {
    let names = [
        "site",
        "problem_id",
        "contest_id",
        "label",
        "contest_date_year",
    ];
    for count in [5, 6] {
        let mut value = fixture();
        let mut values: Vec<_> = names
            .iter()
            .map(|name| json!({"name": name, "value": "a"}))
            .collect();
        if count == 6 {
            values.push(json!({"name": "site", "value": "a"}));
        }
        value["layout"] = json!({"template": "a", "path": "a", "values": values});
        if count == 5 {
            assert!(validate_restore_manifest(&value, SID).is_ok());
        } else {
            refused(&value, "invalid_layout", "manifest.json");
        }
    }
    for last in [5, 6] {
        let components = [
            "a".repeat(255),
            "b".repeat(255),
            "c".repeat(255),
            "d".repeat(250),
            "e".repeat(last),
        ];
        let values: Vec<_> = names
            .iter()
            .zip(&components)
            .map(|(name, value)| json!({"name":name, "value":value}))
            .collect();
        let mut value = fixture();
        value["layout"] = json!({
            "template": "{site}/{problem_id}/{contest_id}/{label}/{contest_date_year}",
            "values": values, "path": components.join("/")
        });
        if last == 5 {
            assert!(validate_restore_manifest(&value, SID).is_ok());
        } else {
            refused(&value, "invalid_layout", "manifest.json");
        }
    }
}
