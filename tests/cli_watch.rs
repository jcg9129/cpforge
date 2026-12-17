use clap::Parser;
use cpforge::cli::Cli;

#[test]
fn watch_conflicts_are_usage_errors_and_help_documents_the_flag() {
    let job = "20260101000000000-0123456789abcdef";
    for conflicting in [
        vec!["--json"],
        vec!["--events"],
        vec!["--events=output"],
        vec!["--rerun", job],
        vec![
            "--replay-transcript",
            "20260101000000000-0123456789abcdef/a",
        ],
    ] {
        for watch_first in [true, false] {
            let mut argv = vec!["cpf", "test"];
            if watch_first {
                argv.push("--watch");
            }
            argv.extend(&conflicting);
            if !watch_first {
                argv.push("--watch");
            }
            assert_eq!(Cli::try_parse_from(argv).unwrap_err().exit_code(), 2);
        }
    }
    Cli::try_parse_from([
        "cpf",
        "test",
        "--watch",
        "--case",
        "a",
        "--profile",
        "debug",
        "--deadline",
        "2s",
        "--no-cache",
    ])
    .unwrap();
    let help = Cli::try_parse_from(["cpf", "test", "--help"]).unwrap_err();
    assert_eq!(help.exit_code(), 0);
    assert!(help.to_string().contains("--watch"));
    assert!(help.to_string().contains("until interrupted"));
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod execution {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::time::{Duration, Instant};

    const BOUND: Duration = Duration::from_secs(30);
    struct Fixture(PathBuf);
    impl Fixture {
        fn new(blocked: bool) -> Self {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!(
                    "cli-watch-{}",
                    cpforge::build::BuildId::generate().unwrap()
                ));
            fs::create_dir_all(&root).unwrap();
            let f = Self(cpforge::storage::paths::plain(
                &fs::canonicalize(root).unwrap(),
            ));
            #[cfg(unix)]
            let program = cpf_fixture::harness::fixture_path()
                .to_string_lossy()
                .into_owned();
            #[cfg(windows)]
            let program = String::from("cpf-fixture");
            let mut argv = vec![program];
            if blocked {
                argv.push(format!("identity-file:{}", f.path("started").display()));
                argv.push(format!("wait-file:{}", f.path("release").display()));
            }
            argv.push("exit:0".into());
            let argv = serde_json::to_string(&argv).unwrap();
            f.write("user.toml", "schema = 1\n");
            f.write("cpforge.toml", &format!("schema = 1\n[run]\ndeadline_s = 15\n[languages.fixture]\nextensions = ['sh']\nsources = ['main.sh']\nbuild = false\n[languages.fixture.run]\nargv = {argv}\n"));
            f.write(
                ".cpforge/job-seq",
                "schema = 1\nepoch = '0123456789abcdef0123456789abcdef'\nnext = '0'\n",
            );
            f.write(
                "problems/p/problem.toml",
                "schema = 1\n[problem]\nid = 'local:p'\n[config]\nlanguage = 'fixture'\n",
            );
            f.write("problems/p/main.sh", "first source\n");
            f.write("problems/p/tests/a.in", "");
            f.write("problems/p/tests/a.ans", "");
            f.write("problems/p/tests.toml", "schema = 1\n[[test]]\nid = 'a'\ninput = 'tests/a.in'\nanswer = 'tests/a.ans'\norigin = 'custom'\nenabled = true\n");
            f
        }
        fn path(&self, name: &str) -> PathBuf {
            name.split('/')
                .fold(self.0.clone(), |path, part| path.join(part))
        }
        fn write(&self, name: &str, bytes: &str) {
            let path = self.path(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        fn command(&self, args: &[&str]) -> Command {
            let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
            command
                .current_dir(&self.0)
                .arg("--config")
                .arg(self.path("user.toml"))
                .args(["--color", "never", "--problem", "p"])
                .args(args)
                .env("LC_ALL", "C.UTF-8")
                .env_remove("CPF_STORAGE_CRASH_AT")
                .env_remove("CPF_STORAGE_PANIC_AT")
                .env_remove("CPF_STORAGE_PAUSE_AT")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(fs::File::create(self.path("stderr")).unwrap());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                command.process_group(0);
            }
            command
        }
        fn jobs(&self) -> Vec<PathBuf> {
            let Ok(entries) = fs::read_dir(self.path(".cpforge/runs")) else {
                return Vec::new();
            };
            let mut paths: Vec<_> = entries
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.is_dir())
                .collect();
            paths.sort();
            paths
        }
        #[cfg(unix)]
        fn reports_if_present(&self) -> Vec<serde_json::Value> {
            self.jobs()
                .into_iter()
                .filter_map(|path| {
                    let bytes = fs::read(path.join("report.json")).ok()?;
                    serde_json::from_slice(&bytes).ok()
                })
                .collect()
        }
        #[cfg(unix)]
        fn waiting(&self, child: &mut Running, count: usize, marker: &str) -> String {
            let until = Instant::now() + BOUND;
            loop {
                let stderr = fs::read_to_string(self.path("stderr")).unwrap();
                if stderr.matches(&format!("{marker} watching ")).count() >= count {
                    return stderr;
                }
                assert!(child.poll().is_none(), "watch exited early: {stderr}");
                assert!(Instant::now() < until, "watch never waited: {stderr}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        #[cfg(unix)]
        fn reports(&self, child: &mut Running, count: usize) -> Vec<serde_json::Value> {
            let until = Instant::now() + BOUND;
            loop {
                let reports = self.reports_if_present();
                if reports.len() >= count {
                    return reports;
                }
                assert!(
                    child.poll().is_none(),
                    "watch exited early: {}",
                    fs::read_to_string(self.path("stderr")).unwrap()
                );
                assert!(
                    Instant::now() < until,
                    "timed out waiting for {count} reports: {}",
                    fs::read_to_string(self.path("stderr")).unwrap()
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct Running {
        child: Child,
        reaped: bool,
        #[cfg(unix)]
        release: PathBuf,
    }
    impl Running {
        fn start(command: &mut Command) -> Self {
            Self {
                child: command.spawn().unwrap(),
                reaped: false,
                #[cfg(unix)]
                release: command.get_current_dir().unwrap().join("release"),
            }
        }
        fn poll(&mut self) -> Option<ExitStatus> {
            let status = self.child.try_wait().unwrap();
            if status.is_some() {
                self.reaped = true;
            }
            status
        }
        fn wait(&mut self) -> ExitStatus {
            let until = Instant::now() + BOUND;
            loop {
                if let Some(status) = self.poll() {
                    return status;
                }
                assert!(
                    Instant::now() < until,
                    "child did not exit within {BOUND:?}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        #[cfg(unix)]
        fn interrupt(&self) {
            assert!(!self.reaped);
            // SAFETY: this unreaped owned child still pins the numeric pid.
            assert_eq!(
                unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGINT) },
                0
            );
        }
    }
    impl Drop for Running {
        fn drop(&mut self) {
            if !self.reaped {
                #[cfg(unix)]
                {
                    // Let a fixture at the file barrier finish even if an
                    // assertion fails, and give cpf bounded orderly cleanup.
                    let _ = fs::write(&self.release, "go");
                    // SAFETY: the unreaped owned child pins this pid.
                    unsafe {
                        libc::kill(self.child.id() as libc::pid_t, libc::SIGINT);
                    }
                    let until = Instant::now() + Duration::from_secs(2);
                    while Instant::now() < until {
                        if self.poll().is_some() {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                #[cfg(unix)]
                // SAFETY: the child is unreaped, and spawn assigned this group.
                unsafe {
                    libc::killpg(self.child.id() as libc::pid_t, libc::SIGKILL);
                }
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }
    }

    #[test]
    fn cli_watch_conflicts_exit_two_before_admission() {
        let f = Fixture::new(false);
        for args in [
            vec!["test", "--watch", "--json"],
            vec!["test", "--watch", "--events"],
            vec![
                "test",
                "--watch",
                "--rerun",
                "20260101000000000-0123456789abcdef",
            ],
            vec![
                "test",
                "--watch",
                "--replay-transcript",
                "20260101000000000-0123456789abcdef/a",
            ],
            vec!["test", "--watch", "ls"],
        ] {
            let mut child = Running::start(&mut f.command(&args));
            assert_eq!(child.wait().code(), Some(2));
            assert!(f.jobs().is_empty());
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_watch_uses_the_pre_admission_refusal() {
        let f = Fixture::new(false);
        let mut child = Running::start(&mut f.command(&["test", "--watch"]));
        assert_eq!(child.wait().code(), Some(10));
        assert!(f.jobs().is_empty());
    }

    #[cfg(unix)]
    fn run_test<F: std::future::Future<Output = ()>>(body: impl FnOnce() -> F + Send + 'static) {
        let (send, receive) = std::sync::mpsc::channel();
        let worker = std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .unwrap()
                        .block_on(body());
                }));
                let _ = send.send(result);
            })
            .unwrap();
        match receive.recv_timeout(Duration::from_secs(90)) {
            Ok(Ok(())) => worker.join().unwrap(),
            Ok(Err(error)) => {
                worker.join().unwrap();
                std::panic::resume_unwind(error);
            }
            Err(_) => std::process::abort(),
        }
    }

    #[cfg(unix)]
    fn assert_interrupted(status: ExitStatus) {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(libc::SIGINT));
    }

    #[cfg(unix)]
    #[test]
    fn test_from_active_cwd_captures_real_problem_and_switching_link_does_not_retarget_watch() {
        run_test(move || async move {
            use std::os::unix::fs::symlink;
            let f = Fixture::new(false);
            let mut config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
            config.push_str("[workspace]\nactive='active'\n");
            f.write("cpforge.toml", &config);
            f.write(
                "problems/q/problem.toml",
                "schema=1\n[problem]\nid='local:q'\n[config]\nlanguage='fixture'\n",
            );
            f.write("problems/q/main.sh", "other source\n");
            f.write(
                ".cpforge/state.toml",
                "schema=1\ncurrent_problem='local:q'\n",
            );
            symlink(Path::new("problems").join("p"), f.path("active")).unwrap();
            let out = Command::new(env!("CARGO_BIN_EXE_cpf"))
                .current_dir(f.path("active"))
                .arg("--config")
                .arg(f.path("user.toml"))
                .args(["test", "--json"])
                .stdin(Stdio::null())
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            let jobs = f.jobs();
            assert_eq!(jobs.len(), 1);
            assert_eq!(
                fs::read(jobs[0].join("inputs").join("src").join("main.sh")).unwrap(),
                b"first source\n"
            );
            let mut child = Running::start(&mut f.command(&["test", "--watch"]));
            f.reports(&mut child, 2);
            let switched = Command::new(env!("CARGO_BIN_EXE_cpf"))
                .current_dir(&f.0)
                .arg("--config")
                .arg(f.path("user.toml"))
                .args(["switch", "q"])
                .output()
                .unwrap();
            assert_eq!(switched.status.code(), Some(0), "{switched:?}");
            assert_eq!(
                fs::read_link(f.path("active")).unwrap(),
                Path::new("problems").join("q")
            );
            // An edit through the repointed link belongs to q, outside this watch set.
            f.write("active/main.sh", "changed q source\n");
            let until = Instant::now() + Duration::from_millis(750);
            while Instant::now() < until {
                assert!(child.poll().is_none());
                assert_eq!(f.jobs().len(), 2);
                std::thread::sleep(Duration::from_millis(10));
            }
            f.write("problems/p/main.sh", "changed real p source\n");
            f.reports(&mut child, 3);
            child.interrupt();
            assert_interrupted(child.wait());
            assert_eq!(f.jobs().len(), 3);
            for job in f.jobs() {
                let source = fs::read(job.join("inputs").join("src").join("main.sh")).unwrap();
                assert!(source == b"first source\n" || source == b"changed real p source\n");
                assert!(!job.join("inputs").join("src").join("active").exists());
            }
        });
    }

    #[cfg(unix)]
    #[test]
    fn source_edit_runs_a_second_independent_job_then_idle_sigint_exits() {
        run_test(move || async move {
            let f = Fixture::new(false);
            let mut child = Running::start(&mut f.command(&["test", "--watch", "--jobs", "2"]));
            let first = f.reports(&mut child, 1);
            let waiting = f.waiting(&mut child, 1, "──");
            let line = waiting
                .lines()
                .find(|line| line.starts_with("── watching "))
                .unwrap();
            assert!(line.ends_with(" files for p | Ctrl-C to stop ──"), "{line}");
            let count = line
                .split_whitespace()
                .nth(2)
                .unwrap()
                .parse::<usize>()
                .unwrap();
            assert!(count >= 6, "{line}");
            assert_eq!(first[0]["result"]["verdict"], "passed");
            f.write(
                "problems/p/main.sh",
                "second source with different metadata\n",
            );
            let reports = f.reports(&mut child, 2);
            assert_eq!(reports.len(), 2);
            assert_ne!(reports[0]["job"]["id"], reports[1]["job"]["id"]);
            assert_ne!(
                reports[0]["job"]["sequence"]["n"],
                reports[1]["job"]["sequence"]["n"]
            );
            assert!(
                reports
                    .iter()
                    .all(|report| report["result"]["verdict"] == "passed")
            );
            f.waiting(&mut child, 2, "──");
            child.interrupt();
            assert_interrupted(child.wait());
            assert_eq!(f.jobs().len(), 2);
            let stderr = fs::read_to_string(f.path("stderr")).unwrap();
            assert_eq!(
                stderr
                    .matches("ran up to 2 tests at a time; wall times may be inflated")
                    .count(),
                2
            );
            assert_eq!(stderr.matches("── watching ").count(), 2);
            assert_eq!(stderr.matches("── change:").count(), 1);
            assert!(stderr.contains("problems/p/main.sh (+0 more) ── "));
        });
    }

    #[cfg(unix)]
    #[test]
    fn failed_iterations_keep_watching_and_new_configuration_inputs_are_added() {
        run_test(move || async move {
            let f = Fixture::new(false);
            let settings = fs::read_to_string(f.path("cpforge.toml"))
                .unwrap()
                .replace("exit:0", "exit:1");
            f.write("cpforge.toml", &settings);
            let mut child = Running::start(&mut f.command(&["test", "--watch"]));
            let first = f.reports(&mut child, 1);
            assert_eq!(first[0]["result"]["pre_delivery_exit"]["code"], 1);
            f.write("problems/p/support", "new support file\n");
            f.write("problems/p/problem.toml", "schema = 1\n[problem]\nid = 'local:p'\n[config]\nlanguage = 'fixture'\nsupport_files = ['support']\n");
            let _ = f.reports(&mut child, 2);
            f.write(
                "problems/p/support",
                "changed support file with different metadata\n",
            );
            let reports = f.reports(&mut child, 3);
            assert_eq!(reports.len(), 3);
            assert!(
                reports
                    .iter()
                    .all(|report| report["result"]["pre_delivery_exit"]["code"] == 1)
            );
            child.interrupt();
            assert_interrupted(child.wait());
            assert_eq!(f.jobs().len(), 3);
        });
    }

    #[cfg(unix)]
    #[test]
    fn error_iterations_wait_once_with_ascii_status_and_can_be_repaired() {
        run_test(move || async move {
            let f = Fixture::new(false);
            fs::remove_file(f.path("problems/p/tests/a.in")).unwrap();
            let mut command = f.command(&["test", "--watch"]);
            command.env("LC_ALL", "C");
            let mut child = Running::start(&mut command);
            let stderr = f.waiting(&mut child, 1, "--");
            assert!(stderr.contains("cpf: error:"), "{stderr}");
            assert!(
                stderr.contains(" files for p | Ctrl-C to stop --"),
                "{stderr}"
            );
            std::thread::sleep(Duration::from_millis(750));
            let stderr = fs::read_to_string(f.path("stderr")).unwrap();
            assert_eq!(stderr.matches("-- watching ").count(), 1, "{stderr}");
            f.write("problems/p/tests/a.in", "");
            let stderr = f.waiting(&mut child, 2, "--");
            assert_eq!(stderr.matches("-- change:").count(), 1, "{stderr}");
            assert!(!stderr.contains("──"), "{stderr}");
            child.interrupt();
            assert_interrupted(child.wait());
        });
    }

    #[cfg(unix)]
    fn started(f: &Fixture, child: &mut Running) {
        let until = Instant::now() + BOUND;
        while !f.path("started").is_file() {
            assert!(child.poll().is_none());
            assert!(Instant::now() < until, "fixture did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn edits_during_a_job_coalesce_and_never_cancel_the_running_job() {
        run_test(move || async move {
            let f = Fixture::new(true);
            let mut child = Running::start(&mut f.command(&["test", "--watch"]));
            started(&f, &mut child);
            for contents in ["second\n", "third source\n", "fourth and final source\n"] {
                f.write("problems/p/main.sh", contents);
                // Let each edit stabilize while the first job stays at its
                // bounded file barrier; several triggers still mean one rerun.
                std::thread::sleep(Duration::from_millis(600));
                assert!(f.reports_if_present().is_empty());
                assert_eq!(f.jobs().len(), 1);
            }
            f.write("release", "go");
            let reports = f.reports(&mut child, 2);
            assert!(
                reports
                    .iter()
                    .all(|report| report["result"]["verdict"] == "passed")
            );
            std::thread::sleep(Duration::from_millis(750));
            child.interrupt();
            assert_interrupted(child.wait());
            assert_eq!(f.jobs().len(), 2);
        });
    }

    #[cfg(unix)]
    #[test]
    fn sigint_during_the_first_job_persists_cancellation_and_exits_watch() {
        run_test(move || async move {
            let f = Fixture::new(true);
            let mut child = Running::start(&mut f.command(&["test", "--watch"]));
            started(&f, &mut child);
            child.interrupt();
            assert_interrupted(child.wait());
            let jobs = f.jobs();
            assert_eq!(jobs.len(), 1);
            let report: serde_json::Value =
                serde_json::from_slice(&fs::read(jobs[0].join("report.json")).unwrap()).unwrap();
            assert_eq!(report["result"]["verdict"], "cancelled");
            assert!(report["result"]["cancellation"].is_object());
        });
    }
}
