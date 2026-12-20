//! Recognised sites use C32 placeholders without entering HTTP, including offline.
#![cfg(feature = "http-test-hooks")]
#[allow(dead_code)]
mod storage_support;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    time::{Duration, Instant},
};
use storage_support::Directory;

const URL: &str = "https://www.codechef.com/problems/FLOW001";
const ID: &str = "codechef:FLOW001";
const FLAT: &str = "problems/codechef-FLOW001";

struct Fixture(Directory);
impl Fixture {
    fn new() -> Self {
        let f = Self(Directory::new());
        f.write("cpforge.toml", "schema=1\n");
        f.write("user.toml", "schema=1\n");
        f.write(
            ".cpforge/job-seq",
            "schema = 1\nepoch = '0123456789abcdef0123456789abcdef'\nnext = '0'\n",
        );
        f.replay(&[]);
        f
    }
    fn path(&self, path: &str) -> PathBuf {
        self.0.path(path)
    }
    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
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
            .env_remove("CPF_TEST_FETCH_TERMINAL")
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_CRASH_FILE")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .env_remove("CPF_STORAGE_BARRIER_DIR")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }
    fn run(&self, args: &[&str], code: i32) -> Output {
        self.finish(self.command(args).spawn().unwrap(), code)
    }
    fn finish(&self, child: Child, code: i32) -> Output {
        let output = finish(child);
        assert_eq!(
            output.status.code(),
            Some(code),
            "stdout={}\nstderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }
    fn json(&self, args: &[&str], code: i32) -> Value {
        serde_json::from_slice(&self.run(args, code).stdout).unwrap()
    }
}
fn finish(mut child: Child) -> Output {
    fn drain(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            pipe.read_to_end(&mut bytes).unwrap();
            bytes
        })
    }
    let stdout = child.stdout.take().map(drain);
    let stderr = child.stderr.take().map(drain);
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("placeholder CLI watchdog");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    Output {
        status,
        stdout: stdout.map(|t| t.join().unwrap()).unwrap_or_default(),
        stderr: stderr.map(|t| t.join().unwrap()).unwrap_or_default(),
    }
}

fn no_parser(doc: &Value, placeholder: Option<&str>) {
    assert_eq!(doc["problems"][0]["failure"]["class"], "unsupported");
    assert_eq!(doc["problems"][0]["failure"]["reason"], "no_parser");
    assert_eq!(doc["problems"][0]["placeholder"].as_str(), placeholder);
    for count in [
        "wire_requests",
        "connection_attempts",
        "redirects",
        "retries",
        "revalidated",
    ] {
        assert_eq!(doc["network"][count], 0, "{count}");
    }
}

#[test]
fn no_parser_requires_approval_and_uses_the_canonical_url_in_both_layouts() {
    for layout in ["flat", "site"] {
        for offline in [false, true] {
            let f = Fixture::new();
            f.write(
                ".cpforge/layout.toml",
                format!("schema=1\nlayout='{layout}'\n"),
            );
            let alias = "http://codechef.com/START150/problems/flow001/?ignored=1";
            let mut args = vec!["fetch", alias, "--json"];
            if offline {
                args.push("--offline");
            }
            let output = f.run(&args, 12);
            no_parser(
                &serde_json::from_slice(&output.stdout).unwrap(),
                Some("not_requested"),
            );
            assert!(
                String::from_utf8_lossy(&output.stderr)
                    .contains("cpf: hint: rerun with --create-on-failure")
            );
            let dir = if layout == "flat" {
                FLAT
            } else {
                "problems/codechef/FLOW001"
            };
            assert!(!f.path(dir).exists());
            args.push("--create-on-failure");
            no_parser(&f.json(&args, 9), Some("created"));
            let metadata = fs::read_to_string(f.path(dir).join("problem.toml")).unwrap();
            let record: toml_edit::DocumentMut = metadata.parse().unwrap();
            assert_eq!(record["problem"]["id"].as_str(), Some(ID));
            assert_eq!(record["problem"]["url"].as_str(), Some(URL));
            assert_eq!(fs::read_dir(f.path(dir)).unwrap().count(), 1);
            assert!(!f.path("permit").exists());
            assert!(!f.path(".cpforge/cache/http").exists());
            let status = f.json(&["status", ID, "--json"], 0);
            assert_eq!(status["problems"][0]["fetch"]["state"], "not_fetched");
            let listing = f.json(&["ls", "--json"], 0);
            assert_eq!(listing["problems"][0]["fetch"], "not_fetched");
            let output = f.run(&["status", ID], 0);
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("not fetched yet (placeholder)")
            );
            let output = f.run(&["ls"], 0);
            assert!(String::from_utf8_lossy(&output.stdout).contains("(not fetched)"));
            let child = f
                .command(&["fetch", ".", "--create-on-failure", "--json"])
                .current_dir(f.path(dir))
                .env("CPF_TEST_FETCH_TERMINAL", "1")
                .spawn()
                .unwrap();
            let output = f.finish(child, 12);
            no_parser(&serde_json::from_slice(&output.stdout).unwrap(), None);
            assert!(!String::from_utf8_lossy(&output.stderr).contains("[y/N]"));
            assert_eq!(
                fs::read_to_string(f.path(dir).join("problem.toml")).unwrap(),
                metadata
            );
            assert_eq!(fs::read_dir(f.path(dir)).unwrap().count(), 1);
            assert!(!f.path("permit").exists());
            assert!(!f.path(".cpforge/cache/http").exists());
        }
    }
}

#[test]
fn human_failure_and_prompt_name_the_cause() {
    let reason = "unsupported: no_parser (cpf cannot read codechef pages yet)";
    let f = Fixture::new();
    let out = f.run(&["fetch", URL], 12);
    assert!(String::from_utf8_lossy(&out.stderr).contains(reason));
    assert!(!f.path(FLAT).exists());
    for (answer, approve) in [("y\n", true), ("n\n", false)] {
        let f = Fixture::new();
        let mut child = f
            .command(&["fetch", URL])
            .env("CPF_TEST_FETCH_TERMINAL", "1")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(answer.as_bytes())
            .unwrap();
        let out = f.finish(child, if approve { 9 } else { 12 });
        assert!(String::from_utf8_lossy(&out.stderr).contains(&format!(
            "Fetch failed ({reason}). Create {ID} without samples? [y/N]"
        )));
        assert_eq!(f.path(FLAT).exists(), approve);
        assert!(!f.path("permit").exists());
    }
}

#[test]
fn contest_refusal_never_prompts_or_writes() {
    for flag in [false, true] {
        let f = Fixture::new();
        let mut args = vec!["fetch", "https://www.codechef.com/START150"];
        if flag {
            args.push("--create-on-failure");
        }
        let child = f
            .command(&args)
            .env("CPF_TEST_FETCH_TERMINAL", "1")
            .spawn()
            .unwrap();
        let out = f.finish(child, 12);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("unsupported: contest_no_parser"));
        assert!(!stderr.contains("[y/N]"));
        for path in [
            "problems",
            "contests",
            "permit",
            ".cpforge/fetch",
            ".cpforge/downloads",
            ".cpforge/cache",
        ] {
            assert!(!f.path(path).exists(), "{path}");
        }
    }
}

#[test]
fn edu_placeholder_never_requests_a_page() {
    let f = Fixture::new();
    let url = "https://codeforces.com/edu/course/2/lesson/1/1/practice/contest/279653/problem/A";
    no_parser(
        &f.json(&["fetch", url, "--create-on-failure", "--json"], 9),
        Some("created"),
    );
    let metadata: toml_edit::DocumentMut =
        fs::read_to_string(f.path("problems/codeforces-edu279653-a/problem.toml"))
            .unwrap()
            .parse()
            .unwrap();
    assert_eq!(
        metadata["problem"]["id"].as_str(),
        Some("codeforces:edu279653-a")
    );
    assert_eq!(metadata["problem"]["url"].as_str(), Some(url));
    assert!(!f.path("permit").exists());
}

#[test]
fn kattis_instances_fetch_from_the_public_namespace() {
    let canonical = "https://open.kattis.com/problems/hello";
    let body = include_str!("fixtures/sites/kattis/ordinary/body-0.html");
    for alias in [
        "https://nwerc.kattis.com/problems/hello",
        "https://nwerc.kattis.com/contests/nwerc23/problems/hello",
        "https://open.kattis.com/contests/x/problems/hello",
    ] {
        let f = Fixture::new();
        f.replay(&[json!({"url":canonical,"conditional":false,"status":200,"headers":[["content-type","text/html; charset=utf-8"]],"body":body})]);
        let fetched = f.json(&["fetch", alias, "--json"], 0);
        assert_eq!(fetched["problems"][0]["identity"], "kattis:hello");
        assert_eq!(fetched["problems"][0]["outcome"], "committed");
        assert_eq!(fetched["network"]["wire_requests"], 1);
        let metadata: toml_edit::DocumentMut =
            fs::read_to_string(f.path("problems/kattis-hello/problem.toml"))
                .unwrap()
                .parse()
                .unwrap();
        assert_eq!(metadata["problem"]["url"].as_str(), Some(canonical));
        assert_eq!(
            fs::read(f.path("problems/kattis-hello/tests/sample-1.in")).unwrap(),
            b"1 2\n"
        );
    }
}

#[test]
fn every_recognised_site_fails_before_http_even_offline() {
    for url in [
        URL,
        "https://hackerrank.com/challenges/a",
        "https://hackerearth.com/problem/algorithm/a",
        "https://csacademy.com/contest/archive/task/a",
        "https://facebook.com/codingcompetitions/hacker-cup/2025/round-1/problems/A",
        "https://codingcompetitions.withgoogle.com/codejam/round/0000000000000000/0000000000000000",
        "https://codingcompetitions.withgoogle.com/kickstart/round/0000000000000000/0000000000000000",
        "https://acm.hdu.edu.cn/showproblem.php?pid=1000",
        "https://poj.org/problem?id=1000",
        "https://oj.vnoi.info/problem/a",
        "https://tioj.ck.tp.edu.tw/problems/1",
        "https://zerojudge.tw/ShowProblem?problemid=a001",
        "https://acmp.ru/?main=task&id_task=1",
        "https://informatics.msk.ru/mod/statements/view.php?chapterid=1",
        "https://algotester.com/ArchiveProblem/DisplayWithFile/1",
        "https://lightoj.com/problem/a",
        "https://onlinejudge.org/index.php?page=show_problem&problem=1",
        "https://livearchive.onlinejudge.org/index.php?page=show_problem&problem=1",
    ] {
        for offline in [false, true] {
            let f = Fixture::new();
            let mut args = vec!["fetch", url, "--json"];
            if offline {
                args.push("--offline");
            }
            no_parser(&f.json(&args, 12), Some("not_requested"));
            assert!(!f.path("permit").exists());
            assert!(!f.path(".cpforge/cache/http").exists());
        }
    }
}
