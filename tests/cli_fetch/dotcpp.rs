//! Dotcpp publication, cache/offline, status/fsck and layout migration.
use super::*;

const URL: &str = "https://www.dotcpp.com/oj/problem1000.html";

fn body(name: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/sites/dotcpp")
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
fn standard_io_publishes_with_cache_status_fsck_and_both_layouts() {
    for layout in ["flat", "site"] {
        for name in ["ordinary", "two-pairs"] {
            let f = Fixture::new();
            f.write(
                ".cpforge/layout.toml",
                format!("schema=1\nlayout='{layout}'\n"),
            );
            f.replay(&[exchange(URL, 200, &body(name))]);
            let first = f.json(
                &[
                    "fetch",
                    "http://dotcpp.com/oj/problem1000.html?ignored=1#sample",
                    "--json",
                ],
                0,
            );
            assert_eq!(first["selection"]["identity"], "dotcpp:1000");
            assert_eq!(first["network"]["wire_requests"], 1);
            assert_eq!(first["problems"][0]["outcome"], "committed");
            assert!(!warning(&first, "file_io_recorded"));
            let directory = if layout == "flat" {
                "problems/dotcpp-1000"
            } else {
                "problems/dotcpp/1000"
            };
            let original = fs::read_to_string(f.path(directory).join("problem.toml")).unwrap();
            let record: toml_edit::DocumentMut = original.parse().unwrap();
            assert_eq!(record["problem"]["url"].as_str(), Some(URL));
            let io = record.get("config").and_then(|c| c.get("io"));
            assert!(io.is_none());
            assert!(first["problems"][0]["io"]["input"].is_null());
            assert!(first["problems"][0]["io"]["output"].is_null());
            assert_eq!(
                fs::read(f.path(directory).join("tests/sample-1.in")).unwrap(),
                b"1 2\n3 4\n"
            );
            assert_eq!(
                fs::read(f.path(directory).join("tests/sample-1.ans")).unwrap(),
                b"10\n"
            );
            let status = f.json(&["status", "dotcpp-1000", "--json"], 0);
            assert_eq!(status["problems"][0]["problem"], "dotcpp:1000");
            f.run(&["fsck"], 0);
            f.replay(&[]);
            let cached = f.json(&["fetch", "dotcpp:1000", "--offline", "--json"], 0);
            assert_eq!(cached["network"]["wire_requests"], 0);
            assert_eq!(cached["problems"][0]["outcome"], "unchanged");
            assert!(!warning(&cached, "file_io_recorded"));
            assert_eq!(
                fs::read_to_string(f.path(directory).join("problem.toml")).unwrap(),
                original
            );
            let other = if layout == "flat" { "site" } else { "flat" };
            f.run(&["layout", other, "--apply"], 0);
            let cached = f.json(&["fetch", "dotcpp-1000", "--offline", "--json"], 0);
            assert_eq!(cached["network"]["wire_requests"], 0);
            assert_eq!(cached["problems"][0]["outcome"], "unchanged");
            f.run(&["fsck"], 0);
        }
    }
}

#[test]
fn saved_html_uses_the_same_sample_parser_without_network() {
    let f = Fixture::new();
    f.write("saved.html", body("canonical-bytes"));
    let report = f.json(&["fetch", URL, "--from-html", "saved.html", "--json"], 0);
    assert_eq!(report["network"]["wire_requests"], 0);
    assert!(!warning(&report, "file_io_recorded"));
    assert_eq!(
        fs::read(f.path("problems/dotcpp-1000/tests/sample-1.in")).unwrap(),
        b"a<b&c\n2\n"
    );
    assert_eq!(
        fs::read(f.path("problems/dotcpp-1000/tests/sample-1.ans")).unwrap(),
        b" 3\t \n"
    );
    f.run(&["fsck"], 0);
}

#[test]
fn invalid_markers_and_malformed_samples_never_publish() {
    for (name, class, reason) in [
        ("other-notice", "unrecognized", "markers"),
        ("unknown-id", "not_found", ""),
        ("title-number-mismatch", "unrecognized", "markers"),
        ("duplicate-time", "unrecognized", "markers"),
        ("output-first", "parser_failure", "pairing"),
        ("pairs-65", "parser_failure", "too_many_samples"),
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
        assert!(!f.path("problems/dotcpp-1000").exists());
    }
}

#[test]
fn contest_archive_and_other_paths_send_nothing() {
    for path in [
        "/contest/123/",
        "/contest/123/problem/A/",
        "/oj/contest42.html",
        "/oj/status.html",
        "/oj/problemstatus1000.html",
        "/oj/showsource.php?id=1",
        "/contestrank/42",
    ] {
        let f = Fixture::new();
        let url = format!("https://www.dotcpp.com{path}");
        let report = f.json(&["fetch", &url, "--json"], 12);
        assert_eq!(report["document"], "error");
        assert_eq!(report["class"], "site");
        for path in ["permit", ".cpforge/cache/http", "problems"] {
            assert!(!f.path(path).exists());
        }
    }
}
