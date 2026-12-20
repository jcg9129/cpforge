//! Binary replays exercise contest selection, exact archive bytes and stored URLs.
use super::{qoj::corpus, *};

const CONTEST: &str = "https://contest.ucup.ac/contest/4937";
const TASK: &str = "https://contest.ucup.ac/contest/4937/problem/28900";

fn member(number: &str) -> Vec<Value> {
    let mut exchanges = corpus("ucup", "ordinary");
    for exchange in &mut exchanges {
        exchange["url"] = Value::String(exchange["url"].as_str().unwrap().replace("28900", number));
    }
    let page: Vec<u8> = serde_json::from_value(exchanges[0]["body_bytes"].clone()).unwrap();
    exchanges[0]["body_bytes"] = json!(
        String::from_utf8(page)
            .unwrap()
            .replace("28900", number)
            .into_bytes()
    );
    exchanges
}

#[test]
fn contest_only_offline_membership_status_fsck_and_both_migrations() {
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        let mut exchanges = corpus("ucup", "contest");
        exchanges.extend(member("28900"));
        exchanges.extend(member("28913"));
        f.replay(&exchanges);
        let fetched = f.json(
            &[
                "fetch", CONTEST, "--only", "N", "--only", "A", "--only", "N", "--json",
            ],
            0,
        );
        assert_eq!(fetched["selection"]["identity"], "ucup:4937");
        assert_eq!(fetched["selection"]["members"], 2);
        assert_eq!(fetched["network"]["wire_requests"], 5);
        assert_eq!(fetched["problems"][0]["identity"], "ucup:28900");
        assert_eq!(fetched["problems"][1]["identity"], "ucup:28913");
        let (problem, contest) = if layout == "flat" {
            (
                f.path("problems").join("ucup-28900"),
                f.path("contests").join("ucup-4937"),
            )
        } else {
            (
                f.path("problems").join("ucup").join("28900"),
                f.path("contests").join("ucup").join("4937"),
            )
        };
        for (filename, bytes) in [
            ("sample-1.in", b"1 2\r\n".as_slice()),
            ("sample-1.ans", b"3".as_slice()),
            ("sample-2.in", b"4 5\r".as_slice()),
            ("sample-2.ans", b"9\n".as_slice()),
        ] {
            assert_eq!(
                fs::read(problem.join("tests").join(filename)).unwrap(),
                bytes
            );
        }
        assert!(!problem.join("statement.pdf").exists());
        assert!(!problem.join("checker.cpp").exists());
        let record: toml_edit::DocumentMut = fs::read_to_string(contest.join("contest.toml"))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(record["contest"]["id"].as_str(), Some("ucup:4937"));
        assert_eq!(record["contest"]["url"].as_str(), Some(CONTEST));
        let rows = record["problem"].as_array_of_tables().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.get(0).unwrap()["label"].as_str(), Some("A"));
        assert_eq!(rows.get(1).unwrap()["label"].as_str(), Some("N"));
        let status = f.json(&["status", "ucup-4937/A", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "ucup:28900");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(
            &[
                "fetch",
                "contest:ucup-4937",
                "--only",
                "N",
                "--offline",
                "--json",
            ],
            0,
        );
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["selection"]["members"], 1);
        assert_eq!(cached["problems"][0]["identity"], "ucup:28913");
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        for reference in ["ucup-28900", "ucup:28900"] {
            let cached = f.json(&["fetch", reference, "--offline", "--json"], 0);
            assert_eq!(cached["network"]["wire_requests"], 0);
            assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        }
        let cached = f.json(
            &[
                "fetch",
                "contest:ucup-4937",
                "--only",
                "A",
                "--only",
                "N",
                "--offline",
                "--json",
            ],
            0,
        );
        assert_eq!(cached["selection"]["members"], 2);
        assert_eq!(cached["network"]["wire_requests"], 0);
        f.run(&["fsck"], 0);
        for args in [
            vec!["fetch", TASK, "--only", "A", "--json"],
            vec!["fetch", TASK, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}

#[test]
fn selection_limit_and_unknown_label_refuse_after_one_request() {
    for only in [None, Some("missing")] {
        let f = Fixture::new();
        f.replay(&corpus("ucup", "contest-51"));
        let args = if let Some(label) = only {
            vec!["fetch", CONTEST, "--only", label, "--json"]
        } else {
            vec!["fetch", CONTEST, "--json"]
        };
        let mut command = f.command(&args);
        command.env("CPF_HTTP_LOG", f.path("http.jsonl"));
        let output = f.run_command(command, &args, 2);
        let document: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(document["class"], "usage");
        assert_eq!(
            fs::read_to_string(f.path("http.jsonl"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        for directory in ["problems", "contests", ".cpforge/fetch"] {
            assert!(!f.path(directory).exists());
        }
    }
    let f = Fixture::new();
    let mut exchanges = corpus("ucup", "contest-51");
    exchanges.extend(member("3"));
    f.replay(&exchanges);
    let fetched = f.json(&["fetch", CONTEST, "--only", "A3", "--json"], 0);
    assert_eq!(fetched["selection"]["members"], 1);
    assert_eq!(fetched["problems"][0]["identity"], "ucup:3");
    assert_eq!(fetched["network"]["wire_requests"], 3);
}

#[test]
fn another_contest_updates_the_stored_url_and_cache_identity() {
    let f = Fixture::new();
    f.replay(&corpus("ucup", "ordinary"));
    f.json(&["fetch", TASK, "--json"], 0);
    let other = TASK.replace("4937", "4938");
    let mut exchanges = corpus("ucup", "ordinary");
    for exchange in &mut exchanges {
        exchange["url"] = Value::String(exchange["url"].as_str().unwrap().replace("4937", "4938"));
    }
    let page: Vec<u8> = serde_json::from_value(exchanges[0]["body_bytes"].clone()).unwrap();
    exchanges[0]["body_bytes"] = json!(
        String::from_utf8(page)
            .unwrap()
            .replace("4937", "4938")
            .into_bytes()
    );
    f.replay(&exchanges);
    let fetched = f.json(&["fetch", &other, "--json"], 0);
    assert_eq!(fetched["problems"][0]["identity"], "ucup:28900");
    assert_eq!(fetched["problems"][0]["provenance"]["url"], other);
    let problem = f.path("problems").join("ucup-28900");
    let record: toml_edit::DocumentMut = fs::read_to_string(problem.join("problem.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(record["problem"]["url"].as_str(), Some(other.as_str()));
    f.replay(&[]);
    let cached = f.json(&["fetch", "ucup:28900", "--offline", "--json"], 0);
    assert_eq!(cached["network"]["wire_requests"], 0);
    assert_eq!(cached["problems"][0]["provenance"]["url"], other);
    f.run(&["fsck"], 0);
}

#[test]
fn full_fourteen_problem_contest_fetch_records_membership_and_refetches_offline() {
    let f = Fixture::new();
    let mut exchanges = corpus("ucup", "contest");
    for number in 28900..28914 {
        exchanges.extend(member(&number.to_string()));
    }
    f.replay(&exchanges);
    let fetched = f.json(&["fetch", CONTEST, "--json"], 0);
    assert_eq!(fetched["selection"]["members"], 14);
    assert_eq!(fetched["network"]["wire_requests"], 29);
    assert_eq!(fetched["problems"].as_array().unwrap().len(), 14);
    assert!(
        fetched["problems"]
            .as_array()
            .unwrap()
            .iter()
            .all(|problem| problem["outcome"] == "committed")
    );
    let record: toml_edit::DocumentMut =
        fs::read_to_string(f.path("contests").join("ucup-4937").join("contest.toml"))
            .unwrap()
            .parse()
            .unwrap();
    assert_eq!(record["problem"].as_array_of_tables().unwrap().len(), 14);
    f.replay(&[]);
    let cached = f.json(&["fetch", "contest:ucup-4937", "--offline", "--json"], 0);
    assert_eq!(cached["selection"]["members"], 14);
    assert_eq!(cached["network"]["wire_requests"], 0);
    assert!(
        cached["problems"]
            .as_array()
            .unwrap()
            .iter()
            .all(|problem| problem["outcome"] == "unchanged")
    );
    f.run(&["fsck"], 0);
}

#[test]
fn incomplete_contest_replay_preserves_the_fetch_budget_failure() {
    for limit in ["18", "invalid"] {
        let f = Fixture::new();
        let mut exchanges = corpus("ucup", "contest");
        for number in 28900..28914 {
            exchanges.extend(member(&number.to_string()));
        }
        f.replay(&exchanges);
        let args = ["fetch", CONTEST, "--json"];
        let mut command = f.command(&args);
        // Force the same stop after exchange 18 without a wall-clock race;
        // an invalid limit also covers failure before enumeration completes.
        command.env("CPF_HTTP_SMOKE_BUDGET", limit);
        let output = f.run_command(command, &args, 8);
        let document: Value = serde_json::from_slice(&output.stdout).unwrap();
        // The machine message is capped (report text bound) and may end in an
        // ellipsis; stderr carries the whole diagnostic.
        let capped = document["error"]["message"].as_str().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(capped.trim_end_matches('…')), "{stderr}");
        let message = stderr.as_ref();
        assert!(message.contains("unconsumed replay exchanges"), "{message}");
        assert!(message.contains("network: budget"), "{message}");
        assert!(message.contains("elapsed_ms="), "{message}");
        if limit == "18" {
            assert!(message.contains("exchange 19 of 29"), "{message}");
            assert!(message.contains("dispatcher wire_requests=18"), "{message}");
            assert!(message.contains("fetch exit=9"), "{message}");
            assert!(message.contains("attempted_members=14/14"), "{message}");
            for number in 28908..28914 {
                assert!(
                    message.contains(&format!("unsuccessful member=ucup:{number}")),
                    "{message}"
                );
            }
        } else {
            assert!(message.contains("dispatcher wire_requests=0"), "{message}");
            assert!(
                message.contains("fetch exit=12, error=network: budget"),
                "{message}"
            );
        }
    }
}
