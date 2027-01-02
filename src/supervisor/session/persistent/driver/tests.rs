use super::*;
use cpf_fixture::harness::fixture_path;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

fn runtime(body: impl Future<Output = ()>) {
    let _lock = roots::tests::TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    s::init_process().unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(20), body)
                .await
                .expect("persistent driver test timed out");
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let counters = s::debug_counters();
                    if counters.slots_in_use == 0
                        && counters.service_pending == 0
                        && counters.credits_in_use == 1
                    {
                        break;
                    }
                    tokio::time::sleep(TICK).await;
                }
            })
            .await
            .expect("persistent roots/workers did not reach quiescence");
        });
}

fn program(steps: &[&str]) -> s::ProgramSpec {
    s::ProgramSpec {
        program: fixture_path(),
        args: steps.iter().map(Into::into).collect(),
        cwd: std::env::current_dir().unwrap(),
        env: Vec::new(),
        stdin: s::StdinSpec::Connected,
        stdout: s::OutputSpec::Connected,
        stderr: s::OutputSpec::Capture(s::StreamPolicy {
            sink: s::Sink::Memory,
            budget: 1024,
            on_exceed: s::Exceed::Kill,
            events: false,
        }),
        limits: Vec::new(),
        measure: vec![s::MetricKind::CpuTime, s::MetricKind::PeakRss],
    }
}
fn spec(solution: &[&str], count: usize) -> Spec {
    Spec {
        creator: Arc::new(s::Creator::start().unwrap()),
        owner: None,
        solution: program(solution),
        resources: None,
        cases: (0..count)
            .map(|_| SessionCase {
                transcript: None,
                interactor: program(&["pingpong:1"]),
                resources: None,
                budget: CaseBudget {
                    interactor_wall_us: None,
                    wall_us: 2_000_000,
                    cpu_seconds: None,
                    stdout_bytes: 1024 * 1024,
                    stderr_bytes: 1024,
                },
                interactor_cap: 1024 * 1024,
                spawn_options: s::SpawnOptions::default(),
            })
            .collect(),
        interactor_allowance: Duration::from_secs(1),
        peer_allowance: Duration::from_millis(100),
        idle: None,
        queue_bytes: 64 * 1024,
        queue_records: 64,
        cancel: s::CancelToken::new(),
        spawn_options: s::SpawnOptions::default(),
    }
}
fn root(record: &RunRecord) -> &s::RootOutcome {
    match record {
        RunRecord::Started(root) => root,
        other => panic!("expected root: {other:?}"),
    }
}
fn accepted(driver: &mut Driver) {
    driver.judged(CaseDisposition::Accepted).unwrap();
}
fn disposition(outcome: &Outcome, position: usize) -> Option<CaseDisposition> {
    outcome.lifecycle.cases()[position].disposition
}

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::current_dir().unwrap().join(format!(
            ".cpf-persistent-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn three_cases_reuse_one_pid_and_aggregate_cpu_and_stderr_budgets() {
    runtime(async {
        let directory = Directory::new();
        let mut spec = spec(&[], 3);
        spec.solution.args.push("write:stderr:1500".into());
        for position in 0..3 {
            spec.solution.args.extend([
                "read-exactly:1".into(),
                format!(
                    "identity-file:{}",
                    directory.0.join(position.to_string()).display()
                )
                .into(),
                "write:stdout:1".into(),
            ]);
        }
        spec.solution.args.push("echo".into());
        // Darwin currently refuses CpuTime limits (E §4.2); requesting one
        // would test a failed start rather than shared-root reuse. Portable
        // budget-planning tests still verify CPU aggregation on every host.
        #[cfg(target_os = "linux")]
        for case in &mut spec.cases {
            case.budget.cpu_seconds = Some(2);
        }
        let mut driver = Driver::start(spec).await;
        let pid = driver.solution_pid().expect("start must publish S's pid");
        let mut identity = None;
        for position in 0..3 {
            assert!(driver.run_next().await);
            assert_eq!(driver.solution_pid(), Some(pid));
            let actual = std::fs::read_to_string(directory.0.join(position.to_string())).unwrap();
            assert_eq!(
                actual
                    .split_whitespace()
                    .next()
                    .unwrap()
                    .parse::<u32>()
                    .unwrap(),
                pid
            );
            if let Some(identity) = &identity {
                assert_eq!(identity, &actual);
            } else {
                identity = Some(actual);
            }
            assert_eq!(driver.cases()[position].unconsumed, Some(0));
            assert_eq!(
                driver.cases()[position]
                    .solution_to_interactor
                    .as_ref()
                    .unwrap()
                    .bytes_read,
                1
            );
            accepted(&mut driver);
            assert!(!driver.lifecycle().cases()[position].final_verdict);
            assert!(
                driver.lifecycle().cases()[..position]
                    .iter()
                    .all(|c| c.final_verdict)
            );
        }
        assert!(!driver.run_next().await);
        let outcome = driver.finish().await;
        assert!(
            outcome
                .lifecycle
                .cases()
                .iter()
                .all(|c| c.final_verdict && c.disposition == Some(CaseDisposition::Accepted)),
            "expected three finalized accepted cases; lifecycle, root outcomes and case failure details: {outcome:#?}"
        );
        assert_eq!(outcome.lifecycle.ended_by(), None);
        let solution = root(outcome.solution.as_ref().unwrap());
        assert_eq!(solution.status, s::Termination::Exited { code: 0 });
        assert_eq!(solution.stderr.as_ref().unwrap().observed, 1500);
        assert!(solution.stderr.as_ref().unwrap().exceeded_at.is_none());
        #[cfg(target_os = "linux")]
        assert!(
            solution
                .limits
                .iter()
                .any(|l| l.configured == s::LocalLimit::CpuTime { seconds: 6 })
        );
        assert!(
            outcome
                .cases
                .iter()
                .all(|c| root(&c.interactor).termination.cleanup == s::Cleanup::Confirmed)
        );
    });
}

#[test]
fn second_case_rejection_closes_membership_without_starting_third_interactor() {
    runtime(async {
        let mut spec = spec(&["pong:3", "echo"], 3);
        spec.cases[1].interactor.args.push("exit:1".into());
        let mut driver = Driver::start(spec).await;
        assert!(driver.run_next().await);
        accepted(&mut driver);
        assert!(driver.run_next().await);
        assert_eq!(
            root(&driver.cases()[1].interactor).status,
            s::Termination::Exited { code: 1 }
        );
        driver.judged(CaseDisposition::Rejected).unwrap();
        assert!(!driver.run_next().await);
        let outcome = driver.finish().await;
        assert_eq!(outcome.cases.len(), 2);
        assert_eq!(disposition(&outcome, 0), Some(CaseDisposition::Accepted));
        assert_eq!(disposition(&outcome, 1), Some(CaseDisposition::Rejected));
        assert_eq!(outcome.lifecycle.not_run(2), Some(EndReason::SessionEnded));
    });
}

#[test]
fn extra_solution_bytes_are_measured_before_another_case_can_start() {
    runtime(async {
        let mut driver = Driver::start(spec(&["pong:1", "write:stdout:131072:e", "hold"], 2)).await;
        assert!(driver.run_next().await);
        assert!(driver.cases()[0].unconsumed.unwrap() > 0);
        accepted(&mut driver);
        assert!(!driver.run_next().await);
        let outcome = driver.finish().await;
        assert_eq!(disposition(&outcome, 0), Some(CaseDisposition::Unconsumed));
        assert_eq!(
            outcome.lifecycle.total_unconsumed(),
            outcome.cases[0].unconsumed.unwrap()
        );
        assert_eq!(outcome.lifecycle.not_run(1), Some(EndReason::SessionEnded));
    });
}

#[test]
fn crash_during_judging_revises_the_preceding_case() {
    runtime(async {
        let directory = Directory::new();
        let marker = directory.0.join("crash");
        let wait = format!("wait-file:{}", marker.display());
        let mut driver = Driver::start(spec(&["pong:1", &wait, "signal:SEGV"], 2)).await;
        assert!(driver.run_next().await);
        accepted(&mut driver);
        std::fs::write(&marker, "go").unwrap();
        while driver.solution_exit.is_none() {
            driver.supervise(tokio::time::sleep(TICK)).await;
        }
        assert!(!driver.run_next().await);
        let outcome = driver.finish().await;
        assert_eq!(
            disposition(&outcome, 0),
            Some(CaseDisposition::SolutionFailed)
        );
        assert_eq!(outcome.lifecycle.not_run(1), Some(EndReason::SessionEnded));
    });
}

#[test]
fn final_nonzero_exit_is_charged_only_to_the_last_case() {
    runtime(async {
        let mut driver = Driver::start(spec(&["pong:3", "echo", "exit:9"], 3)).await;
        for _ in 0..3 {
            assert!(driver.run_next().await);
            accepted(&mut driver);
        }
        let outcome = driver.finish().await;
        assert_eq!(
            root(outcome.solution.as_ref().unwrap()).status,
            s::Termination::Exited { code: 9 }
        );
        assert_eq!(disposition(&outcome, 0), Some(CaseDisposition::Accepted));
        assert_eq!(disposition(&outcome, 1), Some(CaseDisposition::Accepted));
        assert_eq!(
            disposition(&outcome, 2),
            Some(CaseDisposition::SolutionFailed)
        );
    });
}

#[test]
fn second_case_has_its_own_wall_deadline() {
    runtime(async {
        let mut spec = spec(&["pong:1", "hold"], 3);
        spec.cases[1].budget.wall_us = 40_000;
        let mut driver = Driver::start(spec).await;
        assert!(driver.run_next().await);
        accepted(&mut driver);
        assert!(driver.run_next().await);
        accepted(&mut driver);
        let outcome = driver.finish().await;
        assert_eq!(disposition(&outcome, 0), Some(CaseDisposition::Accepted));
        assert_eq!(
            disposition(&outcome, 1),
            Some(CaseDisposition::SolutionFailed)
        );
        assert!(outcome.cases[1].record.events().iter().any(|e| matches!(
            e.fact,
            Fact::StopRequested {
                role: Role::S,
                cause: StopCause::OwnLimit(OwnLimit::Wall)
            }
        )));
        assert_eq!(outcome.lifecycle.not_run(2), Some(EndReason::SessionEnded));
    });
}

#[test]
fn cancellation_mid_second_case_keeps_the_first_verdict() {
    runtime(async {
        let directory = Directory::new();
        let marker = directory.0.join("second");
        let mut spec = spec(&["pong:3", "echo"], 3);
        spec.cases[1].interactor.args.extend([
            format!("identity-file:{}", marker.display()).into(),
            "hold".into(),
        ]);
        let cancel = spec.cancel.clone();
        let mut driver = Driver::start(spec).await;
        assert!(driver.run_next().await);
        accepted(&mut driver);
        let signal = async {
            while !marker.is_file() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            cancel.cancel();
        };
        let (started, ()) = tokio::join!(driver.run_next(), signal);
        assert!(started);
        let outcome = driver.finish().await;
        assert_eq!(disposition(&outcome, 0), Some(CaseDisposition::Accepted));
        assert_eq!(disposition(&outcome, 1), Some(CaseDisposition::Cancelled));
        assert_eq!(
            outcome.lifecycle.not_run(2),
            Some(EndReason::AdmissionClosed)
        );
    });
}

#[test]
fn interactor_descendant_cleanup_does_not_stop_the_solution() {
    runtime(async {
        let mut spec = spec(&["pong:2", "echo"], 2);
        spec.cases[0]
            .interactor
            .args
            .insert(0, "spawn:1:hold".into());
        let mut driver = Driver::start(spec).await;
        for _ in 0..2 {
            assert!(driver.run_next().await);
            accepted(&mut driver);
        }
        let outcome = driver.finish().await;
        assert_eq!(disposition(&outcome, 0), Some(CaseDisposition::Accepted));
        assert_eq!(disposition(&outcome, 1), Some(CaseDisposition::Accepted));
        assert_eq!(
            root(outcome.solution.as_ref().unwrap()).status,
            s::Termination::Exited { code: 0 }
        );
    });
}

#[test]
fn empty_cancelled_and_invalid_sessions_create_no_roots() {
    runtime(async {
        let driver = Driver::start(spec(&["hold"], 0)).await;
        assert!(driver.finish().await.solution.is_none());
        let cancelled = spec(&["hold"], 2);
        cancelled.cancel.cancel();
        let outcome = Driver::start(cancelled).await.finish().await;
        assert!(matches!(outcome.solution, Some(RunRecord::NotStarted(_))));
        assert!(outcome.cases.is_empty());
        assert_eq!(
            outcome.lifecycle.not_run(0),
            Some(EndReason::AdmissionClosed)
        );
        let mut invalid = spec(&["hold"], 2);
        invalid.cases[0].budget.wall_us = u64::MAX;
        let outcome = Driver::start(invalid).await.finish().await;
        assert!(matches!(outcome.solution, Some(RunRecord::NotStarted(_))));
        assert!(outcome.cases.is_empty());
    });
}

#[test]
fn a_clean_solution_eof_is_visible_to_later_interactors() {
    runtime(async {
        let mut spec = spec(&["exit:0"], 2);
        for case in &mut spec.cases {
            case.interactor = program(&["exit:0"]);
        }
        let mut driver = Driver::start(spec).await;
        for _ in 0..2 {
            assert!(driver.run_next().await);
            assert_eq!(driver.cases().last().unwrap().unconsumed, Some(0));
            accepted(&mut driver);
        }
        let outcome = driver.finish().await;
        assert!(
            outcome
                .lifecycle
                .cases()
                .iter()
                .all(|c| c.disposition == Some(CaseDisposition::Accepted))
        );
    });
}

#[test]
fn idle_watchdog_restarts_for_the_next_case() {
    runtime(async {
        let mut spec = spec(&["pong:1", "hold"], 3);
        spec.idle = Some(Duration::from_millis(100));
        let mut driver = Driver::start(spec).await;
        assert!(driver.run_next().await);
        accepted(&mut driver);
        assert!(driver.run_next().await);
        accepted(&mut driver);
        let outcome = driver.finish().await;
        assert_eq!(disposition(&outcome, 0), Some(CaseDisposition::Accepted));
        assert_eq!(
            disposition(&outcome, 1),
            Some(CaseDisposition::SolutionFailed)
        );
        assert!(outcome.cases[1].record.events().iter().any(|e| matches!(
            e.fact,
            Fact::StopRequested {
                role: Role::S,
                cause: StopCause::Idle
            }
        )));
        assert_eq!(outcome.lifecycle.not_run(2), Some(EndReason::SessionEnded));
    });
}

#[test]
fn final_output_cap_includes_bytes_buffered_at_solution_exit() {
    runtime(async {
        let mut spec = spec(&["pong:1", "echo", "write:stdout:4096"], 1);
        spec.cases[0].budget.stdout_bytes = 16;
        let mut driver = Driver::start(spec).await;
        assert!(driver.run_next().await);
        accepted(&mut driver);
        let outcome = driver.finish().await;
        assert_eq!(
            disposition(&outcome, 0),
            Some(CaseDisposition::SolutionFailed)
        );
        assert!(outcome.cases[0].record.events().iter().any(|e| matches!(
            e.fact,
            Fact::StopRequested {
                role: Role::S,
                cause: StopCause::OwnLimit(OwnLimit::DialogueOutput)
            }
        )));
    });
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn bounded_interactor_cleanup_keeps_finished_verdicts_and_closes_admission() {
    runtime(async {
        let mut spec = spec(&["pong:3", "echo"], 3);
        spec.interactor_allowance = Duration::from_millis(100);
        let gate = s::CancelToken::new();
        spec.cases[1].spawn_options.cleanup_scan_gate = Some(gate.clone());
        let mut driver = Driver::start(spec).await;
        assert!(driver.run_next().await);
        accepted(&mut driver);
        assert!(driver.run_next().await);
        assert!(matches!(
            driver.cases()[1].interactor,
            RunRecord::Transferred
        ));
        gate.cancel();
        let outcome = driver.finish().await;
        assert_eq!(disposition(&outcome, 0), Some(CaseDisposition::Accepted));
        assert_eq!(
            disposition(&outcome, 1),
            Some(CaseDisposition::Infrastructure)
        );
        assert_eq!(
            outcome.lifecycle.not_run(2),
            Some(EndReason::AdmissionClosed)
        );
    });
}

#[test]
fn session_cap_stops_solution_without_abandoning_bounded_judge_extraction() {
    runtime(async {
        let mut driver = Driver::start(spec(&["pong:1", "hold"], 2)).await;
        assert!(driver.run_next().await);
        driver.deadline = Instant::now();
        let extracted = driver
            .supervise(async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                42
            })
            .await;
        assert_eq!(extracted, Some(42));
        assert!(driver.cases()[0].record.events().iter().any(|e| matches!(
            e.fact,
            Fact::StopRequested {
                role: Role::S,
                cause: StopCause::SessionLimit
            }
        )));
        driver.judged(CaseDisposition::Rejected).unwrap();
        let outcome = driver.finish().await;
        assert_eq!(disposition(&outcome, 0), Some(CaseDisposition::Rejected));
        assert_eq!(outcome.lifecycle.not_run(1), Some(EndReason::SessionEnded));
    });
}

#[test]
fn each_case_records_a_complete_format_three_trace_while_solution_stays_alive() {
    runtime(async {
        use crate::supervisor::session::playback::{Evidence, SourceError, VerifiedTranscript};
        let directory = Directory::new();
        let mut spec = spec(&[], 3);
        for (position, case) in spec.cases.iter_mut().enumerate() {
            case.transcript = Some((directory.0.join(format!("case-{position}")), 7));
            spec.solution
                .args
                .extend(["read-exactly:1".into(), "write:stdout:1".into()]);
        }
        spec.solution.args.push("echo".into());
        let mut driver = Driver::start(spec).await;
        for position in 0..3 {
            assert!(driver.run_next().await);
            let case = &driver.cases()[position];
            assert!(matches!(
                case.transcript.status,
                super::super::super::TranscriptStatus::Complete
            ));
            let path = directory.0.join(format!("case-{position}"));
            let source = VerifiedTranscript::open_interactor(&path, &Evidence::default()).unwrap();
            assert_eq!(source.persistent(), Some((7, position as u32, 0)));
            assert!(matches!(
                VerifiedTranscript::open(&path, &Evidence::default()),
                Err(SourceError::Ineligible(_))
            ));
            let meta: serde_json::Value =
                serde_json::from_slice(&std::fs::read(path.join("meta.json")).unwrap()).unwrap();
            assert_eq!(meta["s_read"], "1");
            assert_eq!(meta["i_read"], "1");
            assert!(
                !case
                    .record
                    .events()
                    .iter()
                    .any(|e| matches!(e.fact, Fact::RootExited { role: Role::S, .. }))
            );
            accepted(&mut driver);
        }
        let outcome = driver.finish().await;
        assert_eq!(
            root(outcome.solution.as_ref().unwrap()).status,
            s::Termination::Exited { code: 0 }
        );
    });
}

#[test]
fn synchronous_commit_hook_cancels_only_the_new_case() {
    runtime(async {
        let spec = spec(&["pong:3", "echo"], 3);
        let cancel = spec.cancel.clone();
        let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let completed_at_commit = completed.clone();
        let mut driver = Driver::start(spec).await;
        assert!(driver.run_next().await);
        accepted(&mut driver);
        assert!(
            driver
                .run_next_committed(move |previous| {
                    let (case, state) = previous.expect("first case finalized by second start");
                    assert_eq!(case.position, 0);
                    assert!(state.final_verdict);
                    assert_eq!(state.disposition, Some(CaseDisposition::Accepted));
                    cancel.cancel();
                    completed_at_commit.store(true, Ordering::SeqCst);
                })
                .await
        );
        assert!(completed.load(Ordering::SeqCst));
        let outcome = driver.finish().await;
        assert_eq!(disposition(&outcome, 0), Some(CaseDisposition::Accepted));
        assert_eq!(disposition(&outcome, 1), Some(CaseDisposition::Cancelled));
        assert_eq!(
            outcome.lifecycle.not_run(2),
            Some(EndReason::AdmissionClosed)
        );
    });
}

#[test]
fn cancellation_before_commit_does_not_call_the_hook() {
    runtime(async {
        let spec = spec(&["pong:3", "echo"], 3);
        let cancel = spec.cancel.clone();
        let mut driver = Driver::start(spec).await;
        assert!(driver.run_next().await);
        accepted(&mut driver);
        cancel.cancel();
        assert!(
            !driver
                .run_next_committed(|_| panic!("uncommitted start"))
                .await
        );
        let outcome = driver.finish().await;
        assert_eq!(disposition(&outcome, 0), Some(CaseDisposition::Cancelled));
        assert_eq!(
            outcome.lifecycle.not_run(1),
            Some(EndReason::AdmissionClosed)
        );
    });
}
