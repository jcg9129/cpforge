//! Connected interactive judging through the public CLI on both Unix backends.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use cpf_fixture::harness::fixture_path;
use cpforge::report::{self as r, wire};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "cli-interactive-{}",
                cpforge::build::BuildId::generate().unwrap()
            ));
        fs::create_dir_all(&root).unwrap();
        let f = Self(cpforge::storage::paths::plain(
            &fs::canonicalize(root).unwrap(),
        ));
        f.write("user/cpforge/config.toml", "schema = 1\n");
        f.write(
            ".cpforge/job-seq",
            "schema = 1\nepoch = '0123456789abcdef0123456789abcdef'\nnext = '0'\n",
        );
        for name in ["main.sol", "interactor.int", "checker.chk", "validator.val"] {
            let destination = f.path(&format!("problems/A/{name}"));
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            fs::copy(fixture_path(), destination).unwrap();
        }
        f.write("problems/A/tests.toml", "schema = 1\n[[test]]\nid = 'a'\ninput = 'tests/a.in'\nanswer = 'tests/a.ans'\norigin = 'custom'\nenabled = true\n");
        f.write("problems/A/tests/a.in", "input\n");
        f.write("problems/A/tests/a.ans", "answer\n");
        f.language("echo", "accepted", "accepted", "");
        f.problem("interactor", "", "");
        f
    }
    fn markers(&self) -> PathBuf {
        self.0.with_extension("markers")
    }
    fn path(&self, relative: &str) -> PathBuf {
        relative.split('/').fold(self.0.clone(), |p, c| p.join(c))
    }
    fn write(&self, relative: &str, text: &str) {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn language(&self, solution: &str, interactor: &str, checker: &str, extra: &str) {
        let executable = serde_json::to_string(&fixture_path().to_string_lossy()).unwrap();
        self.write("cpforge.toml", &format!("schema = 1\n{extra}\n[languages.sol]\nextensions = ['sol']\nsources = ['main.sol']\nbuild = false\n[languages.sol.run]\nargv = [{executable}, 'session-solution', '{solution}']\ndeadline_s = '5s'\n[languages.int]\nextensions = ['int']\nbuild = false\n[languages.int.run]\nargv = [{executable}, 'judge', 'interactor', '{interactor}']\n[languages.chk]\nextensions = ['chk']\nbuild = false\n[languages.chk.run]\nargv = [{executable}, 'judge', 'simple', '{checker}']\n[languages.val]\nextensions = ['val']\nbuild = false\n[languages.val.run]\nargv = [{executable}, 'judge', 'validator', 'accepted']\n"));
    }
    fn problem(&self, checking: &str, check_extra: &str, settings: &str) {
        let checker = if checking == "interactor" {
            ""
        } else {
            "checker = { sources = ['checker.chk'], language = 'chk', profile = 'simple' }\n"
        };
        self.write("problems/A/problem.toml", &format!("schema = 1\n[problem]\nid = 'local:A'\nkind = 'interactive'\n[config]\nlanguage = 'sol'\n[check]\nkind = 'interactive'\n{checker}{check_extra}\n[check.interactive]\nchecking = '{checking}'\ninteractor = {{ sources = ['interactor.int'], language = 'int', profile = 'testlib' }}\n{settings}\n"));
    }
    fn testlib_interactor(&self, scenario: &str) {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("testlib");
        let compiled = Command::new(if cfg!(target_os = "macos") {
            "c++"
        } else {
            "g++"
        })
        .args(["-std=gnu++17", "-O0"])
        .arg(format!("-DCPF_SCENARIO=\"{scenario}\""))
        .arg("-I")
        .arg(&fixtures)
        .arg(fixtures.join("lifecycle.cpp"))
        .arg("-o")
        .arg(self.path("problems/A/interactor.int"))
        .output()
        .unwrap();
        assert!(compiled.status.success(), "{compiled:?}");
        let problem = fs::read_to_string(self.path("problems/A/problem.toml")).unwrap();
        self.write(
            "problems/A/problem.toml",
            &problem.replace(
                "sources = ['interactor.int'], language = 'int', profile = 'testlib'",
                "program = 'interactor.int', profile = 'testlib'",
            ),
        );
    }
    fn command(&self, args: &[&str], settings: &[(&str, &str)]) -> Command {
        self.command_for("A", args, settings)
    }
    fn command_for(&self, problem: &str, args: &[&str], settings: &[(&str, &str)]) -> Command {
        let stdout = self.path("stdout");
        let stderr = self.path("stderr");
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&self.0)
            .args(["--problem", problem])
            .args(args)
            .env("HOME", self.path("user"))
            .env("USERPROFILE", self.path("user"))
            .env("XDG_CONFIG_HOME", self.path("user"))
            .env("APPDATA", self.path("user"))
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .env_remove("CPF_HOOK_DEPTH")
            .env_remove("CPF_STORAGE_JUDGE_FAULT")
            .env_remove("CPF_STORAGE_SESSION_FAULT")
            .env_remove("CPF_SEED_SOLUTION")
            .env_remove("CPF_SEED_INTERACTOR")
            .envs(settings.iter().copied())
            .stdin(Stdio::null())
            .stdout(fs::File::create(&stdout).unwrap())
            .stderr(fs::File::create(&stderr).unwrap());
        command
    }
    fn run(&self, args: &[&str], settings: &[(&str, &str)]) -> Output {
        self.run_for("A", args, settings)
    }
    fn run_for(&self, problem: &str, args: &[&str], settings: &[(&str, &str)]) -> Output {
        let mut child = self.command_for(problem, args, settings).spawn().unwrap();
        let until = Instant::now() + Duration::from_secs(120);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                panic!("interactive CLI watchdog");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        Output {
            status,
            stdout: fs::read(self.path("stdout")).unwrap(),
            stderr: fs::read(self.path("stderr")).unwrap(),
        }
    }
    fn append(&self, path: &str, text: &str) {
        let mut content = fs::read_to_string(self.path(path)).unwrap();
        content.push_str(text);
        self.write(path, &content);
    }
    fn solution_language(&self, name: &str, mode: &str) {
        let executable = serde_json::to_string(&fixture_path().to_string_lossy()).unwrap();
        self.append("cpforge.toml", &format!("\n[languages.{name}]\nextensions = ['{name}']\nbuild = false\n[languages.{name}.run]\nargv = [{executable}, 'session-solution', '{mode}']\n"));
    }
    fn declare(&self, good: &[&str], bad: &[&str]) {
        let specs = |languages: &[&str]| {
            languages
                .iter()
                .map(|language| format!("{{ sources = ['main.sol'], language = '{language}' }}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        self.append(
            "problems/A/problem.toml",
            &format!(
                "\n[check.interactor_test]\ngood = [{}]\nbad = [{}]\n",
                specs(good),
                specs(bad)
            ),
        );
    }
    fn reports(&self) -> Vec<Value> {
        let Ok(entries) = fs::read_dir(self.path(".cpforge/runs")) else {
            return Vec::new();
        };
        let mut paths: Vec<_> = entries.map(|e| e.unwrap().path()).collect();
        paths.sort();
        paths
            .into_iter()
            .map(|path| {
                let bytes = fs::read(path.join("report.json")).unwrap();
                wire::read::read_document_kind(&bytes).unwrap();
                let report: Value = serde_json::from_slice(&bytes).unwrap();
                assert!(report["fact"].is_null(), "{report}");
                report
            })
            .collect()
    }
    fn interactor_test(&self, code: i32, args: &[&str], settings: &[(&str, &str)]) -> Output {
        let mut command = vec!["interactor-test"];
        command.extend_from_slice(args);
        let output = self.run(&command, settings);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        output
    }
    fn report(&self, code: i32, settings: &[(&str, &str)]) -> Value {
        let output = self.run(&["test", "--json"], settings);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        wire::read::read_document_kind(&output.stdout).unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["outcome"], "finished", "{report}");
        assert_eq!(report["result"]["pre_delivery_exit"]["code"], code);
        for test in report["tests"].as_array().unwrap() {
            assert!(test["check"].is_null(), "{test}");
            assert_eq!(test["diagnostic"], false);
            if test["session"].is_null() {
                continue;
            }
            let session = wire::read::read_session(&test["session"]).unwrap();
            assert!(session.facts.len() <= 17);
            assert!(wire::encode_session(&session).unwrap().len() <= 19_456);
            if matches!(session.decided_by, r::SessionDecision::Transferred { .. }) {
                assert_eq!(session.verdict, r::SessionVerdict::Cancelled);
                continue;
            }
            if session.persistent.is_some() {
                continue; // Persistent attribution is validated by the schema-2 reader.
            }
            let reduced = r::interactive::reduce(
                &session.facts,
                r::interactive::InteractiveAuthority {
                    checking: session.checking,
                    checker_profile: r::JudgeProfile::Simple,
                    early_reader_close: session.early_reader_close,
                },
                wire::read::read_check_config(&report["target"]["check"])
                    .unwrap()
                    .scoring,
            );
            assert_eq!(reduced.verdict, session.verdict, "{test}");
            assert_ne!(
                reduced.verdict,
                r::SessionVerdict::InternalPolicyError,
                "{test}"
            );
        }
        let job = report["job"]["dir"].as_str().unwrap();
        let persisted = fs::read(self.path(job).join("report.json")).unwrap();
        let mut document = report.clone();
        let persistence = document
            .as_object_mut()
            .unwrap()
            .remove("persistence")
            .unwrap();
        assert_eq!(
            persistence,
            serde_json::json!({
                "durability": "ok",
                "report": {"kind": "published", "path": format!("{job}/report.json")}
            })
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&persisted).unwrap(),
            document
        );
        report
    }
    fn run_path(&self, report: &Value, index: usize) -> PathBuf {
        self.path(report["job"]["dir"].as_str().unwrap())
            .join(report["executions"][index]["run"].as_str().unwrap())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
        let _ = fs::remove_dir_all(self.markers());
    }
}
fn verdict(report: &Value) -> &Value {
    &report["tests"][0]["verdict"]["kind"]
}

#[test]
fn persistent_configuration_is_inspectable_without_admitting_a_job() {
    for (setting, expected) in [
        ("", false),
        ("persistent = false", false),
        ("persistent = true", true),
    ] {
        let f = Fixture::new();
        f.problem("interactor", "", setting);
        let sequence = fs::read(f.path(".cpforge/job-seq")).unwrap();
        let output = f.run(&["config", "show", "--json"], &[]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            value["config"]["check"]["interactive"]["persistent"],
            expected
        );
        let output = f.run(&["config", "check"], &[]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(fs::read(f.path(".cpforge/job-seq")).unwrap(), sequence);
        assert!(!f.path(".cpforge/runs").exists());
    }
}

#[test]
fn persistent_command_restrictions_precede_admission() {
    for (args, code, message) in [
        (vec!["test", "--jobs", "2", "--json"], 2, "--jobs"),
        (
            vec![
                "test",
                "--replay-transcript",
                "20260101000000000-0123456789abcdef/a",
                "--json",
            ],
            7,
            "solution playback is unavailable for persistent sessions: a case depends on earlier cases",
        ),
        (vec!["cmd", "each", "--json"], 7, "for_each_test"),
        (vec!["stress", "--json"], 7, "persistent"),
    ] {
        let f = Fixture::new();
        f.problem(
            "interactor",
            if args[0] == "stress" {
                "answer = 'none'"
            } else {
                ""
            },
            "persistent = true",
        );
        if args[0] == "stress" {
            f.append("problems/A/problem.toml", "\n[stress]\ngenerator = { program = 'interactor.int' }\nbrute = { program = 'main.sol' }\n");
        }
        f.declare(&["sol"], &[]);
        f.append(
            "cpforge.toml",
            "\n[commands.each]\nargv = ['echo']\nfor_each_test = true\n",
        );
        let sequence = fs::read(f.path(".cpforge/job-seq")).unwrap();
        let output = f.run(&args, &[]);
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{output:?}"
        );
        assert_eq!(fs::read(f.path(".cpforge/job-seq")).unwrap(), sequence);
        assert!(!f.path(".cpforge/runs").exists());
    }
}

#[test]
fn persistent_false_keeps_fresh_pair_judging_available() {
    let f = Fixture::new();
    f.problem("interactor", "", "persistent = false");
    let report = f.report(0, &[]);
    assert_eq!(verdict(&report), "passed");
    assert_eq!(
        report["roles"][0]["provenance"]["header"],
        serde_json::json!({"kind": "not_identified", "reason": "none"})
    );
    assert!(
        !report["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["kind"] == "testlib_header")
    );
}

#[test]
fn interactive_build_and_building_commands_build_the_solution_target() {
    let f = Fixture::new();
    let executable = serde_json::to_string(&fixture_path().to_string_lossy()).unwrap();
    let workspace = fs::read_to_string(f.path("cpforge.toml"))
        .unwrap()
        .replacen("build = false", "artifacts = { file = 'solution' }", 1)
        .replacen(
            &format!("argv = [{executable}, 'session-solution'"),
            "argv = ['{artifact}', 'session-solution'",
            1,
        );
    f.write("cpforge.toml", &workspace);
    f.append("cpforge.toml", "\n[languages.sol.build]\nargv = ['sh', '-c', 'cp \"$1\" \"$2\" && chmod +x \"$2\"', 'sh', '{source}', '{artifact}']\n[commands.building]\nneeds_build = true\nargv = ['sh', '-c', 'printf built']\n");
    let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    f.write(
        "problems/A/problem.toml",
        &problem.replace(
            "sources = ['interactor.int'], language = 'int', profile = 'testlib'",
            "program = 'missing-interactor', profile = 'testlib'",
        ),
    );
    f.declare(&["sol"], &[]);
    for args in [vec!["build", "--json"], vec!["cmd", "building", "--json"]] {
        let output = f.run(&args, &[]);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        wire::read::read_document_kind(&output.stdout).unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["outcome"], "finished");
        assert_eq!(report["build"]["result"]["kind"], "succeeded");
        assert!(report["tests"].as_array().unwrap().is_empty());
        assert!(report["roles"].as_array().unwrap().is_empty());
    }
    let output = f.run(&["run"], &[]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
}

#[test]
fn real_testlib_adaptive_accept_reject_and_score() {
    // Compile the committed testlib fixtures with the platform's C++ compiler;
    // execution and role capture still go through cpf test.
    for (outcome, code, expected) in [(0, 0, "passed"), (1, 1, "wrong_answer"), (2, 1, "scored")] {
        let f = Fixture::new();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("testlib");
        let compiled = Command::new(if cfg!(target_os = "macos") {
            "c++"
        } else {
            "g++"
        })
        .arg("-std=gnu++17")
        .arg("-O0")
        .arg(format!("-DCPF_OUTCOME={outcome}"))
        .arg("-I")
        .arg(&fixtures)
        .arg(fixtures.join("adaptive.cpp"))
        .arg("-o")
        .arg(f.path("problems/A/interactor.int"))
        .output()
        .unwrap();
        assert!(compiled.status.success(), "{compiled:?}");
        f.language("guess", "accepted", "accepted", "");
        f.problem(
            "interactor",
            if outcome == 2 {
                "scoring = { points = true, scale = 1 }"
            } else {
                ""
            },
            "",
        );
        let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
        f.write(
            "problems/A/problem.toml",
            &problem.replace(
                "sources = ['interactor.int'], language = 'int', profile = 'testlib'",
                "program = 'interactor.int', profile = 'testlib'",
            ),
        );
        let report = f.report(code, &[]);
        assert_eq!(verdict(&report), expected);
        assert_eq!(report["tests"][0]["session"]["policy"], "interactive_v7");
        assert_eq!(report["tests"][0]["judges"][0]["role"], "interactor");
        if outcome == 2 {
            assert_eq!(report["tests"][0]["score"], "0.5");
        }
    }
}

#[test]
fn solution_tle_wins_over_the_interactors_later_eof_rejection() {
    for testlib in [false, true] {
        let f = Fixture::new();
        f.language("hold", "eof-wa", "accepted", "");
        if testlib {
            f.testlib_interactor("eof-wa");
        }
        let output = f.run(&["test", "--deadline", "150ms", "--json"], &[]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(verdict(&report), "wall_deadline");
        let facts = report["tests"][0]["session"]["facts"].as_array().unwrap();
        assert!(
            facts.iter().any(|f| f["kind"] == "validation_done"
                && f["outcome"]["result"]["fail"] == "wrong_answer"),
            "{report}"
        );
    }
}

#[test]
fn sigpipe_requires_the_early_reader_close_declaration() {
    for testlib in [false, true] {
        for (enabled, code, expected) in [(true, 0, "passed"), (false, 1, "signal")] {
            let f = Fixture::new();
            f.language("sigpipe", "accepted", "accepted", "");
            f.problem("interactor", "", &format!("early_reader_close = {enabled}"));
            if testlib {
                f.testlib_interactor("accepted");
            }
            let report = f.report(code, &[]);
            assert_eq!(verdict(&report), expected);
            assert_eq!(report["tests"][0]["session"]["sigpipe_normalised"], enabled);
        }
    }
}

#[test]
fn peer_allowance_each_way_and_idle_have_their_own_results() {
    for testlib in [false, true] {
        for (solution, interactor, code, expected, reason) in [
            (
                "hold",
                "immediate",
                1,
                "wall_deadline",
                "peer_allowance_expired",
            ),
            (
                "exchange-exit",
                "hold",
                5,
                "checker_failed",
                "peer_allowance_expired",
            ),
            ("hold", "hold-before-dialogue", 1, "idle", "idle"),
        ] {
            let f = Fixture::new();
            f.language(solution, interactor, "accepted", "");
            f.problem(
                "interactor",
                "",
                if reason == "idle" {
                    "idle_s = '1s'"
                } else {
                    "peer_allowance_s = '150ms'"
                },
            );
            if testlib {
                f.testlib_interactor(interactor);
            }
            let report = f.report(code, &[]);
            assert_eq!(verdict(&report), expected);
            assert!(
                report["tests"][0]["session"]["facts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|f| f["cause"]["kind"] == reason)
            );
            if reason == "idle" {
                assert_eq!(report["tests"][0]["session"]["idle"]["limit_us"], "1000000");
            }
            let human = f.run(&["test"], &[]);
            let stderr = String::from_utf8_lossy(&human.stderr);
            if solution == "hold" && reason != "idle" {
                assert!(
                    stderr.contains("did not exit after the interactor finished"),
                    "{stderr}"
                );
            }
            if reason == "idle" {
                assert!(stderr.contains("no successful forwarding"), "{stderr}");
            }
        }
    }
}

#[test]
fn direct_mode_has_unavailable_counters_and_refuses_an_idle_watchdog() {
    let f = Fixture::new();
    f.problem("interactor", "", "mode = 'direct'");
    let report = f.report(0, &[]);
    let session = &report["tests"][0]["session"];
    assert_eq!(session["mode"], "direct");
    assert_eq!(session["transcript"]["kind"], "unavailable");
    for direction in session["directions"].as_array().unwrap() {
        for key in [
            "read",
            "forwarded",
            "discarded_over_cap",
            "delivery_incomplete",
        ] {
            assert!(direction[key].is_null());
        }
    }
    f.problem("interactor", "", "mode = 'direct'\nidle_s = 1");
    let sequence = fs::read(f.path(".cpforge/job-seq")).unwrap();
    let refused = f.run(&["test", "--json"], &[]);
    assert_eq!(refused.status.code(), Some(7), "{refused:?}");
    assert_eq!(fs::read(f.path(".cpforge/job-seq")).unwrap(), sequence);
}

#[test]
fn solution_descriptors_are_not_terminals_and_waiting_consumes_its_deadline() {
    for mode in ["relay", "direct"] {
        let f = Fixture::new();
        f.problem("interactor", "", &format!("mode = '{mode}'"));
        let report = f.report(0, &[]);
        assert_eq!(
            fs::read_to_string(f.run_path(&report, 0).join("cwd").join("terminals.txt")).unwrap(),
            "[false, false, false]"
        );

        // S is blocked reading from I throughout its wall deadline. No relay
        // overhead or time spent waiting for I may be subtracted from it.
        f.language("echo", "hold-before-dialogue", "accepted", "");
        let output = f.run(&["test", "--deadline", "1s", "--json"], &[]);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        wire::read::read_document_kind(&output.stdout).unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(verdict(&report), "wall_deadline");
        let session = &report["tests"][0]["session"];
        assert_eq!(session["deadlines"]["solution_us"], "1000000");
        let elapsed = session["timing"]["elapsed_us"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap();
        assert!(elapsed >= 1_000_000, "{session}");
        for execution in report["executions"].as_array().unwrap() {
            let wall = execution["summary"]["timing"]["wall_us"]
                .as_str()
                .unwrap()
                .parse::<u64>()
                .unwrap();
            assert!(wall >= 1_000_000, "{execution}");
            // The session spans both processes and includes relay/wait time;
            // subtracting either role's wait would under-report its wall time.
            assert!(elapsed >= wall, "{session}: {execution}");
        }
        assert_eq!(report["executions"][0]["summary"]["deadline_us"], "1000000");
        assert!(
            session["facts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|fact| fact["kind"] == "stop_requested"
                    && fact["role"] == "solution"
                    && fact["cause"]["kind"] == "own_limit"
                    && fact["cause"]["limit"] == "wall"),
            "{session}"
        );
        assert_eq!(
            fs::read_to_string(f.run_path(&report, 0).join("cwd").join("terminals.txt")).unwrap(),
            "[false, false, false]"
        );
    }
}

#[test]
fn ordinary_sessions_draw_independent_seeds_for_every_test_and_role() {
    let f = Fixture::new();
    f.append("problems/A/tests.toml", "\n[[test]]\nid = 'b'\ninput = 'tests/b.in'\nanswer = 'tests/b.ans'\norigin = 'custom'\nenabled = true\n");
    f.write("problems/A/tests/b.in", "input\n");
    f.write("problems/A/tests/b.ans", "answer\n");
    f.problem("interactor", "", "solution_seed = 'env'");
    let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    f.write(
        "problems/A/problem.toml",
        &problem.replace("profile = 'testlib'", "profile = 'testlib', seed = 'env'"),
    );
    let mut draws = std::collections::BTreeSet::new();
    // Two jobs, each with two ordinary sessions and two independently seeded roles.
    for _ in 0..2 {
        let report = f.report(0, &[]);
        assert_eq!(report["tests"].as_array().unwrap().len(), 2);
        for test in report["tests"].as_array().unwrap() {
            let first = usize::try_from(test["executions"]["first"].as_u64().unwrap()).unwrap();
            for (offset, role) in ["solution", "interactor"].iter().enumerate() {
                let recorded = &test["session"]["seeds"][*role];
                assert_eq!(recorded["kind"], "env");
                let value = recorded["value"].as_str().unwrap();
                value.parse::<u64>().unwrap();
                assert!(draws.insert(value.to_owned()), "reused seed: {report}");
                assert_eq!(
                    fs::read_to_string(
                        f.run_path(&report, first + offset)
                            .join("cwd")
                            .join("received-seed.txt")
                    )
                    .unwrap(),
                    value
                );
            }
        }
    }
    assert_eq!(draws.len(), 8);
}

#[test]
fn seeds_are_private_and_the_effective_specs_preserve_wiring() {
    for seed in ["none", "env", "argv"] {
        let f = Fixture::new();
        f.language(
            "echo",
            if seed == "argv" {
                "seed-argv"
            } else {
                "accepted"
            },
            "accepted",
            "",
        );
        f.problem("interactor", "", "solution_seed = 'env'");
        f.write("problems/A/data/asset", "asset bytes\n");
        let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
        f.write(
            "problems/A/problem.toml",
            &problem.replace(
                "profile = 'testlib'",
                &format!("profile = 'testlib', seed = '{seed}', assets = ['data/asset']"),
            ),
        );
        let report = f.report(
            0,
            &[
                ("CPF_SEED_SOLUTION", "inherited-solution"),
                ("CPF_SEED_INTERACTOR", "inherited-interactor"),
            ],
        );
        let solution_dir = f.run_path(&report, 0);
        let interactor_dir = f.run_path(&report, 1);
        let solution: Value =
            serde_json::from_slice(&fs::read(solution_dir.join("spec.json")).unwrap()).unwrap();
        let interactor: Value =
            serde_json::from_slice(&fs::read(interactor_dir.join("spec.json")).unwrap()).unwrap();
        assert_eq!(solution["stdin"]["kind"], "connected");
        assert_eq!(solution["stdout"]["sink"]["kind"], "connected");
        assert_eq!(
            fs::read_to_string(solution_dir.join("cwd").join("descriptors.txt")).unwrap(),
            "[true, true]"
        );
        let solution_text = serde_json::to_string(&solution).unwrap();
        // The peer reference identifies the run, without handing S any path.
        assert!(!solution_text.contains(interactor_dir.to_str().unwrap()));
        for text in [
            solution_text,
            fs::read_to_string(solution_dir.join("cwd").join("argv.txt")).unwrap(),
            fs::read_to_string(solution_dir.join("cwd").join("environment.txt")).unwrap(),
        ] {
            assert!(!text.contains(interactor_dir.to_str().unwrap()));
            assert!(!text.contains("tests/a.in") && !text.contains("tests/a.ans"));
            assert!(!text.contains("inherited-solution") && !text.contains("inherited-interactor"));
        }
        let received_arguments =
            fs::read_to_string(interactor_dir.join("cwd").join("argv.txt")).unwrap();
        for name in ["input", "tout", "answer", "report"] {
            assert!(
                received_arguments
                    .contains(interactor_dir.join("cwd").join(name).to_str().unwrap())
            );
        }
        assert!(received_arguments.contains("-appes"));
        let argv = solution["args"].as_array().unwrap();
        assert_eq!(argv.len(), 2);
        assert_eq!(argv[0]["utf8"], "session-solution");
        assert_eq!(argv[1]["utf8"], "echo");
        let recorded = &report["tests"][0]["session"]["seeds"];
        assert_eq!(report["tests"][0]["session"]["mode"], "relay");
        assert_eq!(
            report["tests"][0]["session"]["deadlines"],
            serde_json::json!({
                "solution_us": "5000000", "interactor_us": "6000000", "session_us": "7000000",
                "peer_allowance_us": "1000000", "idle_us": null
            })
        );
        use sha2::{Digest, Sha256};
        assert_eq!(
            report["tests"][0]["answer_sha256"],
            format!("{:x}", Sha256::digest(b"answer\n"))
        );
        assert_eq!(
            fs::read(
                f.path(report["job"]["dir"].as_str().unwrap())
                    .join("inputs")
                    .join("a.ans")
            )
            .unwrap(),
            b"answer\n"
        );
        let mut content = Sha256::new();
        content.update(2_u64.to_le_bytes());
        for name in ["data/asset", "interactor.int"] {
            content.update((name.len() as u64).to_le_bytes());
            content.update(name.as_bytes());
            let bytes = fs::read(f.path(&format!("problems/A/{name}"))).unwrap();
            content.update((bytes.len() as u64).to_le_bytes());
            content.update(bytes);
        }
        let role = report["roles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|role| role["role"] == "interactor")
            .unwrap();
        assert_eq!(
            role["capture"]["content_sha256"],
            format!("{:x}", content.finalize())
        );
        let env_value = |spec: &Value, name: &str| {
            spec["env"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["name"]["utf8"] == name)
                .map(|e| e["value"]["utf8"].as_str().unwrap().to_owned())
        };
        assert_eq!(
            env_value(&solution, "CPF_SEED_SOLUTION"),
            recorded["solution"]["value"].as_str().map(str::to_owned)
        );
        assert!(env_value(&solution, "CPF_SEED_INTERACTOR").is_none());
        assert!(env_value(&interactor, "CPF_SEED_SOLUTION").is_none());
        assert_eq!(recorded["interactor"]["kind"], seed);
        let arguments = interactor["args"].as_array().unwrap();
        let fixed = if seed == "argv" {
            &arguments[..arguments.len() - 1]
        } else {
            arguments.as_slice()
        };
        for (argument, name) in fixed[fixed.len() - 5..]
            .iter()
            .zip(["input", "tout", "answer", "report", "-appes"])
        {
            let text = argument["utf8"].as_str().unwrap();
            if name == "-appes" {
                assert_eq!(text, name);
            } else {
                assert_eq!(Path::new(text), interactor_dir.join("cwd").join(name));
            }
        }
        if seed == "env" {
            assert_eq!(
                env_value(&interactor, "CPF_SEED_INTERACTOR"),
                recorded["interactor"]["value"].as_str().map(str::to_owned)
            );
        }
        if seed == "argv" {
            assert_eq!(
                arguments.last().unwrap()["utf8"],
                recorded["interactor"]["value"]
            );
        }
        for (index, directory) in [solution_dir, interactor_dir].iter().enumerate() {
            let record: Value =
                serde_json::from_slice(&fs::read(directory.join("record.json")).unwrap()).unwrap();
            assert_eq!(
                report["executions"][index]["spec"]["digest"],
                record["spec"]["digest"]
            );
            let spec = if index == 0 { &solution } else { &interactor };
            assert_eq!(
                report["executions"][index]["spec"]["digest"],
                persisted_spec_digest(spec)
            );
            let program = spec["program"]["utf8"].as_str().unwrap();
            let recorded_program = &report["executions"][index]["program"];
            assert_eq!(
                recorded_program["sha256"],
                format!("{:x}", Sha256::digest(program.as_bytes()))
            );
            assert_eq!(recorded_program["len"], program.len().to_string());
            assert!(program.starts_with(recorded_program["head"]["utf8"].as_str().unwrap()));
        }
    }
}

// Independently check E §2's binary digest against the persisted JSON fields.
// These fixture specs use UTF-8 paths and no file-based stage input/output.
fn persisted_spec_digest(spec: &Value) -> String {
    use sha2::{Digest, Sha256};
    fn blob(hash: &mut Sha256, bytes: &[u8]) {
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    fn text(hash: &mut Sha256, value: &Value) {
        blob(hash, value.as_str().unwrap().as_bytes());
    }
    fn number(value: &Value) -> u64 {
        value.as_str().unwrap().parse().unwrap()
    }
    let mut hash = Sha256::new();
    text(&mut hash, &spec["stage"]);
    text(&mut hash, &spec["program"]["utf8"]);
    let args = spec["args"].as_array().unwrap();
    hash.update((args.len() as u64).to_le_bytes());
    for arg in args {
        text(&mut hash, &arg["utf8"]);
    }
    text(&mut hash, &spec["cwd"]["utf8"]);
    let env = spec["env"].as_array().unwrap();
    hash.update((env.len() as u64).to_le_bytes());
    for entry in env {
        text(&mut hash, &entry["name"]["utf8"]);
        text(&mut hash, &entry["value"]["utf8"]);
    }
    assert_eq!(spec["stdin"]["kind"], "connected");
    blob(&mut hash, b"connected");
    text(&mut hash, &spec["stdin"]["peer"]);
    for name in ["stdout", "stderr"] {
        let stream = &spec[name];
        let sink = &stream["sink"];
        text(&mut hash, &sink["kind"]);
        if name == "stdout" {
            text(&mut hash, &sink["peer"]);
        } else {
            text(&mut hash, &sink["path"]["utf8"]);
        }
        hash.update(number(&stream["budget"]).to_le_bytes());
        text(&mut hash, &stream["on_exceed"]);
        hash.update([u8::from(stream["events"].as_bool().unwrap())]);
    }
    hash.update(number(&spec["wall_deadline_us"]).to_le_bytes());
    blob(&mut hash, b"some");
    text(&mut hash, &spec["deadline_group"]);
    let limits = spec["limits"].as_array().unwrap();
    hash.update((limits.len() as u64).to_le_bytes());
    for limit in limits {
        text(&mut hash, &limit["kind"]);
        hash.update(number(&limit["bytes"]).to_le_bytes());
    }
    let measures = spec["measure"].as_array().unwrap();
    hash.update((measures.len() as u64).to_le_bytes());
    for measure in measures {
        text(&mut hash, measure);
    }
    for key in ["stage_input", "output_file"] {
        assert!(spec[key].is_null());
        blob(&mut hash, b"none");
    }
    if spec.get("os").is_some() {
        for key in ["os", "arch"] {
            text(&mut hash, &spec[key]);
        }
    }
    format!("{:x}", hash.finalize())
}

#[test]
fn follow_up_checker_failure_retains_the_entire_session_evidence() {
    for (checker, code) in [("wa", 1), ("accepted", 0)] {
        let f = Fixture::new();
        f.language("echo", "accepted", checker, "");
        let config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
        f.write(
            "cpforge.toml",
            &config.replace("'judge', 'simple'", "'judge', 'checker'"),
        );
        f.problem("interactor+checker", "", "");
        let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
        f.write(
            "problems/A/problem.toml",
            &problem.replace("profile = 'simple'", "profile = 'testlib'"),
        );
        let report = f.report(code, &[]);
        let job = f.path(report["job"]["dir"].as_str().unwrap());
        assert_eq!(
            fs::read(job.join("inputs").join("a.in")).unwrap(),
            b"input\n"
        );
        assert_eq!(
            fs::read(job.join("inputs").join("a.ans")).unwrap(),
            b"answer\n"
        );
        let interactor = f.run_path(&report, 1);
        let tout = interactor.join("judge").join("tout");
        assert_eq!(tout.exists(), code != 0);
        if code != 0 {
            assert_eq!(fs::read(&tout).unwrap(), b"session-output\n");
        }
        assert_eq!(interactor.join("transcript").exists(), code != 0);
        if code == 0 {
            assert_eq!(
                report["tests"][0]["session"]["transcript"]["kind"],
                "removed"
            );
        }
        for (index, role, scenario, outcome) in [
            (1, "interactor", "accepted", "accepted"),
            (
                2,
                "checker",
                checker,
                if code == 0 {
                    "accepted"
                } else {
                    "wrong-answer"
                },
            ),
        ] {
            let directory = f.run_path(&report, index);
            assert_eq!(
                fs::read(directory.join("judge").join("report")).unwrap(),
                format!("<result outcome='{outcome}'/>").as_bytes()
            );
            assert_eq!(
                fs::read(directory.join("out").join("stderr")).unwrap(),
                format!("judge fixture: {role} {scenario}\n").as_bytes()
            );
        }
    }
}

#[test]
fn transcripts_are_removed_for_success_and_kept_for_failure_and_gaps() {
    for (scenario, code, expected) in [
        ("accepted", 0, "removed"),
        ("wa", 1, "complete"),
        ("chatty-wa", 1, "gapped"),
    ] {
        let f = Fixture::new();
        f.language("echo", scenario, "accepted", "");
        let report = f.report(code, &[]);
        let transcript = &report["tests"][0]["session"]["transcript"];
        assert_eq!(transcript["kind"], expected, "{report}");
        assert_eq!(
            transcript["format"],
            if expected == "removed" {
                Value::Null
            } else {
                Value::from(2)
            }
        );
        let directory = f.run_path(&report, 1).join("transcript");
        assert_eq!(directory.exists(), code != 0);
        let record: Value =
            serde_json::from_slice(&fs::read(f.run_path(&report, 1).join("record.json")).unwrap())
                .unwrap();
        assert_eq!(record["transcript"]["format"], 2);
        assert_eq!(
            record["transcript"]["kind"],
            if expected == "removed" {
                "complete"
            } else {
                expected
            }
        );
        if expected == "gapped" {
            assert_eq!(record["transcript"], *transcript);
            let mut records = 0;
            let mut bytes = 0;
            let mut gaps = 0;
            let meta: Value =
                serde_json::from_slice(&fs::read(directory.join("meta.json")).unwrap()).unwrap();
            assert_eq!(meta["complete"], false);
            for (name, counter) in [("s_to_i.bin", "s_read"), ("i_to_s.bin", "i_read")] {
                let retained = fs::metadata(directory.join(name)).unwrap().len();
                // Read counters in meta cover retained files. The report's
                // dialogue counters retain total live transport observations.
                assert_eq!(meta[counter], retained.to_string());
            }
            let directions = report["tests"][0]["session"]["directions"]
                .as_array()
                .unwrap();
            for (direction, name) in directions.iter().zip(["s_to_i.bin", "i_to_s.bin"]) {
                bytes += direction["read"].as_str().unwrap().parse::<u64>().unwrap()
                    - fs::metadata(directory.join(name)).unwrap().len();
            }
            for line in fs::read_to_string(directory.join("events.jsonl"))
                .unwrap()
                .lines()
            {
                assert!(line.len() < 512);
                let entry: Value = serde_json::from_str(line).unwrap();
                if entry["kind"] == "gap" {
                    records += entry["records"].as_str().unwrap().parse::<u64>().unwrap();
                    gaps += 1;
                }
            }
            assert_eq!(transcript["dropped_records"], records.to_string());
            assert_eq!(transcript["dropped_bytes"], bytes.to_string());
            assert!(transcript["gaps"].as_u64().unwrap() >= gaps);
        }
    }
}

#[test]
fn tout_is_validated_and_the_follow_up_checker_gets_its_private_copy() {
    for checking in ["interactor", "checker", "interactor+checker"] {
        for (scenario, reason) in [
            ("deleted", "tout_missing"),
            ("overflow", "tout_too_large"),
            ("symlink", "tout_not_regular"),
            ("unreadable", "tout_unreadable"),
        ] {
            let f = Fixture::new();
            f.language("echo", scenario, "accepted", "");
            f.problem(checking, "", "");
            let report = f.report(5, &[]);
            let session = &report["tests"][0]["session"];
            assert_eq!(session["verdict"]["class"], "artefact_invalid");
            assert_eq!(session["verdict"]["reason"], reason);
            assert_eq!(session["verdict"]["role"], "interactor");
            assert!(
                !session["facts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|f| f["kind"] == "infrastructure")
            );
            if checking != "interactor" {
                assert_eq!(
                    report["executions"][2]["coverage"]["reason"],
                    "not_eligible"
                );
            } else {
                assert_eq!(report["executions"].as_array().unwrap().len(), 2);
            }
        }
    }
    for checking in ["checker", "interactor+checker"] {
        let f = Fixture::new();
        f.problem(checking, "", "");
        let report = f.report(0, &[]);
        assert_eq!(report["tests"][0]["judges"][1]["result"]["kind"], "passed");
        assert!(
            f.run_path(&report, 1)
                .join("judge")
                .join("report")
                .is_file()
        );
    }
}

#[test]
fn extraction_precedes_cwd_clear_and_validation_precedes_pair_admission() {
    for checking in ["interactor", "checker"] {
        let f = Fixture::new();
        f.language("echo", "large", "accepted", "[retention]\ncwd_bytes = 1\n");
        f.problem(checking, "", "");
        let report = f.report(0, &[]);
        assert_eq!(verdict(&report), "passed");
        assert!(
            report["executions"][1]["summary"]["notes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n == "cwd_overflow")
        );
    }
    let f = Fixture::new();
    f.problem(
        "interactor",
        "validator = { sources = ['validator.val'], language = 'val', profile = 'simple' }",
        "",
    );
    let config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
    f.write(
        "cpforge.toml",
        &config.replace("'validator', 'accepted'", "'validator', 'invalid'"),
    );
    let report = f.report(5, &[]);
    assert_eq!(report["tests"][0]["validation"]["outcome"], "invalid");
    for index in [1, 2] {
        assert_eq!(
            report["executions"][index]["coverage"]["reason"],
            "input_not_validated"
        );
    }
    assert!(report["tests"][0]["session"].is_null());
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn cleanup_uncertainty_and_extraction_faults_reach_the_cli_report() {
    for fault in [
        "interactor_cleanup_unverified",
        "checker_cleanup_unverified",
    ] {
        let f = Fixture::new();
        f.problem("checker", "", "");
        let report = f.report(4, &[("CPF_STORAGE_SESSION_FAULT", fault)]);
        assert_eq!(verdict(&report), "unchecked");
        assert!(
            !report["tests"][0]["session"]["facts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["kind"] == "authority_complete")
        );
        if fault.starts_with("interactor") {
            assert!(!f.run_path(&report, 1).join("judge").exists());
        }
    }
    for (checking, fault, session_fault, code, suppressed) in [
        ("interactor", "tout_reserve", "", 10, 0),
        ("checker", "report_write", "", 10, 0),
        ("checker", "report_write", "cancel_before_checker", 6, 0),
        ("checker", "checker_report_write", "", 10, 0),
        (
            "interactor",
            "tout_reserve",
            "solution_cleanup_incomplete",
            10,
            1,
        ),
    ] {
        let f = Fixture::new();
        f.problem(checking, "", "");
        let report = f.report(
            code,
            &[
                ("CPF_STORAGE_JUDGE_FAULT", fault),
                ("CPF_STORAGE_SESSION_FAULT", session_fault),
            ],
        );
        let session = &report["tests"][0]["session"];
        assert_eq!(session["verdict"]["kind"], "infrastructure");
        let facts = session["facts"].as_array().unwrap();
        assert!(!facts.iter().any(|f| f["kind"] == "authority_complete"));
        let infrastructure: Vec<_> = facts
            .iter()
            .filter(|f| f["kind"] == "infrastructure")
            .collect();
        assert_eq!(infrastructure.len(), 1);
        assert_eq!(infrastructure[0]["suppressed"], suppressed);
        if checking == "checker" {
            if fault == "checker_report_write" {
                assert_eq!(report["executions"][2]["coverage"]["kind"], "started");
            } else {
                assert_eq!(
                    report["executions"][2]["coverage"]["reason"],
                    if session_fault.is_empty() {
                        "not_eligible"
                    } else {
                        "cancelled"
                    }
                );
            }
        }
    }
}

#[test]
fn each_test_gets_a_fresh_pair_and_a_private_answer_copy() {
    let f = Fixture::new();
    let mut catalog = fs::read_to_string(f.path("problems/A/tests.toml")).unwrap();
    catalog.push_str("\n[[test]]\nid = 'b'\ninput = 'tests/b.in'\nanswer = 'tests/b.ans'\norigin = 'custom'\nenabled = true\n");
    f.write("problems/A/tests.toml", &catalog);
    f.write("problems/A/tests/b.in", "input\n");
    f.write("problems/A/tests/b.ans", "answer\n");
    f.problem(
        "checker",
        "validator = { sources = ['validator.val'], language = 'val', profile = 'simple' }",
        "",
    );
    let report = f.report(0, &[]);
    let tests = report["tests"].as_array().unwrap();
    assert_eq!(tests.len(), 2);
    assert_eq!(report["executions"].as_array().unwrap().len(), 8);
    for test in tests {
        assert_eq!(test["verdict"]["kind"], "passed");
        assert_eq!(test["validation"]["outcome"], "valid");
        assert_eq!(test["session"]["transcript"]["kind"], "removed");
        assert_eq!(test["executions"]["count"], 4);
        for judge in test["judges"].as_array().unwrap() {
            assert_eq!(judge["result"]["kind"], "passed");
        }
        let first = usize::try_from(test["executions"]["first"].as_u64().unwrap()).unwrap();
        for execution in &report["executions"].as_array().unwrap()[first..first + 4] {
            assert_eq!(execution["coverage"]["kind"], "started");
        }
        let checker = f.run_path(&report, first + 3);
        let spec: Value =
            serde_json::from_slice(&fs::read(checker.join("spec.json")).unwrap()).unwrap();
        let args = spec["args"].as_array().unwrap();
        for (arg, name) in args[args.len() - 3..]
            .iter()
            .zip(["input", "output", "answer"])
        {
            assert_eq!(
                Path::new(arg["utf8"].as_str().unwrap()),
                checker.join("cwd").join(name)
            );
        }
    }
    let ids: std::collections::BTreeSet<_> = report["executions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["run"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 8);
}

#[test]
fn a_failed_interactor_build_skips_the_pair() {
    let f = Fixture::new();
    let mut config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
    config.push_str("\n[languages.failing]\nextensions = ['fail']\nartifacts = { file = 'judge' }\n[languages.failing.build]\nargv = ['sh', '-c', 'exit 1']\n[languages.failing.run]\nargv = ['{artifact}']\n");
    f.write("cpforge.toml", &config);
    let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    f.write(
        "problems/A/problem.toml",
        &problem.replace("language = 'int'", "language = 'failing'"),
    );
    let report = f.report(3, &[]);
    assert_eq!(verdict(&report), "not_run");
    assert_eq!(
        report["tests"][0]["verdict"]["reason"],
        "build_not_succeeded"
    );
    assert!(report["tests"][0]["session"].is_null());
    for execution in &report["executions"].as_array().unwrap()[1..] {
        assert_eq!(execution["coverage"]["kind"], "skipped");
        assert_eq!(execution["coverage"]["reason"], "build_not_succeeded");
        assert!(execution["run"].is_null());
    }
}

#[test]
fn declared_expectations_run_good_then_bad_without_facts_or_hooks() {
    let f = Fixture::new();
    f.solution_language("bad", "exchange-hold");
    f.append("cpforge.toml", "\n[commands.h]\nargv = ['sh', '-c', 'touch \"$1/hook-ran\"', 'sh', '{workspace}']\n[hooks]\nafter_test = ['h']\n");
    let root = serde_json::to_string(f.0.to_str().unwrap()).unwrap();
    f.write(
        "user/cpforge/config.toml",
        &format!("schema = 1\n[hooks]\nenabled = true\ntrusted_workspaces = [{root}]\n"),
    );
    f.problem("interactor", "", "peer_allowance_s = '100ms'");
    f.declare(&["sol", "sol"], &["bad"]);
    let output = f.interactor_test(0, &[], &[]);
    let reports = f.reports();
    assert_eq!(reports.len(), 3);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut previous = 0;
    for (report, name) in reports.iter().zip(["good-1", "good-2", "bad-1"]) {
        assert_eq!(report["target"]["name"], name);
        assert!(report["fact"].is_null(), "{report}");
        assert_eq!(report["hooks"], serde_json::json!([]));
        assert_eq!(report["result"]["counts"]["hooks"]["planned"], 0);
        let position = stderr.find(report["job"]["id"].as_str().unwrap()).unwrap();
        assert!(position >= previous, "{stderr}");
        previous = position;
    }
    assert_eq!(reports[0]["result"]["verdict"], "passed");
    assert_eq!(reports[2]["result"]["verdict"], "wall_deadline");
    assert!(
        stderr.contains("3 met, 0 contradicted, 0 not decided, 0 not run"),
        "{stderr}"
    );
    assert!(!f.path("hook-ran").exists());
    assert!(!f.path("problems/A/hook-ran").exists());
    assert!(!f.path(".cpforge/facts").exists());
}

#[test]
fn declared_good_uses_per_test_full_credit_with_partial_groups() {
    let f = Fixture::new();
    f.problem(
        "interactor",
        "scoring={points=true,scale=3,aggregation='groups'}",
        "",
    );
    f.append("problems/A/tests.toml", "\n[[test]]\nid='b'\ninput='tests/b.in'\nanswer='tests/b.ans'\norigin='custom'\nenabled=true\n");
    f.write("problems/A/tests/b.in", "input\n");
    f.write("problems/A/tests/b.ans", "answer\n");
    f.append("problems/A/problem.toml", "\n[[check.groups]]\nname='a'\npoints=1\ntests=['a']\n[[check.groups]]\nname='b'\npoints=2\ntests=['b']\nrequires=['a']\n");
    f.declare(&["sol"], &[]);
    let output = f.interactor_test(0, &["--case", "b"], &[]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("expectation met"));
    let reports = f.reports();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0]["tests"][0]["score"], "3");
    assert_eq!(reports[0]["result"]["score"]["kind"], "incomplete");
    assert_eq!(reports[0]["result"]["score"]["selection"], "partial");
    assert_eq!(reports[0]["result"]["pre_delivery_exit"]["code"], 1);
}

#[test]
fn contradicted_expectations_do_not_stop_later_solutions() {
    // A passing bad solution contradicts its declaration; a failing good
    // solution does too. Neither is an inability to judge.
    for interactor in ["accepted", "wa"] {
        let f = Fixture::new();
        f.language("echo", interactor, "accepted", "");
        f.declare(&["sol", "sol"], &["sol"]);
        let output = f.interactor_test(1, &[], &[]);
        assert_eq!(f.reports().len(), 3);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("expectation contradicted"), "{stderr}");
        assert!(stderr.contains("0 not run"), "{stderr}");
    }
}

#[test]
fn full_and_partial_scores_decide_declared_expectations() {
    for (interactor, good, bad, code, full) in [
        ("points", &["sol"][..], &[][..], 1, false),
        ("points", &[][..], &["sol"][..], 0, false),
        ("accepted", &["sol"][..], &[][..], 0, true),
        ("accepted", &[][..], &["sol"][..], 1, true),
    ] {
        let f = Fixture::new();
        f.language("echo", interactor, "accepted", "");
        f.problem("interactor", "scoring = { points = true, scale = 1 }", "");
        f.declare(good, bad);
        f.interactor_test(code, &[], &[]);
        assert_eq!(f.reports()[0]["result"]["verdict"], "scored");
        assert_eq!(f.reports()[0]["result"]["score"]["full"], full);
    }
}

#[test]
fn no_tests_leave_both_kinds_of_expectation_undecided() {
    let f = Fixture::new();
    f.write("problems/A/tests.toml", "schema = 1\n");
    f.declare(&["sol"], &["sol"]);
    let output = f.interactor_test(4, &[], &[]);
    assert_eq!(f.reports().len(), 2);
    assert!(
        f.reports()
            .iter()
            .all(|r| r["result"]["verdict"] == "no_tests")
    );
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("0 met, 0 contradicted, 2 not decided, 0 not run")
    );
}

#[test]
fn checker_and_build_failures_stop_before_later_admissions() {
    for (scenario, code) in [("fail", 5), ("build", 3)] {
        let f = Fixture::new();
        f.language(
            "echo",
            if scenario == "build" {
                "accepted"
            } else {
                scenario
            },
            "accepted",
            "",
        );
        if scenario == "build" {
            f.append("cpforge.toml", "\n[languages.failing]\nextensions = ['fail']\nartifacts = { file = 'program' }\n[languages.failing.build]\nargv = ['sh', '-c', 'exit 1']\n[languages.failing.run]\nargv = ['{artifact}']\n");
        }
        f.declare(
            &[
                if scenario == "build" {
                    "failing"
                } else {
                    "sol"
                },
                "sol",
            ],
            &["sol"],
        );
        let output = f.interactor_test(code, &[], &[]);
        assert_eq!(f.reports().len(), 1);
        assert_eq!(
            f.reports()[0]["result"]["verdict"],
            if scenario == "build" {
                "build_failed"
            } else {
                "checker_failed"
            }
        );
        assert_eq!(fs::read_dir(f.path(".cpforge/runs")).unwrap().count(), 1);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("good 2: not run"), "{stderr}");
        assert!(stderr.contains("bad 1: not run"), "{stderr}");
        assert!(stderr.contains("2 not run"), "{stderr}");
    }
}

#[test]
fn declaration_and_effective_profile_errors_precede_any_job() {
    for scenario in ["missing", "empty", "kind", "raw", "later-profile"] {
        let f = Fixture::new();
        match scenario {
            "empty" => f.declare(&[], &[]),
            "kind" => f.write("problems/A/problem.toml", "schema = 1\n[problem]\nid = 'local:A'\nkind = 'batch'\n[config]\nlanguage = 'sol'\n"),
            "raw" => f.append("problems/A/problem.toml", "\n[check.interactor_test]\ngood = 'invalid'\n"),
            "later-profile" => {
                f.append("cpforge.toml", "\n[languages.sol.profiles.p.run]\ndeadline_s = '1s'\n");
                f.declare(&["sol"], &["int"]);
            }
            _ => {}
        }
        let sequence = fs::read(f.path(".cpforge/job-seq")).unwrap();
        f.interactor_test(
            7,
            if scenario == "later-profile" {
                &["--profile", "p"]
            } else {
                &[]
            },
            &[],
        );
        assert_eq!(fs::read(f.path(".cpforge/job-seq")).unwrap(), sequence);
        assert!(!f.path(".cpforge/runs").exists());
    }
}

#[test]
fn missing_selected_case_is_a_workspace_error_without_admission() {
    let f = Fixture::new();
    f.declare(&["sol"], &[]);
    let sequence = fs::read(f.path(".cpforge/job-seq")).unwrap();
    f.interactor_test(8, &["--case", "absent"], &[]);
    assert_eq!(fs::read(f.path(".cpforge/job-seq")).unwrap(), sequence);
    assert!(!f.path(".cpforge/runs").exists());
}

#[test]
fn declared_targets_need_no_workspace_solution_or_default_language() {
    let f = Fixture::new();
    let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    f.write(
        "problems/A/problem.toml",
        &problem.replace("[config]\nlanguage = 'sol'\n", ""),
    );
    f.declare(&["sol"], &[]);
    f.interactor_test(0, &[], &[]);
    assert_eq!(f.reports()[0]["target"]["name"], "good-1");
}

#[test]
fn a_later_build_failure_overrides_an_earlier_contradicted_expectation() {
    let f = Fixture::new();
    f.language("exchange-hold", "accepted", "accepted", "");
    f.problem("interactor", "", "peer_allowance_s = '100ms'");
    f.append("cpforge.toml", "\n[languages.failing]\nextensions = ['fail']\nartifacts = { file = 'program' }\n[languages.failing.build]\nargv = ['sh', '-c', 'exit 1']\n[languages.failing.run]\nargv = ['{artifact}']\n");
    f.declare(&["sol", "failing", "sol"], &[]);
    let output = f.interactor_test(3, &[], &[]);
    let reports = f.reports();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0]["result"]["verdict"], "wall_deadline");
    assert_eq!(reports[1]["result"]["verdict"], "build_failed");
    assert!(String::from_utf8_lossy(&output.stderr).contains("good 3: not run"));
}

#[test]
fn declared_solutions_share_test_selection_profile_deadline_and_seeds() {
    let f = Fixture::new();
    f.append(
        "cpforge.toml",
        "\n[languages.sol.profiles.p.run]\ndeadline_s = '3s'\n",
    );
    f.append("problems/A/tests.toml", "\n[[test]]\nid = 'b'\ninput = 'tests/b.in'\nanswer = 'tests/b.ans'\norigin = 'custom'\nenabled = false\n");
    f.write("problems/A/tests/b.in", "input\n");
    f.write("problems/A/tests/b.ans", "answer\n");
    f.problem(
        "interactor",
        "display = 'judge-cf'",
        "solution_seed = 'env'\ninteractor_allowance_s = '200ms'",
    );
    let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    f.write(
        "problems/A/problem.toml",
        &problem.replace("profile = 'testlib'", "profile = 'testlib', seed = 'env'"),
    );
    f.declare(&["sol", "sol"], &[]);
    f.interactor_test(
        0,
        &["--case", "b", "--profile", "p", "--deadline", "2s"],
        &[],
    );
    for report in f.reports() {
        assert_eq!(report["tests"].as_array().unwrap().len(), 1);
        assert_eq!(report["tests"][0]["id"], "b");
        assert_eq!(report["target"]["profile"], "p");
        assert_eq!(report["target"]["check"]["display"], "judge_cf");
        let session = &report["tests"][0]["session"];
        assert_eq!(session["deadlines"]["solution_us"], "2000000");
        assert_eq!(session["deadlines"]["interactor_us"], "2200000");
        assert_eq!(session["seeds"]["solution"]["kind"], "env");
        assert_eq!(session["seeds"]["interactor"]["kind"], "env");
    }
    let f = Fixture::new();
    f.language("exchange-hold", "accepted", "accepted", "");
    f.declare(&["sol"], &[]);
    f.interactor_test(1, &["--deadline", "150ms"], &[]);
    assert_eq!(
        f.reports()[0]["tests"][0]["verdict"]["kind"],
        "wall_deadline"
    );
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn undecided_cleanup_and_unobservable_sessions_use_command_status_precedence() {
    // Cover a solution waiting for EOF and one exiting after its response.
    for (solution, good) in [
        ("echo", true),
        ("echo", false),
        ("exchange-exit", true),
        ("exchange-exit", false),
    ] {
        let f = Fixture::new();
        f.language(solution, "accepted", "accepted", "");
        f.declare(
            if good { &["sol"] } else { &[] },
            if good { &[] } else { &["sol"] },
        );
        f.interactor_test(
            4,
            &[],
            &[("CPF_STORAGE_SESSION_FAULT", "interactor_cleanup_unverified")],
        );
        let reports = f.reports();
        let test = &reports[0]["tests"][0];
        assert_eq!(test["verdict"], serde_json::json!({"kind": "unchecked"}));
        // The reason belongs to the session verdict, not the test projection (§4.6).
        let session = &test["session"];
        assert_eq!(
            session["verdict"],
            serde_json::json!({"kind": "unchecked", "reason": "checking_unverified"})
        );
        let facts = session["facts"].as_array().unwrap();
        assert!(facts.iter().any(|fact| fact["kind"] == "cleanup_result"
            && fact["role"] == "interactor"
            && fact["cleanup"]["kind"] == "unverified"));
        assert!(facts.iter().any(|fact| fact["kind"] == "validation_done"
            && fact["role"] == "interactor"
            && fact["outcome"]["kind"] == "unverified"));
        assert!(
            !facts
                .iter()
                .any(|fact| fact["kind"] == "authority_complete")
        );
    }
    let f = Fixture::new();
    f.declare(&["sol", "sol"], &["sol"]);
    f.interactor_test(10, &[], &[("CPF_STORAGE_JUDGE_FAULT", "tout_reserve")]);
    assert_eq!(f.reports().len(), 1);
    assert_eq!(f.reports()[0]["result"]["verdict"], "infrastructure");

    let f = Fixture::new();
    f.problem("checker", "", "");
    f.declare(&["sol", "sol"], &[]);
    let output = f.interactor_test(
        6,
        &[],
        &[("CPF_STORAGE_SESSION_FAULT", "cancel_before_checker")],
    );
    assert_eq!(f.reports().len(), 1);
    assert!(String::from_utf8_lossy(&output.stderr).contains("good 2: not run"));
}

#[test]
fn cancellation_in_a_later_solution_lists_the_rest_and_reraises_the_signal() {
    use std::os::unix::process::ExitStatusExt;
    for signal in [libc::SIGINT, libc::SIGTERM] {
        let f = Fixture::new();
        // The old marker/poll/kill sequence could run after the later job's
        // ordinary deadline and F, when normal exit is allowed (R §5.3).
        // Have the later solution send the real OS signal as it starts.
        f.solution_language(
            "slow",
            if signal == libc::SIGINT {
                "cancel-parent-int"
            } else {
                "cancel-parent-term"
            },
        );
        f.declare(&["sol", "slow"], &["sol"]);
        let mut child = f.command(&["interactor-test"], &[]).spawn().unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                panic!("interactor-test cancellation watchdog");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let stderr = fs::read_to_string(f.path("stderr")).unwrap();
        assert_eq!(
            status.signal(),
            Some(signal),
            "status={status}, stderr={stderr}"
        );
        let reports = f.reports();
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0]["result"]["verdict"], "passed");
        let (code, reraise) = if signal == libc::SIGINT {
            (130, "sigint")
        } else {
            (143, "sigterm")
        };
        assert_eq!(
            reports[1]["result"]["pre_delivery_exit"],
            serde_json::json!({"code": code, "reraise": reraise})
        );
        assert!(stderr.contains("bad 1: not run"), "{stderr}");
        assert!(stderr.contains("interactor-test:"), "{stderr}");
    }
}

#[path = "cli_interactive/rerun.rs"]
mod rerun;

#[path = "cli_interactive/transcript_source.rs"]
mod transcript_source;

#[path = "cli_interactive/playback.rs"]
mod playback;

#[path = "cli_interactive/interactor_playback.rs"]
mod interactor_playback;

#[path = "cli_interactive/persistent.rs"]
mod persistent;

#[test]
fn judge_time_does_not_change_interactor_or_checker_deadlines() {
    for (time, solution_us) in [(1000, "1000000"), (8000, "8000000")] {
        let f = Fixture::new();
        f.problem("interactor+checker", "", "interactor_allowance_s = '200ms'");
        f.append(
            "problems/A/problem.toml",
            &format!("\n[problem.limits]\ntime_ms={time}\n"),
        );
        f.append(
            "problems/A/problem.toml",
            "\n[config.judge_limits]\ntime='enforce'\nmemory='off'\n",
        );
        let report = f.report(0, &[]);
        let deadlines = &report["tests"][0]["session"]["deadlines"];
        assert_eq!(deadlines["solution_us"], solution_us);
        assert_eq!(deadlines["interactor_us"], "5200000");
        assert_eq!(report["target"]["judge_limits"]["local_deadline_ms"], 5000);
        for run in report["executions"].as_array().unwrap() {
            if run["stage"] == "interactor" || run["stage"] == "checker" {
                assert_eq!(run["over_judge"], serde_json::json!([]));
                assert_eq!(run["summary"]["limits"], serde_json::json!([]));
            }
            if run["stage"] == "checker" {
                assert_eq!(run["summary"]["deadline_us"], "10000000");
            }
        }
    }
}
