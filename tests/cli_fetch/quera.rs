//! Quera Next.js Markdown replay through the CLI and workspace transactions.
use super::*;

#[test]
fn quera_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("quera")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "https://quera.org/problemset/368743";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(url, 200, &html)]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "quera:368743");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/quera-368743"
        } else {
            "problems/quera/368743"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"20 31\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"51\n");
        assert_eq!(fs::read(tests.join("sample-2.in")).unwrap(), b"3 8\n");
        assert_eq!(fs::read(tests.join("sample-2.ans")).unwrap(), b"11\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Synthetic Balance"));
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(url));
        assert_eq!(fetched["problems"][0]["provenance"]["url"], url);
        assert_eq!(fetched["problems"][0]["provenance"]["final_url"], url);
        let status = f.json(&["status", "quera-368743", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "quera:368743");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "quera-368743", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "quera:368743", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/quera/368743"
        } else {
            "problems/quera-368743"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("quera").exists());
        }
        for args in [
            vec!["fetch", url, "--only", "A", "--json"],
            vec!["fetch", url, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}
