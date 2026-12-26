//! infoarena file-I/O publication, offline/status/fsck and layout migration.
use super::*;

const URL: &str = "https://infoarena.ro/problema/suma";

fn body(name: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/sites/infoarena")
            .join(name)
            .join("body-0.html"),
    )
    .unwrap()
}

fn warning(report: &Value, kind: &str) -> bool {
    report["problems"][0]["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w["kind"] == kind)
}

#[test]
fn file_and_standard_io_publish_with_cache_status_fsck_and_both_layouts() {
    for layout in ["flat", "site"] {
        for name in ["ordinary", "stdio"] {
            let f = Fixture::new();
            f.write(
                ".cpforge/layout.toml",
                format!("schema=1\nlayout='{layout}'\n"),
            );
            f.replay(&[exchange(URL, 200, &body(name))]);
            let first = f.json(
                &[
                    "fetch",
                    "http://www.infoarena.ro/problema/suma/?action=attach-list#examples",
                    "--json",
                ],
                0,
            );
            assert_eq!(first["selection"]["identity"], "infoarena:suma");
            assert_eq!(first["network"]["wire_requests"], 1);
            assert_eq!(first["problems"][0]["outcome"], "committed");
            assert_eq!(warning(&first, "file_io_recorded"), name == "ordinary");
            let directory = if layout == "flat" {
                "problems/infoarena-suma"
            } else {
                "problems/infoarena/suma"
            };
            let original = fs::read_to_string(f.path(directory).join("problem.toml")).unwrap();
            let record: toml_edit::DocumentMut = original.parse().unwrap();
            assert_eq!(record["problem"]["url"].as_str(), Some(URL));
            let io = record.get("config").and_then(|c| c.get("io"));
            if name == "ordinary" {
                assert_eq!(io.unwrap()["input"].as_str(), Some("suma.in"));
                assert_eq!(io.unwrap()["output"].as_str(), Some("suma.out"));
                assert_eq!(first["problems"][0]["io"]["input"], "suma.in");
            } else {
                assert!(io.is_none());
                assert!(first["problems"][0]["io"]["input"].is_null());
                assert!(first["problems"][0]["io"]["output"].is_null());
            }
            assert_eq!(
                fs::read(f.path(directory).join("tests/sample-1.in")).unwrap(),
                b"1 2\n"
            );
            assert_eq!(
                fs::read(f.path(directory).join("tests/sample-1.ans")).unwrap(),
                b"3\n"
            );
            let status = f.json(&["status", "infoarena-suma", "--json"], 0);
            assert_eq!(status["problems"][0]["problem"], "infoarena:suma");
            f.run(&["fsck"], 0);
            f.replay(&[]);
            let cached = f.json(&["fetch", "infoarena:suma", "--offline", "--json"], 0);
            assert_eq!(cached["network"]["wire_requests"], 0);
            assert_eq!(cached["problems"][0]["outcome"], "unchanged");
            assert!(!warning(&cached, "file_io_recorded"));
            assert_eq!(
                fs::read_to_string(f.path(directory).join("problem.toml")).unwrap(),
                original
            );
            let other = if layout == "flat" { "site" } else { "flat" };
            f.run(&["layout", other, "--apply"], 0);
            let cached = f.json(&["fetch", "infoarena-suma", "--offline", "--json"], 0);
            assert_eq!(cached["network"]["wire_requests"], 0);
            assert_eq!(cached["problems"][0]["outcome"], "unchanged");
            f.run(&["fsck"], 0);
        }
    }
}

#[test]
fn saved_html_uses_the_same_file_io_and_sample_parser_without_network() {
    let f = Fixture::new();
    f.write("saved.html", body("canonical-bytes"));
    let report = f.json(&["fetch", URL, "--from-html", "saved.html", "--json"], 0);
    assert_eq!(report["network"]["wire_requests"], 0);
    assert!(warning(&report, "file_io_recorded"));
    assert_eq!(
        fs::read(f.path("problems/infoarena-suma/tests/sample-1.in")).unwrap(),
        b"7 & 8\n9<10\n"
    );
    assert_eq!(
        fs::read(f.path("problems/infoarena-suma/tests/sample-1.ans")).unwrap(),
        b"376\n"
    );
    f.run(&["fsck"], 0);
}

#[test]
fn invalid_names_and_malformed_samples_never_publish() {
    for (name, class, reason) in [
        ("io-no-comma", "unsupported", "file_io"),
        ("invalid-file-name", "unsupported", "file_io"),
        ("colliding-files", "unsupported", "file_io"),
        ("three-cells", "parser_failure", "pairing"),
        ("missing-time-label", "unrecognized", "markers"),
    ] {
        let f = Fixture::new();
        f.replay(&[exchange(URL, 200, &body(name))]);
        let report = f.json(&["fetch", URL, "--json"], 12);
        assert_eq!(report["problems"][0]["failure"]["class"], class);
        assert_eq!(report["problems"][0]["failure"]["reason"], reason);
        assert!(!f.path("problems/infoarena-suma").exists());
    }
}

#[test]
fn contest_archive_and_other_paths_send_nothing() {
    for path in [
        "/concursuri",
        "/runda/test",
        "/arhiva",
        "/monitor",
        "/login",
        "/utilizator/ana",
    ] {
        let f = Fixture::new();
        let url = format!("https://infoarena.ro{path}");
        let report = f.json(&["fetch", &url, "--json"], 12);
        assert_eq!(report["document"], "error");
        assert_eq!(report["class"], "site");
        for path in ["permit", ".cpforge/cache/http", "problems"] {
            assert!(!f.path(path).exists());
        }
    }
}
