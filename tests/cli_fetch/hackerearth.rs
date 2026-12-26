//! HackerEarth HTML replay through the CLI and workspace transactions.
use super::*;

#[test]
fn hackerearth_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("hackerearth")
            .join("ordinary")
            .join("body-1.html"),
    )
    .unwrap();
    let url = "https://www.hackerearth.com/problem/algorithm/synthetic-sum/";
    let practice = "https://www.hackerearth.com/practice/arbitrary/topic/sub/practice-problems/algorithm/synthetic-sum/";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[
            json!({"url":url,"conditional":false,"status":307,"headers":[["location",practice]],"body":""}),
            exchange(practice, 200, &html),
        ]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(
            fetched["selection"]["identity"],
            "hackerearth:synthetic-sum"
        );
        assert_eq!(fetched["network"]["wire_requests"], 2);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/hackerearth-synthetic-sum"
        } else {
            "problems/hackerearth/synthetic-sum"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"7 11\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"18\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Synthetic Sum"));
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(url));
        assert_eq!(fetched["problems"][0]["provenance"]["url"], url);
        assert_eq!(fetched["problems"][0]["provenance"]["final_url"], practice);
        let status = f.json(&["status", "hackerearth-synthetic-sum", "--json"], 0);
        assert_eq!(
            status["problems"][0]["problem"],
            "hackerearth:synthetic-sum"
        );
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(
            &["fetch", "hackerearth-synthetic-sum", "--offline", "--json"],
            0,
        );
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], practice);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(
            &["fetch", "hackerearth:synthetic-sum", "--offline", "--json"],
            0,
        );
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], practice);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/hackerearth/synthetic-sum"
        } else {
            "problems/hackerearth-synthetic-sum"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("hackerearth").exists());
        }
        for args in [
            vec!["fetch", url, "--only", "A", "--json"],
            vec!["fetch", url, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}
