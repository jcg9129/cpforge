//! One managed playback root, using the session root lifecycle and writer.
use super::*;
use crate::storage::{
    budget::{JobBudget, Reservation},
    job::JobOwner,
};
use crate::supervisor::{
    self as s,
    session::{self as c, transcript},
    sys,
};
use std::io;
use std::path::PathBuf;
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::Instant;
use tokio::net::unix::pipe::Sender;

#[derive(Debug)]
pub struct PlaybackSpec {
    pub creator: Arc<s::Creator>,
    pub program: s::ProgramSpec,
    pub resources: c::SessionResources,
    pub owner: JobOwner,
    pub budget: Arc<JobBudget>,
    pub source: Arc<VerifiedTranscript>,
    pub eager: bool,
    pub transcript: PathBuf,
    pub wall_deadline: Duration,
    pub cancel: s::CancelToken,
    pub events: Option<s::EventSender>,
    pub spawn_options: s::SpawnOptions,
    pub transcript_test: c::TranscriptTestOptions,
}

#[derive(Debug)]
pub struct PlaybackOutcome {
    pub execution: c::RunRecord,
    pub diagnostic: Option<Diagnostic>,
    pub s_bytes: u64,
    pub i_bytes: u64,
    pub transcript: c::TranscriptOutcome,
    /// Failed feed/observation is infrastructure, never a byte verdict.
    pub transport_error: Option<c::BoundedText>,
}

#[derive(Debug)]
struct Retention {
    reservation: Reservation,
    retained: Arc<AtomicU64>,
    _owner: JobOwner,
}
impl Drop for Retention {
    fn drop(&mut self) {
        self.reservation
            .commit(self.retained.load(Ordering::Acquire))
            .expect("format-2 transcript fits its reservation");
    }
}

struct Transport {
    playback: Playback,
    destination: Option<Arc<Sender>>,
    directions: [transcript::Direction; 2],
    output: usize,
    loaded: Option<usize>,
    last_progress: Instant,
    error: Option<c::BoundedText>,
}
impl Transport {
    fn close(&mut self, reason: &str) {
        if self.destination.is_none() {
            return;
        }
        self.directions[1 - self.output].observed(&[]);
        let destination = self.destination.take();
        self.directions[1 - self.output].close(reason, || drop(destination));
        self.playback.close();
    }
    fn feed(&mut self) {
        let Some(destination) = self.destination.as_ref() else {
            return;
        };
        let Feed::Bytes(bytes) = self.playback.feed() else {
            return;
        };
        if self.loaded != Some(self.playback.prefix) {
            self.directions[1 - self.output].observed(bytes);
            self.loaded = Some(self.playback.prefix);
        }
        let result = self.directions[1 - self.output].write(|| destination.try_write(bytes));
        match result {
            Ok(bytes) if bytes > 0 => {
                self.playback
                    .advance(bytes)
                    .expect("actual eligible prefix write");
                self.last_progress = Instant::now();
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => self.close("broken_pipe"),
            result => {
                let error = result
                    .err()
                    .unwrap_or_else(|| io::ErrorKind::WriteZero.into());
                self.error = Some(c::BoundedText::new(&error.to_string()));
                self.close("teardown");
            }
        }
    }
}

/// Reservation refusal precedes admission. The reservation and lease follow
/// both the physical root and the disk writer, including transferred cleanup.
/// Judging and report decisions belong to the engine after reliable execution.
pub async fn run_playback(spec: Box<PlaybackSpec>) -> Box<PlaybackOutcome> {
    let PlaybackSpec {
        creator,
        mut program,
        mut resources,
        owner,
        budget,
        source,
        eager,
        transcript: directory,
        wall_deadline,
        cancel,
        events,
        spawn_options,
        transcript_test,
    } = *spec;
    if cancel.is_cancelled() {
        return failed(c::StartFailure::from_reason(
            &s::NotStarted::CancelledBeforeStart,
        ));
    }
    let reservation = match budget.reserve(TRANSCRIPT_RESERVATION) {
        Ok(reservation) => reservation,
        Err(_) => {
            return failed(c::StartFailure {
                kind: c::StartFailureKind::RetentionBudget,
                code: 0,
                text: c::BoundedText::new("playback transcript reservation refused"),
            });
        }
    };
    let retained = Arc::new(AtomicU64::new(0));
    let retention = Arc::new(Retention {
        reservation,
        retained: retained.clone(),
        _owner: owner.clone(),
    });
    let held = std::mem::replace(&mut resources.held, Box::new(()));
    resources.held = Box::new((held, retention.clone()));
    let mut admission = match s::admit() {
        Ok(admission) => admission,
        Err(reason) => return failed(c::StartFailure::from_reason(&reason)),
    };
    resources.bind(&mut admission);
    #[cfg(target_os = "linux")]
    let spawn_options = {
        let mut options = spawn_options;
        options.cgroup_owner = Some(owner);
        options
    };
    #[cfg(target_os = "macos")]
    let _ = owner;
    let worker_retention = retention.clone();
    let runtime = tokio::runtime::Handle::current();
    let wiring = creator
        .prepare(&cancel, move || {
            // Like session preparation, pipe registration on the creation
            // thread needs the caller's I/O reactor.
            let _enter = runtime.enter();
            let mut files = sys::TranscriptFiles::create(&directory)?;
            files.hold_resources(worker_retention, retained);
            let (input, destination) = sys::input_pipe()?;
            Ok::<_, io::Error>((files, input, destination))
        })
        .await;
    let (files, input, destination) = match wiring {
        Ok(Ok(wiring)) => wiring,
        Ok(Err(error)) => {
            return failed(c::StartFailure::from_reason(&s::NotStarted::Setup(error)));
        }
        Err(reason) => return failed(c::StartFailure::from_reason(&reason)),
    };
    let side = source.side();
    let output_side = side.output();
    let root_role = if side == Side::Solution {
        c::Role::S
    } else {
        c::Role::I
    };
    let idle = source.idle();
    let origin = Instant::now();
    let (writer, directions) = transcript::Writer::start(
        files,
        origin,
        Some(idle),
        if side == Side::Solution {
            c::TranscriptMode::Playback
        } else {
            c::TranscriptMode::PlaybackInteractor
        },
        &transcript_test,
    );
    let [solution, input_direction] = directions;
    let transport = Arc::new(Mutex::new(Transport {
        playback: Playback::new(source, eager),
        destination: Some(Arc::new(destination)),
        directions: [
            solution.expect("solution observations"),
            input_direction.expect("feed observations"),
        ],
        output: output_side,
        loaded: None,
        last_progress: origin,
        error: None,
    }));
    let changed = Arc::new(tokio::sync::Notify::new());
    let observed = transport.clone();
    let notify = changed.clone();
    let output = s::EventSender::forwarding(move |stream, bytes| {
        if let Some(events) = &events {
            events.offer(stream, bytes);
        }
    })
    .observing(move |stream, bytes| {
        if stream != s::Stream::Stdout {
            return;
        }
        let mut state = observed.lock().unwrap();
        state.directions[output_side].observed(bytes);
        if !bytes.is_empty() {
            state.playback.observe(bytes);
            state.last_progress = Instant::now();
        }
        notify.notify_one();
    });
    program.stdin = s::StdinSpec::Pipe(input);
    let mut caps = [0; 2];
    for (index, output) in [&mut program.stdout, &mut program.stderr]
        .into_iter()
        .enumerate()
    {
        let s::OutputSpec::Capture(policy) = output else {
            transport.lock().unwrap().close("teardown");
            let transcript = writer.finish(Instant::now() + c::TRANSCRIPT_FINALIZE).await;
            return Box::new(PlaybackOutcome {
                execution: c::RunRecord::NotStarted(c::StartFailure::from_reason(
                    &s::NotStarted::Unsupported,
                )),
                diagnostic: None,
                s_bytes: 0,
                i_bytes: 0,
                transcript,
                transport_error: None,
            });
        };
        caps[index] = policy.budget;
        policy.events = true;
    }
    let created = s::create_root(&creator, program, admission, &spawn_options, &cancel).await;
    let mut root = match created {
        Ok(root) => root.inner,
        Err(error) => {
            transport.lock().unwrap().close("teardown");
            let transcript = writer.finish(Instant::now() + c::TRANSCRIPT_FINALIZE).await;
            return Box::new(PlaybackOutcome {
                execution: match error {
                    s::CreationError::NotStarted(reason) => {
                        c::RunRecord::NotStarted(c::StartFailure::from_reason(&reason))
                    }
                    s::CreationError::Transferred => c::RunRecord::Transferred,
                },
                diagnostic: None,
                s_bytes: 0,
                i_bytes: 0,
                transcript,
                transport_error: None,
            });
        }
    };
    // Install the reliable observer before activating capture readers, including
    // on a multithreaded runtime where a reader can run immediately.
    let start = root.playback_start(output);
    transport.lock().unwrap().last_progress = start;
    let deadline = start + wall_deadline;
    loop {
        match root.session_observe(wall_deadline).await {
            Ok(Some(status)) => {
                writer.root_exit(root_role, status);
                break;
            }
            Ok(None) => {}
            Err(error) => {
                transport.lock().unwrap().error = Some(c::BoundedText::new(&error.to_string()));
                let _ = root.session_stop(None, 0);
                break;
            }
        }
        let trigger = if cancel.is_cancelled() {
            Some(s::StopTrigger::Cancelled)
        } else if let Some(bytes) = root.session_memory_sample() {
            Some(s::StopTrigger::MemorySampleLimit { bytes })
        } else if Instant::now() >= deadline {
            Some(s::StopTrigger::WallDeadline)
        } else {
            root.session_output_budget()
                .map(s::StopTrigger::OutputBudget)
        };
        if let Some(trigger) = trigger {
            let offset = match trigger {
                s::StopTrigger::OutputBudget(s::Stream::Stdout) => caps[0].saturating_add(1),
                s::StopTrigger::OutputBudget(s::Stream::Stderr) => caps[1].saturating_add(1),
                _ => 0,
            };
            let _ = root.session_stop(Some(trigger), offset);
            break;
        }
        let (destination, idle_deadline, transport_failed) = {
            let mut state = transport.lock().unwrap();
            if state.playback.feed() == Feed::Close {
                let reason = if state.playback.mismatch.is_some() {
                    "teardown"
                } else {
                    match state.playback.source.close_reason {
                        "boundary" => "eof",
                        reason => reason,
                    }
                };
                state.close(reason);
            }
            let idle_deadline = if side == Side::Interactor && state.playback.feed() != Feed::Wait {
                deadline
            } else {
                state.last_progress.checked_add(idle).unwrap_or(deadline)
            };
            if Instant::now() >= idle_deadline {
                state.playback.idle_stop();
                state.close("teardown");
            }
            let destination = matches!(state.playback.feed(), Feed::Bytes(_))
                .then(|| state.destination.clone())
                .flatten();
            (
                destination,
                idle_deadline,
                state.error.is_some() || state.playback.stalled,
            )
        };
        if transport_failed {
            let _ = root.session_stop(None, 0);
            break;
        }
        tokio::select! {
            _ = root.session_ready() => {},
            result = async { destination.as_ref().expect("eligible feed").writable().await }, if destination.is_some() => {
                // Readiness clones must be dropped before an actual close is
                // sequenced. No write is attempted after a mismatch commit.
                drop(destination);
                match result {
                    Ok(()) => transport.lock().unwrap().feed(),
                    Err(error) => {
                        let mut state = transport.lock().unwrap();
                        state.directions[1 - output_side].write_failed(&error);
                        if error.kind() != io::ErrorKind::BrokenPipe {
                            state.error = Some(c::BoundedText::new(&error.to_string()));
                        }
                        state.close(if error.kind() == io::ErrorKind::BrokenPipe {
                            "broken_pipe"
                        } else {
                            "teardown"
                        });
                    }
                }
            },
            _ = changed.notified() => {},
            _ = cancel.cancelled() => {},
            _ = tokio::time::sleep_until(idle_deadline.min(Instant::now() + Duration::from_millis(5)).into()) => {},
        }
    }
    transport.lock().unwrap().close("teardown");
    let mut execution =
        Box::new(s::root::unix::session_finish(root, wall_deadline, cancel.clone()).await);
    writer.root_exit(root_role, execution.status);
    transport.lock().unwrap().directions[output_side].close("teardown", || {});
    let transcript = writer.finish(Instant::now() + c::TRANSCRIPT_FINALIZE).await;
    let state = transport.lock().unwrap();
    let reliable = !cancel.is_cancelled()
        && execution.errors.is_empty()
        && state.error.is_none()
        && execution.status != s::Termination::Unknown
        && !matches!(execution.termination.cleanup, s::Cleanup::Incomplete { .. })
        && execution
            .stdout
            .as_ref()
            .is_some_and(|capture| capture.eof && !capture.has_infrastructure_loss())
        && execution
            .stderr
            .as_ref()
            .is_none_or(|capture| !capture.has_infrastructure_loss());
    let diagnostic = reliable.then(|| state.playback.finish(execution.status));
    let [s_bytes, i_bytes] = state.playback.counts();
    execution.transcript = Some(Box::new(transcript.clone()));
    Box::new(PlaybackOutcome {
        execution: c::RunRecord::Started(execution),
        diagnostic,
        s_bytes,
        i_bytes,
        transcript,
        transport_error: state.error.clone(),
    })
}

fn failed(failure: c::StartFailure) -> Box<PlaybackOutcome> {
    Box::new(PlaybackOutcome {
        execution: c::RunRecord::NotStarted(failure),
        diagnostic: None,
        s_bytes: 0,
        i_bytes: 0,
        transcript: c::TranscriptOutcome {
            status: c::TranscriptStatus::Unavailable,
            dropped_bytes: 0,
            excerpt: false,
            directions: std::array::from_fn(|_| c::TranscriptStatistics::default()),
        },
        transport_error: None,
    })
}
