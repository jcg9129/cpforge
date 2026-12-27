//! Placeholder contract rows, using the production dispatcher and fixture transport.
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

const URL: &str = "https://atcoder.jp/contests/abc400/tasks/abc400_a";
const ID: &str = "atcoder:abc400_a";
const FLAT: &str = "problems/atcoder-abc400_a";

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
    fn placeholder(&self) {
        self.json(
            &["fetch", URL, "--offline", "--create-on-failure", "--json"],
            9,
        );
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
fn exchange(url: &str, status: u16, body: &str) -> Value {
    json!({"url":url,"conditional":false,"status":status,"headers":[["content-type","text/html; charset=utf-8"]],"body":body})
}
fn page() -> String {
    fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/sites/atcoder/modern-english/body-0.html"),
    )
    .unwrap()
}
fn failure(class: &str) -> Option<Value> {
    Some(match class {
        "auth_required" => exchange(URL, 401, ""),
        "challenge" => exchange(URL, 403, ""),
        "rate_limited" => {
            let mut e = exchange(URL, 429, "");
            e["headers"] = json!([["retry-after", "120"]]);
            e
        }
        "not_found" => exchange(URL, 404, ""),
        "not_available" => exchange(
            URL,
            200,
            "<div class='alert-warning'>Contest has not started</div>",
        ),
        "unsupported" => exchange(URL, 200, &format!("{}<p>output-only problem</p>", page())),
        "unrecognized" => exchange(URL, 200, "unknown document"),
        "parser_failure" => exchange(
            URL,
            200,
            &page().replace("Sample Output 1", "Sample Output 2"),
        ),
        "network" => exchange(URL, 418, ""),
        "offline_miss" => return None,
        _ => unreachable!(),
    })
}

/// SG-79/80, SI-28.01/.02, R-P01: every failure class, both layouts and template policies.
#[test]
fn all_failure_classes_require_approval_and_publish_only_add_material() {
    for layout in ["flat", "site"] {
        for template in [false, true] {
            for class in [
                "auth_required",
                "challenge",
                "rate_limited",
                "not_found",
                "not_available",
                "unsupported",
                "unrecognized",
                "parser_failure",
                "network",
                "offline_miss",
            ] {
                for approve in [false, true] {
                    let f = Fixture::new();
                    f.write(
                        ".cpforge/layout.toml",
                        format!("schema=1\nlayout='{layout}'\n"),
                    );
                    if template {
                        f.write("user.toml", "schema=1\ndefault_language='python'\n[languages.python]\ntemplate={path='starter.py'}\n");
                        f.write("starter.py", "print('starter')\n");
                    }
                    let exchange = failure(class);
                    f.replay(&exchange.into_iter().collect::<Vec<_>>());
                    let mut args = vec!["fetch", URL, "--json"];
                    if class == "offline_miss" {
                        args.push("--offline");
                    }
                    if approve {
                        args.push("--create-on-failure");
                    }
                    let output = f.run(&args, if approve { 9 } else { 12 });
                    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
                    assert_eq!(doc["schema"], 4);
                    assert_eq!(doc["problems"][0]["outcome"], "failed");
                    assert_eq!(doc["problems"][0]["failure"]["class"], class);
                    assert_eq!(
                        doc["problems"][0]["placeholder"],
                        if approve { "created" } else { "not_requested" }
                    );
                    assert_eq!(
                        doc["network"]["wire_requests"],
                        u32::from(class != "offline_miss")
                    );
                    let dir = if layout == "flat" {
                        FLAT
                    } else {
                        "problems/atcoder/abc400_a"
                    };
                    if approve {
                        let record: toml_edit::DocumentMut =
                            fs::read_to_string(f.path(dir).join("problem.toml"))
                                .unwrap()
                                .parse()
                                .unwrap();
                        assert_eq!(record["problem"]["id"].as_str(), Some(ID));
                        assert_eq!(record["problem"]["url"].as_str(), Some(URL));
                        assert!(record["problem"]["created_at"].as_str().is_some());
                        for key in ["title", "kind", "limits"] {
                            assert!(record["problem"].get(key).is_none());
                        }
                        assert!(!f.path(dir).join("tests.toml").exists());
                        assert!(!f.path(dir).join("tests").exists());
                        assert_eq!(
                            fs::read_dir(f.path(dir)).unwrap().count(),
                            if template { 2 } else { 1 }
                        );
                        if template {
                            assert_eq!(
                                fs::read(f.path(dir).join("main.py")).unwrap(),
                                b"print('starter')\n"
                            );
                        }
                    } else {
                        assert!(!f.path(dir).exists());
                        assert!(
                            String::from_utf8_lossy(&output.stderr)
                                .contains("cpf: hint: rerun with --create-on-failure")
                        );
                    }
                    let status: toml_edit::DocumentMut =
                        fs::read_to_string(f.path(".cpforge/fetch/atcoder-abc400_a/status.toml"))
                            .unwrap()
                            .parse()
                            .unwrap();
                    assert_eq!(status["outcome"].as_str(), Some("failed"));
                    assert!(status["reason"].as_str().unwrap().starts_with(class));
                    assert_eq!(
                        fs::read_dir(f.path(".cpforge/fetch/atcoder-abc400_a"))
                            .unwrap()
                            .count(),
                        1
                    );
                    assert_eq!(
                        fs::read_dir(f.path(".cpforge/downloads")).unwrap().count(),
                        0
                    );
                    if class == "offline_miss" {
                        assert!(!f.path("permit").exists());
                    }
                }
            }
        }
    }
}

/// SG-81: terminal forcing only affects detection; JSON still suppresses the prompt.
#[test]
fn prompt_answers_eof_and_json_suppression() {
    for (answer, approve) in [
        ("y\n", true),
        ("YES\n", true),
        (" yes \n", true),
        ("n\n", false),
        ("\n", false),
        ("yess\n", false),
        ("", false),
    ] {
        let f = Fixture::new();
        f.replay(&[exchange(URL, 404, "")]);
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
        let stderr = String::from_utf8_lossy(&out.stderr);
        let warning = stderr
            .find("the site reported this problem as nonexistent (not_found)")
            .unwrap();
        let prompt = stderr
            .find("Fetch failed (not_found). Create atcoder:abc400_a without samples? [y/N] ")
            .unwrap();
        assert!(warning < prompt);
        assert_eq!(f.path(FLAT).exists(), approve);
    }
    let f = Fixture::new();
    let child = f
        .command(&["fetch", URL, "--offline", "--json"])
        .env("CPF_TEST_FETCH_TERMINAL", "1")
        .spawn()
        .unwrap();
    let out = f.finish(child, 12);
    assert!(!String::from_utf8_lossy(&out.stderr).contains("[y/N]"));
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["problems"][0]["placeholder"],
        "not_requested"
    );
}

/// SG-82, R-U11: existing problems and preflight refusals are never eligible.
#[test]
fn ineligible_and_history_conflict() {
    let f = Fixture::new();
    f.run(&["fetch", "--history", "--create-on-failure"], 2);
    assert!(!f.path(FLAT).exists());
    f.placeholder();
    let before = fs::read(f.path(FLAT).join("problem.toml")).unwrap();
    let doc = f.json(
        &["fetch", ID, "--offline", "--create-on-failure", "--json"],
        12,
    );
    assert!(doc["problems"][0]["placeholder"].is_null());
    assert_eq!(fs::read(f.path(FLAT).join("problem.toml")).unwrap(), before);
    let f = Fixture::new();
    f.write(
        &format!("{FLAT}/problem.toml"),
        "schema=1\n[problem]\nid='local:atcoder-abc400_a'\n",
    );
    let doc = f.json(
        &["fetch", URL, "--offline", "--create-on-failure", "--json"],
        8,
    );
    assert!(doc["problems"][0]["placeholder"].is_null());
    let f = Fixture::new();
    f.run(
        &[
            "fetch",
            "https://unknown.invalid/task/1",
            "--create-on-failure",
            "--json",
        ],
        12,
    );
    assert!(!f.path("problems").exists());
}

/// SG-84/85: first fetch appends samples and preserves custom data and reservations.
#[test]
fn test_add_then_first_fetch_keeps_user_bytes_and_registers_samples() {
    let f = Fixture::new();
    f.placeholder();
    f.write("input", b"my input\r\n");
    f.write("answer", b"my answer\r\n");
    f.run(
        &[
            "--problem",
            ID,
            "test",
            "add",
            "--input",
            "input",
            "--answer",
            "answer",
        ],
        0,
    );
    let catalog_path = f.path(FLAT).join("tests.toml");
    let catalog: toml_edit::DocumentMut =
        fs::read_to_string(&catalog_path).unwrap().parse().unwrap();
    let custom = catalog["test"]
        .as_array_of_tables()
        .unwrap()
        .get(0)
        .unwrap()
        .clone();
    f.write(&format!("{FLAT}/tests/sample-1.in"), b"reserved\r\n");
    f.replay(&[exchange(URL, 200, &sample_page(3))]);
    let child = f
        .command(&["fetch", ".", "--json"])
        .current_dir(f.path(FLAT))
        .spawn()
        .unwrap();
    let output = f.finish(child, 0);
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["problems"][0]["outcome"], "committed");
    let catalog: toml_edit::DocumentMut =
        fs::read_to_string(&catalog_path).unwrap().parse().unwrap();
    let entries = catalog["test"].as_array_of_tables().unwrap();
    assert_eq!(entries.get(0).unwrap().to_string(), custom.to_string());
    assert_eq!(entries.get(1).unwrap()["id"].as_str(), Some("sample-1.r2"));
    assert_eq!(
        fs::read(f.path(FLAT).join(custom["input"].as_str().unwrap())).unwrap(),
        b"my input\r\n"
    );
    assert_eq!(
        fs::read(f.path(FLAT).join(custom["answer"].as_str().unwrap())).unwrap(),
        b"my answer\r\n"
    );
    assert_eq!(
        fs::read(f.path(FLAT).join("tests/sample-1.in")).unwrap(),
        b"reserved\r\n"
    );
    assert!(catalog.get("fetch").is_some());
    let status = f.json(&["status", ID, "--json"], 0);
    assert_eq!(status["problems"][0]["fetch"]["state"], "fetched");
    #[cfg(unix)]
    run_all_tests(&f, 4);
}

/// SG-86: readers derive the state without changing committed files; fsck accepts placeholders.
#[test]
fn status_listing_and_fsck_accept_placeholder() {
    let f = Fixture::new();
    f.placeholder();
    let metadata = fs::read(f.path(FLAT).join("problem.toml")).unwrap();
    for (catalog, state) in [
        (None, "not_fetched"),
        (Some("schema=1\n"), "not_fetched"),
        (Some("schema=["), "unknown"),
    ] {
        if let Some(catalog) = catalog {
            f.write(&format!("{FLAT}/tests.toml"), catalog);
        }
        let doc = f.json(&["status", ID, "--json"], 0);
        assert_eq!(doc["schema"], 3);
        assert_eq!(doc["query"], Value::Null);
        assert_eq!(doc["problems"][0]["fetch"]["state"], state);
        let doc = f.json(&["ls", "--json"], 0);
        assert_eq!(doc["schema"], 3);
        assert_eq!(doc["query"], Value::Null);
        assert_eq!(doc["problems"][0]["fetch"], state);
        if state == "not_fetched" {
            let out = f.run(&["status", ID], 0);
            assert!(
                String::from_utf8_lossy(&out.stdout)
                    .contains("fetch: not fetched yet (placeholder)")
            );
            let out = f.run(&["ls"], 0);
            assert!(String::from_utf8_lossy(&out.stdout).contains("(not fetched)"));
            let out = f.run(&["fsck"], 0);
            assert!(!String::from_utf8_lossy(&out.stdout).contains("fetch_"));
            f.run(&["fsck", "--apply"], 0);
        }
        assert_eq!(
            fs::read(f.path(FLAT).join("problem.toml")).unwrap(),
            metadata
        );
    }
}

fn listing(labels: &[&str]) -> String {
    let mut html = "<a class='contest-title'>Contest</a><div class='table-responsive'><table><thead><tr><th>Task</th></tr></thead><tbody>".to_owned();
    for label in labels {
        html.push_str(&format!(
            "<tr><td><a href='/contests/abc400/tasks/abc400_{}'>{label}</a></td></tr>",
            label.to_ascii_lowercase()
        ));
    }
    html.push_str("</tbody></table></div>");
    html
}
const CONTEST: &str = "https://atcoder.jp/contests/abc400/tasks";

/// SG-87/88, SI-28.05: approval happens after members and before disk-based membership.
#[test]
fn mixed_contest_placeholders_and_refetch_preserve_membership() {
    let f = Fixture::new();
    let urls: Vec<_> = ["a", "b", "c", "d"]
        .iter()
        .map(|l| URL.replace("abc400_a", &format!("abc400_{l}")))
        .collect();
    f.replay(&[
        exchange(CONTEST, 200, &listing(&["A", "B", "C", "D"])),
        exchange(&urls[0], 200, &page()),
        exchange(&urls[1], 403, ""),
        exchange(&urls[2], 200, &page()),
        exchange(&urls[3], 404, ""),
    ]);
    let doc = f.json(&["fetch", CONTEST, "--create-on-failure", "--json"], 9);
    assert_eq!(doc["network"]["wire_requests"], 5);
    assert_eq!(doc["problems"][0]["outcome"], "committed");
    assert_eq!(doc["problems"][1]["placeholder"], "created");
    assert_eq!(doc["problems"][2]["outcome"], "committed");
    assert_eq!(doc["problems"][3]["placeholder"], "created");
    let membership = f.path("contests/atcoder-abc400/contest.toml");
    let before = fs::read(&membership).unwrap();
    let record: toml_edit::DocumentMut = std::str::from_utf8(&before).unwrap().parse().unwrap();
    let labels: Vec<_> = record["problem"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .map(|p| p["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["A", "B", "C", "D"]);
    fs::remove_dir_all(f.path(".cpforge/cache/http")).unwrap();
    let mut replay = vec![exchange(CONTEST, 200, &listing(&["A", "B", "C", "D"]))];
    replay.extend(urls.iter().map(|url| exchange(url, 200, &page())));
    f.replay(&replay);
    let doc = f.json(&["fetch", "contest:atcoder-abc400", "--json"], 0);
    assert_eq!(doc["problems"][1]["outcome"], "committed");
    assert_eq!(doc["problems"][3]["outcome"], "committed");
    assert_eq!(fs::read(&membership).unwrap(), before);
}

/// SG-87: --only bounds creation; a failed listing has no eligible member.
#[test]
fn contest_only_failed_listing_section_and_local_membership() {
    let f = Fixture::new();
    let b = URL.replace("abc400_a", "abc400_b");
    f.replay(&[
        exchange(CONTEST, 200, &listing(&["A", "B", "C"])),
        exchange(&b, 404, ""),
    ]);
    let doc = f.json(
        &[
            "fetch",
            CONTEST,
            "--only",
            "B",
            "--create-on-failure",
            "--json",
        ],
        9,
    );
    assert_eq!(doc["problems"].as_array().unwrap().len(), 1);
    assert!(!f.path(FLAT).exists());
    let record: toml_edit::DocumentMut =
        fs::read_to_string(f.path("contests/atcoder-abc400/contest.toml"))
            .unwrap()
            .parse()
            .unwrap();
    assert_eq!(record["problem"].as_array_of_tables().unwrap().len(), 1);
    assert_eq!(
        record["problem"]
            .as_array_of_tables()
            .unwrap()
            .get(0)
            .unwrap()["label"]
            .as_str(),
        Some("B")
    );
    let f = Fixture::new();
    f.replay(&[exchange(CONTEST, 404, "")]);
    let doc = f.json(&["fetch", CONTEST, "--create-on-failure", "--json"], 12);
    assert_eq!(doc["document"], "error");
    assert!(!f.path("problems").exists());
    let f = Fixture::new();
    let url = "https://cses.fi/problemset/task/1";
    let list = "<div class='content'><h2>Section</h2><ul class='task-list'><li><a href='/problemset/task/1'>One</a></li><li><a href='/problemset/task/2'>Two</a></li></ul></div>";
    f.replay(&[
        exchange("https://cses.fi/problemset/", 200, list),
        exchange(url, 404, ""),
        exchange("https://cses.fi/problemset/task/2", 404, ""),
    ]);
    let doc = f.json(
        &[
            "fetch",
            url,
            "--all-in-section",
            "--create-on-failure",
            "--json",
        ],
        9,
    );
    assert_eq!(doc["selection"]["kind"], "problem_set");
    assert!(
        doc["problems"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["placeholder"] == "created")
    );
    assert!(!f.path("contests").exists());
    let f = Fixture::new();
    f.write("contests/atcoder-abc400/contest.toml", "schema=1\n");
    f.replay(&[
        exchange(CONTEST, 200, &listing(&["A", "B"])),
        exchange(URL, 404, ""),
        exchange(&b, 404, ""),
    ]);
    let doc = f.json(&["fetch", CONTEST, "--create-on-failure", "--json"], 9);
    assert!(
        doc["problems"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["placeholder"] == "created")
    );
    assert_eq!(
        fs::read(f.path("contests/atcoder-abc400/contest.toml")).unwrap(),
        b"schema=1\n"
    );
}

/// SI-28.03/.04: request-context URLs and identity queries survive creation.
#[test]
fn placeholder_keeps_resolved_url_context_and_query() {
    for (url, site) in [
        (
            "https://acm.timus.ru/problem.aspx?space=1&num=1000",
            "timus",
        ),
        (
            "https://usaco.org/index.php?page=viewproblem2&cpid=1444",
            "usaco",
        ),
        (
            "https://szkopul.edu.pl/problemset/problem/Yb04CMWb5dkJbro4Hhmexx_E/site/?key=statement",
            "szkopul",
        ),
        ("https://contest.ucup.ac/contest/4937/problem/28900", "ucup"),
    ] {
        let f = Fixture::new();
        let doc = f.json(
            &["fetch", url, "--offline", "--create-on-failure", "--json"],
            9,
        );
        let identity = doc["problems"][0]["identity"].as_str().unwrap();
        let dir = format!("problems/{}", identity.replacen(':', "-", 1));
        let record: toml_edit::DocumentMut = fs::read_to_string(f.path(&dir).join("problem.toml"))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(record["problem"]["url"].as_str(), Some(url));
        if site == "ucup" {
            continue;
        }
        let html = fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join(format!("tests/fixtures/sites/{site}/ordinary/body-0.html")),
        )
        .unwrap();
        let mut e = exchange(url, 200, &html);
        if site == "szkopul" {
            e["request_language"] = json!("pl");
        }
        f.replay(&[e]);
        let child = f
            .command(&["fetch", ".", "--json"])
            .current_dir(f.path(&dir))
            .spawn()
            .unwrap();
        let out = f.finish(child, 0);
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(doc["problems"][0]["identity"], identity);
        assert_eq!(doc["network"]["wire_requests"], 1);
    }
}

#[cfg(feature = "storage-test-hooks")]
fn before_placeholders(f: &Fixture) -> Child {
    let log = fs::File::create(f.path("barrier.log")).unwrap();
    let mut child = f
        .command(&["fetch", URL, "--offline", "--create-on-failure", "--json"])
        .env("CPF_STORAGE_PAUSE_AT", "fetch.before_placeholders")
        .env("CPF_STORAGE_BARRIER_DIR", &f.0.0)
        .stderr(log)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if fs::read_to_string(f.path("barrier.log"))
            .unwrap()
            .contains("CPF-PAUSED fetch.before_placeholders")
        {
            break;
        }
        assert!(
            child.try_wait().unwrap().is_none(),
            "child exited before barrier"
        );
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("placeholder barrier watchdog");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    child
}

/// SG-83: publication repeats identity/journal checks after the attempt, under a fresh lock.
#[cfg(feature = "storage-test-hooks")]
#[test]
fn races_reclassify_competing_creator_occupant_and_journal() {
    for race in ["placeholder", "fetch", "local", "journal"] {
        let f = Fixture::new();
        let child = before_placeholders(&f);
        match race {
            "placeholder" => f.placeholder(),
            "fetch" => {
                f.replay(&[exchange(URL, 200, &page())]);
                f.json(&["fetch", URL, "--json"], 0);
            }
            "local" => f.write(
                &format!("{FLAT}/problem.toml"),
                "schema=1\n[problem]\nid='local:atcoder-abc400_a'\n",
            ),
            "journal" => f.write(
                ".cpforge/fetch/atcoder-abc400_a/journal.toml",
                "schema=99\n",
            ),
            _ => unreachable!(),
        }
        let before = fs::read(f.path(FLAT).join("problem.toml")).ok();
        f.write("fetch.before_placeholders.release", b"release");
        let out = f.finish(
            child,
            if matches!(race, "placeholder" | "fetch") {
                12
            } else {
                8
            },
        );
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
        let result = &doc["problems"][0];
        assert_eq!(
            result["placeholder"],
            if matches!(race, "placeholder" | "fetch") {
                "existing"
            } else {
                "failed"
            }
        );
        if race == "journal" {
            assert!(result["findings"].as_array().unwrap().iter().any(|f|f["kind"]=="placeholder_failed"&&f["detail"]=="fetch_incomplete"));
        }
        assert_eq!(fs::read(f.path(FLAT).join("problem.toml")).ok(), before);
    }
}

/// SG-81: a signal during a blocking stdin read must end the command.
#[cfg(unix)]
#[test]
fn sigint_while_prompt_waits_does_not_create_a_problem() {
    use std::os::unix::process::ExitStatusExt;
    let f = Fixture::new();
    let mut child = f
        .command(&["fetch", URL, "--offline"])
        .env("CPF_TEST_FETCH_TERMINAL", "1")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut byte = [0];
        let mut ready = false;
        while stderr.read(&mut byte).unwrap() != 0 {
            bytes.push(byte[0]);
            if !ready && bytes.ends_with(b"[y/N] ") {
                let _ = send.send(());
                ready = true;
            }
        }
        bytes
    });
    if receive.recv_timeout(Duration::from_secs(15)).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("prompt watchdog");
    }
    // SAFETY: target is this test's still-running child, stopped at the prompt.
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    let out = finish(child);
    let stderr = reader.join().unwrap();
    assert_eq!(
        out.status.signal(),
        Some(libc::SIGINT),
        "{}",
        String::from_utf8_lossy(&stderr)
    );
    assert!(!f.path(FLAT).exists());
    assert!(!f.path("contests").exists());
}

#[cfg(feature = "storage-test-hooks")]
fn crash(f: &Fixture, point: &str) -> Output {
    crash_command(
        f.command(&["fetch", URL, "--offline", "--create-on-failure", "--json"]),
        point,
    )
}
#[cfg(feature = "storage-test-hooks")]
fn crash_command(mut command: Command, point: &str) -> Output {
    command.env("CPF_STORAGE_CRASH_AT", point);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: the child hook only disables core dumps and takes no locks.
        unsafe {
            command.pre_exec(|| {
                let limit = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                if libc::setrlimit(libc::RLIMIT_CORE, &limit) == 0 {
                    Ok(())
                } else {
                    Err(std::io::Error::last_os_error())
                }
            });
        }
    }
    #[cfg(windows)]
    {
        static ERROR_MODE: std::sync::Once = std::sync::Once::new();
        ERROR_MODE.call_once(|| {
            // SAFETY: test children inherit this mode, suppressing abort dialogs.
            unsafe {
                windows_sys::Win32::System::Diagnostics::Debug::SetErrorMode(
                    windows_sys::Win32::System::Diagnostics::Debug::SEM_NOGPFAULTERRORBOX,
                );
            }
        });
    }
    let output = finish(command.spawn().unwrap());
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains(&format!("CPF-CRASH-AT {point}")));
    output
}

/// SG-89: each publication boundary leaves either no directory or a complete placeholder.
#[cfg(feature = "storage-test-hooks")]
#[test]
fn placeholder_publication_crash_boundaries_and_staging_recovery() {
    for point in [
        "fetch.placeholder_staged",
        "dir_noclobber.renamed",
        "fetch.placeholder_published",
    ] {
        let f = Fixture::new();
        crash(&f, point);
        let published = point != "fetch.placeholder_staged";
        assert_eq!(f.path(FLAT).exists(), published);
        if published {
            let record: toml_edit::DocumentMut =
                fs::read_to_string(f.path(FLAT).join("problem.toml"))
                    .unwrap()
                    .parse()
                    .unwrap();
            assert_eq!(record["problem"]["id"].as_str(), Some(ID));
            assert_eq!(record["problem"]["url"].as_str(), Some(URL));
            assert_eq!(fs::read_dir(f.path(FLAT)).unwrap().count(), 1);
        }
        f.run(&["fsck", "--apply"], 0);
        assert_eq!(fs::read_dir(f.path(".cpforge/staging")).unwrap().count(), 0);
        assert_eq!(
            fs::read_dir(f.path(".cpforge/fetch/atcoder-abc400_a"))
                .unwrap()
                .count(),
            1
        );
        f.json(
            &["fetch", URL, "--offline", "--create-on-failure", "--json"],
            if published { 12 } else { 9 },
        );
        assert!(f.path(FLAT).exists());
    }
}

fn sample_page(count: usize) -> String {
    let mut html="<span class='h2'>A - New</span><p>Time Limit: 2 sec / Memory Limit: 1024 MB</p><div id='task-statement'><span class='lang-en'>".to_owned();
    for k in 1..=count {
        html.push_str(&format!("<section><h3>Sample Input {k}</h3><pre>input {k}</pre></section><section><h3>Sample Output {k}</h3><pre>answer {k}</pre></section>"));
    }
    html.push_str("</span></div>");
    html
}

/// SG-84: both catalog bases, zero/three pairs, preserved user fields and catalog order.
#[test]
fn first_fetch_commits_even_without_samples_and_preserves_user_fields() {
    for user_tests in [false, true] {
        for samples in [0, 3] {
            let f = Fixture::new();
            f.placeholder();
            let path = f.path(FLAT).join("problem.toml");
            let mut metadata: toml_edit::DocumentMut =
                fs::read_to_string(&path).unwrap().parse().unwrap();
            metadata["problem"]["tags"] = toml_edit::value(toml_edit::Array::from_iter(["mine"]));
            metadata["problem"]["status"] = toml_edit::value("in-progress");
            metadata["config"]["deadline_s"] = toml_edit::value(7);
            fs::write(&path, metadata.to_string()).unwrap();
            if user_tests {
                f.write("input", b"my input\r\n");
                for _ in 0..2 {
                    f.run(&["--problem", ID, "test", "add", "--input", "input"], 0);
                }
            }
            let catalog = f.path(FLAT).join("tests.toml");
            let before = fs::read_to_string(&catalog)
                .ok()
                .map(|s| s.parse::<toml_edit::DocumentMut>().unwrap());
            f.replay(&[exchange(URL, 200, &sample_page(samples))]);
            let child = f
                .command(&["fetch", ".", "--json"])
                .current_dir(f.path(FLAT))
                .spawn()
                .unwrap();
            let out = f.finish(child, 0);
            let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(doc["problems"][0]["outcome"], "committed");
            let after: toml_edit::DocumentMut =
                fs::read_to_string(&catalog).unwrap().parse().unwrap();
            assert_eq!(
                after["fetch"]["upstream_samples"].as_integer(),
                Some(samples as i64)
            );
            let entries = after
                .get("test")
                .and_then(toml_edit::Item::as_array_of_tables);
            assert_eq!(
                entries.map_or(0, |entries| entries.len()),
                samples + if user_tests { 2 } else { 0 }
            );
            if let Some(before) = before {
                for (i, entry) in before["test"]
                    .as_array_of_tables()
                    .unwrap()
                    .iter()
                    .enumerate()
                {
                    assert_eq!(
                        entries.unwrap().get(i).unwrap().to_string(),
                        entry.to_string()
                    );
                    assert_eq!(
                        fs::read(f.path(FLAT).join(entry["input"].as_str().unwrap())).unwrap(),
                        b"my input\r\n"
                    );
                }
            }
            let after: toml_edit::DocumentMut = fs::read_to_string(&path).unwrap().parse().unwrap();
            assert_eq!(
                after["config"].to_string().trim(),
                metadata["config"].to_string().trim()
            );
            for key in ["tags", "status", "created_at"] {
                assert_eq!(
                    after["problem"][key].to_string().trim(),
                    metadata["problem"][key].to_string().trim()
                );
            }
            assert_eq!(after["problem"]["title"].as_str(), Some("New"));
            let doc = f.json(&["status", ID, "--json"], 0);
            assert_eq!(doc["problems"][0]["fetch"]["state"], "fetched");
        }
    }
}

/// SG-90: restore and layout use the same remote identity and derived catalog state.
#[test]
fn placeholder_archive_restore_and_layout_migration() {
    let f = Fixture::new();
    f.placeholder();
    f.write("cpforge.toml", "schema=1\ndefault_language='cpp'\n");
    f.write(&format!("{FLAT}/main.cpp"), "int main() {}\n");
    f.write("input", b"custom bytes\r\n");
    f.run(&["--problem", ID, "test", "add", "--input", "input"], 0);
    let catalog = fs::read(f.path(FLAT).join("tests.toml")).unwrap();
    let archive = Directory::new();
    let child = f
        .command(&["archive", ID, "--apply", "--cleanup", "keep", "--json"])
        .arg("--to")
        .arg(&archive.0)
        .spawn()
        .unwrap();
    let out = f.finish(child, 0);
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    let snapshot = doc["problems"][0]["snapshot"]["path"]
        .as_str()
        .unwrap()
        .split('/')
        .fold(archive.0.clone(), |p, c| p.join(c));
    fs::remove_dir_all(f.path(FLAT)).unwrap();
    fs::remove_dir_all(f.path(".cpforge/fetch/atcoder-abc400_a")).unwrap();
    f.json(&["restore", snapshot.to_str().unwrap(), "--json"], 0);
    assert_eq!(fs::read(f.path(FLAT).join("tests.toml")).unwrap(), catalog);
    assert_eq!(
        f.json(&["status", ID, "--json"], 0)["problems"][0]["fetch"]["state"],
        "not_fetched"
    );
    f.json(
        &[
            "restore",
            snapshot.to_str().unwrap(),
            "--into",
            "copy",
            "--json",
        ],
        0,
    );
    assert!(f.json(&["status", "local:copy", "--json"], 0)["problems"][0]["fetch"].is_null());
    assert_eq!(
        fs::read(f.path("problems/copy/tests.toml")).unwrap(),
        catalog
    );
    f.run(&["layout", "site", "--apply"], 0);
    assert!(!f.path(FLAT).exists());
    let dir = "problems/atcoder/abc400_a";
    assert_eq!(fs::read(f.path(dir).join("tests.toml")).unwrap(), catalog);
    assert_eq!(
        f.json(&["ls", "--json"], 0)["problems"][0]["fetch"],
        "not_fetched"
    );
    f.replay(&[exchange(URL, 200, &page())]);
    let child = f
        .command(&["fetch", ".", "--json"])
        .current_dir(f.path(dir))
        .spawn()
        .unwrap();
    f.finish(child, 0);
    assert_eq!(
        f.json(&["status", ID, "--json"], 0)["problems"][0]["fetch"]["state"],
        "fetched"
    );
}

/// SG-89 P/PA: first-fetch transaction boundaries preserve custom records and bytes.
#[cfg(feature = "storage-test-hooks")]
#[test]
fn first_fetch_crash_cells_preserve_user_tests_and_recover() {
    for user_tests in [false, true] {
        let mut points: Vec<String> = [
            "area_created",
            "prepared",
            "downloaded",
            "revalidated",
            "journal_published",
            "files_published",
            "catalog_validated",
            "catalog_committed",
            "metadata_prepared",
            "metadata_validated",
            "metadata_committed",
            "history_published",
            "status_replaced",
            "journal_unlinked",
            "journal_removed",
            "area_renamed",
        ]
        .into_iter()
        .map(|p| format!("fetch.{p}"))
        .collect();
        for k in 1..=6 {
            points.push(format!("fetch.before_publish#{k}"));
            points.push(format!("fetch.file_published#{k}"));
        }
        if !user_tests {
            points.push("fetch.catalog_created".into());
        }
        for point in points {
            let f = Fixture::new();
            f.placeholder();
            let mut custom = None;
            if user_tests {
                f.write("input", b"custom input\r\n");
                f.write("answer", b"custom answer\r\n");
                f.run(
                    &[
                        "--problem",
                        ID,
                        "test",
                        "add",
                        "--input",
                        "input",
                        "--answer",
                        "answer",
                    ],
                    0,
                );
                let doc: toml_edit::DocumentMut =
                    fs::read_to_string(f.path(FLAT).join("tests.toml"))
                        .unwrap()
                        .parse()
                        .unwrap();
                custom = Some(
                    doc["test"]
                        .as_array_of_tables()
                        .unwrap()
                        .get(0)
                        .unwrap()
                        .clone(),
                );
            }
            let check_custom = || {
                if let Some(custom) = &custom {
                    let doc: toml_edit::DocumentMut =
                        fs::read_to_string(f.path(FLAT).join("tests.toml"))
                            .unwrap()
                            .parse()
                            .unwrap();
                    assert_eq!(
                        doc["test"]
                            .as_array_of_tables()
                            .unwrap()
                            .get(0)
                            .unwrap()
                            .to_string(),
                        custom.to_string(),
                        "{point}"
                    );
                    for (side, bytes) in [
                        ("input", b"custom input\r\n".as_slice()),
                        ("answer", b"custom answer\r\n".as_slice()),
                    ] {
                        assert_eq!(
                            fs::read(f.path(FLAT).join(custom[side].as_str().unwrap())).unwrap(),
                            bytes,
                            "{point}"
                        );
                    }
                }
            };
            f.replay(&[exchange(URL, 200, &sample_page(3))]);
            crash_command(f.command(&["fetch", URL, "--json"]), &point);
            check_custom();
            f.run(&["fsck", "--apply"], 0);
            check_custom();
            if f.path(".cpforge/cache/http").exists() {
                fs::remove_dir_all(f.path(".cpforge/cache/http")).unwrap();
            }
            f.replay(&[exchange(URL, 200, &sample_page(3))]);
            f.json(&["fetch", URL, "--json"], 0);
            check_custom();
            let doc: toml_edit::DocumentMut = fs::read_to_string(f.path(FLAT).join("tests.toml"))
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(
                doc["test"]
                    .as_array_of_tables()
                    .unwrap()
                    .iter()
                    .filter(|t| t.get("download").is_some())
                    .count(),
                3,
                "{point}"
            );
            assert_eq!(
                f.json(&["status", ID, "--json"], 0)["problems"][0]["fetch"]["state"],
                "fetched"
            );
            assert!(
                !f.path(".cpforge/fetch/atcoder-abc400_a/journal.toml")
                    .exists()
            );
        }
    }
}

/// SG-89: rerunning a selection after a partial publication completes membership.
#[cfg(feature = "storage-test-hooks")]
#[test]
fn contest_crash_between_placeholders_keeps_commits_and_completes_membership() {
    let f = Fixture::new();
    let urls: Vec<_> = ["a", "b", "c"]
        .iter()
        .map(|l| URL.replace("abc400_a", &format!("abc400_{l}")))
        .collect();
    let replay = || {
        let mut exchanges = vec![exchange(CONTEST, 200, &listing(&["A", "B", "C"]))];
        exchanges.extend(urls.iter().map(|url| exchange(url, 404, "")));
        exchanges
    };
    f.replay(&replay());
    crash_command(
        f.command(&["fetch", CONTEST, "--create-on-failure", "--json"]),
        "fetch.placeholder_published#2",
    );
    let before: Vec<_> = ["a", "b"]
        .iter()
        .map(|l| fs::read(f.path(&format!("problems/atcoder-abc400_{l}/problem.toml"))).unwrap())
        .collect();
    assert!(!f.path("problems/atcoder-abc400_c").exists());
    assert!(!f.path("contests/atcoder-abc400/contest.toml").exists());
    fs::remove_dir_all(f.path(".cpforge/cache/http")).unwrap();
    f.replay(&replay());
    let doc = f.json(&["fetch", CONTEST, "--create-on-failure", "--json"], 9);
    // P3: the first two directories now exist at step 0, so are ineligible.
    assert!(doc["problems"][0]["placeholder"].is_null());
    assert!(doc["problems"][1]["placeholder"].is_null());
    assert_eq!(doc["problems"][2]["placeholder"], "created");
    for (i, l) in ["a", "b"].iter().enumerate() {
        assert_eq!(
            fs::read(f.path(&format!("problems/atcoder-abc400_{l}/problem.toml"))).unwrap(),
            before[i]
        );
    }
    let record: toml_edit::DocumentMut =
        fs::read_to_string(f.path("contests/atcoder-abc400/contest.toml"))
            .unwrap()
            .parse()
            .unwrap();
    assert_eq!(
        record["problem"]
            .as_array_of_tables()
            .unwrap()
            .iter()
            .map(|p| p["label"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["A", "B", "C"]
    );
}

/// SG-87: members refused by the shared request budget are eligible without requests.
#[test]
fn budget_exhaustion_creates_the_remaining_contest_members() {
    let f = Fixture::new();
    let labels: Vec<_> = (1..=50).map(|i| format!("T{i}")).collect();
    let label_refs: Vec<_> = labels.iter().map(String::as_str).collect();
    let mut replay = vec![exchange(CONTEST, 200, &listing(&label_refs))];
    // Enumeration + 33 six-request members = 199 requests. The next member's
    // initial redirect consumes the last one; all subsequent requests refuse.
    for i in 1..=34 {
        let base = URL.replace("abc400_a", &format!("abc400_t{i}"));
        for hop in 0..if i == 34 { 1 } else { 6 } {
            let url = if hop == 0 {
                base.clone()
            } else {
                format!("{base}?hop={hop}")
            };
            if hop == 5 {
                replay.push(exchange(&url, 200, &sample_page(0)));
            } else {
                let mut response = exchange(&url, 302, "");
                response["headers"] = json!([["location", format!("{base}?hop={}", hop + 1)]]);
                replay.push(response);
            }
        }
    }
    assert_eq!(replay.len(), 200);
    f.replay(&replay);
    let doc = f.json(&["fetch", CONTEST, "--create-on-failure", "--json"], 9);
    assert_eq!(doc["network"]["wire_requests"], 200);
    let problems = doc["problems"].as_array().unwrap();
    assert_eq!(problems.len(), 50);
    assert!(problems[..33].iter().all(|p| p["outcome"] == "committed"));
    assert!(
        problems[33..]
            .iter()
            .all(|p| p["failure"]["class"] == "network"
                && p["failure"]["reason"] == "budget"
                && p["placeholder"] == "created")
    );
    let record: toml_edit::DocumentMut =
        fs::read_to_string(f.path("contests/atcoder-abc400/contest.toml"))
            .unwrap()
            .parse()
            .unwrap();
    assert_eq!(record["problem"].as_array_of_tables().unwrap().len(), 50);
}

/// SI-28.03: a later context URL fills the same Universal Cup placeholder.
#[test]
fn universal_cup_first_fetch_updates_context_url_without_changing_identity() {
    let f = Fixture::new();
    let first = "https://contest.ucup.ac/contest/4937/problem/28900";
    let next = "https://contest.ucup.ac/contest/6000/problem/28900";
    f.json(
        &["fetch", first, "--offline", "--create-on-failure", "--json"],
        9,
    );
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sites/ucup/ordinary");
    let html = fs::read_to_string(base.join("body-0.bin"))
        .unwrap()
        .replace("4937", "6000");
    f.replay(&[
        exchange(next,200,&html),
        json!({"url":"https://contest.ucup.ac/download.php?type=problem&id=28900&contest_id=6000","conditional":false,"status":200,"headers":[],"body_bytes":fs::read(base.join("body-1.bin")).unwrap()})
    ]);
    let doc = f.json(&["fetch", next, "--json"], 0);
    assert_eq!(doc["problems"][0]["identity"], "ucup:28900");
    assert_eq!(doc["problems"][0]["outcome"], "committed");
    assert_eq!(doc["network"]["wire_requests"], 2);
    let record: toml_edit::DocumentMut =
        fs::read_to_string(f.path("problems/ucup-28900/problem.toml"))
            .unwrap()
            .parse()
            .unwrap();
    assert_eq!(record["problem"]["url"].as_str(), Some(next));
    assert_eq!(fs::read_dir(f.path("problems")).unwrap().count(), 1);
}

/// SG-85: registered user ids and unregistered answer files reserve revision stems.
#[test]
fn registered_user_samples_are_kept_even_when_the_upstream_bytes_are_equal() {
    let f = Fixture::new();
    f.placeholder();
    f.write(&format!("{FLAT}/tests/sample-1.in"), b"input 1\n");
    f.write(&format!("{FLAT}/tests/sample-1.ans"), b"answer 1\n");
    let child = f
        .command(&[
            "test",
            "register",
            "tests/sample-1.in",
            "--answer",
            "tests/sample-1.ans",
        ])
        .current_dir(f.path(FLAT))
        .spawn()
        .unwrap();
    f.finish(child, 0);
    let catalog = f.path(FLAT).join("tests.toml");
    let before: toml_edit::DocumentMut = fs::read_to_string(&catalog).unwrap().parse().unwrap();
    let user = before["test"].as_array_of_tables().unwrap().get(0).unwrap();
    f.write(&format!("{FLAT}/tests/sample-2.ans"), b"user stray\r\n");
    f.replay(&[exchange(URL, 200, &sample_page(3))]);
    f.json(&["fetch", ID, "--json"], 0);
    let after: toml_edit::DocumentMut = fs::read_to_string(&catalog).unwrap().parse().unwrap();
    let entries = after["test"].as_array_of_tables().unwrap();
    assert_eq!(entries.get(0).unwrap().to_string(), user.to_string());
    assert_eq!(
        entries
            .iter()
            .map(|t| t["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["sample-1", "sample-1.r2", "sample-2.r2", "sample-3"]
    );
    assert_eq!(
        fs::read(f.path(FLAT).join("tests/sample-1.in")).unwrap(),
        b"input 1\n"
    );
    assert_eq!(
        fs::read(f.path(FLAT).join("tests/sample-1.ans")).unwrap(),
        b"answer 1\n"
    );
    assert_eq!(
        fs::read(f.path(FLAT).join("tests/sample-2.ans")).unwrap(),
        b"user stray\r\n"
    );
    #[cfg(unix)]
    run_all_tests(&f, 4);
}

#[cfg(unix)]
fn run_all_tests(f: &Fixture, count: usize) {
    f.write(
        "cpforge.toml",
        "schema=1\ndefault_language='python'\n[languages.python.run]\nargv=['sh','{source}']\n",
    );
    f.write(&format!("{FLAT}/main.py"), "sed 's/input/answer/g'\n");
    let doc = f.json(&["--problem", ID, "test", "--json"], 0);
    assert_eq!(doc["tests"].as_array().unwrap().len(), count);
}
