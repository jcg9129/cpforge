//! Real loopback requests to the CLI. Fixtures and child homes stay in this worktree.
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let mut random = [0; 8];
        getrandom::fill(&mut random).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(".w7c-temp")
            .join(format!("{:x}", u64::from_le_bytes(random)));
        fs::create_dir_all(root.join("user")).unwrap();
        fs::write(
            root.join("cpforge.toml"),
            "schema=1\n[workspace]\nactive='active'\n",
        )
        .unwrap();
        fs::create_dir_all(root.join(".cpforge")).unwrap();
        fs::write(
            root.join(".cpforge/layout.toml"),
            "schema=1\nlayout='site'\n",
        )
        .unwrap();
        fs::write(
            root.join(".cpforge/job-seq"),
            "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
        )
        .unwrap();
        Self(root)
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cpf"));
        c.current_dir(&self.0)
            .args(args)
            .env("HOME", self.0.join("user"))
            .env("USERPROFILE", self.0.join("user"))
            .env("XDG_CONFIG_HOME", self.0.join("user"))
            .env("APPDATA", self.0.join("user"))
            .env_remove("CPF_HOOK_DEPTH")
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .env_remove("CPF_STORAGE_BARRIER_DIR");
        c
    }
    fn listen(&self, flags: &[&str]) -> Listener {
        self.listen_with(flags, |_| {})
    }
    fn listen_with(&self, flags: &[&str], configure: impl FnOnce(&mut Command)) -> Listener {
        let reserve = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = reserve.local_addr().unwrap().port();
        drop(reserve);
        let stderr = self.0.join("listener-stderr");
        let mut command = self.command(&["listen", "--port", &port.to_string()]);
        configure(&mut command);
        let child = command
            .args(flags)
            .stdout(Stdio::piped())
            .stderr(fs::File::create(&stderr).unwrap())
            .spawn()
            .unwrap();
        let mut l = Listener {
            child: Some(child),
            port,
            stderr,
        };
        let deadline = Instant::now() + Duration::from_secs(15);
        while !l.warnings().contains("listening on") {
            assert!(
                l.child.as_mut().unwrap().try_wait().unwrap().is_none(),
                "{}",
                l.warnings()
            );
            assert!(Instant::now() < deadline, "listener startup timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
        l
    }
    fn record(&self, identity: &str) -> (PathBuf, toml_edit::DocumentMut) {
        let id = cpforge::names::ProblemIdentity::parse(identity).unwrap();
        let site = identity.split(':').next().unwrap();
        let path = self.0.join("problems").join(site).join(match &id {
            cpforge::names::ProblemIdentity::Local(n) => n.as_str(),
            cpforge::names::ProblemIdentity::Remote(r) => r.native(),
        });
        let doc = fs::read_to_string(path.join("problem.toml"))
            .unwrap()
            .parse()
            .unwrap();
        (path, doc)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Listener {
    child: Option<Child>,
    port: u16,
    stderr: PathBuf,
}
impl Listener {
    fn raw(&self, request: &[u8]) -> String {
        let mut stream = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        stream.write_all(request).unwrap();
        let mut response = Vec::new();
        // A server closing with unread bytes can reset after its HTTP response.
        let _ = stream.read_to_end(&mut response);
        String::from_utf8(response).unwrap()
    }
    fn post(&self, payload: &Value) -> String {
        let body = serde_json::to_vec(payload).unwrap();
        let mut req = format!("POST / HTTP/1.1\r\nHost: localhost:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", self.port, body.len()).into_bytes();
        req.extend(body);
        self.raw(&req)
    }
    fn warnings(&self) -> String {
        fs::read_to_string(&self.stderr).unwrap()
    }
    fn done(mut self, code: i32) -> Output {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if self.child.as_mut().unwrap().try_wait().unwrap().is_some() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "listener did not finish: {}",
                self.warnings()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = self.child.take().unwrap().wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(code), "{}", self.warnings());
        output
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(c) = &mut self.child {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
fn problem(url: &str) -> Value {
    json!({"name":"G. Castle Defense","group":"Synthetic round","url":url,"interactive":false,"memoryLimit":256,"timeLimit":1500,
        "tests":[{"input":"5 0 6\n5 4 3 4 9\n","output":"5\n"}],"testType":"single","input":{"type":"stdin"},"output":{"type":"stdout"},"languages":{"java":{"mainClass":"Main"}}})
}
fn report(output: &Output) -> cpforge::report::wire::ListenDocument {
    cpforge::report::wire::read::read_listen(&output.stdout).unwrap()
}
#[test]
fn known_sites_match_fetch_registry_and_store_samples_limits_and_provenance() {
    for url in [
        "https://codeforces.com/problemset/problem/954/G",
        "https://atcoder.jp/contests/abc123/tasks/abc123_a",
        "https://acm.hdu.edu.cn/showproblem.php?pid=1000",
    ] {
        let f = Fixture::new();
        let cpforge::sites::Resolved::Problem(reference) = cpforge::sites::resolve(url).unwrap()
        else {
            panic!()
        };
        let l = f.listen(&["--once", "--json"]);
        assert!(
            l.post(&problem(url)).starts_with("HTTP/1.1 200"),
            "{}",
            l.warnings()
        );
        let out = report(&l.done(0));
        assert_eq!(out.problems[0].identity, reference.identity.to_string());
        // Offline fetch creates a placeholder through the real fetch CLI;
        // its on-disk name must be identical to Companion publication.
        let fetch_fixture = Fixture::new();
        let fetched = fetch_fixture
            .command(&["fetch", url, "--offline", "--create-on-failure", "--json"])
            .output()
            .unwrap();
        assert_eq!(fetched.status.code(), Some(9), "{fetched:?}");
        let (fetch_path, _) = fetch_fixture.record(&reference.identity.to_string());
        let (path, doc) = f.record(&reference.identity.to_string());
        assert_eq!(
            path.strip_prefix(&f.0).unwrap(),
            fetch_path.strip_prefix(&fetch_fixture.0).unwrap()
        );
        assert_eq!(
            doc["problem"]["id"].as_str(),
            Some(reference.identity.to_string().as_str())
        );
        assert_eq!(doc["problem"]["title"].as_str(), Some("G. Castle Defense"));
        assert_eq!(doc["problem"]["group"].as_str(), Some("Synthetic round"));
        assert_eq!(doc["problem"]["limits"]["time_ms"].as_integer(), Some(1500));
        assert_eq!(
            doc["problem"]["limits"]["memory_bytes"].as_integer(),
            Some(256 * 1024 * 1024)
        );
        assert_eq!(
            fs::read(path.join("tests/sample-1.in")).unwrap(),
            b"5 0 6\n5 4 3 4 9\n"
        );
        assert_eq!(fs::read(path.join("tests/sample-1.ans")).unwrap(), b"5\n");
        let history_dir =
            f.0.join(".cpforge/fetch")
                .join(reference.identity.directory().as_str());
        let history = fs::read_dir(history_dir)
            .unwrap()
            .map(|p| p.unwrap().path())
            .find(|p| p.file_name().unwrap().to_string_lossy().starts_with("txn-"))
            .unwrap();
        let h: toml_edit::DocumentMut = fs::read_to_string(history).unwrap().parse().unwrap();
        assert_eq!(h["provenance"]["source"].as_str(), Some("companion"));
        assert_eq!(h["schema"].as_integer(), Some(2));
        let status = f.command(&["status", "--all", "--json"]).output().unwrap();
        assert!(status.status.success(), "{status:?}");
        assert!(!String::from_utf8_lossy(&status.stdout).contains("\"record\":\"malformed\""));
    }
}
#[test]
fn local_collisions_missing_url_and_file_io() {
    let f = Fixture::new();
    let l = f.listen(&["--events"]);
    let mut p = problem("https://unknown.example/task/a");
    p["input"] = json!({"type":"file","fileName":"castle.in"});
    p["output"] = json!({"type":"file","fileName":"castle.out"});
    for _ in 0..2 {
        assert!(l.post(&p).contains("200 OK"), "{}", l.warnings());
    }
    p.as_object_mut().unwrap().remove("url");
    assert!(l.post(&p).contains("200 OK"), "{}", l.warnings());
    for (n, expected_url) in [(1, true), (2, true), (3, false)] {
        let id = if n == 1 {
            "local:g-castle-defense".to_owned()
        } else {
            format!("local:g-castle-defense-{n}")
        };
        let (_, doc) = f.record(&id);
        assert_eq!(doc["config"]["io"]["input"].as_str(), Some("castle.in"));
        assert_eq!(doc["config"]["io"]["output"].as_str(), Some("castle.out"));
        assert_eq!(doc["problem"].get("url").is_some(), expected_url);
    }
}
#[test]
fn regex_and_interactive_warn_and_remain_storable() {
    for interactive in [false, true] {
        let f = Fixture::new();
        let l = f.listen(&["--once", "--json"]);
        let mut p = problem("");
        p["input"] = json!({"type":"regex","pattern":".*\\.in"});
        p["interactive"] = json!(interactive);
        assert!(l.post(&p).contains("200 OK"), "{}", l.warnings());
        let out = report(&l.done(0));
        assert!(out.problems[0].warnings.iter().any(|w| w.contains("regex")));
        assert_eq!(out.problems[0].tests, usize::from(!interactive));
        assert_eq!(
            out.problems[0]
                .warnings
                .iter()
                .any(|w| w.contains("interactor")),
            interactive
        );
        let (_, doc) = f.record("local:g-castle-defense");
        assert!(doc.get("config").and_then(|c| c.get("io")).is_none());
    }
}
#[test]
fn once_batch_duplicate_events_and_switch_use_normal_selection() {
    let f = Fixture::new();
    for id in ["local:a", "local:b", "local:c"] {
        let p =
            f.0.join("problems/local")
                .join(id.strip_prefix("local:").unwrap());
        fs::create_dir_all(&p).unwrap();
        fs::write(
            p.join("problem.toml"),
            format!("schema=1\n[problem]\nid='{id}'\n"),
        )
        .unwrap();
    }
    assert!(
        f.command(&["tabs", "add", "local:c"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let mut l = f.listen(&["--once", "--switch", "--events"]);
    for (n, name) in ["A", "A", "B", "C"].into_iter().enumerate() {
        let mut p = problem("");
        p["name"] = json!(name);
        p["batch"] = json!({"id":"round","size":3});
        // Local problems in this fixture allocate suffixed names.
        assert!(l.post(&p).contains("200 OK"), "{}", l.warnings());
        if n < 3 {
            assert!(l.child.as_mut().unwrap().try_wait().unwrap().is_none());
        }
    }
    let out = l.done(0);
    let lines: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(lines.len(), 5);
    assert_eq!(lines[0]["document"], "event_stream");
    for (i, event) in lines[1..4].iter().enumerate() {
        assert_eq!(event["seq"], i + 1);
        assert_eq!(event["event"], "problem_received");
    }
    let final_doc = serde_json::to_vec(&lines[4]["report"]).unwrap();
    let doc = cpforge::report::wire::read::read_listen(&final_doc).unwrap();
    assert_eq!(doc.problems.len(), 3);
    assert_eq!(doc.batches[0].received, 3);
    assert_eq!(doc.problems[2].identity, "local:c-2");
    let current = f.command(&["current"]).output().unwrap();
    assert!(String::from_utf8_lossy(&current.stdout).contains("local:c-2"));
    #[cfg(unix)]
    assert_eq!(
        fs::read_link(f.0.join("active")).unwrap(),
        PathBuf::from("problems/local/c-2")
    );
    assert!(!f.0.join("contests").exists());
}
#[test]
fn refetch_keeps_edited_test_and_reports_changed_file_io() {
    let f = Fixture::new();
    let url = "https://codeforces.com/problemset/problem/954/G";
    let l = f.listen(&["--once"]);
    assert!(l.post(&problem(url)).contains("200 OK"));
    l.done(0);
    let cpforge::sites::Resolved::Problem(reference) = cpforge::sites::resolve(url).unwrap() else {
        panic!()
    };
    let (path, _) = f.record(&reference.identity.to_string());
    fs::write(path.join("tests/sample-1.in"), "edited\n").unwrap();
    let mut p = problem(url);
    p["tests"][0]["input"] = json!("upstream changed\n");
    p["input"] = json!({"type":"file","fileName":"new.in"});
    let l = f.listen(&["--once", "--json"]);
    assert!(l.post(&p).contains("200 OK"), "{}", l.warnings());
    let doc = report(&l.done(0));
    assert!(
        doc.problems[0]
            .warnings
            .iter()
            .any(|w| w.contains("file_io_changed"))
    );
    assert_eq!(
        fs::read_to_string(path.join("tests/sample-1.in")).unwrap(),
        "edited\n"
    );
    let tests = fs::read_to_string(path.join("tests.toml")).unwrap();
    assert!(tests.contains("sample-1.in"));
}
#[test]
fn rejects_bad_requests_without_stopping_or_echoing_bodies() {
    let f = Fixture::new();
    let l = f.listen(&["--once", "--json"]);
    let host = format!("Host: localhost:{}\r\n", l.port);
    let cases = [
        (
            "POST",
            "/",
            "Content-Type: application/json\r\nContent-Length: 1\r\n",
            "{",
            400,
        ),
        (
            "POST",
            "/",
            "Content-Type: application/json\r\nContent-Length: 33554433\r\n",
            "",
            413,
        ),
        ("GET", "/", "", "", 405),
        ("OPTIONS", "/", "", "", 405),
        ("POST", "/evil", "", "", 404),
        (
            "POST",
            "/",
            "Content-Type: text/plain\r\nContent-Length: 0\r\n",
            "",
            415,
        ),
        (
            "POST",
            "/",
            "Content-Type: application/json\r\nOrigin: https://evil.example\r\nContent-Length: 0\r\n",
            "",
            403,
        ),
        (
            "POST",
            "/",
            "Content-Type: application/json\r\nContent-Length: 0\r\nContent-Length: 0\r\n",
            "",
            400,
        ),
        ("POST", "/", "Content-Type: application/json\r\n", "", 411),
        (
            "POST",
            "/",
            "Content-Type: application/json\r\nTransfer-Encoding: chunked\r\nContent-Length: 0\r\n",
            "",
            400,
        ),
    ];
    for (method, path, headers, body, code) in cases {
        let response =
            l.raw(format!("{method} {path} HTTP/1.1\r\n{host}{headers}\r\n{body}").as_bytes());
        assert!(
            response.starts_with(&format!("HTTP/1.1 {code}")),
            "{response}"
        );
        assert!(!response.to_lowercase().contains("access-control-allow"));
    }
    let bad_host = l.raw(b"POST / HTTP/1.1\r\nHost: evil.example:27121\r\nContent-Type: application/json\r\nContent-Length: 0\r\n\r\n");
    assert!(bad_host.contains("403 Forbidden"));
    let mut invalid = problem("");
    invalid["tests"] = json!(vec![json!({"input":"","output":""}); 65]);
    assert!(l.post(&invalid).contains("400 Bad Request"));
    let long_header = format!(
        "POST / HTTP/1.1\r\n{host}X-Large: {}\r\n\r\n",
        "a".repeat(65536)
    );
    assert!(l.raw(long_header.as_bytes()).contains("431"));
    assert!(l.post(&problem("")).contains("200 OK"));
    assert_eq!(
        l.warnings()
            .lines()
            .filter(|l| l.contains("rejected request"))
            .count(),
        13
    );
    assert_eq!(report(&l.done(0)).problems.len(), 1);
}
#[test]
fn extension_origin_allowed_and_occupied_port_is_unavailable_resource() {
    let f = Fixture::new();
    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = occupied.local_addr().unwrap().port();
    let out = f
        .command(&["listen", "--port", &port.to_string(), "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(10));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains(&port.to_string()) && err.contains("--port 10043"));
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["document"],
        "error"
    );
    let l = f.listen(&["--once"]);
    let body = br#"{"name":"Extension"}"#;
    assert!(l.raw(format!("POST / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: chrome-extension://abc\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}", l.port, body.len(), std::str::from_utf8(body).unwrap()).as_bytes()).contains("200 OK"));
    l.done(0);
}

// These lifecycle tests need Unix signals or a POSIX shell.
// All other HTTP/publication tests run on Windows as well.
#[cfg(unix)]
#[test]
fn ctrl_c_reports_partial_batch_and_delivers_json_before_signal_exit() {
    let f = Fixture::new();
    let mut l = f.listen(&["--once", "--json"]);
    let mut p = problem("");
    p["batch"] = json!({"id":"partial","size":3});
    assert!(l.post(&p).contains("200 OK"));
    let child = l.child.as_mut().unwrap();
    // SAFETY: this is our live child PID and SIGINT is a valid signal.
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = l.child.take().unwrap().wait_with_output().unwrap();
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(out.status.signal(), Some(libc::SIGINT));
    let doc = report(&out);
    assert!(doc.cancelled);
    assert_eq!(doc.batches[0].received, 1);
    assert!(l.warnings().contains("partial batch: 1/3"));
}
#[cfg(unix)]
#[test]
fn ctrl_c_during_switch_hook_delivers_cancelled_report_and_partial_counts() {
    use std::os::unix::process::ExitStatusExt;

    let f = Fixture::new();
    fs::write(
        f.0.join("hook.sh"),
        "echo started > \"$CPF_WORKSPACE/hook-started\"\nexec sleep 30\n",
    )
    .unwrap();
    fs::write(f.0.join("cpforge.toml"), "schema=1\n[workspace]\nactive='active'\n[commands.received]\nargv=['/bin/sh','{workspace}/hook.sh']\n[commands.later]\nargv=['/bin/sh','-c','touch \"$CPF_WORKSPACE/later-hook\"']\n[hooks]\non_switch=['received','later']\n").unwrap();
    fs::create_dir_all(f.0.join("user/cpforge")).unwrap();
    fs::write(
        f.0.join("user/cpforge/config.toml"),
        format!(
            "schema=1\n[hooks]\nenabled=true\ntrusted_workspaces=[{}]\n",
            serde_json::to_string(f.0.to_str().unwrap()).unwrap()
        ),
    )
    .unwrap();
    let mut l = f.listen(&["--once", "--switch", "--json"]);
    // Receipt waits for hooks, so send without waiting for the HTTP response.
    let mut stream = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, l.port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let body = serde_json::to_vec(&json!({"name":"Sleeping hook", "tests":[{"input":"in", "output":"out"}], "batch":{"id":"hook-partial","size":3}})).unwrap();
    write!(stream, "POST / HTTP/1.1\r\nHost: localhost:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", l.port, body.len()).unwrap();
    stream.write_all(&body).unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while !f.0.join("hook-started").exists() {
        assert!(
            l.child.as_mut().unwrap().try_wait().unwrap().is_none(),
            "{}",
            l.warnings()
        );
        assert!(
            Instant::now() < deadline,
            "hook did not start: {}",
            l.warnings()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let child = l.child.as_mut().unwrap();
    // SAFETY: signal only the live listener child owned by this fixture.
    assert_eq!(
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) },
        0
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        assert!(
            Instant::now() < deadline,
            "listener did not cancel its hook"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = l.child.take().unwrap().wait_with_output().unwrap();
    assert_eq!(out.status.signal(), Some(libc::SIGINT));
    let doc = report(&out);
    assert!(doc.cancelled);
    assert_eq!(doc.problems.len(), 1);
    assert_eq!(doc.problems[0].identity, "local:sleeping-hook");
    assert_eq!(doc.problems[0].outcome, "committed");
    assert_eq!(doc.problems[0].tests, 1);
    assert_eq!(doc.batches[0].received, 1);
    assert_eq!(doc.batches[0].size, 3);
    assert!(l.warnings().contains("partial batch: 1/3"));
    assert!(l.warnings().contains("switch hooks: cancelled"));
    assert!(!f.0.join("later-hook").exists());
    assert!(
        fs::read_to_string(f.0.join(".cpforge/state.toml"))
            .unwrap()
            .contains("local:sleeping-hook")
    );
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.contains("200 OK"));
}

#[cfg(unix)]
#[test]
fn switch_updates_matching_tab_and_executes_trusted_hook() {
    let f = Fixture::new();
    for name in ["before", "target"] {
        let path = f.0.join("problems/local").join(name);
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("problem.toml"),
            format!("schema=1\n[problem]\nid='local:{name}'\n"),
        )
        .unwrap();
    }
    for args in [
        ["tabs", "add", "local:before"],
        ["tabs", "add", "local:target"],
        ["switch", "local:before", "--color=never"],
    ] {
        assert!(f.command(&args).output().unwrap().status.success());
    }
    // A known remote target can be updated in place and matched to an existing tab.
    let path = f.0.join("problems/codeforces/954-g");
    fs::create_dir_all(&path).unwrap();
    fs::write(
        path.join("problem.toml"),
        "schema=1\n[problem]\nid='codeforces:954-g'\n",
    )
    .unwrap();
    assert!(
        f.command(&["tabs", "add", "codeforces:954-g"])
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::write(
        f.0.join("hook.sh"),
        "printf '%s' \"$CPF_PROBLEM_ID\" > \"$CPF_WORKSPACE/hooked\"\n",
    )
    .unwrap();
    fs::write(f.0.join("cpforge.toml"), "schema=1\n[workspace]\nactive='active'\n[commands.received]\nargv=['/bin/sh','{workspace}/hook.sh']\n[hooks]\non_switch=['received']\n").unwrap();
    fs::create_dir_all(f.0.join("user/cpforge")).unwrap();
    fs::write(
        f.0.join("user/cpforge/config.toml"),
        format!(
            "schema=1\n[hooks]\nenabled=true\ntrusted_workspaces=[{}]\n",
            serde_json::to_string(f.0.to_str().unwrap()).unwrap()
        ),
    )
    .unwrap();
    let l = f.listen(&["--once", "--switch", "--json"]);
    assert!(
        l.post(&problem("https://codeforces.com/problemset/problem/954/G"))
            .contains("200 OK"),
        "{}",
        l.warnings()
    );
    let warnings = l.warnings();
    assert_eq!(report(&l.done(0)).problems[0].identity, "codeforces:954-g");
    assert_eq!(
        fs::read_to_string(f.0.join("hooked")).unwrap_or_else(|e| panic!("{e}: {warnings}")),
        "codeforces:954-g"
    );
    let tabs = f.command(&["tabs", "--json"]).output().unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&tabs.stdout).unwrap()["current"],
        3
    );
    assert_eq!(
        fs::read_link(f.0.join("active")).unwrap(),
        PathBuf::from("problems/codeforces/954-g")
    );
}

#[test]
fn local_names_resembling_remote_keys_and_portable_collisions() {
    let f = Fixture::new();
    let collision = f.0.join("problems/local/CASE");
    fs::create_dir_all(&collision).unwrap();
    fs::write(
        collision.join("problem.toml"),
        "schema=1\n[problem]\nid='local:CASE'\n",
    )
    .unwrap();
    for (name, expected) in [
        ("CSES 1", "local:cses-1"),
        ("CASE", "local:case-2"),
        ("CON", "local:problem"),
        ("你好", "local:problem-2"),
    ] {
        let l = f.listen(&["--once", "--json"]);
        let p = json!({"name":name});
        assert!(l.post(&p).contains("200 OK"), "{}", l.warnings());
        assert_eq!(report(&l.done(0)).problems[0].identity, expected);
        f.record(expected);
    }
}
#[test]
fn concurrent_posts_are_serialized_and_batch_sizes_are_checked() {
    let f = Fixture::new();
    let l = f.listen(&["--once", "--json"]);
    let mut first = problem("");
    first["name"] = json!("First");
    first["batch"] = json!({"id":"concurrent","size":3});
    assert!(l.post(&first).contains("200 OK"));
    first["batch"]["size"] = json!(4);
    assert!(l.post(&first).contains("400 Bad Request"));
    let port = l.port;
    let handles:Vec<_>=(2..=3).map(|n| std::thread::spawn(move || {
        let body=serde_json::to_string(&json!({"name":format!("Problem {n}"),"batch":{"id":"concurrent","size":3}})).unwrap();
        let mut stream=TcpStream::connect((std::net::Ipv4Addr::LOCALHOST,port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        write!(stream,"POST / HTTP/1.1\r\nHost: localhost:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let mut response=String::new();stream.read_to_string(&mut response).unwrap();assert!(response.contains("200 OK"));
    })).collect();
    for h in handles {
        h.join().unwrap();
    }
    let doc = report(&l.done(0));
    assert_eq!(doc.problems.len(), 3);
    assert_eq!(doc.batches[0].received, 3);
}

#[test]
fn placeholder_filling_and_storage_failure_use_fetch_transaction_rules() {
    let f = Fixture::new();
    let path = f.0.join("problems/codeforces/954-g");
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("problem.toml"),"schema=1\n[problem]\nid='codeforces:954-g'\nurl='https://codeforces.com/problemset/problem/954/G'\n").unwrap();
    let p = problem("https://codeforces.com/problemset/problem/954/G");
    let l = f.listen(&["--once", "--json"]);
    assert!(l.post(&p).contains("200 OK"));
    assert_eq!(report(&l.done(0)).problems[0].outcome, "committed");
    let (_, doc) = f.record("codeforces:954-g");
    assert_eq!(doc["problem"]["title"].as_str(), Some("G. Castle Defense"));
    let l = f.listen(&["--once", "--json"]);
    assert!(l.post(&p).contains("200 OK"));
    assert_eq!(report(&l.done(0)).problems[0].outcome, "unchanged");
    fs::write(path.join("tests.toml"), "schema=9999\n").unwrap();
    let l = f.listen(&["--once", "--json"]);
    assert!(l.post(&p).contains("500 Internal Server Error"));
    let doc = report(&l.done(8));
    assert_eq!(doc.problems[0].outcome, "failed");
    assert!(!doc.problems[0].warnings.is_empty());
    assert_eq!(
        fs::read_to_string(path.join("tests.toml")).unwrap(),
        "schema=9999\n"
    );
}

#[test]
fn a_failed_batch_duplicate_keeps_its_failure_response() {
    let f = Fixture::new();
    let path = f.0.join("problems/codeforces/954-g");
    fs::create_dir_all(&path).unwrap();
    fs::write(
        path.join("problem.toml"),
        "schema=1\n[problem]\nid='codeforces:954-g'\n",
    )
    .unwrap();
    fs::write(path.join("tests.toml"), "schema=9999\n").unwrap();
    let l = f.listen(&["--once", "--json"]);
    let mut p = problem("https://codeforces.com/problemset/problem/954/G");
    p["batch"] = json!({"id":"failure","size":2});
    for _ in 0..2 {
        assert!(l.post(&p).contains("500 Internal Server Error"));
    }
    let next = json!({"name":"Good", "batch":{"id":"failure","size":2}});
    assert!(l.post(&next).contains("200 OK"));
    let doc = report(&l.done(8));
    assert_eq!(doc.problems.len(), 2);
    assert_eq!(doc.batches[0].received, 2);
}

#[test]
fn once_finishes_when_an_interleaved_batch_completes() {
    let f = Fixture::new();
    let l = f.listen(&["--once", "--json"]);
    assert!(
        l.post(&json!({"name":"Pending", "batch":{"id":"pending","size":3}}))
            .contains("200 OK")
    );
    assert!(
        l.post(&json!({"name":"Complete", "batch":{"id":"complete","size":1}}))
            .contains("200 OK")
    );
    let doc = report(&l.done(0));
    assert_eq!(doc.problems.len(), 2);
    assert!(
        doc.batches
            .iter()
            .any(|b| b.id == "pending" && b.received == 1 && b.size == 3)
    );
    assert!(
        doc.batches
            .iter()
            .any(|b| b.id == "complete" && b.received == b.size)
    );
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn local_allocation_retries_when_add_creates_the_candidate() {
    // Exercise both allocation -> prepare and prepare -> publication races.
    for barrier in ["listen.local_allocated", "listen.local_prepared"] {
        let f = Fixture::new();
        let mut l = f.listen_with(&["--once", "--json"], |command| {
            command
                .env("CPF_STORAGE_PAUSE_AT", barrier)
                .env("CPF_STORAGE_BARRIER_DIR", &f.0);
        });
        let mut stream = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, l.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let body = serde_json::to_vec(&problem("")).unwrap();
        write!(stream, "POST / HTTP/1.1\r\nHost: localhost:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", l.port, body.len()).unwrap();
        stream.write_all(&body).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !l.warnings().contains(&format!("CPF-PAUSED {barrier}")) {
            assert!(
                l.child.as_mut().unwrap().try_wait().unwrap().is_none(),
                "{}",
                l.warnings()
            );
            assert!(
                Instant::now() < deadline,
                "did not pause at {barrier}: {}",
                l.warnings()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let added = f.command(&["add", "g-castle-defense"]).output().unwrap();
        assert!(added.status.success(), "{added:?}");
        let (path, mut metadata) = f.record("local:g-castle-defense");
        metadata["problem"]["title"] =
            toml_edit::value("Created between allocation and publication");
        metadata["problem"]["time_ms"] = toml_edit::value(4321);
        fs::write(path.join("problem.toml"), metadata.to_string()).unwrap();
        fs::create_dir_all(path.join("tests")).unwrap();
        fs::write(path.join("tests/sample-1.in"), "original input\n").unwrap();
        fs::write(path.join("tests/sample-1.ans"), "original output\n").unwrap();
        fs::write(path.join("tests.toml"), "schema=1\n[[test]]\nid='sample-1'\ninput='tests/sample-1.in'\nanswer='tests/sample-1.ans'\norigin='sample'\nenabled=true\n").unwrap();
        let preserved = [
            "problem.toml",
            "tests.toml",
            "tests/sample-1.in",
            "tests/sample-1.ans",
        ]
        .map(|name| (name, fs::read(path.join(name)).unwrap()));
        fs::write(f.0.join(format!("{barrier}.release")), b"go").unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        assert!(response.contains("200 OK"), "{response}: {}", l.warnings());
        let doc = report(&l.done(0));
        assert_eq!(doc.problems.len(), 1);
        assert_eq!(doc.problems[0].identity, "local:g-castle-defense-2");
        assert_eq!(doc.problems[0].outcome, "committed");
        let (imported, metadata) = f.record("local:g-castle-defense-2");
        assert_eq!(
            metadata["problem"]["title"].as_str(),
            Some("G. Castle Defense")
        );
        assert_eq!(
            fs::read(imported.join("tests/sample-1.in")).unwrap(),
            b"5 0 6\n5 4 3 4 9\n"
        );
        for (name, bytes) in preserved {
            assert_eq!(
                fs::read(path.join(name)).unwrap(),
                bytes,
                "{barrier}: {name}"
            );
        }
    }
}
