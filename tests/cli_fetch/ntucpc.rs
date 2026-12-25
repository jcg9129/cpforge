//! ntucpc synthetic replay through the CLI and workspace transactions.
use super::*;

#[test]
fn ntucpc_problem_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("ntucpc")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "https://oj.ntucpc.org/contests/12/problems/1001";
    let request = "https://oj.ntucpc.org/problems/1001";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(request, 200, &html)]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "ntucpc:1001");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/ntucpc-1001"
        } else {
            "problems/ntucpc/1001"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"8 13\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"21\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("[Tutorial] 合成加法"));
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(request));
        assert_eq!(fetched["problems"][0]["provenance"]["url"], request);
        assert_eq!(fetched["problems"][0]["provenance"]["final_url"], request);
        let status = f.json(&["status", "ntucpc-1001", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "ntucpc:1001");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "ntucpc-1001", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], request);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], request);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "ntucpc:1001", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], request);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], request);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/ntucpc/1001"
        } else {
            "problems/ntucpc-1001"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("ntucpc").exists());
        }
        for args in [
            vec!["fetch", url, "--only", "A", "--json"],
            vec!["fetch", url, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}

const CONTEST: &str = "https://oj.ntucpc.org/contests/12";

fn member(number: &str) -> Vec<Value> {
    let mut exchanges = super::qoj::corpus("ntucpc", "ordinary");
    let exchange = &mut exchanges[0];
    exchange["url"] = json!(format!("https://oj.ntucpc.org/problems/{number}"));
    let bytes: Vec<u8> = serde_json::from_value(exchange["body_bytes"].clone()).unwrap();
    exchange["body_bytes"] = json!(
        String::from_utf8(bytes)
            .unwrap()
            .replace("1001 .", &format!("{number} ."))
            .into_bytes()
    );
    exchanges
}

#[test]
fn contest_only_membership_offline_refetch_and_layouts() {
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        let mut exchanges = super::qoj::corpus("ntucpc", "contest");
        exchanges.extend(member("1001"));
        exchanges.extend(member("1003"));
        f.replay(&exchanges);
        let fetched = f.json(
            &[
                "fetch", CONTEST, "--only", "C", "--only", "A", "--only", "C", "--json",
            ],
            0,
        );
        assert_eq!(fetched["selection"]["identity"], "ntucpc:12");
        assert_eq!(fetched["selection"]["members"], 2);
        assert_eq!(fetched["network"]["wire_requests"], 3);
        assert_eq!(fetched["problems"][0]["identity"], "ntucpc:1001");
        assert_eq!(fetched["problems"][1]["identity"], "ntucpc:1003");
        let contest = if layout == "flat" {
            "contests/ntucpc-12"
        } else {
            "contests/ntucpc/12"
        };
        let doc: toml_edit::DocumentMut = fs::read_to_string(f.path(contest).join("contest.toml"))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(doc["contest"]["url"].as_str(), Some(CONTEST));
        let members = doc["problem"].as_array_of_tables().unwrap();
        assert_eq!(members.len(), 2);
        assert_eq!(members.get(0).unwrap()["label"].as_str(), Some("A"));
        assert_eq!(members.get(1).unwrap()["label"].as_str(), Some("C"));
        assert_eq!(
            f.json(&["status", "ntucpc-12/A", "--json"], 0)["problems"][0]["problem"],
            "ntucpc:1001"
        );
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(
            &[
                "fetch",
                "contest:ntucpc-12",
                "--only",
                "C",
                "--offline",
                "--json",
            ],
            0,
        );
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["selection"]["members"], 1);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        // The cached task list has three tasks; B was never fetched, so select
        // the two members whose pages are cached.
        let cached = f.json(
            &[
                "fetch",
                "contest:ntucpc-12",
                "--only",
                "A",
                "--only",
                "C",
                "--offline",
                "--json",
            ],
            0,
        );
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["selection"]["members"], 2);
        f.run(&["fsck"], 0);
    }
}

#[test]
fn selection_bound_and_unknown_label_stop_after_enumeration() {
    for only in [None, Some("missing")] {
        let f = Fixture::new();
        f.replay(&super::qoj::corpus("ntucpc", "contest-51"));
        let args = if let Some(label) = only {
            vec!["fetch", CONTEST, "--only", label, "--json"]
        } else {
            vec!["fetch", CONTEST, "--json"]
        };
        let mut command = f.command(&args);
        command.env("CPF_HTTP_LOG", f.path("http.jsonl"));
        f.run_command(command, &args, 2);
        assert_eq!(
            fs::read_to_string(f.path("http.jsonl"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        assert!(!f.path("problems").exists());
        assert!(!f.path("contests").exists());
    }
    let f = Fixture::new();
    let mut exchanges = super::qoj::corpus("ntucpc", "contest-51");
    exchanges.extend(member("1"));
    f.replay(&exchanges);
    let fetched = f.json(&["fetch", CONTEST, "--only", "AAA", "--json"], 0);
    assert_eq!(fetched["selection"]["members"], 1);
    assert_eq!(fetched["network"]["wire_requests"], 2);
}

#[test]
fn member_failure_placeholders_use_shared_selection_rules() {
    let f = Fixture::new();
    let mut exchanges = super::qoj::corpus("ntucpc", "contest");
    exchanges.extend(super::qoj::corpus("ntucpc", "http-404"));
    f.replay(&exchanges);
    let fetched = f.json(
        &[
            "fetch",
            CONTEST,
            "--only",
            "A",
            "--create-on-failure",
            "--json",
        ],
        9,
    );
    assert_eq!(fetched["network"]["wire_requests"], 2);
    assert_eq!(fetched["problems"][0]["failure"]["class"], "not_found");
    assert_eq!(fetched["problems"][0]["placeholder"], "created");
    assert!(f.path("problems/ntucpc-1001/problem.toml").is_file());
    f.run(&["fsck"], 0);
}
