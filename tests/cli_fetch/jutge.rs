//! Jutge translations, saved pages and the shared publication/layout pipeline.
use super::*;

const URL: &str = "https://jutge.org/problems/P10047_en";
const CATALAN: &str = "https://jutge.org/problems/P10047_ca";

fn body(name: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/sites/jutge")
            .join(name)
            .join("body-0.html"),
    )
    .unwrap()
}

#[test]
fn translations_update_one_identity_and_refetch_the_recorded_language_in_both_layouts() {
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(URL, 200, &body("ordinary"))]);
        let first = f.json(&["fetch", "jutge:P10047", "--json"], 0);
        assert_eq!(first["selection"]["identity"], "jutge:P10047");
        assert_eq!(first["selection"]["url"], URL);
        assert_eq!(first["network"]["wire_requests"], 1);
        assert_eq!(first["problems"][0]["outcome"], "committed");
        let directory = if layout == "flat" {
            "problems/jutge-P10047"
        } else {
            "problems/jutge/P10047"
        };
        let original: toml_edit::DocumentMut =
            fs::read_to_string(f.path(directory).join("problem.toml"))
                .unwrap()
                .parse()
                .unwrap();
        assert_eq!(original["problem"]["url"].as_str(), Some(URL));
        assert_eq!(
            original["problem"]["title"].as_str(),
            Some("Suma sintètica")
        );
        assert!(original["problem"].get("limits").is_none());
        assert!(original.get("config").and_then(|c| c.get("io")).is_none());
        for (ordinal, input, answer) in [(1, "1 2\n", "3\n"), (2, "4 7\n", "11\n")] {
            assert_eq!(
                fs::read(f.path(directory).join(format!("tests/sample-{ordinal}.in"))).unwrap(),
                input.as_bytes()
            );
            assert_eq!(
                fs::read(
                    f.path(directory)
                        .join(format!("tests/sample-{ordinal}.ans"))
                )
                .unwrap(),
                answer.as_bytes()
            );
        }
        // A later translation is a metadata update, with unchanged sample bytes.
        f.replay(&[exchange(CATALAN, 200, &body("catalan"))]);
        let translated = f.json(
            &[
                "fetch",
                "http://www.jutge.org/problems/P10047_ca/",
                "--json",
            ],
            0,
        );
        assert_eq!(translated["selection"]["identity"], "jutge:P10047");
        assert_eq!(translated["selection"]["url"], CATALAN);
        assert_eq!(translated["network"]["wire_requests"], 1);
        assert_eq!(translated["problems"][0]["outcome"], "committed");
        let recorded = fs::read_to_string(f.path(directory).join("problem.toml")).unwrap();
        let record: toml_edit::DocumentMut = recorded.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(CATALAN));
        let status = f.json(&["status", "jutge-P10047", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "jutge:P10047");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "jutge:P10047", "--offline", "--json"], 0);
        assert_eq!(cached["selection"]["url"], CATALAN);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        assert_eq!(
            fs::read_to_string(f.path(directory).join("problem.toml")).unwrap(),
            recorded
        );
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "jutge-P10047", "--offline", "--json"], 0);
        assert_eq!(cached["selection"]["url"], CATALAN);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
    }
}

#[test]
fn saved_statement_preserves_exact_bytes() {
    let f = Fixture::new();
    f.write("saved.html", body("canonical-bytes"));
    let report = f.json(&["fetch", URL, "--from-html", "saved.html", "--json"], 0);
    assert_eq!(report["network"]["wire_requests"], 0);
    assert_eq!(report["selection"]["identity"], "jutge:P10047");
    assert_eq!(
        fs::read(f.path("problems/jutge-P10047/tests/sample-1.in")).unwrap(),
        b"  7 & 8 \n\t9<10\n"
    );
    assert_eq!(
        fs::read(f.path("problems/jutge-P10047/tests/sample-1.ans")).unwrap(),
        "á ñ\n".as_bytes()
    );
    f.run(&["fsck"], 0);
}

#[test]
fn malformed_pages_never_publish() {
    for (name, class, reason) in [
        ("wrong-url", "not_found", ""),
        ("no-markers", "unrecognized", "markers"),
        ("title-id-mismatch", "unrecognized", "markers"),
        ("missing-output", "parser_failure", "pairing"),
        ("samples-65", "parser_failure", "too_many_samples"),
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
        assert!(!f.path("problems/jutge-P10047").exists());
    }
}

#[test]
fn unsupported_families_and_paths_send_nothing() {
    for path in [
        "/problems/G10047_en",
        "/problems/X10047_ca",
        "/problems/P10047_en/pdf",
        "/problems/P10047_en/zip",
        "/competitions/synthetic",
    ] {
        let f = Fixture::new();
        let report = f.json(
            &["fetch", &format!("https://jutge.org{path}"), "--json"],
            12,
        );
        assert_eq!(report["document"], "error");
        assert_eq!(report["class"], "site");
        for path in ["permit", ".cpforge/cache/http", "problems"] {
            assert!(!f.path(path).exists());
        }
    }
}

#[test]
fn existing_identity_without_a_recorded_url_defaults_to_english() {
    let f = Fixture::new();
    f.write(".cpforge/layout.toml", "schema=1\nlayout='flat'\n");
    f.replay(&[exchange(URL, 200, &body("ordinary"))]);
    f.json(&["fetch", URL, "--json"], 0);
    let path = "problems/jutge-P10047/problem.toml";
    let mut record: toml_edit::DocumentMut =
        fs::read_to_string(f.path(path)).unwrap().parse().unwrap();
    record["problem"].as_table_mut().unwrap().remove("url");
    f.write(path, record.to_string());
    f.replay(&[exchange(URL, 200, &body("ordinary"))]);
    let fetched = f.json(&["fetch", "jutge:P10047", "--json"], 0);
    assert_eq!(fetched["selection"]["url"], URL);
    assert_eq!(fetched["selection"]["identity"], "jutge:P10047");
    assert_eq!(fetched["network"]["wire_requests"], 1);
    let record: toml_edit::DocumentMut = fs::read_to_string(f.path(path)).unwrap().parse().unwrap();
    assert_eq!(record["problem"]["url"].as_str(), Some(URL));
    f.run(&["fsck"], 0);
}
