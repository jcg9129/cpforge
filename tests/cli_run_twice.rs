//! Two-pass jobs through the real CLI, with bounded child waits.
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
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        output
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
    for (args, message) in [
        (vec!["run"], "run-twice needs cpf test"),
        (vec!["stress", "--json"], "two-pass stress"),
        (
            vec![
                "stress",
                "--replay",
                "f-0123456789abcdef0123456789abcdef-0-0",
                "--json",
            ],
            "two-pass stress",
        ),
        (
            vec![
                "stress",
                "--replay-binaries",
                "f-0123456789abcdef0123456789abcdef-0-0",
                "--json",
            ],
            "two-pass stress",
        ),
        (vec!["interactor-test", "--json"], "interactor"),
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
