//! Synthetic contest-index and CLI conformance, without live judge responses.
#[allow(dead_code)]
mod storage_support;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};
use storage_support::Directory;

struct Fixture(Directory);
impl Fixture {
    fn new() -> Self {
        let fixture = Self(Directory::new());
        fs::write(
            fixture.0.path("user.toml"),
            "schema=1\n[contests]\nrefresh_hours=0\n",
        )
        .unwrap();
        fixture
    }
    fn cache(&self) -> PathBuf {
        self.0.path("cache")
    }
    fn index_path(&self, site: &str, kind: &str) -> PathBuf {
        self.cache()
            .join("contests")
            .join(format!("{site}-{kind}.json"))
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&self.0.0)
            .arg("--config")
            .arg(self.0.path("user.toml"))
            .arg("contests")
            .args(args)
            .env("HOME", &self.0.0)
            .env("USERPROFILE", &self.0.0)
            .env("XDG_CONFIG_HOME", &self.0.0)
            .env("APPDATA", &self.0.0)
            .env("CPF_CACHE_DIR", self.cache())
            .env("TZ", "UTC0")
            // Offline/fresh-index commands must not even open the replay file.
            .env("CPF_HTTP_REPLAY", self.0.path("must-not-be-opened.json"))
            .env_remove("CPF_HTTP_SMOKE_BUDGET")
            .env_remove("CPF_HTTP_LOG")
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT");
        command
    }
    fn run(&self, args: &[&str], code: i32) -> Output {
        let output = self.command(args).output().unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        output
    }
    fn index(&self, entries: Vec<Value>) {
        let path = self.index_path("atcoder", "contest");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, serde_json::to_vec(&json!({"schema":1,"refreshed_at":"2026-12-27T12:00:00Z","archive_pages_done":[],"entries":entries})).unwrap()).unwrap();
    }
    #[cfg(feature = "http-test-hooks")]
    fn replay(&self, exchanges: Vec<Value>, args: &[&str], code: i32) -> Output {
        let path = self.0.path("replay.json");
        fs::write(&path, serde_json::to_vec(&exchanges).unwrap()).unwrap();
        let output = self
            .command(args)
            .env("CPF_HTTP_REPLAY", path)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        output
    }
}
fn entry(id: &str, phase: &str, start: Option<&str>) -> Value {
    json!({"identity":format!("atcoder:{id}"),"title":format!("Synthetic Contest {id}"),"url":format!("https://atcoder.jp/contests/{id}/tasks"),"phase":phase,"start":start,"duration_seconds":9000,"fetchable":phase != "upcoming"})
}
fn entries() -> Vec<Value> {
    vec![
        entry("old", "ended", Some("2026-12-20T12:00:00Z")),
        entry("later", "upcoming", Some("2026-12-30T12:00:00Z")),
        entry("new", "ended", Some("2026-12-26T12:00:00Z")),
        entry("now", "running", Some("2026-12-27T12:00:00Z")),
        entry("next", "upcoming", Some("2026-12-28T12:00:00Z")),
    ]
}
#[test]
fn outside_workspace_offline_json_table_order_phase_and_query_filters() {
    let fixture = Fixture::new();
    fixture.index(entries());
    let output = fixture.run(&["atcoder", "--offline", "--json"], 0);
    let document = cpforge::report::wire::read::read_contests(&output.stdout).unwrap();
    assert!(document.from_cache);
    assert_eq!(document.site, "atcoder");
    assert_eq!(document.kind, "contest");
    assert_eq!(
        document
            .entries
            .iter()
            .map(|row| row.identity.as_str())
            .collect::<Vec<_>>(),
        [
            "atcoder:now",
            "atcoder:next",
            "atcoder:later",
            "atcoder:new",
            "atcoder:old"
        ]
    );
    let output = fixture.run(&["atcoder", "--offline"], 0);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("2026-12-27 12:00"));
    assert!(text.contains("2:30"));
    let ids: Vec<_> = text
        .lines()
        .skip(1)
        .map(|line| line.split_whitespace().nth(4).unwrap())
        .collect();
    assert_eq!(ids, ["now", "next", "later", "new", "old"]);
    for (flags, length) in [
        (vec!["--running"], 1),
        (vec!["--upcoming", "--running"], 3),
        (vec!["--past"], 2),
    ] {
        let mut args = vec!["atcoder", "--offline", "--json"];
        args.extend(flags);
        let output = fixture.run(&args, 0);
        assert_eq!(
            cpforge::report::wire::read::read_contests(&output.stdout)
                .unwrap()
                .entries
                .len(),
            length
        );
    }
    let output = fixture.run(
        &[
            "atcoder",
            "--offline",
            "--json",
            "-q",
            "next phase:upcoming title:synthetic kind:contest start:2026-12-28",
        ],
        0,
    );
    let document = cpforge::report::wire::read::read_contests(&output.stdout).unwrap();
    assert_eq!(document.entries.len(), 1);
    assert!(document.entries[0].score.is_some());
    let output = fixture.run(
        &["atcoder", "--offline", "--json", "--query", "phase:ended"],
        0,
    );
    assert!(
        cpforge::report::wire::read::read_contests(&output.stdout)
            .unwrap()
            .entries
            .iter()
            .all(|row| row.score.is_none())
    );
    assert!(!fixture.0.path(".cpforge").exists());
    assert!(!fixture.cache().join("http").exists());
}
#[test]
fn offline_miss_and_refresh_offline_never_write_or_request() {
    let fixture = Fixture::new();
    let output = fixture.run(&["atcoder", "--offline", "--refresh", "--json"], 12);
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["document"], "error");
    assert_eq!(value["command"], "contests");
    assert!(
        value["error"]["message"]
            .as_str()
            .unwrap()
            .contains("this page is not in the cache and --offline is set")
    );
    assert!(!fixture.cache().exists());
    fixture.index(vec![]);
    fixture.run(&["atcoder", "--offline"], 12);
    fixture.index(entries());
    let path = fixture.index_path("atcoder", "contest");
    let before = fs::read(&path).unwrap();
    fixture.run(&["atcoder", "--offline", "--refresh", "--past"], 0);
    assert_eq!(fs::read(path).unwrap(), before);
    // refresh_hours=0 applies even to a never-refreshed empty online index.
    let output = fixture.run(&["codeforces", "--json"], 0);
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["refreshed_at"], Value::Null);
    assert_eq!(value["from_cache"], true);
}
#[test]
fn usage_failures_precede_cache_access_and_query_errors_have_columns() {
    let fixture = Fixture::new();
    for (args, message) in [
        (vec!["cses"], "unsupported{contest_list}"),
        (vec!["unknown"], "codeforces, atcoder"),
        (vec!["atcoder", "--gym"], "--gym requires codeforces"),
        (vec!["atcoder", "-q", "phase:before"], "query:7:"),
        (vec!["atcoder", "-q", "start:yesterday"], "query:7:"),
        (vec!["atcoder", "-q", "tag:dp"], "query:1:"),
    ] {
        let output = fixture.run(&args, 2);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{output:?}"
        );
    }
    assert!(!fixture.cache().exists());
}

#[cfg(feature = "http-test-hooks")]
fn exchange(url: &str, body: &str) -> Value {
    json!({"url":url,"conditional":false,"status":200,"headers":[],"body":body})
}

#[cfg(feature = "http-test-hooks")]
#[test]
fn forced_refresh_merges_then_reuses_index_and_gym_has_its_own_file() {
    let fixture = Fixture::new();
    let url = "https://codeforces.com/api/contest.list?gym=false";
    let first = fixture.replay(
        vec![exchange(
            url,
            include_str!("../src/sites/contest_list/fixtures/codeforces.json"),
        )],
        &["codeforces", "--refresh", "--json"],
        0,
    );
    let doc = cpforge::report::wire::read::read_contests(&first.stdout).unwrap();
    assert!(!doc.from_cache);
    assert!(doc.refreshed_at.is_some());
    let ended = doc
        .entries
        .iter()
        .find(|row| row.identity == "codeforces:105")
        .unwrap()
        .clone();
    let changed = include_str!("../src/sites/contest_list/fixtures/codeforces.json")
        .replace("Future Round", "Changed Future")
        .replace("Finished Round", "Changed Ended");
    let output = fixture.replay(
        vec![exchange(url, &changed)],
        &["codeforces", "--refresh", "--json"],
        0,
    );
    let doc = cpforge::report::wire::read::read_contests(&output.stdout).unwrap();
    assert_eq!(
        doc.entries
            .iter()
            .find(|row| row.identity == "codeforces:105")
            .unwrap(),
        &ended
    );
    assert_eq!(
        doc.entries
            .iter()
            .find(|row| row.identity == "codeforces:101")
            .unwrap()
            .title,
        "Changed Future"
    );
    let output = fixture.run(&["codeforces", "--json"], 0);
    assert!(
        cpforge::report::wire::read::read_contests(&output.stdout)
            .unwrap()
            .from_cache
    );
    let output = fixture.replay(
        vec![exchange(
            "https://codeforces.com/api/contest.list?gym=true",
            include_str!("../src/sites/contest_list/fixtures/gym.json"),
        )],
        &["codeforces", "--gym", "--refresh", "--json"],
        0,
    );
    let doc = cpforge::report::wire::read::read_contests(&output.stdout).unwrap();
    assert_eq!(doc.kind, "gym");
    assert_eq!(doc.entries[0].identity, "codeforces:gym100001");
    assert!(fixture.index_path("codeforces", "gym").exists());
    assert!(fixture.index_path("codeforces", "contest").exists());
}

#[cfg(feature = "http-test-hooks")]
#[test]
fn atcoder_archive_end_refresh_stop_and_resume_first_unfinished_page() {
    let fixture = Fixture::new();
    let current = include_str!("../src/sites/contest_list/fixtures/atcoder.html");
    let archive = include_str!("../src/sites/contest_list/fixtures/archive.html");
    let end = include_str!("../src/sites/contest_list/fixtures/archive-end.html");
    let output = fixture.replay(
        vec![
            exchange("https://atcoder.jp/contests/", current),
            exchange("https://atcoder.jp/contests/archive?page=1", archive),
            exchange("https://atcoder.jp/contests/archive?page=2", end),
        ],
        &["atcoder", "--refresh", "--past", "--json"],
        0,
    );
    let doc = cpforge::report::wire::read::read_contests(&output.stdout).unwrap();
    assert_eq!(doc.entries.len(), 2);
    let path = fixture.index_path("atcoder", "contest");
    let mut index: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(index["archive_pages_done"], json!([1, 2]));
    assert_eq!(index["archive_complete"], true);
    fixture.run(&["atcoder", "--past", "--json"], 0);
    // Page 1 is rechecked on refresh and now adds no identities, ending the walk.
    fixture.replay(
        vec![
            exchange("https://atcoder.jp/contests/", current),
            exchange("https://atcoder.jp/contests/archive?page=1", archive),
        ],
        &["atcoder", "--refresh", "--past"],
        0,
    );
    index["archive_complete"] = json!(false);
    index["archive_pages_done"] = json!([1]);
    fs::write(&path, serde_json::to_vec(&index).unwrap()).unwrap();
    fixture.replay(
        vec![exchange("https://atcoder.jp/contests/archive?page=2", end)],
        &["atcoder", "--past"],
        0,
    );
}

#[cfg(feature = "http-test-hooks")]
#[test]
fn source_failures_use_fetch_outcomes_and_do_not_create_index() {
    for (status, body, marker) in [
        (
            200,
            include_str!("../src/sites/contest_list/fixtures/failed.json"),
            "parser_failure: metadata: Synthetic API failure",
        ),
        (403, "<title>Just a moment</title>", "challenge"),
        (429, "", "rate_limited"),
        (418, "", "network: status"),
    ] {
        let fixture = Fixture::new();
        let mut response = exchange("https://codeforces.com/api/contest.list?gym=false", body);
        response["status"] = json!(status);
        let output = fixture.replay(vec![response], &["codeforces", "--refresh", "--json"], 12);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(marker),
            "{output:?}"
        );
        assert!(!fixture.index_path("codeforces", "contest").exists());
    }
}

#[cfg(feature = "http-test-hooks")]
#[test]
fn automatic_refresh_and_budget_failure_keep_archive_progress() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.path("user.toml"),
        "schema=1\n[contests]\nrefresh_hours=6\n",
    )
    .unwrap();
    fixture.replay(
        vec![exchange(
            "https://codeforces.com/api/contest.list?gym=false",
            include_str!("../src/sites/contest_list/fixtures/codeforces.json"),
        )],
        &["codeforces", "--json"],
        0,
    );
    // An ordinary call with a new index uses it without opening the invalid replay.
    fixture.run(&["codeforces", "--json"], 0);
    let replay = fixture.0.path("budget-replay.json");
    fs::write(
        &replay,
        serde_json::to_vec(&vec![
            exchange(
                "https://atcoder.jp/contests/",
                include_str!("../src/sites/contest_list/fixtures/atcoder.html"),
            ),
            exchange(
                "https://atcoder.jp/contests/archive?page=1",
                include_str!("../src/sites/contest_list/fixtures/archive.html"),
            ),
        ])
        .unwrap(),
    )
    .unwrap();
    let output = fixture
        .command(&["atcoder", "--refresh", "--past", "--json"])
        .env("CPF_HTTP_REPLAY", replay)
        .env("CPF_HTTP_SMOKE_BUDGET", "2")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(12), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("network: budget"));
    let path = fixture.index_path("atcoder", "contest");
    let value: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(value["archive_pages_done"], json!([1]));
    assert_eq!(value["archive_complete"], false);
    assert_eq!(value["entries"].as_array().unwrap().len(), 4);
    fixture.replay(
        vec![exchange(
            "https://atcoder.jp/contests/archive?page=2",
            include_str!("../src/sites/contest_list/fixtures/archive-end.html"),
        )],
        &["atcoder", "--past"],
        0,
    );
}

#[test]
fn nonterminal_remains_a_plain_table_with_interactive_switch_overrides() {
    let fixture = Fixture::new();
    fixture.index(entries());
    let plain = fixture.run(&["atcoder", "--offline"], 0);
    assert!(plain.stdout.starts_with(b"PHASE     START"));
    assert!(!plain.stdout.contains(&0x1b));
    for flag in ["--switch", "--no-switch"] {
        let output = fixture.run(&["atcoder", "--offline", flag], 0);
        assert_eq!(output.stdout, plain.stdout);
        assert!(!output.stderr.contains(&0x1b));
    }
    let conflict = fixture.run(&["atcoder", "--switch", "--no-switch"], 2);
    assert!(String::from_utf8_lossy(&conflict.stderr).contains("cannot be used"));
}
