//! Acepta el Reto publication, saved samples, cache and layout migration.
use super::*;

const URL: &str = "https://aceptaelreto.com/problem/statement.php?id=100";

fn body(name: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/sites/aceptaelreto")
            .join(name)
            .join("body-0.html"),
    )
    .unwrap()
}

#[test]
fn canonical_query_fetch_supports_cache_status_fsck_and_layout_migration() {
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(URL, 200, &body("ordinary"))]);
        let first = f.json(
            &[
                "fetch",
                "http://www.aceptaelreto.com/problem/statement.php?potw=1&id=100",
                "--json",
            ],
            0,
        );
        assert_eq!(first["selection"]["identity"], "aceptaelreto:100");
        assert_eq!(first["network"]["wire_requests"], 1);
        assert_eq!(first["problems"][0]["outcome"], "committed");
        let directory = if layout == "flat" {
            "problems/aceptaelreto-100"
        } else {
            "problems/aceptaelreto/100"
        };
        let original = fs::read_to_string(f.path(directory).join("problem.toml")).unwrap();
        let record: toml_edit::DocumentMut = original.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(URL));
        assert_eq!(record["problem"]["title"].as_str(), Some("Suma sintética"));
        assert_eq!(
            record["problem"]["limits"]["time_ms"].as_integer(),
            Some(2000)
        );
        assert_eq!(
            record["problem"]["limits"]["memory_bytes"].as_integer(),
            Some(67108864)
        );
        assert!(record.get("config").and_then(|c| c.get("io")).is_none());
        assert_eq!(
            fs::read(f.path(directory).join("tests/sample-1.in")).unwrap(),
            b"1 2\n"
        );
        assert_eq!(
            fs::read(f.path(directory).join("tests/sample-1.ans")).unwrap(),
            b"3\n"
        );
        let status = f.json(&["status", "aceptaelreto-100", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "aceptaelreto:100");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "aceptaelreto:100", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        assert_eq!(
            fs::read_to_string(f.path(directory).join("problem.toml")).unwrap(),
            original
        );
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "aceptaelreto-100", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
    }
}

#[test]
fn saved_static_statement_preserves_spaces_and_entities() {
    let f = Fixture::new();
    f.write("saved.html", body("canonical-bytes"));
    let report = f.json(
        &[
            "fetch",
            "https://aceptaelreto.com/pub/problems/v001/00/st/statements/Spanish/index.html",
            "--from-html",
            "saved.html",
            "--json",
        ],
        0,
    );
    assert_eq!(report["network"]["wire_requests"], 0);
    assert_eq!(report["selection"]["identity"], "aceptaelreto:100");
    assert_eq!(
        fs::read(f.path("problems/aceptaelreto-100/tests/sample-1.in")).unwrap(),
        b"  7 & 8 \n 9<10\n"
    );
    assert_eq!(
        fs::read(f.path("problems/aceptaelreto-100/tests/sample-1.ans")).unwrap(),
        "á ñ\n".as_bytes()
    );
    f.run(&["fsck"], 0);
}

#[test]
fn missing_markers_and_malformed_pairs_never_publish() {
    for (name, class, reason) in [
        ("unknown-id", "not_found", ""),
        ("no-markers", "unrecognized", "markers"),
        ("missing-sampleOut", "unrecognized", "markers"),
        ("two-pre-input", "parser_failure", "pairing"),
        ("empty-pre-output", "parser_failure", "pairing"),
    ] {
        let f = Fixture::new();
        f.replay(&[exchange(URL, 200, &body(name))]);
        let report = f.json(&["fetch", URL, "--json"], 12);
        assert_eq!(report["problems"][0]["failure"]["class"], class);
        assert_eq!(
            report["problems"][0]["failure"]["reason"]
                .as_str()
                .unwrap_or(""),
            reason
        );
        assert!(!f.path("problems/aceptaelreto-100").exists());
    }
}

#[test]
fn unsupported_urls_send_nothing() {
    for query in [
        "volumes.php?vol=1",
        "categories.php?cat=1",
        "statement.php?id=100&id=100",
        "statement.php?potw=1",
    ] {
        let f = Fixture::new();
        let report = f.json(
            &[
                "fetch",
                &format!("https://aceptaelreto.com/problem/{query}"),
                "--json",
            ],
            12,
        );
        assert_eq!(report["document"], "error");
        assert_eq!(report["class"], "site");
        for path in ["permit", ".cpforge/cache/http", "problems"] {
            assert!(!f.path(path).exists());
        }
    }
}
