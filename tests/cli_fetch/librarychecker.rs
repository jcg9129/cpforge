//! Binary replay covers transaction ownership, reports and both layouts.
use super::*;

const URL: &str = "https://judge.yosupo.jp/problem/a_plus_b";
const KEY: &str = "librarychecker-a_plus_b";

fn corpus(name: &str) -> Vec<Value> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sites")
        .join("librarychecker")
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

#[test]
fn checker_refetch_configuration_reports_cache_status_and_layouts() {
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        let mut exchanges = corpus("ordinary");
        let checker = exchanges.last().unwrap()["body"]
            .as_str()
            .unwrap()
            .to_owned();
        f.replay(&exchanges);
        let args = ["fetch", URL, "--json"];
        let output = f.run(&args, 0);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["network"]["wire_requests"], 7);
        assert_eq!(report["problems"][0]["checker"], "checker.cpp");
        assert_eq!(report["problems"][0]["outcome"], "committed");
        let expected_hint = "checker.cpp downloaded (testlib). To use it, add to problem.toml:\n[check]\nkind = \"checker\"\nchecker = { sources = [\"checker.cpp\"], support_files = [\"testlib.h\"], language = \"cpp\", profile = \"testlib\" }\nand put your testlib.h next to it.\n";
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .ends_with(expected_hint)
        );
        let dir = if layout == "flat" {
            f.path("problems").join(KEY)
        } else {
            f.path("problems").join("librarychecker").join("a_plus_b")
        };
        assert_eq!(
            fs::read(dir.join("tests").join("sample-1.ans")).unwrap(),
            b"3"
        );
        assert_eq!(
            fs::read(dir.join("tests").join("sample-2.in")).unwrap(),
            b"\r\n4 5\r\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("checker.cpp")).unwrap(),
            checker
        );
        let record = fs::read_to_string(dir.join("problem.toml")).unwrap();
        assert!(!record.contains("[check]"));
        let check = "\n# local checker settings\n[check]\nkind = 'compare'\n";
        fs::write(dir.join("problem.toml"), format!("{record}{check}")).unwrap();
        f.replay(&exchanges);
        let identical = f.json(&args, 0);
        assert_eq!(identical["problems"][0]["outcome"], "unchanged");
        assert_eq!(identical["problems"][0]["checker"], "checker.cpp");
        exchanges.last_mut().unwrap()["body"] = json!("// upstream changed\n");
        f.replay(&exchanges);
        let changed = f.json(&args, 0);
        assert_eq!(changed["problems"][0]["outcome"], "committed");
        assert_eq!(
            fs::read_to_string(dir.join("checker.cpp")).unwrap(),
            "// upstream changed\n"
        );
        let history = f.path(".cpforge").join("fetch").join(KEY).join(format!(
            "txn-{}.toml",
            changed["problems"][0]["txn"].as_str().unwrap()
        ));
        let history: toml_edit::DocumentMut = fs::read_to_string(history).unwrap().parse().unwrap();
        assert!(history.get("checker_previous_txn").is_some());
        let files = history["file"].as_array_of_tables().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files.get(0).unwrap()["role"].as_str(), Some("checker"));
        // Reverting to older downloaded bytes is still a user edit.
        fs::write(dir.join("checker.cpp"), &checker).unwrap();
        exchanges.last_mut().unwrap()["body"] = json!("// another upstream change\n");
        f.replay(&exchanges);
        let kept = f.json(&args, 0);
        assert_eq!(kept["problems"][0]["checker"], "checker.cpp");
        assert!(
            kept["problems"][0]["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w["kind"] == "checker_kept_edited")
        );
        assert_eq!(
            fs::read_to_string(dir.join("checker.cpp")).unwrap(),
            checker
        );
        assert_eq!(
            fs::read_to_string(dir.join("problem.toml")).unwrap(),
            format!("{record}{check}")
        );
        let catalog = fs::read_to_string(dir.join("tests.toml")).unwrap();
        assert!(!catalog.contains("checker"));
        f.replay(&[]);
        let cached = f.json(&["fetch", KEY, "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        let status = f.json(&["status", KEY, "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "librarychecker:a_plus_b");
        f.run(&["fsck"], 0);
        let target = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", target, "--apply"], 0);
        f.run(&["layout", layout, "--apply"], 0);
        assert_eq!(
            fs::read_to_string(dir.join("checker.cpp")).unwrap(),
            checker
        );
        assert_eq!(
            f.json(&["fetch", KEY, "--offline", "--json"], 0)["network"]["wire_requests"],
            0
        );
        f.run(&["fsck"], 0);
        // A single missing logical response must fail without publication.
        let cache = f.path(".cpforge").join("cache").join("http");
        let entry = fs::read_dir(cache).unwrap().next().unwrap().unwrap().path();
        fs::remove_file(entry).unwrap();
        let miss = f.json(&["fetch", KEY, "--offline", "--json"], 12);
        assert_eq!(miss["problems"][0]["failure"]["class"], "offline_miss");
        assert_eq!(miss["network"]["wire_requests"], 0);
    }
}

#[test]
fn integrity_failures_publish_nothing_and_unsupported_paths_send_nothing() {
    for name in [
        "integrity-mismatch",
        "example-404",
        "api-404",
        "missing-member",
        "unpaired-input",
    ] {
        let f = Fixture::new();
        f.replay(&corpus(name));
        let failed = f.json(&["fetch", URL, "--json"], 12);
        assert_eq!(failed["problems"][0]["outcome"], "failed");
        assert!(!f.path("problems").join(KEY).exists());
        assert!(
            !f.path("problems")
                .join("librarychecker")
                .join("a_plus_b")
                .exists()
        );
    }
    let f = Fixture::new();
    f.replay(&[]);
    f.run(
        &[
            "fetch",
            "https://judge.yosupo.jp/problems/a_plus_b",
            "--json",
        ],
        12,
    );
}

#[test]
fn unavailable_checker_still_commits_samples_without_configuration() {
    for name in ["checker-404", "checker-over-cap", "checker-not-utf8"] {
        let f = Fixture::new();
        f.write(".cpforge/layout.toml", "schema=1\nlayout='flat'\n");
        f.replay(&corpus(name));
        let report = f.json(&["fetch", URL, "--json"], 0);
        assert_eq!(report["problems"][0]["outcome"], "committed");
        assert_eq!(report["network"]["wire_requests"], 7);
        assert!(
            report["problems"][0]["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w["kind"] == "checker_unavailable")
        );
        assert!(report["problems"][0].get("checker").is_none());
        let dir = f.path("problems").join(KEY);
        assert!(!dir.join("checker.cpp").exists());
        assert_eq!(
            fs::read(dir.join("tests").join("sample-1.ans")).unwrap(),
            b"3"
        );
        assert!(
            !fs::read_to_string(dir.join("problem.toml"))
                .unwrap()
                .contains("[check]")
        );
        f.replay(&[]);
        f.run(&["fsck"], 0);
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn fsck_recovers_checker_publication_with_the_sample_commit_marker() {
    for create in [true, false] {
        let f = Fixture::new();
        f.write(".cpforge/layout.toml", "schema=1\nlayout='flat'\n");
        let mut exchanges = corpus("ordinary");
        if !create {
            f.replay(&exchanges);
            f.json(&["fetch", URL, "--json"], 0);
        }
        exchanges.last_mut().unwrap()["body"] = json!("// recovered checker\n");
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
        assert_eq!(
            fs::read_to_string(dir.join("checker.cpp")).unwrap(),
            "// recovered checker\n"
        );
        assert_eq!(
            fs::read(dir.join("tests").join("sample-1.ans")).unwrap(),
            b"3"
        );
        assert!(
            !f.path(".cpforge")
                .join("fetch")
                .join(KEY)
                .join("journal.toml")
                .exists()
        );
        f.run(&["fsck"], 0);
    }
}
