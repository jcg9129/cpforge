//! Physical ownership for one shared S and a sequence of fresh I roots.
//!
//! `run_next` stops at a completed case boundary. The caller extracts APPES,
//! records validation facts and calls `judged` before asking for another case.
//! Use `supervise` for asynchronous extraction/staging between those calls: S
//! remains owned, and all evidence still belongs to the preceding case.
use super::transport::{InteractorEnds, Step, Transport};
use super::{Budgets, CaseBudget, CaseDisposition, Coordinator, EndReason, State, TransitionError};
use crate::supervisor::{
    self as s,
    root::unix as roots,
    session::{
        BoundedText, Fact, InfrastructureDetail, InfrastructureKind, OwnLimit, Provenance,
        RelayStatistics, Role, RunRecord, SessionRecord, SessionResources, StartFailure, StopCause,
        Teardown,
    },
};
use std::{
    collections::VecDeque,
    future::Future,
    sync::Arc,
    time::{Duration, Instant},
};

// Native root readiness does not include stderr-capture notifications. This
// bounded tick also services sampled memory and cancellation during cleanup.
const TICK: Duration = Duration::from_millis(10);

#[derive(Debug)]
pub struct SessionCase {
    /// Case-local transcript directory and shared session index.
    pub transcript: Option<(std::path::PathBuf, u32)>,
    pub interactor: s::ProgramSpec,
    pub resources: Option<SessionResources>,
    pub budget: CaseBudget,
    pub interactor_cap: u64,
    pub spawn_options: s::SpawnOptions,
}

#[derive(Debug)]
pub struct Spec {
    pub creator: Arc<s::Creator>,
    pub owner: Option<crate::storage::job::JobOwner>,
    pub solution: s::ProgramSpec,
    pub resources: Option<SessionResources>,
    pub cases: Vec<SessionCase>,
    pub interactor_allowance: Duration,
    pub peer_allowance: Duration,
    pub idle: Option<Duration>,
    pub queue_bytes: usize,
    pub queue_records: usize,
    pub cancel: s::CancelToken,
    pub spawn_options: s::SpawnOptions,
}

#[derive(Debug)]
pub struct CaseExecution {
    pub position: usize,
    pub interactor: RunRecord,
    /// S facts describe the shared root's participation, not a second spawn.
    /// These records must not be reduced as independent fresh-pair sessions.
    pub record: SessionRecord,
    pub solution_to_interactor: Option<RelayStatistics>,
    pub interactor_to_solution: Option<RelayStatistics>,
    /// Absent if containment/flush could not be completed reliably.
    pub unconsumed: Option<u64>,
    pub transcript: super::super::TranscriptOutcome,
    /// Evidence with no ordinary nonzero/limit witness (e.g. closed S stdin).
    pub solution_error: Option<BoundedText>,
    /// S deltas from I admission through the next I admission or S exit.
    /// Missing CPU snapshots stay unavailable; they are never charged as zero.
    pub solution_cpu_us: Option<u64>,
    pub solution_wall: Option<Duration>,
}

/// Judge rejection during input validation differs from a setup/worker
/// failure: it closes the session normally without admitting a fresh I.
#[derive(Debug)]
pub enum PreparationError {
    NotStarted(s::NotStarted),
    Rejected,
}
impl From<s::NotStarted> for PreparationError {
    fn from(reason: s::NotStarted) -> Self {
        Self::NotStarted(reason)
    }
}

struct CaseAccounting {
    origin: Instant,
    cpu_us: Option<u64>,
}

#[derive(Debug)]
pub struct Outcome {
    /// Empty membership starts no S and has no solution execution.
    pub solution: Option<RunRecord>,
    pub cases: Vec<CaseExecution>,
    /// Creation attempted after a boundary but interrupted before admission.
    /// Physical ownership may already have transferred to cleanup.
    pub unstarted_interactor: Option<RunRecord>,
    pub lifecycle: Coordinator,
}

/// No detached relay tasks. Dropping this owner transfers any live root through
/// the existing root Drop path, with its reservations and signalling authority.
pub struct Driver {
    creator: Arc<s::Creator>,
    owner: Option<crate::storage::job::JobOwner>,
    cancel: s::CancelToken,
    allowance: Duration,
    peer_allowance: Duration,
    idle: Option<Duration>,
    budgets: Budgets,
    deadline: Instant,
    case_deadline: Option<Instant>,
    case_accounting: Option<CaseAccounting>,
    remaining: VecDeque<SessionCase>,
    solution: Option<Box<roots::Root>>,
    solution_pid: Option<u32>,
    solution_record: Option<RunRecord>,
    solution_exit: Option<Fact>,
    solution_stopped: bool,
    solution_stderr_kill: bool,
    interactor_stderr_kill: bool,
    transport: Option<Transport>,
    transcript_writer: Option<super::super::transcript::Writer>,
    cases: Vec<CaseExecution>,
    unstarted_interactor: Option<RunRecord>,
    lifecycle: Coordinator,
}
impl std::fmt::Debug for Driver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Driver")
            .field("lifecycle", &self.lifecycle)
            .field("solution_owned", &self.solution.is_some())
            .field("remaining", &self.remaining.len())
            .finish_non_exhaustive()
    }
}

impl Driver {
    /// Programs, arguments, seeds, working directories and retention
    /// reservations are supplied by the engine before this call. CPU and
    /// capture budgets are aggregated here; memory controls remain unchanged.
    pub async fn start(mut spec: Spec) -> Self {
        let count = spec.cases.len();
        let planned = u64::try_from(spec.interactor_allowance.as_micros())
            .ok()
            .and_then(|allowance| {
                Budgets::checked(spec.cases.iter().map(|c| c.budget), allowance).ok()
            });
        let now = Instant::now();
        let deadline = planned.and_then(|b| now.checked_add(Duration::from_micros(b.session_us)));
        let valid = planned.is_some()
            && deadline.is_some()
            && spec.queue_bytes > 0
            && spec.queue_bytes <= 256 * 1024
            && spec.queue_records > 0
            && spec.queue_records <= 4096
            && valid_program(&spec.solution)
            && spec.cases.iter().all(|c| {
                valid_program(&c.interactor)
                    && c.interactor_cap <= super::DIALOGUE_CAP
                    && Duration::from_micros(c.budget.wall_us)
                        .checked_add(spec.interactor_allowance)
                        .is_some()
            });
        let mut driver = Self {
            creator: spec.creator.clone(),
            owner: spec.owner.clone(),
            cancel: spec.cancel.clone(),
            allowance: spec.interactor_allowance,
            peer_allowance: spec.peer_allowance,
            idle: spec.idle,
            budgets: planned.unwrap_or(Budgets {
                cases: 0,
                session_us: 0,
                cpu_seconds: None,
                stdout_bytes: 0,
                stderr_bytes: 0,
            }),
            deadline: deadline.unwrap_or(now),
            case_deadline: None,
            case_accounting: None,
            remaining: spec.cases.into(),
            solution: None,
            solution_pid: None,
            solution_record: None,
            solution_exit: None,
            solution_stopped: false,
            solution_stderr_kill: matches!(&spec.solution.stderr, s::OutputSpec::Capture(p) if p.on_exceed == s::Exceed::Kill),
            interactor_stderr_kill: false,
            transport: None,
            transcript_writer: None,
            cases: Vec::new(),
            unstarted_interactor: None,
            lifecycle: Coordinator::new(count),
        };
        if count == 0 {
            return driver;
        }
        if !valid {
            driver.start_failed(s::NotStarted::Unsupported);
            return driver;
        }
        if driver.cancel.is_cancelled() {
            driver.start_failed(s::NotStarted::CancelledBeforeStart);
            return driver;
        }
        spec.solution
            .limits
            .retain(|l| !matches!(l, s::LocalLimit::CpuTime { .. }));
        if let Some(seconds) = driver.budgets.cpu_seconds {
            spec.solution
                .limits
                .push(s::LocalLimit::CpuTime { seconds });
        }
        if let s::OutputSpec::Capture(policy) = &mut spec.solution.stderr {
            policy.budget = driver.budgets.stderr_bytes;
        }
        let runtime = tokio::runtime::Handle::current();
        let cap = driver.budgets.stdout_bytes;
        let wiring = driver
            .creator
            .prepare(&driver.cancel, move || {
                let _enter = runtime.enter();
                let transport = Transport::wire(
                    &mut spec.solution,
                    cap,
                    spec.queue_bytes,
                    spec.queue_records,
                )?;
                Ok::<_, std::io::Error>((spec.solution, transport))
            })
            .await;
        let (program, transport) = match wiring {
            Ok(Ok(wiring)) => wiring,
            Ok(Err(error)) => {
                driver.start_failed(s::NotStarted::Setup(error));
                return driver;
            }
            Err(error) => {
                driver.start_failed(error);
                return driver;
            }
        };
        driver.transport = Some(transport);
        let admission = match driver.admission(spec.resources) {
            Ok(admission) => admission,
            Err(reason) => {
                driver.start_failed(reason);
                return driver;
            }
        };
        let options = driver.options(spec.spawn_options);
        match s::create_root(
            &driver.creator,
            program,
            admission,
            &options,
            &driver.cancel,
        )
        .await
        {
            Ok(mut root) => {
                driver.solution_pid = Some(root.pid());
                let origin = root.inner.session_start();
                driver.solution = Some(root.inner);
                if let Some(deadline) =
                    origin.checked_add(Duration::from_micros(driver.budgets.session_us))
                {
                    driver.deadline = deadline;
                } else {
                    driver.lifecycle.infrastructure();
                }
            }
            Err(s::CreationError::NotStarted(reason)) => driver.start_failed(reason),
            Err(s::CreationError::Transferred) => {
                driver.solution_record = Some(RunRecord::Transferred);
                driver.lifecycle.cancel();
            }
        }
        driver
    }

    pub fn lifecycle(&self) -> &Coordinator {
        &self.lifecycle
    }
    pub fn cases(&self) -> &[CaseExecution] {
        &self.cases
    }
    /// Identity information only; this grants no signalling authority.
    pub fn solution_pid(&self) -> Option<u32> {
        self.solution_pid
    }
    /// Validation/authority facts from ordinary APPES extraction belong here.
    pub fn current_mut(&mut self) -> Option<&mut CaseExecution> {
        self.cases.last_mut()
    }

    pub fn judged(&mut self, disposition: CaseDisposition) -> Result<(), TransitionError> {
        if disposition == CaseDisposition::Infrastructure {
            self.infrastructure(
                InfrastructureKind::Supervisor,
                "persistent judge extraction failed",
            );
        } else if disposition == CaseDisposition::Cancelled {
            self.interrupt(false);
        }
        self.lifecycle.judged(disposition)
    }

    /// Await caller-owned setup/extraction while supervising S. Dropping the
    /// work on a closed admission uses that work's existing cancellation/Drop
    /// protocol. A solution failure still permits judge extraction: rejected
    /// authority must survive S failure. Global interruptions return None.
    pub async fn supervise<F: Future>(&mut self, work: F) -> Option<F::Output> {
        self.wait(work, false).await
    }

    /// Stage only the next I while retaining supervision of S. Preparation
    /// owns that case's reservations until it completes or is dropped. A
    /// failure closes admission without inventing a newly started case.
    pub async fn prepare_next<T, F, W>(&mut self, prepare: F) -> Option<T>
    where
        F: FnOnce(SessionCase) -> W,
        W: Future<Output = Result<(SessionCase, T), s::NotStarted>>,
    {
        self.prepare_next_judged(|case| async move {
            prepare(case).await.map_err(PreparationError::from)
        })
        .await
    }

    /// Engine preparation additionally supports ordinary validator rejection.
    pub async fn prepare_next_judged<T, F, W>(&mut self, prepare: F) -> Option<T>
    where
        F: FnOnce(SessionCase) -> W,
        W: Future<Output = Result<(SessionCase, T), PreparationError>>,
    {
        self.reconcile().await;
        self.lifecycle.next_position()?;
        let case = self.remaining.pop_front()?;
        match self.wait(prepare(case), true).await {
            Some(Ok((case, value))) => {
                self.remaining.push_front(case);
                Some(value)
            }
            Some(Err(PreparationError::NotStarted(reason))) => {
                self.interactor_failed(reason);
                None
            }
            Some(Err(PreparationError::Rejected)) => {
                self.lifecycle
                    .reject_next()
                    .expect("open validation admission");
                None
            }
            None => None,
        }
    }

    /// Preparation that admits ordinary executions must settle them even when
    /// S closes admission. Cancel the subordinate work, then keep polling it
    /// under S supervision until its records and resources are published.
    /// The interrupted result cannot reopen admission or reject another case.
    pub async fn prepare_next_judged_settled<T, F, W>(&mut self, prepare: F) -> Option<T>
    where
        F: FnOnce(SessionCase, s::CancelToken) -> W,
        W: Future<Output = Result<(SessionCase, T), PreparationError>>,
    {
        self.reconcile().await;
        self.lifecycle.next_position()?;
        let case = self.remaining.pop_front()?;
        let cancel = s::CancelToken::new();
        let work = prepare(case, cancel.clone());
        tokio::pin!(work);
        match self.wait(&mut work, true).await {
            Some(Ok((case, value))) => {
                self.remaining.push_front(case);
                Some(value)
            }
            Some(Err(PreparationError::NotStarted(reason))) => {
                self.interactor_failed(reason);
                None
            }
            Some(Err(PreparationError::Rejected)) => {
                self.lifecycle
                    .reject_next()
                    .expect("open validation admission");
                None
            }
            None => {
                cancel.cancel();
                loop {
                    self.reconcile().await;
                    tokio::select! { biased;
                        _ = &mut work => break,
                        _ = ready(&mut self.solution), if self.solution_exit.is_none() => {},
                        _ = tokio::time::sleep(TICK) => {},
                    }
                }
                None
            }
        }
    }

    async fn wait<F: Future>(&mut self, work: F, admission: bool) -> Option<F::Output> {
        tokio::pin!(work);
        loop {
            self.reconcile().await;
            if self.lifecycle.end_reason() == Some(EndReason::AdmissionClosed) {
                return None;
            }
            if admission && self.lifecycle.next_position().is_none() {
                return None;
            }
            // S's cap closes further admission and stops its root. Bounded
            // judge extraction must still finish so rejected I authority can
            // survive that S failure, just as for per-case limits/crashes.
            if admission && Instant::now() >= self.deadline {
                return None;
            }
            tokio::select! { biased;
                result = &mut work => return Some(result),
                _ = ready(&mut self.solution), if self.solution_exit.is_none() => {},
                _ = self.cancel.cancelled(), if !self.cancel.is_cancelled() => {},
                _ = tokio::time::sleep(TICK) => {},
            }
        }
    }

    /// Returns true only if a fresh interactor was admitted. After true, extract
    /// and supply its judge result before calling again. Evidence can revise
    /// the preceding case during preparation; it is finalized only at admission.
    pub async fn run_next(&mut self) -> bool {
        self.run_next_committed(|_| async { true }).await
    }

    /// The callback runs exactly after the reconciled start commit. The prior
    /// case is immutable now. It may reclaim its evidence before reserving the
    /// new transcript; no transcript writer runs until the callback completes.
    /// Empty transcript files wired before this point contain zero logical bytes.
    pub async fn run_next_committed<F, W>(&mut self, committed: F) -> bool
    where
        F: FnOnce(Option<(&CaseExecution, &super::CaseState)>) -> W,
        W: Future<Output = bool>,
    {
        let admitted = self.run_next_inner(committed).await;
        if let Some(mut writer) = self.transcript_writer.take() {
            let case = self.cases.last().expect("recorded case");
            writer.record_events(&case.record);
            if let Some(unconsumed) = case.unconsumed {
                writer.boundary(unconsumed);
            }
            // S remains live during disk finalization. Keep its limits and
            // cancellation under the same supervision as APPES extraction.
            let transcript = self
                .wait(
                    writer.finish(Instant::now() + super::super::TRANSCRIPT_FINALIZE),
                    false,
                )
                .await
                .unwrap_or_else(|| super::super::TranscriptOutcome {
                    status: super::super::TranscriptStatus::Failed {
                        error: BoundedText::new("transcript finalization interrupted"),
                        at_offset: 0,
                    },
                    dropped_bytes: 0,
                    excerpt: true,
                    directions: std::array::from_fn(|_| {
                        super::super::TranscriptStatistics::default()
                    }),
                });
            let case = self.cases.last_mut().expect("recorded case");
            case.transcript = transcript;
            if let RunRecord::Started(root) = &mut case.interactor {
                root.transcript = Some(Box::new(case.transcript.clone()));
            }
        }
        admitted
    }

    async fn run_next_inner<F, W>(&mut self, committed: F) -> bool
    where
        F: FnOnce(Option<(&CaseExecution, &super::CaseState)>) -> W,
        W: Future<Output = bool>,
    {
        self.reconcile().await;
        if self.lifecycle.next_position().is_none() {
            return false;
        }
        let Some(mut case) = self.remaining.pop_front() else {
            return false;
        };
        let creator = self.creator.clone();
        let cancel = self.cancel.clone();
        let runtime = tokio::runtime::Handle::current();
        let wiring = self
            .wait(
                creator.prepare(&cancel, move || {
                    let _enter = runtime.enter();
                    let ends = InteractorEnds::wire(&mut case.interactor)?;
                    let files = case
                        .transcript
                        .as_ref()
                        .map(|(path, _)| s::sys::TranscriptFiles::create(path))
                        .transpose()?;
                    Ok::<_, std::io::Error>((case, ends, files))
                }),
                true,
            )
            .await;
        let (case, ends, transcript_files) = match wiring {
            Some(Ok(Ok(wiring))) => wiring,
            Some(Ok(Err(error))) => {
                self.interactor_failed(s::NotStarted::Setup(error));
                return false;
            }
            Some(Err(error)) => {
                self.interactor_failed(error);
                return false;
            }
            None => return false,
        };
        self.reconcile().await;
        if self.lifecycle.next_position().is_none() {
            return false;
        }
        let admission = match self.admission(case.resources) {
            Ok(admission) => admission,
            Err(reason) => {
                self.interactor_failed(reason);
                return false;
            }
        };
        let wall = Duration::from_micros(case.budget.wall_us);
        let i_wall = wall
            .checked_add(self.allowance)
            .expect("validated I deadline");
        let options = self.options(case.spawn_options);
        let i_stderr_cap = match &case.interactor.stderr {
            s::OutputSpec::Capture(policy) => {
                self.interactor_stderr_kill = policy.on_exceed == s::Exceed::Kill;
                policy.budget
            }
            _ => unreachable!("validated interactor stderr"),
        };
        let created = self
            .wait(
                s::create_root(&creator, case.interactor, admission, &options, &cancel),
                true,
            )
            .await;
        let mut interactor = match created {
            Some(Ok(root)) => root.inner,
            Some(Err(s::CreationError::NotStarted(reason))) => {
                self.interactor_failed(reason);
                return false;
            }
            Some(Err(s::CreationError::Transferred)) => {
                self.unstarted_interactor = Some(RunRecord::Transferred);
                self.interrupt(false);
                return false;
            }
            None => {
                self.unstarted_interactor = Some(RunRecord::Transferred);
                return false;
            }
        };
        self.reconcile().await;
        if self.lifecycle.next_position().is_none() {
            // Creation raced a preceding-case failure. This I is never a new
            // admitted test; kill/reap it through the ordinary ownership path.
            let _ = interactor.session_stop(None, 0);
            self.unstarted_interactor = Some(RunRecord::Started(Box::new(
                roots::session_finish(interactor, i_wall, self.cancel.clone()).await,
            )));
            return false;
        }
        let origin = interactor.session_start();
        let cpu_us = self.solution.as_ref().and_then(|s| s.session_cpu_us());
        self.finish_case_accounting(origin, cpu_us);
        let s_deadline = origin
            .checked_add(wall)
            .unwrap_or(self.deadline)
            .min(self.deadline);
        let i_deadline = origin
            .checked_add(i_wall)
            .unwrap_or(self.deadline)
            .min(self.deadline);
        let position = self
            .lifecycle
            .case_started(origin)
            .expect("open case admission");
        self.case_deadline = Some(s_deadline);
        self.case_accounting = Some(CaseAccounting { origin, cpu_us });
        let mut record = SessionRecord::default();
        record.wakeup(vec![
            Fact::Started { role: Role::S },
            Fact::Started { role: Role::I },
        ]);
        self.cases.push(CaseExecution {
            position,
            interactor: RunRecord::Transferred,
            record,
            solution_to_interactor: None,
            interactor_to_solution: None,
            unconsumed: None,
            transcript: super::super::TranscriptOutcome::inactive(super::super::SessionMode::Relay),
            solution_error: None,
            solution_cpu_us: None,
            solution_wall: None,
        });
        if let Err(error) =
            self.transport
                .as_mut()
                .expect("wired S")
                .start_case(ends, case.interactor_cap, origin)
        {
            self.infrastructure(InfrastructureKind::Transport, &error.to_string());
        }
        let previous = position
            .checked_sub(1)
            .map(|previous| (&self.cases[previous], &self.lifecycle.cases()[previous]));
        let work = committed(previous);
        tokio::pin!(work);
        let mut i_stopped = false;
        // Settle this callback even after cancellation/infrastructure. The old
        // verdict is final, and dropping an in-flight reservation/removal would
        // lose its accounting result. New evidence belongs to the new case.
        let record_transcript = loop {
            tokio::select! { biased;
                result = &mut work => break result,
                _ = ready(&mut self.solution), if self.solution_exit.is_none() => {},
                _ = tokio::time::sleep(TICK) => {},
            }
            // Unlike between-case staging, this wait owns a live I. Observe
            // its exit and service its limits/cancellation while disk cleanup
            // is pending, without forwarding any unrecorded dialogue.
            if observe(
                &mut interactor,
                i_wall,
                Role::I,
                &mut self.cases.last_mut().expect("committed case").record,
            )
            .await
            {
                let exited_at = interactor
                    .session_exit_observed()
                    .unwrap_or_else(Instant::now);
                if self
                    .case_deadline
                    .is_some_and(|deadline| exited_at >= deadline)
                {
                    self.stop_solution(StopCause::OwnLimit(OwnLimit::Wall));
                }
                self.case_deadline = None;
            }
            self.reconcile().await;
            let now = Instant::now();
            let idle = self
                .idle
                .is_some_and(|idle| now >= origin.checked_add(idle).unwrap_or(self.deadline))
                && self.solution_exit.is_none()
                && !self.solution_stopped
                && !i_stopped
                && !self
                    .cases
                    .last()
                    .expect("committed case")
                    .record
                    .exited(Role::I);
            if idle {
                self.stop_solution(StopCause::Idle);
            }
            let mut cause = [
                (now >= i_deadline).then_some(StopCause::OwnLimit(OwnLimit::Wall)),
                interactor
                    .session_memory_sample()
                    .map(|_| StopCause::OwnLimit(OwnLimit::Memory)),
                interactor
                    .session_output_budget()
                    .map(|_| StopCause::OwnLimit(OwnLimit::DialogueOutput)),
                idle.then_some(StopCause::Idle),
            ]
            .into_iter()
            .flatten()
            .min();
            if self.lifecycle.end_reason() == Some(EndReason::AdmissionClosed) {
                cause = Some(self.global_teardown());
            } else if self.solution_stopped || self.solution_failed() {
                cause = cause
                    .into_iter()
                    .chain([StopCause::Teardown(Teardown::PeerDecided)])
                    .min();
            }
            if let Some(cause) = cause {
                let offset = if interactor.session_output_budget() == Some(s::Stream::Stderr) {
                    i_stderr_cap.saturating_add(1)
                } else {
                    0
                };
                stop(
                    &mut interactor,
                    &mut self.cases.last_mut().expect("committed case").record,
                    Role::I,
                    cause,
                    &mut i_stopped,
                    offset,
                );
            }
        };
        if !record_transcript {
            self.cases
                .last_mut()
                .expect("committed case")
                .transcript
                .status = super::super::TranscriptStatus::Unavailable;
        }
        let transcript_files = transcript_files.filter(|_| record_transcript);
        if let Some(files) = transcript_files {
            let (writer, directions) = super::super::transcript::Writer::start(
                files,
                origin,
                self.idle,
                super::super::TranscriptMode::Persistent {
                    session: case.transcript.expect("transcript identity").1,
                    position: position as u32,
                },
                &super::super::TranscriptTestOptions::default(),
            );
            self.transport.as_mut().unwrap().record(directions);
            self.transcript_writer = Some(writer);
        }
        loop {
            let exited = observe(
                &mut interactor,
                i_wall,
                Role::I,
                &mut self.cases.last_mut().unwrap().record,
            )
            .await;
            if exited {
                if let Some(writer) = &mut self.transcript_writer {
                    writer.record_events(&self.cases.last().unwrap().record);
                }
                // An I exit observed at or after the case deadline still
                // exceeds S's case wall, even when no tick ran in between.
                let exited_at = interactor
                    .session_exit_observed()
                    .unwrap_or_else(Instant::now);
                if self.case_deadline.is_some_and(|d| exited_at >= d) {
                    self.stop_solution(StopCause::OwnLimit(OwnLimit::Wall));
                }
                self.case_deadline = None;
                self.reconcile().await;
                self.lifecycle
                    .interactor_exited(
                        interactor
                            .session_exit_observed()
                            .unwrap_or_else(Instant::now),
                    )
                    .expect("active case");
                break;
            }
            self.reconcile().await;
            let now = Instant::now();
            self.transport_evidence(true);
            let mut s_cause = None;
            let mut i_cause =
                self.cases
                    .last()
                    .unwrap()
                    .record
                    .events()
                    .iter()
                    .find_map(|e| match e.fact {
                        Fact::StopRequested {
                            role: Role::I,
                            cause,
                        } => Some(cause),
                        _ => None,
                    });
            if now >= i_deadline {
                i_cause = Some(StopCause::OwnLimit(OwnLimit::Wall));
            }
            if self.transport.as_ref().unwrap().exceeded()[1] {
                i_cause = i_cause
                    .into_iter()
                    .chain([StopCause::OwnLimit(OwnLimit::DialogueOutput)])
                    .min();
            }
            if interactor.session_memory_sample().is_some() {
                i_cause = i_cause
                    .into_iter()
                    .chain([StopCause::OwnLimit(OwnLimit::Memory)])
                    .min();
            }
            if interactor.session_output_budget().is_some() {
                i_cause = i_cause
                    .into_iter()
                    .chain([StopCause::OwnLimit(OwnLimit::DialogueOutput)])
                    .min();
            }
            if self.idle.is_some_and(|idle| {
                now >= self
                    .transport
                    .as_ref()
                    .unwrap()
                    .last_progress(origin)
                    .checked_add(idle)
                    .unwrap_or(self.deadline)
            }) && self.solution_exit.is_none()
                && !self.solution_stopped
                && !i_stopped
            {
                s_cause = s_cause.into_iter().chain([StopCause::Idle]).min();
                i_cause = i_cause.into_iter().chain([StopCause::Idle]).min();
            }
            if let Some(cause) = s_cause {
                self.stop_solution(cause);
            }
            if self.lifecycle.end_reason() == Some(EndReason::AdmissionClosed) {
                i_cause = Some(self.global_teardown());
            } else if self.solution_stopped || self.solution_failed() {
                i_cause = i_cause
                    .into_iter()
                    .chain([StopCause::Teardown(Teardown::PeerDecided)])
                    .min();
            }
            if let Some(cause) = i_cause {
                let offset = if interactor.session_output_budget() == Some(s::Stream::Stderr) {
                    i_stderr_cap.saturating_add(1)
                } else {
                    self.transport.as_ref().unwrap().interactor_bytes()
                };
                stop(
                    &mut interactor,
                    &mut self.cases.last_mut().unwrap().record,
                    Role::I,
                    cause,
                    &mut i_stopped,
                    offset,
                );
            }
            if interactor.session_reap_deadline().is_some_and(|d| now >= d) {
                self.infrastructure(
                    InfrastructureKind::Supervisor,
                    "interactor exit not observed before reap deadline",
                );
                // No fabricated root exit or boundary. session_finish continues
                // the original reap deadline and transfers if necessary.
                let outcome = roots::session_finish(interactor, i_wall, self.cancel.clone()).await;
                self.store_interactor(outcome);
                self.case_deadline = None;
                self.abort_transport();
                return true;
            }
            tokio::select! {
                _ = interactor.session_ready() => {},
                _ = ready(&mut self.solution), if self.solution_exit.is_none() => {},
                result = step(&mut self.transport) => if let Err(error) = result {
                    self.infrastructure(InfrastructureKind::Transport, &error.to_string());
                },
                _ = self.cancel.cancelled(), if !self.cancel.is_cancelled() => {},
                _ = tokio::time::sleep(TICK) => {},
            }
        }
        if self
            .transport
            .as_mut()
            .unwrap()
            .interactor_exited()
            .is_err()
        {
            self.infrastructure(
                InfrastructureKind::Transport,
                "interactor boundary could not start",
            );
        }
        let cleanup_deadline = interactor
            .session_exit_observed()
            .unwrap_or_else(Instant::now)
            .checked_add(self.allowance)
            .unwrap_or(self.deadline)
            .min(self.deadline);
        let cleanup = roots::session_finish(interactor, i_wall, self.cancel.clone());
        tokio::pin!(cleanup);
        let outcome = loop {
            self.reconcile().await;
            self.transport_evidence(false);
            tokio::select! { biased;
                outcome = &mut cleanup => break Some(outcome),
                _ = tokio::time::sleep_until(cleanup_deadline.into()) => break None,
                _ = ready(&mut self.solution), if self.solution_exit.is_none() => {},
                result = step(&mut self.transport) => if let Err(error) = result {
                    self.infrastructure(InfrastructureKind::Transport, &error.to_string());
                },
                _ = tokio::time::sleep(TICK) => {},
            }
        };
        let Some(outcome) = outcome else {
            self.infrastructure(
                InfrastructureKind::Supervisor,
                "interactor containment exceeded its allowance",
            );
            self.abort_transport();
            // Dropping cleanup transfers the I root; S's owner is unaffected.
            return true;
        };
        let confirmed = outcome.termination.cleanup == s::Cleanup::Confirmed;
        self.store_interactor(outcome);
        if !confirmed {
            self.infrastructure(
                InfrastructureKind::Supervisor,
                "persistent interactor containment is not confirmed gone",
            );
            self.abort_transport();
            return true;
        }
        if let Err(error) = self
            .transport
            .as_mut()
            .unwrap()
            .containment_gone(s::Cleanup::Confirmed)
        {
            self.infrastructure(InfrastructureKind::Transport, &error.to_string());
            self.abort_transport();
            return true;
        }
        loop {
            self.reconcile().await;
            self.transport_evidence(false);
            if self.lifecycle.end_reason() == Some(EndReason::AdmissionClosed) {
                self.abort_transport();
                return true;
            }
            // Cleanup and I→S flushing share the I allowance; the final 50 ms
            // drain has a separate cutoff controlled by Transport itself.
            if Instant::now() >= cleanup_deadline && !self.transport.as_ref().unwrap().draining() {
                if self.solution_failed() {
                    self.abort_transport();
                    return true;
                }
                self.infrastructure(
                    InfrastructureKind::Transport,
                    "interactor output flush exceeded its allowance",
                );
                self.abort_transport();
                return true;
            }
            tokio::select! {
                result = step(&mut self.transport) => match result {
                    Ok(Step::BoundaryComplete) => break,
                    Ok(Step::Progress) => {},
                    Err(error) => {
                        self.reconcile().await;
                        if error.kind() == std::io::ErrorKind::BrokenPipe {
                            self.cases.last_mut().unwrap().solution_error = Some(BoundedText::new(&error.to_string()));
                            self.lifecycle.solution_failed().expect("current failed S input");
                        } else if !self.solution_failed() {
                            self.infrastructure(InfrastructureKind::Transport, &error.to_string());
                        }
                        self.abort_transport();
                        return true;
                    }
                },
                _ = ready(&mut self.solution), if self.solution_exit.is_none() => {},
                _ = tokio::time::sleep(TICK) => {},
            }
        }
        match self.transport.as_mut().unwrap().finish_case() {
            Ok(boundary) => {
                let case = self.cases.last_mut().unwrap();
                case.solution_to_interactor = Some(boundary.s_to_i);
                case.interactor_to_solution = Some(boundary.i_to_s);
                case.unconsumed = Some(boundary.unconsumed);
                self.lifecycle
                    .boundary_complete(boundary.unconsumed)
                    .expect("completed boundary");
            }
            Err(error) => self.infrastructure(InfrastructureKind::Transport, &error.to_string()),
        }
        self.reconcile().await;
        true
    }

    /// Finalization is legal after all accepted cases or after admission closes.
    /// If callers finish early, remaining membership is admission_closed.
    pub async fn finish(mut self) -> Outcome {
        self.reconcile().await;
        if self.lifecycle.state() != State::Finished {
            if self.lifecycle.next_position().is_some() {
                self.infrastructure(
                    InfrastructureKind::Supervisor,
                    "persistent session finalized with unstarted cases",
                );
            }
            if self.lifecycle.active_position().is_some() {
                if self.lifecycle.begin_finalizing().is_err() {
                    self.infrastructure(
                        InfrastructureKind::Supervisor,
                        "persistent case finalized before judge extraction",
                    );
                    self.lifecycle
                        .begin_finalizing()
                        .expect("interrupted finalization");
                }
            }
        }
        self.abort_transport();
        if let Some(transport) = &mut self.transport {
            let _ = transport.close_solution_input();
        }
        let peer_deadline = Instant::now()
            .checked_add(self.peer_allowance)
            .unwrap_or(self.deadline)
            .min(self.deadline);
        while self.solution.is_some() && self.solution_exit.is_none() && !self.solution_stopped {
            self.reconcile().await;
            if self.solution_exit.is_some() || self.solution_stopped {
                break;
            }
            if Instant::now() >= peer_deadline {
                self.stop_solution(StopCause::PeerAllowanceExpired);
                break;
            }
            tokio::select! {
                _ = ready(&mut self.solution) => {},
                result = drain(&mut self.transport) => if let Err(error) = result {
                    self.infrastructure(InfrastructureKind::Transport, &error.to_string());
                },
                _ = tokio::time::sleep(TICK) => {},
            }
        }
        if let Some(root) = self.solution.take() {
            let cleanup = roots::session_finish(
                root,
                Duration::from_micros(self.budgets.session_us),
                self.cancel.clone(),
            );
            tokio::pin!(cleanup);
            // Root exit does not imply stdout EOF: drain concurrently with
            // containment cleanup, then reconcile the buffered tail as well.
            let outcome = loop {
                self.reconcile().await;
                self.final_output_limit();
                tokio::select! {
                    outcome = &mut cleanup => break outcome,
                    result = drain(&mut self.transport) => if let Err(error) = result {
                        self.infrastructure(InfrastructureKind::Transport, &error.to_string());
                    },
                    _ = tokio::time::sleep(TICK) => {},
                }
            };
            if outcome.termination.cleanup == s::Cleanup::Confirmed {
                let drain_deadline = Instant::now() + Duration::from_millis(500);
                while !self.transport.as_ref().unwrap().solution_output_eof() {
                    tokio::select! {
                        result = drain(&mut self.transport) => if let Err(error) = result {
                            self.infrastructure(InfrastructureKind::Transport, &error.to_string());
                            break;
                        },
                        _ = tokio::time::sleep_until(drain_deadline.into()) => {
                            self.infrastructure(InfrastructureKind::Transport, "solution stdout did not reach EOF after containment cleanup");
                            break;
                        },
                    }
                }
            }
            self.final_output_limit();
            if self.solution_stderr_kill
                && outcome
                    .stderr
                    .as_ref()
                    .is_some_and(|s| s.exceeded_at.is_some())
            {
                self.output_limit(Role::S);
            }
            if let Some(case) = self.cases.last_mut() {
                finish_record(&mut case.record, Role::S, &outcome);
            }
            let cpu_us = outcome
                .measurements
                .iter()
                .find(|m| m.kind == s::MetricKind::CpuTime)
                .and_then(|m| m.value);
            self.finish_case_accounting(
                outcome.timing.exit_observed.unwrap_or_else(Instant::now),
                cpu_us,
            );
            if outcome_failed(&outcome) && self.lifecycle.active_position().is_some() {
                self.lifecycle.solution_failed().expect("active final case");
            }
            if outcome_infrastructure(&outcome) {
                self.interrupt(true);
            }
            self.solution_record = Some(RunRecord::Started(Box::new(outcome)));
        }
        if self.cancel.is_cancelled() {
            self.interrupt(false);
        }
        if self.lifecycle.state() != State::Finished {
            self.lifecycle.finish().expect("closed session lifecycle");
        }
        Outcome {
            solution: self.solution_record,
            cases: self.cases,
            unstarted_interactor: self.unstarted_interactor,
            lifecycle: self.lifecycle,
        }
    }

    fn finish_case_accounting(&mut self, now: Instant, cpu_us: Option<u64>) {
        let Some(accounting) = self.case_accounting.take() else {
            return;
        };
        let Some(case) = self.cases.last_mut() else {
            return;
        };
        // A root that already exited contributes no wall time after its exit.
        let end = self
            .solution
            .as_ref()
            .and_then(|s| s.session_exit_observed())
            .map_or(now, |exit| exit.min(now));
        case.solution_wall = end.checked_duration_since(accounting.origin);
        case.solution_cpu_us = cpu_us
            .zip(accounting.cpu_us)
            .and_then(|(end, start)| end.checked_sub(start));
    }

    fn admission(
        &self,
        resources: Option<SessionResources>,
    ) -> Result<s::Admission, s::NotStarted> {
        let mut admission = s::admit()?;
        if let Some(resources) = resources {
            resources.bind(&mut admission);
        } else if let Some(owner) = &self.owner {
            admission.hold_resources(owner.clone(), Arc::default());
        }
        Ok(admission)
    }
    fn options(&self, options: s::SpawnOptions) -> s::SpawnOptions {
        #[cfg(target_os = "linux")]
        {
            let mut options = options;
            options.cgroup_owner = self.owner.clone();
            options
        }
        #[cfg(target_os = "macos")]
        {
            options
        }
    }
    fn start_failed(&mut self, reason: s::NotStarted) {
        if matches!(reason, s::NotStarted::CancelledBeforeStart) {
            self.lifecycle.cancel();
        } else {
            self.lifecycle.infrastructure();
        }
        self.solution_record = Some(RunRecord::NotStarted(StartFailure::from_reason(&reason)));
    }
    fn interactor_failed(&mut self, reason: s::NotStarted) {
        if matches!(reason, s::NotStarted::CancelledBeforeStart) {
            self.interrupt(false);
        } else {
            self.infrastructure(InfrastructureKind::Supervisor, &format!("{reason:?}"));
        }
        self.unstarted_interactor = Some(RunRecord::NotStarted(StartFailure::from_reason(&reason)));
    }
    fn interrupt(&mut self, infrastructure: bool) {
        if infrastructure {
            self.lifecycle.infrastructure();
        } else {
            self.lifecycle.cancel();
            if let Some(case) = self.cases.last_mut() {
                case.record.wakeup(vec![Fact::CancelRequested]);
            }
        }
    }
    fn infrastructure(&mut self, kind: InfrastructureKind, text: &str) {
        if let Some(case) = self.cases.last_mut() {
            infrastructure(&mut case.record, kind, text);
        }
        self.interrupt(true);
    }
    fn global_teardown(&self) -> StopCause {
        StopCause::Teardown(
            if self.cases.last().is_some_and(|c| c.record.infrastructure())
                || self
                    .lifecycle
                    .cases()
                    .last()
                    .is_some_and(|c| c.disposition == Some(CaseDisposition::Infrastructure))
            {
                Teardown::Infrastructure
            } else {
                Teardown::Cancel
            },
        )
    }
    fn solution_failed(&self) -> bool {
        self.solution_stopped || self.solution_exit.as_ref().is_some_and(|fact| matches!(fact,
            Fact::RootExited { status, memory_limit, cpu_limit, .. }
                if *memory_limit || cpu_limit.is_some() || !matches!(status, s::Termination::Exited { code: 0 })))
    }
    async fn reconcile(&mut self) {
        if let Some(root) = &mut self.solution {
            if self.solution_exit.is_none() {
                let mut record = self
                    .cases
                    .last()
                    .map(|c| c.record.clone())
                    .unwrap_or_else(|| {
                        let mut r = SessionRecord::default();
                        r.wakeup(vec![Fact::Started { role: Role::S }]);
                        r
                    });
                if observe(
                    root,
                    Duration::from_micros(self.budgets.session_us),
                    Role::S,
                    &mut record,
                )
                .await
                {
                    self.solution_exit = record.events().iter().find_map(|e| {
                        matches!(e.fact, Fact::RootExited { role: Role::S, .. })
                            .then(|| e.fact.clone())
                    });
                }
                if let Some(case) = self.cases.last_mut() {
                    case.record = record;
                }
            } else if let Some(case) = self.cases.last_mut() {
                if !case.record.exited(Role::S) {
                    case.record
                        .wakeup(vec![self.solution_exit.clone().unwrap()]);
                }
            }
        }
        if self.solution_failed() && self.lifecycle.active_position().is_some() {
            self.lifecycle.solution_failed().expect("active S evidence");
        }
        if self.cases.last().is_some_and(|c| c.record.infrastructure()) {
            self.interrupt(true);
        }
        if self.cancel.is_cancelled() {
            self.interrupt(false);
        }
        if self.solution.is_none() {
            return;
        }
        let cause = if self.lifecycle.end_reason() == Some(EndReason::AdmissionClosed) {
            Some(self.global_teardown())
        } else {
            let root = self.solution.as_ref().unwrap();
            let now = Instant::now();
            let running = self.solution_exit.is_none();
            // Select simultaneous own limits by the same canonical subcause
            // order as ordinary sessions, before committing any signal.
            [
                (running && self.case_deadline.is_some_and(|d| now >= d))
                    .then_some(StopCause::OwnLimit(OwnLimit::Wall)),
                (running && now >= self.deadline).then_some(StopCause::SessionLimit),
                (running && root.session_memory_sample().is_some())
                    .then_some(StopCause::OwnLimit(OwnLimit::Memory)),
                (root.session_output_budget().is_some()
                    || self
                        .transport
                        .as_ref()
                        .is_some_and(|t| t.solution_exceeded()))
                .then_some(StopCause::OwnLimit(OwnLimit::DialogueOutput)),
            ]
            .into_iter()
            .flatten()
            .min()
        };
        if let Some(cause) = cause {
            self.stop_solution(cause);
        }
    }
    fn stop_solution(&mut self, cause: StopCause) {
        if self.solution_stopped {
            return;
        }
        if self.solution_exit.is_some() && cause != StopCause::OwnLimit(OwnLimit::DialogueOutput) {
            return;
        }
        let Some(root) = &mut self.solution else {
            return;
        };
        if let Some(case) = self.cases.last_mut() {
            if self.solution_exit.is_some() {
                case.record.wakeup(vec![Fact::StopRequested {
                    role: Role::S,
                    cause,
                }]);
                self.solution_stopped = true;
                self.lifecycle
                    .solution_failed()
                    .expect("current S output limit");
                return;
            }
            let offset = if root.session_output_budget() == Some(s::Stream::Stderr) {
                self.budgets.stderr_bytes + 1
            } else {
                self.transport.as_ref().map_or(0, |t| t.solution_bytes())
            };
            stop(
                root,
                &mut case.record,
                Role::S,
                cause,
                &mut self.solution_stopped,
                offset,
            );
        } else {
            // No admitted test yet: retain physical ownership, but close
            // admission instead of inventing a case or execution range.
            let _ = root.session_stop(Some(s::StopTrigger::Cancelled), 0);
            self.solution_stopped = true;
            self.lifecycle.infrastructure();
        }
        if !matches!(cause, StopCause::Teardown(_)) && self.lifecycle.active_position().is_some() {
            self.lifecycle.solution_failed().expect("current S limit");
        }
    }
    fn transport_evidence(&mut self, interactor_live: bool) {
        let Some(transport) = &self.transport else {
            return;
        };
        let error = transport.error().map(str::to_owned);
        let exceeded = transport.exceeded();
        if let Some(error) = error {
            self.infrastructure(InfrastructureKind::Transport, &error);
        }
        if exceeded[0] {
            self.stop_solution(StopCause::OwnLimit(OwnLimit::DialogueOutput));
        }
        if exceeded[1] && !interactor_live {
            // Late observations can follow a natural exit. While I is live,
            // the case loop batches this cap with its other possible limits.
            if let Some(case) = self
                .cases
                .last_mut()
                .filter(|case| case.record.stop(Role::I).is_none())
            {
                case.record.wakeup(vec![Fact::StopRequested {
                    role: Role::I,
                    cause: StopCause::OwnLimit(OwnLimit::DialogueOutput),
                }]);
            }
        }
    }
    fn store_interactor(&mut self, outcome: s::RootOutcome) {
        finish_record(
            &mut self.cases.last_mut().unwrap().record,
            Role::I,
            &outcome,
        );
        if self.interactor_stderr_kill
            && outcome
                .stderr
                .as_ref()
                .is_some_and(|s| s.exceeded_at.is_some())
        {
            self.output_limit(Role::I);
        }
        if outcome_infrastructure(&outcome) {
            self.interrupt(true);
        }
        self.cases.last_mut().unwrap().interactor = RunRecord::Started(Box::new(outcome));
    }
    fn abort_transport(&mut self) {
        if let Some(transport) = &mut self.transport {
            if let Some((s, i)) = transport.abort_case() {
                if let Some(case) = self.cases.last_mut() {
                    case.solution_to_interactor = Some(s);
                    case.interactor_to_solution = Some(i);
                }
            }
        }
    }

    fn final_output_limit(&mut self) {
        if self
            .transport
            .as_ref()
            .is_some_and(|t| t.solution_exceeded())
        {
            self.output_limit(Role::S);
        }
    }

    fn output_limit(&mut self, role: Role) {
        if let Some(case) = self.cases.last_mut() {
            case.record.wakeup(vec![Fact::StopRequested {
                role,
                cause: StopCause::OwnLimit(OwnLimit::DialogueOutput),
            }]);
            if role == Role::S {
                self.lifecycle
                    .solution_failed()
                    .expect("final output belongs to the active case");
            }
        }
    }
}

fn valid_program(program: &s::ProgramSpec) -> bool {
    matches!(program.stdin, s::StdinSpec::Connected)
        && matches!(program.stdout, s::OutputSpec::Connected)
        && matches!(&program.stderr, s::OutputSpec::Capture(p) if !matches!(p.sink, s::Sink::Forward(_)))
}
async fn ready(root: &mut Option<Box<roots::Root>>) {
    match root {
        Some(root) => root.session_ready().await,
        None => std::future::pending().await,
    }
}
async fn step(transport: &mut Option<Transport>) -> std::io::Result<Step> {
    match transport {
        Some(t) => t.step().await,
        None => std::future::pending().await,
    }
}
async fn drain(transport: &mut Option<Transport>) -> std::io::Result<()> {
    match transport {
        Some(t) => t.drain_solution().await,
        None => std::future::pending().await,
    }
}
async fn observe(
    root: &mut roots::Root,
    wall: Duration,
    role: Role,
    record: &mut SessionRecord,
) -> bool {
    if record.exited(role) {
        return true;
    }
    match root.session_observe(wall).await {
        Ok(Some(status)) => {
            record.wakeup(vec![Fact::RootExited {
                role,
                status,
                provenance: record
                    .stop(role)
                    .map_or(Provenance::Natural, Provenance::Stopped),
                memory_limit: root.session_memory_limit(),
                cpu_limit: root.session_cpu_limit(),
            }]);
            true
        }
        Ok(None) => false,
        Err(error) => {
            infrastructure(record, InfrastructureKind::Supervisor, &error.to_string());
            false
        }
    }
}
fn stop(
    root: &mut roots::Root,
    record: &mut SessionRecord,
    role: Role,
    cause: StopCause,
    applied: &mut bool,
    offset: u64,
) {
    if *applied || record.exited(role) {
        return;
    }
    record.wakeup(vec![Fact::StopRequested { role, cause }]);
    // Ordering can retain an earlier cause (e.g. a dialogue limit).
    let cause = record
        .events()
        .iter()
        .find_map(|e| match e.fact {
            Fact::StopRequested { role: r, cause } if r == role => Some(cause),
            _ => None,
        })
        .expect("recorded stop");
    let trigger = match cause {
        StopCause::OwnLimit(OwnLimit::Wall) => Some(s::StopTrigger::WallDeadline),
        StopCause::OwnLimit(OwnLimit::Memory) => root
            .session_memory_sample()
            .map(|bytes| s::StopTrigger::MemorySampleLimit { bytes }),
        StopCause::OwnLimit(OwnLimit::DialogueOutput) => Some(s::StopTrigger::OutputBudget(
            root.session_output_budget().unwrap_or(s::Stream::Stdout),
        )),
        StopCause::Teardown(Teardown::Cancel) => Some(s::StopTrigger::Cancelled),
        _ => None,
    };
    if let Err(error) = root.session_stop(trigger, offset) {
        infrastructure(record, InfrastructureKind::Supervisor, &error.to_string());
    }
    *applied = true;
}
fn infrastructure(record: &mut SessionRecord, kind: InfrastructureKind, text: &str) {
    record.wakeup(vec![Fact::Infrastructure {
        detail: InfrastructureDetail::new(kind, text),
        suppressed: 0,
    }]);
}
fn outcome_infrastructure(outcome: &s::RootOutcome) -> bool {
    !outcome.errors.is_empty()
        || outcome.termination.cleanup != s::Cleanup::Confirmed
        || outcome
            .stderr
            .as_ref()
            .is_some_and(|s| s.has_infrastructure_loss())
}
fn outcome_failed(outcome: &s::RootOutcome) -> bool {
    !matches!(outcome.status, s::Termination::Exited { code: 0 })
        || outcome.stop_trigger.is_some() || outcome.cpu_limit.is_some()
        || outcome.notes.iter().any(|note| matches!(note, s::Note::OomKillObserved { count, oom } if *count > 0 && *oom > 0))
}
fn finish_record(record: &mut SessionRecord, role: Role, outcome: &s::RootOutcome) {
    if !record.exited(role) {
        record.wakeup(vec![Fact::RootExited { role, status: outcome.status,
            provenance: record.stop(role).map_or(Provenance::Natural, Provenance::Stopped),
            cpu_limit: outcome.cpu_limit,
            memory_limit: outcome.notes.iter().any(|note| matches!(note, s::Note::OomKillObserved { count, oom } if *count > 0 && *oom > 0)) }]);
    }
    record.wakeup(vec![Fact::CleanupResult {
        role,
        cleanup: outcome.termination.cleanup,
    }]);
    if outcome_infrastructure(outcome) {
        infrastructure(
            record,
            InfrastructureKind::Supervisor,
            "persistent root cleanup or capture failed",
        );
    }
}

#[cfg(test)]
mod tests;
