//! C42: saved synthetic browser pages, through the real CLI and publication.
use super::*;
use sha2::{Digest, Sha256};

const SUPPORTED: &[(&str, &str)] = &[
    ("atcoder", "modern-english"),
    ("cses", "ordinary"),
    ("codeforces", "ordinary"),
    ("kattis", "ordinary"),
    ("yukicoder", "ordinary"),
    ("dmoj", "ordinary"),
    ("laptrinhonline", "ordinary"),
    ("mcpt", "empty-host-canonical"),
    ("husc", "ordinary"),
    ("timus", "ordinary"),
    ("poj", "ordinary"),
    ("hackerrank", "stdin-function"),
    ("hackerearth", "input-short-colon-inside"),
    ("algotester", "ordinary"),
    ("infoarena", "ordinary"),
    ("dotcpp", "ordinary"),
    ("koistudy", "ordinary"),
    ("ecnu", "ordinary"),
    ("aceptaelreto", "ordinary"),
    ("jutge", "ordinary"),
    ("projecteuler", "ordinary"),
    ("usaco", "ordinary"),
    ("luogu", "ordinary"),
    ("quera", "ordinary"),
    ("boj", "ordinary"),
    ("spoj", "ordinary"),
    ("tioj", "ordinary"),
    ("ntucpc", "ordinary"),
    ("nthu", "ordinary"),
    ("toph", "limit-spellings"),
    ("matcom", "no-gpp"),
    ("nzoi", "ordinary"),
    ("acmp", "ordinary"),
];
const UNSUPPORTED: &[&str] = &[
    "librarychecker",
    "aoj",
    "qoj",
    "ucup",
    "uoj",
    "szkopul",
    "loj",
    "ojuz",
    "eolymp",
    "codechef",
    "zerojudge",
    "informatics",
];

fn fixture(site: &str, name: &str) -> (toml_edit::DocumentMut, Vec<u8>) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/sites")
        .join(site)
        .join(name);
    let doc: toml_edit::DocumentMut = fs::read_to_string(dir.join("case.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let bytes = fs::read(dir.join(doc["exchange"][0]["body"].as_str().unwrap())).unwrap();
    (doc, bytes)
}
fn no_http_state(f: &Fixture) {
    for path in ["permit", "http", ".cpforge/cache/http"] {
        assert!(!f.path(path).exists(), "unexpected HTTP state: {path}");
    }
}
fn file_provenance(report: &Value, bytes: &[u8]) {
    assert_eq!(report["schema"], 4);
    assert_eq!(report["network"]["wire_requests"], 0);
    assert_eq!(report["network"]["connection_attempts"], 0);
    let p = &report["problems"][0]["provenance"];
    assert_eq!(p["source"], "file");
    assert!(p.get("status").is_none());
    assert_eq!(p["from_cache"], false);
    assert_eq!(p["url"], p["final_url"]);
    assert_eq!(p["body_sha256"], format!("{:x}", Sha256::digest(bytes)));
}

fn problem_metadata(f: &Fixture, dir: &str) -> String {
    let mut doc: toml_edit::DocumentMut =
        fs::read_to_string(f.path(&format!("{dir}/problem.toml")))
            .unwrap()
            .parse()
            .unwrap();
    // Creation clocks differ between independent invocations; all adapter
    // metadata and formatting must otherwise match byte for byte.
    doc["problem"].as_table_mut().unwrap().remove("created_at");
    doc.to_string()
}

#[test]
fn every_single_html_adapter_publishes_the_online_problem_bytes() {
    let sites: std::collections::BTreeSet<_> =
        fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sites"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_str().unwrap().to_owned())
            .collect();
    let covered: std::collections::BTreeSet<_> = SUPPORTED
        .iter()
        .map(|(site, _)| site.to_string())
        .chain(UNSUPPORTED.iter().map(|site| site.to_string()))
        .collect();
    assert_eq!(sites, covered);
    for &(site, name) in SUPPORTED {
        let (case, bytes) = fixture(site, name);
        let url = case["input"].as_str().unwrap();
        let id = case["expect"]["identity"].as_str().unwrap();
        let identity = cpforge::names::ProblemIdentity::parse(id).unwrap();
        let dir = format!("problems/{}", identity.name());
        let online = Fixture::new();
        let headers: Vec<_> = case["exchange"][0]["headers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|header| {
                let a = header.as_array().unwrap();
                json!([
                    a.get(0).unwrap().as_str().unwrap(),
                    a.get(1).unwrap().as_str().unwrap()
                ])
            })
            .collect();
        online.replay(&[json!({"url":case["exchange"][0]["url"].as_str().unwrap(),
            "conditional":false,"status":200,"headers":headers,"body_bytes":bytes})]);
        online.json(&["fetch", url, "--json"], 0);
        for offline in [false, true] {
            let saved = Fixture::new();
            saved.write("saved.html", &bytes);
            let mut args = vec!["fetch", url, "--from-html", "saved.html", "--json"];
            if offline {
                args.push("--offline");
            }
            let mut command = saved.command(&args);
            // Saved-page mode must not even initialize fixture HTTP or resolve permits.
            command
                .env("CPF_HTTP_REPLAY", saved.path("does-not-exist.json"))
                .env("CPF_CACHE_DIR", "relative-invalid-permit-base");
            let output = saved.run_command(command, &args, 0);
            assert!(String::from_utf8_lossy(&output.stderr).contains("parsed from saved page"));
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            file_provenance(&report, &bytes);
            assert_eq!(
                problem_metadata(&saved, &dir),
                problem_metadata(&online, &dir),
                "{site}"
            );
            if online.path(&format!("{dir}/tests")).exists() {
                assert_eq!(
                    tree(&saved.path(&format!("{dir}/tests"))),
                    tree(&online.path(&format!("{dir}/tests"))),
                    "{site}"
                );
            }
            let txn = report["problems"][0]["txn"].as_str().unwrap();
            let history_path = format!(".cpforge/fetch/{}/txn-{txn}.toml", identity.name());
            let history = fs::read_to_string(saved.path(&history_path)).unwrap();
            let history: toml_edit::DocumentMut = history.parse().unwrap();
            assert_eq!(history["schema"].as_integer(), Some(2));
            assert_eq!(history["provenance"]["source"].as_str(), Some("file"));
            assert!(history["provenance"].get("status").is_none());
            assert!(
                !fs::read_to_string(saved.path(&history_path))
                    .unwrap()
                    .contains("saved.html")
            );
            saved.run(&["fetch", id, "--history"], 0);
            saved.run(&["fsck"], 0);
            no_http_state(&saved);
        }
    }
}

#[test]
fn every_other_adapter_refuses_without_reading_or_writing() {
    for site in UNSUPPORTED {
        let (case, _) = fixture(site, "ordinary");
        let f = Fixture::new();
        let before = tree(&f.0.0);
        // The missing input must not override unsupported{from_html}.
        let output = f.run(
            &[
                "fetch",
                case["input"].as_str().unwrap(),
                "--from-html",
                "missing.html",
            ],
            12,
        );
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(
            message.contains("unsupported") && message.contains("from_html"),
            "{site}: {message}"
        );
        assert_eq!(tree(&f.0.0), before);
    }
    let f = Fixture::new();
    let before = tree(&f.0.0);
    let output = f.run(
        &[
            "fetch",
            "https://acm.hdu.edu.cn/showproblem.php?pid=1000",
            "--from-html",
            "missing",
        ],
        12,
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("no_parser"));
    assert_eq!(tree(&f.0.0), before);
}

#[test]
fn input_usage_errors_precede_workspace_writes() {
    for args in [
        vec!["fetch", URL, "--from-html", "missing.html"],
        vec!["fetch", URL, "--from-html", "."],
        vec![
            "fetch",
            "https://atcoder.jp/contests/abc400",
            "--from-html",
            "missing.html",
        ],
        vec!["fetch", "contest:missing", "--from-html", "missing.html"],
        vec![
            "fetch",
            "https://cses.fi/problemset/",
            "--from-html",
            "missing.html",
        ],
        vec![
            "fetch",
            "https://unknown.invalid/problem/1",
            "--from-html",
            "missing.html",
        ],
        vec!["fetch", URL, URL, "--from-html", "missing.html"],
        vec![
            "fetch",
            URL,
            "--from-html",
            "missing.html",
            "--create-on-failure",
        ],
        vec!["fetch", URL, "--from-html", "missing.html", "--only", "A"],
        vec![
            "fetch",
            URL,
            "--from-html",
            "missing.html",
            "--all-in-section",
        ],
    ] {
        let f = Fixture::new();
        let before = tree(&f.0.0);
        let output = f.run(&args, 2);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("--from-html"),
            "{output:?}"
        );
        assert_eq!(tree(&f.0.0), before);
    }
}

#[test]
fn identity_and_classification_use_the_online_rules() {
    let page = body("atcoder");
    for (head, class, reason) in [
        (format!("<link rel=canonical href='{URL}'>"), None, None),
        (
            format!("<meta property='og:url' content='{URL}'>"),
            None,
            None,
        ),
        (
            format!(
                "<link rel=canonical href='{URL}'><meta property='og:url' content='https://unknown.invalid/'>"
            ),
            None,
            None,
        ),
        (
            "<link rel=canonical href='https://atcoder.jp/contests/abc400/tasks/abc400_b'>".into(),
            Some("unrecognized"),
            Some("redirect"),
        ),
        (
            "<link rel=canonical href='https://unknown.invalid/'>".into(),
            Some("unrecognized"),
            Some("redirect"),
        ),
        (
            "<meta property='og:url' content='https://atcoder.jp/contests/abc400/tasks/abc400_b'>"
                .into(),
            Some("unrecognized"),
            Some("redirect"),
        ),
        (
            "<meta charset=windows-1251>".into(),
            Some("unsupported"),
            Some("charset"),
        ),
    ] {
        let f = Fixture::new();
        let bytes = format!("<!doctype html><html><head>{head}</head><body>{page}</body></html>");
        f.write("saved.html", &bytes);
        let report = f.json(
            &["fetch", URL, "--from-html", "saved.html", "--json"],
            if class.is_some() { 12 } else { 0 },
        );
        file_provenance(&report, bytes.as_bytes());
        if let Some(class) = class {
            assert_eq!(report["problems"][0]["failure"]["class"], class);
            assert_eq!(report["problems"][0]["failure"]["reason"], reason.unwrap());
            assert!(report["problems"][0]["placeholder"].is_null());
            assert!(!f.path(DIR).exists());
        }
        no_http_state(&f);
    }
    let f = Fixture::new();
    f.write("saved.html", "<title>Just a moment...</title>");
    let args = ["fetch", URL, "--from-html", "saved.html"];
    let mut command = f.command(&args);
    command.env("CPF_TEST_FETCH_TERMINAL", "1");
    let output = f.run_command(command, &args, 12);
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(!message.contains("Create ") && !message.contains("--create-on-failure"));
    no_http_state(&f);
    for (name, class) in [("challenge-title", "challenge"), ("login", "auth_required")] {
        let (_, bytes) = fixture("atcoder", name);
        let f = Fixture::new();
        f.write("saved.html", &bytes);
        let output = f.json(&["fetch", URL, "--from-html", "saved.html", "--json"], 12);
        assert_eq!(output["problems"][0]["failure"]["class"], class);
        assert!(output["problems"][0]["placeholder"].is_null());
        no_http_state(&f);
    }
}

#[test]
fn stdin_bom_caps_and_configured_offline() {
    for bom in [false, true] {
        let f = Fixture::new();
        f.write("user.toml", "schema=1\n[http]\noffline=true\n");
        let bytes = [
            if bom {
                b"\xef\xbb\xbf".as_slice()
            } else {
                b"".as_slice()
            },
            body("atcoder").as_bytes(),
        ]
        .concat();
        let args = ["fetch", URL, "--from-html", "-", "--json"];
        let mut command = f.command(&args);
        command.stdin(Stdio::piped());
        let mut child = command.spawn().unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        let output = f.finish_child(child, &args, 0);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        file_provenance(&report, &bytes);
        no_http_state(&f);
    }
    let f = Fixture::new();
    f.write("large.html", vec![b' '; 8 * 1024 * 1024 + 1]);
    let before = tree(&f.0.0);
    let output = f.run(&["fetch", URL, "--from-html", "large.html"], 12);
    assert!(String::from_utf8_lossy(&output.stderr).contains("too_large_decoded"));
    assert_eq!(tree(&f.0.0), before);
}

#[test]
fn refetch_revises_existing_and_placeholder_problems_and_preserves_user_tests() {
    for placeholder in [false, true] {
        let f = Fixture::new();
        if placeholder {
            f.replay(&[exchange(URL, 200, "<title>Just a moment...</title>")]);
            f.json(&["fetch", URL, "--create-on-failure", "--json"], 9);
        } else {
            f.fetch(&body("atcoder"));
        }
        f.write(&format!("{DIR}/tests/user.in"), "mine\n");
        f.run(
            &[
                "--problem",
                ID,
                "test",
                "register",
                &format!("{DIR}/tests/user.in"),
                "--id",
                "user",
                "--no-answer",
            ],
            0,
        );
        let revised = body("atcoder").replace("1 2", "4 5").replace(">3<", ">9<");
        f.write("saved.html", &revised);
        let report = f.json(&["fetch", ID, "--from-html", "saved.html", "--json"], 0);
        assert_eq!(report["problems"][0]["outcome"], "committed");
        assert_eq!(
            fs::read(f.path(&format!("{DIR}/tests/user.in"))).unwrap(),
            b"mine\n"
        );
        let catalog = fs::read_to_string(f.path(&format!("{DIR}/tests.toml"))).unwrap();
        assert!(catalog.contains("user"));
        assert!(
            tree(&f.path(&format!("{DIR}/tests")))
                .values()
                .any(|bytes| bytes.as_deref() == Some(b"4 5\n"))
        );
        if !placeholder {
            assert_eq!(
                fs::read(f.path(&format!("{DIR}/tests/sample-1.in"))).unwrap(),
                b"1 2\n"
            );
        }
        let before = tree(&f.path(DIR));
        f.write("saved.html", "<title>Just a moment...</title>");
        let args = ["fetch", ".", "--from-html", "../../saved.html", "--json"];
        let mut command = f.command(&args);
        command.current_dir(f.path(DIR));
        let output = f.run_command(command, &args, 12);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["problems"][0]["failure"]["class"], "challenge");
        assert_eq!(tree(&f.path(DIR)), before);
    }
}

#[cfg(unix)]
#[test]
fn unreadable_saved_file_is_usage_before_workspace_writes() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    f.write("saved.html", body("atcoder"));
    fs::set_permissions(f.path("saved.html"), fs::Permissions::from_mode(0o0)).unwrap();
    // Privileged test runners can still open mode-000 files.
    if fs::File::open(f.path("saved.html")).is_err() {
        let before: std::collections::BTreeSet<_> = fs::read_dir(&f.0.0)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        let output = f.run(&["fetch", URL, "--from-html", "saved.html"], 2);
        assert!(String::from_utf8_lossy(&output.stderr).contains("--from-html"));
        let after: std::collections::BTreeSet<_> = fs::read_dir(&f.0.0)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(before, after);
        no_http_state(&f);
    }
    fs::set_permissions(f.path("saved.html"), fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn mcpt_empty_host_canonical_is_absent_and_valid_mismatch_still_fails() {
    let (_, bytes) = fixture("mcpt", "empty-host-canonical");
    let page = String::from_utf8(bytes).unwrap();
    for (advertised, fails) in [
        ("https:///problem/sum1", false),
        ("https://mcpt.ca/problem/sum1", false),
        ("https://mcpt.ca/problem/other", true),
    ] {
        let f = Fixture::new();
        let bytes = page.replace("https:///problem/sum1", advertised);
        f.write("saved.html", &bytes);
        let report = f.json(
            &[
                "fetch",
                "https://mcpt.ca/problem/sum1",
                "--from-html",
                "saved.html",
                "--json",
            ],
            if fails { 12 } else { 0 },
        );
        file_provenance(&report, bytes.as_bytes());
        if fails {
            assert_eq!(report["problems"][0]["failure"]["class"], "unrecognized");
            assert_eq!(report["problems"][0]["failure"]["reason"], "redirect");
            assert!(!f.path("problems/mcpt-sum1").exists());
        } else {
            assert_eq!(report["problems"][0]["outcome"], "committed");
            assert_eq!(
                fs::read(f.path("problems/mcpt-sum1/tests/sample-1.ans")).unwrap(),
                b"13\n"
            );
        }
        no_http_state(&f);
    }
}
