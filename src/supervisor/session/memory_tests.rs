//! Real samplers feed one coordinator wakeup in both readiness orders.
use super::*;
use crate::supervisor::{self as s, LocalLimit, MetricKind, OutputSpec, StdinSpec};
use std::future::Future;
use std::time::Instant;

fn run_test<F: Future<Output = ()>>(body: impl FnOnce() -> F + Send + 'static) {
    let (send, receive) = std::sync::mpsc::channel();
    let worker = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _lock = s::root::unix::tests::TEST_LOCK
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                s::init_process().unwrap();
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(async {
                        body().await;
                        until(|| {
                            s::debug_counters().slots_in_use == 0
                                && s::debug_counters().credits_in_use == 1
                        })
                        .await;
                    });
            }));
            let _ = send.send(result);
        })
        .unwrap();
    match receive.recv_timeout(Duration::from_secs(90)) {
        Ok(Ok(())) => worker.join().unwrap(),
        Ok(Err(panic)) => std::panic::resume_unwind(panic),
        Err(_) => {
            eprintln!("memory coordinator real-time watchdog expired");
            std::process::abort();
        }
    }
}
async fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "memory coordinator condition timed out"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}
fn program(steps: &[&str], limited: bool) -> ProgramSpec {
    ProgramSpec {
        program: cpf_fixture::harness::fixture_path(),
        args: steps.iter().map(Into::into).collect(),
        cwd: std::env::current_dir().unwrap(),
        env: Vec::new(),
        stdin: StdinSpec::Null,
        stdout: OutputSpec::Null,
        stderr: OutputSpec::Null,
        limits: if limited {
            vec![LocalLimit::SampledMemory { bytes: 32 << 20 }]
        } else {
            Vec::new()
        },
        measure: vec![MetricKind::PeakMemory],
    }
}
fn prepare(solution: &[&str], interactor: &[&str]) -> Box<unix::PreparedSession> {
    let spec = SessionSpec::new(
        program(solution, true),
        program(interactor, false),
        Duration::from_secs(30),
    );
    match unix::prepare(spec, &s::creation::CreationState::default()) {
        unix::SessionStart::Ready(start) => start,
        unix::SessionStart::Failed(outcome) => panic!("{outcome:?}"),
    }
}
fn stop(outcome: &SessionOutcome, role: Role) -> StopCause {
    outcome
        .record
        .events()
        .iter()
        .find_map(|e| match e.fact {
            Fact::StopRequested { role: r, cause } if r == role => Some(cause),
            _ => None,
        })
        .unwrap()
}

#[test]
fn same_wakeup_real_sample_is_arbitrated_against_all_session_triggers() {
    run_test(move || async move {
        for memory_first in [false, true] {
            for other in [
                StopCause::OwnLimit(OwnLimit::Wall),
                StopCause::PeerAllowanceExpired,
                StopCause::SessionLimit,
                StopCause::Idle,
                StopCause::Teardown(Teardown::Cancel),
            ] {
                let steps = if memory_first {
                    ["touch-mem:48", "write:stdout:1024", "hold"]
                } else {
                    ["write:stdout:1024", "touch-mem:48", "hold"]
                };
                let mut start = prepare(
                    &steps,
                    if other == StopCause::PeerAllowanceExpired {
                        &["exit:0"]
                    } else {
                        &["hold"]
                    },
                );
                until(|| {
                    start.owned[0]
                        .as_ref()
                        .unwrap()
                        .session_memory_sample()
                        .is_some()
                })
                .await;
                let gate = s::CancelToken::new();
                start.spec.spawn_options[0].supervisor_gate = Some(gate.clone());
                let counters = start.counters[0].clone();
                match other {
                    StopCause::OwnLimit(OwnLimit::Wall) => {
                        start.spec.wall_deadline = Duration::ZERO
                    }
                    StopCause::PeerAllowanceExpired => start.spec.peer_allowance = Duration::ZERO,
                    StopCause::SessionLimit => start.spec.session_deadline = Some(Duration::ZERO),
                    StopCause::Idle => start.spec.idle = Some(Duration::ZERO),
                    StopCause::Teardown(Teardown::Cancel) => start.spec.cancel.cancel(),
                    _ => unreachable!(),
                }
                let running = tokio::spawn(unix::coordinate(start));
                until(|| counters.snapshot().bytes_read >= 1024).await;
                gate.cancel();
                let outcome = Box::new(running.await.unwrap());
                let expected = if matches!(
                    other,
                    StopCause::OwnLimit(OwnLimit::Wall) | StopCause::Teardown(Teardown::Cancel)
                ) {
                    other
                } else {
                    StopCause::OwnLimit(OwnLimit::Memory)
                };
                assert_eq!(stop(&outcome, Role::S), expected, "{outcome:?}");
                until(|| {
                    s::debug_counters().slots_in_use == 0 && s::debug_counters().credits_in_use == 1
                })
                .await;
            }
        }
    });
}

#[test]
fn output_ready_before_or_after_real_memory_has_the_same_winning_stop() {
    run_test(move || async move {
        for memory_first in [false, true] {
            let steps = if memory_first {
                ["touch-mem:48", "write:stdout:1024", "hold"]
            } else {
                ["write:stdout:1024", "touch-mem:48", "hold"]
            };
            let mut spec = SessionSpec::new(
                program(&steps, true),
                program(&["hold"], false),
                Duration::from_secs(30),
            );
            spec.dialogue_cap[0] = 1;
            let gate = s::CancelToken::new();
            spec.spawn_options[0].supervisor_gate = Some(gate.clone());
            let start = match unix::prepare(spec, &s::creation::CreationState::default()) {
                unix::SessionStart::Ready(start) => start,
                unix::SessionStart::Failed(outcome) => panic!("{outcome:?}"),
            };
            until(|| {
                start.owned[0]
                    .as_ref()
                    .unwrap()
                    .session_memory_sample()
                    .is_some()
            })
            .await;
            let counters = start.counters[0].clone();
            let running = tokio::spawn(unix::coordinate(start));
            until(|| counters.snapshot().bytes_read >= 1024).await;
            gate.cancel();
            let outcome = running.await.unwrap();
            assert_eq!(
                stop(&outcome, Role::S),
                StopCause::OwnLimit(OwnLimit::DialogueOutput)
            );
            let RunRecord::Started(run) = &outcome.solution else {
                panic!("{outcome:?}");
            };
            assert_eq!(
                run.stop_trigger,
                Some(s::StopTrigger::OutputBudget(s::Stream::Stdout))
            );
        }
    });
}

#[test]
fn coordinator_memory_commit_and_later_wall_reconciliation_keep_the_first_stop() {
    run_test(move || async move {
        for memory_first in [false, true] {
            let observed = s::CancelToken::new();
            let mut spec = SessionSpec::new(
                program(&["touch-mem:48", "hold"], true),
                program(&["hold"], false),
                Duration::from_secs(30),
            );
            spec.spawn_options[0].exit_observation_gate = Some(observed.clone());
            let mut start = match unix::prepare(spec, &s::creation::CreationState::default()) {
                unix::SessionStart::Ready(start) => start,
                unix::SessionStart::Failed(outcome) => panic!("{outcome:?}"),
            };
            until(|| {
                start.owned[0]
                    .as_ref()
                    .unwrap()
                    .session_memory_sample()
                    .is_some()
            })
            .await;
            let origin = start.owned[0].as_mut().unwrap().session_start();
            let wall = if memory_first {
                origin.elapsed() + Duration::from_millis(100)
            } else {
                Duration::ZERO
            };
            start.spec.wall_deadline = wall;
            let running = tokio::spawn(unix::coordinate(start));
            // Hold only exit observation: native sampling and the coordinator's
            // first stop run immediately. Reconcile wall after its 50 ms grace.
            tokio::time::sleep_until((origin + wall + Duration::from_millis(100)).into()).await;
            observed.cancel();
            let outcome = Box::new(running.await.unwrap());
            let expected = if memory_first {
                OwnLimit::Memory
            } else {
                OwnLimit::Wall
            };
            assert_eq!(stop(&outcome, Role::S), StopCause::OwnLimit(expected));
            assert_eq!(
                outcome
                    .record
                    .events()
                    .iter()
                    .filter(|e| matches!(e.fact, Fact::StopRequested { role: Role::S, .. }))
                    .count(),
                1
            );
            let RunRecord::Started(root) = &outcome.solution else {
                panic!("{outcome:?}");
            };
            assert!(root.errors.is_empty(), "{root:?}");
            assert!(
                root.violations
                    .iter()
                    .any(|v| matches!(v, s::Violation::WallDeadline { .. }))
            );
            let class = crate::report::classify_run(&crate::report::RunInput::from_root(
                root,
                false,
                [s::Exceed::Discard; 2],
            ));
            assert_eq!(
                class,
                if memory_first {
                    crate::report::RunClass::MemoryLimit
                } else {
                    crate::report::RunClass::WallDeadline
                }
            );
            until(|| {
                s::debug_counters().slots_in_use == 0 && s::debug_counters().credits_in_use == 1
            })
            .await;
        }
    });
}

#[test]
fn exit_ready_session_drops_a_real_pending_memory_sample() {
    run_test(move || async move {
        let mut start = prepare(&["touch-mem:48", "sleep:100", "exit:0"], &["hold"]);
        until(|| {
            start.owned[0]
                .as_ref()
                .unwrap()
                .session_memory_sample()
                .is_some()
        })
        .await;
        let deadline = Instant::now() + Duration::from_secs(10);
        while start.owned[0]
            .as_mut()
            .unwrap()
            .session_observe(Duration::from_secs(30))
            .await
            .unwrap()
            .is_none()
        {
            assert!(Instant::now() < deadline, "root exit was not observed");
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        start.spec.peer_allowance = Duration::ZERO;
        let outcome = Box::new(unix::coordinate(start).await);
        assert!(!outcome.record.events().iter().any(|e| matches!(
            e.fact,
            Fact::StopRequested {
                role: Role::S,
                cause: StopCause::OwnLimit(OwnLimit::Memory),
            }
        )));
        let RunRecord::Started(root) = &outcome.solution else {
            panic!("{outcome:?}");
        };
        assert_eq!(root.stop_trigger, None);
        assert_eq!(root.status, s::Termination::Exited { code: 0 });
        assert!(root.errors.is_empty(), "{root:?}");
    });
}
