//! nzoi synthetic replay through the CLI and workspace transactions.
use super::*;

#[test]
fn nzoi_problem_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("nzoi")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "https://train.nzoi.org.nz/problems/1040";
    let request = "https://train.nzoi.org.nz/problems/1040";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(request, 200, &html)]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "nzoi:1040");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/nzoi-1040"
        } else {
            "problems/nzoi/1040"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"3 4\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"7\n");
        assert_eq!(fs::read(tests.join("sample-2.in")).unwrap(), b"10 20\n");
        assert_eq!(fs::read(tests.join("sample-2.ans")).unwrap(), b"30\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Lantern Counting"));
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(url));
        assert_eq!(fetched["problems"][0]["provenance"]["url"], request);
        assert_eq!(fetched["problems"][0]["provenance"]["final_url"], request);
        let status = f.json(&["status", "nzoi-1040", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "nzoi:1040");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "nzoi-1040", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], request);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], request);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "nzoi:1040", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], request);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], request);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/nzoi/1040"
        } else {
            "problems/nzoi-1040"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("nzoi").exists());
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
fn nzoi_contest_and_other_paths_send_nothing() {
    for url in [
        "https://train.nzoi.org.nz/contests/176",
        "https://train.nzoi.org.nz/contests/176/problems/1532",
        "https://train.nzoi.org.nz/problems/1040/submit",
        "https://train.nzoi.org.nz/problems/1040/files",
        "https://train.nzoi.org.nz/problems",
        "https://train.nzoi.org.nz/accounts/sign_in",
        "https://train.nzoi.org.nz/upcoming",
        "https://train.nzoi.org.nz/past",
    ] {
        let f = Fixture::new();
        let report = f.json(&["fetch", url, "--json"], 12);
        assert_eq!(report["document"], "error", "{url}");
        assert_eq!(report["class"], "site", "{url}");
        for path in ["permit", ".cpforge/cache/http", "problems"] {
            assert!(!f.path(path).exists(), "{url}: {path}");
        }
    }
}
