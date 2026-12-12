#![cfg(any(target_os = "linux", target_os = "macos"))]

use cpforge::supervisor as s;
use std::future::Future;
use std::time::{Duration, Instant};

fn run_test<F: Future<Output = ()>>(body: impl FnOnce() -> F + Send + 'static) {
    let (send, receive) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            s::init_process().unwrap();
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(body());
        }));
        let _ = send.send(result);
    });
    match receive.recv_timeout(Duration::from_secs(90)) {
        Ok(Ok(())) => worker.join().unwrap(),
        Ok(Err(error)) => std::panic::resume_unwind(error),
        Err(_) => std::process::abort(),
    }
}
fn program(mode: &str) -> s::ProgramSpec {
    s::ProgramSpec {
        program: cpf_fixture::harness::fixture_path(),
        args: vec!["limits".into(), mode.into()],
        cwd: std::env::current_dir().unwrap(),
        env: Vec::new(),
        stdin: s::StdinSpec::Null,
        stdout: s::OutputSpec::Null,
        stderr: s::OutputSpec::Null,
        limits: vec![s::LocalLimit::CpuTime { seconds: 1 }],
        measure: Vec::new(),
    }
}
#[cfg(target_os = "linux")]
async fn run(mode: &str, wall: Duration, options: &s::SpawnOptions) -> s::RootOutcome {
    let root = s::spawn_root(program(mode), s::admit().unwrap(), options).unwrap();
    s::wait_root(
        root,
        s::RunControls {
            wall_deadline: wall,
            cancel: s::CancelToken::new(),
            events: None,
        },
    )
    .await
}
#[test]
fn cpu_soft_hard_self_signal_child_allowances_and_wall_arbitration() {
    run_test(move || async move {
        // macOS refuses configured CPU limits until validation, so supervised
        // classification and pre-peer-teardown evidence apply only to Linux.
        #[cfg(target_os = "linux")]
        {
            use cpforge::report::{self as r, RunClass};
            for mode in [
                "soft",
                "hard",
                "self-signal",
                "children",
                "threads-cpu",
                "unwaited",
            ] {
                let result = run(mode, Duration::from_secs(20), &s::SpawnOptions::default()).await;
                let class = r::classify_run(&r::RunInput::from_root(
                    &result,
                    false,
                    [s::Exceed::Discard; 2],
                ));
                match mode {
                    "soft" | "hard" | "threads-cpu" => {
                        assert_eq!(class, RunClass::CpuTimeLimit, "{result:?}");
                        let evidence = result.cpu_limit.unwrap();
                        assert_eq!(
                            evidence.signal,
                            if mode != "hard" {
                                libc::SIGXCPU
                            } else {
                                libc::SIGKILL
                            }
                        );
                        let threshold = if mode == "hard" { 1_000_000 } else { 900_000 };
                        assert!(evidence.cpu_us >= threshold, "{result:?}");
                        assert_eq!(result.limits[0].effective_soft, Some(1));
                        assert_eq!(result.limits[0].effective_hard, Some(2));
                    }
                    "self-signal" | "unwaited" => {
                        assert!(matches!(
                            class,
                            RunClass::Signal {
                                signal: libc::SIGXCPU,
                                ..
                            }
                        ));
                        assert!(result.cpu_limit.is_none());
                        let cpu_us = result
                            .measurements
                            .iter()
                            .find(|measurement| measurement.kind == s::MetricKind::CpuTime)
                            .and_then(|measurement| measurement.value)
                            .expect("waited CPU usage");
                        assert!(
                            cpu_us < 500_000,
                            "self-signal must be clearly below 900 ms: {result:?}"
                        );
                    }
                    _ => {
                        assert_eq!(class, RunClass::ExitedZero);
                        assert!(result.cpu_limit.is_none());
                    }
                }
            }
            assert!(matches!(
                s::spawn_root(
                    program("soft"),
                    s::admit().unwrap(),
                    &s::SpawnOptions {
                        fail_limit_install: true,
                        ..s::SpawnOptions::default()
                    }
                ),
                Err(s::NotStarted::Limit(libc::EINVAL))
            ));
            let timed_out = run(
                "soft",
                Duration::from_secs(20),
                &s::SpawnOptions {
                    reap_never_ready: true,
                    ..s::SpawnOptions::default()
                },
            )
            .await;
            assert!(timed_out.cpu_limit.is_none());
            assert!(timed_out.errors.contains(&s::SupervisorError::ReapTimeout));
            assert!(matches!(
                r::classify_run(&r::RunInput::from_root(
                    &timed_out,
                    false,
                    [s::Exceed::Discard; 2]
                )),
                RunClass::Infrastructure { .. }
            ));
            for limited in [s::session::Role::S, s::session::Role::I] {
                for mode in ["soft", "hard"] {
                    let mut solution = program(mode);
                    let mut judge = program(mode);
                    let peer = if limited == s::session::Role::S {
                        &mut judge
                    } else {
                        &mut solution
                    };
                    peer.args = vec!["sleep:30000".into()];
                    peer.limits.clear();
                    let session = s::session::run_session(s::session::SessionSpec::new(
                        solution,
                        judge,
                        Duration::from_secs(20),
                    ))
                    .await;
                    let events = session.record.events();
                    let exit = events.iter().position(|e| matches!(e.fact, s::session::Fact::RootExited { role, cpu_limit: Some(_), provenance: s::session::Provenance::Natural, .. } if role == limited)).expect("CPU evidence was frozen before peer teardown");
                    let teardown = events.iter().position(|e| matches!(e.fact, s::session::Fact::StopRequested { role, cause: s::session::StopCause::Teardown(s::session::Teardown::PeerDecided) } if role != limited)).expect("peer teardown");
                    assert!(exit < teardown);
                }
            }
            let wall = run(
                "soft",
                Duration::from_millis(20),
                &s::SpawnOptions::default(),
            )
            .await;
            assert_eq!(wall.stop_trigger, Some(s::StopTrigger::WallDeadline));
            assert!(wall.cpu_limit.is_none());
            for timer_first in [false, true] {
                let gate = s::CancelToken::new();
                let root = s::spawn_root(
                    program("soft"),
                    s::admit().unwrap(),
                    &s::SpawnOptions {
                        supervisor_gate: Some(gate.clone()),
                        timer_first,
                        ..s::SpawnOptions::default()
                    },
                )
                .unwrap();
                let pid = root.pid();
                let release = async move {
                    // Wait without consuming status so both selection orders
                    // see an exit-ready root and an overdue wall timer.
                    let deadline = Instant::now() + Duration::from_secs(20);
                    loop {
                        let stat = std::fs::read_to_string(
                            std::path::PathBuf::from("/proc")
                                .join(pid.to_string())
                                .join("stat"),
                        )
                        .unwrap();
                        let state = stat.rsplit_once(')').unwrap().1.trim_start();
                        if state.starts_with('Z') {
                            break;
                        }
                        assert!(Instant::now() < deadline, "CPU burner did not exit");
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    tokio::time::sleep(Duration::from_millis(75)).await;
                    gate.cancel();
                };
                let wait = s::wait_root(
                    root,
                    s::RunControls {
                        wall_deadline: Duration::from_millis(10),
                        cancel: s::CancelToken::new(),
                        events: None,
                    },
                );
                let (result, ()) = tokio::join!(wait, release);
                assert!(
                    result
                        .violations
                        .iter()
                        .any(|v| matches!(v, s::Violation::WallDeadline { .. }))
                );
                assert!(result.stop_trigger.is_none());
                assert_eq!(
                    r::classify_run(&r::RunInput::from_root(
                        &result,
                        false,
                        [s::Exceed::Discard; 2]
                    )),
                    RunClass::CpuTimeLimit
                );
            }
        }
        #[cfg(target_os = "macos")]
        {
            let capability = s::capabilities()
                .limits
                .into_iter()
                .find(|c| c.kind == s::LimitKind::CpuTime)
                .unwrap();
            assert_eq!(capability.probe, Err("not_validated".into()));
            assert!(matches!(
                s::spawn_root(
                    program("soft"),
                    s::admit().unwrap(),
                    &s::SpawnOptions::default()
                ),
                Err(s::NotStarted::UnsupportedLimit)
            ));
            // Observe both kernel signals on the actual runner without claiming
            // supervisor support until the platform policy has been validated.
            use std::os::unix::process::ExitStatusExt;
            let mut observations = Vec::new();
            for (mode, expected) in [("probe-soft", libc::SIGXCPU), ("probe-hard", libc::SIGKILL)] {
                let mut child = std::process::Command::new(cpf_fixture::harness::fixture_path())
                    .args(["limits", mode])
                    .spawn()
                    .unwrap();
                let deadline = Instant::now() + Duration::from_secs(30);
                let mut timed_out = false;
                let status = loop {
                    if let Some(status) = child.try_wait().unwrap() {
                        break status;
                    }
                    if Instant::now() >= deadline {
                        timed_out = true;
                        child.kill().unwrap();
                        break child.wait().unwrap();
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                };
                eprintln!(
                    "macOS CPU probe {mode}: expected {expected}, observed {:?}, timed_out={timed_out}; support remains not_validated",
                    status.signal()
                );
                observations.push((mode, expected, status, timed_out));
            }
            // Collect both probes before asserting so CI reports both signals
            // even when one platform behavior differs from the policy.
            for (mode, expected, status, timed_out) in observations {
                assert!(!timed_out, "macOS CPU probe {mode} timed out");
                assert_eq!(status.signal(), Some(expected), "macOS CPU probe {mode}");
            }
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while s::debug_counters().slots_in_use != 0 {
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });
}

#[cfg(target_os = "linux")]
#[test]
fn inherited_cpu_hard_limit_is_refused_without_lowering() {
    run_test(move || async move {
        if std::env::var_os("CPF_CPU_INHERITED_TEST").is_some() {
            let value = libc::rlimit {
                rlim_cur: 1,
                rlim_max: 1,
            };
            // SAFETY: only this isolated subprocess lowers its own limits.
            assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_CPU, &value) }, 0);
            let configured = cpforge::config::Limits {
                cpu_time: Some(cpforge::config::Sourced {
                    value: 1,
                    origin: cpforge::config::Origin {
                        file: "cpu.toml".into(),
                        line: Some(1),
                        col: None,
                        key_path: "run.limits.cpu_time".into(),
                        span: None,
                    },
                    provenance: cpforge::config::Provenance::BuiltIn,
                    overlay: None,
                }),
                ..Default::default()
            };
            assert!(
                cpforge::exec::limit_errors(&configured)
                    .iter()
                    .any(|error| error.contains("inherited hard limit"))
            );
            assert!(matches!(
                s::spawn_root(
                    program("soft"),
                    s::admit().unwrap(),
                    &s::SpawnOptions::default()
                ),
                Err(s::NotStarted::Limit(libc::EPERM))
            ));
        } else {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "inherited_cpu_hard_limit_is_refused_without_lowering",
                    "--test-threads=1",
                ])
                .env("CPF_CPU_INHERITED_TEST", "1")
                .status()
                .unwrap();
            assert!(status.success());
        }
    });
}

#[cfg(target_os = "linux")]
#[test]
fn batch_cpu_and_wall_failures_reach_the_cli_report_and_exit_one() {
    run_test(move || async move {
        struct Workspace(std::path::PathBuf);
        impl Drop for Workspace {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let fixture = Workspace(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!(
                    "cpu-cli-{}",
                    cpforge::build::BuildId::generate().unwrap()
                )),
        );
        let problem = fixture.0.join("problems").join("A");
        let user = fixture.0.join("user");
        std::fs::create_dir_all(problem.join("tests")).unwrap();
        std::fs::create_dir_all(user.join("cpforge")).unwrap();
        std::fs::create_dir_all(fixture.0.join(".cpforge")).unwrap();
        std::fs::write(
            fixture.0.join(".cpforge").join("job-seq"),
            "schema = 1\nepoch = '0123456789abcdef0123456789abcdef'\nnext = '0'\n",
        )
        .unwrap();
        std::fs::write(fixture.0.join("cpforge.toml"), "schema=1\n").unwrap();
        std::fs::write(user.join("cpforge").join("config.toml"), "schema=1\n").unwrap();
        std::fs::write(problem.join("main.py"), "pass\n").unwrap();
        std::fs::write(problem.join("tests").join("a.in"), "").unwrap();
        std::fs::write(problem.join("tests").join("a.ans"), "").unwrap();
        std::fs::write(problem.join("tests.toml"), "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\nanswer='tests/a.ans'\norigin='custom'\nenabled=true\n").unwrap();
        let executable =
            serde_json::to_string(cpf_fixture::harness::fixture_path().to_str().unwrap()).unwrap();
        for (wall, verdict, signal) in [
            (20.0, "cpu_time_limit", Some(24)),
            (0.02, "wall_deadline", None),
        ] {
            std::fs::write(problem.join("problem.toml"), format!("schema=1\n[problem]\nid='local:A'\n[config]\nlanguage='python'\n[config.run]\nargv=[{executable}, 'limits', 'soft']\ndeadline_s={wall}\n[config.run.limits]\ncpu_time=1\n")).unwrap();
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_cpf"))
                .current_dir(&fixture.0)
                .env("HOME", &user)
                .env("XDG_CONFIG_HOME", &user)
                .env_remove("CPF_STORAGE_CRASH_AT")
                .env_remove("CPF_STORAGE_PAUSE_AT")
                .env_remove("CPF_STORAGE_CGROUP_FAULT")
                .env_remove("CPF_HOOK_DEPTH")
                .args(["--problem", "A", "test", "--json"])
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["result"]["verdict"], verdict);
            assert_eq!(report["tests"][0]["verdict"]["kind"], verdict);
            assert_eq!(report["result"]["counts"]["by_class"][verdict], 1);
            assert_eq!(report["result"]["counts"]["by_verdict"][verdict], 1);
            let summary = &report["executions"][0]["summary"];
            assert_eq!(summary["cpu_limit"]["signal"].as_i64(), signal);
            assert_eq!(summary["limits"][0]["effective_soft"], "1");
            assert_eq!(summary["limits"][0]["effective_hard"], "2");
        }
    });
}
