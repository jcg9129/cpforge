//! Binary replay publishes only sample bytes and supports both workspace layouts.
use super::*;

pub(super) fn corpus(site: &str, name: &str) -> Vec<Value> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sites")
        .join(site)
        .join(name);
    let doc: toml_edit::DocumentMut = fs::read_to_string(base.join("case.toml"))
        .unwrap()
        .parse()
        .unwrap();
    doc["exchange"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .map(|e| {
            let headers: Vec<_> = e["headers"]
                .as_array()
                .unwrap()
                .iter()
                .map(|h| {
                    let h = h.as_array().unwrap();
                    [
                        h.get(0).unwrap().as_str().unwrap(),
                        h.get(1).unwrap().as_str().unwrap(),
                    ]
                })
                .collect();
            json!({"url": e["url"].as_str().unwrap(), "conditional": false,
            "status": e["status"].as_integer().unwrap(), "headers": headers,
            "body_bytes": fs::read(base.join(e["body"].as_str().unwrap())).unwrap()})
        })
        .collect()
}

#[test]
fn samples_cache_status_fsck_and_migration() {
    let url = "https://qoj.ac/problem/1";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&corpus("qoj", "ordinary"));
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "qoj:1");
        assert_eq!(fetched["network"]["wire_requests"], 3);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        assert_eq!(fetched["problems"][0]["provenance"]["url"], url);
        let dir = if layout == "flat" {
            f.path("problems").join("qoj-1")
        } else {
            f.path("problems").join("qoj").join("1")
        };
        assert_eq!(
            fs::read(dir.join("tests").join("sample-1.in")).unwrap(),
            b"1 2\r\n"
        );
        assert_eq!(
            fs::read(dir.join("tests").join("sample-1.ans")).unwrap(),
            b"3"
        );
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(
            !names
                .iter()
                .any(|n| n == "checker.cpp" || n == "statement.pdf")
        );
        let status = f.json(&["status", "qoj-1", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "qoj:1");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "qoj-1", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "qoj:1", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        for args in [
            vec!["fetch", url, "--only", "A", "--json"],
            vec!["fetch", url, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}

#[test]
fn archive_size_refusals_print_the_manual_test_guidance() {
    for (case, reason, message) in [
        (
            "oversize-body",
            "attachment_too_large",
            "the samples archive is too large; add the tests manually (cpf test add)",
        ),
        (
            "oversize-entry",
            "sample_too_large",
            "a sample in the archive is too large; add the tests manually (cpf test add)",
        ),
    ] {
        let f = Fixture::new();
        f.replay(&corpus("qoj", case));
        let output = f.run(&["fetch", "https://qoj.ac/problem/1"], 12);
        assert!(String::from_utf8(output.stderr).unwrap().contains(message));
        f.replay(&corpus("qoj", case));
        let report = f.json(&["fetch", "https://qoj.ac/problem/1", "--json"], 12);
        assert_eq!(report["problems"][0]["failure"]["class"], "unsupported");
        assert_eq!(report["problems"][0]["failure"]["reason"], reason);
    }
}
