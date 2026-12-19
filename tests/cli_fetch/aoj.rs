//! AOJ exact samples survive the CLI, cache and both layout migrations.
use super::*;

const URL: &str = "https://onlinejudge.u-aizu.ac.jp/problems/ITP1_2_A";
const KEY: &str = "aoj-ITP1_2_A";

#[test]
fn two_host_fetch_offline_status_fsck_and_layout_migrations() {
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[
            exchange(
                "https://judgeapi.u-aizu.ac.jp/resources/descriptions/en/ITP1_2_A",
                200,
                include_str!("../fixtures/sites/aoj/ordinary/body-0.json"),
            ),
            exchange(
                "https://judgedat.u-aizu.ac.jp/testcases/samples/ITP1_2_A",
                200,
                include_str!("../fixtures/sites/aoj/ordinary/body-1.json"),
            ),
        ]);
        let fetched = f.json(&["fetch", URL, "--json"], 0);
        assert_eq!(fetched["network"]["wire_requests"], 2);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let dir = if layout == "flat" {
            f.path("problems").join(KEY)
        } else {
            f.path("problems").join("aoj").join("ITP1_2_A")
        };
        let record: toml_edit::DocumentMut = fs::read_to_string(dir.join("problem.toml"))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(record["problem"]["id"].as_str(), Some("aoj:ITP1_2_A"));
        assert_eq!(record["problem"]["url"].as_str(), Some(URL));
        for (index, input, answer) in [
            (1, " 1 2\r\n", "a < b"),
            (2, "4 4", "a == b\n\n"),
            (3, "é 9\n\n", "c > d\r"),
        ] {
            assert_eq!(
                fs::read(dir.join("tests").join(format!("sample-{index}.in"))).unwrap(),
                input.as_bytes()
            );
            assert_eq!(
                fs::read(dir.join("tests").join(format!("sample-{index}.ans"))).unwrap(),
                answer.as_bytes()
            );
        }
        f.replay(&[]);
        for destination in [if layout == "flat" { "site" } else { "flat" }, layout] {
            f.run(&["layout", destination, "--apply"], 0);
            for reference in [KEY, "aoj:ITP1_2_A"] {
                let cached = f.json(&["fetch", reference, "--offline", "--json"], 0);
                assert_eq!(cached["network"]["wire_requests"], 0);
                assert_eq!(cached["problems"][0]["outcome"], "unchanged");
            }
            let status = f.json(&["status", KEY, "--json"], 0);
            assert_eq!(status["problems"][0]["problem"], "aoj:ITP1_2_A");
            f.run(&["fsck"], 0);
        }
        assert_eq!(
            fs::read(dir.join("tests").join("sample-1.ans")).unwrap(),
            b"a < b"
        );
    }
}
