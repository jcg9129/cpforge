//! LibreOJ samples survive the POST replay, publication and layout migrations.
use super::*;

const URL: &str = "https://loj.ac/p/1";
const KEY: &str = "loj-1";

#[test]
fn post_fetch_offline_status_fsck_and_both_layout_migrations() {
    let doc: toml_edit::DocumentMut =
        include_str!("../fixtures/sites/loj/custom-two-samples/case.toml")
            .parse()
            .unwrap();
    let e = doc["exchange"]
        .as_array_of_tables()
        .unwrap()
        .get(0)
        .unwrap();
    let replay = json!({
        "method": e["method"].as_str().unwrap(),
        "request_body": e["request_body"].as_str().unwrap(),
        "url": e["url"].as_str().unwrap(), "status": 201, "conditional": false,
        "headers": [["Content-Type", "application/json"]],
        "body": include_str!("../fixtures/sites/loj/custom-two-samples/body-0.json"),
    });
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(std::slice::from_ref(&replay));
        let report = f.json(&["fetch", URL, "--json"], 0);
        assert_eq!(report["network"]["wire_requests"], 1);
        assert_eq!(report["problems"][0]["outcome"], "committed");
        assert!(
            report["problems"][0]["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w["kind"] == "multiple_answers_hint")
        );
        let dir = if layout == "flat" {
            f.path("problems").join(KEY)
        } else {
            f.path("problems").join("loj").join("1")
        };
        let record: toml_edit::DocumentMut = fs::read_to_string(dir.join("problem.toml"))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(record["problem"]["id"].as_str(), Some("loj:1"));
        assert_eq!(record["problem"]["url"].as_str(), Some(URL));
        for (i, input, answer) in [
            (1, b"1 2\n".as_slice(), b"3\n".as_slice()),
            (2, b"4 5\n".as_slice(), b"9\n".as_slice()),
        ] {
            assert_eq!(
                fs::read(dir.join("tests").join(format!("sample-{i}.in"))).unwrap(),
                input
            );
            assert_eq!(
                fs::read(dir.join("tests").join(format!("sample-{i}.ans"))).unwrap(),
                answer
            );
        }
        f.replay(&[]);
        for destination in [if layout == "flat" { "site" } else { "flat" }, layout] {
            f.run(&["layout", destination, "--apply"], 0);
            for reference in [KEY, "loj:1"] {
                let cached = f.json(&["fetch", reference, "--offline", "--json"], 0);
                assert_eq!(cached["network"]["wire_requests"], 0);
                assert_eq!(cached["problems"][0]["outcome"], "unchanged");
            }
            assert_eq!(
                f.json(&["status", KEY, "--json"], 0)["problems"][0]["problem"],
                "loj:1"
            );
            f.run(&["fsck"], 0);
        }
        f.run(&["fetch", "https://loj.ac/contest/1", "--json"], 12);
    }
}
