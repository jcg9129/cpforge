//! Two-pass jobs through the real CLI, with bounded child waits.
#[path = "support/execution_diagnostics.rs"]
mod execution_diagnostics;
#[allow(dead_code)]
mod storage_support;

use serde_json::Value;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use storage_support::Directory;

struct Fixture(Directory);
impl Fixture {
    fn new(settings: &str, solution: &str) -> Self {
        let f = Self(Directory::new());
        f.write("user.toml", "schema=1\n");
        f.write("cpforge.toml", "schema=1\n[languages.script]\nextensions=['sh']\nsources=['main.sh']\nbuild=false\n[languages.script.run]\nargv=['sh','{source}']\n[commands.each]\nfor_each_test=true\nargv=['unused']\n[commands.metadata]\nargv=['unused']\n[commands.built]\nneeds_build=true\nargv=['sh','{source}']\n");
        f.write(
            ".cpforge/job-seq",
            "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
        );
        f.problem(settings);
        f.write("problems/p/main.sh", solution);
        f.write("problems/p/tests.toml", "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\nanswer='tests/a.ans'\norigin='custom'\nenabled=true\n");
        f.write("problems/p/tests/a.in", "original\n");
        f.write("problems/p/tests/a.ans", "ok\n");
        f
    }
    fn path(&self, name: &str) -> PathBuf {
        name.split('/').fold(self.0.0.clone(), |p, c| p.join(c))
    }
    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn problem(&self, settings: &str) {
        self.write("problems/p/problem.toml", format!("schema=1\n[problem]\nid='local:p'\nkind='run_twice'\n[config]\nlanguage='script'\n{settings}\n"));
    }
    fn run(&self, args: &[&str], code: i32) -> Output {
        self.run_env(args, &[], code)
    }
    fn run_env(&self, args: &[&str], env: &[(&str, &str)], code: i32) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_cpf"))
            .current_dir(&self.0.0)
            .arg("--config")
            .arg(self.path("user.toml"))
            .args(["--problem", "p"])
            .args(args)
            .env_remove("CPF_RUN")
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .env_remove("CPF_STORAGE_JUDGE_FAULT")
            .env_remove("CPF_FILE_IO_GROW_STDOUT")
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let out = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes).unwrap();
            bytes
        });
        let err = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            stderr.read_to_end(&mut bytes).unwrap();
            bytes
        });
        let until = Instant::now() + Duration::from_secs(60);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                panic!("command exceeded real-time watchdog");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let output = Output {
            status,
            stdout: out.join().unwrap(),
            stderr: err.join().unwrap(),
        };
        assert_eq!(
            output.status.code(),
            Some(code),
            "{args:?}: status={}\nstderr: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr),
            self.diagnostics(&output.stdout),
        );
        output
    }
    fn diagnostics(&self, stdout: &[u8]) -> String {
        let mut text = execution_diagnostics::output(&self.0.0, stdout);
        // Human output has no JSON document. Read the retained reports now,
        // before another invocation can prune them; cleanup_unverified alone
        // does not identify the supervisor's reason or the affected pass.
        let entries = match fs::read_dir(self.path(".cpforge/runs")) {
            Ok(entries) => entries,
            Err(error) => return format!("{text}\nretained jobs: {error}"),
        };
        let mut jobs = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) => jobs.push(entry.path()),
                Err(error) => text.push_str(&format!("\nretained job entry: {error}")),
            }
        }
        jobs.sort();
        for job in jobs {
            let path = job.join("report.json");
            let detail = match fs::read(&path) {
                Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                    Ok(report) => execution_diagnostics::report(&self.0.0, &report),
                    Err(error) => format!("invalid report: {error}"),
                },
                Err(error) => error.to_string(),
            };
            text.push_str(&format!("\n{}:\n{detail}", path.display()));
        }
        text
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn test(&self, code: i32) -> Value {
        self.test_env(&[], code)
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn test_env(&self, env: &[(&str, &str)], code: i32) -> Value {
        let output = self.run_env(&["test", "--json"], env, code);
        cpforge::report::wire::read::read_document_kind(&output.stdout).unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["outcome"], "finished");
        assert!(report["tests"][0]["solution"].is_null());
        assert!(report["tests"][0]["session"].is_null());
        assert!(report["tests"][0]["output_file"].is_null());
        report
    }
    fn no_job(&self) {
        assert!(!self.path(".cpforge/runs").exists());
        assert_eq!(
            fs::read_to_string(self.path(".cpforge/job-seq")).unwrap(),
            "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n"
        );
    }
}

const SOLUTION: &str = "set -eu\nif [ \"$CPF_RUN\" = 1 ]; then test \"$(cat)\" = original; printf first; printf scratch > scratch; else test \"$CPF_RUN\" = 2; test ! -e scratch; test -z \"$(ls -A)\"; test \"$(cat)\" = first; printf 'ok\\n'; fi\n";
#[cfg(any(target_os = "linux", target_os = "macos"))]
const BRIDGE: &str =
    "[check.run_twice]\nbridge={sources=['bridge.sh'],language='script',profile='testlib'}\n";

#[test]
fn two_pass_refusals_happen_before_registration() {
    for flag in [
        "--replay-interactor",
        "--replay-interactor-transcript",
        "--interactor-replay",
    ] {
        let f = Fixture::new("", SOLUTION);
        let output = f.run(&["stress", flag, "unused", "--json"], 2);
        assert!(String::from_utf8_lossy(&output.stderr).contains(flag));
        f.no_job();
    }
    for (args, message) in [
        (vec!["run"], "run-twice needs cpf test"),
        (vec!["interactor-test"], "interactor"),
        (vec!["cmd", "each", "--json"], "for_each_test"),
    ] {
        let f = Fixture::new("", SOLUTION);
        let output = f.run(&args, 7);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{output:?}"
        );
        f.no_job();
    }
    for value in ["false", "true"] {
        let f = Fixture::new(
            &format!("[check.interactive]\npersistent={value}"),
            SOLUTION,
        );
        f.run(&["config", "check"], 7);
        f.no_job();
    }
}

#[test]
fn two_pass_config_show_has_defaults_and_bridge_tools() {
    let f = Fixture::new("", SOLUTION);
    let output = f.run(&["config", "show", "--json"], 0);
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["config"]["check"]["run_twice"]["checker_run1"], false);
    f.no_job();
    f.problem(
        "[check.run_twice]\nbridge={sources=['bridge.sh'],language='script',profile='testlib'}\n",
    );
    f.write("problems/p/bridge.sh", "exit 0\n");
    let output = f.run(&["doctor"], 0);
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("check.run_twice.bridge.run:"),
        "{output:?}"
    );
    f.no_job();
}

#[test]
fn custom_needs_build_alone_keeps_ordinary_command_semantics() {
    let f = Fixture::new("", "test -z \"${CPF_RUN:-}\"\n");
    f.run(
        &["cmd", "built", "--json"],
        if cfg!(windows) { 10 } else { 0 },
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn full_passes_inject_last_and_use_fresh_empty_workspaces() {
    let f = Fixture::new("", SOLUTION);
    // The job baseline inherits cpf's environment (C §4.3 / E §2).
    // Configuration cannot name reserved CPF_* variables, but injection must
    // replace an inherited value independently for each fresh pass.
    let report = f.test_env(&[("CPF_RUN", "x")], 0);
    assert_eq!(
        report["tests"][0]["passes"],
        serde_json::json!({"run1":0,"bridge":null,"run2":1})
    );
    assert_eq!(
        report["executions"][0]["role"],
        serde_json::json!({"kind":"test","test":"a","pass":1})
    );
    assert_eq!(report["executions"][1]["role"]["pass"], 2);
    assert_eq!(report["tests"][0]["verdict"]["kind"], "passed");
    assert_eq!(
        report["target"]["check"]["run_twice"],
        serde_json::json!({"bridge":false,"checker_run1":false})
    );
    let job = f.path(report["job"]["dir"].as_str().unwrap());
    let run1 = job.join(report["executions"][0]["run"].as_str().unwrap());
    let run2 = job.join(report["executions"][1]["run"].as_str().unwrap());
    assert_ne!(run1, run2);
    assert_eq!(fs::read(run1.join("out").join("stdout")).unwrap(), b"first");
    assert_eq!(fs::read(run2.join("out").join("stdout")).unwrap(), b"ok\n");
    assert!(!run2.join("input").exists());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn bridge_transforms_and_final_checker_gets_original_and_run1() {
    let settings = format!(
        "[check]\nkind='checker'\nchecker={{sources=['checker.sh'],language='script',profile='simple'}}\nvalidator={{sources=['validator.sh'],language='script',profile='simple'}}\n{BRIDGE}checker_run1=true\n"
    );
    let f = Fixture::new(&settings, &SOLUTION.replace("= first", "= transformed"));
    f.write(
        "problems/p/validator.sh",
        "set -eu\ntest -z \"${CPF_RUN:-}\"; test \"$(cat)\" = original\n",
    );
    f.write("problems/p/bridge.sh", "set -eu\ntest -z \"${CPF_RUN:-}\"\ntest $# = 5\ntest \"$5\" = -appes\ntest \"$(cat \"$1\")\" = original\ntest \"$(cat \"$2\")\" = first\ntest ! -s \"$3\"\nprintf transformed\nprintf \"<result outcome='accepted'/>\" > \"$4\"\n");
    f.write("problems/p/checker.sh", "set -eu\ntest -z \"${CPF_RUN:-}\"\ntest $# = 4\ntest \"$(cat \"$1\")\" = original\ntest \"$(cat \"$2\")\" = ok\ntest \"$(cat \"$3\")\" = ok\ntest \"$(cat \"$4\")\" = first\n");
    let report = f.test(0);
    assert_eq!(
        report["tests"][0]["passes"],
        serde_json::json!({"run1":1,"bridge":2,"run2":3})
    );
    assert_eq!(report["tests"][0]["judges"][0]["role"], "bridge");
    assert_eq!(report["tests"][0]["judges"][1]["role"], "checker");
    let stages: Vec<_> = report["executions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["stage"].as_str().unwrap())
        .collect();
    assert_eq!(stages, ["validator", "run", "bridge", "run", "checker"]);
    let job = f.path(report["job"]["dir"].as_str().unwrap());
    let checker = job.join(report["executions"][4]["run"].as_str().unwrap());
    assert!(!checker.join("cwd").join("run1").exists());
    assert!(
        job.join(report["executions"][2]["run"].as_str().unwrap())
            .join("judge")
            .join("report")
            .is_file()
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn pass1_failures_skip_bridge_and_pass2_and_preserve_the_class() {
    for (body, settings, class) in [
        ("exit 12", "", "nonzero_exit"),
        (
            "sleep 10",
            "[config.run]\ndeadline_s='50ms'\n",
            "wall_deadline",
        ),
        (
            "printf 12345",
            "[config.run]\nstdout_cap=4\n",
            "output_budget",
        ),
    ] {
        let f = Fixture::new(&format!("{settings}{BRIDGE}"), body);
        f.write("problems/p/bridge.sh", "exit 3\n");
        let report = f.test(1);
        assert_eq!(report["tests"][0]["class"]["kind"], class);
        assert_eq!(report["tests"][0]["verdict"]["kind"], class);
        assert_eq!(report["tests"][0]["diagnostic"], false);
        assert_eq!(report["tests"][0]["check"]["kind"], "not_admitted");
        for execution in &report["executions"].as_array().unwrap()[1..] {
            assert_eq!(
                execution["coverage"],
                serde_json::json!({"kind":"skipped","reason":"not_eligible"})
            );
        }
        let human = f.run(&["test"], 1);
        assert!(String::from_utf8_lossy(&human.stderr).contains("run 1"));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn cpu_limits_short_circuit_each_stage_and_reset_for_each_pass() {
    for bridge in [false, true] {
        let settings = if bridge {
            "[check.run_twice]\nbridge={sources=['bridge.sh'],language='cpu_bridge',profile='testlib',deadline_s=30}\n"
        } else {
            "[config.run]\ndeadline_s=30\nlimits={cpu_time=1}\n"
        };
        let f = Fixture::new(
            &format!("{settings}{}", if bridge { "" } else { BRIDGE }),
            if bridge {
                SOLUTION
            } else {
                "exec python3 -c 'while True: pass'\n"
            },
        );
        if bridge {
            // C §9.1.2: role limits come from the language run stage.
            let config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
            f.write(
                "cpforge.toml",
                format!("{config}\n[languages.cpu_bridge]\nbuild=false\n[languages.cpu_bridge.run]\nargv=['sh','{{source}}']\nlimits={{cpu_time=1}}\n"),
            );
        }
        f.write(
            "problems/p/bridge.sh",
            "exec python3 -c 'while True: pass'\n",
        );
        let report = f.test(if bridge { 5 } else { 1 });
        assert_eq!(
            report["tests"][0]["verdict"]["kind"],
            if bridge {
                "checker_failed"
            } else {
                "cpu_time_limit"
            }
        );
        if bridge {
            assert_eq!(report["tests"][0]["check"]["reason"], "cpu_time_limit");
            assert_eq!(report["tests"][0]["check"]["role"], "bridge");
        }
        assert_eq!(
            report["executions"][2]["coverage"]["reason"],
            "not_eligible"
        );
    }
    let f = Fixture::new(
        "[config.run]\nargv=['python3','{source}']\ndeadline_s=30\nlimits={cpu_time=1}\n",
        "import os,time\nstart=time.process_time()\nwhile time.process_time()-start < 0.6: pass\nprint('ok' if os.environ['CPF_RUN']=='2' else 'first')\n",
    );
    let report = f.test(0);
    for execution in report["executions"].as_array().unwrap() {
        let limit = execution["summary"]["limits"]
            .as_array()
            .unwrap()
            .iter()
            .find(|limit| limit["kind"] == "cpu_time")
            .unwrap();
        assert_eq!(limit["effective_soft"], "1");
        assert_eq!(limit["effective_hard"], "2");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn bridge_rejections_protocol_and_own_failures_precede_pass2() {
    for (xml, exit, expected, code) in [
        (
            "<result outcome='wrong-answer'>bridge says no</result>",
            1,
            "wrong_answer",
            1,
        ),
        (
            "<result outcome='presentation-error'>bad form</result>",
            2,
            "presentation_error",
            1,
        ),
        (
            "<result outcome='fail'>broken judge</result>",
            3,
            "checker_failed",
            5,
        ),
        (
            "<result outcome='points' points='1'/>",
            7,
            "checker_failed",
            5,
        ),
        ("<result outcome='accepted'/>", 1, "checker_failed", 5),
        ("<result", 0, "checker_failed", 5),
    ] {
        let f = Fixture::new(BRIDGE, SOLUTION);
        f.write(
            "problems/p/bridge.sh",
            format!("cat <<'XML' > \"$4\"\n{xml}\nXML\nprintf ignored\nexit {exit}\n"),
        );
        let report = f.test(code);
        assert_eq!(report["tests"][0]["verdict"]["kind"], expected);
        assert!(report["tests"][0]["class"].is_null());
        assert_eq!(report["tests"][0]["check"]["role"], "bridge");
        if let Some(message) = match exit {
            1 if xml.contains("wrong-answer") => Some("bridge says no"),
            2 => Some("bad form"),
            3 => Some("broken judge"),
            _ => None,
        } {
            assert_eq!(
                report["tests"][0]["judges"][0]["message"]["head"]["utf8"],
                message
            );
        }
        assert_eq!(
            report["executions"][2]["coverage"]["reason"],
            "not_eligible"
        );
    }
    for (body, extra) in [
        ("kill -TERM $$", ""),
        ("sleep 10", "deadline_s='50ms'"),
        ("printf 12345", "stdout_cap=4"),
    ] {
        let extra = if extra.is_empty() {
            String::new()
        } else {
            format!(",{extra}")
        };
        let f = Fixture::new(
            &format!(
                "[check.run_twice]\nbridge={{sources=['bridge.sh'],language='script',profile='testlib'{extra}}}"
            ),
            SOLUTION,
        );
        f.write("problems/p/bridge.sh", body);
        let report = f.test(5);
        assert_eq!(report["tests"][0]["check"]["role"], "bridge");
        assert_eq!(report["tests"][0]["check"]["class"], "crashed");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn pass2_failure_precedes_final_checker_and_undeclared_run1_is_absent() {
    let settings = "[check]\nkind='checker'\nchecker={sources=['checker.sh'],language='script',profile='simple'}\n";
    let f = Fixture::new(
        settings,
        "if [ \"$CPF_RUN\" = 1 ]; then printf first; else exit 9; fi\n",
    );
    f.write("problems/p/checker.sh", "exit 2\n");
    let report = f.test(1);
    assert_eq!(report["tests"][0]["verdict"]["kind"], "nonzero_exit");
    assert_eq!(report["tests"][0]["diagnostic"], false);
    assert_eq!(report["tests"][0]["check"]["kind"], "not_admitted");
    assert_eq!(
        report["executions"][2]["coverage"]["reason"],
        "not_eligible"
    );
    f.write("problems/p/main.sh", SOLUTION);
    f.write("problems/p/checker.sh", "test $# = 3 && test ! -e run1\n");
    f.test(0);
    f.write("problems/p/checker.sh", "exit 2\n");
    let report = f.test(5);
    assert_eq!(report["tests"][0]["check"]["role"], "checker");
}

#[cfg(all(
    feature = "storage-test-hooks",
    any(target_os = "linux", target_os = "macos")
))]
#[test]
fn pass2_input_staging_io_failure_is_infrastructure() {
    let f = Fixture::new("", SOLUTION);
    let output = f.run_env(
        &["test", "--json"],
        &[("CPF_STORAGE_JUDGE_FAULT", "output_write")],
        10,
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["executions"][1]["coverage"]["kind"], "not_started");
    assert_eq!(report["tests"][0]["verdict"]["kind"], "infrastructure");
}

#[cfg(all(
    feature = "storage-test-hooks",
    any(target_os = "linux", target_os = "macos")
))]
#[test]
fn pass2_input_copy_uses_exact_frozen_capture_length() {
    let f = Fixture::new("", SOLUTION);
    let output = f.run_env(
        &["test", "--json"],
        &[("CPF_FILE_IO_GROW_STDOUT", "ignored")],
        0,
    );
    cpforge::report::wire::read::read_document_kind(&output.stdout).unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["executions"][0]["summary"]["stdout"]["stored"], "5");
    let job = f.path(report["job"]["dir"].as_str().unwrap());
    let run1 = job.join(report["executions"][0]["run"].as_str().unwrap());
    assert_eq!(
        fs::read(run1.join("out").join("stdout")).unwrap(),
        b"firstignored"
    );
    assert_eq!(report["tests"][0]["verdict"]["kind"], "passed");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn compare_and_named_overrides_consume_run1_only_for_effective_checkers() {
    let f = Fixture::new(
        "[check]\nkind='checker'\nchecker={sources=['checker.sh'],language='script',profile='testlib'}\n[check.checkers.named]\nsources=['named.sh']\nlanguage='script'\nprofile='simple'\n[check.run_twice]\nchecker_run1=true\n",
        SOLUTION,
    );
    let mut catalog = String::from("schema=1\n");
    for (id, override_value) in [
        ("a", "check={compare={tokens=true}}"),
        ("b", "check={checker='named'}"),
        ("c", ""),
    ] {
        catalog.push_str(&format!("[[test]]\nid='{id}'\ninput='tests/{id}.in'\nanswer='tests/{id}.ans'\norigin='custom'\nenabled=true\n{override_value}\n"));
        f.write(&format!("problems/p/tests/{id}.in"), "original\n");
        f.write(&format!("problems/p/tests/{id}.ans"), "ok\n");
    }
    f.write("problems/p/tests.toml", catalog);
    f.write(
        "problems/p/named.sh",
        "set -eu\ntest $# = 4\ntest \"$(cat \"$4\")\" = first\ntest \"$(cat \"$2\")\" = ok\n",
    );
    f.write("problems/p/checker.sh", "set -eu\ntest $# = 6\ntest \"$5\" = -appes\ntest \"$(cat \"$6\")\" = first\ntest \"$(cat \"$2\")\" = ok\nprintf \"<result outcome='accepted'/>\" > \"$4\"\n");
    let report = f.test(0);
    assert_eq!(report["executions"].as_array().unwrap().len(), 8);
    assert_eq!(report["tests"][0]["judges"], serde_json::json!([]));
    assert_eq!(report["tests"][1]["judges"][0]["name"], "named");
    assert!(report["tests"][2]["judges"][0]["name"].is_null());
    for test in report["tests"].as_array().unwrap() {
        assert_eq!(test["verdict"]["kind"], "passed");
    }
    let selected = f.run(&["test", "--case", "a", "--json"], 0);
    let selected: Value = serde_json::from_slice(&selected.stdout).unwrap();
    assert_eq!(selected["roles"], serde_json::json!([]));
    assert_eq!(selected["executions"].as_array().unwrap().len(), 2);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn bridge_startup_failure_is_infrastructure_and_skips_pass2() {
    let f = Fixture::new(
        "[check.run_twice]\nbridge={program='bridge',profile='testlib'}\n",
        SOLUTION,
    );
    // Malformed executable bytes can invoke a shell fallback on macOS and
    // become a started judge failure. A missing shebang interpreter forces a
    // creation failure on both supported Unix backends.
    f.write("problems/p/bridge", "#!/cpf-missing-bridge-interpreter\n");
    let report = f.test(10);
    assert_eq!(report["executions"][1]["coverage"]["kind"], "not_started");
    assert_eq!(
        report["executions"][1]["coverage"]["reason"]["kind"],
        "create_failed"
    );
    assert_eq!(
        report["executions"][1]["summary"]["class"]["kind"],
        "infrastructure"
    );
    assert_eq!(
        report["executions"][2]["coverage"]["reason"],
        "not_eligible"
    );
    assert_eq!(report["tests"][0]["verdict"]["kind"], "infrastructure");
    assert_eq!(report["tests"][0]["check"]["kind"], "not_admitted");
    assert_eq!(report["tests"][0]["check"]["reason"], "run_not_eligible");
    assert!(report["tests"][0]["judges"][0]["result"].is_null());
    assert_eq!(report["result"]["verdict"], "infrastructure");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn later_test_handoffs_use_admission_ids_after_skipped_stages() {
    let f = Fixture::new(
        BRIDGE,
        "set -eu\nif [ \"$CPF_RUN\" = 1 ]; then value=$(cat); test \"$value\" != fail || exit 9; printf first; else test \"$(cat)\" = first; printf 'ok\\n'; fi\n",
    );
    f.write("problems/p/tests.toml", "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\nanswer='tests/a.ans'\norigin='custom'\nenabled=true\n[[test]]\nid='b'\ninput='tests/b.in'\nanswer='tests/b.ans'\norigin='custom'\nenabled=true\n");
    f.write("problems/p/tests/a.in", "fail\n");
    f.write("problems/p/tests/b.in", "original\n");
    f.write("problems/p/tests/b.ans", "ok\n");
    f.write(
        "problems/p/bridge.sh",
        "set -eu\ncat \"$2\"\nprintf \"<result outcome='accepted'/>\" > \"$4\"\n",
    );
    let report = f.test(1);
    assert_eq!(report["tests"][0]["verdict"]["kind"], "nonzero_exit");
    assert_eq!(report["tests"][1]["verdict"]["kind"], "passed");
    assert_eq!(
        report["tests"][1]["passes"],
        serde_json::json!({"run1":3,"bridge":4,"run2":5})
    );
    assert_eq!(report["executions"][3]["run"], "r00001");
    assert_eq!(report["executions"][5]["run"], "r00003");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn stress_fixture(bridge: bool, checker: bool) -> Fixture {
    let mut settings = String::from(
        "[check]\nvalidator={sources=['validator.sh'],language='script',profile='simple'}\n",
    );
    if checker {
        settings.push_str(
            "kind='checker'\nchecker={sources=['checker.sh'],language='script',profile='simple'}\n",
        );
    }
    settings.push_str("[check.run_twice]\n");
    if bridge {
        settings.push_str("bridge={sources=['bridge.sh'],language='script',profile='testlib'}\n");
    }
    if checker {
        settings.push_str("checker_run1=true\n");
    }
    settings.push_str("[stress]\ngenerator={sources=['generator.sh'],language='script'}\nbrute={sources=['brute.sh'],language='script'}\n");
    let solution = |side: &str, output: &str| {
        format!(
            "set -eu\nif [ \"$CPF_RUN\" = 1 ]; then test \"$(cat)\" = original; printf '{side}-first'; printf scratch > scratch; else test \"$CPF_RUN\" = 2; test ! -e scratch; test -z \"$(ls -A)\"; test \"$(cat)\" = '{prefix}{side}-first'; printf '{output}'; fi\n",
            prefix = if bridge { "transformed:" } else { "" }
        )
    };
    let f = Fixture::new(&settings, &solution("candidate", "wrong"));
    f.write("problems/p/brute.sh", solution("brute", "answer"));
    f.write(
        "problems/p/generator.sh",
        "set -eu\ntest -z \"${CPF_RUN:-}\"; test \"$1\" = 17; printf original\n",
    );
    f.write(
        "problems/p/validator.sh",
        "set -eu\ntest -z \"${CPF_RUN:-}\"; test \"$(cat)\" = original\n",
    );
    f.write("problems/p/bridge.sh", "set -eu\ntest -z \"${CPF_RUN:-}\"; test $# = 5; test \"$5\" = -appes; test \"$(cat \"$1\")\" = original; test ! -s \"$3\"; printf 'transformed:%s' \"$(cat \"$2\")\"; printf \"<result outcome='accepted'/>\" > \"$4\"\n");
    f.write("problems/p/checker.sh", "set -eu\ntest -z \"${CPF_RUN:-}\"; test $# = 4; test \"$(cat \"$1\")\" = original; test \"$(cat \"$3\")\" = answer; if [ \"$(cat \"$4\")\" = brute-first ]; then test \"$(cat \"$2\")\" = answer; else test \"$(cat \"$4\")\" = candidate-first; test \"$(cat \"$2\")\" = wrong; exit 1; fi\n");
    f
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn stress_search(f: &Fixture, code: i32) -> Value {
    let output = f.run(
        &["stress", "--seed", "17", "--iterations", "1", "--json"],
        code,
    );
    cpforge::report::wire::read::read_document_kind(&output.stdout).unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["stress"]["shape"], "run_twice");
    report
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn stress_two_pass_shapes_save_separate_captures_and_trusted_answer() {
    for bridge in [false, true] {
        for checker in [false, true] {
            let f = stress_fixture(bridge, checker);
            let report = stress_search(&f, 1);
            let failure = &report["stress"]["failures"][0];
            assert_eq!(failure["class"], "candidate_failure");
            assert_eq!(failure["saved"]["kind"], "promoted");
            if !checker {
                let aggregate = report["stress"]["classes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|class| class["class"] == "candidate_failure")
                    .unwrap();
                assert_eq!(aggregate["diagnostics"][0]["source"], "compare_diag");
            }
            let saved = f.path(failure["saved"]["path"].as_str().unwrap());
            let manifest: toml_edit::DocumentMut = fs::read_to_string(saved.join("failure.toml"))
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(manifest["shape"].as_str(), Some("run_twice"));
            assert_eq!(manifest["answer"].as_str(), Some("out/brute_run2"));
            assert_eq!(
                fs::read(saved.join("out").join("brute_run2")).unwrap(),
                b"answer"
            );
            let expected: Vec<_> = [
                "generator",
                "validator",
                "brute_run1",
                "brute_bridge",
                "brute_run2",
                "brute_checker",
                "candidate_run1",
                "candidate_bridge",
                "candidate_run2",
                "candidate_checker",
            ]
            .into_iter()
            .filter(|role| {
                (bridge || !role.ends_with("bridge")) && (checker || !role.ends_with("checker"))
            })
            .collect();
            let runs = manifest["run"].as_array_of_tables().unwrap();
            assert_eq!(report["stress"]["runs"], expected.len().to_string());
            assert_eq!(
                runs.iter()
                    .map(|r| r["role"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                expected
            );
            for (run, wire) in runs.iter().zip(failure["runs"].as_array().unwrap()) {
                let role = run["role"].as_str().unwrap();
                let pass = if role.ends_with("run1") {
                    Some(1)
                } else if role.ends_with("run2") {
                    Some(2)
                } else {
                    None
                };
                assert_eq!(run.get("pass").and_then(toml_edit::Item::as_integer), pass);
                assert_eq!(wire["pass"].as_i64(), pass);
                let stage = if role.starts_with("brute_run") {
                    "brute"
                } else if role.starts_with("candidate_run") {
                    "run"
                } else if role.ends_with("bridge") {
                    "bridge"
                } else if role.ends_with("checker") {
                    "checker"
                } else {
                    role
                };
                assert_eq!(run["stage"].as_str(), Some(stage));
                if role != "generator" {
                    assert!(saved.join("out").join(role).is_file());
                }
                assert!(saved.join("err").join(role).is_file());
            }
            if bridge {
                assert!(saved.join("bin").join("bridge").join("bridge.sh").is_file());
            }
            let listed: Value =
                serde_json::from_slice(&f.run(&["stress", "ls", "--json"], 0).stdout).unwrap();
            assert_eq!(listed["entries"][0]["state"], "valid", "{listed}");
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn stress_bridge_failures_and_oracle_self_check_gate_candidate() {
    for (first, bridge_script, checker_script, class, role) in [
        (
            "brute-first",
            "reject",
            None,
            "oracle_failure",
            "brute_bridge",
        ),
        (
            "brute-first",
            "crash",
            None,
            "judge_failure",
            "brute_bridge",
        ),
        (
            "candidate-first",
            "reject",
            None,
            "candidate_failure",
            "candidate_bridge",
        ),
        (
            "unused",
            "pass",
            Some("exit 1\n"),
            "oracle_failure",
            "brute_checker",
        ),
    ] {
        let f = stress_fixture(true, true);
        if let Some(script) = checker_script {
            f.write("problems/p/checker.sh", script);
        }
        if bridge_script != "pass" {
            let failure = if bridge_script == "crash" {
                "kill -KILL $$"
            } else {
                "printf \"<result outcome='wrong-answer'/>\" > \"$4\"; exit 1"
            };
            f.write("problems/p/bridge.sh", format!("set -eu\nif [ \"$(cat \"$2\")\" = '{first}' ]; then {failure}; fi\nprintf 'transformed:%s' \"$(cat \"$2\")\"; printf \"<result outcome='accepted'/>\" > \"$4\"\n"));
        }
        let report = stress_search(&f, if class == "candidate_failure" { 1 } else { 5 });
        let failure = &report["stress"]["failures"][0];
        assert_eq!(failure["class"], class);
        assert_eq!(failure["role"], role);
        let saved = f.path(failure["saved"]["path"].as_str().unwrap());
        let manifest: toml_edit::DocumentMut = fs::read_to_string(saved.join("failure.toml"))
            .unwrap()
            .parse()
            .unwrap();
        if first != "candidate-first" {
            assert!(
                failure["runs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|r| !r["role"].as_str().unwrap().starts_with("candidate"))
            );
            assert!(manifest.get("answer").is_none());
        }
        let listed: Value =
            serde_json::from_slice(&f.run(&["stress", "ls", "--json"], 0).stdout).unwrap();
        assert_eq!(listed["entries"][0]["state"], "valid", "{listed}");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn stress_replay_restarts_both_passes_and_preserves_one_bridge() {
    let f = stress_fixture(true, true);
    let saved = stress_search(&f, 1);
    let failure = &saved["stress"]["failures"][0];
    let id = failure["id"].as_str().unwrap();
    for binaries in [false, true] {
        let output = f.run(
            &[
                "stress",
                if binaries {
                    "--replay-binaries"
                } else {
                    "--replay"
                },
                id,
                "--json",
            ],
            1,
        );
        cpforge::report::wire::read::read_document_kind(&output.stdout).unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["stress"]["replay"]["reproduced"], true);
        assert_eq!(report["stress"]["replay"]["from_input"], true);
        assert_eq!(report["stress"]["runs"], "9");
        assert_eq!(report["stress"]["stop"]["reason"], "replay");
        let job = f.path(report["job"]["dir"].as_str().unwrap());
        assert!(!job.join("iterations").join("0.generator").exists());
        for role in [
            "brute_run1",
            "brute_bridge",
            "brute_run2",
            "brute_checker",
            "candidate_run1",
            "candidate_bridge",
            "candidate_run2",
            "candidate_checker",
        ] {
            assert!(
                job.join("iterations")
                    .join(format!("0.{role}"))
                    .join("record.json")
                    .is_file()
            );
        }
        if binaries {
            assert!(report["executions"].as_array().unwrap().is_empty());
        }
    }
    let directory = f.path(failure["saved"]["path"].as_str().unwrap());
    let path = directory.join("failure.toml");
    let mut manifest: toml_edit::DocumentMut = fs::read_to_string(&path).unwrap().parse().unwrap();
    for build in manifest["build"]
        .as_array_of_tables_mut()
        .unwrap()
        .iter_mut()
    {
        if build["role"].as_str() == Some("bridge") {
            build.remove("program");
            build["omitted"] = toml_edit::value("io");
        }
    }
    let files: Vec<_> = manifest["file"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .filter(|file| !file["path"].as_str().unwrap().starts_with("bin/bridge/"))
        .cloned()
        .collect();
    let tables = manifest["file"].as_array_of_tables_mut().unwrap();
    tables.clear();
    for file in files {
        tables.push(file);
    }
    fs::write(path, manifest.to_string()).unwrap();
    let listed: Value =
        serde_json::from_slice(&f.run(&["stress", "ls", "--json"], 0).stdout).unwrap();
    assert_eq!(listed["entries"][0]["state"], "valid");
    let refusal = f.run(&["stress", "--replay-binaries", id, "--json"], 7);
    assert!(String::from_utf8_lossy(&refusal.stdout).contains("bridge"));
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn stress_preserved_replay_stages_judge_assets_on_both_sides() {
    let f = stress_fixture(true, true);
    let settings = fs::read_to_string(f.path("problems/p/problem.toml"))
        .unwrap()
        .replace(
            "sources=['brute.sh'],language='script'",
            "sources=['brute.sh'],language='script',assets=['runtime/brute-data']",
        )
        .replace(
            "sources=['bridge.sh'],language='script'",
            "sources=['bridge.sh'],language='script',assets=['runtime/bridge-data']",
        )
        .replace(
            "sources=['checker.sh'],language='script'",
            "sources=['checker.sh'],language='script',assets=['runtime/checker-data']",
        );
    f.write("problems/p/problem.toml", &settings);
    f.write("problems/p/brute.sh", "set -eu\ntest \"$(cat runtime/brute-data)\" = brute\nif [ \"$CPF_RUN\" = 1 ]; then test \"$(cat)\" = original; printf brute-first; else test \"$(cat)\" = transformed:brute-first; printf answer; fi\n");
    for role in ["brute", "bridge", "checker"] {
        f.write(&format!("problems/p/runtime/{role}-data"), role);
        if role != "brute" {
            let path = f.path(&format!("problems/p/{role}.sh"));
            let script = fs::read_to_string(&path).unwrap();
            fs::write(
                path,
                format!("test \"$(cat runtime/{role}-data)\" = {role} || exit 3\n{script}"),
            )
            .unwrap();
        }
    }
    let saved = stress_search(&f, 1);
    let id = saved["stress"]["failures"][0]["id"].as_str().unwrap();
    let output = f.run(&["stress", "--replay-binaries", id, "--json"], 1);
    cpforge::report::wire::read::read_document_kind(&output.stdout).unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["result"]["primary_verdict"], "candidate_failure");
    assert_eq!(report["stress"]["replay"]["reproduced"], true);
    assert_eq!(report["stress"]["mode"], "replay_binaries");
    assert_eq!(report["stress"]["runs"], "9");
    assert!(report["executions"].as_array().unwrap().is_empty());
    let failure = &report["stress"]["failures"][0];
    assert_eq!(failure["role"], "candidate_checker");
    assert_eq!(failure["reason"], "wrong_answer");
    assert_eq!(failure["runs"].as_array().unwrap().len(), 9);
    for run in failure["runs"].as_array().unwrap().iter().take(8) {
        assert_eq!(run["class"]["kind"], "exited_zero", "{run}");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn stress_builds_each_role_once_with_bridge_before_generator() {
    let f = stress_fixture(true, true);
    let workspace = fs::read_to_string(f.path("cpforge.toml"))
        .unwrap()
        .replace("build=false", "artifacts={file='program.sh'}")
        .replace("argv=['sh','{source}']", "argv=['sh','{artifact}']");
    f.write("cpforge.toml", format!("{workspace}\n[languages.script.build]\nargv=['sh','-c','cp \"$1\" \"$2\"','copy','{{source}}','{{artifact}}']\n"));
    let report = stress_search(&f, 1);
    let roles: Vec<_> = report["executions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            assert_eq!(e["stage"], "build");
            assert_eq!(e["summary"]["class"]["kind"], "exited_zero");
            if e["role"]["kind"] == "build" {
                "candidate"
            } else {
                e["role"]["role"].as_str().unwrap()
            }
        })
        .collect();
    assert_eq!(
        roles,
        [
            "candidate",
            "checker",
            "validator",
            "bridge",
            "generator",
            "brute"
        ]
    );
    let saved = f.path(
        report["stress"]["failures"][0]["saved"]["path"]
            .as_str()
            .unwrap(),
    );
    let manifest: toml_edit::DocumentMut = fs::read_to_string(saved.join("failure.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        manifest["build"]
            .as_array_of_tables()
            .unwrap()
            .iter()
            .map(|b| b["role"].as_str().unwrap())
            .collect::<Vec<_>>(),
        roles
    );
    assert!(
        saved
            .join("bin")
            .join("bridge")
            .join("program.sh")
            .is_file()
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn stress_main_checker_ignores_catalog_comparator_override() {
    let f = stress_fixture(false, true);
    let catalog = fs::read_to_string(f.path("problems/p/tests.toml")).unwrap();
    f.write(
        "problems/p/tests.toml",
        format!("{catalog}\ncheck={{compare={{tokens=true}}}}\n"),
    );
    let report = stress_search(&f, 1);
    assert_eq!(report["stress"]["effective_judge"]["kind"], "checker");
    assert_eq!(report["stress"]["failures"][0]["role"], "candidate_checker");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn stress_constructive_two_pass_checker_gets_empty_answer_and_own_run1() {
    let f = stress_fixture(false, true);
    let problem = fs::read_to_string(f.path("problems/p/problem.toml"))
        .unwrap()
        .replace("[check]\n", "[check]\nanswer='none'\n")
        .replace("brute={sources=['brute.sh'],language='script'}\n", "");
    f.write("problems/p/problem.toml", problem);
    f.write("problems/p/checker.sh", "set -eu\ntest $# = 4; test ! -s \"$3\"; test \"$(cat \"$4\")\" = candidate-first; test \"$(cat \"$2\")\" = wrong\n");
    let report = stress_search(&f, 0);
    assert_eq!(report["stress"]["runs"], "5");
    assert_eq!(report["stress"]["classes"][0]["class"], "passed");
    assert!(report["stress"]["failures"].as_array().unwrap().is_empty());
    let human = f.run(&["stress", "--seed", "17", "--iterations", "1"], 0);
    let text = String::from_utf8_lossy(&human.stderr);
    assert!(
        text.contains("no failure in 1 iteration (seeds 17–17,"),
        "{text}"
    );
    for role in ["candidate_run1", "candidate_run2", "candidate_checker"] {
        assert!(!text.contains(role), "{text}");
    }
}

#[cfg(windows)]
#[test]
fn two_pass_stress_modes_refuse_before_registration_on_windows() {
    let f = Fixture::new(
        "[stress]\ngenerator={sources=['generator.sh'],language='script'}\nbrute={sources=['brute.sh'],language='script'}\n",
        SOLUTION,
    );
    f.write("problems/p/generator.sh", "printf original\n");
    f.write("problems/p/brute.sh", SOLUTION);
    for args in [
        vec!["stress", "--json"],
        vec![
            "stress",
            "--replay",
            "f-0123456789abcdef0123456789abcdef-0-0",
            "--json",
        ],
        vec![
            "stress",
            "--replay-binaries",
            "f-0123456789abcdef0123456789abcdef-0-0",
            "--json",
        ],
    ] {
        f.run(&args, 10);
        f.no_job();
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn cache_hits_among_solution_named_checker_and_bridge_misses_keep_references_contiguous() {
    let settings = "[check]\nkind='checker'\nchecker={sources=['checker.sh'],language='script',profile='simple'}\n[check.checkers.named]\nsources=['named.sh']\nlanguage='script'\nprofile='simple'\n[check.run_twice]\nbridge={sources=['bridge.sh'],language='script',profile='testlib'}\n";
    let f = Fixture::new(settings, SOLUTION);
    f.write("cpforge.toml", "schema=1\n[languages.script]\nextensions=['sh']\nsources=['main.sh']\nartifacts={file='program.sh'}\n[languages.script.build]\nargv=['cp','{source}','{artifact}']\n[languages.script.run]\nargv=['sh','{artifact}']\n");
    f.write("problems/p/checker.sh", "exit 0\n");
    f.write("problems/p/named.sh", "exit 0\n");
    f.write(
        "problems/p/bridge.sh",
        "cat \"$2\"\nprintf \"<result outcome='accepted'/>\" > \"$4\"\n",
    );
    f.write("problems/p/tests.toml", "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\nanswer='tests/a.ans'\norigin='custom'\nenabled=true\n[[test]]\nid='b'\ninput='tests/b.in'\nanswer='tests/b.ans'\norigin='custom'\nenabled=true\ncheck={checker='named'}\n");
    f.write("problems/p/tests/b.in", "original\n");
    f.write("problems/p/tests/b.ans", "ok\n");
    let first_output = f.run(&["test", "--cache", "--json"], 0);
    cpforge::report::wire::read::read_document_kind(&first_output.stdout).unwrap();
    let first: Value = serde_json::from_slice(&first_output.stdout).unwrap();
    assert_eq!(first["build"]["cache"]["hit"], false);
    assert!(
        first["roles"]
            .as_array()
            .unwrap()
            .iter()
            .all(|role| role["build"]["cache"]["hit"] == false)
    );
    let uncached_output = f.run(&["test", "--no-cache", "--json"], 0);
    let uncached: Value = serde_json::from_slice(&uncached_output.stdout).unwrap();
    assert_eq!(first["fingerprints"], uncached["fingerprints"]);
    let hit_output = f.run(&["test", "--cache", "--json"], 0);
    let hit: Value = serde_json::from_slice(&hit_output.stdout).unwrap();
    assert_eq!(first["fingerprints"], hit["fingerprints"]);
    assert_eq!(hit["build"]["cache"]["hit"], true);
    #[cfg(feature = "storage-test-hooks")]
    {
        // All four potential builds count even though the identical plan hit.
        let shape = cpforge::report::wire::ReportShape {
            judges: 2,
            overrides: true,
            named_roles: 1,
            ..Default::default()
        };
        let bound = cpforge::report::wire::shaped_report_bound(
            first["executions"].as_array().unwrap().len(),
            2,
            0,
            shape,
        )
        .unwrap();
        let config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
        f.write(
            "cpforge.toml",
            format!("{config}\n[retention]\njob_bytes={}\n", bound + bound / 2),
        );
        let output = f.run_env(
            &["test", "--cache", "--json"],
            &[("CPF_STORAGE_CRASH_AT", "build_cache.before_lookup")],
            8,
        );
        let refused: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(refused["outcome"], "refused");
        assert_eq!(refused["refusal"]["class"], "workspace");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("job byte budget exceeded"));
        assert!(
            stdout.contains(&format!("requested {}", 2 * bound)),
            "{stdout}"
        );
        assert!(!String::from_utf8_lossy(&output.stderr).contains("CPF-CRASH-AT"));
        f.write("cpforge.toml", config);
    }
    f.write(
        "problems/p/main.sh",
        format!("{SOLUTION}\n# changed solution\n"),
    );
    f.write(
        "problems/p/bridge.sh",
        "# changed bridge\ncat \"$2\"\nprintf \"<result outcome='accepted'/>\" > \"$4\"\n",
    );
    let output = f.run(&["test", "--cache", "--events"], 0);
    let events: Vec<Value> = output
        .stdout
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    let second = &events.last().unwrap()["report"];
    assert_eq!(second["build"]["cache"]["hit"], false);
    let roles = second["roles"].as_array().unwrap();
    let named = roles.iter().find(|role| role["name"] == "named").unwrap();
    assert_eq!(named["build"]["cache"]["hit"], true);
    assert!(named["build"]["execution"].is_null());
    assert!(
        roles
            .iter()
            .filter(|role| role["role"] == "bridge")
            .all(|role| role["build"]["cache"]["hit"] == false)
    );
    for (index, execution) in second["executions"].as_array().unwrap().iter().enumerate() {
        assert_eq!(execution["index"], index);
        assert_eq!(execution["run"], format!("r{index:05}"));
    }
    let started: Vec<_> = events
        .iter()
        .filter(|event| event["event"] == "run_started")
        .map(|event| event["execution"].as_u64().unwrap())
        .collect();
    assert_eq!(
        started,
        (0..second["executions"].as_array().unwrap().len() as u64).collect::<Vec<_>>()
    );
    for test in second["tests"].as_array().unwrap() {
        let passes = &test["passes"];
        for field in ["run1", "bridge", "run2"] {
            let execution = passes[field].as_u64().unwrap() as usize;
            assert_eq!(second["executions"][execution]["role"]["test"], test["id"]);
        }
    }
}

#[test]
fn jobs_usage_errors_precede_every_admission_gate() {
    for value in ["0", "5", "-1", "+2", "1.5", "two", "0x2", "256", ""] {
        let f = Fixture::new("", SOLUTION);
        // `--jobs=<value>` reaches the value parser even for `-1`, which
        // clap would otherwise read as an unknown short option.
        let output = f.run(&["test", &format!("--jobs={value}")], 2);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("--jobs"), "{value:?}: {stderr}");
        f.no_job();
    }
    let f = Fixture::new("", SOLUTION);
    f.run(&["test", "--jobs"], 2);
    f.no_job();
    for jobs_first in [false, true] {
        let f = Fixture::new("", SOLUTION);
        let selector = "20260101000000000-0123456789abcdef/a";
        let args = if jobs_first {
            vec!["test", "--jobs", "2", "--replay-transcript", selector]
        } else {
            vec!["test", "--replay-transcript", selector, "--jobs", "2"]
        };
        let output = f.run(&args, 2);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("--jobs") && stderr.contains("--replay-transcript"),
            "{stderr}"
        );
        f.no_job();
    }
    for command in ["stress", "build", "run", "submit", "submit-prep", "doctor"] {
        let f = Fixture::new("", SOLUTION);
        let output = f.run(&[command, "--jobs", "2"], 2);
        assert!(String::from_utf8_lossy(&output.stderr).contains("--jobs"));
        f.no_job();
    }
}

#[cfg(windows)]
#[test]
fn windows_jobs_values_parse_then_use_the_execution_refusal() {
    for value in ["1", "2", "4"] {
        let f = Fixture::new("", SOLUTION);
        f.run(&["test", "--jobs", value], 10);
        f.no_job();
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn concurrent_two_pass_groups_keep_report_ranges_and_stderr_order() {
    let f = Fixture::new(
        "[config.run]\nstdout_cap=4096\nstderr_cap=4096\n[check.run_twice]\nbridge={sources=['bridge.sh'],language='script',profile='testlib',stdout_cap=4096,stderr_cap=4096}\n",
        "set -eu\nif [ \"$CPF_RUN\" = 1 ]; then n=$(cat); if [ \"$n\" = slow ]; then sleep 1; fi; printf '%s' \"$n\"; else cat >/dev/null; printf 'ok\\n'; fi\n",
    );
    f.write(
        "problems/p/bridge.sh",
        "set -eu\ncat \"$2\"\nprintf \"<result outcome='accepted'/>\" > \"$4\"\n",
    );
    let mut catalog = String::from("schema=1\n");
    for (index, id) in ["a", "b", "c", "d"].into_iter().enumerate() {
        catalog.push_str(&format!("[[test]]\nid='{id}'\ninput='tests/{id}.in'\nanswer='tests/{id}.ans'\norigin='custom'\nenabled=true\n"));
        f.write(
            &format!("problems/p/tests/{id}.in"),
            if index == 0 { "slow" } else { "fast" },
        );
        f.write(&format!("problems/p/tests/{id}.ans"), "ok\n");
    }
    f.write("problems/p/tests.toml", catalog);
    let output = f.run(&["test", "--jobs", "4", "--json"], 0);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["schema"], 4);
    assert!(report.get("jobs").is_none());
    assert_eq!(report["executions"].as_array().unwrap().len(), 12);
    let mut rids = std::collections::BTreeSet::new();
    for (index, execution) in report["executions"].as_array().unwrap().iter().enumerate() {
        assert_eq!(execution["index"], index);
        assert_eq!(execution["coverage"]["kind"], "started");
        assert!(rids.insert(execution["run"].as_str().unwrap()));
    }
    for (index, test) in report["tests"].as_array().unwrap().iter().enumerate() {
        assert_eq!(test["executions"]["first"], index * 3);
        assert_eq!(test["executions"]["count"], 3);
        assert_eq!(test["verdict"]["kind"], "passed");
    }
    assert_ne!(report["executions"][1]["run"], "r00001");
    let machine_stderr = String::from_utf8_lossy(&output.stderr);
    assert!(machine_stderr.contains("ran up to 4 tests at a time; wall times may be inflated"));
    let human = f.run(&["test", "--jobs", "4"], 0);
    let stderr = String::from_utf8_lossy(&human.stderr);
    let caveat = "ran up to 4 tests at a time; wall times may be inflated";
    let lines: Vec<_> = stderr.lines().collect();
    assert_eq!(lines[lines.len() - 2], caveat);
    let mut cursor = 0;
    for id in ["a", "b", "c", "d"] {
        let next = stderr[cursor..].find(&format!("{id}  ")).unwrap();
        cursor += next + 3;
    }
    for args in [vec!["test"], vec!["test", "--jobs", "1"]] {
        let human = f.run(&args, 0);
        assert!(!String::from_utf8_lossy(&human.stderr).contains("ran up to"));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn concurrent_batch_and_judged_groups_keep_catalog_order() {
    for checked in [false, true] {
        let f = Fixture::new(
            "",
            "set -eu\nn=$(cat); if [ \"$n\" = slow ]; then sleep 1; fi\nprintf 'ok\\n'\n",
        );
        let check = if checked {
            "[check]\nkind='checker'\nvalidator={sources=['validator.sh'],language='script',profile='simple',stdout_cap=4096,stderr_cap=4096}\nchecker={sources=['checker.sh'],language='script',profile='simple',stdout_cap=4096,stderr_cap=4096}\n"
        } else {
            ""
        };
        f.write("problems/p/problem.toml", format!("schema=1\n[problem]\nid='local:p'\n[config]\nlanguage='script'\n[config.run]\nstdout_cap=4096\nstderr_cap=4096\n{check}"));
        f.write("problems/p/validator.sh", "exit 0\n");
        f.write("problems/p/checker.sh", "cmp \"$2\" \"$3\"\n");
        let mut catalog = String::from("schema=1\n");
        for (index, id) in ["a", "b", "c", "d"].into_iter().enumerate() {
            catalog.push_str(&format!("[[test]]\nid='{id}'\ninput='tests/{id}.in'\nanswer='tests/{id}.ans'\norigin='custom'\nenabled=true\n"));
            f.write(
                &format!("problems/p/tests/{id}.in"),
                if index == 0 { "slow" } else { "fast" },
            );
            f.write(&format!("problems/p/tests/{id}.ans"), "ok\n");
        }
        f.write("problems/p/tests.toml", catalog);
        let output = f.run(&["test", "--jobs", "4", "--events"], 0);
        let mut sequence = 0;
        let mut progress = 0;
        let mut finished = Vec::new();
        let mut solutions = std::collections::BTreeMap::new();
        for line in output
            .stdout
            .split(|b| *b == b'\n')
            .filter(|b| !b.is_empty())
        {
            let event: Value = serde_json::from_slice(line).unwrap();
            if event.get("seq").is_none() {
                continue;
            }
            if event["event"] == "run_started" && event["role"]["kind"] == "test" {
                solutions.insert(
                    event["run"].as_str().unwrap().to_owned(),
                    event["role"]["test"].as_str().unwrap().to_owned(),
                );
            }
            if event["event"] == "job_finished" {
                assert_eq!(
                    event["seq"].as_str().unwrap().parse::<u64>().unwrap(),
                    sequence + event["dropped"].as_str().unwrap().parse::<u64>().unwrap()
                );
            } else {
                sequence = event["seq"].as_str().unwrap().parse::<u64>().unwrap() + 1;
            }
            if event["event"] == "progress" {
                let done = event["done"].as_u64().unwrap();
                assert!(done > progress);
                progress = done;
            }
            if event["event"] == "run_finished" {
                if let Some(test) = solutions.get(event["run"].as_str().unwrap()) {
                    finished.push(test.clone());
                }
            }
        }
        assert!(progress >= 4);
        assert_ne!(finished[0], "a", "later tests must finish first");
        let output = f.run(&["test", "--jobs", "4", "--json"], 0);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let count = if checked { 3 } else { 1 };
        for (index, test) in report["tests"].as_array().unwrap().iter().enumerate() {
            assert_eq!(test["id"], ["a", "b", "c", "d"][index]);
            assert_eq!(test["executions"]["first"], index * count);
            assert_eq!(test["executions"]["count"], count);
            assert_eq!(test["verdict"]["kind"], "passed");
        }
    }
}

#[test]
fn jobs_parser_accepts_only_test_and_defaults_to_one() {
    use clap::Parser;
    use cpforge::cli::{Cli, Command};
    let cli = Cli::try_parse_from(["cpf", "test"]).unwrap();
    let Some(Command::Test { jobs, .. }) = cli.command else {
        panic!("test command");
    };
    assert_eq!(jobs.unwrap_or(1), 1);
    for jobs in ["1", "2", "3", "4"] {
        Cli::try_parse_from(["cpf", "test", "--jobs", jobs]).unwrap();
        Cli::try_parse_from(["cpf", "test", "--watch", "--jobs", jobs]).unwrap();
    }
    Cli::try_parse_from([
        "cpf",
        "test",
        "--jobs",
        "1",
        "--replay-transcript",
        "20260101000000000-0123456789abcdef/a",
    ])
    .unwrap();
}
