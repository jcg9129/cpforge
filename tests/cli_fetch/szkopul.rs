//! Szkopuł Polish HTML replay through the CLI and workspace transactions.
use super::*;

#[test]
fn szkopul_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("szkopul")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    let url =
        "https://szkopul.edu.pl/problemset/problem/Yb04CMWb5dkJbro4Hhmexx_E/site/?key=statement";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        let mut response = exchange(url, 200, &html);
        response["request_language"] = json!("pl");
        f.replay(&[response]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(
            fetched["selection"]["identity"],
            "szkopul:Yb04CMWb5dkJbro4Hhmexx_E"
        );
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/szkopul-Yb04CMWb5dkJbro4Hhmexx_E"
        } else {
            "problems/szkopul/Yb04CMWb5dkJbro4Hhmexx_E"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"7 13 \n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"20\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Syntetyczni narciarze"));
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(url));
        assert_eq!(fetched["problems"][0]["provenance"]["url"], url);
        assert_eq!(fetched["problems"][0]["provenance"]["final_url"], url);
        let status = f.json(&["status", "szkopul-Yb04CMWb5dkJbro4Hhmexx_E", "--json"], 0);
        assert_eq!(
            status["problems"][0]["problem"],
            "szkopul:Yb04CMWb5dkJbro4Hhmexx_E"
        );
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(
            &[
                "fetch",
                "szkopul-Yb04CMWb5dkJbro4Hhmexx_E",
                "--offline",
                "--json",
            ],
            0,
        );
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(
            &[
                "fetch",
                "szkopul:Yb04CMWb5dkJbro4Hhmexx_E",
                "--offline",
                "--json",
            ],
            0,
        );
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/szkopul/Yb04CMWb5dkJbro4Hhmexx_E"
        } else {
            "problems/szkopul-Yb04CMWb5dkJbro4Hhmexx_E"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("szkopul").exists());
        }
        for args in [
            vec!["fetch", url, "--only", "A", "--json"],
            vec!["fetch", url, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}
