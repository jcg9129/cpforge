//! Judging gates, refusal precedence and CLI report delivery.

use cpforge::report::wire;
use serde_json::Value;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Fixture(PathBuf);

#[cfg(windows)]
#[test]
fn interactor_test_validates_configuration_before_the_platform_refusal() {
    for (declaration, code) in [
        (
            "good = [{ sources = ['missing.py'], language = 'python' }]",
            10,
        ),
        ("good = []\nbad = []", 7),
        ("good = 'invalid'", 7),
    ] {
        let f = Fixture::new();
        f.write("problems/A/problem.toml", &format!("schema = 1\n[problem]\nid = 'local:A'\nkind = 'interactive'\n[check]\nkind = 'interactive'\n[check.interactive]\nchecking = 'interactor'\ninteractor = {{ program = 'missing-interactor', profile = 'testlib' }}\n[check.interactor_test]\n{declaration}\n"));
        let sequence = fs::read(f.path(".cpforge/job-seq")).unwrap();
        let output = f.run(&["--problem", "A", "interactor-test"]);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert_eq!(fs::read(f.path(".cpforge/job-seq")).unwrap(), sequence);
        assert!(!f.path(".cpforge/runs").exists());
    }
}

impl Fixture {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "cli-checkers-{}",
                cpforge::build::BuildId::generate().unwrap()
            ));
        fs::create_dir_all(&root).unwrap();
        let fixture = Self(cpforge::storage::paths::plain(
            &fs::canonicalize(root).unwrap(),
        ));
        // These command plans need no executable probing before the refusal.
        fixture.write(
            "cpforge.toml",
            "schema = 1\n\
             [commands.building]\nneeds_build = true\nargv = ['sh', '-c', 'printf ok']\n\
             [commands.testing]\nfor_each_test = true\nargv = ['unused']\n\
             [commands.independent]\nargv = ['sh', '-c', 'printf ok']\n\
             [commands.problem]\nargv = ['sh', '-c', 'printf ok', '{problem_id}']\n",
        );
        fixture.write("user/cpforge/config.toml", "schema = 1\n");
        fixture.write(
            ".cpforge/job-seq",
            "schema = 1\nepoch = '0123456789abcdef0123456789abcdef'\nnext = '0'\n",
        );
        fixture.problem("");
        fixture.write("problems/A/main.py", "# build-free target\n");
        fixture.write("problems/A/tests.toml", "schema = 1\n[[test]]\nid = 'a'\ninput = 'tests/a.in'\nanswer = 'tests/a.ans'\norigin = 'custom'\nenabled = true\n");
        fixture.write("problems/A/tests/a.in", "input\n");
        fixture.write("problems/A/tests/a.ans", "ok\n");
        fixture
    }

    fn path(&self, relative: &str) -> PathBuf {
        relative
            .split('/')
            .fold(self.0.clone(), |path, part| path.join(part))
    }

    fn write(&self, relative: &str, text: &str) {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn problem(&self, declarations: &str) {
        self.write(
            "problems/A/problem.toml",
            &format!(
                "schema = 1\n{declarations}[problem]\nid = 'local:A'\n\
                 [config]\nlanguage = 'python'\n\
                 [config.run]\nargv = ['sh', '-c', 'printf ok']\n"
            ),
        );
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with_env(args, &[])
    }

    fn command(&self, args: &[&str], settings: &[(&str, &str)]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&self.0)
            .env("HOME", self.path("user"))
            .env("USERPROFILE", self.path("user"))
            .env("XDG_CONFIG_HOME", self.path("user"))
            .env("APPDATA", self.path("user"))
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .env_remove("CPF_HOOK_DEPTH")
            .env_remove("CPF_STORAGE_JUDGE_FAULT")
            .env_remove("CPF_STORAGE_BARRIER_DIR")
            .env_remove("CPF_STORAGE_SIGNAL_READY")
            .stdin(Stdio::null())
            .args(args);
        command.envs(settings.iter().copied());
        command
    }

    fn run_with_env(&self, args: &[&str], settings: &[(&str, &str)]) -> Output {
        self.command(args, settings).output().unwrap()
    }

    fn test_report(&self, status: i32, settings: &[(&str, &str)]) -> Option<(PathBuf, Value)> {
        let sequence = fs::read(self.path(".cpforge/job-seq")).unwrap();
        let output = self.run_with_env(&["--problem", "A", "test", "--json"], settings);
        let doc = document(&output);
        if cfg!(windows) {
            assert_eq!(output.status.code(), Some(10), "{output:?}");
            assert_eq!(doc["refusal"]["class"], "infrastructure");
            self.no_admission(&sequence);
            return None;
        }
        assert_eq!(output.status.code(), Some(status), "{output:?}");
        assert_eq!(doc["outcome"], "finished");
        assert_eq!(doc["result"]["pre_delivery_exit"]["code"], status);
        Some((self.path(doc["job"]["dir"].as_str().unwrap()), doc))
    }

    fn no_admission(&self, sequence: &[u8]) {
        assert_eq!(fs::read(self.path(".cpforge/job-seq")).unwrap(), sequence);
        assert!(!self.path(".cpforge/runs").exists());
    }

    fn inspectable(&self) {
        for args in [
            vec!["--problem", "A", "config", "show", "--json"],
            vec!["--problem", "A", "config", "check"],
        ] {
            let output = self.run(&args);
            assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        }
        let output = self.run(&["--problem", "A", "config", "show", "--origin"]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("check.kind"), "{text}");
        assert!(text.contains("problem.toml"), "{text}");
    }

    fn refuses(&self, key: &str) {
        let sequence = fs::read(self.path(".cpforge/job-seq")).unwrap();
        let original = fs::read(self.path("problems/A/problem.toml")).unwrap();
        for args in [
            vec!["--problem", "A", "build", "--json"],
            vec!["--problem", "A", "test", "--json"],
            vec!["--problem", "A", "run"],
            vec!["--problem", "A", "cmd", "building", "--json"],
            vec!["--problem", "A", "cmd", "testing", "--json"],
        ] {
            let output = self.run(&args);
            // Report §5.2: config (7) precedes platform infrastructure (10),
            // including on Windows, before any tools or test data are read.
            assert_eq!(output.status.code(), Some(7), "{args:?}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("unsupported in this version"), "{stderr}");
            assert!(stderr.contains(key), "{stderr}");
            assert!(!stderr.contains("unsupported platform"), "{stderr}");
            if args.last() == Some(&"--json") {
                let doc = document(&output);
                assert_eq!(doc["command"], args[2]);
                assert_eq!(doc["outcome"], "refused");
                assert_eq!(doc["problem"]["identity"], "local:A");
                assert_eq!(doc["refusal"]["class"], "config");
                assert_eq!(doc["refusal"]["error"]["kind"], "config");
                assert!(
                    doc["refusal"]["error"]["message"]
                        .as_str()
                        .unwrap()
                        .contains(key)
                );
                assert!(doc["refusal"]["diagnostics"].is_array());
                assert_eq!(doc["result"]["verdict"], "refused");
                assert_eq!(doc["result"]["primary_verdict"], "refused");
                assert_eq!(doc["result"]["pre_delivery_exit"]["code"], 7);
                assert!(doc["result"]["pre_delivery_exit"]["reraise"].is_null());
                assert_eq!(doc["persistence"]["report"]["kind"], "not_attempted");
                assert_eq!(doc["persistence"]["report"]["reason"], "refusal");
                for member in ["job", "target", "capture", "build", "fingerprints", "fact"] {
                    assert!(doc[member].is_null(), "{member}: {doc}");
                }
                for member in ["executions", "tests", "aggregates", "hooks"] {
                    assert_eq!(doc[member], serde_json::json!([]), "{member}: {doc}");
                }
            } else {
                assert!(output.stdout.is_empty(), "{output:?}");
            }
            self.no_admission(&sequence);
            assert!(!self.path(".cpforge/lock").exists());
            assert_eq!(
                fs::read(self.path("problems/A/problem.toml")).unwrap(),
                original
            );
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn document(output: &Output) -> Value {
    assert_eq!(output.stdout.last(), Some(&b'\n'), "{output:?}");
    assert_eq!(output.stdout.iter().filter(|b| **b == b'\n').count(), 1);
    assert_eq!(wire::read::report_schema_prefix(&output.stdout).unwrap(), 3);
    let doc = wire::read::read_json(&output.stdout).unwrap();
    assert_eq!(doc["schema"], 3);
    assert_eq!(doc["document"], "job_report");
    doc
}

#[test]
fn batch_checker_is_inspectable_and_other_problem_kinds_refuse() {
    let fixture = Fixture::new();
    fixture.problem(
        "[check]\nkind = 'checker'\nchecker = { program = 'checker', profile = 'testlib' }\n",
    );
    fixture.inspectable();
    for kind in [
        "checker",
        "multi-file",
        "answer",
        "unknown",
        "output-only",
        "multi-case",
    ] {
        fixture.write("problems/A/problem.toml", &format!(
            "schema = 1\n[problem]\nid = 'local:A'\nkind = '{kind}'\n[config]\nlanguage = 'python'\n"
        ));
        // R-U09/R-U10: even literal unsupported kinds remain inspectable.
        let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
        let output = fixture.run(&["--problem", "A", "config", "show"]);
        assert_eq!(output.status.code(), Some(0), "{kind}: {output:?}");
        fixture.no_admission(&sequence);
        fixture.refuses("problem kind");
    }
}

#[test]
fn interactive_targets_allow_build_raw_run_and_building_commands() {
    for declaration in [
        "",
        "[check]\nkind = 'interactive'\n[check.interactive]\nchecking = 'interactor'\ninteractor = { program = 'missing-interactor', profile = 'testlib' }\n",
    ] {
        for record_kind in [false, true] {
            if declaration.is_empty() && !record_kind {
                continue;
            }
            let fixture = Fixture::new();
            fixture.problem(declaration);
            if record_kind {
                let problem = fs::read_to_string(fixture.path("problems/A/problem.toml")).unwrap();
                fixture.write(
                    "problems/A/problem.toml",
                    &problem.replace("[problem]", "[problem]\nkind = 'interactive'"),
                );
            }
            let workspace = fs::read_to_string(fixture.path("cpforge.toml")).unwrap();
            fixture.write("cpforge.toml", &format!("{workspace}\n[commands.both]\nneeds_build = true\nfor_each_test = true\nargv = ['unused']\n"));
            let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
            for name in ["testing", "both"] {
                let refused = fixture.run(&["--problem", "A", "cmd", name, "--json"]);
                assert_eq!(refused.status.code(), Some(7), "{refused:?}");
                let doc = document(&refused);
                let message = doc["refusal"]["error"]["message"].as_str().unwrap();
                assert!(
                    message.contains("for_each_test") && message.contains("interactive"),
                    "{doc}"
                );
                fixture.no_admission(&sequence);
            }
            for args in [
                vec!["--problem", "A", "build", "--json"],
                vec!["--problem", "A", "run"],
                vec!["--problem", "A", "cmd", "building", "--json"],
            ] {
                let output = fixture.run(&args);
                let expected = if cfg!(any(target_os = "linux", target_os = "macos")) {
                    0
                } else {
                    10
                };
                assert_eq!(output.status.code(), Some(expected), "{args:?}: {output:?}");
                if expected == 10 {
                    fixture.no_admission(&sequence);
                } else if args[2] == "run" {
                    assert_eq!(output.stdout, b"ok");
                } else {
                    assert_eq!(document(&output)["outcome"], "finished");
                }
            }
        }
    }
}

#[test]
fn fetched_interactive_problem_uses_effective_kind_by_identity_and_contest_label() {
    let fixture = Fixture::new();
    // A contest fetch publishes metadata and an empty fetched catalog for an
    // interactive task, then registers the committed identity (storage §5.8.13).
    // Language selection is local workspace configuration; fetch writes no check.
    let workspace = fs::read_to_string(fixture.path("cpforge.toml")).unwrap();
    fixture.write(
        "cpforge.toml",
        &workspace.replacen(
            "schema = 1\n",
            "schema = 1\ndefault_language = 'python'\n",
            1,
        ),
    );
    fixture.write(
        "problems/atcoder-abc999_a/problem.toml",
        "schema = 1\n[problem]\nid = 'atcoder:abc999_a'\n\
         url = 'https://atcoder.jp/contests/abc999/tasks/abc999_a'\n\
         title = 'Interactive example'\nkind = 'interactive'\n\
         created_at = '2026-12-05T10:15:00Z'\n\
         limits = { time_ms = 2000, memory_bytes = 1073741824 }\n",
    );
    fixture.write("problems/atcoder-abc999_a/tests.toml", "schema = 1\n[fetch]\ntxn = '20261205101500123-0123456789abcdef'\nupstream_samples = 0\nmax_ordinal = 0\n");
    fixture.write("problems/atcoder-abc999_a/main.py", "# local solution\n");
    fixture.write("contests/atcoder-abc999/contest.toml", "schema = 1\n[contest]\nid = 'atcoder:abc999'\nurl = 'https://atcoder.jp/contests/abc999'\ntitle = 'Example contest'\n[[problem]]\nid = 'atcoder:abc999_a'\nlabel = 'A'\n");
    for selector in ["atcoder:abc999_a", "atcoder-abc999/A"] {
        for command in [
            vec!["test", "--json"],
            vec!["build", "--json"],
            vec!["run"],
            vec!["cmd", "building", "--json"],
            vec!["cmd", "testing", "--json"],
        ] {
            let mut args = vec!["--problem", selector];
            args.extend_from_slice(&command);
            let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
            let output = fixture.run(&args);
            let refused = command[0] == "test" || command.get(1) == Some(&"testing");
            let expected = if refused {
                7
            } else if cfg!(any(target_os = "linux", target_os = "macos")) {
                0
            } else {
                10
            };
            assert_eq!(output.status.code(), Some(expected), "{args:?}: {output:?}");
            if refused {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let message = if command[0] == "test" {
                    "interactive problem needs [check] kind = \"interactive\" and an interactor"
                } else {
                    "cmd with for_each_test on an interactive problem is unsupported in this version"
                };
                assert!(stderr.contains(message), "{args:?}: {stderr}");
            }
            if command.last() == Some(&"--json") {
                let doc = document(&output);
                assert_eq!(doc["problem"]["identity"], "atcoder:abc999_a");
                assert_eq!(
                    doc["outcome"],
                    if expected == 0 { "finished" } else { "refused" }
                );
            }
            if expected != 0 {
                assert_eq!(
                    fs::read(fixture.path(".cpforge/job-seq")).unwrap(),
                    sequence
                );
                if cfg!(windows) {
                    fixture.no_admission(&sequence);
                }
            }
        }
    }
}

#[test]
fn phase_three_judged_test_cap_follows_the_windows_platform_refusal() {
    let fixture = Fixture::new();
    fixture.problem("[check]\nkind = 'checker'\nchecker = { sources = ['checker.py'], language = 'python', profile = 'simple' }\n");
    fixture.write("problems/A/checker.py", "# never executed\n");
    let mut catalog = String::from("schema = 1\n");
    for index in 0..1_001 {
        writeln!(catalog, "[[test]]\nid = 'case-{index}'\ninput = 'tests/case-{index}.in'\nanswer = 'tests/case-{index}.ans'\norigin = 'custom'\nenabled = true").unwrap();
        fixture.write(&format!("problems/A/tests/case-{index}.in"), "input\n");
        fixture.write(&format!("problems/A/tests/case-{index}.ans"), "answer\n");
    }
    fixture.write("problems/A/tests.toml", &catalog);
    let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
    let checked = fixture.run(&["--problem", "A", "config", "check"]);
    assert_eq!(checked.status.code(), Some(0), "{checked:?}");
    let output = fixture.run(&["--problem", "A", "test", "--json"]);
    let doc = document(&output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    // R-U04: phases 1–2 are valid; Windows stops before phase-3 plan bounds.
    if cfg!(windows) {
        assert_eq!(output.status.code(), Some(10), "{output:?}");
        assert_eq!(doc["refusal"]["class"], "infrastructure");
        assert!(stderr.contains("unsupported platform"), "{stderr}");
        assert!(!stderr.contains("at most 1 000 tests"), "{stderr}");
    } else {
        assert_eq!(output.status.code(), Some(7), "{output:?}");
        assert_eq!(doc["refusal"]["class"], "config");
        assert!(stderr.contains("at most 1 000 tests"), "{stderr}");
    }
    assert_eq!(doc["outcome"], "refused");
    assert!(doc["job"].is_null());
    fixture.no_admission(&sequence);
    assert!(!fixture.path(".cpforge/lock").exists());
}

#[test]
fn phase_three_repeat_and_ordinary_test_caps_follow_platform_refusal() {
    for ordinary in [false, true] {
        let f = Fixture::new();
        let count = if ordinary { 10_000 } else { 137 };
        if ordinary {
            f.write(
                "problems/A/problem.toml",
                "schema=1\n[problem]\nid='local:A'\n[config]\nlanguage='cpp'\n",
            );
            f.write("problems/A/main.cpp", "int main() {}\n");
        } else {
            f.write(
                "cpforge.toml",
                "schema=1\n[commands.cap]\nargv=['unused']\nrepeat=73\nfor_each_test=true\n",
            );
        }
        let mut catalog = String::from("schema=1\n");
        for i in 0..count {
            writeln!(catalog, "[[test]]\nid='t{i}'\ninput='tests/t{i}.in'\nanswer='tests/t{i}.ans'\norigin='custom'\nenabled=true").unwrap();
        }
        f.write("problems/A/tests.toml", &catalog);
        let before = fs::read(f.path(".cpforge/job-seq")).unwrap();
        let checked = f.run(&["--problem", "A", "config", "check"]);
        assert_eq!(checked.status.code(), Some(0), "{checked:?}");
        let args = if ordinary {
            vec!["--problem", "A", "test", "--json"]
        } else {
            vec!["--problem", "A", "cmd", "cap", "--json"]
        };
        let output = f.run(&args);
        let doc = document(&output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.code(),
            Some(if cfg!(windows) { 10 } else { 7 }),
            "{output:?}"
        );
        assert_eq!(
            doc["refusal"]["class"],
            if cfg!(windows) {
                "infrastructure"
            } else {
                "config"
            }
        );
        assert_eq!(
            stderr.contains("unsupported platform"),
            cfg!(windows),
            "{stderr}"
        );
        assert_eq!(
            stderr.contains("10 000 execution cap"),
            !cfg!(windows),
            "{stderr}"
        );
        assert_eq!(doc["outcome"], "refused");
        assert_eq!(doc["job"], Value::Null);
        f.no_admission(&before);
        assert!(!f.path(".cpforge/lock").exists());
    }
}

#[test]
fn subtasks_are_unknown_configuration_before_admission() {
    let fixture = Fixture::new();
    fixture.problem("[check]\nsubtasks = []\n");
    let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
    // R-U08: a phase-1 error wins over Windows' platform refusal.
    for args in [
        vec!["--problem", "A", "config", "check"],
        vec!["--problem", "A", "test", "--json"],
    ] {
        let output = fixture.run(&args);
        assert_eq!(output.status.code(), Some(7), "{args:?}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("check.subtasks"), "{args:?}: {stderr}");
        assert!(
            stderr.contains("unknown configuration key"),
            "{args:?}: {stderr}"
        );
        fixture.no_admission(&sequence);
        assert!(!fixture.path(".cpforge/lock").exists());
    }
}

#[test]
fn testlib_checker_spec_is_inspectable() {
    let fixture = Fixture::new();
    for spec in [
        "sources = ['checker.cpp'], support_files = ['testlib.h'], assets = ['data/dict'], language = 'cpp', entry = 'checker', profile = 'testlib', deadline_s = '2s', stdout_cap = '1MiB', stderr_cap = 1024",
        "program = 'bin/checker', profile = 'testlib'",
    ] {
        fixture.problem(&format!(
            "[check]\nkind = 'checker'\nchecker = {{ {spec} }}\n"
        ));
        fixture.inspectable();
    }
}

#[test]
fn testlib_validator_spec_is_inspectable() {
    let fixture = Fixture::new();
    fixture.problem("[check]\nvalidator = { sources = ['validator.cpp'], language = 'cpp', profile = 'testlib' }\n");
    fixture.inspectable();
}

#[test]
fn interactor_settings_are_inspectable_and_for_each_test_refuses() {
    let fixture = Fixture::new();
    for checking in ["interactor", "checker", "interactor+checker"] {
        let checker = if checking == "interactor" {
            ""
        } else {
            "checker = { program = 'checker', profile = 'simple' }\n"
        };
        fixture.problem(&format!("[check]\nkind = 'interactive'\n{checker}answer = 'none'\n[check.interactive]\nchecking = '{checking}'\ninteractor = {{ program = 'interactor', profile = 'testlib', seed = 'env' }}\nmode = 'direct'\nidle_s = 0\nearly_reader_close = false\ninteractor_allowance_s = 1.0\npeer_allowance_s = 1.0\nsolution_seed = 'env'\n[check.interactor_test]\ngood = [{{ sources = ['ok.cpp'], language = 'cpp' }}]\nbad = []\n"));
        fixture.inspectable();
        let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
        let output = fixture.run(&["--problem", "A", "cmd", "testing", "--json"]);
        assert_eq!(output.status.code(), Some(7), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("for_each_test"));
        fixture.no_admission(&sequence);
    }
}

#[test]
fn testlib_answer_policy_is_inspectable() {
    let fixture = Fixture::new();
    for answer in ["none", "file"] {
        fixture.problem(&format!("[check]\nkind = 'checker'\nchecker = {{ program = 'checker', profile = 'testlib' }}\nanswer = '{answer}'\n"));
        fixture.inspectable();
    }
}

#[test]
fn testlib_scoring_policy_is_inspectable() {
    let fixture = Fixture::new();
    for scoring in [
        "'pass_fail'",
        "{ points = true, scale = 100, aggregation = 'sum' }",
        "{ points = true, scale = 100, aggregation = 'min' }",
    ] {
        fixture.problem(&format!("[check]\nkind = 'checker'\nchecker = {{ program = 'checker', profile = 'testlib' }}\nscoring = {scoring}\ndisplay = 'judge-cf'\n"));
        fixture.inspectable();
    }
}

#[test]
fn invalid_judging_is_a_schema_error_for_inspection_and_execution() {
    let fixture = Fixture::new();
    for (declaration, key) in [
        ("[check]\nkind = 'future-kind'\n", "check.kind"),
        (
            "[check]\nchecker = { program = 'checker', profile = 'simple' }\n",
            "check.checker",
        ),
        (
            "[check]\nkind = 'checker'\nchecker = { path = 'checker' }\n",
            "check.checker.path",
        ),
        ("[check]\ninteractor = {}\n", "check.interactor"),
        ("[check]\nnotes = 'x'\n", "check.notes"),
        ("[check]\nanswer = 'none'\n", "check.answer"),
        ("[check]\nscoring = {}\n", "check.scoring"),
        (
            "[check.interactive]\nmode = 'direct'\n",
            "check.interactive",
        ),
    ] {
        fixture.problem(declaration);
        let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
        for args in [
            vec!["--problem", "A", "config", "show", "--json"],
            vec!["--problem", "A", "test", "--json"],
        ] {
            let output = fixture.run(&args);
            assert_eq!(output.status.code(), Some(7), "{args:?}: {output:?}");
            assert!(
                String::from_utf8_lossy(&output.stdout).contains(key),
                "{output:?}"
            );
            fixture.no_admission(&sequence);
        }
    }
}

#[test]
fn interactive_checker_presence_errors_are_phase_two_refusals() {
    for (checking, checker, message) in [
        (
            "interactor",
            "checker = { program = 'missing-checker', profile = 'simple' }\n",
            "checker is not allowed for this judging kind/checking",
        ),
        ("checker", "", "required field checker"),
        ("interactor+checker", "", "required field checker"),
    ] {
        let fixture = Fixture::new();
        fixture.problem(&format!("[check]\nkind = 'interactive'\n{checker}[check.interactive]\nchecking = '{checking}'\ninteractor = {{ program = 'missing-interactor', profile = 'testlib' }}\n"));
        let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
        for args in [
            vec!["--problem", "A", "config", "check"],
            vec!["--problem", "A", "test", "--json"],
        ] {
            let output = fixture.run(&args);
            assert_eq!(output.status.code(), Some(7), "{args:?}: {output:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains(message), "{checking}: {stderr}");
            assert!(stderr.contains("check.checker"), "{stderr}");
            assert!(stderr.contains("problem.toml"), "{stderr}");
            if args[2] == "test" {
                let doc = document(&output);
                assert_eq!(doc["refusal"]["class"], "config");
                let diagnostic = doc["refusal"]["diagnostics"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|d| d["message"] == message)
                    .unwrap();
                assert_eq!(diagnostic["key"], "check.checker");
            }
            fixture.no_admission(&sequence);
            assert!(!fixture.path(".cpforge/lock").exists());
        }
    }
}

#[test]
fn inspection_and_commands_without_dependencies_remain_available() {
    let fixture = Fixture::new();
    fixture.problem(
        "[check]\nkind = 'checker'\nchecker = { program = 'checker', profile = 'simple' }\n",
    );
    let original = fs::read(fixture.path("problems/A/problem.toml")).unwrap();
    let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
    for args in [
        vec!["--problem", "A", "config", "show", "--json"],
        vec!["switch", "A"],
        vec!["current"],
    ] {
        let output = fixture.run(&args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
    }
    fixture.no_admission(&sequence);
    for args in [
        vec!["cmd", "independent", "--json"],
        vec!["--problem", "A", "cmd", "independent", "--json"],
        vec!["--problem", "A", "cmd", "problem", "--json"],
    ] {
        let output = fixture.run(&args);
        let doc = document(&output);
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
            assert_eq!(doc["outcome"], "finished");
            assert_eq!(doc["result"]["verdict"], "succeeded");
        } else {
            assert_eq!(output.status.code(), Some(10), "{args:?}: {output:?}");
            assert_eq!(doc["refusal"]["class"], "infrastructure");
            fixture.no_admission(&sequence);
        }
    }
    assert_eq!(
        fs::read(fixture.path("problems/A/problem.toml")).unwrap(),
        original
    );
}

#[test]
fn non_execution_keys_do_not_change_jobs() {
    for declaration in [
        "[metadata]\nnotes = 'preserved'\n",
        "[check]\nkind = 'compare'\nanswer = 'file'\nscoring = 'pass_fail'\ndisplay = 'judge-cf'\n",
        "[check]\n",
    ] {
        let fixture = Fixture::new();
        fixture.problem(declaration);
        let original = fs::read(fixture.path("problems/A/problem.toml")).unwrap();
        let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
        for command in ["build", "test", "run"] {
            let mut args = vec!["--problem", "A", command];
            if command != "run" {
                args.push("--json");
            }
            let output = fixture.run(&args);
            if cfg!(any(target_os = "linux", target_os = "macos")) {
                assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
                assert!(fixture.path(".cpforge/runs").is_dir());
                if command == "test" {
                    let doc = document(&output);
                    assert_eq!(doc["tests"][0]["verdict"]["kind"], "passed");
                    assert_eq!(doc["tests"][0]["check"]["kind"], "passed");
                }
            } else {
                assert_eq!(output.status.code(), Some(10), "{args:?}: {output:?}");
                fixture.no_admission(&sequence);
            }
        }
        assert_eq!(
            fs::read(fixture.path("problems/A/problem.toml")).unwrap(),
            original
        );
    }
}

#[test]
fn invalid_per_test_checks_refuse_the_whole_catalog_before_admission() {
    for value in ["{ kind = 'checker' }", "'x'", "false", "42"] {
        let fixture = Fixture::new();
        fixture.write("cpforge.toml", "schema = 1\n[commands.testing]\nfor_each_test = true\nargv = ['sh', '-c', 'printf ok']\n");
        let catalog = format!(
            "schema = 1\n[[test]]\nid = 'a'\ninput = 'tests/a.in'\nanswer = 'tests/a.ans'\norigin = 'custom'\nenabled = true\ncheck = {value} # keep this declaration\n\n[[test]]\nid = 'b'\ninput = 'tests/b.in'\nanswer = 'tests/b.ans'\norigin = 'custom'\nenabled = true\n"
        );
        fixture.write("problems/A/tests.toml", &catalog);
        fixture.write("problems/A/tests/b.in", "input\n");
        fixture.write("problems/A/tests/b.ans", "ok\n");
        let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
        for args in [
            vec!["--problem", "A", "test", "--json"],
            vec!["--problem", "A", "test", "--case", "a", "--json"],
        ] {
            let output = fixture.run(&args);
            assert_eq!(output.status.code(), Some(7), "{args:?}: {output:?}");
            let message = String::from_utf8_lossy(&output.stderr);
            assert!(message.contains("check override"), "{message}");
            assert!(message.contains("tests.toml"), "{message}");
            assert!(message.contains("test[0].check"), "{message}");
            fixture.no_admission(&sequence);
        }
        let expected = if cfg!(any(target_os = "linux", target_os = "macos")) {
            0
        } else {
            10
        };
        // Raw commands leave catalog override declarations inert.
        let output = fixture.run(&["--problem", "A", "cmd", "testing", "--json"]);
        assert_eq!(output.status.code(), Some(expected), "{output:?}");
        let output = fixture.run(&["--problem", "A", "test", "ls"]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(
            fs::read_to_string(fixture.path("problems/A/tests.toml")).unwrap(),
            catalog
        );
        let output = fixture.run(&["--problem", "A", "test", "disable", "a"]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let edited = fs::read_to_string(fixture.path("problems/A/tests.toml")).unwrap();
        assert!(
            edited.contains(&format!("check = {value} # keep this declaration")),
            "{edited}"
        );
        for args in [
            vec!["--problem", "A", "test", "--case", "b", "--json"],
            vec!["--problem", "A", "test", "--json"],
            vec!["--problem", "A", "cmd", "testing", "--json"],
        ] {
            let output = fixture.run(&args);
            let code = if args.contains(&"test") { 7 } else { expected };
            assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        }
        // Disabled entries still participate in override validation.
        let output = fixture.run(&["--problem", "A", "test", "--case", "a", "--json"]);
        assert_eq!(output.status.code(), Some(7), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("check override"));
    }
}

#[test]
fn grouped_disabled_selection_refuses_before_platform_and_admission() {
    let f = Fixture::new();
    f.problem(
        "[check]\nscoring={groups=true}\n[[check.groups]]\nname='g'\npoints=1\ntests=['a']\n",
    );
    f.write("problems/A/tests.toml", "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\nanswer='tests/a.ans'\norigin='custom'\nenabled=true\n[[test]]\nid='disabled'\ninput='tests/disabled.in'\norigin='custom'\nenabled=false\n");
    let sequence = fs::read(f.path(".cpforge/job-seq")).unwrap();
    let output = f.run(&["--problem", "A", "test", "--case", "disabled", "--json"]);
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("disabled tests"));
    f.no_admission(&sequence);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn maximal_blocked_groups_have_one_bounded_line_in_both_profiles() {
    let f = Fixture::new();
    let names: Vec<_> = (1..=64)
        .map(|n| format!("g{n:02}{}", "x".repeat(61)))
        .collect();
    let mut catalog = String::from("schema=1\n");
    let mut groups = String::new();
    for (index, name) in names.iter().enumerate() {
        writeln!(catalog, "[[test]]\nid='t{index}'\ninput='tests/t{index}.in'\nanswer='tests/t{index}.ans'\norigin='custom'\nenabled=true").unwrap();
        f.write(&format!("problems/A/tests/t{index}.in"), "input\n");
        f.write(
            &format!("problems/A/tests/t{index}.ans"),
            if index == 63 { "ok" } else { "wrong" },
        );
        writeln!(
            groups,
            "[[check.groups]]\nname='{name}'\npoints=1\ntests=['t{index}']"
        )
        .unwrap();
    }
    writeln!(
        groups,
        "requires=[{}]",
        names[..63]
            .iter()
            .map(|name| format!("'{name}'"))
            .collect::<Vec<_>>()
            .join(",")
    )
    .unwrap();
    f.write("problems/A/tests.toml", &catalog);
    for profile in ["cpf", "judge-cf"] {
        f.problem(&format!(
            "[check]\nscoring={{groups=true}}\ndisplay='{profile}'\n{groups}"
        ));
        let output = f.run(&["--problem", "A", "test"]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let text = String::from_utf8(output.stderr).unwrap();
        let lines: Vec<_> = text
            .lines()
            .filter(|line| line.starts_with("group "))
            .collect();
        assert_eq!(lines.len(), 64, "{text}");
        let line = lines[63];
        assert!(line.len() < 512 && line.contains(&names[63]), "{line}");
        let shown = names[..63]
            .iter()
            .filter(|name| line.contains(name.as_str()))
            .count();
        assert!(
            line.ends_with(&format!("… (+{} more)", 63 - shown)),
            "{line}"
        );
        let next = line.replace(
            &format!("… (+{} more)", 63 - shown),
            &format!("{}, … (+{} more)", names[shown], 62 - shown),
        );
        assert!(next.len() >= 512);
        assert!(text.find(line).unwrap() < text.rfind("points (groups)").unwrap());
        assert!(text.len() < 160 * 1024);
    }
}

#[test]
fn inspection_exposes_judging_values_and_each_origin() {
    let fixture = Fixture::new();
    fixture.problem("[check]\nkind = 'checker'\nchecker = { sources = ['c.py'], language = 'python', profile = 'simple', assets = ['data/dict'] }\nvalidator = { program = 'v', profile = 'testlib' }\nanswer = 'none'\nscoring = { points = true, scale = 100 }\ndisplay = 'judge-cf'\n");
    let output = fixture.run(&["--problem", "A", "config", "show", "--json"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["config"]["check"]["kind"], "checker");
    assert_eq!(doc["config"]["check"]["answer"], "none");
    assert_eq!(doc["config"]["check"]["scoring"]["scale"], "100");
    assert_eq!(doc["config"]["check"]["scoring"]["aggregation"], "sum");
    assert_eq!(
        doc["config"]["check"]["checker"]["sources"][0]["utf8"],
        "c.py"
    );
    assert_eq!(
        doc["config"]["check"]["checker"]["assets"][0]["utf8"],
        "data/dict"
    );
    assert_eq!(doc["config"]["check"]["validator"]["program"]["utf8"], "v");
    for path in [
        vec!["check", "kind"],
        vec!["check", "checker", "sources", "0"],
        vec!["check", "checker", "assets", "0"],
        vec!["check", "validator", "program"],
    ] {
        let origin = doc["origins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|origin| origin["path"] == serde_json::json!(path))
            .unwrap();
        assert_eq!(origin["origin"]["kind"], "file");
        assert!(
            origin["origin"]["path"]["utf8"]
                .as_str()
                .unwrap()
                .ends_with("problem.toml")
        );
        assert!(origin["origin"]["line"].is_number() && origin["origin"]["col"].is_number());
    }
    let origin = doc["origins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|origin| origin["path"] == serde_json::json!(["check", "scoring", "aggregation"]))
        .unwrap();
    assert_eq!(origin["origin"]["kind"], "built_in");
}

#[test]
fn simple_judging_delivers_report_shape_labels_and_platform_refusal() {
    let fixture = Fixture::new();
    fixture.problem("[check]\nkind = 'checker'\nchecker = { sources = ['checker.py'], language = 'python', profile = 'simple' }\nvalidator = { sources = ['validator.py'], language = 'python', profile = 'simple' }\n");
    // A failed expectation exits 3 (a judge failure), never 1 (the rejection).
    fixture.write("problems/A/checker.py", "import pathlib, sys\nif len(sys.argv) != 4 or pathlib.Path(sys.argv[2]).read_text() != 'ok' or pathlib.Path(sys.argv[3]).read_text() != 'ok\\n':\n    sys.exit(3)\nprint('custom rejection', file=sys.stderr)\nsys.exit(1)\n");
    fixture.write("problems/A/validator.py", "import pathlib, sys\nassert len(sys.argv) == 2\nassert pathlib.Path(sys.argv[1]).read_bytes() == sys.stdin.buffer.read()\n");
    let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
    let output = fixture.run(&["--problem", "A", "test", "--json"]);
    let doc = document(&output);
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(doc["target"]["check"]["kind"], "checker");
        assert_eq!(doc["roles"].as_array().unwrap().len(), 2);
        assert_eq!(doc["executions"].as_array().unwrap().len(), 3);
        let test = &doc["tests"][0];
        assert_eq!(test["executions"]["first"], 0);
        assert_eq!(test["executions"]["count"], 3);
        assert_eq!(test["validation"]["outcome"], "valid");
        assert_eq!(test["check"]["kind"], "rejected");
        assert_eq!(test["check"]["fail"], "wrong_answer");
        assert_eq!(test["check"]["role"], "checker");
        assert_eq!(test["diagnostic"], false);
        assert_eq!(test["verdict"]["kind"], "wrong_answer");
        wire::read::read_check_config(&doc["target"]["check"]).unwrap();
        wire::read::read_validation(&test["validation"]).unwrap();
        wire::read::read_judge(&test["judges"][0]).unwrap();
        wire::read::read_roles(&doc["roles"], false).unwrap();
        assert_eq!(test["judges"][0]["profile"], "simple");
        assert_eq!(test["judges"][0]["execution"], 2);
        assert_eq!(test["judges"][0]["result"]["kind"], "rejected");
        assert!(test["judges"][0]["message"].is_null());
        assert!(test["judges"][0]["report"].is_null());
        assert!(doc["fingerprints"]["judge"].is_string(), "{doc}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("simple checker") && stderr.contains("inputs validated"),
            "{stderr}"
        );
        assert!(
            stderr.contains("WA")
                && stderr.contains("checker")
                && stderr.contains("custom rejection"),
            "{stderr}"
        );
    } else {
        assert_eq!(output.status.code(), Some(10), "{output:?}");
        assert_eq!(doc["refusal"]["class"], "infrastructure");
        fixture.no_admission(&sequence);
    }
}

#[test]
fn simple_checker_answer_none_stages_empty_answer_and_preserves_absence() {
    let fixture = Fixture::new();
    fixture.problem("[check]\nkind = 'checker'\nanswer = 'none'\nchecker = { sources = ['checker.py'], language = 'python', profile = 'simple' }\n");
    fixture.write(
        "problems/A/tests.toml",
        "schema = 1\n[[test]]\nid = 'a'\ninput = 'tests/a.in'\norigin = 'custom'\nenabled = true\n",
    );
    fixture.write("problems/A/checker.py", "import pathlib, sys\nassert len(sys.argv) == 4\nassert pathlib.Path(sys.argv[3]).read_bytes() == b''\nassert pathlib.Path(sys.argv[2]).read_text() == 'ok'\n");
    let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
    let output = fixture.run(&["--problem", "A", "test", "--json"]);
    let doc = document(&output);
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(doc["target"]["check"]["answer"], "none");
        assert_eq!(doc["tests"][0]["answer"], "absent");
        assert_eq!(doc["tests"][0]["check"]["kind"], "passed");
        assert_eq!(doc["tests"][0]["verdict"]["kind"], "passed");
    } else {
        assert_eq!(output.status.code(), Some(10), "{output:?}");
        fixture.no_admission(&sequence);
    }
}

#[test]
fn simple_judging_configuration_errors_precede_platform_refusal() {
    let fixture = Fixture::new();
    fixture.problem("[check]\nkind = 'checker'\nanswer = 'invalid'\nchecker = { program = 'checker', profile = 'simple' }\n");
    let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
    let output = fixture.run(&["--problem", "A", "test", "--json"]);
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert_eq!(document(&output)["refusal"]["class"], "config");
    fixture.no_admission(&sequence);
}

#[test]
fn testlib_execution_and_platform_refusal_with_config_precedence() {
    let fixture = Fixture::new();
    fixture.problem("[check]\nkind = 'checker'\nchecker = { sources = ['checker.py'], language = 'python', profile = 'testlib' }\nvalidator = { sources = ['validator.py'], language = 'python', profile = 'testlib' }\nscoring = { points = true, scale = 100 }\n");
    fixture.write("problems/A/checker.py", "import pathlib, sys\nassert len(sys.argv) == 6 and sys.argv[5] == '-appes'\nassert all(pathlib.Path(p).is_absolute() for p in sys.argv[1:5])\nassert not pathlib.Path(sys.argv[4]).exists()\npathlib.Path(sys.argv[4]).write_text(\"<result outcome='points' points='12.500'>&amp; score</result>\")\nsys.exit(7)\n");
    fixture.write(
        "problems/A/validator.py",
        "import sys\nassert len(sys.argv) == 1\nassert sys.stdin.read() == 'input\\n'\n",
    );
    let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
    let output = fixture.run(&["--problem", "A", "test", "--json"]);
    let doc = document(&output);
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let fact = fs::read_to_string(fixture.path(".cpforge/facts/A/solution.toml"))
            .unwrap()
            .parse::<toml_edit::DocumentMut>()
            .unwrap();
        assert_eq!(
            fact["judge"].as_str(),
            doc["fingerprints"]["judge"].as_str()
        );
        assert_eq!(fact["verdict"].as_str(), Some("scored"));
        assert!(matches!(
            cpforge::storage::facts::read_fact(fixture.path(".cpforge/facts/A/solution.toml")),
            cpforge::storage::Record::Valid(_)
        ));
        assert_eq!(doc["tests"][0]["verdict"]["kind"], "scored");
        assert_eq!(doc["tests"][0]["judges"][0]["result"]["raw"], "12.5");
        assert_eq!(doc["tests"][0]["score"], "12.5");
        assert_eq!(doc["result"]["score"]["value"], "12.5");
        assert_eq!(doc["tests"][0]["validation"]["outcome"], "valid");
    } else {
        assert_eq!(output.status.code(), Some(10), "{output:?}");
        assert_eq!(doc["refusal"]["class"], "infrastructure");
        fixture.no_admission(&sequence);
    }
    let fixture = Fixture::new();
    fixture.problem("[check]\nkind = 'checker'\nchecker = { program = 'checker', profile = 'testlib' }\nscoring = { points = true, scale = 0 }\n");
    let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
    let output = fixture.run(&["--problem", "A", "test", "--json"]);
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert_eq!(document(&output)["refusal"]["class"], "config");
    fixture.no_admission(&sequence);
}

#[test]
fn role_limits_refuse_before_admission() {
    for role in ["checker", "validator"] {
        for stage in ["build", "run"] {
            let fixture = Fixture::new();
            // Only the role uses this language; target stages have no limits.
            fixture.write("cpforge.toml", &format!(
                "schema = 1\n[languages.judge]\nextensions = ['judge']\nsources = ['judge.py']\nartifacts = {{ file = 'judge' }}\n[languages.judge.build]\nargv = ['unused-build']\n[languages.judge.run]\nargv = ['unused-run']\n[languages.judge.{stage}.limits]\njob_commit = 4096\n"
            ));
            let kind = if role == "checker" {
                "kind = 'checker'\n"
            } else {
                ""
            };
            fixture.problem(&format!(
                "[check]\n{kind}{role} = {{ sources = ['judge.py'], language = 'judge', profile = 'simple' }}\n"
            ));
            fixture.write("problems/A/judge.py", "unused\n");
            let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
            let output = fixture.run(&["--problem", "A", "test", "--json"]);
            if cfg!(windows) {
                // Local limits are phase 3; unsupported platforms stop earlier.
                assert_eq!(output.status.code(), Some(10), "{output:?}");
            } else {
                assert_eq!(output.status.code(), Some(7), "{output:?}");
                let doc = document(&output);
                assert_eq!(doc["refusal"]["class"], "config");
                let message = doc["refusal"]["error"]["message"].as_str().unwrap();
                // The report caps this message; a long checkout path may clip
                // the final words. The human diagnostic retains the full cause.
                assert!(message.contains("limits.job_commit"), "{doc}");
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(
                    stderr.contains("limits.job_commit unsupported on this platform"),
                    "{stderr}"
                );
                assert!(message.contains("cpforge.toml"), "{doc}");
                assert!(doc["job"].is_null());
            }
            fixture.no_admission(&sequence);
        }
    }
}

#[test]
fn answer_file_requires_an_answer_only_for_selected_tests() {
    let fixture = Fixture::new();
    fixture.problem("[check]\nkind = 'checker'\nanswer = 'file'\nchecker = { sources = ['checker.py'], language = 'python', profile = 'simple' }\n");
    fixture.write(
        "problems/A/checker.py",
        "import pathlib, sys\nassert pathlib.Path(sys.argv[3]).read_text() == 'ok\\n'\n",
    );
    fixture.write("problems/A/tests/b.in", "answerless\n");
    let catalog = fs::read_to_string(fixture.path("problems/A/tests.toml")).unwrap();
    fixture.write("problems/A/tests.toml", &format!("{catalog}\n[[test]]\nid = 'b'\ninput = 'tests/b.in'\norigin = 'custom'\nenabled = true\n"));
    let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
    for selection in [vec![], vec!["--case", "b"]] {
        let mut args = vec!["--problem", "A", "test", "--json"];
        args.extend(selection);
        let output = fixture.run(&args);
        let doc = document(&output);
        if cfg!(windows) {
            assert_eq!(output.status.code(), Some(10), "{output:?}");
        } else {
            assert_eq!(output.status.code(), Some(7), "{output:?}");
            assert_eq!(doc["refusal"]["class"], "config");
            assert!(
                doc["refusal"]["error"]["message"]
                    .as_str()
                    .unwrap()
                    .ends_with(": b"),
                "{doc}"
            );
            assert!(doc["job"].is_null());
        }
        fixture.no_admission(&sequence);
    }
    let output = fixture.run(&["--problem", "A", "test", "--case", "a", "--json"]);
    if cfg!(windows) {
        assert_eq!(output.status.code(), Some(10), "{output:?}");
        fixture.no_admission(&sequence);
    } else {
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let doc = document(&output);
        assert_eq!(doc["tests"].as_array().unwrap().len(), 1);
        assert_eq!(doc["tests"][0]["id"], "a");
        assert_eq!(doc["tests"][0]["verdict"]["kind"], "passed");
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn judge_output_staging_disk_full_is_setup_failure_and_clears_partial_copies() {
    let fixture = Fixture::new();
    fixture.problem("[check]\nkind = 'checker'\nchecker = { sources = ['checker.py'], language = 'python', profile = 'simple' }\n");
    fixture.write(
        "problems/A/checker.py",
        "raise Exception('checker must not start')\n",
    );
    let Some((job, doc)) = fixture.test_report(10, &[("CPF_STORAGE_JUDGE_FAULT", "output_write")])
    else {
        return;
    };
    let judge = &doc["tests"][0]["judges"][0];
    let checker_index = usize::try_from(judge["execution"].as_u64().unwrap()).unwrap();
    let checker = &doc["executions"][checker_index];
    assert_eq!(checker["coverage"]["kind"], "not_started");
    assert_eq!(checker["coverage"]["reason"]["kind"], "setup");
    #[cfg(unix)]
    assert_eq!(checker["coverage"]["reason"]["os_error"], libc::ENOSPC);
    assert_eq!(doc["tests"][0]["verdict"]["kind"], "infrastructure");
    assert_eq!(doc["tests"][0]["check"]["kind"], "not_admitted");
    assert_eq!(doc["tests"][0]["check"]["reason"], "run_not_eligible");
    assert_eq!(judge["result"], Value::Null);
    let cwd = job.join(checker["run"].as_str().unwrap()).join("cwd");
    // Includes input and the partial output, not just a never-created answer.
    for name in ["input", "output", "answer"] {
        assert!(!cwd.join(name).exists(), "{name}: {doc}");
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn judge_scratch_removal_failure_warns_without_changing_verdict() {
    let fixture = Fixture::new();
    fixture.problem("[check]\nkind = 'checker'\nchecker = { sources = ['checker.py'], language = 'python', profile = 'simple' }\n");
    fixture.write(
        "problems/A/checker.py",
        "import pathlib, sys\nassert pathlib.Path(sys.argv[2]).read_text() == 'ok'\n",
    );
    let Some((job, doc)) = fixture.test_report(0, &[("CPF_STORAGE_JUDGE_FAULT", "scratch_remove")])
    else {
        return;
    };
    assert_eq!(doc["tests"][0]["verdict"]["kind"], "passed");
    let warnings: Vec<_> = doc["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["kind"] == "judge_scratch")
        .collect();
    assert_eq!(warnings.len(), 1, "{doc}");
    assert_eq!(warnings[0]["run"], "r00001");
    assert_eq!(warnings[0]["detail"], "staged_copy_kept");
    assert_eq!(
        fs::read(job.join("r00001").join("cwd").join("output")).unwrap(),
        b"ok"
    );
}

#[test]
fn checker_cwd_limit_excludes_staged_files_and_preserves_extracted_report() {
    for own_bytes in [0, 4096] {
        let fixture = Fixture::new();
        fixture.write("cpforge.toml", "schema = 1\n[retention]\ncwd_bytes = 128\n");
        fixture.problem("[check]\nkind = 'checker'\nchecker = { sources = ['checker.py'], language = 'python', profile = 'testlib' }\n");
        fixture.write("problems/A/tests/a.in", &"i".repeat(4096));
        fixture.write("problems/A/tests/a.ans", &"a".repeat(4096));
        fixture.write("problems/A/checker.py", &format!("import pathlib, sys\nassert pathlib.Path(sys.argv[1]).stat().st_size == 4096\nassert pathlib.Path(sys.argv[3]).stat().st_size == 4096\npathlib.Path('own').write_bytes(b'x' * {own_bytes})\npathlib.Path(sys.argv[4]).write_text(\"<result outcome='accepted'/>\")\n"));
        let Some((job, doc)) = fixture.test_report(0, &[]) else {
            continue;
        };
        assert_eq!(doc["tests"][0]["verdict"]["kind"], "passed");
        assert_eq!(doc["tests"][0]["judges"][0]["result"]["kind"], "passed");
        let cwd = job.join("r00001").join("cwd");
        for name in ["input", "output", "answer"] {
            assert!(!cwd.join(name).exists());
        }
        let overflow = doc["warnings"].as_array().unwrap().iter().any(|w| {
            w["kind"] == "retention" && w["detail"] == "cwd_overflow" && w["run"] == "r00001"
        });
        assert_eq!(overflow, own_bytes != 0, "{doc}");
        if own_bytes == 0 {
            assert_eq!(
                fs::read(cwd.join("report")).unwrap(),
                b"<result outcome='accepted'/>"
            );
        } else {
            assert!(!cwd.exists() || fs::read_dir(&cwd).unwrap().next().is_none());
        }
        assert!(
            !doc["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w["kind"] == "judge_scratch")
        );
        assert_eq!(
            fs::read(job.join("r00001").join("judge").join("report")).unwrap(),
            b"<result outcome='accepted'/>"
        );
    }
}

#[test]
fn role_build_failure_and_creation_failure_with_and_without_selected_tests() {
    for failed_role in ["checker", "validator", "interactor"] {
        for create_failed in [false, true] {
            for selected in [false, true] {
                let fixture = Fixture::new();
                let build = if create_failed {
                    fixture.write("bad-build/sh", "#!/cpf-missing-build-interpreter\n");
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        fs::set_permissions(
                            fixture.path("bad-build/sh"),
                            fs::Permissions::from_mode(0o700),
                        )
                        .unwrap();
                    }
                    format!(
                        // The shell interpreter is literal and exempt from the
                        // source-operand guard. Its basename must pass shell
                        // policy too; exec then fails on its missing shebang interpreter.
                        "shell = {{ interpreter = [{}, '-c'], script = 'unused' }}",
                        toml_edit::Value::from(fixture.path("bad-build/sh").to_str().unwrap())
                    )
                } else {
                    "argv = ['sh', '-c', 'exit 1']".into()
                };
                fixture.write("cpforge.toml", &format!("schema = 1\n[languages.failing]\nextensions = ['fail']\nsources = ['judge.py']\nartifacts = {{ file = 'judge' }}\n[languages.failing.build]\n{build}\n[languages.failing.run]\nargv = ['{{artifact}}']\n"));
                fixture.write("problems/A/judge.py", "unused\n");
                // Checker failure also proves that a later validator build is skipped.
                // Validator-only failure has no checker to determine the job result.
                let checker = if failed_role == "checker" {
                    "kind = 'checker'\nchecker = { sources = ['judge.py'], language = 'failing', profile = 'simple' }\n"
                } else {
                    ""
                };
                if failed_role == "interactor" {
                    fixture.problem("[check]\nkind='interactive'\n[check.interactive]\nchecking='interactor'\ninteractor={sources=['judge.py'],language='failing',profile='testlib'}\n");
                    let problem =
                        fs::read_to_string(fixture.path("problems/A/problem.toml")).unwrap();
                    fixture.write(
                        "problems/A/problem.toml",
                        &problem.replace("[problem]", "[problem]\nkind='interactive'"),
                    );
                } else {
                    fixture.problem(&format!("[check]\n{checker}validator = {{ sources = ['judge.py'], language = 'failing', profile = 'simple' }}\n"));
                }
                if !selected {
                    let catalog =
                        fs::read_to_string(fixture.path("problems/A/tests.toml")).unwrap();
                    fixture.write(
                        "problems/A/tests.toml",
                        &catalog.replace("enabled = true", "enabled = false"),
                    );
                }
                let status = if create_failed { 10 } else { 3 };
                let Some((_, doc)) = fixture.test_report(status, &[]) else {
                    continue;
                };
                assert_eq!(
                    doc["result"]["verdict"],
                    if create_failed {
                        "infrastructure"
                    } else {
                        "build_failed"
                    }
                );
                let roles = doc["roles"].as_array().unwrap();
                // Report §4.4 omits the unused checker when selection is empty.
                let first_role = if selected || failed_role == "interactor" {
                    failed_role
                } else {
                    "validator"
                };
                assert_eq!(roles[0]["role"], first_role);
                assert!(roles.iter().all(|role| role["name"].is_null()));
                assert_eq!(
                    roles.len(),
                    if selected && failed_role == "checker" {
                        2
                    } else {
                        1
                    }
                );
                assert_eq!(
                    roles[0]["build"]["result"]["kind"],
                    if create_failed {
                        "infrastructure"
                    } else {
                        "failed"
                    }
                );
                if create_failed {
                    let coverage = &doc["executions"][0]["coverage"];
                    assert_eq!(coverage["kind"], "not_started");
                    assert_eq!(coverage["reason"]["kind"], "create_failed");
                    #[cfg(unix)]
                    assert_eq!(coverage["reason"]["os_error"], libc::ENOENT);
                }
                for execution in doc["executions"].as_array().unwrap().iter().skip(1) {
                    assert_eq!(execution["coverage"]["kind"], "skipped");
                    assert_eq!(execution["coverage"]["reason"], "build_not_succeeded");
                    assert!(execution["run"].is_null());
                }
                for role in roles.iter().skip(1) {
                    assert_eq!(role["build"]["result"]["kind"], "skipped");
                    assert_eq!(role["build"]["result"]["reason"], "build_not_succeeded");
                }
                assert_eq!(
                    doc["tests"].as_array().unwrap().len(),
                    usize::from(selected)
                );
                if selected {
                    assert_eq!(doc["tests"][0]["verdict"]["kind"], "not_run");
                    assert_eq!(doc["tests"][0]["verdict"]["reason"], "build_not_succeeded");
                }
            }
        }
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn cancellation_after_checker_completion_preserves_test_and_suppresses_fact() {
    let fixture = Fixture::new();
    fixture.problem("[check]\nkind = 'checker'\nchecker = { sources = ['checker.py'], language = 'python', profile = 'simple' }\n");
    fixture.write(
        "problems/A/checker.py",
        "import pathlib, sys\nassert pathlib.Path(sys.argv[2]).read_text() == 'ok'\n",
    );
    #[cfg(windows)]
    assert!(fixture.test_report(10, &[]).is_none());
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::io::Read;
        use std::time::{Duration, Instant};
        let signal_ready = fixture.path("signal-ready");
        let mut child = fixture
            .command(
                &["--problem", "A", "test", "--json"],
                &[
                    ("CPF_STORAGE_PAUSE_AT", "judge.before_test_verdict"),
                    ("CPF_STORAGE_BARRIER_DIR", fixture.0.to_str().unwrap()),
                    ("CPF_STORAGE_SIGNAL_READY", signal_ready.to_str().unwrap()),
                ],
            )
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut marker = Vec::new();
            loop {
                let mut byte = [0];
                stdout.read_exact(&mut byte).unwrap();
                marker.push(byte[0]);
                if byte[0] == b'\n' {
                    break;
                }
            }
            send.send((stdout, marker)).unwrap();
        });
        let paused = receive.recv_timeout(Duration::from_secs(60));
        if paused.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let (stdout, marker) = paused.unwrap();
        reader.join().unwrap();
        child.stdout = Some(stdout);
        assert_eq!(marker, b"CPF-PAUSED judge.before_test_verdict\n");
        // The control thread acknowledges the signal before the primary thread resumes.
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
        let until = Instant::now() + Duration::from_secs(10);
        while !signal_ready.exists() {
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                panic!("cancellation was not acknowledged");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        fixture.write("judge.before_test_verdict.release", "release");
        let until = Instant::now() + Duration::from_secs(30);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                panic!("cancelled job did not finish");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let output = child.wait_with_output().unwrap();
        let doc = document(&output);
        assert_eq!(
            doc["result"]["pre_delivery_exit"]["code"], 130,
            "{output:?}"
        );
        assert_eq!(doc["tests"][0]["verdict"]["kind"], "passed");
        assert_eq!(doc["tests"][0]["judges"][0]["result"]["kind"], "passed");
        assert_eq!(doc["result"]["cancellation"]["phase"], "primary");
        assert_eq!(doc["fact"]["outcome"]["kind"], "not_attempted");
        assert_eq!(doc["fact"]["outcome"]["reason"], "cancelled");
        assert!(!fixture.path(".cpforge/facts/A/solution.toml").exists());
        for execution in doc["executions"].as_array().unwrap() {
            assert_eq!(execution["coverage"]["kind"], "started");
            assert_eq!(execution["summary"]["class"]["kind"], "exited_zero");
        }
    }
}

#[cfg(windows)]
#[test]
fn interactive_test_refuses_the_platform_before_admission() {
    let fixture = Fixture::new();
    fixture.write("problems/A/problem.toml", "schema = 1\n[problem]\nid = 'local:A'\nkind = 'interactive'\n[config]\nlanguage = 'python'\n[check]\nkind = 'interactive'\n[check.interactive]\nchecking = 'interactor'\ninteractor = { sources = ['main.py'], language = 'python', profile = 'testlib' }\n");
    let sequence = fs::read(fixture.path(".cpforge/job-seq")).unwrap();
    let output = fixture.run(&["--problem", "A", "test", "--json"]);
    assert_eq!(output.status.code(), Some(10), "{output:?}");
    let report = document(&output);
    assert_eq!(report["outcome"], "refused");
    assert_eq!(report["refusal"]["class"], "infrastructure");
    let message = "unsupported platform: build/test/run/cmd execution requires Linux or macOS";
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(message),
        "{output:?}"
    );
    fixture.no_admission(&sequence);
}
