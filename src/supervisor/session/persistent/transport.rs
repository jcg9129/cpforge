//! Case-boundary transport. This owns endpoints, never process identities.
//!
//! The process coordinator calls `interactor_exited` before doing any more
//! relay work, and `containment_gone` only after confirmed cleanup of I. While
//! cleanup runs it must continue polling `step`: S keeps running, its writes
//! become unconsumed, and I's final output can still reach S. An external
//! allowance bounds cleanup and flushing. The 50 ms timer starts only once
//! containment is gone and I's output has reached S.
use super::super::{RelayState, RelayStatistics, relay::Relay};
use crate::supervisor::{
    Cleanup, OutputSpec, ParentReader, ProgramSpec, StdinSpec, stdout_pipe, sys,
};
use std::io;
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use tokio::net::unix::pipe::Sender;

pub(super) const BOUNDARY_WINDOW: Duration = Duration::from_millis(50);

/// Prepared on the job's creation thread, before creating I.
pub(super) struct InteractorEnds {
    output: ParentReader,
    input: Sender,
    unread: sys::InputEnd,
}
impl InteractorEnds {
    pub(super) fn wire(program: &mut ProgramSpec) -> io::Result<Self> {
        let output = stdout_pipe()?;
        let (input, unread, destination) = sys::retained_input_pipe()?;
        program.stdin = StdinSpec::Pipe(input);
        program.stdout = OutputSpec::Pipe(output.child);
        Ok(Self {
            output: output.parent,
            input: destination,
            unread,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Running,
    Cleaning,
    Flushing,
    Draining { until: Instant },
    Complete,
}

struct Case {
    s_to_i: Relay,
    i_to_s: Relay,
    unread: sys::InputEnd,
    boundary_writer: Option<Sender>,
    phase: Phase,
}

pub(super) struct CaseOutcome {
    pub(super) s_to_i: RelayStatistics,
    pub(super) i_to_s: RelayStatistics,
    pub(super) unconsumed: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Progress,
    BoundaryComplete,
}

/// Exactly one live case, with bounded relay queues and no background tasks.
/// Dropping the owner closes all endpoints; process teardown remains with E.
pub(super) struct Transport {
    output: Option<ParentReader>,
    output_eof: bool,
    input: Option<Sender>,
    active: Option<Case>,
    solution_cap: u64,
    solution_read: u64,
    queue_bytes: usize,
    queue_records: usize,
}

impl Transport {
    /// Also prepared on the creation thread. S is wired once for the session.
    pub(super) fn wire(
        solution: &mut ProgramSpec,
        solution_cap: u64,
        queue_bytes: usize,
        queue_records: usize,
    ) -> io::Result<Self> {
        if queue_bytes == 0
            || queue_bytes > 256 * 1024
            || queue_records == 0
            || queue_records > 4096
            || solution_cap > super::DIALOGUE_CAP
        {
            return Err(invalid("invalid persistent relay limits"));
        }
        let output = stdout_pipe()?;
        let (input, destination) = sys::input_pipe()?;
        solution.stdin = StdinSpec::Pipe(input);
        solution.stdout = OutputSpec::Pipe(output.child);
        Ok(Self {
            output: Some(output.parent),
            output_eof: false,
            input: Some(destination),
            active: None,
            solution_cap,
            solution_read: 0,
            queue_bytes,
            queue_records,
        })
    }

    pub(super) fn start_case(
        &mut self,
        ends: InteractorEnds,
        interactor_cap: u64,
        origin: Instant,
    ) -> io::Result<()> {
        if self.active.is_some() {
            return Err(invalid("previous persistent case is still active"));
        }
        if interactor_cap > super::DIALOGUE_CAP {
            return Err(invalid("invalid persistent interactor output cap"));
        }
        if (self.output.is_none() && !self.output_eof) || self.input.is_none() {
            return Err(invalid("persistent solution stream is closed"));
        }
        if self.solution_read > self.solution_cap {
            return Err(invalid("persistent solution output cap exceeded"));
        }
        let mut s_to_i = match self.output.take() {
            Some(output) => Relay::new(
                output,
                ends.input,
                self.solution_cap - self.solution_read,
                self.queue_bytes,
                self.queue_records,
            ),
            None => Relay::at_eof(
                ends.input,
                self.solution_cap - self.solution_read,
                self.queue_bytes,
                self.queue_records,
            ),
        };
        let mut i_to_s = Relay::new(
            ends.output,
            self.input.take().expect("checked solution stdin"),
            interactor_cap,
            self.queue_bytes,
            self.queue_records,
        );
        // A new Relay gives each case independent offsets and S counters.
        s_to_i.origin = origin;
        i_to_s.origin = origin;
        i_to_s.keep_destination_at_eof();
        self.active = Some(Case {
            s_to_i,
            i_to_s,
            unread: ends.unread,
            boundary_writer: None,
            phase: Phase::Running,
        });
        Ok(())
    }

    pub(super) fn record(&mut self, directions: [Option<super::super::transcript::Direction>; 2]) {
        let case = self.active.as_mut().expect("active transcript case");
        let [s, i] = directions;
        case.s_to_i.transcript = s;
        case.i_to_s.transcript = i;
        if case.s_to_i.stats.source_eof {
            if let Some(direction) = &case.s_to_i.transcript {
                direction.observed(&[]);
            }
        }
    }

    pub(super) fn interactor_exited(&mut self) -> io::Result<()> {
        let case = self
            .active
            .as_mut()
            .ok_or_else(|| invalid("no active case"))?;
        if case.phase != Phase::Running {
            return Err(invalid("interactor exit already recorded"));
        }
        case.boundary_writer = case.s_to_i.begin_boundary();
        case.phase = Phase::Cleaning;
        Ok(())
    }

    pub(super) fn containment_gone(&mut self, cleanup: Cleanup) -> io::Result<()> {
        let case = self
            .active
            .as_mut()
            .ok_or_else(|| invalid("no active case"))?;
        if case.phase != Phase::Cleaning {
            return Err(invalid("persistent cleanup is out of order"));
        }
        if cleanup != Cleanup::Confirmed {
            return Err(invalid(
                "persistent interactor containment is not confirmed gone",
            ));
        }
        case.phase = Phase::Flushing;
        Ok(())
    }

    /// Stop causes are observations for the coordinator, not verdicts here.
    pub(super) fn exceeded(&self) -> [bool; 2] {
        self.active.as_ref().map_or([false; 2], |case| {
            [case.s_to_i.exceeded, case.i_to_s.exceeded]
        })
    }

    pub(super) fn error(&self) -> Option<&str> {
        let case = self.active.as_ref()?;
        case.s_to_i
            .error
            .as_deref()
            .or(case.i_to_s.error.as_deref())
    }

    pub(super) fn last_progress(&self, origin: Instant) -> Instant {
        let last = self.active.as_ref().map_or(0, |case| {
            [&case.s_to_i, &case.i_to_s]
                .into_iter()
                .map(|r| r.counters.last_forward_ns.load(Ordering::Acquire))
                .max()
                .unwrap_or(0)
        });
        origin + Duration::from_nanos(last)
    }

    pub(super) fn solution_bytes(&self) -> u64 {
        self.solution_read
            + self
                .active
                .as_ref()
                .map_or(0, |case| case.s_to_i.stats.bytes_read)
    }

    pub(super) fn solution_exceeded(&self) -> bool {
        self.solution_bytes() > self.solution_cap
    }

    pub(super) fn interactor_bytes(&self) -> u64 {
        self.active
            .as_ref()
            .map_or(0, |case| case.i_to_s.stats.bytes_read)
    }

    pub(super) fn solution_output_eof(&self) -> bool {
        self.output.is_none() && self.output_eof
    }

    pub(super) fn draining(&self) -> bool {
        self.active.as_ref().is_some_and(|case| {
            matches!(case.phase, Phase::Draining { .. } | Phase::Complete)
                || (case.phase == Phase::Flushing
                    && case.i_to_s.done()
                    && case.i_to_s.stats.final_state != RelayState::SinkGone
                    && case.i_to_s.stats.source_eof
                    && case.i_to_s.stats.bytes_queued_at_end == 0)
        })
    }

    /// Interrupted containment cannot safely drain the retained child read end.
    /// Preserve available statistics and restore S's endpoints for teardown;
    /// the caller must leave the boundary's unconsumed measurement unavailable.
    pub(super) fn abort_case(&mut self) -> Option<(RelayStatistics, RelayStatistics)> {
        let case = self.active.take()?;
        let (output, _, s_to_i) = case.s_to_i.into_parts();
        let (_, input, i_to_s) = case.i_to_s.into_parts();
        self.output = output;
        self.output_eof = s_to_i.source_eof;
        self.input = input;
        self.solution_read += s_to_i.bytes_read;
        Some((s_to_i, i_to_s))
    }

    /// After closing S stdin, keep consuming its stdout while waiting for exit.
    /// This prevents a final write from blocking exit and enforces the same
    /// whole-session cap. There is no subsequent case to receive these bytes.
    pub(super) async fn drain_solution(&mut self) -> io::Result<()> {
        if self.active.is_some() {
            return Err(invalid("cannot finalize an active persistent relay"));
        }
        let Some(output) = &mut self.output else {
            return std::future::pending().await;
        };
        let mut buffer = [0; 64 * 1024];
        match output.read_chunk(&mut buffer).await {
            crate::supervisor::ReadResult::Data(bytes) => self.solution_read += bytes as u64,
            crate::supervisor::ReadResult::Eof => {
                self.output.take();
                self.output_eof = true;
            }
            crate::supervisor::ReadResult::Failed(error) => {
                self.output.take();
                return Err(error);
            }
        }
        Ok(())
    }

    /// One cancellation-safe relay operation, or the boundary deadline. A
    /// caller may select this against root readiness, deadlines and cancel.
    pub(super) async fn step(&mut self) -> io::Result<Step> {
        let case = self
            .active
            .as_mut()
            .ok_or_else(|| invalid("no active case"))?;
        if case.phase == Phase::Flushing && case.i_to_s.done() {
            // A broken S input remains terminal peer evidence, including when
            // observed during I cleanup. EOF cannot make that flush succeed.
            if case.i_to_s.stats.final_state == RelayState::SinkGone
                || !case.i_to_s.stats.source_eof
                || case.i_to_s.stats.bytes_queued_at_end != 0
            {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "interactor output could not be delivered to the persistent solution",
                ));
            }
            case.phase = Phase::Draining {
                until: Instant::now() + BOUNDARY_WINDOW,
            };
        }
        match case.phase {
            Phase::Complete => return Ok(Step::BoundaryComplete),
            Phase::Draining { until } => {
                if Instant::now() >= until {
                    case.phase = Phase::Complete;
                    return Ok(Step::BoundaryComplete);
                }
                // Deadline first: bytes becoming readable after the window
                // remain in S's pipe for the next case, even if both are ready.
                tokio::select! { biased;
                    _ = tokio::time::sleep_until(until.into()) => {
                        case.phase = Phase::Complete;
                        return Ok(Step::BoundaryComplete);
                    },
                    _ = case.s_to_i.step_before(until) => {},
                }
            }
            _ => {
                tokio::select! {
                    _ = case.s_to_i.step() => {},
                    _ = case.i_to_s.step() => {},
                }
            }
        }
        Ok(Step::Progress)
    }

    /// Finishes only after confirmed containment, output flush and 50 ms of
    /// draining. The retained read end includes successfully forwarded bytes
    /// that I never read; queued/discarded bytes are counted separately.
    pub(super) fn finish_case(&mut self) -> io::Result<CaseOutcome> {
        if !self
            .active
            .as_ref()
            .is_some_and(|case| case.phase == Phase::Complete)
        {
            return Err(invalid("persistent boundary is not complete"));
        }
        let case = self.active.take().expect("checked active case");
        let (output, _, s_to_i) = case.s_to_i.into_parts();
        let (_, input, i_to_s) = case.i_to_s.into_parts();
        self.output = output;
        self.output_eof = s_to_i.source_eof;
        self.input = input;
        self.solution_read = self
            .solution_read
            .checked_add(s_to_i.bytes_read)
            .ok_or_else(|| invalid("persistent solution byte count overflow"))?;
        let unread =
            sys::drain_retained_input(case.unread, case.boundary_writer, s_to_i.bytes_forwarded)?;
        let unconsumed = s_to_i
            .bytes_read
            .checked_sub(s_to_i.bytes_forwarded)
            .and_then(|bytes| bytes.checked_add(unread))
            .ok_or_else(|| invalid("persistent unconsumed byte count overflow"))?;
        Ok(CaseOutcome {
            s_to_i,
            i_to_s,
            unconsumed,
        })
    }

    /// Finalization or the first rejected case closes S stdin exactly once.
    pub(super) fn close_solution_input(&mut self) -> io::Result<()> {
        if self.active.is_some() {
            return Err(invalid(
                "cannot close solution input before the case boundary",
            ));
        }
        self.input.take();
        Ok(())
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[cfg(test)]
mod tests;
