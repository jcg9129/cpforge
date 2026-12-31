use clap::Parser;
use cpforge::cli::Cli;

#[test]
fn build_flags_are_exclusive_and_deadline_is_not_a_build_option() {
    for args in [
        vec!["cpf", "build", "--json", "--events"],
        vec!["cpf", "build", "--deadline", "1s"],
        vec!["cpf", "build", "--events=status"],
    ] {
        assert_eq!(Cli::try_parse_from(args).unwrap_err().exit_code(), 2);
    }
    for mode in ["--json", "--events", "--events=output"] {
        Cli::try_parse_from([
            "cpf",
            "--problem",
            "local:A",
            "build",
            "--profile",
            "debug",
            mode,
        ])
        .unwrap();
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod execution {
    use cpforge::report::wire;
    use serde_json::Value;
    use std::fs;
    use std::io::Read;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Output, Stdio};
    use std::time::{Duration, Instant};

    struct Workspace(PathBuf);
    impl Workspace {
        fn new(language: Option<&str>) -> Self {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!(
                    "cli-build-{}",
                    cpforge::build::BuildId::generate().unwrap()
                ));
            fs::create_dir_all(&path).unwrap();
            let workspace = Self(cpforge::storage::paths::plain(
                &fs::canonicalize(path).unwrap(),
            ));
            workspace.write("cpforge.toml", "schema = 1\n[build]\ndeadline_s = 90\n");
            workspace.write(
                ".cpforge/job-seq",
                "schema = 1\nepoch = '0123456789abcdef0123456789abcdef'\nnext = '0'\n",
            );
            workspace.write("user/cpforge/config.toml", "schema = 1\n");
            #[cfg(target_os = "macos")]
            workspace.write("user/cpforge/config.toml", "schema = 1\n[languages.cpp.build]\nargv = ['g++-14', '-std=gnu++23', '-O2', '-Wall', '{sources}', '-o', '{artifact}']\n");
            let config = language.map_or(String::new(), |language| {
                format!("[config]\nlanguage = '{language}'\n")
            });
            workspace.write(
                "problems/A/problem.toml",
                &format!("schema = 1\n[problem]\nid = 'local:A'\n{config}"),
            );
            workspace.write("problems/A/main.cpp", "int main() { return 0; }\n");
            workspace.write(
                "problems/A/main.py",
                "raise RuntimeError('build must not run Python')\n",
            );
            workspace.write("problems/A/Main.java", "public class Main { public static void main(String[] args) { throw new RuntimeException(\"build must not run Java\"); } }\n");
            workspace
        }
        fn path(&self, relative: &str) -> PathBuf {
            relative
                .split('/')
                .fold(self.0.clone(), |path, part| path.join(part))
        }
        fn write(&self, relative: &str, bytes: &str) {
            let path = self.path(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        fn command(&self, args: &[&str]) -> Command {
            let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
            command
                .current_dir(self.path("problems/A"))
                .env("HOME", self.path("user"))
                .env("XDG_CONFIG_HOME", self.path("user"))
                .env_remove("CPF_STORAGE_CRASH_AT")
                .env_remove("CPF_STORAGE_PAUSE_AT")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .args(args);
            command
        }
        fn run(&self, args: &[&str]) -> Output {
            wait(self.command(args).spawn().unwrap())
        }
        fn jobs(&self) -> Vec<PathBuf> {
            let runs = self.path(".cpforge/runs");
            if !runs.exists() {
                return Vec::new();
            }
            let mut jobs: Vec<_> = fs::read_dir(runs)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            jobs.sort();
            jobs
        }
        fn report(&self) -> (PathBuf, Value) {
            let jobs = self.jobs();
            assert_eq!(jobs.len(), 1, "{jobs:?}");
            let bytes = fs::read(jobs[0].join("report.json")).unwrap();
            assert_eq!(wire::read::report_schema_prefix(&bytes).unwrap(), 3);
            (jobs[0].clone(), wire::read::read_json(&bytes).unwrap())
        }
        fn sequence(&self) -> Vec<u8> {
            fs::read(self.path(".cpforge/job-seq")).unwrap()
        }
    }
    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    // Drain both pipes concurrently; bound a stuck supervisor/compiler without
    // leaving a child behind or filling a pipe while waiting for process exit.
    fn wait(mut child: Child) -> Output {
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
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if start.elapsed() > Duration::from_secs(150) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("cpf build exceeded 150 seconds");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        Output {
            status,
            stdout: out.join().unwrap(),
            stderr: err.join().unwrap(),
        }
    }
    fn status(output: &Output, code: i32) {
        assert_eq!(output.status.code(), Some(code), "{output:?}");
    }
    fn document(output: &Output) -> Value {
        assert_eq!(output.stdout.last(), Some(&b'\n'), "{output:?}");
        assert_eq!(
            output.stdout.iter().filter(|b| **b == b'\n').count(),
            1,
            "{output:?}"
        );
        assert_eq!(wire::read::report_schema_prefix(&output.stdout).unwrap(), 3);
        wire::read::read_json(&output.stdout).unwrap()
    }
    fn refused(output: &Output, code: i32, class: &str) -> Value {
        status(output, code);
        let value = document(output);
        assert_eq!(value["outcome"], "refused");
        assert_eq!(value["refusal"]["class"], class);
        assert_eq!(value["persistence"]["report"]["kind"], "not_attempted");
        value
    }

    #[test]
    fn cpp_success_persists_schema_one_and_captures_support_without_tests() {
        let w = Workspace::new(Some("cpp"));
        w.write("problems/A/problem.toml", "schema = 1\n[problem]\nid = 'local:A'\n[config]\nlanguage = 'cpp'\nsupport_files = ['value.h']\n");
        w.write("problems/A/value.h", "#define VALUE 0\n");
        w.write(
            "problems/A/main.cpp",
            "#include \"value.h\"\nint main() { return VALUE; }\n",
        );
        // A build neither reads nor freezes the test catalog.
        w.write("problems/A/tests.toml", "deliberately malformed [\n");
        let output = w.run(&["build"]);
        status(&output, 0);
        assert!(output.stdout.is_empty(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("OK") && stderr.contains("artifacts: main"),
            "{stderr}"
        );
        let (dir, report) = w.report();
        assert_eq!(report["schema"], 3);
        assert_eq!(report["command"], "build");
        assert_eq!(report["result"]["verdict"], "succeeded");
        assert!(dir.join("builds/b00000/main").is_file());
        assert!(dir.join("inputs/src/value.h").is_file());
        assert_eq!(
            fs::read(dir.join("inputs/src/main.cpp")).unwrap(),
            fs::read(w.path("problems/A/main.cpp")).unwrap()
        );
        assert_eq!(report["tests"].as_array().unwrap().len(), 0);
        assert_eq!(report["executions"].as_array().unwrap().len(), 1);
        assert_eq!(report["capture"]["manifest"], "inputs/capture.json");
    }

    #[test]
    fn syntax_error_is_ce_and_never_exposes_a_runnable_artifact() {
        let w = Workspace::new(Some("cpp"));
        w.write(
            "problems/A/main.cpp",
            "int main() { deliberate syntax error }\n",
        );
        let output = w.run(&["build", "--json"]);
        status(&output, 3);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("CE") && stderr.contains("error:"),
            "{stderr}"
        );
        let (dir, report) = w.report();
        assert_eq!(report["result"]["verdict"], "build_failed");
        assert!(report["build"]["artifacts"].as_array().unwrap().is_empty());
        assert!(!dir.join("builds/b00000/main").exists());
        assert_eq!(report["executions"].as_array().unwrap().len(), 1);
        assert_eq!(document(&output)["result"], report["result"]);
    }

    #[test]
    fn python_build_free_succeeds_without_running_the_script() {
        let w = Workspace::new(Some("python"));
        let output = w.run(&["build", "--json"]);
        status(&output, 0);
        assert!(String::from_utf8_lossy(&output.stderr).contains("nothing was compiled"));
        let (dir, report) = w.report();
        assert_eq!(report["result"]["verdict"], "succeeded");
        assert_eq!(report["target"]["build_free"], true);
        assert!(report["build"].is_null());
        assert!(report["executions"].as_array().unwrap().is_empty());
        assert!(dir.join("inputs/src/main.py").is_file());
    }

    #[test]
    fn java_build_validates_class_output_without_running_it() {
        let w = Workspace::new(Some("java"));
        let output = w.run(&["build"]);
        status(&output, 0);
        let (dir, report) = w.report();
        assert_eq!(report["result"]["verdict"], "succeeded");
        assert!(dir.join("builds/b00000/Main.class").is_file());
    }

    #[test]
    fn json_is_exactly_the_persisted_report_plus_persistence() {
        let w = Workspace::new(Some("cpp"));
        let output = w.run(&["build", "--json"]);
        status(&output, 0);
        let mut stdout = document(&output);
        let (_, report) = w.report();
        let persistence = stdout
            .as_object_mut()
            .unwrap()
            .remove("persistence")
            .unwrap();
        assert_eq!(persistence["report"]["kind"], "published");
        assert_eq!(stdout, report);
    }

    #[test]
    fn events_have_header_ordered_sequences_and_the_two_terminal_lines() {
        for mode in ["--events", "--events=output"] {
            let w = Workspace::new(Some("cpp"));
            // Guaranteed compiler output, independent of compiler warnings.
            w.write("problems/A/problem.toml", "schema = 1\n[problem]\nid = 'local:A'\n[config]\nlanguage = 'cpp'\n[config.build]\nshell = { interpreter = ['sh', '-c'], script = 'printf chunk; cp \"$1\" \"$2\"; chmod +x \"$2\"', args = ['/bin/sh', '{artifact}'] }\n");
            let output = w.run(&["build", mode]);
            status(&output, 0);
            let lines: Vec<Value> = output
                .stdout
                .split(|b| *b == b'\n')
                .filter(|line| !line.is_empty())
                .map(|line| wire::read::read_json(line).unwrap())
                .collect();
            assert_eq!(output.stdout.last(), Some(&b'\n'));
            assert_eq!(lines[0]["document"], "event_stream");
            assert_eq!(lines[0]["output"], mode == "--events=output");
            assert_eq!(lines[1]["event"], "job_started");
            assert_eq!(lines[lines.len() - 2]["event"], "job_finished");
            assert_eq!(lines.last().unwrap()["event"], "report");
            let sequence: Vec<u64> = lines[1..lines.len() - 1]
                .iter()
                .map(|v| v["seq"].as_str().unwrap().parse().unwrap())
                .collect();
            assert_eq!(sequence[0], 0);
            assert!(sequence.windows(2).all(|pair| pair[0] < pair[1]));
            assert_eq!(
                lines.iter().any(|v| v["event"] == "output_chunk"),
                mode == "--events=output"
            );
            let (_, report) = w.report();
            let mut delivered = lines.last().unwrap()["report"].clone();
            delivered.as_object_mut().unwrap().remove("persistence");
            assert_eq!(delivered, report);
        }
    }

    #[test]
    fn missing_compiler_names_program_origin_search_and_next_step() {
        for command in ["build", "run", "test"] {
            let w = Workspace::new(Some("cpp"));
            w.write("cpforge.toml", "schema = 1\n[languages.cpp.build]\nargv = ['cpf-no-such-compiler-w8b', '{sources}', '-o', '{artifact}']\n");
            let output = w.run(&[command]);
            status(&output, 7);
            let text = String::from_utf8_lossy(&output.stderr);
            assert!(
                text.contains("program \"cpf-no-such-compiler-w8b\" not found on PATH ("),
                "{text}"
            );
            assert!(text.contains("entries)"), "{text}");
            assert!(text.contains("cpforge.toml:3:"), "{text}");
            assert!(text.contains("languages.cpp.build.argv[0]"), "{text}");
            assert!(text.contains("check with `cpf doctor`"), "{text}");
            assert!(
                !text.contains("ResolveError") && !text.contains("SkippedCandidate"),
                "{text}"
            );
        }
    }

    #[test]
    fn config_and_plan_errors_refuse_before_admission() {
        for (language, extra) in [
            (None, ""),
            (
                Some("cpp"),
                "[config.build]\nargv = ['cpf-compiler-that-does-not-exist', '{sources}', '-o', '{artifact}']\n",
            ),
            (
                Some("cpp"),
                "[config.build]\nargv = ['g++', '{problem_dir}', '-o', '{artifact}']\n",
            ),
            (Some("cpp"), "[config.build]\ndeadline_s = 0\n"),
        ] {
            let w = Workspace::new(language);
            if !extra.is_empty() {
                let path = w.path("problems/A/problem.toml");
                let mut text = fs::read_to_string(&path).unwrap();
                text.push_str(extra);
                fs::write(path, text).unwrap();
            }
            let before = w.sequence();
            refused(&w.run(&["build", "--json"]), 7, "config");
            assert!(w.jobs().is_empty());
            assert_eq!(w.sequence(), before);
        }
    }

    #[test]
    fn events_refusal_and_admission_failure_keep_machine_framing() {
        let w = Workspace::new(None);
        let output = w.run(&["build", "--events"]);
        status(&output, 7);
        let lines: Vec<Value> = output
            .stdout
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| wire::read::read_json(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["document"], "event_stream");
        assert_eq!(lines[1]["event"], "report");
        assert_eq!(lines[1]["report"]["refusal"]["class"], "config");
        assert!(w.jobs().is_empty());

        let w = Workspace::new(Some("cpp"));
        w.write(".cpforge/job-seq", "schema = 1\nnext = 'invalid'\n");
        let before = w.sequence();
        refused(&w.run(&["build", "--json"]), 8, "workspace");
        assert!(w.jobs().is_empty());
        assert_eq!(w.sequence(), before);
    }

    #[test]
    fn unsupported_problem_kinds_refuse_before_admission() {
        for kind in ["answer", "multi-file", "unknown"] {
            let w = Workspace::new(Some("cpp"));
            w.write("problems/A/problem.toml", &format!("schema = 1\n[problem]\nid = 'local:A'\nkind = '{kind}'\n[config]\nlanguage = 'cpp'\n"));
            let before = w.sequence();
            let output = w.run(&["build", "--json"]);
            refused(&output, 7, "config");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("unsupported in this version")
            );
            assert_eq!(w.sequence(), before);
            assert!(w.jobs().is_empty());
        }
    }

    #[test]
    fn profile_selection_and_global_problem_are_applied_before_admission() {
        let w = Workspace::new(Some("cpp"));
        let before = w.sequence();
        refused(
            &w.run(&["build", "--profile", "missing", "--json"]),
            7,
            "config",
        );
        assert_eq!(w.sequence(), before);
        w.write("cpforge.toml", "schema = 1\n[languages.cpp.profiles.marker.build]\nenv = { CLI_BUILD_PROFILE = 'chosen' }\n");
        let mut command = w.command(&[
            "--problem",
            "local:A",
            "build",
            "--profile",
            "marker",
            "--json",
        ]);
        command.current_dir(&w.0);
        let output = wait(command.spawn().unwrap());
        status(&output, 0);
        let (dir, report) = w.report();
        assert_eq!(report["target"]["profile"], "marker");
        let spec = fs::read_to_string(dir.join("r00000/spec.json")).unwrap();
        assert!(
            spec.contains("CLI_BUILD_PROFILE") && spec.contains("chosen"),
            "{spec}"
        );
    }

    #[test]
    fn selection_and_workspace_errors_have_status_eight_and_no_job() {
        let w = Workspace::new(Some("cpp"));
        let before = w.sequence();
        let mut command = w.command(&["build", "--json"]);
        command.current_dir(&w.0);
        let value = refused(&wait(command.spawn().unwrap()), 8, "workspace");
        assert!(
            value["refusal"]["error"]["message"]
                .as_str()
                .unwrap()
                .contains("no problem selected")
        );
        refused(
            &w.run(&["--problem", "missing", "build", "--json"]),
            8,
            "workspace",
        );
        assert!(w.jobs().is_empty());
        assert_eq!(w.sequence(), before);
        fs::remove_file(w.path("cpforge.toml")).unwrap();
        let value = refused(&w.run(&["build", "--json"]), 8, "workspace");
        assert!(
            value["refusal"]["error"]["message"]
                .as_str()
                .unwrap()
                .contains("outside a workspace")
        );
        assert!(w.jobs().is_empty());
    }

    #[test]
    fn closed_stdout_fails_before_registration_and_conflicts_are_usage_errors() {
        let w = Workspace::new(Some("cpp"));
        let before = w.sequence();
        let mut command = w.command(&["build", "--json"]);
        // SAFETY: only close the child stdout; cpf repairs it at startup.
        unsafe {
            command.pre_exec(|| {
                libc::close(1);
                Ok(())
            });
        }
        let output = wait(command.spawn().unwrap());
        status(&output, 11);
        assert!(output.stdout.is_empty());
        assert!(w.jobs().is_empty());
        assert_eq!(w.sequence(), before);
        let output = w.run(&["build", "--json", "--events"]);
        status(&output, 2);
        assert!(output.stdout.is_empty());
        assert_eq!(w.sequence(), before);
    }

    #[test]
    fn capture_failure_has_registered_identity_but_no_report() {
        let w = Workspace::new(Some("cpp"));
        fs::remove_file(w.path("problems/A/main.cpp")).unwrap();
        let output = w.run(&["build", "--json"]);
        let refusal = refused(&output, 8, "workspace");
        assert!(!refusal["job"].is_null());
        let jobs = w.jobs();
        assert_eq!(jobs.len(), 1);
        assert!(!jobs[0].join("report.json").exists());
        assert!(!jobs[0].join("r00000").exists());
    }

    #[test]
    fn consecutive_builds_are_fresh_and_a_later_failure_cannot_reuse_outputs() {
        let w = Workspace::new(Some("cpp"));
        status(&w.run(&["build"]), 0);
        let (first, _) = w.report();
        let original = fs::read(first.join("builds/b00000/main")).unwrap();
        w.write("problems/A/main.cpp", "int main() { return 42; }\n");
        status(&w.run(&["build"]), 0);
        let second = w.jobs().into_iter().find(|dir| dir != &first).unwrap();
        assert_ne!(first, second);
        assert_ne!(
            original,
            fs::read(second.join("builds/b00000/main")).unwrap()
        );
        assert_eq!(
            original,
            fs::read(first.join("builds/b00000/main")).unwrap()
        );
        let second_report =
            wire::read::read_json(&fs::read(second.join("report.json")).unwrap()).unwrap();
        let first_report =
            wire::read::read_json(&fs::read(first.join("report.json")).unwrap()).unwrap();
        assert_ne!(
            first_report["job"]["sequence"],
            second_report["job"]["sequence"]
        );
        w.write("problems/A/main.cpp", "syntax error\n");
        let output = w.run(&["build", "--json"]);
        status(&output, 3);
        assert_eq!(w.jobs().len(), 3);
        assert!(
            document(&output)["build"]["artifacts"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn opt_in_cache_hit_has_only_a_verified_job_copy_and_no_execution() {
        let w = Workspace::new(Some("cpp"));
        let first_output = w.run(&["build", "--cache", "--json"]);
        status(&first_output, 0);
        let first = document(&first_output);
        assert_eq!(first["build"]["cache"]["hit"], false);
        assert_eq!(first["build"]["execution"], 0);
        let first_dir = w.jobs()[0].clone();
        let original = fs::read(first_dir.join("builds").join("b00000").join("main")).unwrap();
        let source = w.path("problems/A/main.cpp");
        let before = fs::read(&source).unwrap();
        let modified = fs::metadata(&source).unwrap().modified().unwrap();
        let changed = modified + Duration::from_secs(3600);
        fs::File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(changed))
            .unwrap();
        assert_ne!(fs::metadata(&source).unwrap().modified().unwrap(), modified);
        assert_eq!(fs::read(&source).unwrap(), before);
        let second_output = w.run(&["build", "--cache", "--json"]);
        status(&second_output, 0);
        let second = document(&second_output);
        assert_eq!(second["build"]["result"]["kind"], "succeeded");
        assert_eq!(second["build"]["cache"]["hit"], true);
        assert_eq!(second["build"]["cache"]["source_job"], first["job"]["id"]);
        assert_eq!(
            second["build"]["artifact_digest"],
            first["build"]["artifact_digest"]
        );
        assert!(second["build"]["execution"].is_null());
        assert!(second["executions"].as_array().unwrap().is_empty());
        let second_dir = w.jobs().into_iter().find(|dir| dir != &first_dir).unwrap();
        assert!(!second_dir.join("r00000").exists());
        assert_eq!(
            original,
            fs::read(second_dir.join("builds").join("b00000").join("main")).unwrap()
        );
        let key = second["build"]["cache"]["key"].as_str().unwrap();
        let cache = w.0.join(".cpforge").join("cache").join("builds").join(key);
        assert!(!cache.join("build").exists());
        let human = w.run(&["build", "--cache"]);
        status(&human, 0);
        assert!(
            String::from_utf8_lossy(&human.stderr)
                .contains(&format!("build: OK (cache hit {key}, from "))
        );
    }

    #[test]
    fn site_commands_change_cache_keys_and_persist_effective_specs() {
        let w = Workspace::new(Some("cpp"));
        let compiler = if cfg!(target_os = "macos") {
            "g++-14"
        } else {
            "g++"
        };
        let mut keys = Vec::new();
        for flag in ["-DCPF_SITE=1", "-DCPF_SITE=2", "-DCPF_SITE=1"] {
            w.write("cpforge.toml", &format!(
                "schema=1\n[sites.local.languages.cpp.build]\nargv=['{compiler}','-std=gnu++23','{flag}','{{sources}}','-o','{{artifact}}']\n"
            ));
            let output = w.run(&["build", "--cache", "--json"]);
            status(&output, 0);
            let report = document(&output);
            let key = report["build"]["cache"]["key"].as_str().unwrap().to_owned();
            if keys.is_empty() || flag.ends_with('2') {
                assert_eq!(report["build"]["cache"]["hit"], false);
                let job = w
                    .path(".cpforge/runs")
                    .join(report["job"]["id"].as_str().unwrap());
                let spec: Value =
                    serde_json::from_slice(&fs::read(job.join("r00000/spec.json")).unwrap())
                        .unwrap();
                assert_eq!(spec["schema"], 2);
                assert!(
                    spec["configuration_origins"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|origin| {
                            origin["key"].as_str().is_some_and(|key| {
                                key.starts_with("sites.local.languages.cpp.build.argv")
                            })
                        }),
                    "{spec}"
                );
                assert!(
                    spec["args"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|arg| arg["utf8"] == flag),
                    "{spec}"
                );
            } else {
                assert_eq!(report["build"]["cache"]["hit"], true);
            }
            keys.push(key);
        }
        assert_ne!(keys[0], keys[1]);
        assert_eq!(keys[0], keys[2]);
        // Equal effective commands share a cache entry across contribution paths.
        w.write("cpforge.toml", &format!(
            "schema=1\n[languages.cpp.build]\nargv=['{compiler}','-std=gnu++23','-DCPF_SITE=1','{{sources}}','-o','{{artifact}}']\n"
        ));
        let output = w.run(&["build", "--cache", "--json"]);
        status(&output, 0);
        let report = document(&output);
        assert_eq!(report["build"]["cache"]["key"], keys[0]);
        assert_eq!(report["build"]["cache"]["hit"], true);
    }

    #[test]
    fn actual_copy_bytes_leave_persistence_headroom_on_miss_and_hit() {
        let w = Workspace::new(Some("cpp"));
        w.write(
            "cpforge.toml",
            "schema=1\n[retention]\njob_bytes='16MiB'\nbuild_bytes='1GiB'\n",
        );
        for hit in [false, true] {
            let output = w.run(&["build", "--cache", "--json"]);
            status(&output, 0);
            let report = document(&output);
            assert_eq!(report["build"]["cache"]["hit"], hit);
            assert_eq!(report["build"]["result"]["kind"], "succeeded");
            let job = w
                .path(".cpforge/runs")
                .join(report["job"]["id"].as_str().unwrap());
            assert!(job.join("report.json").is_file());
            if !hit {
                assert!(job.join("r00000").join("spec.json").is_file());
                assert!(job.join("r00000").join("record.json").is_file());
            }
        }
    }

    #[test]
    fn publication_budget_refusal_warns_and_uses_the_fresh_job_copy() {
        let w = Workspace::new(Some("python"));
        w.write("cpforge.toml", r#"schema=1
[retention]
job_bytes='16MiB'
build_bytes='1GiB'
[languages.python]
artifacts={file='program.py'}
[languages.python.build]
argv=['python3','-c','import pathlib,sys; pathlib.Path(sys.argv[1]).write_bytes(b"print(123)\n#" + b"x" * (10 * 1024 * 1024 - 12))','{artifact}']
[languages.python.run]
argv=['python3','-B','{artifact}']
stdout_cap='1KiB'
stderr_cap='1KiB'
"#);
        w.write("problems/A/tests.toml", "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\nanswer='tests/a.ans'\norigin='custom'\nenabled=true\n");
        w.write("problems/A/tests/a.in", "");
        w.write("problems/A/tests/a.ans", "123\n");
        let output = w.run(&["test", "--cache", "--json"]);
        status(&output, 0);
        let report = document(&output);
        assert_eq!(report["build"]["result"]["kind"], "succeeded");
        assert!(report["build"]["cache"].is_null());
        assert_eq!(report["build"]["artifact_digest"]["bytes"], "10485760");
        assert_eq!(report["executions"].as_array().unwrap().len(), 2);
        assert_eq!(report["tests"][0]["verdict"]["kind"], "passed");
        assert!(
            report["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|warning| warning["kind"] == "build_cache"
                    && warning["reason"] == "io"
                    && warning["message"]
                        .as_str()
                        .unwrap()
                        .contains("build cache publication failed"))
        );
        let job = w
            .path(".cpforge/runs")
            .join(report["job"]["id"].as_str().unwrap());
        assert_eq!(
            fs::metadata(job.join("builds").join("b00000").join("program.py"))
                .unwrap()
                .len(),
            10 * 1024 * 1024
        );
        assert!(job.join("report.json").is_file());
        let cache = w.path(".cpforge/cache/builds");
        for entry in fs::read_dir(cache).unwrap() {
            let entry = entry.unwrap();
            assert!(!entry.path().join("entry").exists());
            assert!(!entry.file_name().to_string_lossy().starts_with(".staging-"));
        }
    }

    #[test]
    fn job_end_evicts_to_the_effective_cap_after_a_cache_hit() {
        let w = Workspace::new(Some("cpp"));
        let first_output = w.run(&["build", "--cache", "--json"]);
        status(&first_output, 0);
        let first = document(&first_output);
        w.write("problems/A/main.cpp", "int main() { return 1; }\n");
        let second_output = w.run(&["build", "--cache", "--json"]);
        status(&second_output, 0);
        let second = document(&second_output);
        let store = cpforge::storage::build_cache::Store::new(&w.0, u64::MAX).unwrap();
        let inventory = store.inventory().unwrap();
        assert_eq!(inventory.entries.len(), 2);
        let cap = inventory.bytes - 1;
        w.write(
            "cpforge.toml",
            &format!("schema=1\n[build]\ndeadline_s=90\ncache_bytes={cap}\n"),
        );
        let hit_output = w.run(&["build", "--cache", "--json"]);
        status(&hit_output, 0);
        let hit = document(&hit_output);
        assert_eq!(hit["build"]["cache"]["hit"], true);
        let inventory = store.inventory().unwrap();
        assert_eq!(inventory.entries.len(), 1);
        assert!(inventory.bytes <= cap);
        assert_eq!(
            inventory.entries[0].key,
            second["build"]["cache"]["key"].as_str().unwrap()
        );
        assert!(
            !store
                .root()
                .join(first["build"]["cache"]["key"].as_str().unwrap())
                .exists()
        );
        let first_job = w
            .path(".cpforge/runs")
            .join(first["job"]["id"].as_str().unwrap());
        assert!(
            first_job
                .join("builds")
                .join("b00000")
                .join("main")
                .is_file()
        );
    }

    #[test]
    fn job_end_cache_maintenance_failure_only_warns() {
        let w = Workspace::new(Some("cpp"));
        status(&w.run(&["build", "--cache", "--json"]), 0);
        w.write(".cpforge/cache/builds/unrecognized", "keep");
        let output = w.run(&["build", "--cache", "--json"]);
        status(&output, 0);
        let report = document(&output);
        assert!(
            report["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|warning| {
                    warning["kind"] == "build_cache"
                        && warning["message"]
                            .as_str()
                            .is_some_and(|message| message.contains("retention"))
                })
        );
        assert!(w.path(".cpforge/cache/builds/unrecognized").exists());
    }

    #[test]
    fn no_cache_performs_no_lookup_even_when_both_flags_are_set() {
        let w = Workspace::new(Some("cpp"));
        let first = w.run(&["build", "--cache", "--json"]);
        status(&first, 0);
        let key = document(&first)["build"]["cache"]["key"]
            .as_str()
            .unwrap()
            .to_owned();
        let manifest =
            w.0.join(".cpforge")
                .join("cache")
                .join("builds")
                .join(key)
                .join("entry")
                .join("manifest.json");
        fs::write(&manifest, b"corrupt sentinel").unwrap();
        let output = w.run(&["build", "--cache", "--no-cache", "--json"]);
        status(&output, 0);
        let report = document(&output);
        assert!(report["build"]["cache"].is_null());
        assert_eq!(report["executions"].as_array().unwrap().len(), 1);
        assert_eq!(fs::read(&manifest).unwrap(), b"corrupt sentinel");
    }

    #[test]
    fn cache_failures_are_fresh_compile_errors_every_time() {
        let w = Workspace::new(Some("cpp"));
        w.write("problems/A/main.cpp", "invalid source\n");
        for _ in 0..2 {
            let output = w.run(&["build", "--cache", "--json"]);
            status(&output, 3);
            let report = document(&output);
            assert_eq!(report["build"]["cache"]["hit"], false);
            assert_eq!(report["build"]["result"]["kind"], "failed");
            assert_eq!(report["executions"][0]["run"], "r00000");
            assert!(report["build"]["artifact_digest"].is_null());
            let key = report["build"]["cache"]["key"].as_str().unwrap();
            assert!(
                !w.0.join(".cpforge")
                    .join("cache")
                    .join("builds")
                    .join(key)
                    .join("entry")
                    .exists()
            );
        }
    }

    #[test]
    fn cache_missing_and_oversized_outputs_fail_fresh_with_normal_precedence() {
        for (script, cause) in [
            ("true", "missing_output"),
            (
                "printf 123456789012345678901234567890 > \"$1/main\"",
                "output_too_large",
            ),
            (
                "printf 123456789012345678901234567890 > \"$1/extra\"",
                "missing_output",
            ),
        ] {
            let w = Workspace::new(Some("cpp"));
            w.write("cpforge.toml", &format!("schema=1\n[retention]\nbuild_bytes=16\n[languages.cpp.build]\nargv=['sh','-c','{script}','cpf','{{artifact_dir}}']\n[languages.cpp.run]\nargv=['cat','{{artifact}}']\n"));
            for _ in 0..2 {
                let output = w.run(&["build", "--cache", "--json"]);
                status(&output, 3);
                let report = document(&output);
                assert_eq!(report["build"]["result"]["cause"]["kind"], cause);
                assert_eq!(report["build"]["cache"]["hit"], false);
                assert_eq!(report["executions"][0]["run"], "r00000");
                assert!(report["build"]["artifact_digest"].is_null());
                let key = report["build"]["cache"]["key"].as_str().unwrap();
                assert!(
                    !w.path(".cpforge/cache/builds")
                        .join(key)
                        .join("entry")
                        .exists()
                );
            }
        }
    }

    #[test]
    fn cache_source_support_recipe_environment_and_salt_changes_miss() {
        let w = Workspace::new(Some("cpp"));
        w.write("problems/A/problem.toml", "schema=1\n[problem]\nid='local:A'\n[config]\nlanguage='cpp'\nsupport_files=['header.h','solution.h']\nsolution_files=['solution.h']\n");
        w.write("problems/A/header.h", "// first\n");
        w.write("problems/A/solution.h", "// solution first\n");
        let mut keys = std::collections::BTreeSet::new();
        for change in 0..7 {
            match change {
                1 => w.write("problems/A/main.cpp", "int main() { return 1; }\n"),
                2 => w.write("problems/A/header.h", "// changed\n"),
                3 => w.write("cpforge.toml", "schema=1\n[build]\ncache_salt='changed'\n"),
                4 => w.write(
                    "cpforge.toml",
                    "schema=1\n[build]\ncache_salt='changed'\n[build.env]\nBUILD_FLAG='first'\n",
                ),
                5 => w.write(
                    "cpforge.toml",
                    "schema=1\n[build]\ncache_salt='changed'\n[build.env]\nBUILD_FLAG='value'\n",
                ),
                6 => w.write("problems/A/solution.h", "// solution changed\n"),
                _ => {}
            }
            let output = w.run(&["build", "--cache", "--json"]);
            status(&output, 0);
            let report = document(&output);
            assert_eq!(report["build"]["cache"]["hit"], false);
            assert!(keys.insert(report["build"]["cache"]["key"].as_str().unwrap().to_owned()));
        }
    }

    #[test]
    fn cache_compiler_identity_flags_declaration_source_path_and_mode_changes_miss() {
        use std::os::unix::fs::PermissionsExt;
        let w = Workspace::new(Some("cpp"));
        // Compiler fixtures live outside the source workspace, just like an
        // installed tool. No PATH re-resolution is involved in the build.
        let tools = Workspace::new(Some("cpp"));
        let mut compiler = tools.path("compiler");
        let script = "#!/bin/sh\ncp \"$1\" \"$2\"\n";
        fs::write(&compiler, script).unwrap();
        fs::set_permissions(&compiler, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(
            w.path("problems/A/main.cpp"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        let mut keys = std::collections::BTreeSet::new();
        for change in 0..8 {
            match change {
                1 => fs::write(&compiler, format!("{script}# compiler changed\n")).unwrap(),
                2 => {
                    let next = tools.path("other-compiler");
                    fs::copy(&compiler, &next).unwrap();
                    compiler = next;
                }
                3 => fs::set_permissions(
                    w.path("problems/A/main.cpp"),
                    fs::Permissions::from_mode(0o600),
                )
                .unwrap(),
                4 => fs::rename(
                    w.path("problems/A/main.cpp"),
                    w.path("problems/A/renamed.cpp"),
                )
                .unwrap(),
                _ => {}
            }
            let path = toml_edit::Value::from(compiler.to_str().unwrap());
            let artifact = if change >= 5 { "other" } else { "main" };
            let flag = if change >= 6 { ", '--flag'" } else { "" };
            let removed = if change >= 7 {
                "env_remove=['LANG']\n"
            } else {
                ""
            };
            w.write("cpforge.toml", &format!("schema=1\n[languages.cpp]\nartifacts={{file='{artifact}'}}\n[languages.cpp.build]\nargv=[{path},'{{source}}','{{artifact}}'{flag}]\n{removed}[languages.cpp.run]\nargv=['cat','{{artifact}}']\n"));
            if change >= 4 {
                w.write("problems/A/problem.toml", "schema=1\n[problem]\nid='local:A'\n[config]\nlanguage='cpp'\nsources=['renamed.cpp']\n");
            }
            let output = wait(
                w.command(&["build", "--cache", "--json"])
                    .env("LANG", "C")
                    .spawn()
                    .unwrap(),
            );
            status(&output, 0);
            let report = document(&output);
            assert_eq!(report["build"]["cache"]["hit"], false);
            assert!(keys.insert(report["build"]["cache"]["key"].as_str().unwrap().to_owned()));
        }
    }

    #[test]
    fn cache_stable_paths_survive_entry_removal_and_contain_no_job_id() {
        let w = Workspace::new(Some("cpp"));
        w.write(
            "problems/A/main.cpp",
            "#include <cstdio>\nint main() { std::puts(__FILE__); }\n",
        );
        let output = w.run(&["build", "--cache", "--json"]);
        status(&output, 0);
        let first = document(&output);
        let key = first["build"]["cache"]["key"].as_str().unwrap();
        let dir = w.jobs()[0].clone();
        let bytes = fs::read(dir.join("builds").join("b00000").join("main")).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(first["job"]["id"].as_str().unwrap()));
        assert!(text.contains(key));
        let spec = wire::read::read_json(&fs::read(dir.join("r00000").join("spec.json")).unwrap())
            .unwrap();
        let root =
            w.0.join(".cpforge")
                .join("cache")
                .join("builds")
                .join(key)
                .join("build");
        assert_eq!(spec["cwd"]["utf8"], root.join("cwd").to_str().unwrap());
        fs::remove_dir_all(root.parent().unwrap().join("entry")).unwrap();
        fs::create_dir_all(root.join("cwd")).unwrap();
        fs::write(root.join("cwd").join("stale"), b"old scratch").unwrap();
        let output = w.run(&["build", "--cache", "--json"]);
        status(&output, 0);
        let next = document(&output);
        assert_eq!(next["build"]["cache"]["hit"], false);
        assert_eq!(next["build"]["cache"]["key"], key);
        assert_eq!(
            next["build"]["artifact_digest"],
            first["build"]["artifact_digest"]
        );
        let next_dir = w
            .path(".cpforge/runs")
            .join(next["job"]["id"].as_str().unwrap());
        let next_spec =
            wire::read::read_json(&fs::read(next_dir.join("r00000").join("spec.json")).unwrap())
                .unwrap();
        assert_eq!(next_spec["cwd"], spec["cwd"]);
        assert_eq!(next_spec["program"], spec["program"]);
        assert_eq!(next_spec["args"], spec["args"]);
        assert!(spec["args"].as_array().unwrap().iter().any(|arg| {
            arg["utf8"]
                .as_str()
                .is_some_and(|text| text.contains("/build/inputs/"))
        }));
        assert!(spec["args"].as_array().unwrap().iter().any(|arg| {
            arg["utf8"]
                .as_str()
                .is_some_and(|text| text.contains("/build/output/"))
        }));
        assert!(!root.exists());
    }

    #[test]
    fn directory_artifacts_preserve_empty_directories_and_digest_on_hit() {
        let w = Workspace::new(Some("cpp"));
        w.write(
            "cpforge.toml",
            r#"schema=1
[languages.cpp]
artifacts={dir=true,required=['main']}
[languages.cpp.build]
argv=['sh','-c','mkdir -p "$2/empty"; cp "$1" "$2/main"','cpf','{source}','{artifact_dir}']
[languages.cpp.run]
argv=['cat','{artifact_dir}/main']
"#,
        );
        let first_output = w.run(&["build", "--cache", "--json"]);
        status(&first_output, 0);
        let first = document(&first_output);
        assert_eq!(first["build"]["artifact_digest"]["kind"], "tree");
        let output = w.run(&["build", "--cache", "--json"]);
        status(&output, 0);
        let hit = document(&output);
        assert_eq!(hit["build"]["cache"]["hit"], true);
        assert_eq!(
            hit["build"]["artifact_digest"],
            first["build"]["artifact_digest"]
        );
        let job = hit["job"]["id"].as_str().unwrap();
        let root =
            w.0.join(".cpforge")
                .join("runs")
                .join(job)
                .join("builds")
                .join("b00000");
        assert!(root.join("empty").is_dir());
        assert_eq!(
            fs::read(root.join("main")).unwrap(),
            fs::read(w.path("problems/A/main.cpp")).unwrap()
        );
    }

    #[test]
    fn cache_entry_cap_warns_and_shell_builds_report_ineligibility() {
        let w = Workspace::new(Some("cpp"));
        w.write("cpforge.toml", "schema=1\n[build]\ncache_bytes=1\n");
        let output = w.run(&["build", "--cache", "--json"]);
        status(&output, 0);
        let report = document(&output);
        assert!(
            report["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|warning| warning["kind"] == "build_cache"
                    && warning["reason"] == "uncacheable")
        );
        let compiler = if cfg!(target_os = "macos") {
            "g++-14"
        } else {
            "g++"
        };
        w.write("cpforge.toml", &format!("schema=1\n[languages.cpp.build]\nshell={{interpreter=['sh','-c'],script='exec {compiler} \"$1\" -o \"$2\"',args=['{{source}}','{{artifact}}']}}\n"));
        let output = w.run(&["build", "--cache", "--json"]);
        status(&output, 0);
        let report = document(&output);
        assert!(report["build"]["cache"].is_null());
        assert!(
            report["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|warning| warning["kind"] == "build_cache"
                    && warning["message"]
                        .as_str()
                        .is_some_and(|message| message.contains("shell")))
        );
    }

    #[test]
    fn cache_explicit_cwd_build_is_ineligible() {
        let w = Workspace::new(Some("cpp"));
        // The capture guard requires an explicit cwd outside the workspace.
        // Use the system temporary directory, which the compiler only reads
        // as its cwd; all inputs and outputs remain managed absolute paths.
        let cwd = toml_edit::Value::from(std::env::temp_dir().to_str().unwrap());
        w.write(
            "cpforge.toml",
            &format!("schema=1\n[languages.cpp.build.cwd]\npath={cwd}\n"),
        );
        let output = w.run(&["build", "--cache", "--json"]);
        status(&output, 0);
        let report = document(&output);
        assert!(report["build"]["cache"].is_null());
        assert!(
            report["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|warning| warning["kind"] == "build_cache"
                    && warning["message"]
                        .as_str()
                        .is_some_and(|message| message.contains("cwd")))
        );
        assert!(!w.path(".cpforge/cache").exists());
    }

    #[test]
    fn unmanifestable_directory_keeps_normal_build_validity() {
        let w = Workspace::new(Some("cpp"));
        w.write("cpforge.toml", r#"schema=1
[languages.cpp]
artifacts={dir=true,required=['main']}
[languages.cpp.build]
argv=['sh','-c','cp "$1" "$2/main"; ln -s main "$2/link"; mkfifo "$2/pipe"','cpf','{source}','{artifact_dir}']
[languages.cpp.run]
argv=['cat','{artifact_dir}/main']
"#);
        for _ in 0..2 {
            let output = w.run(&["build", "--cache", "--json"]);
            status(&output, 0);
            let report = document(&output);
            assert_eq!(report["build"]["cache"]["hit"], false);
            assert!(report["build"]["artifact_digest"].is_null());
            assert!(
                report["warnings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|warning| warning["kind"] == "build_cache"
                        && warning["reason"] == "uncacheable")
            );
            let key = report["build"]["cache"]["key"].as_str().unwrap();
            assert!(
                !w.path(".cpforge/cache/builds")
                    .join(key)
                    .join("entry")
                    .exists()
            );
        }
    }

    #[cfg(feature = "storage-test-hooks")]
    #[test]
    fn cache_build_and_publication_crashes_recover_only_committed_entries() {
        for (point, committed) in [
            ("build_cache.build_finished", false),
            ("build_cache.before_publish", false),
            ("build_cache.after_publish", true),
        ] {
            let w = Workspace::new(Some("cpp"));
            w.write("cpforge.toml", r#"schema=1
[languages.cpp.build]
argv=['sh','-c','test ! -e dirty || exit 42; touch dirty; cp "$1" "$2"','fixture','{source}','{artifact}']
[languages.cpp.run]
argv=['cat','{artifact}']
"#);
            let mut command = w.command(&["build", "--cache", "--json"]);
            command.env("CPF_STORAGE_CRASH_AT", point);
            // SAFETY: only disable core dumps in the crash-test child.
            unsafe {
                command.pre_exec(|| {
                    let limit = libc::rlimit {
                        rlim_cur: 0,
                        rlim_max: 0,
                    };
                    if libc::setrlimit(libc::RLIMIT_CORE, &limit) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let crashed = wait(command.spawn().unwrap());
            assert!(!crashed.status.success(), "{crashed:?}");
            assert!(
                String::from_utf8_lossy(&crashed.stderr).contains(&format!("CPF-CRASH-AT {point}")),
                "{crashed:?}"
            );
            let store = cpforge::storage::build_cache::Store::new(&w.0, u64::MAX).unwrap();
            let keys: Vec<_> = fs::read_dir(store.root())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.file_name().unwrap().to_string_lossy().len() == 64)
                .collect();
            assert_eq!(keys.len(), 1);
            assert!(keys[0].join("build").join("cwd").join("dirty").exists());
            assert_eq!(keys[0].join("entry").exists(), committed);
            let output = w.run(&["build", "--cache", "--json"]);
            status(&output, 0);
            let recovered = document(&output);
            assert_eq!(recovered["build"]["cache"]["hit"], committed);
            assert_eq!(recovered["build"]["result"]["kind"], "succeeded");
            assert_eq!(
                recovered["executions"].as_array().unwrap().len(),
                usize::from(!committed)
            );
            let job = w
                .path(".cpforge/runs")
                .join(recovered["job"]["id"].as_str().unwrap());
            assert_eq!(
                fs::read(job.join("builds").join("b00000").join("main")).unwrap(),
                fs::read(w.path("problems/A/main.cpp")).unwrap()
            );
            assert!(!keys[0].join("build").exists());
        }
    }

    #[test]
    fn producer_tree_row_and_manifest_overflow_warn_without_cache_entries() {
        // The root is a row too: first exceed 4,096 rows by one, then
        // stay at exactly 4,096 rows and exceed the encoded manifest bound.
        for (count, width) in [(4096, 8), (4095, 240)] {
            let w = Workspace::new(Some("cpp"));
            let script = format!(
                "import pathlib,sys; root=pathlib.Path(sys.argv[1]); [(root / (str(i).zfill({width}))).write_bytes(b\"x\") for i in range({count})]"
            );
            w.write(
                "cpforge.toml",
                &format!(
                    r#"schema=1
[languages.cpp]
artifacts={{dir=true,required=['00000000']}}
[languages.cpp.build]
argv=['python3','-c','{script}','{{artifact_dir}}']
[languages.cpp.run]
argv=['cat','{{artifact_dir}}/00000000']
"#
                )
                .replace(
                    "required=['00000000']",
                    &format!("required=['{:0width$}']", 0, width = width),
                ),
            );
            for _ in 0..2 {
                let output = w.run(&["build", "--cache", "--json"]);
                status(&output, 0);
                let report = document(&output);
                assert_eq!(report["build"]["result"]["kind"], "succeeded");
                assert_eq!(report["build"]["cache"]["hit"], false);
                assert!(
                    report["warnings"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|warning| warning["kind"] == "build_cache"
                            && warning["reason"] == "manifest_too_large")
                );
                let key = report["build"]["cache"]["key"].as_str().unwrap();
                assert!(
                    !w.path(".cpforge/cache/builds")
                        .join(key)
                        .join("entry")
                        .exists()
                );
                assert!(
                    !fs::read_dir(w.path(".cpforge/cache/builds"))
                        .unwrap()
                        .any(|entry| entry
                            .unwrap()
                            .file_name()
                            .to_string_lossy()
                            .starts_with(".staging-"))
                );
            }
        }
    }

    #[test]
    fn sigint_cancels_long_build_persists_and_delivers_before_reraise() {
        let w = Workspace::new(Some("cpp"));
        // An observed producer side effect is the barrier: no signal is sent
        // until the shell stage is running and the command's listener is active.
        let marker = w.path("producer-started");
        let script = format!("printf ready > '{}'; sleep 30", marker.display());
        w.write("problems/A/problem.toml", &format!("schema = 1\n[problem]\nid = 'local:A'\n[config]\nlanguage = 'cpp'\n[config.build]\nshell = {{ interpreter = ['sh', '-c'], script = '''{script}''' }}\n"));
        let mut child = w.command(&["build", "--json"]).spawn().unwrap();
        let start = Instant::now();
        while !marker.exists() {
            assert!(
                child.try_wait().unwrap().is_none(),
                "build exited before marker"
            );
            if start.elapsed() > Duration::from_secs(20) {
                let _ = child.kill();
                panic!("build producer did not reach marker: {:?}", wait(child));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // SAFETY: child is still owned and unreaped; send SIGINT only to cpf.
        assert_eq!(
            unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) },
            0
        );
        let output = wait(child);
        assert_eq!(output.status.signal(), Some(libc::SIGINT), "{output:?}");
        let stdout = document(&output);
        let (_, report) = w.report();
        assert_eq!(report["result"]["verdict"], "cancelled");
        assert_eq!(report["result"]["cancellation"]["source"], "console");
        assert_eq!(report["result"]["pre_delivery_exit"]["reraise"], "sigint");
        assert_eq!(stdout["result"], report["result"]);
        assert!(String::from_utf8_lossy(&output.stderr).contains("CANCELLED"));
    }
}

#[cfg(windows)]
#[test]
fn unsupported_platform_is_infrastructure_before_admission() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_cpf"))
        .arg("build")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(10), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("unsupported platform"));
    // With --json the refusal document carries the infrastructure class.
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_cpf"))
        .args(["build", "--json"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(10), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.starts_with("{\"schema\":3,\"document\":\"job_report\","),
        "{stdout}"
    );
    assert!(stdout.contains("\"class\":\"infrastructure\""), "{stdout}");
    assert!(stdout.ends_with("}\n"), "{stdout}");
}
