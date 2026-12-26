//! nthu synthetic replay through the CLI and workspace transactions.
use super::*;

#[test]
fn nthu_problem_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("nthu")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "https://acm.cs.nthu.edu.tw/problem/1001/";
    let request = "https://acm.cs.nthu.edu.tw/problem/1001/";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(request, 200, &html)]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "nthu:1001");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/nthu-1001"
        } else {
            "problems/nthu/1001"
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
        let status = f.json(&["status", "nthu-1001", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "nthu:1001");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "nthu-1001", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], request);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], request);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "nthu:1001", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], request);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], request);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/nthu/1001"
        } else {
            "problems/nthu-1001"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("nthu").exists());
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
fn partial_judge_is_rejected_before_publication() {
    for name in ["partial-judge-code", "partial-judge-header"] {
        let f = Fixture::new();
        f.replay(&super::qoj::corpus("nthu", name));
        let out = f.json(
            &[
                "fetch",
                "https://acm.cs.nthu.edu.tw/problem/1001/",
                "--json",
            ],
            12,
        );
        assert_eq!(out["problems"][0]["failure"]["class"], "unsupported");
        assert_eq!(out["problems"][0]["failure"]["reason"], "kind");
        assert_eq!(out["network"]["wire_requests"], 1);
        assert!(!f.path("problems/nthu-1001").exists());
        f.run(&["fsck"], 0);
    }
}
