//! Binary replay covers transaction ownership, reports and both layouts.
use super::*;

const URL: &str = "https://oj.uz/problem/view/APIO14_lamps";
const KEY: &str = "ojuz-APIO14_lamps";

fn corpus(name: &str) -> Vec<Value> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sites")
        .join("ojuz")
        .join(name);
    let doc: toml_edit::DocumentMut = fs::read_to_string(base.join("case.toml"))
        .unwrap()
        .parse()
        .unwrap();
    doc["exchange"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .map(|e| {
            let headers: Vec<_> = e["headers"]
                .as_array()
                .unwrap()
                .iter()
                .map(|h| {
                    let h = h.as_array().unwrap();
                    [
                        h.get(0).unwrap().as_str().unwrap(),
                        h.get(1).unwrap().as_str().unwrap(),
                    ]
                })
                .collect();
            let mut exchange = json!({
                "url": e["url"].as_str().unwrap(), "status": e["status"].as_integer().unwrap(),
                "conditional": false, "headers": headers,
            });
            let bytes = fs::read(base.join(e["body"].as_str().unwrap())).unwrap();
            match String::from_utf8(bytes) {
                Ok(body) => exchange["body"] = json!(body),
                Err(error) => exchange["body_bytes"] = json!(error.into_bytes()),
            }
            exchange
        })
        .collect()
}

fn bytes(exchange: &Value) -> Vec<u8> {
    if let Some(body) = exchange.get("body_bytes") {
        body.as_array()
            .unwrap()
            .iter()
            .map(|b| b.as_u64().unwrap() as u8)
            .collect()
    } else {
        exchange["body"].as_str().unwrap().as_bytes().to_vec()
    }
}
fn change_archive(exchange: &mut Value, comment: &[u8]) -> Vec<u8> {
    let mut data = bytes(exchange);
    let end = data.len();
    // A ZIP comment changes the asset without changing its samples.
    data[end - 2..].copy_from_slice(&(comment.len() as u16).to_le_bytes());
    data.extend_from_slice(comment);
    exchange.as_object_mut().unwrap().remove("body");
    exchange["body_bytes"] = json!(data);
    data
}
fn warning(report: &Value, kind: &str) -> bool {
    report["problems"][0]["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w["kind"] == kind)
}

#[test]
fn attachment_ownership_refetch_offline_and_layouts() {
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        let mut exchanges = corpus("plain-pairs");
        let original = bytes(&exchanges[1]);
        f.replay(&exchanges);
        let args = ["fetch", URL, "--json"];
        let output = f.run(&args, 0);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["network"]["wire_requests"], 2);
        assert_eq!(report["problems"][0]["attachment"], "attachments.zip");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("attachments.zip saved; cpf does not build graders.")
        );
        let dir = if layout == "flat" {
            f.path("problems").join(KEY)
        } else {
            f.path("problems").join("ojuz").join("APIO14_lamps")
        };
        assert_eq!(fs::read(dir.join("attachments.zip")).unwrap(), original);
        assert_eq!(fs::read(dir.join("tests/sample-1.in")).unwrap(), b"2\n");
        assert_eq!(fs::read(dir.join("tests/sample-2.ans")).unwrap(), b"100\n");
        let record = fs::read_to_string(dir.join("problem.toml")).unwrap();
        assert!(!record.contains("[check]"));
        assert!(!record.contains("attachments.zip"));
        let local = format!("{record}\n# local choice\n[check]\nkind='compare'\n");
        fs::write(dir.join("problem.toml"), &local).unwrap();
        f.replay(&exchanges);
        let same = f.json(&args, 0);
        assert_eq!(same["problems"][0]["outcome"], "unchanged");
        let mut revised = exchanges.clone();
        let changed_bytes = change_archive(&mut revised[1], b"new upstream revision");
        f.replay(&revised);
        let changed = f.json(&args, 0);
        assert_eq!(changed["problems"][0]["outcome"], "committed");
        assert_eq!(
            fs::read(dir.join("attachments.zip")).unwrap(),
            changed_bytes
        );
        let history = f.path(".cpforge/fetch").join(KEY).join(format!(
            "txn-{}.toml",
            changed["problems"][0]["txn"].as_str().unwrap()
        ));
        let history: toml_edit::DocumentMut = fs::read_to_string(history).unwrap().parse().unwrap();
        assert!(history.get("attachment_previous_txn").is_some());
        let files = history["file"].as_array_of_tables().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files.get(0).unwrap()["side"].as_str(), Some("attachment"));
        assert_eq!(files.get(0).unwrap()["role"].as_str(), Some("attachment"));
        let status = f.run(&["status", KEY, "--json"], 0);
        assert!(
            String::from_utf8_lossy(&status.stdout)
                .contains("downloaded attachment: attachments.zip")
        );
        // Reverting to an older version is still an edit, even when it is upstream again.
        fs::write(dir.join("attachments.zip"), &original).unwrap();
        change_archive(&mut exchanges[1], b"another upstream revision");
        f.replay(&exchanges);
        let kept = f.json(&args, 0);
        assert!(warning(&kept, "attachment_kept_edited"));
        assert_eq!(fs::read(dir.join("attachments.zip")).unwrap(), original);
        assert_eq!(fs::read_to_string(dir.join("problem.toml")).unwrap(), local);
        assert!(
            !fs::read_to_string(dir.join("tests.toml"))
                .unwrap()
                .contains("attachments.zip")
        );
        f.replay(&[]);
        assert_eq!(
            f.json(&["fetch", KEY, "--offline", "--json"], 0)["network"]["wire_requests"],
            0
        );
        f.run(&["fsck"], 0);
        let target = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", target, "--apply"], 0);
        f.run(&["layout", layout, "--apply"], 0);
        assert_eq!(fs::read(dir.join("attachments.zip")).unwrap(), original);
        assert_eq!(
            f.json(&["fetch", KEY, "--offline", "--json"], 0)["network"]["wire_requests"],
            0
        );
        f.run(&["fsck"], 0);
    }
}

#[test]
fn grader_and_unavailable_packages_keep_page_metadata_without_configuration() {
    for (name, saved, warning_kind) in [
        ("grader-0", true, "grader_task"),
        ("zip-404", false, "attachment_unavailable"),
        ("corrupt-zip", false, "attachment_unavailable"),
    ] {
        let f = Fixture::new();
        f.write(".cpforge/layout.toml", "schema=1\nlayout='flat'\n");
        let exchanges = corpus(name);
        f.replay(&exchanges);
        let report = f.json(&["fetch", URL, "--json"], 0);
        assert_eq!(report["network"]["wire_requests"], 2);
        assert_eq!(report["problems"][0]["outcome"], "committed");
        assert!(warning(&report, warning_kind));
        let dir = f.path("problems").join(KEY);
        assert_eq!(dir.join("attachments.zip").exists(), saved);
        if saved {
            assert_eq!(
                fs::read(dir.join("attachments.zip")).unwrap(),
                bytes(&exchanges[1])
            );
        }
        let record = fs::read_to_string(dir.join("problem.toml")).unwrap();
        assert!(record.contains("Two Lamps"));
        assert!(record.contains("1500"));
        assert!(!record.contains("[check]"));
        assert!(!dir.join("tests/sample-1.in").exists());
        f.replay(&[]);
        f.run(&["fsck"], 0);
    }
}

#[test]
fn occupied_asset_names_are_kept_and_never_claimed() {
    for directory in [false, true] {
        let f = Fixture::new();
        f.write(".cpforge/layout.toml", "schema=1\nlayout='flat'\n");
        f.replay(&corpus("ordinary"));
        f.json(&["fetch", URL, "--json"], 0);
        let asset = f.path("problems").join(KEY).join("attachments.zip");
        if directory {
            fs::create_dir(&asset).unwrap();
        } else {
            fs::write(&asset, b"user-owned archive").unwrap();
        }
        f.replay(&corpus("plain-pairs"));
        let kept = f.json(&["fetch", URL, "--json"], 0);
        assert!(warning(&kept, "attachment_kept_edited"));
        if directory {
            assert!(asset.is_dir());
        } else {
            assert_eq!(fs::read(&asset).unwrap(), b"user-owned archive");
        }
        let records = f.path(".cpforge/fetch").join(KEY);
        for entry in fs::read_dir(records).unwrap() {
            let text = fs::read_to_string(entry.unwrap().path()).unwrap();
            assert!(!text.contains("role = \"attachment\""));
        }
        f.replay(&[]);
        f.run(&["fsck"], 0);
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn fsck_recovers_attachment_creation_and_owned_replacement() {
    for create in [true, false] {
        let f = Fixture::new();
        f.write(".cpforge/layout.toml", "schema=1\nlayout='flat'\n");
        let mut exchanges = corpus("plain-pairs");
        if !create {
            f.replay(&exchanges);
            f.json(&["fetch", URL, "--json"], 0);
        }
        let expected = change_archive(&mut exchanges[1], b"recovered revision");
        f.replay(&exchanges);
        let point = if create {
            "fetch.problem_published"
        } else {
            "fetch.files_published"
        };
        let args = ["fetch", URL, "--json"];
        let output = f.collect_child(
            f.command(&args)
                .env("CPF_STORAGE_CRASH_AT", point)
                .spawn()
                .unwrap(),
            &args,
        );
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(&format!("CPF-CRASH-AT {point}")));
        f.replay(&[]);
        f.run(&["fsck", "--apply"], 0);
        let cached = f.json(&["fetch", KEY, "--offline", "--json"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let dir = f.path("problems").join(KEY);
        assert_eq!(fs::read(dir.join("attachments.zip")).unwrap(), expected);
        assert_eq!(fs::read(dir.join("tests/sample-2.in")).unwrap(), b"10\n");
        assert!(
            !f.path(".cpforge/fetch")
                .join(KEY)
                .join("journal.toml")
                .exists()
        );
        f.run(&["fsck"], 0);
    }
}

#[test]
fn maximum_native_id_roundtrips_through_key_readers_and_both_layouts() {
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        let id = format!("A{}", "x".repeat(63));
        let key = format!("ojuz-{id}");
        let url = format!("https://oj.uz/problem/view/{id}");
        let mut exchanges = corpus("ordinary");
        exchanges[0]["url"] = json!(url);
        f.replay(&exchanges);
        let first = f.json(&["fetch", &url, "--json"], 0);
        assert_eq!(first["problems"][0]["identity"], format!("ojuz:{id}"));
        f.replay(&[]);
        assert_eq!(
            f.json(&["fetch", &key, "--offline", "--json"], 0)["network"]["wire_requests"],
            0
        );
        assert_eq!(
            f.json(&["status", &key, "--json"], 0)["problems"][0]["problem"],
            format!("ojuz:{id}")
        );
        let target = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", target, "--apply"], 0);
        assert_eq!(
            f.json(&["fetch", &key, "--offline", "--json"], 0)["network"]["wire_requests"],
            0
        );
        f.run(&["fsck"], 0);
    }
}
