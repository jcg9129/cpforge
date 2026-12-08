//! Real binary, production dispatcher and transactions; every HTTP call is replayed.
#![cfg(feature = "http-test-hooks")]
#[allow(dead_code)]
mod storage_support;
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
        let mut c = Command::new(env!("CARGO_BIN_EXE_cpf"));
        c.current_dir(&self.0.0)
            .arg("--config")
            .arg(self.path("user.toml"))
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
    fn finish_child(&self, mut child: Child, args: &[&str], code: i32) -> Output {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("fetch binary watchdog: {args:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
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
fn tree(path: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            for (p, bytes) in tree(&entry.path()) {
                files.insert(PathBuf::from(entry.file_name()).join(p), bytes);
            }
        } else {
            files.insert(
                PathBuf::from(entry.file_name()),
                fs::read(entry.path()).unwrap(),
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
fn remaining_site_classes_are_twelve_and_expose_their_class() {
    for (class, status, page, header) in [
        (
            "not_available",
            200,
            "<div class='alert-warning'>Contest has not started</div>".to_owned(),
            None,
        ),
        (
            "unsupported",
            200,
            body("atcoder"),
            Some(("content-type", "text/html; charset=latin1")),
        ),
        ("unrecognized", 200, "unknown page".to_owned(), None),
        (
            "parser_failure",
            200,
            body("atcoder").replace("Sample Output 1", "Sample Output 2"),
            None,
        ),
        ("network", 418, "unexpected status".to_owned(), None),
        (
            "rate_limited",
            429,
            String::new(),
            Some(("retry-after", "3600")),
        ),
    ] {
        let f = Fixture::new();
        let mut e = exchange(URL, status, &page);
        if let Some((name, value)) = header {
            e["headers"] = json!([[name, value]]);
        }
        f.replay(&[e]);
        let doc = f.json(&["fetch", URL, "--json"], 12);
        assert_eq!(doc["problems"][0]["failure"]["class"], class, "{doc}");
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
