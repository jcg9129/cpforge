use super::*;
use crate::supervisor::{Exceed, Sink, StreamPolicy};
use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;

fn runtime(body: impl std::future::Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(5), body)
                .await
                .expect("persistent transport test exceeded its bound");
        });
}

fn isolated(name: &str, body: impl FnOnce()) {
    // Concurrent spawns may inherit even CLOEXEC descriptors until exec. A
    // child briefly holding a read end masks EPIPE; a writer delays EOF.
    const CHILD: &str = "CPF_PERSISTENT_TRANSPORT_CHILD";
    if std::env::var_os(CHILD).as_deref() == Some(std::ffi::OsStr::new(name)) {
        body();
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--test-threads=1", "--nocapture"])
        .env(CHILD, name)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}

fn program() -> ProgramSpec {
    ProgramSpec {
        program: PathBuf::new(),
        args: Vec::new(),
        cwd: PathBuf::new(),
        env: Vec::new(),
        stdin: StdinSpec::Connected,
        stdout: OutputSpec::Connected,
        stderr: OutputSpec::Capture(StreamPolicy {
            sink: Sink::Memory,
            budget: 1024,
            on_exceed: Exceed::Discard,
            events: false,
        }),
        limits: Vec::new(),
        measure: Vec::new(),
    }
}

fn child_ends(mut program: ProgramSpec) -> (File, File) {
    let StdinSpec::Pipe(input) = std::mem::replace(&mut program.stdin, StdinSpec::Null) else {
        panic!("wired stdin");
    };
    let OutputSpec::Pipe(output) = std::mem::replace(&mut program.stdout, OutputSpec::Null) else {
        panic!("wired stdout");
    };
    (File::from(input), File::from(output.inner))
}

async fn forwarded(transport: &mut Transport, direction: usize, bytes: u64) {
    loop {
        let case = transport.active.as_ref().unwrap();
        let stats = if direction == 0 {
            &case.s_to_i.stats
        } else {
            &case.i_to_s.stats
        };
        if stats.bytes_forwarded >= bytes {
            return;
        }
        assert_eq!(transport.step().await.unwrap(), Step::Progress);
    }
}

async fn boundary(transport: &mut Transport) -> CaseOutcome {
    transport.interactor_exited().unwrap();
    transport.containment_gone(Cleanup::Confirmed).unwrap();
    while transport.step().await.unwrap() != Step::BoundaryComplete {}
    transport.finish_case().unwrap()
}

#[test]
fn three_cases_keep_solution_endpoints_and_reset_counters() {
    runtime(async {
        let mut solution = program();
        let mut transport = Transport::wire(&mut solution, 1024, 1024, 16).unwrap();
        let (mut s_input, mut s_output) = child_ends(solution);
        for value in *b"abc" {
            let mut interactor = program();
            let ends = InteractorEnds::wire(&mut interactor).unwrap();
            let (mut i_input, mut i_output) = child_ends(interactor);
            transport.start_case(ends, 1024, Instant::now()).unwrap();
            i_output.write_all(&[value]).unwrap();
            drop(i_output);
            forwarded(&mut transport, 1, 1).await;
            let mut input = [0];
            s_input.read_exact(&mut input).unwrap();
            assert_eq!(input, [value]);
            // Consuming I EOF must not close S's input, even before its exit.
            while !transport.active.as_ref().unwrap().i_to_s.done() {
                transport.step().await.unwrap();
            }
            s_output.write_all(&[value]).unwrap();
            forwarded(&mut transport, 0, 1).await;
            i_input.read_exact(&mut input).unwrap();
            assert_eq!(input, [value]);
            drop(i_input);
            let outcome = boundary(&mut transport).await;
            assert_eq!(outcome.unconsumed, 0);
            assert_eq!(outcome.s_to_i.bytes_read, 1);
            assert_eq!(outcome.i_to_s.bytes_read, 1);
        }
        assert_eq!(transport.solution_read, 3);
        transport.close_solution_input().unwrap();
        assert_eq!(s_input.read(&mut [0]).unwrap(), 0);
        drop(s_output);
    });
}

#[test]
#[cfg(debug_assertions)]
fn unread_forwarded_queued_and_boundary_bytes_are_counted_once() {
    runtime(async {
        let mut solution = program();
        let mut transport = Transport::wire(&mut solution, 1024, 1024, 16).unwrap();
        let (_s_input, mut s_output) = child_ends(solution);
        let mut interactor = program();
        let ends = InteractorEnds::wire(&mut interactor).unwrap();
        let (mut i_input, i_output) = child_ends(interactor);
        transport.start_case(ends, 1024, Instant::now()).unwrap();
        s_output.write_all(b"readUNREAD").unwrap();
        forwarded(&mut transport, 0, 10).await;
        i_input.read_exact(&mut [0; 4]).unwrap();
        // Pause delivery at a known prefix, leaving actual S reads in the
        // bounded queue when root exit is observed.
        transport.active.as_mut().unwrap().s_to_i.pause_after =
            Some((10, crate::supervisor::CancelToken::new()));
        s_output.write_all(b"queued").unwrap();
        while transport.active.as_ref().unwrap().s_to_i.stats.bytes_read < 16 {
            transport.step().await.unwrap();
        }
        drop(i_input);
        drop(i_output);
        transport.interactor_exited().unwrap();
        assert_eq!(
            transport
                .active
                .as_ref()
                .unwrap()
                .s_to_i
                .stats
                .bytes_queued_at_end,
            0
        );
        s_output.write_all(b"after").unwrap();
        transport.containment_gone(Cleanup::Confirmed).unwrap();
        while transport.step().await.unwrap() != Step::BoundaryComplete {}
        let outcome = transport.finish_case().unwrap();
        assert_eq!(outcome.unconsumed, 6 + 6 + 5);
        assert_eq!(outcome.s_to_i.bytes_forwarded, 10);
        assert_eq!(outcome.s_to_i.bytes_read, 21);
    });
}

#[test]
fn expired_window_leaves_already_readable_output_for_next_case() {
    runtime(async {
        let mut solution = program();
        let mut transport = Transport::wire(&mut solution, 1024, 1024, 16).unwrap();
        let (_s_input, mut s_output) = child_ends(solution);
        let mut interactor = program();
        let ends = InteractorEnds::wire(&mut interactor).unwrap();
        let (i_input, i_output) = child_ends(interactor);
        transport.start_case(ends, 1024, Instant::now()).unwrap();
        drop(i_input);
        drop(i_output);
        transport.interactor_exited().unwrap();
        transport.containment_gone(Cleanup::Confirmed).unwrap();
        // Drive I's EOF before installing an expired cutoff deterministically.
        while !transport.active.as_ref().unwrap().i_to_s.done() {
            transport.step().await.unwrap();
        }
        transport.active.as_mut().unwrap().phase = Phase::Draining {
            until: Instant::now(),
        };
        s_output.write_all(b"next").unwrap();
        assert_eq!(transport.step().await.unwrap(), Step::BoundaryComplete);
        assert_eq!(transport.finish_case().unwrap().unconsumed, 0);
        let mut interactor = program();
        let ends = InteractorEnds::wire(&mut interactor).unwrap();
        let (mut i_input, i_output) = child_ends(interactor);
        transport.start_case(ends, 1024, Instant::now()).unwrap();
        forwarded(&mut transport, 0, 4).await;
        let mut value = [0; 4];
        i_input.read_exact(&mut value).unwrap();
        assert_eq!(&value, b"next");
        drop(i_input);
        drop(i_output);
        assert_eq!(boundary(&mut transport).await.unconsumed, 0);
    });
}

#[test]
fn cleanup_and_flush_are_prerequisites_of_the_window() {
    runtime(async {
        let mut solution = program();
        let mut transport = Transport::wire(&mut solution, 1024, 1024, 16).unwrap();
        let (mut s_input, _s_output) = child_ends(solution);
        let mut interactor = program();
        let ends = InteractorEnds::wire(&mut interactor).unwrap();
        let (i_input, mut i_output) = child_ends(interactor);
        transport.start_case(ends, 1024, Instant::now()).unwrap();
        assert!(transport.containment_gone(Cleanup::Confirmed).is_err());
        assert!(transport.finish_case().is_err());
        assert!(transport.close_solution_input().is_err());
        transport.interactor_exited().unwrap();
        assert!(transport.interactor_exited().is_err());
        for cleanup in [
            Cleanup::Released,
            Cleanup::Incomplete { survivors: 1 },
            Cleanup::Unverified {
                reason: crate::supervisor::UnverifiedReason::Io,
            },
        ] {
            assert!(transport.containment_gone(cleanup).is_err());
            assert_eq!(transport.active.as_ref().unwrap().phase, Phase::Cleaning);
        }
        i_output.write_all(b"final").unwrap();
        forwarded(&mut transport, 1, 5).await;
        assert_eq!(transport.active.as_ref().unwrap().phase, Phase::Cleaning);
        drop(i_input);
        drop(i_output);
        transport.containment_gone(Cleanup::Confirmed).unwrap();
        while transport.step().await.unwrap() != Step::BoundaryComplete {}
        assert_eq!(transport.finish_case().unwrap().unconsumed, 0);
        let mut final_output = [0; 5];
        s_input.read_exact(&mut final_output).unwrap();
        assert_eq!(&final_output, b"final");
    });
}

#[test]
fn solution_cap_is_shared_and_discarding_does_not_hide_excess() {
    isolated(
        "supervisor::session::persistent::transport::tests::solution_cap_is_shared_and_discarding_does_not_hide_excess",
        || {
            runtime(async {
                let mut solution = program();
                let mut transport = Transport::wire(&mut solution, 3, 1024, 16).unwrap();
                let (_s_input, mut s_output) = child_ends(solution);
                for (index, bytes) in [b"ab".as_slice(), b"cd".as_slice()].into_iter().enumerate() {
                    let mut interactor = program();
                    let ends = InteractorEnds::wire(&mut interactor).unwrap();
                    let (i_input, i_output) = child_ends(interactor);
                    transport.start_case(ends, 1024, Instant::now()).unwrap();
                    drop(i_input);
                    drop(i_output);
                    transport.interactor_exited().unwrap();
                    let mut remaining = bytes;
                    while !remaining.is_empty() {
                        match s_output.write(remaining) {
                            Ok(0) => panic!("solution feeder made no progress"),
                            Ok(written) => remaining = &remaining[written..],
                            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                                continue;
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                                // The feeder shares the runtime with the pipe reader.
                                // Drive it to free capacity before retrying the write.
                                transport.step().await.unwrap();
                            }
                            Err(error) => panic!("solution feeder: {error}"),
                        }
                    }
                    while transport.active.as_ref().unwrap().s_to_i.stats.bytes_read < 2 {
                        transport.step().await.unwrap();
                    }
                    assert_eq!(transport.exceeded(), [index == 1, false]);
                    transport.containment_gone(Cleanup::Confirmed).unwrap();
                    while transport.step().await.unwrap() != Step::BoundaryComplete {}
                    let outcome = transport.finish_case().unwrap();
                    assert_eq!(outcome.unconsumed, 2);
                    assert_eq!(outcome.s_to_i.discarded_over_cap, u64::from(index == 1));
                }
                let mut interactor = program();
                let ends = InteractorEnds::wire(&mut interactor).unwrap();
                assert!(transport.start_case(ends, 1024, Instant::now()).is_err());
            })
        },
    );
}

#[test]
fn solution_stdout_eof_before_boundary_does_not_lose_unread_pipe_evidence() {
    runtime(async {
        let mut solution = program();
        let mut transport = Transport::wire(&mut solution, 1024, 1024, 16).unwrap();
        let (_s_input, mut s_output) = child_ends(solution);
        let mut interactor = program();
        let ends = InteractorEnds::wire(&mut interactor).unwrap();
        let (i_input, i_output) = child_ends(interactor);
        transport.start_case(ends, 1024, Instant::now()).unwrap();
        s_output.write_all(b"unread").unwrap();
        drop(s_output);
        forwarded(&mut transport, 0, 6).await;
        while !transport.active.as_ref().unwrap().s_to_i.done() {
            transport.step().await.unwrap();
        }
        drop(i_input);
        drop(i_output);
        let outcome = boundary(&mut transport).await;
        assert_eq!(outcome.unconsumed, 6);
        assert!(outcome.s_to_i.source_eof);
        assert!(transport.output.is_none());
        transport.close_solution_input().unwrap();
    });
}

#[test]
fn broken_solution_input_cannot_complete_the_interactor_flush() {
    isolated(
        "supervisor::session::persistent::transport::tests::broken_solution_input_cannot_complete_the_interactor_flush",
        || {
            runtime(async {
                for during_cleanup in [false, true] {
                    let mut solution = program();
                    let mut transport = Transport::wire(&mut solution, 1024, 1024, 16).unwrap();
                    let (s_input, _s_output) = child_ends(solution);
                    let mut interactor = program();
                    let ends = InteractorEnds::wire(&mut interactor).unwrap();
                    let (i_input, mut i_output) = child_ends(interactor);
                    transport.start_case(ends, 1024, Instant::now()).unwrap();
                    // This is S's sole stdin read end. With no concurrent forks in this
                    // isolated process, the next nonempty relay write must get EPIPE.
                    drop(s_input);
                    i_output.write_all(b"final").unwrap();
                    drop(i_output);
                    drop(i_input);
                    transport.interactor_exited().unwrap();
                    if during_cleanup {
                        while !transport.active.as_ref().unwrap().i_to_s.done() {
                            assert_eq!(transport.step().await.unwrap(), Step::Progress);
                        }
                        assert!(!transport.draining());
                        assert!(transport.finish_case().is_err());
                    }
                    transport.containment_gone(Cleanup::Confirmed).unwrap();
                    let error = loop {
                        match transport.step().await {
                            Ok(Step::Progress) => {}
                            Ok(Step::BoundaryComplete) => {
                                panic!("broken S stdin completed I's flush")
                            }
                            Err(error) => break error,
                        }
                    };
                    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
                    let relay = &transport.active.as_ref().unwrap().i_to_s;
                    assert_eq!(relay.stats.final_state, RelayState::SinkGone);
                    assert_eq!(relay.stats.bytes_forwarded, 0);
                    assert_eq!(relay.stats.bytes_queued_at_end, 5);
                    assert!(!transport.draining());
                    // Observing the error cannot consume it and allow a later boundary.
                    assert_eq!(
                        transport.step().await.unwrap_err().kind(),
                        io::ErrorKind::BrokenPipe
                    );
                    // EPIPE is peer evidence; the driver reconciles S's actual exit before
                    // deriving its verdict, rather than inventing a transport I/O failure.
                    assert_eq!(transport.error(), None);
                    assert!(transport.finish_case().is_err());
                }
            })
        },
    );
}

#[test]
fn cancelling_a_step_does_not_close_persistent_endpoints() {
    runtime(async {
        let mut solution = program();
        let mut transport = Transport::wire(&mut solution, 1024, 1024, 16).unwrap();
        let (_s_input, mut s_output) = child_ends(solution);
        let mut interactor = program();
        let ends = InteractorEnds::wire(&mut interactor).unwrap();
        let (mut i_input, i_output) = child_ends(interactor);
        transport.start_case(ends, 1024, Instant::now()).unwrap();
        {
            let step = transport.step();
            tokio::pin!(step);
            assert!(
                std::future::poll_fn(|cx| {
                    std::task::Poll::Ready(
                        std::future::Future::poll(step.as_mut(), cx).is_pending(),
                    )
                })
                .await
            );
        }
        s_output.write_all(b"live").unwrap();
        forwarded(&mut transport, 0, 4).await;
        let mut value = [0; 4];
        i_input.read_exact(&mut value).unwrap();
        assert_eq!(&value, b"live");
        drop(i_output);
        drop(i_input);
        assert_eq!(boundary(&mut transport).await.unconsumed, 0);
    });
}
