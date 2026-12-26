//! HackerRank HTML replay through the CLI and workspace transactions.
use super::*;

#[test]
fn hackerrank_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("hackerrank")
            .join("stdin-function")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "https://www.hackerrank.com/challenges/synthetic-table/problem";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(url, 200, &html)]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(
            fetched["selection"]["identity"],
            "hackerrank:synthetic-table"
        );
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/hackerrank-synthetic-table"
        } else {
            "problems/hackerrank/synthetic-table"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(
            fs::read(tests.join("sample-1.in")).unwrap(),
            b"red blue\n7\n"
        );
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"done  \n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Synthetic Table"));
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(url));
        assert_eq!(fetched["problems"][0]["provenance"]["url"], url);
        assert_eq!(fetched["problems"][0]["provenance"]["final_url"], url);
        let status = f.json(&["status", "hackerrank-synthetic-table", "--json"], 0);
        assert_eq!(
            status["problems"][0]["problem"],
            "hackerrank:synthetic-table"
        );
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(
            &["fetch", "hackerrank-synthetic-table", "--offline", "--json"],
            0,
        );
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(
            &["fetch", "hackerrank:synthetic-table", "--offline", "--json"],
            0,
        );
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/hackerrank/synthetic-table"
        } else {
            "problems/hackerrank-synthetic-table"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("hackerrank").exists());
        }
        for args in [
            vec!["fetch", url, "--only", "A", "--json"],
            vec!["fetch", url, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}
