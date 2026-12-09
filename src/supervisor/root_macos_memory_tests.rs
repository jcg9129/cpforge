//! Hosted-Darwin mechanism coverage. All process work has a real-time watchdog.
use super::*;
use crate::report::{self as r, RunClass, RunInput};
use crate::supervisor::root::unix;
use crate::supervisor::sys::macos::memory;
use crate::supervisor::{self as s, session as c};
use std::future::Future;
use std::sync::Arc;
use std::time::Instant;

const MIB: u64 = 1 << 20;

fn run_test<F: Future<Output = ()>>(body: impl FnOnce() -> F + Send + 'static) {
    let (send, receive) = std::sync::mpsc::channel();
    let worker = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _lock = unix::tests::TEST_LOCK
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
            eprintln!("Darwin memory test real-time watchdog expired");
            std::process::abort();
        }
    }
}
async fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "Darwin memory condition timed out: {:?}",
            s::debug_counters()
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}
fn program(steps: &[&str], limit: Option<u64>) -> s::ProgramSpec {
    s::ProgramSpec {
        program: cpf_fixture::harness::fixture_path(),
        args: steps.iter().map(Into::into).collect(),
        cwd: std::env::current_dir().unwrap(),
        env: Vec::new(),
        stdin: s::StdinSpec::Null,
        stdout: s::OutputSpec::Null,
        stderr: s::OutputSpec::Null,
        measure: vec![s::MetricKind::PeakMemory, s::MetricKind::PeakRss],
        limits: limit
            .map(|bytes| s::LocalLimit::SampledMemory { bytes })
            .into_iter()
            .collect(),
    }
}
fn spawn(spec: s::ProgramSpec, opts: &s::SpawnOptions) -> Box<Root> {
    Box::new(unix::spawn(spec, s::admit().unwrap(), opts).unwrap())
}
fn controls() -> s::RunControls {
    s::RunControls {
        wall_deadline: Duration::from_secs(10),
        cancel: s::CancelToken::new(),
        events: None,
    }
}
fn peak(outcome: &s::RootOutcome) -> &s::Measurement {
    outcome
        .measurements
        .iter()
        .find(|m| m.kind == s::MetricKind::PeakMemory)
        .unwrap()
}
fn class(outcome: &s::RootOutcome) -> RunClass {
    r::classify_run(&RunInput::from_root(
        outcome,
        false,
        [s::Exceed::Discard; 2],
    ))
}
fn clean(outcome: &s::RootOutcome) {
    assert!(outcome.errors.is_empty(), "{outcome:?}");
    assert_eq!(outcome.termination.cleanup, s::Cleanup::Confirmed);
}

#[test]
fn zombie_lifetime_read_is_validated_before_any_consuming_wait() {
    run_test(move || async move {
        let mut peaks = Vec::new();
        for mib in [0, 64] {
            let step = format!("touch-mem:{mib}");
            let mut spec = program(&[&step, "exit:0"], None);
            spec.measure.clear(); // This test performs the read itself, before wait4.
            let root = spawn(spec, &s::SpawnOptions::default());
            let pid = root.pid() as i32;
            until(|| macos::observe(pid).unwrap()).await; // waitid WNOWAIT
            let bytes = memory::lifetime_footprint(pid);
            // Always reap, including on a kernel where the read is unavailable.
            let outcome = unix::wait(root, controls()).await;
            clean(&outcome);
            assert_eq!(outcome.status, s::Termination::Exited { code: 0 });
            peaks.push(bytes.expect("macOS 13+ zombie V4 footprint unavailable; sampled fallback is required on this runner"));
        }
        assert!(peaks[1] >= 64 * MIB, "{peaks:?}");
        assert!(
            peaks[1] <= peaks[0] + 128 * MIB,
            "same-test baseline bound: {peaks:?}"
        );
    });
}

#[test]
fn steady_group_growth_exceeds_limit_while_each_process_is_below_it() {
    run_test(move || async move {
        let steps = "spawn:3:touch-mem:8,sleep:40,touch-mem:8,sleep:40,touch-mem:8,sleep:40,touch-mem:8,sleep:40,touch-mem:8,hold";
        let mut spec = program(&[steps, "hold"], Some(96 * MIB));
        spec.measure.clear(); // SampledMemory must insert PeakMemory itself.
        let root = spawn(spec, &s::SpawnOptions::default());
        let outcome = unix::wait(root, controls()).await;
        clean(&outcome);
        assert!(
            matches!(outcome.stop_trigger, Some(s::StopTrigger::MemorySampleLimit { bytes }) if bytes > 96 * MIB)
        );
        assert_eq!(class(&outcome), RunClass::MemoryLimit);
        let metric = peak(&outcome);
        assert_eq!(metric.scope, s::Scope::Root);
        assert!(metric.value.unwrap() < 96 * MIB);
        assert!(metric.sampling.unwrap().samples > 1);
        assert_eq!(outcome.limits[0].mechanism, "sampled_phys_footprint");
        assert_eq!(outcome.limits[0].installed, Some(96 * MIB));
    });
}

#[test]
fn failed_final_read_uses_sampled_root_max_and_keeps_counters() {
    run_test(move || async move {
        let mut root = spawn(
            program(&["touch-mem:24", "hold"], None),
            &s::SpawnOptions::default(),
        );
        until(|| {
            root.captures
                .as_ref()
                .unwrap()
                .memory
                .as_ref()
                .unwrap()
                .snapshot()
                .2
                .is_some_and(|bytes| bytes >= 24 * MIB)
        })
        .await;
        root.captures
            .as_mut()
            .unwrap()
            .memory
            .as_mut()
            .unwrap()
            .fail_final_read();
        root.lease.as_ref().unwrap().kill().unwrap();
        let outcome = unix::wait(root, controls()).await;
        clean(&outcome);
        assert_eq!(peak(&outcome).completeness, s::Completeness::Partial);
        assert_eq!(peak(&outcome).method, "sampled_phys_footprint");
        assert_eq!(peak(&outcome).reason.as_deref(), Some("sampled"));
        assert!(peak(&outcome).value.unwrap() >= 24 * MIB);
        let sampling = peak(&outcome).sampling.unwrap();
        assert_eq!(sampling.interval_us, 10_000);
        assert!(sampling.samples > 0 && sampling.incomplete_samples <= sampling.samples);
    });
}

#[test]
fn sampler_credit_is_reserved_before_creation_and_returned_on_creation_failure() {
    run_test(move || async move {
        let bounds = s::global_bounds().unwrap();
        let available = 32 - s::debug_counters().credits_in_use;
        let held = bounds.thread_credits.try_reserve(available).unwrap();
        let baseline = s::debug_counters();
        assert!(matches!(
            unix::spawn(
                program(&["hold"], None),
                s::admit().unwrap(),
                &s::SpawnOptions::default()
            ),
            Err(s::NotStarted::Worker)
        ));
        assert_eq!(s::debug_counters(), baseline);
        drop(held);
        for _ in 0..8 {
            let mut spec = program(&["hold"], None);
            spec.program = spec.cwd.join("missing-memory-fixture");
            assert!(matches!(
                unix::spawn(spec, s::admit().unwrap(), &s::SpawnOptions::default()),
                Err(s::NotStarted::CreateFailed { .. })
            ));
            until(|| {
                s::debug_counters().slots_in_use == 0 && s::debug_counters().credits_in_use == 1
            })
            .await;
        }
    });
}

#[test]
fn stalled_sampler_transfers_without_blocking_deadlines_or_mutating_logical_record() {
    run_test(move || async move {
        let root = spawn(program(&["hold"], None), &s::SpawnOptions::default());
        let gate = Arc::new(s::SinkGate::default());
        root.captures
            .as_ref()
            .unwrap()
            .memory
            .as_ref()
            .unwrap()
            .hold_samples(gate.clone());
        until(|| gate.entered()).await;
        let ticket = root.ticket();
        let mut limits = controls();
        limits.wall_deadline = Duration::ZERO;
        let start = Instant::now();
        let outcome = unix::wait(root, limits).await;
        assert!(start.elapsed() < Duration::from_secs(4));
        assert!(outcome.errors.contains(&s::SupervisorError::ReapTimeout));
        assert_eq!(outcome.stop_trigger, Some(s::StopTrigger::WallDeadline));
        let frozen = peak(&outcome).clone();
        assert!(s::debug_counters().slots_in_use > 0);
        assert!(s::debug_counters().credits_in_use > 1);
        gate.release();
        let physical = tokio::time::timeout(Duration::from_secs(10), ticket.outcome())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            physical.status,
            s::Termination::Signalled { signal: 9, .. }
        ));
        until(|| s::debug_counters().slots_in_use == 0 && s::debug_counters().credits_in_use == 1)
            .await;
        assert_eq!(peak(&outcome), &frozen);
    });
}

#[test]
fn simultaneous_real_sample_wall_output_and_cancel_are_order_independent() {
    run_test(move || async move {
        for timer_first in [false, true] {
            for winner in [
                s::StopTrigger::WallDeadline,
                s::StopTrigger::Cancelled,
                s::StopTrigger::OutputBudget(s::Stream::Stdout),
            ] {
                let mut spec = program(
                    &["touch-mem:48", "write:stdout:1024", "hold"],
                    Some(32 * MIB),
                );
                spec.stdout = s::OutputSpec::Capture(s::StreamPolicy {
                    sink: s::Sink::Memory,
                    budget: 1,
                    on_exceed: s::Exceed::Kill,
                    events: false,
                });
                let root = spawn(
                    spec,
                    &s::SpawnOptions {
                        timer_first,
                        ..s::SpawnOptions::default()
                    },
                );
                // Readers normally activate in wait; hold supervision here so
                // both real readiness signals can accumulate before arbitration.
                root.captures.as_ref().unwrap().set_events(None);
                until(|| {
                    root.session_memory_sample().is_some()
                        && root
                            .captures
                            .as_ref()
                            .unwrap()
                            .budget_receiver()
                            .borrow()
                            .is_some()
                })
                .await;
                let mut controls = controls();
                if winner == s::StopTrigger::WallDeadline {
                    controls.wall_deadline = Duration::ZERO;
                }
                if winner == s::StopTrigger::Cancelled {
                    controls.cancel.cancel();
                }
                let outcome = unix::wait(root, controls).await;
                clean(&outcome);
                assert_eq!(outcome.stop_trigger, Some(winner));
                assert_ne!(class(&outcome), RunClass::MemoryLimit);
            }
        }
    });
}

#[test]
fn first_committed_real_memory_stop_survives_wall_reconciliation_and_inverse() {
    run_test(move || async move {
        for committed_first in [
            None,
            Some(s::StopTrigger::WallDeadline),
            Some(s::StopTrigger::OutputBudget(s::Stream::Stdout)),
            Some(s::StopTrigger::Cancelled),
        ] {
            let mut root = spawn(
                program(&["touch-mem:48", "hold"], Some(32 * MIB)),
                &s::SpawnOptions::default(),
            );
            until(|| root.session_memory_sample().is_some()).await;
            let sampled = s::StopTrigger::MemorySampleLimit {
                bytes: root.session_memory_sample().unwrap(),
            };
            let committed = committed_first.unwrap_or(sampled);
            root.session_stop(Some(committed), 0).unwrap();
            root.outcome().timing.create_end = Instant::now() - Duration::from_secs(2);
            let mut controls = controls();
            controls.wall_deadline = Duration::from_millis(1);
            let outcome = unix::wait(root, controls).await;
            clean(&outcome);
            assert_eq!(outcome.stop_trigger, Some(committed));
            assert!(
                outcome
                    .violations
                    .iter()
                    .any(|v| matches!(v, s::Violation::WallDeadline { .. }))
            );
            let expected = match committed_first {
                None => "memory_limit",
                Some(s::StopTrigger::WallDeadline) => "wall_deadline",
                Some(s::StopTrigger::OutputBudget(_)) => "output_budget",
                Some(s::StopTrigger::Cancelled) => "cancelled",
                Some(s::StopTrigger::MemorySampleLimit { .. }) => unreachable!(),
            };
            assert_eq!(class(&outcome).wire_token(), expected);
        }
    });
}

#[test]
fn real_pending_sample_is_discarded_when_exit_is_ready() {
    run_test(move || async move {
        for timer_first in [false, true] {
            let root = spawn(
                program(&["touch-mem:48", "sleep:100", "exit:0"], Some(32 * MIB)),
                &s::SpawnOptions {
                    timer_first,
                    ..s::SpawnOptions::default()
                },
            );
            until(|| root.session_memory_sample().is_some()).await;
            until(|| macos::observe(root.pid() as i32).unwrap()).await;
            let outcome = unix::wait(root, controls()).await;
            clean(&outcome);
            assert_eq!(outcome.stop_trigger, None);
            assert_eq!(outcome.status, s::Termination::Exited { code: 0 });
            assert_eq!(class(&outcome), RunClass::ExitedZero);
        }
    });
}

#[test]
fn interactive_solution_and_interactor_memory_stops_are_coordinator_facts_per_run() {
    run_test(move || async move {
        // Repeated runs exercise the same ownership path used by stress iterations.
        for _ in 0..3 {
            for role in [c::Role::S, c::Role::I] {
                let growing = program(&["sleep:50", "touch-mem:48", "hold"], Some(32 * MIB));
                let peer = program(&["hold"], None);
                let (solution, interactor) = if role == c::Role::S {
                    (growing, peer)
                } else {
                    (peer, growing)
                };
                let mut spec = c::SessionSpec::new(solution, interactor, Duration::from_secs(10));
                spec.creator = Some(Arc::new(s::Creator::start().unwrap()));
                let outcome = Box::new(c::run_session(spec).await);
                let events = outcome.record.events();
                let stop = events.iter().position(|e| matches!(e.fact, c::Fact::StopRequested { role: r, cause: c::StopCause::OwnLimit(c::OwnLimit::Memory) } if r == role)).expect("memory stop fact");
                let exit = events.iter().position(|e| matches!(e.fact, c::Fact::RootExited { role: r, provenance: c::Provenance::Stopped(_), memory_limit: false, .. } if r == role)).unwrap();
                assert!(stop < exit);
                assert!(events.iter().any(|e| matches!(
                    e.fact,
                    c::Fact::StopRequested {
                        cause: c::StopCause::Teardown(c::Teardown::PeerDecided),
                        ..
                    }
                )));
                for run in [&outcome.solution, &outcome.interactor] {
                    let c::RunRecord::Started(root) = run else {
                        panic!("{run:?}");
                    };
                    clean(root);
                    assert!(peak(root).sampling.unwrap().samples > 0);
                }
                until(|| {
                    s::debug_counters().slots_in_use == 0 && s::debug_counters().credits_in_use == 1
                })
                .await;
            }
        }
    });
}

#[test]
fn lifetime_root_peak_is_final_even_when_group_verification_is_unavailable() {
    run_test(move || async move {
        let mut root = spawn(
            program(&["touch-mem:16", "exit:0"], None),
            &s::SpawnOptions::default(),
        );
        until(|| macos::observe(root.pid() as i32).unwrap()).await;
        root.scan.as_mut().unwrap().inject_list_error(libc::EACCES);
        let outcome = unix::wait(root, controls()).await;
        assert_eq!(
            outcome.termination.cleanup,
            s::Cleanup::Unverified {
                reason: s::UnverifiedReason::Io
            }
        );
        assert!(outcome.errors.is_empty());
        assert_eq!(peak(&outcome).scope, s::Scope::Root);
        assert_eq!(peak(&outcome).completeness, s::Completeness::Final);
        assert_eq!(peak(&outcome).method, "rusage_lifetime_max_phys_footprint");
        assert!(peak(&outcome).value.unwrap() >= 16 * MIB);
        assert!(peak(&outcome).sampling.is_some());
    });
}
