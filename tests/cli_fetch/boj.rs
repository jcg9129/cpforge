//! Baekjoon HTML replay through the CLI and workspace transactions.
use super::*;

#[test]
fn boj_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("boj")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "https://acmicpc.net/problem/1000";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(url, 200, &html)]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "boj:1000");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/boj-1000"
        } else {
            "problems/boj/1000"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"13 29\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"42\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Synthetic Sum"));
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(url));
        assert_eq!(fetched["problems"][0]["provenance"]["url"], url);
        assert_eq!(fetched["problems"][0]["provenance"]["final_url"], url);
        let status = f.json(&["status", "boj-1000", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "boj:1000");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "boj-1000", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "boj:1000", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/boj/1000"
        } else {
            "problems/boj-1000"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("boj").exists());
        }
        for args in [
            vec!["fetch", url, "--only", "A", "--json"],
            vec!["fetch", url, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}

#[test]
fn smoke_ceiling_stops_a_redirect_before_the_next_wire_request() {
    for (limit, wire) in [("1", 1), ("invalid", 0)] {
        let f = Fixture::new();
        f.write(".cpforge/layout.toml", "schema=1\nlayout='site'\n");
        let url = "https://acmicpc.net/problem/1000";
        if wire == 1 {
            f.replay(&[json!({"url":url,"conditional":false,"status":302,
                "headers":[["Location","/problem/1000?lang=en"]],"body":""})]);
        }
        let args = ["fetch", url, "--json"];
        let mut command = f.command(&args);
        let log = f.path("transport.jsonl");
        command
            .env("CPF_HTTP_SMOKE_BUDGET", limit)
            .env("CPF_HTTP_LOG", &log);
        let output = f.run_command(command, &args, 12);
        let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(doc["network"]["wire_requests"], wire);
        assert_eq!(doc["problems"][0]["failure"]["reason"], "budget");
        let records = fs::read_to_string(log).unwrap_or_default();
        assert_eq!(records.lines().count(), wire as usize);
        assert!(!f.path("problems/boj/1000").join("problem.toml").exists());
    }
}
