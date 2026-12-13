//! File-set targets through the real command boundary.
#[allow(dead_code)]
mod storage_support;

use serde_json::Value;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use storage_support::Directory;

struct Fixture(Directory, &'static str);
impl Fixture {
    fn new(settings: &str) -> Self {
        let f = Self(Directory::new(), "p");
        f.write("cpforge.toml", "schema=1\n[run]\nstdout_cap=4\n[languages.script]\nextensions=['sh']\nsources=['main.sh']\nbuild=false\n[languages.script.run]\nargv=['sh','{source}']\n[commands.dependent]\nneeds_build=true\nargv=['unused']\n[commands.each]\nfor_each_test=true\nargv=['unused']\n[commands.metadata]\nargv=['sh','-c','printf metadata']\n");
        f.write("user.toml", "schema=1\n");
        f.write(
            ".cpforge/job-seq",
            "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
        );
        f.problem(settings);
        f.catalog("");
        f.write("problems/p/tests/a.in", "input a\n");
        f.write("problems/p/tests/b.in", "input b\n");
        f.write("problems/p/tests/a.ans", "ok\n");
        f.write("problems/p/tests/b.ans", "ok\n");
        f.write("problems/p/outputs/a.out", "ok\n");
        f.write("problems/p/outputs/b.out", "ok\n");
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
        self.write(
            "problems/p/problem.toml",
            format!("schema=1\n[problem]\nid='local:p'\nkind='output_only'\n{settings}\n"),
        );
    }
    fn catalog(&self, first: &str) {
        self.write("problems/p/tests.toml", format!("schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\nanswer='tests/a.ans'\norigin='custom'\nenabled=true\n{first}\n[[test]]\nid='b'\ninput='tests/b.in'\nanswer='tests/b.ans'\norigin='custom'\nenabled=true\n"));
    }
    fn run(&self, args: &[&str], code: i32) -> Output {
        self.run_env(args, &[], code)
    }
    fn run_env(&self, args: &[&str], env: &[(&str, &str)], code: i32) -> Output {
        let child = Command::new(env!("CARGO_BIN_EXE_cpf"))
            .current_dir(&self.0.0)
            .arg("--config")
            .arg(self.path("user.toml"))
            .args(["--problem", self.1])
            .args(args)
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .env_remove("CPF_STORAGE_JUDGE_FAULT")
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let out = Self::finish(child);
        assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
        out
    }
    fn finish(mut child: std::process::Child) -> Output {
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
                panic!("submit command exceeded real-time watchdog");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        Output {
            status,
            stdout: out.join().unwrap(),
            stderr: err.join().unwrap(),
        }
    }
    fn test(&self, code: i32) -> Option<Value> {
        let out = self.run(&["test", "--json"], if cfg!(windows) { 10 } else { code });
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        if cfg!(windows) {
            assert!(value["job"].is_null());
            return None;
        }
        assert_eq!(value["outcome"], "finished");
        cpforge::report::wire::read::read_document_kind(&out.stdout).unwrap();
        assert_eq!(value["target"]["kind"], "files");
        for key in ["language", "profile", "run_deadline"] {
            assert!(value["target"][key].is_null());
        }
        assert!(value["build"].is_null());
        for test in value["tests"].as_array().unwrap() {
            assert!(test["class"].is_null());
            assert!(test["solution"].is_null());
            assert!(test["passes"].is_null());
            assert_eq!(test["output_file"]["source"], "submitted");
        }
        assert!(
            value["executions"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["role"]["kind"] != "test")
        );
        Some(value)
    }
    fn no_job(&self) {
        assert!(!self.path(".cpforge/runs").exists());
        assert_eq!(
            fs::read_to_string(self.path(".cpforge/job-seq")).unwrap(),
            "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n"
        );
    }
}

#[test]
fn full_file_submission_has_tests_without_executions_and_frozen_copies() {
    let f = Fixture::new("");
    let config = f.run(&["config", "show", "--json"], 0);
    let config: Value = serde_json::from_slice(&config.stdout).unwrap();
    assert_eq!(
        config["config"]["output_only"]["files"],
        "outputs/{test}.out"
    );
    assert!(config["capture_checks"].as_array().unwrap().is_empty());
    let Some(report) = f.test(0) else { return };
    assert_eq!(report["result"]["verdict"], "passed");
    assert!(report["executions"].as_array().unwrap().is_empty());
    assert_eq!(report["tests"].as_array().unwrap().len(), 2);
    let job = f.path(report["job"]["dir"].as_str().unwrap());
    let frozen = job.join("inputs").join("outputs").join("a.out");
    assert_eq!(fs::read(&frozen).unwrap(), b"ok\n");
    f.write("problems/p/outputs/a.out", "no\n");
    assert_eq!(fs::read(&frozen).unwrap(), b"ok\n");
    let manifest: Value =
        serde_json::from_slice(&fs::read(job.join("inputs").join("capture.json")).unwrap())
            .unwrap();
    assert_eq!(manifest["outputs"][0]["state"], "captured");
    assert_eq!(manifest["outputs"][1]["test"], "b");
}

#[test]
fn missing_is_completed_wa_even_without_an_answer_and_has_zero_group_credit() {
    let f = Fixture::new(
        "[check]\nscoring={groups=true}\n[[check.groups]]\nname='all'\npoints=100\npolicy='min'\ntests=['*']",
    );
    fs::remove_file(f.path("problems/p/outputs/a.out")).unwrap();
    f.catalog("");
    // Absence of an answer is independent from the missing submitted output.
    let catalog = fs::read_to_string(f.path("problems/p/tests.toml")).unwrap();
    f.write(
        "problems/p/tests.toml",
        catalog.replace("answer='tests/a.ans'\n", ""),
    );
    let Some(report) = f.test(1) else { return };
    let test = &report["tests"][0];
    assert_eq!(
        test["verdict"],
        serde_json::json!({"kind":"wrong_answer","reason":"missing_output"})
    );
    assert_eq!(
        test["check"],
        serde_json::json!({"kind":"failed","fail":"wrong_answer","reason":"missing_output","diag":null})
    );
    assert_eq!(report["result"]["score"]["value"], "0");
    assert_eq!(report["tests"][1]["verdict"]["kind"], "passed");
    let human = f.run(&["test"], 1);
    let text = String::from_utf8_lossy(&human.stderr);
    assert!(
        text.contains("WA: missing submitted output outputs/a.out"),
        "{text}"
    );
    assert!(text.contains("(output-only)"), "{text}");
}

#[test]
fn output_cap_is_enforced_while_capturing_and_partial_copies_are_removed() {
    for (bytes, code, kind) in [(3, 0, "captured"), (4, 0, "captured"), (5, 1, "too_large")] {
        let f = Fixture::new("");
        f.write("problems/p/outputs/a.out", vec![b'x'; bytes]);
        f.write("problems/p/tests/a.ans", vec![b'x'; bytes]);
        let Some(report) = f.test(code) else { continue };
        let output = &report["tests"][0]["output_file"];
        assert_eq!(output["kind"], kind);
        assert_eq!(output["bytes"], bytes.to_string());
        if bytes == 5 {
            assert_eq!(report["result"]["verdict"], "output_rejected");
            assert!(output["path"].is_null());
            assert!(output["sha256"].is_null());
            let job = f.path(report["job"]["dir"].as_str().unwrap());
            assert!(!job.join("inputs").join("outputs").join("a.out").exists());
            let out = f.run(&["test"], 1);
            assert!(
                String::from_utf8_lossy(&out.stderr)
                    .contains("OUTPUT-REJECTED: submitted output exceeds 4 bytes")
            );
        }
    }
}

#[test]
fn mixed_file_observations_complete_without_solution_executions() {
    let f = Fixture::new(
        "[check]\nscoring={groups=true}\n[[check.groups]]\nname='all'\npoints=90\npolicy='mean'\ntests=['*']",
    );
    let catalog = fs::read_to_string(f.path("problems/p/tests.toml")).unwrap();
    f.write("problems/p/tests.toml", format!("{catalog}\n[[test]]\nid='c'\ninput='tests/c.in'\nanswer='tests/c.ans'\norigin='custom'\nenabled=true\n"));
    f.write("problems/p/tests/c.in", "input c\n");
    f.write("problems/p/tests/c.ans", "ok\n");
    f.write("problems/p/outputs/c.out", "ok\n");
    fs::remove_file(f.path("problems/p/outputs/a.out")).unwrap();
    f.write("problems/p/outputs/b.out", "large");
    let Some(report) = f.test(1) else { return };
    assert_eq!(report["result"]["verdict"], "output_rejected");
    assert_eq!(report["result"]["counts"]["tests"], 3);
    assert_eq!(report["result"]["counts"]["by_verdict"]["wrong_answer"], 1);
    assert_eq!(
        report["result"]["counts"]["by_verdict"]["output_rejected"],
        1
    );
    assert_eq!(report["result"]["counts"]["by_verdict"]["passed"], 1);
    assert_eq!(report["result"]["score"]["value"], "30");
    assert!(report["executions"].as_array().unwrap().is_empty());
    for (test, kind) in
        report["tests"]
            .as_array()
            .unwrap()
            .iter()
            .zip(["missing", "too_large", "captured"])
    {
        assert_eq!(test["output_file"]["kind"], kind);
        assert_eq!(test["executions"], serde_json::json!({"first":0,"count":0}));
    }
}

#[cfg(unix)]
#[test]
fn scored_named_checker_and_group_dependencies_use_file_results() {
    let f = Fixture::new(
        "[check]\nkind='checker'\nchecker={sources=['judge.sh'],language='script',profile='simple'}\nscoring={points=true,scale=100,aggregation='groups'}\n[[check.groups]]\nname='base'\npoints=20\ntests=['a']\n[[check.groups]]\nname='dependent'\npoints=80\ntests=['b']\nrequires=['base']\n[check.checkers.fraction]\nsources=['points.sh']\nlanguage='script'\nprofile='testlib'",
    );
    f.write("problems/p/judge.sh", "cmp \"$2\" \"$3\"\n");
    f.write(
        "problems/p/points.sh",
        "printf \"<result outcome='points' points='25'/>\" > \"$4\"\nexit 7\n",
    );
    f.catalog("check={checker='fraction'}");
    let report = f.test(1).unwrap();
    assert_eq!(report["tests"][0]["verdict"]["kind"], "scored");
    assert_eq!(report["tests"][0]["score"], "25");
    assert_eq!(report["tests"][1]["score"], "100");
    assert_eq!(report["result"]["score"]["value"], "5");
    assert_eq!(report["result"]["score"]["groups"][1]["state"], "blocked");
    assert_eq!(report["tests"][0]["judges"][0]["name"], "fraction");
    assert_eq!(report["executions"].as_array().unwrap().len(), 2);
}

#[test]
fn patterns_and_explicit_solution_declarations_refuse_before_admission() {
    for pattern in [
        "../{test}.out",
        "/{test}",
        ".cpforge/runs/{test}",
        "outputs/{test}/{test}",
        "outputs/{unknown}",
        "outputs/{test}\\bad",
    ] {
        let f = Fixture::new(&format!("[output_only]\nfiles='{pattern}'"));
        f.run(&["test", "--json"], 7);
        f.no_job();
    }
    let f = Fixture::new(&format!(
        "[output_only]\nfiles='{{test}}/{}'",
        "x".repeat(1024)
    ));
    f.run(&["test", "--json"], 7);
    f.no_job();
    for key in [
        "language='script'",
        "sources=['main.sh']",
        "entry='main'",
        "io={output='out'}",
        "run={argv=['unused']}",
        "build={argv=['unused']}",
        "solution_files=[]",
        "support_files=[]",
    ] {
        let f = Fixture::new(&format!("[config]\n{key}"));
        f.run(&["config", "check"], 7);
        f.no_job();
    }
}

#[test]
fn disabled_files_are_ignored_and_custom_mapping_captures_only_the_selection() {
    let f = Fixture::new("[output_only]\nfiles='answers/{test}/result'");
    f.write("problems/p/answers/a/result", "ok\n");
    f.write("problems/p/answers/b/result", "ok\n");
    let out = f.run(
        &["test", "--case", "b", "--json"],
        if cfg!(windows) { 10 } else { 0 },
    );
    if cfg!(windows) {
        return;
    }
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["tests"].as_array().unwrap().len(), 1);
    assert_eq!(report["tests"][0]["id"], "b");
    let job = f.path(report["job"]["dir"].as_str().unwrap());
    assert!(!job.join("inputs").join("outputs").join("a.out").exists());
    assert!(job.join("inputs").join("outputs").join("b.out").is_file());
    let catalog = fs::read_to_string(f.path("problems/p/tests.toml")).unwrap();
    f.write(
        "problems/p/tests.toml",
        catalog.replacen("enabled=true", "enabled=false", 1),
    );
    f.write("problems/p/answers/a/result", "ignored oversized output");
    let report = f.test(0).unwrap();
    assert_eq!(report["tests"].as_array().unwrap().len(), 1);
    assert_eq!(report["tests"][0]["id"], "b");
}

#[test]
fn selecting_disabled_output_only_tests_refuses_before_admission() {
    for cases in [&["a"][..], &["b", "a"], &["a", "b"]] {
        let f = Fixture::new("");
        let catalog = fs::read_to_string(f.path("problems/p/tests.toml")).unwrap();
        f.write(
            "problems/p/tests.toml",
            catalog.replace("enabled=true", "enabled=false"),
        );
        let mut args = vec!["test", "--json"];
        for &case in cases {
            args.extend(["--case", case]);
        }
        let out = f.run(&args, if cfg!(windows) { 10 } else { 7 });
        let refusal: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(refusal["job"].is_null());
        assert_eq!(refusal["outcome"], "refused");
        f.no_job();
        if cfg!(windows) {
            continue;
        }
        let message = String::from_utf8_lossy(&out.stderr);
        assert!(message.contains("disabled output-only tests"), "{message}");
        assert!(message.contains("no output path to judge"), "{message}");
        let disabled = if cases.len() == 1 { "a" } else { "a, b" };
        assert!(message.contains(&format!(": {disabled}")), "{message}");
    }
    let f = Fixture::new("");
    let catalog = fs::read_to_string(f.path("problems/p/tests.toml")).unwrap();
    f.write(
        "problems/p/tests.toml",
        catalog.replacen("enabled=true", "enabled=false", 1),
    );
    let out = f.run(
        &["test", "--case", "b", "--case", "a", "--json"],
        if cfg!(windows) { 10 } else { 7 },
    );
    if !cfg!(windows) {
        assert!(String::from_utf8_lossy(&out.stderr).contains(": a"));
    }
    f.no_job();
}

#[cfg(unix)]
#[test]
fn links_and_hard_link_aliases_are_refused_even_outside_the_selection() {
    use std::os::unix::fs::symlink;
    for hard in [false, true] {
        let f = Fixture::new("");
        fs::remove_file(f.path("problems/p/outputs/b.out")).unwrap();
        if hard {
            fs::hard_link(
                f.path("problems/p/outputs/a.out"),
                f.path("problems/p/outputs/b.out"),
            )
            .unwrap();
        } else {
            symlink("a.out", f.path("problems/p/outputs/b.out")).unwrap();
        }
        let out = f.run(&["test", "--case", "a", "--json"], 7);
        if hard {
            let message = String::from_utf8_lossy(&out.stderr);
            assert!(
                message.contains("tests.toml")
                    && message.contains("test a")
                    && message.contains("test b"),
                "{message}"
            );
        }
        f.no_job();
    }
    let f = Fixture::new("");
    fs::rename(
        f.path("problems/p/outputs"),
        f.path("problems/p/real-outputs"),
    )
    .unwrap();
    symlink("real-outputs", f.path("problems/p/outputs")).unwrap();
    f.run(&["test", "--json"], 7);
    f.no_job();
}

#[test]
fn program_commands_refuse_with_the_file_target_message() {
    let f = Fixture::new("");
    for args in [
        vec!["run"],
        vec!["build"],
        vec!["stress"],
        vec![
            "stress",
            "--replay",
            "f-0123456789abcdef0123456789abcdef-0-0",
        ],
        vec![
            "stress",
            "--replay-binaries",
            "f-0123456789abcdef0123456789abcdef-0-0",
        ],
        vec!["stress", "ls"],
        vec!["interactor-test"],
        vec!["cmd", "dependent"],
        vec!["cmd", "each"],
    ] {
        let out = f.run(&args, 7);
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("the problem is output-only"),
            "{out:?}"
        );
        f.no_job();
    }
    f.run(&["cmd", "metadata"], if cfg!(windows) { 10 } else { 0 });
}

#[test]
fn doctor_describes_file_capture_without_probing_a_solution_tool() {
    let f = Fixture::new("");
    let out = f.run(&["doctor"], 0);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains(
            "target: files; pattern outputs/{test}.out; capture cap 4 bytes; no solution tool"
        ),
        "{text}"
    );
    assert!(!text.contains("languages.script.run:"), "{text}");
    f.no_job();
}

#[test]
fn file_set_source_copy_submission_and_missing_rejection() {
    let f = Fixture::new("");
    let out = f.run(&["submit", "--source-copy", "--json"], 0);
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    let submission = &doc["submission"];
    assert_eq!(submission["target_kind"], "files");
    assert_eq!(submission["tested"], false);
    let version = f
        .path(".cpforge/submit/p")
        .join(submission["id"].as_str().unwrap());
    assert_eq!(
        fs::read(version.join("files").join("outputs").join("a.out")).unwrap(),
        b"ok\n"
    );
    let text = fs::read_to_string(version.join("manifest.toml")).unwrap();
    let manifest: toml_edit::DocumentMut = text.parse().unwrap();
    assert!(manifest.get("language").is_none());
    assert_eq!(manifest["mapping"].as_array_of_tables().unwrap().len(), 2);
    let current = fs::read(f.path(".cpforge/submit/p/current")).unwrap();
    fs::remove_file(f.path("problems/p/outputs/b.out")).unwrap();
    f.run(&["submit", "--source-copy"], 7);
    assert_eq!(
        fs::read(f.path(".cpforge/submit/p/current")).unwrap(),
        current
    );
    f.write("problems/p/outputs/b.out", "large");
    f.run(&["submit", "--source-copy"], 7);
    assert_eq!(
        fs::read(f.path(".cpforge/submit/p/current")).unwrap(),
        current
    );
}

#[cfg(unix)]
#[test]
fn submission_stage_receives_separate_copies_of_the_complete_file_set() {
    let f = Fixture::new(
        "[output_only.submit]\nargv=['sh','-c','test -f \"$1/outputs/a.out\" && test -f \"$1/outputs/b.out\" && printf changed > \"$1/outputs/a.out\"','pack','{submit_dir}']",
    );
    let out = f.run(&["submit", "--json"], 0);
    cpforge::report::wire::read::read_document_kind(&out.stdout).unwrap();
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["target"]["kind"], "files");
    assert_eq!(report["target"]["check"]["kind"], "compare");
    assert!(report["target"]["language"].is_null());
    assert!(report["tests"].as_array().unwrap().is_empty());
    assert_eq!(report["executions"].as_array().unwrap().len(), 1);
    assert_eq!(report["executions"][0]["stage"], "submit");
    let submission = &report["submission"];
    assert_eq!(submission["target_kind"], "files");
    assert_eq!(submission["tested"], false);
    let job = f.path(report["job"]["dir"].as_str().unwrap());
    assert_eq!(
        fs::read(job.join("inputs").join("outputs").join("a.out")).unwrap(),
        b"ok\n"
    );
    let version = f
        .path(".cpforge/submit/p")
        .join(submission["id"].as_str().unwrap());
    assert_eq!(
        fs::read(version.join("files").join("outputs").join("a.out")).unwrap(),
        b"changed"
    );
    f.problem("[output_only.submit]\ntest=true\nargv=['unused']");
    let out = f.run(&["submit"], 7);
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("packaged output-only artifact testing is unsupported")
    );
}

#[cfg(unix)]
#[test]
fn empty_input_mapping_can_be_packaged_and_keeps_the_configured_cap_fingerprint() {
    let f = Fixture::new(
        "[output_only.submit]\nargv=['sh','-c','printf packed > \"$1/archive\"','package','{submit_dir}']",
    );
    let catalog = fs::read_to_string(f.path("problems/p/tests.toml")).unwrap();
    f.write(
        "problems/p/tests.toml",
        catalog.replace("enabled=true", "enabled=false"),
    );
    let out = f.run(&["submit", "--json"], 0);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let version = f
        .path(".cpforge/submit/p")
        .join(report["submission"]["id"].as_str().unwrap());
    let manifest: toml_edit::DocumentMut = fs::read_to_string(version.join("manifest.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert!(manifest["mapping"].as_array().unwrap().is_empty());
    assert_eq!(
        manifest["inputs_sha256"].as_str(),
        report["submission"]["inputs_sha256"].as_str()
    );
    let status = f.run(&["status"], 0);
    assert!(!String::from_utf8_lossy(&status.stdout).contains("output files changed"));
    let current = fs::read(f.path(".cpforge/submit/p/current")).unwrap();
    f.run(&["submit", "--source-copy"], 7);
    assert_eq!(
        fs::read(f.path(".cpforge/submit/p/current")).unwrap(),
        current
    );
}

#[cfg(unix)]
#[test]
fn validators_precede_missing_and_oversize_and_checker_overrides_use_frozen_outputs() {
    let f = Fixture::new(
        "[check]\nkind='checker'\nchecker={sources=['judge.sh'],language='script',profile='simple'}\nvalidator={sources=['validate.sh'],language='script',profile='simple'}\n[check.checkers.named]\nsources=['judge.sh']\nlanguage='script'\nprofile='simple'",
    );
    f.write("problems/p/judge.sh", "cmp \"$2\" \"$3\"\n");
    f.write("problems/p/validate.sh", "exit 0\n");
    f.catalog("check={checker='named'}");
    let report = f.test(0).unwrap();
    assert_eq!(report["tests"][0]["judges"][0]["name"], "named");
    assert_eq!(report["executions"].as_array().unwrap().len(), 4);
    f.write("problems/p/validate.sh", "exit 1\n");
    fs::remove_file(f.path("problems/p/outputs/a.out")).unwrap();
    f.write("problems/p/outputs/b.out", "large");
    let report = f.test(5).unwrap();
    for test in report["tests"].as_array().unwrap() {
        assert_eq!(test["verdict"]["kind"], "checker_failed");
        assert_eq!(test["validation"]["outcome"], "invalid");
    }
    assert!(
        report["executions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["stage"] == "checker")
            .all(|e| e["coverage"]["kind"] == "skipped")
    );
}

#[cfg(unix)]
#[test]
fn judge_builds_use_frozen_files_and_compare_overrides_do_not_run_checkers() {
    let f = Fixture::new(
        "[check]\nkind='checker'\nchecker={sources=['judge.sh'],language='judge',profile='simple'}",
    );
    let workspace = fs::read_to_string(f.path("cpforge.toml")).unwrap();
    // §7 guards workspace argv operands. Environment access is deliberately
    // unsandboxed; use it only to mutate the live output after capture.
    let live_path = f.path("problems/p/outputs/b.out");
    let live = toml_edit::Value::from(live_path.to_str().unwrap());
    f.write("cpforge.toml", format!("{workspace}\n[languages.judge]\nextensions=['judge']\nsources=['judge.sh']\nartifacts={{file='judge.sh'}}\n[languages.judge.build]\nargv=['sh','-c','cp \"$1\" \"$2\" && printf no > \"$CPF_TEST_LIVE_OUTPUT\"','copy','{{source}}','{{artifact}}']\nenv={{CPF_TEST_LIVE_OUTPUT={live}}}\n[languages.judge.run]\nargv=['sh','{{artifact}}']\n"));
    f.write("problems/p/judge.sh", "cmp \"$2\" \"$3\"\n");
    f.catalog("check={compare={exact=true}}");
    let report = f.test(0).unwrap();
    assert_eq!(report["executions"].as_array().unwrap().len(), 2);
    assert_eq!(report["executions"][0]["role"]["kind"], "role_build");
    assert_eq!(report["roles"][0]["build"]["result"]["kind"], "succeeded");
    assert_eq!(report["capture"]["check"]["kind"], "checked");
    assert_eq!(report["capture"]["counts"]["sources"], 0);
    assert_eq!(report["roles"][0]["capture"]["counts"]["sources"], 1);
    assert_eq!(report["tests"][0]["executions"]["count"], 0);
    assert_eq!(report["tests"][1]["executions"]["count"], 1);
    assert_eq!(fs::read(f.path("problems/p/outputs/b.out")).unwrap(), b"no");
    let job = f.path(report["job"]["dir"].as_str().unwrap());
    assert_eq!(
        fs::read(job.join("inputs").join("outputs").join("b.out")).unwrap(),
        b"ok\n"
    );
    f.write("problems/p/outputs/b.out", "ok\n");
    f.write("problems/p/tests/a.ans", "different\n");
    let report = f.test(1).unwrap();
    assert_eq!(report["tests"][0]["verdict"]["kind"], "wrong_answer");
}

#[cfg(unix)]
#[test]
fn missing_checker_output_without_an_answer_is_zero_points_and_skips_checker() {
    let f = Fixture::new(
        "[check]\nkind='checker'\nscoring={points=true,scale=100}\nchecker={sources=['judge.sh'],language='script',profile='simple'}",
    );
    f.write("problems/p/judge.sh", "exit 0\n");
    fs::remove_dir_all(f.path("problems/p/outputs")).unwrap();
    let catalog = fs::read_to_string(f.path("problems/p/tests.toml")).unwrap();
    f.write(
        "problems/p/tests.toml",
        catalog
            .replace("answer='tests/a.ans'\n", "")
            .replace("answer='tests/b.ans'\n", ""),
    );
    let report = f.test(1).unwrap();
    assert_eq!(report["result"]["score"]["value"], "0");
    for test in report["tests"].as_array().unwrap() {
        assert_eq!(test["score"], "0");
        assert_eq!(test["verdict"]["reason"], "missing_output");
    }
    for execution in report["executions"].as_array().unwrap() {
        assert_eq!(execution["coverage"]["kind"], "skipped");
        assert_eq!(execution["coverage"]["reason"], "not_eligible");
    }
}

#[cfg(unix)]
#[test]
fn judge_startup_failure_retains_captured_outputs_and_is_infrastructure() {
    use std::os::unix::fs::PermissionsExt;

    for role in ["checker", "validator"] {
        let kind = if role == "checker" {
            "kind='checker'\n"
        } else {
            ""
        };
        let f = Fixture::new(&format!(
            "[check]\n{kind}{role}={{program='judge',profile='simple'}}"
        ));
        f.write("problems/p/judge", "#!/cpf-missing-judge-interpreter\n");
        fs::set_permissions(
            f.path("problems/p/judge"),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        let report = f.test(10).unwrap();
        assert_eq!(report["result"]["verdict"], "infrastructure");
        assert_eq!(report["tests"][0]["verdict"]["kind"], "infrastructure");
        assert_eq!(
            report["executions"][0]["coverage"]["reason"]["kind"],
            "create_failed"
        );
        for test in report["tests"].as_array().unwrap() {
            assert_eq!(test["output_file"]["kind"], "captured");
        }
        // A create failure is admitted with a record (§2.1); only retention
        // exhaustion closes later admission. Each test attempts its own judge.
        for execution in report["executions"].as_array().unwrap() {
            assert_eq!(execution["coverage"]["kind"], "not_started");
            assert_eq!(execution["coverage"]["reason"]["kind"], "create_failed");
            assert!(execution["run"].is_string());
            assert!(execution["record"].is_object());
        }
    }
}

#[cfg(unix)]
#[test]
fn checker_crashes_and_report_protocol_failures_remain_judge_failures() {
    for (profile, body) in [("simple", "exit 3\n"), ("testlib", "exit 0\n")] {
        let f = Fixture::new(&format!(
            "[check]\nkind='checker'\nchecker={{sources=['judge.sh'],language='script',profile='{profile}'}}"
        ));
        f.write("problems/p/judge.sh", body);
        let report = f.test(5).unwrap();
        for test in report["tests"].as_array().unwrap() {
            assert_eq!(test["verdict"]["kind"], "checker_failed");
            assert_eq!(test["output_file"]["kind"], "captured");
        }
    }
}

#[cfg(unix)]
#[test]
fn status_tracks_mapping_contents_missing_markers_and_subset_facts() {
    let f = Fixture::new("");
    fs::remove_file(f.path("problems/p/outputs/a.out")).unwrap();
    f.test(1).unwrap();
    let status = f.run(&["status", "--json"], 0);
    let status: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(
        status["problems"][0]["targets"][0]["comparison"],
        "unchanged"
    );
    f.write("problems/p/outputs/a.out", "ok\n");
    let status = f.run(&["status", "--json"], 0);
    let status: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(
        status["problems"][0]["targets"][0]["comparison"],
        "source_changed"
    );
    f.test(0).unwrap();
    f.problem("[output_only]\nfiles='answers/{test}.out'");
    f.write("problems/p/answers/a.out", "ok\n");
    f.write("problems/p/answers/b.out", "ok\n");
    let status = f.run(&["status", "--json"], 0);
    let status: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(
        status["problems"][0]["targets"][0]["comparison"],
        "source_changed"
    );
    f.run(&["test", "--case", "b", "--json"], 0);
    let status = f.run(&["status", "--json"], 0);
    let status: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(
        status["problems"][0]["targets"][0]["comparison"],
        "source_and_tests_changed"
    );
    f.run(&["submit", "--source-copy"], 0);
    f.write("problems/p/answers/a.out", "no\n");
    let status = f.run(&["status"], 0);
    assert!(String::from_utf8_lossy(&status.stdout).contains("output files changed"));
}

#[test]
fn remote_submission_and_packaged_testing_refuse_before_admission() {
    let mut f = Fixture::new("[output_only.submit]\ntest=true\nargv=['unused']");
    let out = f.run(&["submit"], 7);
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("packaged output-only artifact testing is unsupported")
    );
    f.no_job();
    f.problem("");
    let problem = fs::read_to_string(f.path("problems/p/problem.toml")).unwrap();
    f.write(
        "problems/p/problem.toml",
        problem.replace("local:p", "atcoder:abc001_a"),
    );
    fs::rename(f.path("problems/p"), f.path("problems/atcoder-abc001_a")).unwrap();
    f.1 = "atcoder:abc001_a";
    let out = f.run(&["submit", "--source-copy"], 7);
    assert!(String::from_utf8_lossy(&out.stderr).contains("output-only submission is local only"));
    f.no_job();
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn capture_io_faults_close_test_admission_without_a_fact_or_fingerprint() {
    for fault in [
        "submitted_permission",
        "submitted_read",
        "submitted_write",
        "submitted_reserve",
    ] {
        let f = Fixture::new(
            "[check]\nkind='checker'\nchecker={sources=['judge.sh'],language='script',profile='simple'}",
        );
        f.write("problems/p/judge.sh", "exit 0\n");
        let out = f.run_env(
            &["test", "--json"],
            &[("CPF_STORAGE_JUDGE_FAULT", fault)],
            10,
        );
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        cpforge::report::wire::read::read_document_kind(&out.stdout).unwrap();
        assert_eq!(report["outcome"], "finished");
        assert_eq!(report["result"]["verdict"], "infrastructure");
        assert_eq!(report["tests"][0]["verdict"]["kind"], "infrastructure");
        assert_eq!(report["tests"][0]["output_file"]["kind"], "io_error");
        assert!(report["fingerprints"]["source"].is_null());
        assert!(!f.path(".cpforge/facts/p/solution.toml").exists());
        for execution in report["executions"].as_array().unwrap() {
            assert_eq!(execution["coverage"]["kind"], "skipped");
            assert_eq!(execution["coverage"]["reason"], "admission_closed");
        }
        let job = f.path(report["job"]["dir"].as_str().unwrap());
        assert!(!job.join("inputs").join("outputs").join("a.out").exists());
        let out = f.run_env(
            &["submit", "--source-copy", "--json"],
            &[("CPF_STORAGE_JUDGE_FAULT", fault)],
            10,
        );
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_ne!(report["submission"]["publication"]["kind"], "published");
        assert!(!f.path(".cpforge/submit/p/current").exists());
    }
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn checker_staging_and_report_read_failures_are_infrastructure() {
    for fault in ["output_write", "report_read"] {
        let f = Fixture::new(
            "[check]\nkind='checker'\nchecker={sources=['judge.sh'],language='script',profile='testlib'}",
        );
        // Supply a valid testlib report; the fault, rather than malformed
        // judge output, must determine infrastructure.
        f.write(
            "problems/p/judge.sh",
            "printf '<result outcome=\"accepted\"/>\\n' > \"$4\"\n",
        );
        let out = f.run_env(
            &["test", "--json"],
            &[("CPF_STORAGE_JUDGE_FAULT", fault)],
            10,
        );
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["result"]["verdict"], "infrastructure");
        assert_eq!(report["tests"][0]["verdict"]["kind"], "infrastructure");
    }
}
