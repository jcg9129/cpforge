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
    fn run(&self, args: &[&str], settings: &[(&str, &str)]) -> Output {
        let stdout = self.path("stdout");
        let stderr = self.path("stderr");
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&self.0)
            .args(["--problem", "A"])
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
        let mut child = command.spawn().unwrap();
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
            stdout: fs::read(stdout).unwrap(),
            stderr: fs::read(stderr).unwrap(),
        }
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
    }
}
fn verdict(report: &Value) -> &Value {
    &report["tests"][0]["verdict"]["kind"]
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
    let f = Fixture::new();
    f.language("hold", "eof-wa", "accepted", "");
    let output = f.run(&["test", "--deadline", "150ms", "--json"], &[]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(verdict(&report), "wall_deadline");
    let facts = report["tests"][0]["session"]["facts"].as_array().unwrap();
    assert!(
        facts
            .iter()
            .any(|f| f["kind"] == "validation_done"
                && f["outcome"]["result"]["fail"] == "wrong_answer"),
        "{report}"
    );
}

#[test]
fn sigpipe_requires_the_early_reader_close_declaration() {
    for (enabled, code, expected) in [(true, 0, "passed"), (false, 1, "signal")] {
        let f = Fixture::new();
        f.language("sigpipe", "accepted", "accepted", "");
        f.problem("interactor", "", &format!("early_reader_close = {enabled}"));
        let report = f.report(code, &[]);
        assert_eq!(verdict(&report), expected);
        assert_eq!(report["tests"][0]["session"]["sigpipe_normalised"], enabled);
    }
}

#[test]
fn peer_allowance_each_way_and_idle_have_their_own_results() {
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
        let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
        f.write(
            "problems/A/problem.toml",
            &problem.replace(
                "profile = 'testlib'",
                &format!("profile = 'testlib', seed = '{seed}'"),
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
        let directory = f.run_path(&report, 1).join("transcript");
        assert_eq!(directory.exists(), code != 0);
        if expected == "gapped" {
            let mut records = 0;
            let mut bytes = 0;
            let mut gaps = 0;
            for name in ["s2i.jsonl", "i2s.jsonl"] {
                let index: Vec<Value> = fs::read_to_string(directory.join(name))
                    .unwrap()
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect();
                let payload = directory.join(name.replace(".jsonl", ".bin"));
                bytes += index.last().unwrap()["read_offset"].as_u64().unwrap()
                    - fs::metadata(payload).unwrap().len();
                for entry in index {
                    if entry["kind"] == "gap" || entry["kind"] == "further_gaps" {
                        records += entry["gap"]["records"].as_u64().unwrap();
                        gaps += entry["gap"]["ranges"].as_u64().unwrap();
                    }
                }
            }
            assert_eq!(transcript["dropped_records"], records.to_string());
            assert_eq!(transcript["dropped_bytes"], bytes.to_string());
            assert_eq!(transcript["gaps"], gaps);
        }
    }
}

#[test]
fn tout_is_validated_and_the_follow_up_checker_gets_its_private_copy() {
    for (scenario, reason) in [
        ("deleted", "tout_missing"),
        ("overflow", "tout_too_large"),
        ("symlink", "tout_not_regular"),
        ("unreadable", "tout_unreadable"),
    ] {
        let f = Fixture::new();
        f.language("echo", scenario, "accepted", "");
        f.problem("checker", "", "");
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
        assert_eq!(
            report["executions"][2]["coverage"]["reason"],
            "not_eligible"
        );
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
