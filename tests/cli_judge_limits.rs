use clap::Parser;
use cpforge::cli::{Cli, Command};
use cpforge::config::judge_limits::Mode;

#[test]
fn judge_flags_are_validated_and_specific_modes_win_independent_of_order() {
    for command in ["test", "run", "stress", "submit-prep", "interactor-test"] {
        for flag in ["--judge-limits", "--judge-time", "--judge-memory"] {
            for mode in ["off", "warn", "enforce"] {
                Cli::try_parse_from(["cpf", command, flag, mode]).unwrap();
            }
            let error = Cli::try_parse_from(["cpf", command, flag, "yes"]).unwrap_err();
            let message = error.to_string();
            assert!(
                message.contains("off") && message.contains("warn") && message.contains("enforce"),
                "{message}"
            );
            assert_eq!(error.exit_code(), 2);
        }
    }
    for command in ["build", "doctor"] {
        assert!(Cli::try_parse_from(["cpf", command, "--judge-time=off"]).is_err());
    }
    for flags in [
        ["--judge-limits=off", "--judge-time=enforce"],
        ["--judge-time=enforce", "--judge-limits=off"],
    ] {
        let cli = Cli::try_parse_from(["cpf", "test", flags[0], flags[1]]).unwrap();
        let Command::Test { judge_policy, .. } = cli.command.unwrap() else {
            panic!()
        };
        assert_eq!(judge_policy.judge_limits, Some(Mode::Off));
        assert_eq!(judge_policy.judge_time, Some(Mode::Enforce));
    }
    #[cfg(feature = "ui")]
    Cli::try_parse_from(["cpf", "ui", "--judge-memory=off"]).unwrap();
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod execution {
    use serde_json::Value;
    use std::{
        fs,
        path::{Path, PathBuf},
        process::{Command, Output, Stdio},
    };
    struct Workspace(PathBuf);
    impl Workspace {
        fn new(limits: bool, source: &str) -> Self {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!(
                    "judge-limits-{}",
                    cpforge::build::BuildId::generate().unwrap()
                ));
            fs::create_dir_all(&root).unwrap();
            let workspace = Self(fs::canonicalize(root).unwrap());
            workspace.write("cpforge.toml", "schema=1\n[run]\ndeadline_s=3\n");
            workspace.write("user.toml", "schema=1\n");
            workspace.write(
                ".cpforge/job-seq",
                "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
            );
            workspace.write(
                "problems/p/problem.toml",
                &format!(
                    "schema=1\n[problem]\nid='local:p'\n{}[config]\nlanguage='python'\n",
                    if limits {
                        "[problem.limits]\ntime_ms=1\nmemory_bytes=1\n"
                    } else {
                        ""
                    }
                ),
            );
            workspace.write("problems/p/main.py", source);
            workspace.write("problems/p/tests.toml", "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\nanswer='tests/a.out'\norigin='sample'\nenabled=true\n");
            workspace.write("problems/p/tests/a.in", "");
            workspace.write("problems/p/tests/a.out", "0\n");
            workspace
        }
        fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        fn run(&self, args: &[&str]) -> Output {
            Command::new(env!("CARGO_BIN_EXE_cpf"))
                .current_dir(self.0.join("problems/p"))
                .arg("--config")
                .arg(self.0.join("user.toml"))
                .args(args)
                .stdin(Stdio::null())
                .output()
                .unwrap()
        }
        fn report(&self, args: &[&str]) -> Value {
            let output = self.run(args);
            let report: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
                panic!(
                    "{e}: {} / {}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                )
            });
            assert_eq!(report["outcome"], "finished", "{report}");
            cpforge::report::wire::read::read_job_report(
                &self
                    .0
                    .join(".cpforge/runs")
                    .join(report["job"]["id"].as_str().unwrap())
                    .join("report.json"),
            )
            .unwrap();
            report
        }
    }
    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn warn_preserves_verdict_records_cpu_memory_and_groups_human_warnings() {
        let workspace = Workspace::new(true, "print(0)\n");
        let report = workspace.report(&["test", "--json"]);
        assert_eq!(report["schema"], 4);
        assert_eq!(report["result"]["verdict"], "passed");
        assert_eq!(report["target"]["published_limits"]["time_ms"], 1);
        assert_eq!(report["target"]["judge_limits"]["time"]["mode"], "warn");
        assert_eq!(report["target"]["run_deadline"]["us"], "3000000");
        let over = report["tests"][0]["over_judge"].as_array().unwrap();
        assert!(
            over.iter()
                .any(|o| o["kind"] == "time" && o["basis"] == "cpu")
        );
        assert!(over.iter().any(|o| o["kind"] == "memory"));
        let output = workspace.run(&["test"]);
        assert!(output.status.success());
        let human = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            human.matches("Judge limit warnings (1 run)").count(),
            1,
            "{human}"
        );
        assert_eq!(
            human.matches("over the judge's 0.001 s limit").count(),
            1,
            "{human}"
        );
        assert!(human.contains("1 over judge limits"), "{human}");
    }
    #[test]
    fn two_pass_warnings_record_both_limits_per_pass_and_count_each_run_once() {
        let workspace = Workspace::new(true, "print(0)\n");
        let path = workspace.0.join("problems/p/problem.toml");
        fs::write(
            &path,
            fs::read_to_string(&path)
                .unwrap()
                .replace("id='local:p'", "id='local:p'\nkind='run_twice'"),
        )
        .unwrap();
        let report = workspace.report(&["test", "--json"]);
        assert_eq!(report["result"]["verdict"], "passed");
        let over = report["tests"][0]["over_judge"].as_array().unwrap();
        assert_eq!(over.len(), 4);
        assert_eq!(over.iter().filter(|o| o["kind"] == "time").count(), 2);
        assert_eq!(over.iter().filter(|o| o["kind"] == "memory").count(), 2);
        let output = workspace.run(&["test"]);
        assert!(output.status.success());
        let human = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            human.matches("Judge limit warnings (2 runs)").count(),
            1,
            "{human}"
        );
        assert!(human.contains("2 over judge limits"), "{human}");
    }

    #[test]
    fn memory_enforcement_reports_support_and_emits_fallback_once_per_command() {
        let workspace = Workspace::new(true, "print(0)\n");
        let path = workspace.0.join("problems/p/problem.toml");
        fs::write(
            &path,
            fs::read_to_string(&path)
                .unwrap()
                .replace("memory_bytes=1", "memory_bytes=268435456"),
        )
        .unwrap();
        workspace.write("problems/p/tests.toml", "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\nanswer='tests/a.out'\norigin='sample'\nenabled=true\n[[test]]\nid='b'\ninput='tests/b.in'\nanswer='tests/b.out'\norigin='sample'\nenabled=true\n");
        workspace.write("problems/p/tests/b.in", "");
        workspace.write("problems/p/tests/b.out", "0\n");
        let report = workspace.report(&[
            "test",
            "--judge-time=off",
            "--judge-memory=enforce",
            "--json",
        ]);
        assert_eq!(report["result"]["verdict"], "passed");
        let policy = &report["target"]["judge_limits"];
        let output = workspace.run(&["test", "--judge-time=off", "--judge-memory=enforce"]);
        assert!(output.status.success());
        let human = String::from_utf8_lossy(&output.stderr);
        let doctor = workspace.run(&["doctor"]);
        let doctor = format!(
            "{}{}",
            String::from_utf8_lossy(&doctor.stdout),
            String::from_utf8_lossy(&doctor.stderr)
        );
        assert!(doctor.contains("judge memory enforcement:"), "{doctor}");
        if let Some(reason) = policy["memory_fallback"].as_str() {
            assert_eq!(policy["memory"]["mode"], "warn");
            assert_eq!(human.matches(reason).count(), 1, "{human}");
            assert!(doctor.contains("warning only"), "{doctor}");
        } else {
            assert_eq!(policy["enforced_memory_bytes"], "268435456");
            assert!(doctor.contains("available ("), "{doctor}");
        }
    }

    #[test]
    fn enforce_time_is_exact_cli_deadline_wins_and_off_disables_comparisons() {
        let workspace = Workspace::new(true, "import time\ntime.sleep(.05)\nprint(0)\n");
        let report = workspace.report(&[
            "test",
            "--judge-time=enforce",
            "--judge-memory=off",
            "--json",
        ]);
        assert_eq!(report["target"]["run_deadline"]["us"], "1000");
        assert_eq!(report["target"]["run_deadline"]["source"], "judge");
        assert_eq!(report["result"]["verdict"], "wall_deadline");
        let output = workspace.run(&["test", "--judge-time=enforce", "--judge-memory=off"]);
        assert!(String::from_utf8_lossy(&output.stderr).contains("judge time limit 0.001 s"));
        let report = workspace.report(&[
            "test",
            "--judge-limits=enforce",
            "--judge-memory=off",
            "--deadline=1s",
            "--json",
        ]);
        assert_eq!(report["target"]["run_deadline"]["us"], "1000000");
        assert_eq!(report["target"]["run_deadline"]["source"], "cli");
        assert_eq!(report["result"]["verdict"], "passed");
        let report = workspace.report(&["test", "--judge-limits=off", "--json"]);
        assert_eq!(report["tests"][0]["over_judge"], serde_json::json!([]));
    }
    #[test]
    fn no_published_limits_and_debug_produce_no_judge_observations() {
        let workspace = Workspace::new(false, "print(0)\n");
        let report = workspace.report(&["test", "--judge-limits=enforce", "--json"]);
        assert_eq!(report["result"]["verdict"], "passed");
        assert_eq!(report["target"]["judge_limits"]["time_ms"], Value::Null);
        assert_eq!(report["tests"][0]["over_judge"], serde_json::json!([]));
        let workspace = Workspace::new(true, "print(0)\n");
        let report = workspace.report(&["test", "--debug", "--judge-limits=enforce", "--json"]);
        assert_eq!(report["result"]["verdict"], "passed");
        assert_eq!(report["target"]["judge_limits"]["debug"], true);
        assert_eq!(
            report["target"]["judge_limits"]["enforced_deadline_ms"],
            Value::Null
        );
        assert_eq!(report["tests"][0]["over_judge"], serde_json::json!([]));
    }
    #[test]
    fn config_show_includes_effective_modes_and_origin() {
        let workspace = Workspace::new(true, "print(0)\n");
        workspace.write("user.toml", "schema=1\n[judge_limits]\ntime='off'\n");
        workspace.write(
            "cpforge.toml",
            "schema=1\n[judge_limits]\nmemory='enforce'\n",
        );
        let output = workspace.run(&["config", "show", "--origin"]);
        assert!(output.status.success());
        let human = String::from_utf8_lossy(&output.stdout);
        assert!(
            human.contains("judge_limits.time = \"off\"") && human.contains("user.toml"),
            "{human}"
        );
        assert!(
            human.contains("judge_limits.memory = \"enforce\"") && human.contains("cpforge.toml"),
            "{human}"
        );
    }
    #[test]
    fn stress_warns_on_candidate_and_enforces_only_its_deadline() {
        let workspace = Workspace::new(true, "import time\ntime.sleep(.03)\nprint(0)\n");
        let path = workspace.0.join("problems/p/problem.toml");
        let problem = fs::read_to_string(&path).unwrap();
        fs::write(path, format!("{problem}\n[check]\nvalidator={{sources=['val.py'],language='python',profile='simple'}}\n[stress]\ngenerator={{sources=['gen.py'],language='python'}}\nbrute={{sources=['brute.py'],language='python'}}\n")).unwrap();
        workspace.write(
            "problems/p/gen.py",
            "import time\ntime.sleep(.02)\nprint(0)\n",
        );
        workspace.write(
            "problems/p/brute.py",
            "import time\ntime.sleep(.02)\nprint(0)\n",
        );
        workspace.write("problems/p/val.py", "import time\ntime.sleep(.02)\n");
        let report = workspace.report(&["stress", "--iterations=2", "--seed=1", "--json"]);
        assert_eq!(report["stress"]["iterations"]["retired"], "2");
        assert_eq!(report["stress"]["over_judge_runs"], "2");
        assert!(
            report["stress"]["over_judge"]
                .as_array()
                .unwrap()
                .iter()
                .all(|group| group["role"] == "candidate")
        );
        let report = workspace.report(&[
            "stress",
            "--iterations=1",
            "--seed=1",
            "--judge-time=enforce",
            "--judge-memory=off",
            "--json",
        ]);
        assert_eq!(report["stress"]["failures"][0]["role"], "candidate");
        assert_eq!(report["stress"]["failures"][0]["reason"], "wall_deadline");
        let job = workspace
            .0
            .join(".cpforge/runs")
            .join(report["job"]["id"].as_str().unwrap());
        for run in report["stress"]["failures"][0]["runs"].as_array().unwrap() {
            let record = job.join(run["record"]["path"].as_str().unwrap());
            let spec: Value = serde_json::from_slice(
                &fs::read(record.parent().unwrap().join("spec.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(
                spec["wall_deadline_us"],
                if run["role"] == "candidate" {
                    "1000"
                } else {
                    "3000000"
                }
            );
            assert_eq!(spec["limits"], serde_json::json!([]));
        }
    }
    #[test]
    fn submit_artifact_tests_receive_judge_policy_but_submission_tool_does_not() {
        let workspace = Workspace::new(true, "import time\ntime.sleep(.02)\nprint(0)\n");
        let artifact_base = Workspace::new(false, "pass\n");
        let base = toml_edit::Value::from(artifact_base.0.to_str().unwrap());
        let copy = toml_edit::Value::from(
            "import shutil,sys,time;time.sleep(.02);shutil.copyfile(sys.argv[2],sys.argv[1])",
        );
        workspace.write("cpforge.toml", &format!("schema=1\n[run]\ndeadline_s=3\n[submit]\ntest_dir={base}\n[languages.python.submit]\nargv=['python3','-c',{copy},'{{submit_file}}','{{solution_sources}}']\n"));
        let report = workspace.report(&["submit-prep", "--json"]);
        assert_eq!(report["tests"][0]["verdict"]["kind"], "passed");
        assert!(
            !report["tests"][0]["over_judge"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(report["target"]["published_limits"]["time_ms"], 1);
        let report = workspace.report(&[
            "submit-prep",
            "--judge-time=enforce",
            "--judge-memory=off",
            "--json",
        ]);
        assert_eq!(report["target"]["run_deadline"]["us"], "1000");
        assert_eq!(report["tests"][0]["verdict"]["kind"], "wall_deadline");
        let submit = report["executions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["stage"] == "submit")
            .unwrap();
        assert_eq!(submit["summary"]["class"]["kind"], "exited_zero");
        assert_eq!(submit["over_judge"], serde_json::json!([]));
        assert_eq!(submit["summary"]["deadline_us"], "60000000");
    }
}
