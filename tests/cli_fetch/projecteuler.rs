//! Answer-only metadata survives fetch, offline replay and layout migration.
use super::*;

const URL: &str = "https://projecteuler.net/problem=1";
const KEY: &str = "projecteuler-1";

#[test]
fn answer_only_fetch_status_fsck_and_both_layouts() {
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        let body = include_str!("../fixtures/sites/projecteuler/linked-assets/body-0.html");
        f.replay(&[exchange(URL, 200, body)]);
        let fetched = f.json(&["fetch", URL, "--json"], 0);
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        assert_eq!(
            fetched["problems"][0]["warnings"],
            json!([{"kind":"no_samples", "ordinal":null, "test":null, "detail":null}])
        );
        let dir = if layout == "flat" {
            f.path("problems").join(KEY)
        } else {
            f.path("problems").join("projecteuler").join("1")
        };
        let record: toml_edit::DocumentMut = fs::read_to_string(dir.join("problem.toml"))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(record["problem"]["id"].as_str(), Some("projecteuler:1"));
        assert_eq!(record["problem"]["url"].as_str(), Some(URL));
        assert_eq!(record["problem"]["kind"].as_str(), Some("output_only"));
        assert!(record["problem"].get("limits").is_none());
        let catalog: toml_edit::DocumentMut = fs::read_to_string(dir.join("tests.toml"))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(catalog["fetch"]["upstream_samples"].as_integer(), Some(0));
        assert!(catalog.get("test").is_none());
        f.replay(&[]);
        let cached = f.json(&["fetch", KEY, "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let status = f.json(&["status", KEY, "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "projecteuler:1");
        f.run(&["fsck"], 0);
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        f.run(&["fsck"], 0);
        f.run(&["layout", layout, "--apply"], 0);
        assert!(dir.join("problem.toml").is_file());
        f.run(&["fsck"], 0);
    }
}

#[test]
fn security_gate_persists_challenge_and_unsupported_paths_send_nothing() {
    let f = Fixture::new();
    f.replay(&[exchange(URL, 401, "<title>Security Verification</title>")]);
    let started_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let report = f.json(&["fetch", URL, "--json"], 12);
    assert_eq!(report["problems"][0]["failure"]["class"], "challenge");
    assert_eq!(report["network"]["wire_requests"], 1);
    assert_eq!(report["network"]["retries"], 0);
    assert_eq!(report["problems"][0]["failure"]["http_status"], 401);
    assert!(!f.path("problems").join(KEY).exists());
    assert!(!f.path("problems").join("projecteuler").join("1").exists());
    f.replay(&[]);
    let state: toml_edit::DocumentMut =
        fs::read_to_string(f.path("permit").join("http").join("projecteuler.net.next"))
            .unwrap()
            .parse()
            .unwrap();
    // Binary replay scales permit time by 100: the 60 s challenge deadline
    // must survive process exit. Short cooldowns are waited out on reuse.
    let next_ms = state["next_allowed_at_ms"].as_integer().unwrap() as u128;
    assert!(next_ms >= started_ms + 600);
    assert!(state.get("pending").is_none());
    for path in [
        "archives",
        "minimal=1",
        "resources/data.txt",
        "project/resources/data.txt",
        "news",
        "recent",
    ] {
        f.run(
            &[
                "fetch",
                &format!("https://projecteuler.net/{path}"),
                "--json",
            ],
            12,
        );
    }
}
