//! Admission and attribution for one persistent solution. This is independent
//! of OS readiness and judge extraction; the driver records detailed evidence
//! through the existing session facts and reports the resulting disposition.
use std::fmt;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Starting,
    Case { position: usize },
    Boundary { position: usize },
    Finalizing { position: usize },
    Finished,
}

/// A coarse admission decision, not a replacement for interactive_v7. The
/// engine retains the judge's verdict, message and score alongside this value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseDisposition {
    Accepted,
    Rejected,
    SolutionFailed,
    Unconsumed,
    Cancelled,
    Infrastructure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndReason {
    /// The first non-accepted case closes admission normally.
    SessionEnded,
    /// Cancellation or infrastructure closes admission, including during stop.
    AdmissionClosed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaseState {
    pub position: usize,
    /// None until judge extraction or a decisive solution/global failure.
    pub disposition: Option<CaseDisposition>,
    pub unconsumed: u64,
    /// Charged only from I's start to I's root exit, not during the boundary.
    pub charged_wall: Option<Duration>,
    /// A disposition is provisional until the next I starts or S finalizes.
    pub final_verdict: bool,
    solution_failed: bool,
    judge_done: bool,
    boundary_done: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransitionError(&'static str);
impl fmt::Display for TransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for TransitionError {}

/// One ordered membership. Positions are zero based, just like execution
/// indices. The driver starts S once, then calls `case_started` at each I's
/// committed start. Until that call all S evidence still belongs to the
/// previous boundary, including while preparing the next I.
#[derive(Debug)]
pub struct Coordinator {
    count: usize,
    state: State,
    cases: Vec<CaseState>,
    case_origin: Option<Instant>,
    ended_by: Option<usize>,
    end_reason: Option<EndReason>,
    total_unconsumed: u64,
}

impl Coordinator {
    /// The planner has already bounded membership and aggregate budgets.
    /// Empty membership finishes without starting S or allocating a case.
    pub fn new(count: usize) -> Self {
        Self {
            count,
            state: if count == 0 {
                State::Finished
            } else {
                State::Starting
            },
            cases: Vec::new(),
            case_origin: None,
            ended_by: None,
            end_reason: None,
            total_unconsumed: 0,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }
    pub fn cases(&self) -> &[CaseState] {
        &self.cases
    }
    pub fn ended_by(&self) -> Option<usize> {
        self.ended_by
    }
    pub fn end_reason(&self) -> Option<EndReason> {
        self.end_reason
    }
    pub fn total_unconsumed(&self) -> u64 {
        self.total_unconsumed
    }

    pub fn active_position(&self) -> Option<usize> {
        match self.state {
            State::Case { position }
            | State::Boundary { position }
            | State::Finalizing { position } => Some(position),
            State::Starting | State::Finished => None,
        }
    }

    pub fn next_position(&self) -> Option<usize> {
        if self.end_reason.is_some() || self.cases.len() == self.count {
            return None;
        }
        match self.state {
            State::Starting => Some(0),
            State::Boundary { .. }
                if self.cases.last().is_some_and(|case| {
                    case.boundary_done
                        && case.judge_done
                        && case.disposition == Some(CaseDisposition::Accepted)
                }) =>
            {
                Some(self.cases.len())
            }
            _ => None,
        }
    }

    /// Call only after reconciling S readiness, cancellation and infrastructure
    /// against the preceding case; this is the verdict finalization boundary.
    pub fn case_started(&mut self, now: Instant) -> Result<usize, TransitionError> {
        let position = self
            .next_position()
            .ok_or(TransitionError("persistent case admission is closed"))?;
        if let Some(previous) = self.cases.last_mut() {
            previous.final_verdict = true;
        }
        self.cases.push(CaseState {
            position,
            disposition: None,
            unconsumed: 0,
            charged_wall: None,
            final_verdict: false,
            solution_failed: false,
            judge_done: false,
            boundary_done: false,
        });
        self.case_origin = Some(now);
        self.state = State::Case { position };
        Ok(position)
    }

    pub fn interactor_exited(&mut self, now: Instant) -> Result<(), TransitionError> {
        let State::Case { position } = self.state else {
            return Err(TransitionError(
                "persistent interactor exit is out of order",
            ));
        };
        let origin = self.case_origin.expect("case start has an origin");
        let wall = now
            .checked_duration_since(origin)
            .ok_or(TransitionError("interactor exit precedes its start"))?;
        self.cases[position].charged_wall = Some(wall);
        self.state = State::Boundary { position };
        Ok(())
    }

    /// The driver has confirmed I's containment, delivered queued I output,
    /// completed the 50 ms window, and drained the retained I stdin read end.
    pub fn boundary_complete(&mut self, unconsumed: u64) -> Result<(), TransitionError> {
        let State::Boundary { position } = self.state else {
            return Err(TransitionError("persistent boundary is out of order"));
        };
        let case = &mut self.cases[position];
        if case.boundary_done {
            return Err(TransitionError("persistent boundary already completed"));
        }
        let total = self
            .total_unconsumed
            .checked_add(unconsumed)
            .ok_or(TransitionError("persistent unconsumed byte count overflow"))?;
        case.boundary_done = true;
        case.unconsumed = unconsumed;
        self.total_unconsumed = total;
        if unconsumed > 0
            && !matches!(
                case.disposition,
                Some(CaseDisposition::Cancelled | CaseDisposition::Infrastructure)
            )
        {
            case.disposition = Some(CaseDisposition::Unconsumed);
            self.close_admission(EndReason::SessionEnded);
        }
        Ok(())
    }

    /// The engine uses the existing exit + APPES extraction before supplying
    /// Accepted/Rejected. Global failures may also arise during extraction.
    pub fn judged(&mut self, disposition: CaseDisposition) -> Result<(), TransitionError> {
        let State::Boundary { position } = self.state else {
            return Err(TransitionError("persistent judge result is out of order"));
        };
        if !matches!(
            disposition,
            CaseDisposition::Accepted
                | CaseDisposition::Rejected
                | CaseDisposition::Cancelled
                | CaseDisposition::Infrastructure
        ) {
            return Err(TransitionError(
                "judge supplied a solution or transport disposition",
            ));
        }
        let case = &mut self.cases[position];
        if case.judge_done {
            return Err(TransitionError("persistent case already judged"));
        }
        case.judge_done = true;
        case.disposition = Some(match (case.disposition, disposition) {
            (Some(CaseDisposition::Infrastructure), _) | (_, CaseDisposition::Infrastructure) => {
                CaseDisposition::Infrastructure
            }
            (Some(CaseDisposition::Cancelled), _) | (_, CaseDisposition::Cancelled) => {
                CaseDisposition::Cancelled
            }
            (_, _) if case.unconsumed > 0 => CaseDisposition::Unconsumed,
            (_, CaseDisposition::Accepted) if case.solution_failed => {
                CaseDisposition::SolutionFailed
            }
            (_, result) => result,
        });
        if case.disposition != Some(CaseDisposition::Accepted) {
            let reason = if matches!(
                case.disposition,
                Some(CaseDisposition::Infrastructure | CaseDisposition::Cancelled)
            ) {
                EndReason::AdmissionClosed
            } else {
                EndReason::SessionEnded
            };
            self.close_admission(reason);
        }
        Ok(())
    }

    /// A validator rejected the next input before I admission. The failed
    /// test has no participation record; prior S attribution remains active
    /// until finalization and subsequent members are session_ended.
    pub fn reject_next(&mut self) -> Result<(), TransitionError> {
        let position = self.next_position().ok_or(TransitionError(
            "persistent validation rejection without open admission",
        ))?;
        self.ended_by = Some(position);
        self.end_reason = Some(EndReason::SessionEnded);
        Ok(())
    }

    /// S crash/limit/idle evidence is retained by the driver for the current
    /// case. It replaces accepted authority; a rejected judge verdict survives.
    pub fn solution_failed(&mut self) -> Result<(), TransitionError> {
        let position = self
            .active_position()
            .ok_or(TransitionError("solution failure without an active case"))?;
        let case = &mut self.cases[position];
        case.solution_failed = true;
        if matches!(case.disposition, None | Some(CaseDisposition::Accepted)) {
            case.disposition = Some(CaseDisposition::SolutionFailed);
        }
        self.close_admission(EndReason::SessionEnded);
        Ok(())
    }

    pub fn cancel(&mut self) {
        self.interrupt(CaseDisposition::Cancelled);
    }
    pub fn infrastructure(&mut self) {
        self.interrupt(CaseDisposition::Infrastructure);
    }

    fn interrupt(&mut self, disposition: CaseDisposition) {
        if self.state == State::Finished {
            return;
        }
        if let Some(position) = self.active_position() {
            let case = &mut self.cases[position];
            if case.disposition != Some(CaseDisposition::Infrastructure) {
                case.disposition = Some(disposition);
            }
        }
        self.close_admission(EndReason::AdmissionClosed);
    }

    fn close_admission(&mut self, reason: EndReason) {
        if let Some(active) = self.active_position() {
            self.ended_by = Some(self.ended_by.map_or(active, |ending| ending.min(active)));
        }
        if self.end_reason.is_none() || reason == EndReason::AdmissionClosed {
            self.end_reason = Some(reason);
        }
    }

    /// Close S stdin now. If the last case accepted, wait up to the peer
    /// allowance for exit 0; otherwise use the existing peer teardown path.
    pub fn begin_finalizing(&mut self) -> Result<(), TransitionError> {
        let position = match self.state {
            State::Boundary { position } => position,
            State::Case { position } if self.end_reason.is_some() => position,
            _ => return Err(TransitionError("persistent finalization is out of order")),
        };
        let case = &self.cases[position];
        if self.end_reason == Some(EndReason::SessionEnded)
            && !case.solution_failed
            && (!case.boundary_done || !case.judge_done)
        {
            return Err(TransitionError(
                "persistent rejected case still has boundary work",
            ));
        }
        if self.end_reason.is_none()
            && (!case.boundary_done || !case.judge_done || self.cases.len() != self.count)
        {
            return Err(TransitionError(
                "accepted persistent cases remain to be started",
            ));
        }
        self.state = State::Finalizing { position };
        Ok(())
    }

    /// `solution_failed` / `cancel` / `infrastructure` must be reconciled before
    /// this call. No verdict is mutable once Finished has been published.
    pub fn finish(&mut self) -> Result<(), TransitionError> {
        if self.state == State::Starting && self.end_reason.is_some() {
            self.state = State::Finished;
            return Ok(());
        }
        let State::Finalizing { position } = self.state else {
            return Err(TransitionError("persistent session is not finalizing"));
        };
        if self.cases[position].disposition.is_none() {
            return Err(TransitionError("persistent case has no disposition"));
        }
        self.cases[position].final_verdict = true;
        self.state = State::Finished;
        Ok(())
    }

    /// Unstarted members acquire this reason only when the session is finished.
    pub fn not_run(&self, position: usize) -> Option<EndReason> {
        (self.state == State::Finished && position >= self.cases.len() && position < self.count)
            .then_some(self.end_reason)
            .flatten()
    }
}

#[cfg(test)]
mod tests;
