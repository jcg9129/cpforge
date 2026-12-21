//! zerojudge synthetic replay through the CLI and workspace transactions.
use super::*;

#[test]
fn zerojudge_problem_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("zerojudge")
            .join("ordinary")
            .join("body-0.json"),
    )
    .unwrap();
    let url = "https://zerojudge.tw/ShowProblem?problemid=b321";
    let request = "https://zerojudge.tw/ShowProblem.api?problemid=b321";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(request, 200, &html)]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "zerojudge:b321");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/zerojudge-b321"
        } else {
            "problems/zerojudge/b321"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"30 70\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"100\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Synthetic Totals"));
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(url));
        assert_eq!(fetched["problems"][0]["provenance"]["url"], request);
        assert_eq!(fetched["problems"][0]["provenance"]["final_url"], request);
        let status = f.json(&["status", "zerojudge-b321", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "zerojudge:b321");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "zerojudge-b321", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], request);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], request);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "zerojudge:b321", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], request);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], request);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/zerojudge/b321"
        } else {
            "problems/zerojudge-b321"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("zerojudge").exists());
        }
        for args in [
            vec!["fetch", url, "--only", "A", "--json"],
            vec!["fetch", url, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}
