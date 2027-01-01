//! Real binary, production dispatcher and transactions; every HTTP call is replayed.
#![cfg(feature = "http-test-hooks")]
#[path = "cli_fetch/aceptaelreto.rs"]
mod aceptaelreto;
#[path = "cli_fetch/acmp.rs"]
mod acmp;
#[path = "cli_fetch/aoj.rs"]
mod aoj;
#[path = "cli_fetch/boj.rs"]
mod boj;
#[path = "cli_fetch/codechef.rs"]
mod codechef;
#[path = "cli_fetch/dotcpp.rs"]
mod dotcpp;
#[path = "cli_fetch/ecnu.rs"]
mod ecnu;
#[path = "cli_fetch/eolymp.rs"]
mod eolymp;
#[path = "cli_fetch/file_io.rs"]
mod file_io;
#[path = "cli_fetch/from_html.rs"]
mod from_html;
#[path = "cli_fetch/hackerearth.rs"]
mod hackerearth;
#[path = "cli_fetch/hackerrank.rs"]
mod hackerrank;
#[path = "cli_fetch/infoarena.rs"]
mod infoarena;
#[path = "cli_fetch/informatics.rs"]
mod informatics;
#[path = "cli_fetch/jutge.rs"]
mod jutge;
#[path = "cli_fetch/koistudy.rs"]
mod koistudy;
#[path = "cli_fetch/librarychecker.rs"]
mod librarychecker;
#[path = "cli_fetch/loj.rs"]
mod loj;
#[path = "cli_fetch/luogu.rs"]
mod luogu;
#[path = "cli_fetch/matcom.rs"]
mod matcom;
#[path = "cli_fetch/nthu.rs"]
mod nthu;
#[path = "cli_fetch/ntucpc.rs"]
mod ntucpc;
#[path = "cli_fetch/nzoi.rs"]
mod nzoi;
#[path = "cli_fetch/ojuz.rs"]
mod ojuz;
#[path = "cli_fetch/projecteuler.rs"]
mod projecteuler;
#[path = "cli_fetch/qoj.rs"]
mod qoj;
#[path = "cli_fetch/quera.rs"]
mod quera;
#[path = "cli_fetch/spoj.rs"]
mod spoj;
#[allow(dead_code)]
mod storage_support;
#[path = "cli_fetch/switch.rs"]
mod switch;
#[path = "cli_fetch/szkopul.rs"]
mod szkopul;
#[path = "cli_fetch/tioj.rs"]
mod tioj;
#[path = "cli_fetch/toph.rs"]
mod toph;
#[path = "cli_fetch/ucup.rs"]
mod ucup;
#[path = "cli_fetch/uoj.rs"]
mod uoj;
#[path = "cli_fetch/usaco.rs"]
mod usaco;
#[path = "cli_fetch/zerojudge.rs"]
mod zerojudge;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};
use storage_support::Directory;
const URL: &str = "https://atcoder.jp/contests/abc400/tasks/abc400_a";
const ID: &str = "atcoder:abc400_a";
const DIR: &str = "problems/atcoder-abc400_a";
struct Fixture(Directory);
impl Fixture {
    fn new() -> Self {
        let f = Self(Directory::new());
        f.write("cpforge.toml", "schema=1\n");
        f.write("user.toml", "schema=1\n");
        f.replay(&[]);
        f
    }
    fn path(&self, path: &str) -> PathBuf {
        path.split('/').fold(self.0.0.clone(), |p, c| p.join(c))
    }
    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        let p = self.path(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, bytes).unwrap();
    }
    fn replay(&self, exchanges: &[Value]) {
        self.write("replay.json", serde_json::to_vec(exchanges).unwrap());
    }
    fn command(&self, args: &[&str]) -> Command {
        self.command_with_config(args, true)
    }
    fn command_with_config(&self, args: &[&str], explicit: bool) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cpf"));
        if explicit {
            c.arg("--config").arg(self.path("user.toml"));
        }
        c.current_dir(&self.0.0)
            .args(args)
            .env("CPF_HTTP_REPLAY", self.path("replay.json"))
            .env("CPF_CACHE_DIR", self.path("permit"))
            .env("HOME", &self.0.0)
            .env("USERPROFILE", &self.0.0)
            .env("XDG_CONFIG_HOME", &self.0.0)
            .env("APPDATA", &self.0.0)
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .env_remove("CPF_STORAGE_BARRIER_DIR")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }
    fn run(&self, args: &[&str], code: i32) -> Output {
        self.run_command(self.command(args), args, code)
    }
    fn run_command(&self, mut command: Command, args: &[&str], code: i32) -> Output {
        self.finish_child(command.spawn().unwrap(), args, code)
    }
    fn collect_child(&self, mut child: Child, args: &[&str]) -> Output {
        use std::io::Read;
        // Drain both streams while waiting: a 64-pair document can exceed a
        // Windows pipe buffer before the process exits.
        fn drain(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                pipe.read_to_end(&mut bytes).unwrap();
                bytes
            })
        }
        // A barrier reader may already own stdout and collect it separately.
        let stdout = child.stdout.take().map(drain);
        let stderr = drain(child.stderr.take().unwrap());
        // Exceed the replay's 90 s invocation budget so slow durable writes
        // produce fetch diagnostics before the outer process watchdog fires.
        let deadline = Instant::now() + Duration::from_secs(120);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("fetch binary watchdog: {args:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        Output {
            status,
            stdout: stdout
                .map(|reader| reader.join().unwrap())
                .unwrap_or_default(),
            stderr: stderr.join().unwrap(),
        }
    }
    fn finish_child(&self, child: Child, args: &[&str], code: i32) -> Output {
        let output = self.collect_child(child, args);
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        output
    }
    fn json(&self, args: &[&str], code: i32) -> Value {
        let output = self.run(args, code);
        assert!(output.stdout.ends_with(b"\n"));
        serde_json::from_slice(&output.stdout).unwrap()
    }
    fn fetch(&self, body: &str) -> Value {
        self.replay(&[exchange(URL, 200, body)]);
        self.json(&["fetch", URL, "--json"], 0)
    }
    fn histories(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let dir = self.path(".cpforge/fetch/atcoder-abc400_a");
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().unwrap().to_str().unwrap().starts_with("txn-"))
            .map(|p| {
                let bytes = fs::read(&p).unwrap();
                (p, bytes)
            })
            .collect()
    }
}
fn exchange(url: &str, status: u16, body: &str) -> Value {
    json!({"url":url,"conditional":false,"status":status,"headers":[["content-type","text/html; charset=utf-8"]],"body":body})
}
#[test]
fn diagnostic_log_counts_redirects_retries_and_failed_pages_without_bodies() {
    let f = Fixture::new();
    let redirected = format!("{URL}?lang=en");
    let page = body("atcoder");
    f.replay(&[
        json!({"url":URL,"conditional":false,"status":302,
            "headers":[["location",redirected]],"body":""}),
        exchange(&redirected, 503, "temporarily unavailable"),
        exchange(&redirected, 200, &page),
    ]);
    // Give each child its own environment; no process-global mutation.
    let args = ["fetch", URL, "--json"];
    let mut command = f.command(&args);
    command.env("CPF_HTTP_LOG", f.path("transport.jsonl"));
    let output = f.run_command(command, &args, 0);
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["network"]["wire_requests"], 3);
    let bytes = fs::read_to_string(f.path("transport.jsonl")).unwrap();
    let records: Vec<Value> = bytes
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records.len(), 3);
    for (index, status) in [302, 503, 200].into_iter().enumerate() {
        let record = &records[index];
        assert_eq!(record["status"], status);
        assert_eq!(record["host"], "atcoder.jp");
        assert_eq!(record["path"], "/contests/abc400/tasks/abc400_a");
        assert_eq!(record["connection_attempts"], 1);
        assert!(record["time"].as_u64().is_some());
        assert!(record.get("body").is_none());
    }
    assert_eq!(records[0]["hop"], 0);
    assert_eq!(records[1]["hop"], 1);
    assert_eq!(records[2]["hop"], 1);
    assert_eq!(records[2]["retry"], 1);
    assert_eq!(records[0]["wire_bytes"], 0);
    assert_eq!(records[2]["wire_bytes"], page.len());
    assert!(!bytes.contains("temporarily unavailable"));
    f.replay(&[]);
    let args = ["fetch", ID, "--offline", "--json"];
    let mut command = f.command(&args);
    command.env("CPF_HTTP_LOG", f.path("transport.jsonl"));
    f.run_command(command, &args, 0);
    assert_eq!(
        fs::read_to_string(f.path("transport.jsonl")).unwrap(),
        bytes
    );
    f.replay(&[exchange(URL, 200, "unrecognized page")]);
    let args = ["fetch", URL, "--json"];
    let mut command = f.command(&args);
    command.env("CPF_HTTP_LOG", f.path("transport.jsonl"));
    f.run_command(command, &args, 12);
    assert_eq!(
        fs::read_to_string(f.path("transport.jsonl"))
            .unwrap()
            .lines()
            .count(),
        4
    );
}

#[test]
fn diagnostic_log_open_failure_sends_nothing() {
    let f = Fixture::new();
    f.replay(&[]);
    // A directory is unwritable as an append-only log on every platform.
    let args = ["fetch", URL, "--json"];
    let mut command = f.command(&args);
    command.env("CPF_HTTP_LOG", &f.0.0);
    let output = f.run_command(command, &args, 12);
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["network"]["wire_requests"], 0);
    assert_eq!(doc["problems"][0]["failure"]["reason"], "http_log");
}

fn body(site: &str) -> String {
    let name = if site == "atcoder" {
        "modern-english"
    } else {
        "ordinary"
    };
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join(site)
            .join(name)
            .join("body-0.html"),
    )
    .unwrap()
}
type Tree = BTreeMap<PathBuf, Option<Vec<u8>>>;

fn tree(path: &Path) -> Tree {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            // Keep empty directories in listing comparisons too.
            files.insert(PathBuf::from(entry.file_name()), None);
            for (p, bytes) in tree(&entry.path()) {
                files.insert(PathBuf::from(entry.file_name()).join(p), bytes);
            }
        } else {
            files.insert(
                PathBuf::from(entry.file_name()),
                Some(fs::read(entry.path()).unwrap()),
            );
        }
    }
    files
}
#[test]
fn first_refetch_offline_history_and_download_status() {
    let f = Fixture::new();
    let original = body("atcoder");
    let first = f.fetch(&original);
    assert_eq!(first["document"], "fetch");
    assert_eq!(first["problems"][0]["outcome"], "committed");
    assert_eq!(first["network"]["wire_requests"], 1);
    assert_eq!(first["network"]["connection_attempts"], 1);
    let history = f.histories();
    let problem = tree(&f.path(DIR));
    let unchanged = f.fetch(&original);
    assert_eq!(unchanged["problems"][0]["outcome"], "unchanged");
    assert!(unchanged["problems"][0]["txn"].is_null());
    assert_eq!(f.histories(), history);
    assert_eq!(tree(&f.path(DIR)), problem);
    f.replay(&[]);
    let offline = f.json(&["fetch", ID, "--offline", "--json"], 0);
    assert_eq!(offline["network"]["wire_requests"], 0);
    assert_eq!(offline["problems"][0]["provenance"]["from_cache"], true);
    let before = tree(&f.0.0);
    let history = f.run(&["fetch", "--history", ID], 0);
    assert!(String::from_utf8_lossy(&history.stdout).contains("unchanged"));
    assert_eq!(tree(&f.0.0), before);
    f.fetch(&original.replace("1 2", "7 8"));
    let catalog: toml_edit::DocumentMut = fs::read_to_string(f.path(&format!("{DIR}/tests.toml")))
        .unwrap()
        .parse()
        .unwrap();
    let answer = catalog["test"]
        .as_array_of_tables()
        .unwrap()
        .get(0)
        .unwrap()["answer"]
        .as_str()
        .unwrap();
    f.write(&format!("{DIR}/{answer}"), "edited answer\n");
    let changed = original.replace("1 2", "9 8");
    let kept = f.fetch(&changed);
    assert!(
        kept["problems"][0]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["kind"] == "edited_sample_kept")
    );
    let status = f.json(&["status", ID, "--json"], 0);
    assert_eq!(status["problems"][0]["fetch"]["outcome"], "committed");
    let notes = status["problems"][0]["diagnostics"].to_string();
    assert!(notes.contains("unregistered-upstream"), "{status}");
    assert!(notes.contains("sample edited"), "{status}");
    assert!(notes.contains("superseded"), "{status}");
    let human = f.run(&["status", ID], 0);
    assert!(String::from_utf8_lossy(&human.stdout).contains("fetch: committed"));
    // Each invocation rereads the script; offline must use only the cached page.
    f.replay(&[]);
    let output = f.run(&["fetch", ID, "--offline"], 0);
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains(ID));
}

#[test]
fn replay_script_mismatches_are_workspace_errors_with_exchange_details() {
    for mismatch in ["unconsumed", "url", "conditional", "extra"] {
        let f = Fixture::new();
        f.fetch(&body("atcoder"));
        let args: &[&str] = if mismatch == "unconsumed" {
            // The cached page needs no exchange; deliberately leave the online script.
            &["fetch", ID, "--offline", "--json"]
        } else {
            &["fetch", ID, "--json"]
        };
        let expected = match mismatch {
            "unconsumed" => "unconsumed replay exchanges: exchange 1 of 1",
            "url" => {
                f.replay(&[exchange(
                    "https://atcoder.jp/contests/abc400/tasks/abc400_b",
                    200,
                    "unused",
                )]);
                "replay URL/order at exchange 1 of 1"
            }
            "conditional" => {
                let mut e = exchange(URL, 200, "unused");
                e["conditional"] = true.into();
                f.replay(&[e]);
                "replay conditional headers at exchange 1 of 1"
            }
            "extra" => {
                f.replay(&[]);
                "unexpected replay request after 0 exchanges"
            }
            _ => unreachable!(),
        };
        let output = f.run(args, 8);
        let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(doc["document"], "error");
        assert_eq!(doc["class"], "workspace");
        let message = doc["error"]["message"].as_str().unwrap();
        assert!(message.contains("invalid HTTP replay:"), "{message}");
        assert!(message.contains(expected), "{message}");
        assert!(message.contains(URL), "{message}");
        assert!(message.contains("conditional="), "{message}");
        assert!(!String::from_utf8_lossy(&output.stderr).contains("command panicked"));
    }
}

#[test]
fn failures_usage_configuration_workspace_and_partial_precedence() {
    let f = Fixture::new();
    for (status, class) in [
        (401, "auth_required"),
        (403, "challenge"),
        (404, "not_found"),
    ] {
        // A separate permit directory avoids a preceding challenge cooldown.
        let f = Fixture::new();
        f.replay(&[exchange(URL, status, "failure")]);
        let doc = f.json(&["fetch", URL, "--json"], 12);
        assert_eq!(doc["problems"][0]["failure"]["class"], class);
        assert_eq!(doc["problems"][0]["failure"]["http_status"], status);
    }
    let offline = f.json(&["fetch", URL, "--offline", "--json"], 12);
    assert_eq!(offline["problems"][0]["failure"]["class"], "offline_miss");
    let unsupported = f.json(&["fetch", "https://invalid.example/task", "--json"], 12);
    assert_eq!(unsupported["document"], "error");
    assert_eq!(unsupported["class"], "site");
    f.write("cpforge.toml", "schema=1\n[http]\noffline='invalid'\n");
    assert_eq!(f.json(&["fetch", URL, "--json"], 7)["class"], "config");
    f.write("cpforge.toml", "schema=1\n");
    assert_eq!(
        f.json(&["fetch", "local:missing", "--json"], 8)["class"],
        "workspace"
    );
    for args in [
        vec!["fetch", URL, "--only", "A"],
        vec!["fetch", URL, "--all-in-section"],
        vec!["fetch", "--history", "--json"],
        vec!["--problem", "x", "fetch", URL],
    ] {
        f.run(&args, 2);
    }
    let listing = "<a class='contest-title'>Contest</a><div class='table-responsive'><table><thead><tr><th>Task</th></tr></thead><tbody><tr><td><a href='/contests/abc400/tasks/abc400_a'>A</a></td></tr><tr><td><a href='/contests/abc400/tasks/abc400_b'>B</a></td></tr></tbody></table></div>";
    let contest = "https://atcoder.jp/contests/abc400/tasks";
    f.replay(&[exchange(contest, 200, listing)]);
    assert_eq!(
        f.json(&["fetch", contest, "--only", "missing", "--json"], 2)["class"],
        "usage"
    );
    f.replay(&[
        exchange(contest, 200, listing),
        exchange(URL, 200, &body("atcoder")),
        exchange(
            "https://atcoder.jp/contests/abc400/tasks/abc400_b",
            404,
            "missing",
        ),
    ]);
    let partial = f.json(&["fetch", contest, "--json"], 9);
    assert_eq!(partial["selection"]["members"], 2);
    assert_eq!(partial["problems"][1]["failure"]["class"], "not_found");
    let membership: toml_edit::DocumentMut =
        fs::read_to_string(f.path("contests/atcoder-abc400/contest.toml"))
            .unwrap()
            .parse()
            .unwrap();
    assert_eq!(membership["problem"].as_array_of_tables().unwrap().len(), 1);
    f.replay(&[
        exchange(contest, 200, listing),
        exchange(URL, 200, &body("atcoder")),
    ]);
    let only = f.json(
        &[
            "fetch",
            "contest:atcoder-abc400",
            "--only",
            "A",
            "--only",
            "A",
            "--json",
        ],
        0,
    );
    assert_eq!(only["selection"]["members"], 1);
}
fn cses_fixture(name: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("cses")
            .join(name)
            .join("body-0.html"),
    )
    .unwrap()
}

#[test]
fn cses_contest_fetch_refetch_offline_status_fsck_and_selection() {
    let contest = "https://cses.fi/510/list/";
    let a = "https://cses.fi/510/task/A";
    let b = "https://cses.fi/510/task/B2";
    let listing = cses_fixture("contest-list");
    let task = cses_fixture("contest-task");
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[
            exchange(contest, 200, &listing),
            exchange(a, 200, &task),
            exchange(b, 200, &task),
        ]);
        let out = f.json(
            &[
                "fetch",
                "http://cses.fi/510/?x=y#z",
                "--only",
                "B2",
                "--only",
                "A",
                "--only",
                "B2",
                "--json",
            ],
            0,
        );
        assert_eq!(out["selection"]["kind"], "contest");
        assert_eq!(out["selection"]["identity"], "cses:510");
        assert_eq!(out["selection"]["members"], 2);
        assert_eq!(out["network"]["wire_requests"], 3);
        for (i, id) in ["cses:510-a", "cses:510-b2"].iter().enumerate() {
            assert_eq!(out["problems"][i]["identity"], *id);
            assert_eq!(out["problems"][i]["outcome"], "committed");
        }
        let dir = if layout == "flat" {
            "contests/cses-510"
        } else {
            "contests/cses/510"
        };
        let record = f.path(dir).join("contest.toml");
        let before = fs::read(&record).unwrap();
        let membership: toml_edit::DocumentMut =
            std::str::from_utf8(&before).unwrap().parse().unwrap();
        assert_eq!(membership["contest"]["id"].as_str(), Some("cses:510"));
        assert_eq!(membership["contest"]["url"].as_str(), Some(contest));
        let rows = membership["problem"].as_array_of_tables().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.get(0).unwrap()["label"].as_str(), Some("A"));
        assert_eq!(rows.get(1).unwrap()["label"].as_str(), Some("B2"));
        let dir = if layout == "flat" {
            "problems/cses-510-a"
        } else {
            "problems/cses/510-a"
        };
        assert_eq!(
            fs::read(f.path(dir).join("tests").join("sample-1.in")).unwrap(),
            b"1 2\n"
        );
        assert_eq!(
            fs::read(f.path(dir).join("tests").join("sample-1.ans")).unwrap(),
            b"3\n"
        );
        f.replay(&[]);
        let cached = f.json(&["fetch", "contest:cses-510", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert!(
            cached["problems"]
                .as_array()
                .unwrap()
                .iter()
                .all(|p| p["outcome"] == "unchanged" && p["provenance"]["from_cache"] == true)
        );
        assert_eq!(fs::read(record).unwrap(), before);
        let refetched = f.json(&["fetch", "cses:510-a", "--offline", "--json"], 0);
        assert_eq!(refetched["problems"][0]["identity"], "cses:510-a");
        assert_eq!(refetched["problems"][0]["outcome"], "unchanged");
        let status = f.json(&["status", "cses-510/A", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "cses:510-a");
        f.run(&["fsck"], 0);
    }
}

#[test]
fn cses_contest_refusals_preserve_request_and_storage_boundaries() {
    let contest = "https://cses.fi/510/list/";
    let listing = cses_fixture("contest-51");
    for only in [None, Some("missing")] {
        let f = Fixture::new();
        f.replay(&[exchange(contest, 200, &listing)]);
        let args = if let Some(label) = only {
            vec!["fetch", contest, "--only", label, "--json"]
        } else {
            vec!["fetch", contest, "--json"]
        };
        let command = f.command(&args);
        // Replay completion rejects an omitted enumeration or extra member call.
        let out = f.run_command(command, &args, 2);
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(doc["class"], "usage");
        assert!(!f.path("contests").exists());
        assert!(!f.path("problems").exists());
        assert!(!f.path(".cpforge/fetch").exists());
        assert!(!f.path(".cpforge/downloads").exists());
    }
    for url in [
        "https://cses.fi/boi/list/",
        "https://cses.fi/510/text/1/",
        "https://cses.fi/510/task/a",
    ] {
        let f = Fixture::new();
        let out = f.json(&["fetch", url, "--json"], 12);
        assert_eq!(out["class"], "site");
        if url.contains("/boi/") {
            assert!(
                out["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("open one of its numbered contests instead")
            );
        }
    }
    let f = Fixture::new();
    f.run(
        &["fetch", "https://cses.fi/510/task/A", "--all-in-section"],
        2,
    );
}

#[test]
fn cses_section_selects_once_in_listing_order() {
    let f = Fixture::new();
    let list = "<div class='content'><h2>Section</h2><ul class='task-list'><li><a href='/problemset/task/1'>One</a></li><li><a href='/problemset/task/2'>Two</a></li></ul></div>";
    f.replay(&[
        exchange("https://cses.fi/problemset/", 200, list),
        exchange("https://cses.fi/problemset/task/2", 200, &body("cses")),
    ]);
    let doc = f.json(
        &[
            "fetch",
            "https://cses.fi/problemset/task/1",
            "--all-in-section",
            "--only",
            "2",
            "--json",
        ],
        0,
    );
    assert_eq!(doc["selection"]["kind"], "problem_set");
    assert!(doc["selection"]["identity"].is_null());
    assert_eq!(doc["problems"][0]["identity"], "cses:2");
    assert!(
        !f.path("contests").exists() || fs::read_dir(f.path("contests")).unwrap().next().is_none()
    );
}
#[test]
fn unchanged_fetch_after_restore_keeps_restore_idempotent() {
    let f = Fixture::new();
    f.fetch(&body("atcoder"));
    // Archive inventory resolves a solution target, which needs a language;
    // set it after the fetch so the fetched problem is unchanged.
    f.write("cpforge.toml", "schema=1\ndefault_language='cpp'\n");
    // Archive roots must be disjoint from the workspace (archive §4.2).
    let archive_root = Directory::new();
    let archive = archive_root.0.clone();
    let output = f
        .command(&["archive", ID, "--apply", "--cleanup", "keep", "--json"])
        .arg("--to")
        .arg(&archive)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    let snapshot = doc["problems"][0]["snapshot"]["path"]
        .as_str()
        .unwrap()
        .split('/')
        .fold(archive, |p, c| p.join(c));
    fs::remove_dir_all(f.path(DIR)).unwrap();
    fs::remove_dir_all(f.path(".cpforge/fetch/atcoder-abc400_a")).unwrap();
    let snapshot = snapshot.to_str().unwrap();
    f.json(&["restore", snapshot, "--json"], 0);
    let history = f.histories();
    let problem = tree(&f.path(DIR));
    let doc = f.fetch(&body("atcoder"));
    assert_eq!(doc["problems"][0]["outcome"], "unchanged");
    assert_eq!(f.histories(), history);
    assert_eq!(tree(&f.path(DIR)), problem);
    let before = tree(&f.0.0);
    let doc = f.json(&["restore", snapshot, "--json"], 0);
    assert!(
        doc["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == "already_restored")
    );
    assert_eq!(tree(&f.0.0), before);
}

#[test]
fn problem_failures_preserve_existing_trees() {
    for case in [
        "unrecognized",
        "login",
        "challenge",
        "401",
        "403",
        "404",
        "not_available",
        "charset",
        "pairing",
        "status",
        "rate",
        "utf8",
        "kind",
        "offline",
    ] {
        let f = Fixture::new();
        let before = f.seed_trees("atcoder", URL);
        let original = body("atcoder");
        let (status, page, class, reason) = match case {
            "unrecognized" => (
                200,
                "unknown document".to_owned(),
                "unrecognized",
                "markers",
            ),
            "login" => (200, "<form>Sign in</form>".to_owned(), "auth_required", ""),
            "challenge" => (
                200,
                "<title>Just a moment</title>".to_owned(),
                "challenge",
                "",
            ),
            "401" => (401, String::new(), "auth_required", ""),
            "403" => (403, String::new(), "challenge", ""),
            "404" => (404, String::new(), "not_found", ""),
            "not_available" => (
                200,
                "<div class='alert-warning'>Contest has not started</div>".to_owned(),
                "not_available",
                "",
            ),
            "charset" => (200, original, "unsupported", "charset"),
            "pairing" => (
                200,
                original.replace("Sample Output 1", "Sample Output 2"),
                "parser_failure",
                "pairing",
            ),
            "status" => (418, String::new(), "network", "status"),
            "rate" => (429, String::new(), "rate_limited", ""),
            "utf8" => (200, original, "parser_failure", "utf8"),
            "kind" => (
                200,
                format!("{original}<p>output-only problem</p>"),
                "unsupported",
                "kind",
            ),
            "offline" => (200, String::new(), "offline_miss", ""),
            _ => unreachable!(),
        };
        let mut e = exchange(URL, status, &page);
        if case == "charset" {
            e["headers"] = json!([["content-type", "text/html; charset=latin1"]]);
        } else if case == "rate" {
            e["headers"] = json!([["retry-after", "120"]]);
        } else if case == "utf8" {
            let mut bytes = page.into_bytes();
            bytes.push(0xff);
            e["body"] = json!("");
            e["body_bytes"] = json!(bytes);
        }
        let doc = if case == "offline" {
            fs::remove_dir_all(f.path(".cpforge/cache/http")).unwrap();
            f.replay(&[]);
            f.json(&["fetch", URL, "--offline", "--json"], 12)
        } else {
            f.replay(&[e]);
            f.json(&["fetch", URL, "--json"], 12)
        };
        assert_eq!(
            doc["network"]["wire_requests"],
            u32::from(case != "offline")
        );
        assert_eq!(doc["network"]["retries"], 0);
        assert_eq!(
            doc["problems"][0]["failure"]["http_status"],
            if case == "offline" {
                Value::Null
            } else {
                json!(status)
            }
        );
        f.assert_failed_trees(&before, "atcoder-abc400_a", &doc, (class, reason));
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn fetch_cancellation_and_failed_delivery_are_isolated() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "isolated_fetch_cancellation_and_failed_delivery",
            "--test-threads=1",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
}
#[cfg(feature = "storage-test-hooks")]
#[test]
#[ignore = "run single-threaded by fetch_cancellation_and_failed_delivery_are_isolated"]
fn isolated_fetch_cancellation_and_failed_delivery() {
    use std::io::{BufRead, BufReader, Read, Write};
    for (point, broken) in [
        ("fetch.before_selection", false),
        ("fetch.before_network", false),
        ("fetch.before_network", true),
    ] {
        let f = Fixture::new();
        let ready = f.path("signal-ready");
        let mut command = f.command(&["fetch", URL, "--offline", "--json"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::{
                Console::AllocConsole, Threading::CREATE_NEW_PROCESS_GROUP,
            };
            unsafe {
                AllocConsole();
            }
            command.creation_flags(CREATE_NEW_PROCESS_GROUP);
        }
        let mut child = command
            .env("CPF_STORAGE_PAUSE_AT", point)
            .env("CPF_STORAGE_SIGNAL_READY", &ready)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = child.stderr.take().unwrap();
        let (send, recv) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut stderr = BufReader::new(stderr);
            let mut marker = String::new();
            stderr.read_line(&mut marker).unwrap();
            send.send(marker).unwrap();
            let mut bytes = Vec::new();
            stderr.read_to_end(&mut bytes).unwrap();
            bytes
        });
        let marker = recv
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|e| {
                let _ = child.kill();
                let _ = child.wait();
                panic!("fetch barrier: {e}");
            });
        assert_eq!(marker.trim_end(), format!("CPF-PAUSED {point}"));
        if broken {
            drop(child.stdout.take());
        }
        #[cfg(unix)]
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent};
            assert_ne!(
                unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id()) },
                0
            );
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready.exists() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("signal readiness");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        child.stdin.as_mut().unwrap().write_all(b"x").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("fetch cancellation watchdog");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let output = child.wait_with_output().unwrap();
        let stderr = reader.join().unwrap();
        if broken {
            assert_eq!(output.status.code(), Some(11), "{output:?} {stderr:?}");
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                assert_eq!(output.status.signal(), Some(libc::SIGINT));
            }
            #[cfg(windows)]
            assert_eq!(output.status.code(), Some(6));
            let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
            if point == "fetch.before_selection" {
                assert_eq!(doc["document"], "error");
                assert_eq!(doc["class"], "cancelled");
            } else {
                assert_eq!(doc["document"], "fetch");
                assert_eq!(doc["cancelled"], true);
                assert_eq!(doc["problems"][0]["outcome"], "cancelled");
            }
        }
    }
}

#[test]
fn metadata_conflict_is_partial_and_invalid_catalog_is_workspace_failure() {
    let f = Fixture::new();
    let original = body("atcoder");
    f.fetch(&original);
    let path = f.path(&format!("{DIR}/problem.toml"));
    let metadata = fs::read_to_string(&path).unwrap();
    assert!(metadata.contains("New Problem"));
    // An edit made before step 0 is the baseline, not a step-6 conflict.
    fs::write(&path, metadata.replace("New Problem", "Earlier user title")).unwrap();
    f.replay(&[exchange(
        URL,
        200,
        &original.replace("New Problem", "Upstream title"),
    )]);
    let doc = f.json(&["fetch", ID, "--json"], 0);
    assert_eq!(doc["problems"][0]["outcome"], "committed");
    assert!(
        doc["problems"][0]["findings"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let metadata = fs::read_to_string(&path).unwrap();
    assert!(metadata.contains("Upstream title"));

    // A real per-field conflict needs a save after step 2 has fixed old/new.
    #[cfg(feature = "storage-test-hooks")]
    {
        use std::io::{BufRead, BufReader, Read, Write};
        f.replay(&[exchange(
            URL,
            200,
            &original.replace("New Problem", "Next upstream title"),
        )]);
        let args = ["fetch", ID, "--json"];
        let mut child = f
            .command(&args)
            .env("CPF_STORAGE_PAUSE_AT", "fetch.before_metadata")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, recv) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut stdout = BufReader::new(stdout);
            let mut marker = String::new();
            stdout.read_line(&mut marker).unwrap();
            send.send(marker).unwrap();
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes).unwrap();
            bytes
        });
        let marker = recv
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|e| {
                let _ = child.kill();
                let _ = child.wait();
                panic!("fetch metadata barrier: {e}");
            });
        if marker.trim_end() != "CPF-PAUSED fetch.before_metadata" {
            let _ = child.kill();
            let _ = child.wait();
            panic!("unexpected fetch metadata barrier: {marker:?}");
        }
        // old = Upstream title, new = Next upstream title, current = User title.
        fs::write(&path, metadata.replace("Upstream title", "User title")).unwrap();
        child.stdin.take().unwrap().write_all(b"x").unwrap();
        f.finish_child(child, &args, 9);
        let doc: Value = serde_json::from_slice(&reader.join().unwrap()).unwrap();
        assert_eq!(doc["problems"][0]["outcome"], "committed");
        assert!(
            doc["problems"][0]["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["kind"] == "metadata_conflict" && n["detail"] == "title")
        );
        assert!(fs::read_to_string(&path).unwrap().contains("User title"));
    }
    f.write(&format!("{DIR}/tests.toml"), "schema=1\ninvalid [");
    f.replay(&[]);
    let doc = f.json(&["fetch", ID, "--offline", "--json"], 8);
    assert_eq!(doc["problems"][0]["outcome"], "refused");
    assert_eq!(doc["network"]["wire_requests"], 0);
}
#[test]
fn conditional_revalidation_counts_the_response_and_keeps_history() {
    let f = Fixture::new();
    let mut e = exchange(URL, 200, &body("atcoder"));
    e["headers"] = json!([
        ["content-type", "text/html; charset=utf-8"],
        ["etag", "\"v1\""]
    ]);
    f.replay(&[e]);
    f.json(&["fetch", URL, "--json"], 0);
    let history = f.histories();
    let mut e = exchange(URL, 304, "");
    e["conditional"] = true.into();
    f.replay(&[e]);
    let doc = f.json(&["fetch", ID, "--json"], 0);
    assert_eq!(doc["network"]["revalidated"], 1);
    assert_eq!(doc["network"]["wire_requests"], 1);
    assert_eq!(doc["problems"][0]["provenance"]["from_cache"], true);
    assert_eq!(f.histories(), history);
}

#[test]
fn redirect_and_retry_totals_include_failed_wire_requests() {
    for redirect in [false, true] {
        let f = Fixture::new();
        let mut first = exchange(URL, if redirect { 302 } else { 503 }, "");
        let target = format!("{URL}?lang=en");
        first["headers"] = if redirect {
            json!([["location", target]])
        } else {
            json!([["retry-after", "0"]])
        };
        f.replay(&[
            first,
            exchange(if redirect { &target } else { URL }, 200, &body("atcoder")),
        ]);
        let doc = f.json(&["fetch", URL, "--json"], 0);
        assert_eq!(doc["network"]["wire_requests"], 2);
        assert_eq!(doc["network"]["connection_attempts"], 2);
        assert_eq!(doc["network"]["redirects"], u32::from(redirect));
        assert_eq!(doc["network"]["retries"], u32::from(!redirect));
    }
}
#[test]
fn a_listing_over_fifty_members_is_usage_before_any_problem_attempt() {
    use std::fmt::Write as _;
    let f = Fixture::new();
    let mut listing = "<a class='contest-title'>Contest</a><div class='table-responsive'><table><thead><tr><th>Task</th></tr></thead><tbody>".to_owned();
    for i in 1..=51 {
        let _ = write!(
            listing,
            "<tr><td><a href='/contests/abc400/tasks/abc400_t{i}'>T{i}</a></td></tr>"
        );
    }
    listing.push_str("</tbody></table></div>");
    let url = "https://atcoder.jp/contests/abc400/tasks";
    f.replay(&[exchange(url, 200, &listing)]);
    let doc = f.json(&["fetch", url, "--json"], 2);
    assert_eq!(doc["document"], "error");
    assert_eq!(doc["class"], "usage");
    assert!(!f.path(".cpforge/fetch").exists());
}

#[test]
fn override_configuration_controls_creation_language_and_offline_mode() {
    let f = Fixture::new();
    f.write("user.toml", "schema=1\ndefault_language='python'\n[languages.python]\ntemplate={path='starter.py'}\n[sites.atcoder]\nlanguage='ja'\n");
    f.write("starter.py", "print('starter')\n");
    f.fetch(&body("atcoder"));
    assert_eq!(
        fs::read(f.path(&format!("{DIR}/main.py"))).unwrap(),
        b"print('starter')\n"
    );
    let catalog: toml_edit::DocumentMut = fs::read_to_string(f.path(&format!("{DIR}/tests.toml")))
        .unwrap()
        .parse()
        .unwrap();
    let input = catalog["test"]
        .as_array_of_tables()
        .unwrap()
        .get(0)
        .unwrap()["input"]
        .as_str()
        .unwrap();
    assert_eq!(fs::read(f.path(&format!("{DIR}/{input}"))).unwrap(), b"4\n");
    let user = fs::read_to_string(f.path("user.toml")).unwrap();
    f.write("user.toml", format!("{user}\n[http]\noffline=true\n"));
    f.replay(&[]);
    let doc = f.json(&["fetch", ID, "--json"], 0);
    assert_eq!(doc["network"]["offline"], true);
    assert_eq!(doc["network"]["wire_requests"], 0);
}
#[test]
fn disable_removed_changes_only_the_removed_entry() {
    let f = Fixture::new();
    let original = body("atcoder");
    let two=original.replace("</span></div>","<section><h3>Sample Input 2</h3><pre>8</pre></section><section><h3>Sample Output 2</h3><pre>9</pre></section></span></div>");
    f.fetch(&two);
    let samples = tree(&f.path(&format!("{DIR}/tests")));
    f.replay(&[exchange(URL, 200, &original)]);
    let doc = f.json(&["fetch", ID, "--disable-removed", "--json"], 0);
    assert!(
        doc["problems"][0]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["kind"] == "removed_upstream" && n["ordinal"] == 2)
    );
    let catalog: toml_edit::DocumentMut = fs::read_to_string(f.path(&format!("{DIR}/tests.toml")))
        .unwrap()
        .parse()
        .unwrap();
    let entries = catalog["test"].as_array_of_tables().unwrap();
    assert_eq!(entries.get(1).unwrap()["enabled"].as_bool(), Some(false));
    assert_eq!(tree(&f.path(&format!("{DIR}/tests"))), samples);
}

#[test]
fn fsck_removes_only_malformed_fetch_journal() {
    for classification in ["malformed", "too_new", "unreadable"] {
        let f = Fixture::new();
        f.write(
            &format!("{DIR}/problem.toml"),
            format!("schema=1\n[problem]\nid='{ID}'\nurl='{URL}'\n"),
        );
        f.write(&format!("{DIR}/tests.toml"), b"schema=1\n");
        f.write(&format!("{DIR}/tests/sample-1.in"), b"unclaimed input\r\n");
        f.write(&format!("{DIR}/tests/sample-1.ans"), b"unclaimed answer\0");
        let journal = ".cpforge/fetch/atcoder-abc400_a/journal.toml";
        if classification == "unreadable" {
            fs::create_dir_all(f.path(journal)).unwrap();
            f.write(&format!("{journal}/keep"), b"directory journal");
        } else {
            f.write(
                journal,
                if classification == "too_new" {
                    "schema=3\nfuture=true\n"
                } else {
                    "schema=1\nnot toml ["
                },
            );
        }
        let before = tree(&f.path(DIR));
        let records = tree(&f.path(".cpforge/fetch"));
        let doc = f.json(&["fetch", ID, "--json"], 8);
        assert_eq!(doc["document"], "fetch", "{classification}: {doc}");
        assert_eq!(doc["network"]["wire_requests"], 0);
        assert_eq!(doc["problems"][0]["outcome"], "refused");
        assert!(
            doc["problems"][0]["findings"]
                .to_string()
                .contains(classification),
            "{doc}"
        );
        assert!(!f.path(".cpforge/downloads").exists());
        assert_eq!(tree(&f.path(DIR)), before);
        assert_eq!(tree(&f.path(".cpforge/fetch")), records);
        let output = f.run(&["fsck", "--apply"], 0);
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(tree(&f.path(DIR)), before);
        if classification == "malformed" {
            assert!(
                text.contains("removed malformed fetch journal; samples kept"),
                "{text}"
            );
            assert!(!f.path(journal).exists());
            let doc = f.json(&["status", ID, "--json"], 0);
            assert_eq!(
                doc["problems"][0]["untracked"],
                json!([
                    {"utf8":"tests/sample-1.ans"}, {"utf8":"tests/sample-1.in"}
                ])
            );
        } else {
            assert_eq!(tree(&f.path(".cpforge/fetch")), records);
            f.json(&["fetch", ID, "--json"], 8);
            assert_eq!(tree(&f.path(".cpforge/fetch")), records);
        }
    }
}

#[test]
fn fetch_preserves_judging_tables_byte_for_byte() {
    let f = Fixture::new();
    let original = body("atcoder");
    f.fetch(&original);
    let path = format!("{DIR}/problem.toml");
    let mut record = fs::read_to_string(f.path(&path)).unwrap();
    let tables = "\n# local judging\n[config] # config decor\nlanguage  = 'cpp' # language\ncompare = { tokens = true } # comparator\n\n[check] # check decor\nkind  = 'interactive'\nchecker = { program = 'judges/checker', profile = 'simple' }\nanswer = 'file' # answer policy\n[check.interactive]\ninteractor = { program = 'judges/interactor', profile = 'testlib' }\nchecking = 'interactor+checker'\n";
    record.push_str(tables);
    f.write(&path, &record);
    let contest = "schema=1\n# user contest keys\ntags = [ 'practice' ] # tags\n[[problem]]\nid='atcoder:abc400_a'\nlabel = 'mine' # label\nlimits = { time_ms = 7000 } # override\nuser_key  = 42 # unknown\n";
    f.write("contests/practice/contest.toml", contest);
    let commands =
        "schema=1\n[commands.keep]\nargv = ['local-tool', 'judges/checker'] # user command\n";
    f.write("cpforge.toml", commands);
    // Hints belong inside the chosen statement language. The page also carries
    // command/path-looking text that must remain untrusted prose.
    let page = original.replace("New Problem", "Changed title").replace("2 sec", "3 sec").replace("<span class=\"lang-en\">", "<span class=\"lang-en\"><p>This is an interactive problem. Print any valid answer. The absolute or relative error must not exceed 1e-6. Run evil-tool; checker=/tmp/evil; interactor=judges/evil; compare=float.</p>");
    let doc = f.fetch(&page);
    assert_eq!(doc["problems"][0]["outcome"], "committed");
    let warnings: Vec<_> = doc["problems"][0]["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        warnings,
        [
            "zero_samples",
            "tolerance_hint",
            "multiple_answers_hint",
            "interactive_samples_skipped"
        ]
    );
    let after = fs::read_to_string(f.path(&path)).unwrap();
    assert_eq!(
        after.split_once("\n# local judging").unwrap().1,
        tables.strip_prefix("\n# local judging").unwrap()
    );
    let parsed: toml_edit::DocumentMut = after.parse().unwrap();
    assert_eq!(parsed["problem"]["title"].as_str(), Some("Changed title"));
    assert_eq!(parsed["problem"]["kind"].as_str(), Some("interactive"));
    assert_eq!(
        parsed["problem"]["limits"]["time_ms"].as_integer(),
        Some(3000)
    );
    assert_eq!(
        fs::read(f.path("contests/practice/contest.toml")).unwrap(),
        contest.as_bytes()
    );
    assert_eq!(
        fs::read(f.path("cpforge.toml")).unwrap(),
        commands.as_bytes()
    );
}

#[test]
fn canonical_golden_table_is_published_exactly() {
    let cases = [
        ("1 2\n", "1 2\n"),
        ("\n1 2\n", "1 2\n"),
        ("\n\n1\n", "\n1\n"),
        ("1 2", "1 2\n"),
        ("1\n\n", "1\n\n"),
        ("a&lt;b&amp;c&#x41;&#66;&nbsp;d", "a<b&cAB d\n"),
        ("1<br>2<br/>3", "1\n2\n3\n"),
        ("1\r\n2\r3", "1\n2\n3\n"),
        ("1&#13;&#10;2&#13;3", "1\n2\n3\n"),
        ("1 \n2\t ", "1 \n2\t \n"),
        ("é", "é\n"),
        ("1\u{a0}2", "1 2\n"),
        ("", ""),
        ("\n", ""),
        (" ", " \n"),
        ("<var>N</var> <span>3</span>", "N 3\n"),
        ("1<!-- c -->2", "12\n"),
        ("&#0;", "\u{fffd}\n"),
    ];
    for (source, expected) in cases {
        let f = Fixture::new();
        let page = format!(
            "<span class='h2'>A - Golden</span><p>Time Limit: 2 sec / Memory Limit: 1024 MB</p><div id='task-statement'><span class='lang-en'><section><h3>Sample Input 1</h3><pre>{source}</pre></section><section><h3>Sample Output 1</h3><pre>{source}</pre></section></span></div>"
        );
        let doc = f.fetch(&page);
        assert_eq!(doc["problems"][0]["outcome"], "committed");
        let catalog: toml_edit::DocumentMut =
            fs::read_to_string(f.path(&format!("{DIR}/tests.toml")))
                .unwrap()
                .parse()
                .unwrap();
        let entries = catalog["test"].as_array_of_tables().unwrap();
        assert_eq!(entries.len(), 1);
        for side in ["input", "answer"] {
            let registered = entries.get(0).unwrap()[side].as_str().unwrap();
            assert_eq!(
                fs::read(f.path(&format!("{DIR}/{registered}"))).unwrap(),
                expected.as_bytes(),
                "{source:?}"
            );
        }
    }
    for mode in ["utf8", "header", "meta", "bom", "override"] {
        let f = Fixture::new();
        let original = body("atcoder");
        let mut e = exchange(URL, 200, &original);
        match mode {
            "utf8" => {
                let mut bytes = original.as_bytes().to_vec();
                bytes.push(0xff);
                e["body"] = json!("");
                e["body_bytes"] = json!(bytes);
            }
            "header" => e["headers"] = json!([["content-type", "text/html; charset=iso-8859-1"]]),
            "meta" => {
                e["headers"] = json!([]);
                e["body"] = json!(format!("<meta charset='windows-1252'>{original}"));
            }
            "bom" => e["body"] = json!(format!("\u{feff}{original}")),
            "override" => e["body"] = json!(format!("<meta charset='windows-1252'>{original}")),
            _ => unreachable!(),
        }
        f.replay(&[e]);
        let accepted = matches!(mode, "bom" | "override");
        let doc = f.json(&["fetch", URL, "--json"], if accepted { 0 } else { 12 });
        if accepted {
            assert_eq!(
                fs::read(f.path(&format!("{DIR}/tests/sample-1.in"))).unwrap(),
                b"1 2\n"
            );
            assert_eq!(
                fs::read(f.path(&format!("{DIR}/tests/sample-1.ans"))).unwrap(),
                b"3\n"
            );
        } else {
            assert_eq!(
                doc["problems"][0]["failure"]["class"],
                if mode == "utf8" {
                    "parser_failure"
                } else {
                    "unsupported"
                }
            );
            assert_eq!(
                doc["problems"][0]["failure"]["reason"],
                if mode == "utf8" { "utf8" } else { "charset" }
            );
            assert!(!f.path(DIR).exists());
            assert!(f.histories().is_empty());
            assert!(
                !f.path(".cpforge/fetch/atcoder-abc400_a/journal.toml")
                    .exists()
            );
            assert_eq!(
                fs::read_dir(f.path(".cpforge/downloads")).unwrap().count(),
                0
            );
        }
    }
}

#[test]
fn unwritable_status_is_command_warning_only() {
    let f = Fixture::new();
    let original = body("atcoder");
    f.fetch(&original);
    let status = f.path(".cpforge/fetch/atcoder-abc400_a/status.toml");
    fs::remove_file(&status).unwrap();
    fs::create_dir(&status).unwrap();
    f.write(
        ".cpforge/fetch/atcoder-abc400_a/status.toml/keep",
        b"keep status directory",
    );
    let changed = original
        .replace("New Problem", "Changed title")
        .replace("1 2", "7 8");
    let doc = f.fetch(&changed);
    let problem = &doc["problems"][0];
    assert_eq!(problem["outcome"], "committed");
    assert_eq!(
        problem["findings"],
        json!([{"kind":"updated", "ordinal":1, "test":"sample-1", "detail":null}])
    );
    let warnings = problem["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{doc}");
    assert_eq!(warnings[0]["kind"], "status_not_written");
    assert_eq!(warnings[0]["ordinal"], Value::Null);
    assert_eq!(warnings[0]["test"], Value::Null);
    assert_eq!(warnings[0].as_object().unwrap().len(), 4);
    assert!(
        warnings[0]["detail"]
            .as_str()
            .unwrap()
            .contains("status.toml"),
        "{doc}"
    );
    let txn = problem["txn"].as_str().unwrap();
    let history: toml_edit::DocumentMut =
        fs::read_to_string(f.path(&format!(".cpforge/fetch/atcoder-abc400_a/txn-{txn}.toml")))
            .unwrap()
            .parse()
            .unwrap();
    assert_eq!(history["outcome"].as_str(), Some("committed"));
    assert_eq!(history["pair"][0]["outcome"].as_str(), Some("updated"));
    assert_eq!(history["file"].as_array_of_tables().unwrap().len(), 4);
    assert_eq!(f.histories().len(), 2);
    let catalog: toml_edit::DocumentMut = fs::read_to_string(f.path(&format!("{DIR}/tests.toml")))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(catalog["fetch"]["txn"].as_str(), problem["txn"].as_str());
    assert_eq!(
        catalog["test"][0]["input"].as_str(),
        Some("tests/sample-1.r2.in")
    );
    assert_eq!(
        fs::read(f.path(&format!("{DIR}/tests/sample-1.r2.in"))).unwrap(),
        b"7 8\n"
    );
    let metadata: toml_edit::DocumentMut =
        fs::read_to_string(f.path(&format!("{DIR}/problem.toml")))
            .unwrap()
            .parse()
            .unwrap();
    assert_eq!(metadata["problem"]["title"].as_str(), Some("Changed title"));
    assert_eq!(
        fs::read(status.join("keep")).unwrap(),
        b"keep status directory"
    );
    assert!(
        !f.path(".cpforge/fetch/atcoder-abc400_a/journal.toml")
            .exists()
    );
}

fn padded_record(text: &str, size: usize) -> Vec<u8> {
    assert!(text.len() + 2 <= size);
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(b'#');
    bytes.resize(size - 1, b'p');
    bytes.push(b'\n');
    bytes
}

#[test]
fn size_preflight_refuses_before_journal() {
    const CAP: usize = 1024 * 1024;
    for (record, changed) in [
        ("problem.toml", false),
        ("problem.toml", true),
        ("tests.toml", true),
    ] {
        let f = Fixture::new();
        let original = body("atcoder").replace("New Problem", "X");
        f.fetch(&original);
        let path = format!("{DIR}/{record}");
        let text = fs::read_to_string(f.path(&path)).unwrap();
        f.write(
            &path,
            padded_record(&text, CAP - if record == "problem.toml" { 500 } else { 1 }),
        );
        let before = tree(&f.path(DIR));
        let history = f.histories();
        let page = original.replace("A - X", &format!("A - {}", "t".repeat(1024)));
        let page = if changed {
            page.replace("1 2", "7 8")
        } else {
            page
        };
        f.replay(&[exchange(URL, 200, &page)]);
        let doc = f.json(&["fetch", ID, "--json"], 8);
        assert_eq!(doc["problems"][0]["outcome"], "refused");
        let mut expected = Vec::new();
        if changed {
            expected.push(json!({"kind":"updated", "ordinal":1, "test":"sample-1", "detail":null}));
        }
        expected
            .push(json!({"kind":"record_too_large", "ordinal":null, "test":null, "detail":null}));
        assert_eq!(doc["problems"][0]["findings"], json!(expected));
        assert_eq!(doc["problems"][0]["txn"], Value::Null);
        assert_eq!(tree(&f.path(DIR)), before);
        assert_eq!(f.histories(), history);
        assert!(
            !f.path(".cpforge/fetch/atcoder-abc400_a/journal.toml")
                .exists()
        );
        assert_eq!(
            fs::read_dir(f.path(".cpforge/downloads")).unwrap().count(),
            0
        );
    }
}

fn sample_page(count: usize, prefix: &str) -> String {
    let mut page = String::from(
        "<span class='h2'>A - Bounded</span><p>Time Limit: 2 sec / Memory Limit: 1024 MB</p><div id='task-statement'><span class='lang-en'>",
    );
    use std::fmt::Write as _;
    for k in 1..=count {
        write!(page, "<section><h3>Sample Input {k}</h3><pre>{prefix} input {k}</pre></section><section><h3>Sample Output {k}</h3><pre>{prefix} answer {k}</pre></section>").unwrap();
    }
    page.push_str("</span></div>");
    page
}

#[test]
fn bounded_history_plan_refuses_oversize_catalog_before_journal() {
    const CAP: usize = 1024 * 1024;
    let f = Fixture::new();
    let first = sample_page(64, "old");
    let second = sample_page(64, "new");
    f.fetch(&first);
    // A reference transaction demonstrates the largest legal file list:
    // 64 pairs, each with its two publications and two superseded paths.
    let reference = Fixture::new();
    reference.fetch(&first);
    let committed = reference.fetch(&second);
    let txn = committed["problems"][0]["txn"].as_str().unwrap();
    let history =
        fs::read(reference.path(&format!(".cpforge/fetch/atcoder-abc400_a/txn-{txn}.toml")))
            .unwrap();
    assert!(history.len() <= CAP);
    let doc: toml_edit::DocumentMut = std::str::from_utf8(&history).unwrap().parse().unwrap();
    assert_eq!(doc["pair"].as_array_of_tables().unwrap().len(), 64);
    assert_eq!(doc["file"].as_array_of_tables().unwrap().len(), 256);
    let path = format!("{DIR}/tests.toml");
    let catalog = fs::read_to_string(f.path(&path)).unwrap();
    f.write(&path, padded_record(&catalog, CAP - 1));
    let before = tree(&f.path(DIR));
    let histories = f.histories();
    f.replay(&[exchange(URL, 200, &second)]);
    let refused = f.json(&["fetch", ID, "--json"], 8);
    let mut expected: Vec<Value> = (1..=64)
        .map(
            |k| json!({"kind":"updated", "ordinal":k, "test":format!("sample-{k}"), "detail":null}),
        )
        .collect();
    expected.push(json!({"kind":"record_too_large", "ordinal":null, "test":null, "detail":null}));
    assert_eq!(refused["problems"][0]["findings"], json!(expected));
    assert_eq!(refused["problems"][0]["outcome"], "refused");
    assert_eq!(refused["problems"][0]["txn"], Value::Null);
    assert_eq!(tree(&f.path(DIR)), before);
    assert_eq!(f.histories(), histories);
    assert!(
        !f.path(".cpforge/fetch/atcoder-abc400_a/journal.toml")
            .exists()
    );
    assert_eq!(
        fs::read_dir(f.path(".cpforge/downloads")).unwrap().count(),
        0
    );
}

#[test]
fn history_lists_every_class_and_status_counts_roles() {
    let f = Fixture::new();
    let original = body("atcoder");
    let first = f.fetch(&original);
    let first_txn = first["problems"][0]["txn"].as_str().unwrap();
    let initial_history = fs::read_to_string(f.path(&format!(
        ".cpforge/fetch/atcoder-abc400_a/txn-{first_txn}.toml"
    )))
    .unwrap();
    for path in f.histories().keys() {
        fs::remove_file(path).unwrap();
    }
    fs::remove_file(f.path(".cpforge/lock")).unwrap();
    let mut expected = format!("{ID}\n");
    for (i, class) in [
        "committed",
        "rolled_back",
        "conflict",
        "failed",
        "malformed",
        "too_new",
    ]
    .into_iter()
    .enumerate()
    {
        let txn = format!("2026112310150012{i}-0123456789abcdef");
        let path = format!(".cpforge/fetch/atcoder-abc400_a/txn-{txn}.toml");
        if matches!(class, "malformed" | "too_new") {
            f.write(
                &path,
                if class == "too_new" {
                    "schema=3\nfuture=true\n"
                } else {
                    "schema=1\ninvalid ["
                },
            );
            expected.push_str(&format!("  txn-{txn}.toml: {class}\n"));
        } else {
            let mut doc: toml_edit::DocumentMut = initial_history.parse().unwrap();
            doc["txn"] = toml_edit::value(&txn);
            doc["outcome"] = toml_edit::value(class);
            if class != "committed" {
                for file in doc["file"].as_array_of_tables_mut().unwrap().iter_mut() {
                    file["role"] = toml_edit::value("unreferenced");
                }
            }
            f.write(&path, doc.to_string());
            expected.push_str(&format!("  txn-{txn}.toml: valid {txn} {class}\n"));
        }
    }
    let status = "schema=1\nattempted_at='2026-11-23T10:15:00Z'\noutcome='unchanged'\nrecovered=false\nreason=''\n";
    f.write(".cpforge/fetch/atcoder-abc400_a/status.toml", status);
    expected.push_str("  status.toml: valid 2026-11-23T10:15:00Z unchanged\n");
    f.replay(&[]);
    let before = tree(&f.0.0);
    let out = f.run(&["fetch", "--history", ID], 0);
    assert_eq!(out.stdout, expected.as_bytes());
    assert_eq!(tree(&f.0.0), before);
    assert!(!f.path(".cpforge/lock").exists());
    for path in f.histories().keys() {
        fs::remove_file(path).unwrap();
    }
    fs::remove_file(f.path(".cpforge/fetch/atcoder-abc400_a/status.toml")).unwrap();
    let before = tree(&f.0.0);
    assert_eq!(f.run(&["fetch", "--history", ID], 0).stdout, b"");
    assert_eq!(tree(&f.0.0), before);
    assert!(!f.path(".cpforge/lock").exists());
    fs::remove_dir(f.path(".cpforge/fetch/atcoder-abc400_a")).unwrap();
    let before = tree(&f.0.0);
    assert_eq!(f.run(&["fetch", "--history", ID], 0).stdout, b"");
    assert_eq!(tree(&f.0.0), before);
    assert!(!f.path(".cpforge/lock").exists());
    fs::remove_file(f.path("cpforge.toml")).unwrap();
    let before = tree(&f.0.0);
    f.run(&["fetch", "--history", ID], 8);
    assert_eq!(tree(&f.0.0), before);

    let f = Fixture::new();
    f.fetch(&original);
    let second = f.fetch(&original.replace("1 2", "7 8"));
    f.write(&format!("{DIR}/tests/sample-1.r2.ans"), b"edited answer\n");
    let third = f.fetch(&original.replace("1 2", "9 8"));
    let status = f.json(&["status", ID, "--json"], 0);
    let counts: Vec<_> = status["problems"][0]["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|s| s.starts_with("downloads "))
        .collect();
    assert_eq!(
        counts,
        [
            format!(
                "downloads registered: 1 files; latest txn {}",
                second["problems"][0]["txn"].as_str().unwrap()
            ),
            format!(
                "downloads superseded: 2 files; latest txn {}",
                second["problems"][0]["txn"].as_str().unwrap()
            ),
            format!(
                "downloads unregistered-upstream: 2 files; latest txn {}",
                third["problems"][0]["txn"].as_str().unwrap()
            ),
        ]
    );
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn real_membership_crashes_preserve_members_and_repair_on_followup() {
    let contest_url = "https://atcoder.jp/contests/abc400/tasks";
    let second_url = "https://atcoder.jp/contests/abc400/tasks/abc400_b";
    let listing = "<a class='contest-title'>Contest</a><div class='table-responsive'><table><thead><tr><th>Task</th></tr></thead><tbody><tr><td><a href='/contests/abc400/tasks/abc400_a'>A</a></td></tr><tr><td><a href='/contests/abc400/tasks/abc400_b'>B</a></td></tr></tbody></table></div>";
    for point in [
        "fetch.member_finished#1",
        "fetch.member_finished#2",
        "fetch.contest_created",
        "fetch.membership_edited",
    ] {
        for applying_fsck in [false, true] {
            let f = Fixture::new();
            f.replay(&[
                exchange(contest_url, 200, listing),
                exchange(URL, 200, &body("atcoder")),
                exchange(second_url, 200, &body("atcoder")),
            ]);
            let args = ["fetch", contest_url, "--json"];
            let output = f.collect_child(
                f.command(&args)
                    .env("CPF_STORAGE_CRASH_AT", point)
                    .spawn()
                    .unwrap(),
                &args,
            );
            assert!(!output.status.success());
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(&format!("CPF-CRASH-AT {point}")),
                "{output:?}"
            );
            assert_eq!(
                fs::read(f.path(&format!("{DIR}/tests/sample-1.in"))).unwrap(),
                b"1 2\n"
            );
            assert_eq!(
                fs::read(f.path(&format!("{DIR}/tests/sample-1.ans"))).unwrap(),
                b"3\n"
            );
            let b = "problems/atcoder-abc400_b";
            assert_eq!(f.path(b).exists(), point != "fetch.member_finished#1");
            if point != "fetch.member_finished#1" {
                assert_eq!(
                    fs::read(f.path(&format!("{b}/tests/sample-1.in"))).unwrap(),
                    b"1 2\n"
                );
                assert_eq!(
                    fs::read(f.path(&format!("{b}/tests/sample-1.ans"))).unwrap(),
                    b"3\n"
                );
            }
            let contest = "contests/atcoder-abc400/contest.toml";
            if point == "fetch.contest_created" {
                // Step 8 publishes the bound contest header before membership.
                assert_eq!(
                    fs::read(f.path(contest)).unwrap(),
                    format!("schema = 1\n\n[contest]\nid = \"atcoder:abc400\"\nurl = \"{contest_url}\"\ntitle = \"Contest\"\n").as_bytes(),
                    "{point}, applying_fsck={applying_fsck}"
                );
            } else if point == "fetch.membership_edited" {
                let doc: toml_edit::DocumentMut = fs::read_to_string(f.path(contest))
                    .unwrap()
                    .parse()
                    .unwrap();
                assert_eq!(doc["problem"].as_array_of_tables().unwrap().len(), 2);
            } else {
                assert!(!f.path(contest).exists());
            }
            let before = tree(&f.path(DIR));
            let histories = f.histories();
            if applying_fsck {
                f.run(&["fsck", "--apply"], 0);
            }
            f.replay(&[
                exchange(contest_url, 200, listing),
                exchange(URL, 200, &body("atcoder")),
                exchange(second_url, 200, &body("atcoder")),
            ]);
            let doc = f.json(&args, 0);
            assert_eq!(doc["problems"][0]["outcome"], "unchanged");
            assert_eq!(
                doc["problems"][1]["outcome"],
                if point == "fetch.member_finished#1" {
                    "committed"
                } else {
                    "unchanged"
                }
            );
            assert_eq!(tree(&f.path(DIR)), before);
            assert_eq!(f.histories(), histories);
            let contest: toml_edit::DocumentMut = fs::read_to_string(f.path(contest))
                .unwrap()
                .parse()
                .unwrap();
            let members: Vec<_> = contest["problem"]
                .as_array_of_tables()
                .unwrap()
                .iter()
                .map(|p| (p["id"].as_str().unwrap(), p["label"].as_str().unwrap()))
                .collect();
            assert_eq!(members, [(ID, "A"), ("atcoder:abc400_b", "B")]);
            let stable = tree(&f.path("contests"));
            f.replay(&[
                exchange(contest_url, 200, listing),
                exchange(URL, 200, &body("atcoder")),
                exchange(second_url, 200, &body("atcoder")),
            ]);
            let doc = f.json(&args, 0);
            assert_eq!(doc["problems"][0]["outcome"], "unchanged");
            assert_eq!(doc["problems"][1]["outcome"], "unchanged");
            assert_eq!(tree(&f.path("contests")), stable);
        }
    }
}

struct PublishedTrees {
    problems: Tree,
    contests: Tree,
    records: Tree,
}
impl Fixture {
    fn seed_trees(&self, site: &str, url: &str) -> PublishedTrees {
        self.replay(&[exchange(url, 200, &body(site))]);
        let doc = self.json(&["fetch", url, "--json"], 0);
        assert_eq!(doc["problems"][0]["outcome"], "committed");
        let id = doc["problems"][0]["identity"].as_str().unwrap();
        self.write("contests/practice/contest.toml", format!("schema=1\n# existing user content\n[[problem]]\nid='{id}'\nlabel='A'\nuser_key=42\n"));
        // Each failing invocation starts with a fresh per-host permit state.
        fs::remove_dir_all(self.path("permit")).unwrap();
        PublishedTrees {
            problems: tree(&self.path("problems")),
            contests: tree(&self.path("contests")),
            records: self.history_tree(),
        }
    }
    fn history_tree(&self) -> Tree {
        tree(&self.path(".cpforge/fetch"))
            .into_iter()
            .filter(|(p, _)| p.file_name().unwrap() != "status.toml")
            .collect()
    }
    fn assert_failed_trees(
        &self,
        before: &PublishedTrees,
        directory: &str,
        doc: &Value,
        failure: (&str, &str),
    ) {
        let problem = &doc["problems"][0];
        assert_eq!(problem["outcome"], "failed", "{doc}");
        assert_eq!(problem["failure"]["class"], failure.0, "{doc}");
        assert_eq!(
            problem["failure"]["reason"],
            if failure.1.is_empty() {
                Value::Null
            } else {
                json!(failure.1)
            },
            "{doc}"
        );
        assert_eq!(problem["txn"], Value::Null);
        assert_eq!(tree(&self.path("problems")), before.problems);
        assert_eq!(tree(&self.path("contests")), before.contests);
        assert_eq!(self.history_tree(), before.records);
        let status: toml_edit::DocumentMut =
            fs::read_to_string(self.path(&format!(".cpforge/fetch/{directory}/status.toml")))
                .unwrap()
                .parse()
                .unwrap();
        assert_eq!(status["outcome"].as_str(), Some("failed"));
        let reason = if failure.1.is_empty() {
            failure.0.to_owned()
        } else {
            format!("{}: {}", failure.0, failure.1)
        };
        assert_eq!(status["reason"].as_str(), Some(reason.as_str()));
        assert!(status.get("txn").is_none());
        assert!(
            !self
                .path(&format!(".cpforge/fetch/{directory}/journal.toml"))
                .exists()
        );
        assert_eq!(
            fs::read_dir(self.path(".cpforge/downloads"))
                .unwrap()
                .count(),
            0
        );
    }
}

#[test]
fn changed_task_redirect_never_publishes() {
    for (site, url, target, directory) in [
        (
            "atcoder",
            URL,
            "https://atcoder.jp/contests/abc400/tasks/abc400_b",
            "atcoder-abc400_a",
        ),
        (
            "cses",
            "https://cses.fi/problemset/task/1068",
            "https://cses.fi/problemset/task/1069",
            "cses-1068",
        ),
    ] {
        let f = Fixture::new();
        let before = f.seed_trees(site, url);
        // There is deliberately no exchange for the other task.
        f.replay(&[json!({"url":url,"conditional":false,"status":302,"headers":[["location",target]],"body":""})]);
        let doc = f.json(&["fetch", url, "--json"], 12);
        assert_eq!(doc["network"]["wire_requests"], 1);
        assert_eq!(doc["network"]["connection_attempts"], 1);
        assert_eq!(doc["network"]["redirects"], 0);
        assert_eq!(doc["network"]["retries"], 0);
        assert_eq!(doc["problems"][0]["failure"]["http_status"], 302);
        f.assert_failed_trees(&before, directory, &doc, ("unrecognized", "redirect"));
    }
}

#[test]
fn sample_pair_boundaries_publish_or_fail() {
    use std::fmt::Write as _;
    for (site, url, directory) in [
        ("atcoder", URL, "atcoder-abc400_a"),
        ("cses", "https://cses.fi/problemset/task/1068", "cses-1068"),
    ] {
        for count in [64, 65] {
            let f = Fixture::new();
            let before = f.seed_trees(site, url);
            let page = if site == "atcoder" {
                sample_page(count, "bounded")
            } else {
                let mut examples = String::from("<h4>Example</h4>");
                for k in 1..=count {
                    write!(examples, "<p><b>Input:</b></p><pre>bounded input {k}</pre><p><b>Output:</b></p><pre>bounded answer {k}</pre>").unwrap();
                }
                body("cses").replace("<h4>Example 1</h4><p><b>Input:</b></p><pre>1 2</pre><p><b>Output:</b></p><pre>3</pre>", &examples)
            };
            f.replay(&[exchange(url, 200, &page)]);
            let doc = f.json(&["fetch", url, "--json"], if count == 64 { 0 } else { 12 });
            assert_eq!(doc["network"]["wire_requests"], 1);
            if count == 65 {
                f.assert_failed_trees(
                    &before,
                    directory,
                    &doc,
                    ("parser_failure", "too_many_samples"),
                );
            } else {
                assert_eq!(doc["problems"][0]["outcome"], "committed");
                let catalog: toml_edit::DocumentMut =
                    fs::read_to_string(f.path(&format!("problems/{directory}/tests.toml")))
                        .unwrap()
                        .parse()
                        .unwrap();
                let entries = catalog["test"].as_array_of_tables().unwrap();
                assert_eq!(entries.len(), 64);
                for (index, entry) in entries.iter().enumerate() {
                    let k = index + 1;
                    for (side, content) in [("input", "input"), ("answer", "answer")] {
                        let path = entry[side].as_str().unwrap();
                        assert_eq!(
                            fs::read(f.path(&format!("problems/{directory}/{path}"))).unwrap(),
                            format!("bounded {content} {k}\n").as_bytes()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn selection_failures_create_no_workspace_records() {
    for (url, section, requests) in [
        ("https://invalid.example/task", false, 0),
        (
            "https://user:@atcoder.jp/contests/abc400/tasks/abc400_a",
            false,
            0,
        ),
        ("https://atcoder.jp/contests/abc400/tasks", false, 1),
        ("https://cses.fi/problemset/task/1068", true, 1),
    ] {
        let f = Fixture::new();
        let listing = if section {
            "https://cses.fi/problemset/"
        } else {
            url
        };
        f.replay(&if requests == 0 {
            Vec::new()
        } else {
            vec![exchange(listing, 404, "missing enumeration")]
        });
        let args = if section {
            vec!["fetch", url, "--all-in-section", "--json"]
        } else {
            vec!["fetch", url, "--json"]
        };
        let mut command = f.command(&args);
        command.env("CPF_HTTP_LOG", f.path("transport.jsonl"));
        let output = f.run_command(command, &args, 12);
        let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(doc["document"], "error");
        assert_eq!(doc["class"], "site");
        let message = doc["error"]["message"].as_str().unwrap();
        assert!(
            message.contains(if url.contains('@') {
                "unsupported: userinfo"
            } else if requests == 0 {
                "cpf cannot fetch this URL"
            } else {
                "not found"
            }),
            "{doc}"
        );
        if url.contains('@') {
            assert!(message.contains("userinfo"), "{doc}");
        }
        let log = f.path("transport.jsonl");
        let records: Vec<Value> = if log.exists() {
            fs::read_to_string(log)
                .unwrap()
                .lines()
                .map(|s| serde_json::from_str(s).unwrap())
                .collect()
        } else {
            Vec::new()
        };
        assert_eq!(records.len(), requests);
        if requests == 1 {
            assert_eq!(records[0]["status"], 404);
        }
        for root in [
            "problems",
            "contests",
            ".cpforge/fetch",
            ".cpforge/downloads",
        ] {
            assert!(!f.path(root).exists(), "{url}: {root}");
        }
    }
}

#[test]
fn atcoder_alias_redirect_preserves_identity_and_request_url() {
    let f = Fixture::new();
    let alias = "https://atcoder.jp/contests/arc190/tasks/abc400_a";
    f.replay(&[
        json!({"url":URL,"conditional":false,"status":302,"headers":[["location",alias]],"body":""}),
        exchange(alias, 200, &body("atcoder")),
    ]);
    let first = f.json(&["fetch", URL, "--json"], 0);
    assert_eq!(first["network"]["wire_requests"], 2);
    assert_eq!(first["network"]["redirects"], 1);
    assert_eq!(first["problems"][0]["identity"], ID);
    assert_eq!(first["problems"][0]["provenance"]["url"], URL);
    assert_eq!(first["problems"][0]["provenance"]["final_url"], alias);
    let metadata = || -> toml_edit::DocumentMut {
        fs::read_to_string(f.path(&format!("{DIR}/problem.toml")))
            .unwrap()
            .parse()
            .unwrap()
    };
    assert_eq!(metadata()["problem"]["url"].as_str(), Some(URL));
    f.replay(&[exchange(alias, 200, &body("atcoder"))]);
    let second = f.json(&["fetch", alias, "--json"], 0);
    assert_eq!(second["network"]["wire_requests"], 1);
    assert_eq!(second["problems"][0]["identity"], ID);
    assert_eq!(second["problems"][0]["provenance"]["url"], alias);
    assert_eq!(second["problems"][0]["provenance"]["final_url"], alias);
    assert_eq!(metadata()["problem"]["id"].as_str(), Some(ID));
    assert_eq!(metadata()["problem"]["url"].as_str(), Some(alias));
    assert_eq!(fs::read_dir(f.path("problems")).unwrap().count(), 1);
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn fetch_creates_no_helper_process() {
    for (site, url) in [
        ("atcoder", URL),
        ("cses", "https://cses.fi/problemset/task/1068"),
    ] {
        let f = Fixture::new();
        f.write("spawn-count", b"0");
        f.replay(&[exchange(url, 200, &body(site))]);
        let args = ["fetch", url, "--json"];
        let mut command = f.command(&args);
        command.env("CPF_STORAGE_SPAWN_COUNTER", f.path("spawn-count"));
        let output = f.run_command(command, &args, 0);
        let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(doc["problems"][0]["outcome"], "committed");
        assert_eq!(doc["network"]["wire_requests"], 1);
        assert_eq!(fs::read(f.path("spawn-count")).unwrap(), b"0");
    }
}

#[test]
fn ambiguous_refetch_exits_nine_without_changes() {
    let f = Fixture::new();
    let page = body("atcoder");
    f.fetch(&page);
    let path = format!("{DIR}/tests.toml");
    let mut catalog: toml_edit::DocumentMut =
        fs::read_to_string(f.path(&path)).unwrap().parse().unwrap();
    let first = catalog["test"]
        .as_array_of_tables()
        .unwrap()
        .get(0)
        .unwrap()
        .clone();
    let mut duplicate = first.clone();
    duplicate["id"] = toml_edit::value("duplicate");
    duplicate["input"] = toml_edit::value("tests/duplicate.in");
    duplicate["answer"] = toml_edit::value("tests/duplicate.ans");
    for (key, dest) in [
        ("input", "tests/duplicate.in"),
        ("answer", "tests/duplicate.ans"),
    ] {
        f.write(
            &format!("{DIR}/{dest}"),
            fs::read(f.path(&format!("{DIR}/{}", first[key].as_str().unwrap()))).unwrap(),
        );
    }
    catalog["test"]
        .as_array_of_tables_mut()
        .unwrap()
        .push(duplicate);
    f.write(&path, catalog.to_string());
    let problem = tree(&f.path(DIR));
    let histories = f.histories();
    f.replay(&[exchange(URL, 200, &page.replace("1 2", "9 8"))]);
    let doc = f.json(&["fetch", URL, "--json"], 9);
    assert_eq!(doc["problems"][0]["outcome"], "conflict");
    assert_eq!(doc["problems"][0]["txn"], Value::Null);
    assert!(
        doc["problems"][0]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["kind"] == "duplicate_ordinal")
    );
    assert_eq!(tree(&f.path(DIR)), problem);
    assert_eq!(f.histories(), histories);
    let status = f.json(&["status", ID, "--json"], 0);
    assert_eq!(status["problems"][0]["fetch"]["outcome"], "conflict");
}

#[test]
fn fetch_preserves_local_judging_tables_verbatim() {
    let f = Fixture::new();
    f.fetch(&body("atcoder"));
    let local = "\n[config] # local language and comparator\nlanguage = 'python' # retained\ncompare = { tokens = true } # exact local choice\n[check] # local judging\nkind = 'checker'\nchecker = { program = 'checker', profile = 'testlib' } # no remote role\nscoring = { points = true, scale = 100 }\n";
    let problem_path = format!("{DIR}/problem.toml");
    let original = fs::read_to_string(f.path(&problem_path)).unwrap();
    f.write(&problem_path, format!("{original}{local}"));
    let contest = "schema=1\n[contest]\nid='atcoder:abc400'\n[user] # private settings\nkeep = 42 # retained verbatim\n[[problem]]\nid='atcoder:abc400_a'\nlabel='A'\n";
    f.write("contests/atcoder-abc400/contest.toml", contest);
    let page = body("atcoder").replace("<span class=\"lang-en\">", "<span class=\"lang-en\"><p>This is an interactive problem. Any valid answer is accepted. Absolute error must be small.</p>");
    assert!(page.contains("This is an interactive problem"));
    let fetched = f.fetch(&page);
    for hint in [
        "interactive_samples_skipped",
        "tolerance_hint",
        "multiple_answers_hint",
    ] {
        assert!(
            fetched["problems"][0]["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|warning| warning["kind"] == hint),
            "{fetched}"
        );
    }
    let after = fs::read_to_string(f.path(&problem_path)).unwrap();
    assert_eq!(&after[after.find("\n[config]").unwrap()..], local);
    let doc: toml_edit::DocumentMut = after.parse().unwrap();
    assert_eq!(doc["check"].as_table().unwrap().len(), 3);
    assert!(doc["check"].get("validator").is_none());
    assert!(doc["check"].get("interactor").is_none());
    assert_eq!(
        fs::read(f.path("contests/atcoder-abc400/contest.toml")).unwrap(),
        contest.as_bytes()
    );
}

#[test]
fn fetch_never_runs_enabled_trusted_hooks() {
    let f = Fixture::new();
    let root = serde_json::to_string(f.0.0.to_str().unwrap()).unwrap();
    f.write(
        "cpforge/config.toml",
        format!("schema=1\n[hooks]\nenabled=true\ntrusted_workspaces=[{root}]\n"),
    );
    f.write("cpforge.toml", "schema=1\n[commands.sentinel]\nargv=['sh', '{workspace}/hook.sh']\n[hooks]\non_switch=['sentinel']\nafter_test=['sentinel']\n");
    f.write("hook.sh", "printf ran > hook-sentinel\n");
    f.write(
        ".cpforge/job-seq",
        "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
    );
    let before = fs::read(f.path(".cpforge/job-seq")).unwrap();
    let inspect_args = ["config", "show", "--json"];
    let inspected = f.run_command(
        f.command_with_config(&inspect_args, false),
        &inspect_args,
        0,
    );
    let config: Value = serde_json::from_slice(&inspected.stdout).unwrap();
    assert_eq!(config["config"]["hooks"]["enabled"], true);
    assert_eq!(config["hooks_disabled_by_config_override"], false);
    assert_eq!(
        config["config"]["hooks"]["trusted_workspaces"],
        json!([
            serde_json::from_slice::<Value>(&cpforge::report::wire::encode_native(
                f.0.0.as_os_str()
            ))
            .unwrap()
        ])
    );
    f.replay(&[exchange(URL, 200, &body("atcoder"))]);
    let args = ["fetch", URL, "--json"];
    let output = f.run_command(f.command_with_config(&args, false), &args, 0);
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["problems"][0]["outcome"], "committed");
    let catalog: toml_edit::DocumentMut = fs::read_to_string(f.path(&format!("{DIR}/tests.toml")))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(catalog["test"].as_array_of_tables().unwrap().len(), 1);
    let entry = catalog["test"]
        .as_array_of_tables()
        .unwrap()
        .get(0)
        .unwrap();
    assert_eq!(
        fs::read(f.path(&format!("{DIR}/{}", entry["input"].as_str().unwrap()))).unwrap(),
        b"1 2\n"
    );
    assert_eq!(
        fs::read(f.path(&format!("{DIR}/{}", entry["answer"].as_str().unwrap()))).unwrap(),
        b"3\n"
    );
    assert!(!f.path("hook-sentinel").exists());
    assert!(!f.path(".cpforge/runs").exists());
    assert_eq!(fs::read(f.path(".cpforge/job-seq")).unwrap(), before);
}

#[test]
fn local_keys_refuse_problem_fetch_and_site_contest_fetch_before_network() {
    for layout in ["flat", "site"] {
        for (tree_name, native, url) in [
            ("problems", "abc400_a", URL),
            (
                "contests",
                "abc400",
                "https://atcoder.jp/contests/abc400/tasks",
            ),
        ] {
            // Flat contest targets are validated at membership step 8, after
            // member downloads; the HTTP conformance suite covers that flow.
            if tree_name == "contests" && layout == "flat" {
                continue;
            }
            let f = Fixture::new();
            f.write(
                ".cpforge/layout.toml",
                format!("schema=1\nlayout='{layout}'\n"),
            );
            let key = format!("atcoder-{native}");
            let relative = if layout == "flat" {
                format!("{tree_name}/{key}")
            } else {
                format!("{tree_name}/local/{key}")
            };
            let record = if tree_name == "problems" {
                format!("schema=1\n[problem]\nid='local:{key}'\n")
            } else {
                "schema=1\n".to_owned()
            };
            let metadata = format!(
                "{relative}/{}.toml",
                if tree_name == "problems" {
                    "problem"
                } else {
                    "contest"
                }
            );
            f.write(&metadata, &record);
            // An empty replay refuses any accidental network request.
            let out = f.run(&["fetch", url, "--json"], 8);
            let value: Value = serde_json::from_slice(&out.stdout).unwrap();
            let text = if tree_name == "contests" {
                String::from_utf8_lossy(&out.stderr)
            } else {
                String::from_utf8_lossy(&out.stdout)
            };
            if layout == "site" {
                assert!(text.contains(&format!("local:{key}")), "{text}");
                assert!(text.contains(&format!("atcoder:{native}")), "{text}");
            } else {
                assert_eq!(value["problems"][0]["outcome"], "refused");
                assert!(text.contains("problem name collision"), "{text}");
            }
            assert_eq!(value["network"]["wire_requests"], 0);
            assert_eq!(fs::read_to_string(f.path(&metadata)).unwrap(), record);
            // The site preflight refuses before any shared history exists; the
            // flat collision keeps main's recorded refused attempt.
            if layout == "site" {
                assert!(!f.path(&format!(".cpforge/fetch/{key}")).exists());
            }
        }
    }
}

fn codeforces_fixture(name: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("codeforces")
            .join(name)
            .join("body-0.html"),
    )
    .unwrap()
}

#[test]
fn codeforces_contests_share_fetch_cache_status_fsck_and_layout_migration() {
    for (native, path, listing) in [
        ("1950", "/contest/1950", "contest"),
        ("gym100001", "/gym/100001", "gym-contest"),
    ] {
        for layout in ["flat", "site"] {
            let f = Fixture::new();
            f.write(
                ".cpforge/layout.toml",
                format!("schema=1\nlayout='{layout}'\n"),
            );
            let contest = format!("https://codeforces.com{path}");
            let task = codeforces_fixture("ordinary");
            f.replay(&[
                exchange(&contest, 200, &codeforces_fixture(listing)),
                exchange(&format!("{contest}/problem/A"), 200, &task),
                exchange(
                    &format!("{contest}/problem/G1"),
                    200,
                    &task.replace("A. Pebble", "G1. Pebble"),
                ),
            ]);
            let doc = f.json(
                &[
                    "fetch", &contest, "--only", "G1", "--only", "A", "--only", "G1", "--json",
                ],
                0,
            );
            assert_eq!(doc["selection"]["identity"], format!("codeforces:{native}"));
            assert_eq!(doc["network"]["wire_requests"], 3);
            for (index, label) in ["a", "g1"].iter().enumerate() {
                assert_eq!(
                    doc["problems"][index]["identity"],
                    format!("codeforces:{native}-{label}")
                );
                assert_eq!(doc["problems"][index]["outcome"], "committed");
            }
            let problem = if layout == "flat" {
                format!("problems/codeforces-{native}-a")
            } else {
                format!("problems/codeforces/{native}-a")
            };
            assert_eq!(
                fs::read(f.path(&problem).join("tests").join("sample-1.in")).unwrap(),
                b"8\n"
            );
            assert_eq!(
                fs::read(f.path(&problem).join("tests").join("sample-1.ans")).unwrap(),
                b"9\n"
            );
            f.replay(&[]);
            let reference = format!("contest:codeforces-{native}");
            let cached = f.json(
                &["fetch", &reference, "--only", "G1", "--offline", "--json"],
                0,
            );
            assert_eq!(cached["selection"]["members"], 1);
            assert_eq!(
                cached["problems"][0]["identity"],
                format!("codeforces:{native}-g1")
            );
            assert_eq!(cached["problems"][0]["outcome"], "unchanged");
            assert_eq!(cached["network"]["wire_requests"], 0);
            let key = format!("codeforces-{native}-a");
            let status = f.json(&["status", &key, "--json"], 0);
            assert_eq!(
                status["problems"][0]["problem"],
                format!("codeforces:{native}-a")
            );
            assert_eq!(status["problems"][0]["fetch"]["outcome"], "committed");
            f.run(&["fsck"], 0);
            let other = if layout == "flat" { "site" } else { "flat" };
            f.run(&["layout", other, "--apply"], 0);
            let refetched = f.json(&["fetch", &key, "--offline", "--json"], 0);
            assert_eq!(refetched["problems"][0]["outcome"], "unchanged");
            f.run(&["fsck"], 0);
        }
    }
}

#[test]
fn codeforces_selection_bound_sends_exactly_one_request_and_only_can_reduce_it() {
    let contest = "https://codeforces.com/contest/1950";
    let f = Fixture::new();
    let listing = codeforces_fixture("contest-51");
    f.replay(&[exchange(contest, 200, &listing)]);
    let args = ["fetch", contest, "--json"];
    let mut command = f.command(&args);
    command.env("CPF_HTTP_LOG", f.path("http.jsonl"));
    let out = f.run_command(command, &args, 2);
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["class"], "usage");
    let log = fs::read_to_string(f.path("http.jsonl")).unwrap();
    assert_eq!(log.lines().count(), 1);
    assert!(!f.path("problems").exists());
    assert!(!f.path("contests").exists());
    assert!(!f.path(".cpforge/fetch").exists());
    f.replay(&[
        exchange(contest, 200, &listing),
        exchange(
            "https://codeforces.com/contest/1950/problem/A3",
            200,
            &codeforces_fixture("ordinary"),
        ),
    ]);
    let selected = f.json(&["fetch", contest, "--only", "A3", "--json"], 0);
    assert_eq!(selected["network"]["wire_requests"], 2);
    assert_eq!(selected["selection"]["members"], 1);
    assert_eq!(selected["problems"][0]["identity"], "codeforces:1950-a3");
}

#[test]
fn codeforces_problemset_alias_uses_the_canonical_request_and_gym_attachments_stay_manual() {
    let f = Fixture::new();
    let canonical = "https://codeforces.com/contest/1950/problem/A";
    f.replay(&[exchange(
        canonical,
        200,
        &codeforces_fixture("modern-lines"),
    )]);
    let doc = f.json(
        &[
            "fetch",
            "http://codeforces.com/problemset/problem/1950/A/?ignored=1#sample",
            "--json",
        ],
        0,
    );
    assert_eq!(doc["problems"][0]["identity"], "codeforces:1950-a");
    assert_eq!(doc["network"]["wire_requests"], 1);
    let tests = f.path("problems/codeforces-1950-a").join("tests");
    assert_eq!(
        fs::read(tests.join("sample-1.in")).unwrap(),
        b"1 2 &\n3\n4\n\n"
    );
    assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"5\n6\n");
    let gym = "https://codeforces.com/gym/100001/problem/A";
    f.replay(&[json!({"url":gym,"conditional":false,"status":302,"headers":[["Location","/gym/100001/attachments"]],"body":""})]);
    let out = f.run(&["fetch", gym], 12);
    let message = String::from_utf8(out.stderr).unwrap();
    assert!(
        message
            .contains("the statement is only an attachment; add the tests manually (cpf test add)"),
        "{message}"
    );
    assert!(!f.path("problems/codeforces-gym100001-a").exists());
}

#[test]
fn kattis_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("kattis")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "https://open.kattis.com/problems/pebbles";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(url, 200, &html)]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "kattis:pebbles");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/kattis-pebbles"
        } else {
            "problems/kattis/pebbles"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"1 2\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"3\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Pebble Paths"));
        let status = f.json(&["status", "kattis-pebbles", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "kattis:pebbles");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "kattis-pebbles", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "kattis:pebbles", "--offline", "--json"], 0);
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

fn yukicoder_fixture(name: &str) -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("yukicoder")
            .join(name)
            .join("body-0.html"),
    )
    .unwrap()
}

#[test]
fn yukicoder_problem_and_contest_share_cache_status_fsck_and_layout_migration() {
    let task = "https://yukicoder.me/problems/no/123";
    let contest = "https://yukicoder.me/contests/456";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        let html = yukicoder_fixture("ordinary");
        f.replay(&[exchange(task, 200, &html)]);
        let fetched = f.json(&["fetch", task, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "yukicoder:123");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/yukicoder-123"
        } else {
            "problems/yukicoder/123"
        };
        let tests = f.path(problem).join("tests");
        for (name, expected) in [
            ("sample-1.in", b"1 2\n".as_slice()),
            ("sample-1.ans", b"3\n".as_slice()),
            ("sample-2.in", b"4\n5\n".as_slice()),
            ("sample-2.ans", b"9\n".as_slice()),
        ] {
            assert_eq!(fs::read(tests.join(name)).unwrap(), expected);
        }
        f.replay(&[
            exchange(contest, 200, &yukicoder_fixture("contest")),
            exchange(task, 200, &html),
            exchange(
                "https://yukicoder.me/problems/no/124",
                200,
                &html.replace("No.123", "No.124"),
            ),
        ]);
        let fetched = f.json(
            &[
                "fetch", contest, "--only", "B2", "--only", "A", "--only", "B2", "--json",
            ],
            0,
        );
        assert_eq!(fetched["selection"]["identity"], "yukicoder:456");
        assert_eq!(fetched["network"]["wire_requests"], 3);
        assert_eq!(fetched["problems"][0]["identity"], "yukicoder:123");
        assert_eq!(fetched["problems"][1]["identity"], "yukicoder:124");
        let status = f.json(&["status", "yukicoder-123", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "yukicoder:123");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(
            &[
                "fetch",
                "contest:yukicoder-456",
                "--only",
                "B2",
                "--offline",
                "--json",
            ],
            0,
        );
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["selection"]["members"], 1);
        assert_eq!(cached["problems"][0]["identity"], "yukicoder:124");
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "yukicoder-123", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let cached = f.json(
            &["fetch", "contest:yukicoder-456", "--offline", "--json"],
            0,
        );
        assert_eq!(cached["selection"]["members"], 2);
        assert_eq!(cached["network"]["wire_requests"], 0);
        f.run(&["fsck"], 0);
    }
}

#[test]
fn yukicoder_selection_bound_refuses_after_one_request_and_only_reduces_it() {
    let f = Fixture::new();
    let contest = "https://yukicoder.me/contests/456";
    let listing = yukicoder_fixture("contest-51");
    f.replay(&[exchange(contest, 200, &listing)]);
    let args = ["fetch", contest, "--json"];
    let mut command = f.command(&args);
    command.env("CPF_HTTP_LOG", f.path("http.jsonl"));
    let out = f.run_command(command, &args, 2);
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["class"], "usage");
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
    f.replay(&[
        exchange(contest, 200, &listing),
        exchange(
            "https://yukicoder.me/problems/no/3",
            200,
            &yukicoder_fixture("ordinary").replace("No.123", "No.3"),
        ),
    ]);
    let selected = f.json(&["fetch", contest, "--only", "A3", "--json"], 0);
    assert_eq!(selected["network"]["wire_requests"], 2);
    assert_eq!(selected["selection"]["members"], 1);
    assert_eq!(selected["problems"][0]["identity"], "yukicoder:3");
}

#[test]
fn dmoj_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("dmoj")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "https://dmoj.ca/problem/sum1";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(url, 200, &html)]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "dmoj:sum1");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/dmoj-sum1"
        } else {
            "problems/dmoj/sum1"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"1 2\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"3\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Sum Paths"));
        let status = f.json(&["status", "dmoj-sum1", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "dmoj:sum1");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "dmoj-sum1", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "dmoj:sum1", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/dmoj/sum1"
        } else {
            "problems/dmoj-sum1"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("dmoj").exists());
        }
        for args in [
            vec!["fetch", url, "--only", "A", "--json"],
            vec!["fetch", url, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}

#[test]
fn laptrinhonline_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("laptrinhonline")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    // The www host is accepted as input, but only the apex is ever requested.
    let input = "https://www.laptrinhonline.club/problem/sum1/";
    let url = "https://laptrinhonline.club/problem/sum1";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(url, 200, &html)]);
        let fetched = f.json(&["fetch", input, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "laptrinhonline:sum1");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/laptrinhonline-sum1"
        } else {
            "problems/laptrinhonline/sum1"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"1 2\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"3\n");
        let status = f.json(&["status", "laptrinhonline-sum1", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "laptrinhonline:sum1");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "laptrinhonline-sum1", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "laptrinhonline:sum1", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        if other == "flat" {
            assert!(!f.path("problems").join("laptrinhonline").exists());
        }
    }
}

#[test]
fn mcpt_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("mcpt")
            .join("comments")
            .join("body-0.html"),
    )
    .unwrap();
    // The www host is accepted as input, but only the apex is ever requested.
    let input = "https://www.mcpt.ca/problem/sum1/";
    let url = "https://mcpt.ca/problem/sum1";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(url, 200, &html)]);
        let fetched = f.json(&["fetch", input, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "mcpt:sum1");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/mcpt-sum1"
        } else {
            "problems/mcpt/sum1"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"4 9\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"13\n");
        let status = f.json(&["status", "mcpt-sum1", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "mcpt:sum1");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "mcpt-sum1", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "mcpt:sum1", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        if other == "flat" {
            assert!(!f.path("problems").join("mcpt").exists());
        }
    }
}

#[test]
fn husc_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("husc")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    // HTTP input is upgraded before the one canonical HTTPS request.
    let input = "http://coder.husc.edu.vn/problem/sum1/";
    let url = "https://coder.husc.edu.vn/problem/sum1";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(url, 200, &html)]);
        let fetched = f.json(&["fetch", input, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "husc:sum1");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/husc-sum1"
        } else {
            "problems/husc/sum1"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"1 2\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"3\n");
        assert_eq!(fs::read(tests.join("sample-2.in")).unwrap(), b"4 7\n");
        assert_eq!(fs::read(tests.join("sample-2.ans")).unwrap(), b"11\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("time_ms = 3000"));
        let status = f.json(&["status", "husc-sum1", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "husc:sum1");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "husc-sum1", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "husc:sum1", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        if other == "flat" {
            assert!(!f.path("problems").join("husc").exists());
        }
    }
}

#[test]
fn timus_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("timus")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "https://acm.timus.ru/problem.aspx?space=1&num=1000";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(url, 200, &html)]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "timus:1000");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/timus-1000"
        } else {
            "problems/timus/1000"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"1 2\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"3\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Sum Paths"));
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(url));
        assert_eq!(fetched["problems"][0]["provenance"]["url"], url);
        assert_eq!(fetched["problems"][0]["provenance"]["final_url"], url);
        let status = f.json(&["status", "timus-1000", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "timus:1000");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "timus-1000", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "timus:1000", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/timus/1000"
        } else {
            "problems/timus-1000"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("timus").exists());
        }
        for args in [
            vec!["fetch", url, "--only", "A", "--json"],
            vec!["fetch", url, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}

#[test]
fn poj_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("poj")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    let url = "http://poj.org/problem?id=1000";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(url, 200, &html)]);
        let fetched = f.json(&["fetch", url, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "poj:1000");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/poj-1000"
        } else {
            "problems/poj/1000"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"1 2\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"3\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("Sum Paths"));
        let record: toml_edit::DocumentMut = metadata.parse().unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(url));
        assert_eq!(fetched["problems"][0]["provenance"]["url"], url);
        assert_eq!(fetched["problems"][0]["provenance"]["final_url"], url);
        let status = f.json(&["status", "poj-1000", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "poj:1000");
        f.run(&["fsck"], 0);
        let doctor = f.run(&["doctor"], 0);
        assert!(!String::from_utf8_lossy(&doctor.stdout).contains("TLS failure"));
        f.replay(&[]);
        let cached = f.json(&["fetch", "poj-1000", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "poj:1000", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["provenance"]["url"], url);
        assert_eq!(cached["problems"][0]["provenance"]["final_url"], url);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        let migrated = if other == "site" {
            "problems/poj/1000"
        } else {
            "problems/poj-1000"
        };
        assert!(f.path(migrated).join("problem.toml").is_file());
        if other == "flat" {
            assert!(!f.path("problems").join("poj").exists());
        }
        for args in [
            vec!["fetch", url, "--only", "A", "--json"],
            vec!["fetch", url, "--all-in-section", "--json"],
        ] {
            f.run(&args, 2);
        }
    }
}

#[test]
fn algotester_statement_fetch_uses_cache_status_fsck_and_both_layouts() {
    let html = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sites")
            .join("algotester")
            .join("ordinary")
            .join("body-0.html"),
    )
    .unwrap();
    // HTTP input is upgraded before the one canonical HTTPS request.
    let input = "http://algotester.com/uk/ArchiveProblem/DisplayWithEditor/40500/";
    let url = "https://algotester.com/en/ArchiveProblem/DisplayWithFile/40500";
    for layout in ["flat", "site"] {
        let f = Fixture::new();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.replay(&[exchange(url, 200, &html)]);
        let fetched = f.json(&["fetch", input, "--json"], 0);
        assert_eq!(fetched["selection"]["identity"], "algotester:40500");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        let problem = if layout == "flat" {
            "problems/algotester-40500"
        } else {
            "problems/algotester/40500"
        };
        let tests = f.path(problem).join("tests");
        assert_eq!(fs::read(tests.join("sample-1.in")).unwrap(), b"2\n3 5\n");
        assert_eq!(fs::read(tests.join("sample-1.ans")).unwrap(), b"8\n");
        assert_eq!(fs::read(tests.join("sample-2.in")).unwrap(), b"3\n2 4 9\n");
        assert_eq!(fs::read(tests.join("sample-2.ans")).unwrap(), b"15\n");
        let metadata = fs::read_to_string(f.path(problem).join("problem.toml")).unwrap();
        assert!(metadata.contains("time_ms = 2000"));
        let status = f.json(&["status", "algotester-40500", "--json"], 0);
        assert_eq!(status["problems"][0]["problem"], "algotester:40500");
        f.run(&["fsck"], 0);
        f.replay(&[]);
        let cached = f.json(&["fetch", "algotester-40500", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        let other = if layout == "flat" { "site" } else { "flat" };
        f.run(&["layout", other, "--apply"], 0);
        let cached = f.json(&["fetch", "algotester:40500", "--offline", "--json"], 0);
        assert_eq!(cached["network"]["wire_requests"], 0);
        assert_eq!(cached["problems"][0]["outcome"], "unchanged");
        f.run(&["fsck"], 0);
        if other == "flat" {
            assert!(!f.path("problems").join("algotester").exists());
        }
    }
}

#[test]
fn offline_miss_is_one_sentence_with_a_next_step() {
    let f = Fixture::new();
    let output = f.run(&["fetch", URL, "--offline"], 12);
    let text = String::from_utf8_lossy(&output.stderr);
    let sentence =
        "this page is not in the cache and --offline is set; run again without --offline.";
    assert_eq!(text.matches(sentence).count(), 1, "{text}");
    assert!(!text.contains("offline_miss"), "{text}");
}
