//! Eolymp embedded JSON replay through the CLI and workspace transactions.
use super::*;

#[test]
fn eolymp_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("eolymp")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "https://eolymp.com/problems/73";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[
            exchange(url, 200, &html),
            exchange(
                "https://eolympusercontent.com/files/pebbles1.txt",
                200,
                "17 24\r\n",
            ),
            exchange("https://eolympusercontent.com/objects/65", 200, "41"),
        ]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "eolymp:73");
        assert_eq!(fetched["network"]["wire_requests"], 3);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/eolymp-73"
        } else {
            "problems/eolymp/73"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"17 24\r\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"41");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Synthetic Pebbles"));
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(url));
        assert_eq!(fetched["problems"][0]["provenance"]["url"], url);
        assert_eq!(fetched["problems"][0]["provenance"]["final_url"], url);
        let status = f.json(&["status", "eolymp-73", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "eolymp:73");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "eolymp-73", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "eolymp:73", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/eolymp/73"
        } else {
            "problems/eolymp-73"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("eolymp").exists());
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
fn eolymp_sample_failure_publishes_nothing_and_compete_sends_nothing() {
    let f = Fixture::new();
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/sites/eolymp/ordinary/body-0.html"),
    )
    .unwrap();
    let url = "https://eolymp.com/problems/73";
    f.replay(&[
        exchange(url, 200, &html),
        exchange(
            "https://eolympusercontent.com/files/pebbles1.txt",
            404,
            "missing",
        ),
    ]);
    let failed = f.json(&["fetch", url, "--json"], 12);
    assert_eq!(failed["network"]["wire_requests"], 2);
    assert_eq!(failed["problems"][0]["failure"]["class"], "parser_failure");
    assert_eq!(failed["problems"][0]["failure"]["reason"], "pairing");
    assert!(!f.path("problems/eolymp/73").exists());
    assert!(!f.path("problems/eolymp-73").exists());
    f.replay(&[]);
    let unsupported = f.json(
        &[
            "fetch",
            "https://eolymp.com/compete/42/problem/73",
            "--json",
        ],
        12,
    );
    assert_eq!(unsupported["network"]["wire_requests"], 0);
}
