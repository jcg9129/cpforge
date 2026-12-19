//! USACO one-page replay through the CLI and workspace transactions.
use super::*;

#[test]
fn usaco_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("usaco")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "https://usaco.org/index.php?page=viewproblem2&cpid=1444";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(url, 200, &html)]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "usaco:1444");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/usaco-1444"
        } else {
            "problems/usaco/1444"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"17 4\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"21\n");
        assert_eq!(fs::read(tests.join("sample-2.in")).unwrap(), b"9 8\n");
        assert_eq!(fs::read(tests.join("sample-2.ans")).unwrap(), b"17\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Round Paths"));
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(url));
        assert_eq!(fetched["problems"][0]["provenance"]["url"], url);
        assert_eq!(fetched["problems"][0]["provenance"]["final_url"], url);
        let status = f.json(&["status", "usaco-1444", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "usaco:1444");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "usaco-1444", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "usaco:1444", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/usaco/1444"
        } else {
            "problems/usaco-1444"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("usaco").exists());
        }
        for args in [
            vec!["fetch", url, "--only", "A", "--json"],
            vec!["fetch", url, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}
