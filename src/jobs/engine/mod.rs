//! Ready-job execution and immutable in-memory reporting.
//!
//! [`Engine::new`] consumes the ready capability and fixes an ordered plan,
//! exposed by [`Engine::plan`] (plan index, stage, role, build dependency). A
//! test request uses only the ready job's frozen manifest. Iterations use the
//! validated target run or an already resolved stage; command iterations with
//! tests must form contiguous ranges in frozen-manifest order.
//!
//! Before [`Engine::run`], clone [`Engine::cancellation`] and optionally call
//! `events().subscribe()`; enable output chunks with
//! [`Engine::output_events`]. `run` takes an [`Executor`], a [`Persistence`]
//! service and [`PhaseHooks`], and returns an `Arc<FinalizedReport>` whose
//! data is reachable only through [`FinalizedReport::data`]. One creation
//! thread performs blocking run setup for the executor; cancellation may arrive
//! from any thread. The verdict lock covers admission, check arbitration,
//! per-test derivation, V and F, and is never held across execution, comparison
//! I/O, callbacks or settlement. Cancellation records intent only; it never
//! assigns a verdict.
//!
//! Event consumers drain [`EventReceiver::recv`] until it returns `None`, then
//! await [`EventReceiver::terminal`]. Sequence numbers start at zero and may
//! have gaps where events were dropped; closure, not `seq`, is the barrier.
//!
//! `JobPersistence` in `jobs::persist` supplies the disk-backed service;
//! construct it and start `SupervisorExecutor` before passing the ready job to
//! this engine.
//! `SupervisorExecutor` supports Linux and macOS. An executor must keep the
//! [`RunResources`] guard with the physical resources of the run (writers,
//! the root) until they are released, and file sinks add every successful
//! write to [`RunResources::retained_counter`]. Persistence owns the metadata
//! reservation of each queued artefact until its last write returns.
//!
//! [`PhaseHooks::fact`] receives the frozen primary verdict and a cancellation
//! cutoff: the first call reads intent under the verdict lock and later calls
//! return the same answer. [`PhaseHooks::hooks`] receives a start check that
//! reads the lock on every call; call it immediately before each hook start.
//! [`MemoryPersistence`] performs no writes and settles every reference as
//! unavailable, so the terminal event carries no report id. After F, S publishes
//! the immutable report once; `FinalizedReport::persistence` retains that result
//! separately from the frozen value and the terminal slot is then filled.

mod build_cache;
mod cancel;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod connected;
mod cwd;
mod debug;
mod events;
mod executor;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod interactive_job;
mod judge_files;
mod judging;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) use judging::display as test_display;
mod parallel;
mod persistence;
mod playback;
mod report_value;
mod role_builds;
mod spec;
pub mod stress;
mod testlib;
mod types;
pub(crate) mod warnings;

pub use cancel::*;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use connected::*;
pub use events::*;
pub use executor::*;
pub use persistence::*;
pub use report_value::*;
pub use types::*;

use std::fs;
use std::future::{Future, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, SystemTime};

use crate::build::{self, PlannedTarget, ValidatedBuild};
use crate::config::{CapPolicy, Comparator, Platform};
use crate::jobs::ReadyExecutionJob;
use crate::report::{
    self, BuildResult, CheckAdmission, Comparison, Coverage, ExecutionResult, InternalFailure,
    InternalLocus, Invariant, JobKind, JobVerdict, NotStartedReason, PostBuild, RunClass,
    SkipReason,
};
use crate::storage::budget::{JobBudget, Reservation};
use crate::storage::job::JobOwner;
use crate::tests_store::FrozenAnswer;

const METADATA: u64 = 1024 * 1024;
const MAX_EXECUTIONS: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanError {
    TooManyExecutions,
    InvalidIteration,
    BuildRequired,
    ReportSize,
}
impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid execution plan: {self:?}")
    }
}
impl std::error::Error for PlanError {}

/// Callback hooks for A and H. `cutoff` returns whether intent was set at its
/// first invocation; repeats return the same snapshot. `start` must be checked
/// separately immediately before each hook start, and returns a skip reason.
pub trait PhaseHooks {
    /// Phase A computes input evidence even for ineligible test jobs.
    fn fingerprints(&mut self) -> Option<([u8; 32], [u8; 32])> {
        None
    }
    /// Publication evidence is copied before hooks, settlement and closure.
    fn fact_evidence(&self) -> Option<(Fact, Vec<WireWarning>)> {
        None
    }
    fn fact<'a>(
        &'a mut self,
        _primary: JobVerdict,
        _cutoff: &'a mut dyn FnMut() -> bool,
    ) -> JobFuture<'a, ()> {
        Box::pin(async {})
    }
    fn hooks<'a>(
        &'a mut self,
        _primary: JobVerdict,
        _start: &'a dyn Fn() -> Option<SkipReason>,
    ) -> JobFuture<'a, ()> {
        Box::pin(async {})
    }
}
#[derive(Debug, Default)]
pub struct NoHooks;
impl PhaseHooks for NoHooks {}

/// Deterministic, feature-gated observation/failure points. They are outside
/// the verdict lock, allowing a harness to arrange cancellation on either side.
#[cfg(any(test, feature = "storage-test-hooks"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Point {
    BeforeAdmission(u32),
    PersistentEvidence(u32),
    PersistentEvidenceJoined(u32),
    PersistentTranscriptReserved(u32),
    StressIterationAdmit(u64),
    StressRunAdmit(stress::IterationRunId),
    StressRetire {
        iteration: u64,
        step: stress::RetirementStep,
    },
    StressRetired {
        iteration: u64,
        debug: stress::RetirementDebug,
    },
    StressRemove(stress::IterationRunId),
    StressPromote(u64),
    AfterAdmission(u32),
    #[cfg(feature = "storage-test-hooks")]
    BeforeRunMkdir(u32),
    #[cfg(feature = "storage-test-hooks")]
    BeforeRecipeCompletion(u32),
    #[cfg(feature = "storage-test-hooks")]
    BeforeCwdMeasure(u32),
    #[cfg(feature = "storage-test-hooks")]
    FileIo {
        execution: u32,
        point: &'static str,
        size: usize,
    },
    #[cfg(feature = "storage-test-hooks")]
    BeforeCwdClear(u32),
    BeforeCheck(u32),
    AfterCheckAdmission(u32),
    #[cfg(feature = "storage-test-hooks")]
    BeforeRecordEnqueue(u32),
    BeforeClass(u32),
    BeforeSummary(u32),
    BeforeTestVerdict(u32),
    AfterPrimaryFreeze,
    BeforeHookStart(u32),
    Settlement,
    Closure,
    BeforeSnapshot,
    AfterSnapshot,
}
#[cfg(any(test, feature = "storage-test-hooks"))]
type Observer = dyn Fn(Point) + Send + Sync;

#[derive(Debug)]
pub struct Engine<'probe> {
    iteration_progress: bool,
    test_jobs: u8,
    playback: Option<Box<playback::Request>>,
    submission: Option<Box<crate::submit::stage::State>>,
    ready: ReadyExecutionJob<'probe>,
    stress: Option<Box<stress::StressRequest>>,
    plan: Vec<PlannedExecution>,
    after_test: Vec<PlannedExecution>,
    disabled_hooks: Vec<Hook>,
    kind: JobKind,
    comparator: Option<Comparator>,
    report_shape: Option<report::wire::ReportShape>,
    file_io: Option<report::FileIo>,
    keep_going: bool,
    output_events: bool,
    capture_enabled: bool,
    run_fact: bool,
    seeded_tests: Vec<SeededTest>,
    cancel: CancelState,
    events: Events,
    progress: Option<crate::progress::ProgressQueue>,
    #[cfg(any(test, feature = "storage-test-hooks"))]
    observer: Option<Observation>,
}

#[cfg(any(test, feature = "storage-test-hooks"))]
#[derive(Clone)]
pub(crate) struct Observation(pub(crate) Arc<Observer>);
#[cfg(any(test, feature = "storage-test-hooks"))]
impl std::fmt::Debug for Observation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Observation")
    }
}

impl<'probe> Engine<'probe> {
    pub fn new(
        ready: impl Into<ReadyExecutionJob<'probe>>,
        request: JobRequest,
    ) -> Result<Self, PlanError> {
        let ready = ready.into();
        let cancel = CancelState::at(ready.started);
        Self::with_cancellation(ready, request, cancel)
    }

    /// Use the invocation state installed before registration, preserving any
    /// cancellation received during admission or capture.
    pub fn with_cancellation(
        ready: impl Into<ReadyExecutionJob<'probe>>,
        request: JobRequest,
        mut cancel: CancelState,
    ) -> Result<Self, PlanError> {
        // Report timing runs from admission (step 1) to F, as in `new`; the
        // shared verdict state and token are those installed earlier.
        let ready = ready.into();
        cancel.start = ready.started;
        let mut plan = Vec::new();
        let has_build = matches!(&ready.planned_target, Some(PlannedTarget::Build(_)));
        let (kind, comparator, keep_going, needs_build) = match &request {
            JobRequest::Build => (JobKind::Build, None, true, true),
            JobRequest::Test { comparator } => {
                (JobKind::Test, Some(comparator.clone()), true, true)
            }
            JobRequest::Iterations {
                kind,
                keep_going,
                needs_build,
                ..
            } => (kind.job_kind(), None, *keep_going, *needs_build),
        };
        let primary_count = match &request {
            JobRequest::Build => 0,
            JobRequest::Test { .. } => ready.manifest.entries().len(),
            JobRequest::Iterations { iterations, .. } => iterations.len(),
        };
        if primary_count.saturating_add(usize::from(has_build && needs_build)) > MAX_EXECUTIONS {
            return Err(PlanError::TooManyExecutions);
        }
        if has_build && needs_build {
            plan.push(PlannedExecution {
                index: 0,
                stage: Stage::Build,
                role: Role::Build,
                depends_on_build: false,
                recipe: Recipe::TargetRun,
                stdin: None,
                test: None,
            });
        }
        match request {
            JobRequest::Build => {}
            JobRequest::Test { .. } => {
                for test in ready.manifest.entries() {
                    plan.push(PlannedExecution {
                        index: plan.len() as u32,
                        stage: Stage::Run,
                        role: Role::Test {
                            test: test.id.to_string(),
                        },
                        depends_on_build: has_build,
                        recipe: Recipe::TargetRun,
                        stdin: Some(test.input.path.clone()),
                        test: Some(test.clone()),
                    });
                }
            }
            JobRequest::Iterations {
                kind, iterations, ..
            } => {
                for iteration in iterations {
                    let stage = match (&kind, &iteration.role) {
                        (CommandKind::Cmd, Role::Command { iteration, .. }) if *iteration > 0 => {
                            Stage::Command
                        }
                        (CommandKind::Run, Role::Raw) => Stage::Run,
                        (CommandKind::Run, Role::Interactor { .. }) => Stage::Interactor,
                        (CommandKind::Submit, Role::SubmitProbe) => Stage::SubmitProbe,
                        (CommandKind::Submit, Role::Submit) => Stage::Submit,
                        (CommandKind::Hook, Role::Hook { name, trigger })
                            if crate::names::Identifier::new(name.clone()).is_ok()
                                && matches!(trigger.as_str(), "on_switch" | "after_test") =>
                        {
                            Stage::Hook
                        }
                        _ => return Err(PlanError::InvalidIteration),
                    };
                    if has_build
                        && !needs_build
                        && (iteration.depends_on_build
                            || matches!(&iteration.recipe, Recipe::TargetRun))
                    {
                        return Err(PlanError::BuildRequired);
                    }
                    let test = match &iteration.role {
                        Role::Command { test: Some(id), .. } => Some(
                            ready
                                .manifest
                                .entries()
                                .iter()
                                .find(|test| test.id.as_str() == id)
                                .ok_or(PlanError::InvalidIteration)?
                                .clone(),
                        ),
                        _ => None,
                    };
                    plan.push(PlannedExecution {
                        index: plan.len() as u32,
                        stage,
                        role: iteration.role,
                        depends_on_build: has_build
                            && (iteration.depends_on_build
                                || matches!(&iteration.recipe, Recipe::TargetRun)),
                        recipe: iteration.recipe,
                        stdin: iteration.stdin,
                        test,
                    });
                }
            }
        }
        let report_shape = if let Some(judging) = &ready.judging {
            if kind != JobKind::Test {
                return Err(PlanError::InvalidIteration);
            }
            plan = role_builds::plan(judging, &ready.manifest)?;
            Some(judging.plan.shape)
        } else {
            None
        };
        let mut previous_test = None;
        for execution in &plan {
            if let Some(test) = &execution.test {
                let position = ready
                    .manifest
                    .entries()
                    .iter()
                    .position(|entry| entry == test)
                    .expect("frozen test");
                if previous_test.is_some_and(|previous| position < previous) {
                    return Err(PlanError::InvalidIteration);
                }
                previous_test = Some(position);
            } else if execution.stage != Stage::Build && previous_test.is_some() {
                return Err(PlanError::InvalidIteration);
            }
        }
        if plan.len() > MAX_EXECUTIONS {
            return Err(PlanError::TooManyExecutions);
        }
        let engine = Self {
            iteration_progress: true,
            playback: None,
            submission: None,
            ready,
            stress: None,
            plan,
            after_test: Vec::new(),
            disabled_hooks: Vec::new(),
            kind,
            comparator,
            report_shape,
            file_io: None,
            keep_going,
            output_events: false,
            capture_enabled: needs_build || kind == JobKind::Run,
            run_fact: true,
            seeded_tests: Vec::new(),
            cancel,
            events: Events::new(),
            progress: None,
            test_jobs: 1,
            #[cfg(any(test, feature = "storage-test-hooks"))]
            observer: None,
        };
        // A judged plan must fit the report reservation held since planning.
        if engine.ready.judging.is_some() {
            engine.validate_report_reservation()?;
        }
        Ok(engine)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn submission(
        mut self,
        state: Box<crate::submit::stage::State>,
        prefix: Vec<Iteration>,
    ) -> Result<Self, PlanError> {
        if state.report.test_check.is_some() {
            let count = prefix.len() as u32;
            if self.ready.judging.is_none() {
                for planned in &mut self.plan {
                    planned.index += count;
                }
            }
            let mut plan = Vec::with_capacity(prefix.len() + self.plan.len());
            for iteration in prefix {
                let stage = match iteration.role {
                    Role::SubmitProbe => Stage::SubmitProbe,
                    Role::Submit => Stage::Submit,
                    _ => return Err(PlanError::InvalidIteration),
                };
                plan.push(PlannedExecution {
                    index: plan.len() as u32,
                    stage,
                    role: iteration.role,
                    recipe: iteration.recipe,
                    stdin: None,
                    depends_on_build: false,
                    test: None,
                });
            }
            plan.append(&mut self.plan);
            self.plan = plan;
        }
        if self.plan.len() > MAX_EXECUTIONS {
            return Err(PlanError::TooManyExecutions);
        }
        self.kind = JobKind::Submit;
        self.capture_enabled = true;
        if let Some(target) = self
            .ready
            .target
            .as_ref()
            .filter(|t| t.output_only.is_some())
        {
            self.comparator = Some(target.compare.value.clone());
        }
        self.submission = Some(state);
        self.validate_report_reservation()?;
        Ok(self)
    }

    pub(crate) fn transcript_playback(
        mut self,
        source: Box<crate::storage::transcripts::Source>,
        eager: bool,
        kind: JobKind,
    ) -> Self {
        self.kind = kind;
        self.run_fact = false;
        self.playback = Some(Box::new(playback::Request { source, eager }));
        self
    }

    /// Install one recorded input per selected occurrence.
    pub(crate) fn seeded_tests(mut self, tests: Vec<SeededTest>) -> Self {
        self.seeded_tests = tests;
        self
    }

    /// Declared-solution and seeded jobs publish no run fact (report §4.9).
    pub(crate) fn without_run_fact(mut self) -> Self {
        self.run_fact = false;
        self
    }

    /// Attach already prepared hooks to phase H, sharing this job's resources.
    pub fn after_test(mut self, iterations: Vec<Iteration>) -> Result<Self, PlanError> {
        if self.kind != JobKind::Test {
            return Err(PlanError::InvalidIteration);
        }
        if self
            .plan
            .len()
            .saturating_add(self.after_test.len())
            .saturating_add(iterations.len())
            > MAX_EXECUTIONS
        {
            return Err(PlanError::TooManyExecutions);
        }
        for iteration in iterations {
            if !matches!(&iteration.role, Role::Hook { name, trigger }
                if crate::names::Identifier::new(name.clone()).is_ok() && trigger == "after_test")
                || iteration.depends_on_build
                || iteration.stdin.is_some()
                || !matches!(&iteration.recipe, Recipe::Resolved(_))
            {
                return Err(PlanError::InvalidIteration);
            }
            self.after_test.push(PlannedExecution {
                index: (self.plan.len() + self.after_test.len()) as u32,
                stage: Stage::Hook,
                role: iteration.role,
                recipe: iteration.recipe,
                depends_on_build: false,
                stdin: None,
                test: None,
            });
        }
        self.validate_report_reservation()?;
        Ok(self)
    }

    /// Apply the declaration only to this test job's solution runs.
    /// Without a declaration this changes nothing (other job kinds pass `None`).
    pub fn file_io(mut self, io: Option<report::FileIo>) -> Result<Self, PlanError> {
        let Some(io) = io else {
            return Ok(self);
        };
        if self.kind != JobKind::Test {
            return Err(PlanError::InvalidIteration);
        }
        let mut shape = self.report_shape.unwrap_or_default();
        shape.output_file = io.output.is_some();
        self.report_shape = Some(shape);
        // The post-run cwd/ step removes the I/O scratch, so it always runs.
        self.ready.cwd_bytes.get_or_insert(u64::MAX);
        self.file_io = Some(io);
        self.validate_report_reservation()?;
        Ok(self)
    }

    /// Future judging/I/O planners supply the frozen shape before admission.
    pub fn report_shape(mut self, shape: report::wire::ReportShape) -> Result<Self, PlanError> {
        if self.kind != JobKind::Test {
            return Err(PlanError::InvalidIteration);
        }
        if self
            .ready
            .judging
            .as_ref()
            .is_some_and(|j| j.plan.shape != shape)
        {
            return Err(PlanError::InvalidIteration);
        }
        self.report_shape = Some(shape);
        self.validate_report_reservation()?;
        Ok(self)
    }

    fn validate_report_reservation(&self) -> Result<(), PlanError> {
        let (tests, aggregates) =
            report_populations(self.kind, &self.plan, self.ready.manifest.entries().len());
        let bytes = report::wire::report_reservation(
            self.plan.len() + self.after_test.len(),
            tests,
            aggregates,
            self.report_shape,
        )
        .map_err(|_| PlanError::ReportSize)?;
        if self
            .ready
            .judging
            .as_ref()
            .is_some_and(|j| bytes > j.report_reservation.bytes())
        {
            return Err(PlanError::ReportSize);
        }
        Ok(())
    }

    pub fn disabled_hooks(
        mut self,
        names: Vec<String>,
        trigger: &'static str,
        reason: &'static str,
    ) -> Self {
        self.disabled_hooks = names
            .into_iter()
            .map(|name| Hook {
                name,
                trigger,
                execution: None,
                outcome: HookResult::NotPlanned { reason },
            })
            .collect();
        self
    }

    /// Invocation-only throughput policy; other job kinds remain sequential.
    pub fn test_jobs(mut self, jobs: u8) -> Self {
        assert!((1..=4).contains(&jobs));
        assert!(jobs == 1 || self.kind == JobKind::Test);
        self.test_jobs = jobs;
        self
    }

    /// Attach the invocation's stderr queue before running. It is closed at E.
    pub fn progress(mut self, progress: crate::progress::ProgressQueue) -> Self {
        progress.planned_tests(self.ready.manifest.entries().len());
        self.progress = Some(progress);
        self
    }

    /// Control human stress iteration notices independently of results/events.
    pub fn iteration_progress(mut self, enabled: bool) -> Self {
        self.iteration_progress = enabled;
        self
    }

    pub fn plan(&self) -> &[PlannedExecution] {
        &self.plan
    }
    pub fn kind(&self) -> JobKind {
        self.kind
    }

    pub fn cancellation(&self) -> CancelState {
        self.cancel.clone()
    }
    pub fn events(&self) -> Events {
        self.events.clone()
    }
    pub fn output_events(mut self, enabled: bool) -> Self {
        self.output_events = enabled;
        self
    }
    #[cfg(any(test, feature = "storage-test-hooks"))]
    pub fn observe(mut self, observer: impl Fn(Point) + Send + Sync + 'static) -> Self {
        self.observer = Some(Observation(Arc::new(observer)));
        self
    }

    /// Run P, V, A/H, W, E, F and S. Panics in executor futures, derivations,
    /// comparisons and extension callbacks become explicit internal evidence.
    pub async fn run(
        self,
        executor: &mut dyn Executor,
        persistence: &mut dyn Persistence,
        hooks: &mut dyn PhaseHooks,
    ) -> Arc<FinalizedReport> {
        // The job state machine's future is large; keep it on the heap so
        // callers on small thread stacks (test threads, runtime workers) do
        // not overflow.
        Box::pin(self.run_phases(executor, persistence, hooks, &mut stress::NoRetirementHooks))
            .await
    }

    async fn run_phases(
        self,
        executor: &mut dyn Executor,
        persistence: &mut dyn Persistence,
        hooks: &mut dyn PhaseHooks,
        retirement: &mut dyn stress::RetirementHooks,
    ) -> Arc<FinalizedReport> {
        let Self {
            iteration_progress,
            test_jobs,
            playback,
            mut submission,
            mut ready,
            stress,
            plan,
            after_test,
            disabled_hooks,
            kind,
            comparator,
            report_shape,
            file_io,
            keep_going,
            output_events,
            capture_enabled,
            run_fact,
            seeded_tests: _seeded_tests,
            cancel,
            events,
            progress,
            #[cfg(any(test, feature = "storage-test-hooks"))]
            observer,
        } = self;
        let started_at = ready.started_at;
        let mut warnings = warnings::admission(&ready.prune_report);
        let mut details = report_details(&ready, capture_enabled, comparator.clone(), kind);
        if !run_fact {
            details.fact = None;
        }
        details.replay = playback.as_ref().map(|p| {
            Box::new(report::TranscriptReplay::pending(
                &p.source,
                p.eager,
                plan.iter()
                    .find(|p| matches!(p.role, Role::Raw | Role::Interactor { .. }))
                    .expect("playback run")
                    .index,
            ))
        });
        if let Some(playback) = &playback {
            if let crate::storage::transcripts::Origin::Failure { seed, .. } =
                playback.source.origin
                && playback.source.interactor.is_none()
            {
                let mut stress =
                    stress::StressReport::new(stress::Schedule::Replay { iteration: 0, seed });
                stress.interactive = true;
                stress.stop.reason = stress::StopReason::Replay;
                details.stress = Some(Box::new(stress));
            }
        }
        details.shape = report_shape;
        if let Some(target) = &mut details.target {
            target.io = file_io.clone();
        }
        for role in &details.roles {
            if let Some(detail) = role.header_warning() {
                details.warnings.push(WireWarning {
                    kind: WarningKind::TestlibHeader {
                        role: role.role,
                        detail,
                    },
                    message: format!(
                        "{}: testlib header candidate provenance: {}",
                        role.role.wire_token(),
                        match detail {
                            report::TestlibHeaderDetail::NotIdentified => "not_identified",
                            report::TestlibHeaderDetail::NotPinned => "not_pinned",
                            report::TestlibHeaderDetail::Declared => "declared",
                        }
                    ),
                });
            }
        }
        if let Some(Hook {
            outcome: HookResult::NotPlanned { reason },
            ..
        }) = disabled_hooks.first()
        {
            details.warnings.push(WireWarning {
                kind: WarningKind::HooksDisabled { reason },
                message: format!("hooks_disabled: {reason}"),
            });
        }
        details.hooks = disabled_hooks;
        if kind == JobKind::Stress {
            let early = std::mem::take(&mut details.warnings);
            warnings::fold(&mut details, &mut warnings);
            for warning in early {
                warnings::push(&mut details, warning);
            }
        }
        let mut target = TargetState {
            pending: None,
            free: None,
            validated: None,
        };
        match ready.planned_target.take() {
            Some(PlannedTarget::Build(pending)) => target.pending = Some(Box::new(pending)),
            Some(PlannedTarget::BuildFree(free)) => target.free = Some(free),
            None => {}
        }
        let mut judging = ready.judging.take();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let interactive_config = judging
            .as_ref()
            .filter(|j| j.plan.shape.interactive)
            .map(|j| j.check.clone());
        let mut role_targets: Vec<_> = judging.as_mut().map_or_else(Vec::new, |judging| {
            judging
                .roles
                .iter_mut()
                .map(|role| {
                    (
                        judging
                            .plan
                            .executions
                            .iter()
                            .find(|e| {
                                e.role
                                    == crate::jobs::plan::ExecutionRole::RoleBuild(
                                        role.captured.role,
                                    )
                                    && e.name == role.captured.name
                            })
                            .map(|e| e.index),
                        TargetState {
                            pending: role.pending_build.take(),
                            free: None,
                            validated: None,
                        },
                    )
                })
                .collect()
        });
        let mut staged: std::collections::BTreeMap<_, _> = judging
            .as_ref()
            .into_iter()
            .flat_map(|j| &j.roles)
            .flat_map(|r| &r.runs)
            .map(|r| (r.execution, r.staged.clone()))
            .collect();
        if let Some(judging) = &judging {
            // Pass 2 immediately follows its input's producer (pass 1 or bridge).
            for pair in judging
                .plan
                .executions
                .windows(2)
                .filter(|pair| pair[1].role == crate::jobs::plan::ExecutionRole::Pass(2))
            {
                let (predecessor, pass2) = (&pair[0], &pair[1]);
                assert_eq!(predecessor.test, pass2.test, "pass 2 predecessor");
                staged.insert(
                    pass2.index,
                    vec![crate::jobs::roles::StagedFile::pass_input(
                        &pass2.layout.dir,
                        Some(predecessor.layout.stdout.clone()),
                        None,
                    )],
                );
            }
        }
        let mut testlib: std::collections::BTreeMap<_, _> = judging
            .as_ref()
            .into_iter()
            .flat_map(|j| {
                let scoring = j.check.report_config().scoring;
                j.roles
                    .iter()
                    .filter(|role| {
                        matches!(
                            role.captured.role,
                            report::RoleName::Checker | report::RoleName::Bridge
                        ) && role.captured.spec.profile.value == report::JudgeProfile::Testlib
                    })
                    .flat_map(move |role| {
                        role.runs.iter().map(move |run| {
                            (
                                run.execution,
                                if role.captured.role == report::RoleName::Bridge {
                                    report::Scoring::PassFail
                                } else {
                                    scoring
                                },
                            )
                        })
                    })
            })
            .collect();
        if let Some(i) = playback.as_ref().and_then(|p| p.source.interactor.as_ref()) {
            let index = details.replay.as_ref().expect("playback report").execution;
            let cwd = crate::jobs::plan::RunLayout::new(&ready.dir, index as usize).cwd;
            let frozen = ready.dir.join("inputs/playback");
            let mut files = vec![
                crate::jobs::roles::StagedFile {
                    source: None,
                    destination: cwd.join("tout"),
                    bytes: None,
                },
                crate::jobs::roles::StagedFile {
                    source: Some(frozen.join("input")),
                    destination: cwd.join("input"),
                    bytes: None,
                },
                crate::jobs::roles::StagedFile {
                    source: i.answer.as_ref().map(|_| frozen.join("answer")),
                    destination: cwd.join("answer"),
                    bytes: None,
                },
            ];
            files.extend(
                i.assets
                    .iter()
                    .map(|(name, _)| crate::jobs::roles::StagedFile {
                        source: Some(frozen.join("assets").join(name)),
                        destination: cwd.join(name),
                        bytes: None,
                    }),
            );
            staged.insert(index, files);
            if i.settings
                .as_ref()
                .expect("current interactor settings")
                .profile
                .value
                == report::JudgeProfile::Testlib
            {
                testlib.insert(index, i.scoring);
            }
        }
        let context = Context {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            judge_local_deadline_ms: ready
                .target
                .as_ref()
                .and_then(|t| t.judge_limits.as_ref())
                .filter(|p| p.enforced_deadline_ms.is_some())
                .and_then(|p| p.local_deadline_ms),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            playback: playback.as_deref(),
            playback_observation: Default::default(),
            cache_hits: Default::default(),
            file_io: file_io.as_ref(),
            testlib: &testlib,
            staged: &staged,
            runs: std::cell::RefCell::new(std::collections::BTreeMap::new()),
            frozen_outputs: Default::default(),
            external_setup_failed: Default::default(),
            dir: &ready.dir,
            workspace: &ready.workspace,
            problem: ready.problem.as_ref(),
            job_id: ready.id.as_str(),
            sequence: &ready.sequence,
            owner: &ready.owner,
            budget: &ready.budget,
            platform: ready.platform,
            cancel: &cancel,
            events: &events,
            output_events,
            progress: progress.clone(),
            cwd_bytes: ready.cwd_bytes,
            cwd_walker: Arc::new(if test_jobs > 1 {
                cwd::Walker::parallel()
            } else {
                cwd::Walker::default()
            }),
            parallel: (test_jobs > 1).then(parallel::State::default),
            #[cfg(any(test, feature = "storage-test-hooks"))]
            observer: observer.as_ref(),
        };
        events.offer(EventPayload::JobStarted {
            job: ready.id.clone(),
            kind,
            sequence: ready.sequence.clone(),
        });
        let mut executions = Vec::with_capacity(plan.len() + after_test.len());
        let mut tests = Vec::new();
        let mut build = None;
        let mut cache_hits = std::collections::BTreeSet::new();
        let mut cache_used = false;
        let submitted = ready
            .capture_report
            .as_ref()
            .map_or(&[][..], |c| c.outputs.as_slice());
        let submitted_by_test: std::collections::BTreeMap<_, _> = submitted
            .iter()
            .enumerate()
            .map(|(ordinal, output)| (output.test.as_str(), (ordinal, output)))
            .collect();
        // Capture stops at its first I/O failure; later observations only
        // carry the closed-admission marker.
        let capture_failure = submitted
            .iter()
            .position(|output| matches!(output.state, report::SubmittedOutput::IoError { .. }));
        let mut admission_closed = false;
        let mut admission_closed_from_test = None;
        let mut stopped = false;
        let mut builds_succeeded = true;
        // Reserve report + replacement temporary before admitting any run.
        let (planned_tests, planned_aggregates) =
            report_populations(kind, &plan, ready.manifest.entries().len());
        let judged = judging.is_some();
        let score_groups = judging
            .as_ref()
            .filter(|j| j.check.grouped())
            .map(|j| j.check.resolved_groups.clone());
        let role_build_names: std::collections::BTreeMap<_, _> = judging
            .as_ref()
            .into_iter()
            .flat_map(|j| &j.plan.executions)
            .filter(|e| matches!(e.role, crate::jobs::plan::ExecutionRole::RoleBuild(_)))
            .map(|e| (e.index, e.name.clone()))
            .collect();
        let report_reservation = if let Some(judging) = judging.take() {
            Some(judging.report_reservation)
        } else if kind == JobKind::Stress {
            ready
                .budget
                .reserve(2 * stress::STRESS_REPORT_BOUND as u64)
                .ok()
        } else {
            report::wire::report_reservation(
                plan.len() + after_test.len(),
                planned_tests,
                planned_aggregates,
                report_shape,
            )
            .ok()
            .and_then(|bytes| {
                ready
                    .budget
                    .reserve(
                        bytes
                            + if kind == JobKind::Submit {
                                2 * report::wire::SUBMIT_HEADER_ALLOWANCE as u64
                            } else {
                                0
                            },
                    )
                    .ok()
            })
        };
        let report_refused = report_reservation.is_none();
        let planned_count = (plan.len() + after_test.len()) as u32;
        persistence.configure(
            if kind == JobKind::Stress && playback.is_none() {
                6 + 10 * 21
            } else {
                planned_count
            },
            cancel.token(),
        );
        let mut generated: Vec<_> = plan
            .iter()
            .filter_map(|p| match &p.recipe {
                Recipe::Deferred(stage) => Some((p.role.clone(), stage.as_ref().clone())),
                _ => None,
            })
            .collect();
        if let Some(request) = &stress {
            generated.extend(request.generated());
        }
        if test_jobs > 1 {
            let mut indices = std::collections::BTreeMap::new();
            for item in &plan {
                if let Some(test) = &item.test {
                    indices.entry(test.id.to_string()).or_insert(item.index);
                }
            }
            cancel.lock().internal_plan = Some(indices);
        }
        let mut artifact_runs = 0_u32;
        let mut plan = plan.into_iter().peekable();
        let mut retry_planned = None;
        let mut identity_retries = 0_u8;
        while let Some(planned) = retry_planned.take().or_else(|| plan.next()) {
            if test_jobs > 1 && planned.test.is_some() {
                // Only the contiguous test items run in parallel; trailing
                // after_test hooks continue through this loop afterwards.
                let mut remaining = vec![planned];
                while let Some(next) = plan.next_if(|p| p.test.is_some()) {
                    remaining.push(next);
                }
                Box::pin(parallel::run(
                    &context,
                    remaining,
                    test_jobs,
                    &target,
                    &mut *executor,
                    &mut *persistence,
                    &ready,
                    &mut details,
                    &mut executions,
                    &mut tests,
                    comparator.as_ref().expect("test comparator"),
                    judged,
                    builds_succeeded,
                    report_refused,
                    &mut admission_closed,
                    &mut admission_closed_from_test,
                    &_seeded_tests,
                    planned_count,
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    interactive_config.as_deref(),
                ))
                .await;
                continue;
            }
            if kind == JobKind::Cmd && executions.len() == 1 {
                crate::storage::crash::barrier("command.between_iterations");
            }
            let capture_closed = planned.test.as_ref().is_some_and(|test| {
                capture_failure.is_some_and(|failure| {
                    submitted_by_test
                        .get(test.id.as_str())
                        .is_none_or(|(ordinal, _)| *ordinal >= failure)
                })
            });
            let earlier_retention_refusal = admission_closed || capture_closed;
            #[cfg(any(test, feature = "storage-test-hooks"))]
            context.phase_point(Point::BeforeAdmission(planned.index));
            if kind == JobKind::Submit
                && matches!(planned.stage, Stage::SubmitProbe | Stage::Submit)
            {
                crate::storage::crash::barrier(if planned.stage == Stage::SubmitProbe {
                    "submit.before_probe"
                } else {
                    "submit.before_stage"
                });
            }
            let active_target = match planned.role {
                Role::RoleBuild { .. } => {
                    &mut role_targets
                        .iter_mut()
                        .find(|(index, _)| *index == Some(planned.index))
                        .expect("prepared role build")
                        .1
                }
                _ => &mut target,
            };
            let input_not_validated = judging::input_not_validated(&planned, &executions);
            let checker_not_eligible = if ready
                .target
                .as_ref()
                .is_some_and(|t| t.output_only.is_some())
            {
                matches!(planned.role, Role::Checker { .. })
                    && planned.test.as_ref().is_some_and(|test| {
                        submitted_by_test
                            .get(test.id.as_str())
                            .is_none_or(|(_, output)| {
                                !matches!(output.state, report::SubmittedOutput::Captured { .. })
                            })
                    })
            } else {
                judging::checker_not_eligible(
                    &planned,
                    &executions,
                    file_io.as_ref().is_some_and(|io| io.output.is_some()),
                )
            };
            // Report §2.1 order: cancelled, build_not_succeeded, admission_closed.
            let skip = if cancel.lock().intent.is_some() {
                Some(SkipReason::Cancelled)
            } else if submission
                .as_ref()
                .is_some_and(|state| state.blocks(planned.stage))
            {
                Some(SkipReason::SubmitNotSucceeded)
            } else if planned.depends_on_build && !builds_succeeded {
                Some(SkipReason::BuildNotSucceeded)
            } else if earlier_retention_refusal {
                Some(SkipReason::AdmissionClosed)
            } else if input_not_validated {
                Some(SkipReason::InputNotValidated)
            } else if checker_not_eligible {
                Some(SkipReason::NotEligible)
            } else if stopped {
                Some(SkipReason::StopPolicy)
            } else {
                None
            };
            // Both ordinary runs and connected sessions need the artifact in D.
            if skip.is_none() && !matches!(planned.stage, Stage::SubmitProbe | Stage::Submit) {
                if let Some(state) = submission.as_mut() {
                    let setup_failed = state.prepare_external(&ready);
                    context.external_setup_failed.set(setup_failed);
                    // Preserve the first execution's Setup record; close later admission.
                    admission_closed |= setup_failed.is_some();
                    if matches!(planned.role, Role::Test { .. } | Role::Pass { .. }) {
                        artifact_runs += 1;
                        crate::storage::crash::barrier(&format!(
                            "submit.test_started#{artifact_runs}"
                        ));
                    }
                }
            }
            let mut cache_attempt = None;
            let mut cache_provenance = None;
            let mut cached_copy = None;
            let mut cached_stage = None;
            if ready.cache_policy.enabled
                && planned.stage == Stage::Build
                && skip.is_none()
                && !report_refused
            {
                let pending = active_target.pending.as_ref().expect("prepared build");
                let consumers = generated
                    .iter()
                    .filter(|(_, stage)| stage.uses_output_root(pending.output_root()))
                    .map(|(_, stage)| stage.clone())
                    .collect();
                let cache_plan =
                    Box::new(build::cache::Plan::from(pending.as_ref()).with_consumers(consumers));
                let cache_workspace = ready.workspace.clone();
                let cache_policy = ready.cache_policy.clone();
                let cache_budget = ready.budget.clone();
                let cache_cancel = cancel.token();
                let decision = Box::pin(build_cache::work(
                    executor,
                    ready.owner.clone(),
                    move || {
                        build::cache::begin(
                            &cache_plan,
                            &cache_workspace,
                            &cache_policy,
                            &cache_budget,
                            output_events,
                            &cache_cancel,
                        )
                    },
                ))
                .await
                .unwrap_or_else(|_| {
                    Err(crate::storage::build_cache::StoreError::Io(
                        std::io::Error::other("cache worker unavailable"),
                    ))
                });
                match decision {
                    Ok(build::cache::Decision::Skip(reason)) => {
                        if let Some(reason) = reason {
                            build_cache::warning(
                                &mut details,
                                "uncacheable",
                                None,
                                format!("build cache ineligible: {reason}"),
                            );
                        }
                    }
                    Ok(build::cache::Decision::Hit(attempt, copy, stage)) => {
                        cache_used = true;
                        cache_provenance = Some(report::BuildCache {
                            hit: true,
                            key: attempt.guard.key().into(),
                            source_job: Some(copy.manifest.source_job.clone()),
                        });
                        cached_copy = Some(copy);
                        cached_stage = Some(stage);
                        cache_attempt = Some(attempt);
                    }
                    Ok(build::cache::Decision::Miss(attempt, reason)) => {
                        cache_used = true;
                        let key = attempt.guard.key().to_owned();
                        if reason == crate::storage::build_cache::MissReason::Corrupt {
                            build_cache::warning(
                                &mut details,
                                "corrupt",
                                Some(key.clone()),
                                "corrupt build cache entry removed",
                            );
                        }
                        if reason == crate::storage::build_cache::MissReason::Io {
                            build_cache::warning(
                                &mut details,
                                "io",
                                Some(key),
                                "build cache read failed; building in the job",
                            );
                        } else {
                            cache_provenance = Some(report::BuildCache {
                                hit: false,
                                key,
                                source_job: None,
                            });
                            cache_attempt = Some(attempt);
                        }
                    }
                    Err(error) => {
                        cache_used = true;
                        if matches!(
                            error,
                            crate::storage::build_cache::StoreError::Destination(_)
                        ) {
                            context.external_setup_failed.set(Some(0));
                        } else if !matches!(
                            error,
                            crate::storage::build_cache::StoreError::Cancelled
                        ) {
                            build_cache::warning(
                                &mut details,
                                build_cache::error_reason(&error),
                                None,
                                format!("build cache unavailable: {error}"),
                            );
                        }
                    }
                }
            }
            if let Some(copy) = cached_copy {
                let attempt = cache_attempt.take().expect("hit pin");
                let pending = active_target.pending.take().expect("prepared build");
                let id = pending.id().clone();
                let output_root = pending.output_root().to_owned();
                let artifact_count = pending.required_outputs().len();
                let artifacts = pending
                    .required_outputs()
                    .iter()
                    .filter_map(|path| {
                        path.strip_prefix(&output_root)
                            .ok()
                            .map(|path| path.as_os_str().to_owned())
                    })
                    .take(16)
                    .collect();
                let validated = pending.accept_cache_hit(*cached_stage.expect("validated hit"));
                active_target.validated = Some(validated);
                attempt.commit_copy(copy.manifest.artifact.bytes());
                if let Err(error) = attempt.guard.mark_used(
                    report::wire::timestamp(SystemTime::now()).expect("current timestamp"),
                ) {
                    build_cache::warning(
                        &mut details,
                        "io",
                        Some(attempt.guard.key().into()),
                        format!("build cache usage update failed: {error}"),
                    );
                }
                let built = BuildReport {
                    execution: None,
                    cache: cache_provenance,
                    artifact_digest: Some(report::ArtifactDigest::from(&copy.manifest.artifact)),
                    build_id: Some(id),
                    output_root: Some(output_root),
                    result: BuildResult::Succeeded,
                    artifacts,
                };
                if let Role::RoleBuild { role } = planned.role {
                    details
                        .roles
                        .iter_mut()
                        .find(|r| {
                            r.role == role && role_build_names.get(&planned.index) == Some(&r.name)
                        })
                        .expect("role report")
                        .build = Some(role_builds::report(built, artifact_count));
                } else {
                    build = Some(built);
                }
                cache_hits.insert(planned.index);
                context.cache_hits.set(cache_hits.len() as u32);
                executions.push(skipped(planned, SkipReason::BuildNotSucceeded));
                continue;
            }
            let mut cache_scratch_charge = None;
            let mut cache_work = None;
            let mut compiler_changed = false;
            if let Some(attempt) = &cache_attempt {
                match attempt.guard.fresh_work_tree().and_then(|work| {
                    cache_scratch_charge = Some(attempt.prepare(
                        active_target.pending.as_mut().expect("prepared build"),
                        &work,
                        &ready.budget,
                        &cancel.token(),
                    )?);
                    if !attempt
                        .unchanged(active_target.pending.as_ref().expect("prepared build"))?
                    {
                        compiler_changed = true;
                        return Err(crate::storage::build_cache::StoreError::Io(
                            std::io::Error::other("build executable changed"),
                        ));
                    }
                    Ok(work)
                }) {
                    Ok(work) => cache_work = Some(work),
                    Err(error) => {
                        if let Some(charge) = &mut cache_scratch_charge {
                            let removed = attempt
                                .recipe
                                .render(&[crate::storage::build_cache::Part::WorkRoot])
                                .ok()
                                .is_some_and(|root| {
                                    matches!(
                                        std::fs::symlink_metadata(std::path::PathBuf::from(root)),
                                        Err(error) if error.kind() == std::io::ErrorKind::NotFound
                                    )
                                });
                            if !removed {
                                let bytes = charge.bytes();
                                let _ = charge.commit(bytes);
                            }
                        }
                        active_target
                            .pending
                            .as_mut()
                            .expect("prepared build")
                            .producer = None;
                        cache_provenance = None;
                        if !compiler_changed {
                            build_cache::warning(
                                &mut details,
                                build_cache::error_reason(&error),
                                Some(attempt.guard.key().into()),
                                format!("stable build preparation failed: {error}"),
                            );
                        }
                    }
                }
            }
            if compiler_changed {
                drop(cache_work);
                drop(cache_scratch_charge);
                drop(cache_attempt);
                if identity_retries < 3 {
                    identity_retries += 1;
                    retry_planned = Some(planned);
                    continue;
                }
                // Repeated replacement is an I/O fallback, bounded just like
                // key-lock contention. No old key is published.
                build_cache::warning(
                    &mut details,
                    "digest_unavailable",
                    None,
                    "build executable keeps changing; building in the job",
                );
                cache_work = None;
                cache_scratch_charge = None;
                cache_attempt = None;
            }
            if cache_work.is_none() {
                drop(cache_work);
                cache_attempt = None;
                cache_scratch_charge = None;
                cache_work = None;
            }
            identity_retries = 0;
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if matches!(planned.role, Role::Session { .. }) {
                let config = interactive_config.as_deref().expect("persistent judging");
                let mut cases = Vec::new();
                while plan.peek().is_some_and(|next| next.test.is_some()) {
                    let validator =
                        plan.next_if(|next| matches!(next.role, Role::Validator { .. }));
                    let interactor = plan.next().expect("persistent interactor");
                    assert!(matches!(interactor.role, Role::Interactor { .. }));
                    cases.push(interactive_job::CasePlan {
                        validator,
                        interactor,
                    });
                }
                if let Some(progress) = &progress {
                    progress.result(&format!("persistent session: {} cases", cases.len()));
                }
                let (members, results, session, warnings) = Box::pin(context.persistent_tests(
                    planned,
                    cases,
                    active_target,
                    ready.target.as_ref().expect("test target"),
                    config,
                    executor,
                    persistence,
                    &mut admission_closed,
                    skip,
                    report_refused,
                    &_seeded_tests,
                ))
                .await;
                details.sessions.push(session);
                details.warnings.extend(warnings);
                executions.extend(members);
                for test in &results {
                    if let Some(progress) = progress
                        .as_ref()
                        .filter(|_| details.target.as_ref().is_none_or(|t| t.debug.is_none()))
                    {
                        progress.result(&format!(
                            "{}  {}",
                            test.frozen.id,
                            render_test_label(
                                &judging::display(
                                    test,
                                    &executions,
                                    comparator.as_ref().expect("test comparator"),
                                    ready.target.as_ref().expect("test target"),
                                    &config.report_config(),
                                    None,
                                ),
                                test,
                                &executions
                            )
                        ));
                    }
                    if let Some(report::TestVerdict::InternalError { invariant }) = test.verdict {
                        record_internal(
                            &cancel,
                            invariant,
                            InternalLocus::Test {
                                test: test.frozen.id.to_string(),
                            },
                        );
                    }
                }
                if let Some(progress) = &progress {
                    if let Some(ExecutionRecord::Started(root)) = executions
                        .iter()
                        .find(|e| matches!(e.plan.role, Role::Session { .. }))
                        .and_then(|e| e.evidence.as_deref())
                    {
                        let wall = root.timing.wall.map_or_else(
                            || "unavailable".into(),
                            |d| crate::human::duration(Some(d.as_micros() as u64)),
                        );
                        let metric = |kind| {
                            root.measurements
                                .iter()
                                .find(|m| m.kind == kind)
                                .and_then(|m| m.value)
                        };
                        let cpu = metric(crate::supervisor::MetricKind::CpuTime)
                            .map_or_else(|| "CPU unavailable".into(), crate::human::cpu_time);
                        let memory = root
                            .measurements
                            .iter()
                            .filter(|m| m.unit == crate::supervisor::Unit::Bytes)
                            .filter_map(|m| m.value)
                            .max()
                            .map_or_else(|| "unavailable".into(), crate::human::size);
                        progress.result(&format!(
                            "shared solution: wall {wall} | {cpu} | peak memory {memory}"
                        ));
                    }
                }
                tests.extend(results);
                if admission_closed && admission_closed_from_test.is_none() {
                    admission_closed_from_test = Some(0);
                }
                events.offer(EventPayload::Progress {
                    done: executions.len() as u32,
                    total: planned_count,
                });
                continue;
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if let Some(config) = interactive_config
                .as_deref()
                .filter(|_| matches!(planned.role, Role::Test { .. } | Role::Pass { .. }))
            {
                let test = planned.test.as_ref().expect("interactive test").clone();
                let interactor = plan.next().expect("planned interactor");
                assert!(matches!(interactor.role, Role::Interactor { .. }));
                let checker = config.checker.as_ref().map(|_| {
                    let checker = plan.next().expect("planned checker");
                    assert!(matches!(checker.role, Role::Checker { .. }));
                    checker
                });
                let original = _seeded_tests.get(tests.len());
                let session = if let Some(reason) = skip {
                    executions.push(skipped(planned, reason));
                    executions.push(skipped(interactor, reason));
                    if let Some(checker) = checker {
                        executions.push(skipped(checker, reason));
                    }
                    None
                } else {
                    let (members, session, warnings) = Box::pin(context.connected_test(
                        planned,
                        interactor,
                        checker,
                        active_target,
                        config,
                        executor,
                        persistence,
                        &mut admission_closed,
                        report_refused,
                        original.map(|v| &v.seeds),
                        None,
                    ))
                    .await;
                    details.warnings.extend(warnings);
                    executions.extend(members);
                    session
                };
                for execution in executions
                    .iter_mut()
                    .filter(|e| e.plan.test.as_ref().is_some_and(|t| t == &test))
                {
                    let not_eligible = matches!(execution.plan.role, Role::Checker { .. })
                        && matches!(
                            execution.result.coverage,
                            Coverage::Skipped {
                                reason: SkipReason::NotEligible
                            }
                        );
                    execution.result = report::validate_execution(
                        execution.result.clone(),
                        &report::SkipConditions {
                            job: kind,
                            depends_on_unsucceeded_build: execution.plan.depends_on_build
                                && !builds_succeeded,
                            earlier_retention_refusal,
                            submit_not_succeeded: false,
                            input_not_validated,
                            not_eligible,
                            keep_going,
                            earlier_primary_failed: stopped,
                            intent_before_admission: cancel.lock().intent.is_some(),
                            after_test_hook: false,
                            hooks_eligible: false,
                        },
                    );
                    if let Some(invariant) = report::execution_invariant(&execution.result) {
                        record_internal(
                            &cancel,
                            invariant,
                            InternalLocus::Execution {
                                index: execution.plan.index,
                            },
                        );
                    }
                }
                let mut test_report = interactive_job::finish_test(
                    &context,
                    test,
                    &executions,
                    comparator.as_ref().expect("test comparator"),
                    &config.report_config(),
                    &details.roles,
                    session,
                );
                if let Some(original) = original {
                    let mut rerun = original.rerun.clone();
                    rerun.reproduced = test_report
                        .session
                        .as_ref()
                        .map(|session| original.verdict.as_ref() == Some(&session.verdict));
                    test_report.rerun = Some(rerun);
                }
                if let Some(report::TestVerdict::InternalError { invariant }) = test_report.verdict
                {
                    record_internal(
                        &cancel,
                        invariant,
                        InternalLocus::Test {
                            test: test_report.frozen.id.to_string(),
                        },
                    );
                }
                if let Some(progress) = progress
                    .as_ref()
                    .filter(|_| details.target.as_ref().is_none_or(|t| t.debug.is_none()))
                {
                    progress.result(&format!(
                        "{}  {}{}",
                        test_report.frozen.id,
                        render_test_label(
                            &judging::display(
                                &test_report,
                                &executions,
                                comparator.as_ref().expect("test comparator"),
                                ready.target.as_ref().expect("test target"),
                                &config.report_config(),
                                None
                            ),
                            &test_report,
                            &executions
                        ),
                        original.map_or_else(String::new, |v| rerun_suffix(
                            &test_report,
                            v.verdict.as_ref()
                        ))
                    ));
                }
                tests.push(test_report);
                events.offer(EventPayload::Progress {
                    done: executions.len() as u32,
                    total: planned_count,
                });
                continue;
            }
            let mut execution = if let Some(reason) = skip {
                skipped(planned, reason)
            } else {
                Box::pin(context.execute(
                    planned,
                    active_target,
                    executor,
                    persistence,
                    report_refused,
                    &mut admission_closed,
                ))
                .await
            };
            // The crash harness observes the first artifact run after its
            // supervisor has reaped the processes, before external cleanup.
            if submission.is_some()
                && matches!(execution.plan.role, Role::Test { .. } | Role::Pass { .. })
                && execution.run.is_some()
            {
                crate::storage::crash::point("submit.test_started");
            }
            execution.result = report::validate_execution(
                execution.result,
                &report::SkipConditions {
                    job: kind,
                    depends_on_unsucceeded_build: execution.plan.depends_on_build
                        && !builds_succeeded,
                    earlier_retention_refusal,
                    submit_not_succeeded: submission
                        .as_ref()
                        .is_some_and(|state| state.blocks(execution.plan.stage)),
                    input_not_validated,
                    not_eligible: checker_not_eligible,
                    keep_going,
                    earlier_primary_failed: stopped,
                    intent_before_admission: cancel.lock().intent.is_some(),
                    after_test_hook: false,
                    hooks_eligible: false,
                },
            );
            if let Some(invariant) = report::execution_invariant(&execution.result) {
                execution.result.invariant = Some(invariant);
                record_internal(
                    &cancel,
                    invariant,
                    InternalLocus::Execution {
                        index: execution.plan.index,
                    },
                );
            }
            if let Some(state) = submission.as_mut() {
                if caught(async { state.observe(&execution, &ready.budget) })
                    .await
                    .is_err()
                {
                    record_internal(
                        &cancel,
                        Invariant::JobEvidence,
                        InternalLocus::Execution {
                            index: execution.plan.index,
                        },
                    );
                }
            }
            if execution.plan.stage == Stage::Build {
                if let (Role::RoleBuild { role }, Coverage::Skipped { reason }) =
                    (&execution.plan.role, execution.result.coverage)
                {
                    details
                        .roles
                        .iter_mut()
                        .find(|r| {
                            r.role == *role
                                && role_build_names.get(&execution.plan.index) == Some(&r.name)
                        })
                        .expect("role report")
                        .build = Some(role_builds::skipped(
                        execution.plan.index,
                        active_target
                            .pending
                            .as_ref()
                            .expect("planned build")
                            .id()
                            .clone(),
                        reason,
                    ));
                    builds_succeeded = false;
                } else {
                    let mut post = PostBuild::default();
                    let mut copied_bytes = None;
                    let mut copy_failed = false;
                    let mut copy_cancelled = false;
                    let mut stable_overflow = None;
                    if execution.result.class == Some(RunClass::ExitedZero) {
                        if let (Some(attempt), Some(work)) = (&cache_attempt, &cache_work) {
                            crate::storage::crash::point("build_cache.build_finished");
                            let pending = active_target.pending.as_ref().expect("prepared build");
                            stable_overflow =
                                crate::storage::measure_owned_tree(work.root(), &work.output())
                                    .ok()
                                    .filter(|measurement| {
                                        measurement.bytes > pending.build_bytes_limit()
                                    })
                                    .map(|measurement| {
                                        build::cache::overflow_post(
                                            pending,
                                            &work.output(),
                                            measurement.bytes,
                                        )
                                    });
                            if stable_overflow.is_none() {
                                match attempt.copy_output(
                                    &work.output(),
                                    active_target.pending.as_ref().expect("prepared build"),
                                    &ready.budget,
                                    &cancel.token(),
                                ) {
                                    Ok(bytes) => copied_bytes = Some(bytes),
                                    Err(error) => {
                                        copied_bytes = Some(
                                            crate::storage::measure_owned_tree(
                                                pending.output_root().parent().expect("build area"),
                                                pending.output_root(),
                                            )
                                            .map_or(
                                                attempt.copy_bytes(),
                                                |measurement| {
                                                    measurement.bytes.min(attempt.copy_bytes())
                                                },
                                            ),
                                        );
                                        copy_failed = true;
                                        copy_cancelled = matches!(
                                            error,
                                            crate::storage::build_cache::StoreError::Cancelled
                                        );
                                        if !copy_cancelled {
                                            build_cache::warning(
                                                &mut details,
                                                "io",
                                                Some(attempt.guard.key().into()),
                                                format!("build output copy failed: {error}"),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    let pending = active_target.pending.take().expect("prepared build");
                    let id = Some(pending.id().clone());
                    let root = execution
                        .run
                        .as_ref()
                        .map(|_| pending.output_root().to_owned());
                    let declaration = build::cache::declaration(&pending).ok();
                    let build_bytes = pending.build_bytes_limit();
                    let artifact_count = pending.required_outputs().len();
                    let artifacts: Vec<_> = pending
                        .required_outputs()
                        .iter()
                        .filter_map(|path| {
                            path.strip_prefix(pending.output_root())
                                .ok()
                                .map(|p| p.as_os_str().to_owned())
                        })
                        .take(16)
                        .collect();
                    let consumers = generated
                        .iter()
                        .filter(|(_, stage)| stage.uses_output_root(pending.output_root()))
                        .map(|(_, stage)| stage.clone())
                        .collect();
                    if let Some(ExecutionRecord::Started(outcome)) = execution.evidence.as_deref() {
                        match caught(async {
                            executor
                                .finish_build(
                                    *pending,
                                    build::BuildExecutionOutcome::from(&**outcome),
                                    consumers,
                                    ready.owner.clone(),
                                )
                                .await
                        })
                        .await
                        {
                            Ok(Ok(completion)) => {
                                post = completion.post;
                                active_target.validated = completion.validated;
                            }
                            // A panic or an unavailable creation thread, as a
                            // panicking inline validation before.
                            Ok(Err(_)) | Err(()) => post.invariant = Some(Invariant::BuildEvidence),
                        }
                    }
                    if let Some(overflow) = stable_overflow {
                        post = overflow;
                        active_target.validated = None;
                        if let Some(root) = &root {
                            let _ = crate::storage::remove_owned_tree(
                                root.parent().expect("job build area"),
                                root,
                            );
                        }
                    }
                    if copy_failed {
                        active_target.validated = None;
                    }
                    let result = if copy_cancelled {
                        BuildResult::Cancelled
                    } else if copy_failed {
                        BuildResult::Infrastructure {
                            causes: report::InfrastructureCauses::new([
                                report::InfrastructureCause::NotStarted {
                                    reason: NotStartedReason::Setup,
                                },
                            ]),
                        }
                    } else {
                        report::build_result(&execution.result, &post)
                    };
                    if let BuildResult::InternalError { invariant } = result {
                        record_internal(&cancel, invariant, InternalLocus::Build);
                    }
                    let succeeded = result == BuildResult::Succeeded;
                    builds_succeeded &= succeeded;
                    let mut described = if succeeded {
                        declaration.as_ref().and_then(|declaration| {
                            build_cache::describe(
                                root.as_deref().expect("build root"),
                                declaration,
                                build_bytes,
                                &cancel.token(),
                                &mut details,
                                cache_provenance.as_ref().map(|cache| cache.key.clone()),
                            )
                        })
                    } else {
                        None
                    };
                    let mut unmanifestable = false;
                    if let (Some(attempt), Some((artifact, tree))) = (&cache_attempt, &described) {
                        if succeeded && cache_work.is_some() {
                            match crate::storage::build_cache::Manifest::new(
                                attempt.recipe.clone(),
                                ready.id.to_string(),
                                report::wire::timestamp(SystemTime::now())
                                    .expect("current timestamp"),
                                artifact.clone(),
                                tree.clone(),
                            ) {
                                Ok(manifest) => match attempt.guard.publish(
                                    &manifest,
                                    root.as_deref().expect("build root"),
                                    &ready.budget,
                                ) {
                                    Ok(crate::storage::build_cache::Publication::Uncacheable(
                                        _,
                                    )) => build_cache::warning(
                                        &mut details,
                                        "uncacheable",
                                        Some(attempt.guard.key().into()),
                                        "build exceeds the cache entry cap",
                                    ),
                                    Err(error) => {
                                        if matches!(
                                            error,
                                            crate::storage::build_cache::StoreError::Invalid(_)
                                        ) {
                                            unmanifestable = true;
                                        } else {
                                            cache_provenance = None;
                                        }
                                        build_cache::warning(
                                            &mut details,
                                            build_cache::error_reason(&error),
                                            Some(attempt.guard.key().into()),
                                            format!("build cache publication failed: {error}"),
                                        );
                                    }
                                    _ => {}
                                },
                                Err(error) => {
                                    unmanifestable = true;
                                    build_cache::warning(
                                        &mut details,
                                        if error == crate::storage::build_cache::Invalid::TooLarge {
                                            "manifest_too_large"
                                        } else {
                                            "uncacheable"
                                        },
                                        Some(attempt.guard.key().into()),
                                        "build cache manifest unavailable",
                                    );
                                }
                            }
                        }
                    }
                    if unmanifestable
                        && described.as_ref().is_some_and(|(artifact, _)| {
                            matches!(artifact, crate::storage::build_cache::Artifact::Tree { .. })
                        })
                    {
                        described = None;
                    }
                    if let Some(work) = cache_work.take() {
                        if let Err(error) = work.finish() {
                            if let Some(charge) = &mut cache_scratch_charge {
                                let bytes = charge.bytes();
                                let _ = charge.commit(bytes);
                            }
                            build_cache::warning(
                                &mut details,
                                "io",
                                cache_provenance.as_ref().map(|cache| cache.key.clone()),
                                format!("build cache scratch cleanup failed: {error}"),
                            );
                        }
                    }
                    drop(cache_work);
                    drop(cache_scratch_charge.take());
                    if let (Some(attempt), Some(bytes)) = (&cache_attempt, copied_bytes) {
                        attempt.commit_copy(bytes);
                    }
                    let built = BuildReport {
                        execution: Some(execution.plan.index),
                        cache: cache_provenance,
                        artifact_digest: described
                            .as_ref()
                            .map(|(artifact, _)| report::ArtifactDigest::from(artifact)),
                        build_id: id,
                        output_root: root,
                        result,
                        artifacts: if succeeded { artifacts } else { Vec::new() },
                    };
                    if let Role::RoleBuild { role } = execution.plan.role {
                        let role_report = details
                            .roles
                            .iter_mut()
                            .find(|r| {
                                r.role == role
                                    && role_build_names.get(&execution.plan.index) == Some(&r.name)
                            })
                            .expect("role report");
                        role_report.build = Some(role_builds::report(built, artifact_count));
                    } else {
                        build = Some(built);
                    }
                }
            }

            if let Some(test) = execution.plan.test.as_ref().filter(|_| {
                matches!(kind, JobKind::Test | JobKind::Submit)
                    && !judged
                    && matches!(execution.plan.role, Role::Test { .. } | Role::Pass { .. })
            }) {
                let test = test.clone();
                let check = context.check(
                    &execution,
                    &test.answer,
                    comparator.as_ref().expect("test comparator"),
                );
                let verdict = catch_unwind(AssertUnwindSafe(|| {
                    #[cfg(any(test, feature = "storage-test-hooks"))]
                    context.point(Point::BeforeTestVerdict(execution.plan.index));
                    let _state = cancel.lock();
                    report::test_verdict(&context.test_result(&execution), &check)
                }))
                .unwrap_or(report::TestVerdict::InternalError {
                    invariant: Invariant::TestCheck,
                });
                if let report::TestVerdict::InternalError { invariant } = verdict {
                    record_internal(
                        &cancel,
                        invariant,
                        InternalLocus::Test {
                            test: test.id.to_string(),
                        },
                    );
                }
                let test_report = TestReport {
                    passes: None,
                    frozen: test,
                    first_execution: execution.plan.index,
                    execution_count: 1,
                    class: context.test_result(&execution).class,
                    check: Some(check),
                    verdict: Some(verdict),
                    output_file: context.output_file(&execution),
                    score: None,
                    validation: None,
                    judges: Vec::new(),
                    session: None,
                    rerun: None,
                };
                if let Some(progress) = progress
                    .as_ref()
                    .filter(|_| details.target.as_ref().is_none_or(|t| t.debug.is_none()))
                {
                    let context = report::DisplayContext {
                        output_file: file_io
                            .as_ref()
                            .and_then(|io| io.output.as_ref())
                            .zip(test_report.output_file.as_ref())
                            .map(|(name, output)| (name.as_str().into(), output.clone())),
                        comparator: comparator.as_ref().map(report::comparator_token),
                        wall_deadline: execution.summary.as_ref().map(|s| s.deadline),
                        measured_wall: execution.evidence.as_deref().and_then(|e| match e {
                            ExecutionRecord::Started(root) => root.timing.wall,
                            ExecutionRecord::NotStarted(_) | ExecutionRecord::Transferred => None,
                        }),
                        budgets: vec![
                            (
                                report::Stream::Stdout,
                                ready
                                    .target
                                    .as_ref()
                                    .expect("test target")
                                    .run
                                    .stdout
                                    .bytes
                                    .value,
                            ),
                            (
                                report::Stream::Stderr,
                                ready
                                    .target
                                    .as_ref()
                                    .expect("test target")
                                    .run
                                    .stderr
                                    .bytes
                                    .value,
                            ),
                        ],
                        cleanup_unverified: execution
                            .summary
                            .as_ref()
                            .is_some_and(|s| s.notes.contains(&report::RunNote::CleanupUnverified)),
                        ..report::DisplayContext::default()
                            .with_execution(execution.evidence.as_deref())
                    };
                    let display = report::label(
                        report::LabelSubject::Test {
                            verdict: test_report.verdict.as_ref().expect("test verdict"),
                            class: test_report.class.as_ref(),
                            check: test_report.check.as_ref(),
                        },
                        &context,
                    );
                    progress.result(&format!(
                        "{}  {}",
                        test_report.frozen.id,
                        render_test_label(&display, &test_report, std::slice::from_ref(&execution))
                    ));
                }
                tests.push(test_report);
            }
            if let Some(test) = execution
                .plan
                .test
                .as_ref()
                .filter(|_| kind == JobKind::Cmd)
            {
                if let Some(previous) = tests
                    .last_mut()
                    .filter(|previous| previous.frozen.id == test.id)
                {
                    previous.execution_count += 1;
                } else {
                    tests.push(TestReport {
                        passes: None,
                        frozen: test.clone(),
                        first_execution: execution.plan.index,
                        execution_count: 1,
                        class: None,
                        check: None,
                        verdict: None,
                        output_file: None,
                        score: None,
                        validation: None,
                        judges: Vec::new(),
                        session: None,
                        rerun: None,
                    });
                }
            }
            if kind == JobKind::Cmd
                && !keep_going
                && execution.plan.stage != Stage::Build
                && report::command_failed(&execution.result).unwrap_or(true)
            {
                stopped = true;
            }
            events.offer(EventPayload::Progress {
                done: executions.len() as u32 + 1,
                total: planned_count,
            });
            if kind == JobKind::Hook {
                record_hook(&mut details, &execution);
            }
            let test = execution.plan.test.clone();
            executions.push(execution);
            if admission_closed && admission_closed_from_test.is_none() {
                admission_closed_from_test = Some(test.as_ref().map_or(0, |test| {
                    ready
                        .manifest
                        .entries()
                        .iter()
                        .position(|entry| entry.id == test.id)
                        .expect("planned catalog test")
                        + 1
                }));
            }
            if let Some(test) = test.filter(|t| {
                judged
                    && ready
                        .target
                        .as_ref()
                        .is_none_or(|t| t.output_only.is_none())
                    && plan
                        .peek()
                        .is_none_or(|next| next.test.as_ref().is_none_or(|next| next.id != t.id))
            }) {
                let own_count = executions
                    .iter()
                    .rev()
                    .take_while(|e| e.plan.test.as_ref().is_some_and(|t| t == &test))
                    .count();
                let test_report = judging::finish_test(
                    &context,
                    test,
                    &executions[executions.len() - own_count..],
                    comparator.as_ref().expect("test comparator"),
                    details
                        .target
                        .as_ref()
                        .and_then(|t| t.check.as_ref())
                        .expect("judged config"),
                    &details.roles,
                    None,
                );
                if let Some(report::TestVerdict::InternalError { invariant }) = test_report.verdict
                {
                    record_internal(
                        &cancel,
                        invariant,
                        InternalLocus::Test {
                            test: test_report.frozen.id.to_string(),
                        },
                    );
                }
                if let Some(progress) = progress
                    .as_ref()
                    .filter(|_| details.target.as_ref().is_none_or(|t| t.debug.is_none()))
                {
                    progress.result(&format!(
                        "{}  {}",
                        test_report.frozen.id,
                        render_test_label(
                            &judging::display(
                                &test_report,
                                &executions,
                                comparator.as_ref().expect("test comparator"),
                                ready.target.as_ref().expect("test target"),
                                details
                                    .target
                                    .as_ref()
                                    .and_then(|t| t.check.as_ref())
                                    .expect("judged config"),
                                file_io.as_ref(),
                            ),
                            &test_report,
                            &executions
                        )
                    ));
                }
                tests.push(test_report);
            }
        }
        if let Some(target) = ready
            .target
            .as_ref()
            .filter(|t| judged && t.output_only.is_some())
        {
            let config = details
                .target
                .as_ref()
                .and_then(|t| t.check.as_ref())
                .expect("file-set check");
            let mut runs_by_test = std::collections::BTreeMap::new();
            let mut first = 0;
            for (index, execution) in executions.iter().enumerate() {
                if let Some(test) = &execution.plan.test {
                    let range = runs_by_test.entry(test.id.as_str()).or_insert(index..index);
                    range.end = index + 1;
                } else {
                    first += 1;
                }
            }
            for (ordinal, test) in ready.manifest.entries().iter().enumerate() {
                let (_, output) = submitted_by_test
                    .get(test.id.as_str())
                    .expect("selected output capture");
                let own_runs = runs_by_test
                    .get(test.id.as_str())
                    .map_or(&[][..], |range| &executions[range.clone()]);
                // The first capture failure is infrastructure evidence even if
                // cancellation or a judge build failure subsequently occurs.
                let infrastructure =
                    own_runs
                        .iter()
                        .any(|execution| match execution.result.coverage {
                            Coverage::NotStarted {
                                reason: NotStartedReason::CancelledBeforeStart,
                            } => false,
                            Coverage::NotStarted { .. } => true,
                            _ => matches!(
                                execution.result.class,
                                Some(RunClass::Infrastructure { .. })
                            ),
                        });
                let skip = if capture_failure == Some(ordinal) || infrastructure {
                    None
                } else if own_runs.first().is_some_and(|execution| {
                    execution.result.coverage
                        == Coverage::Skipped {
                            reason: SkipReason::Cancelled,
                        }
                }) {
                    Some(SkipReason::Cancelled)
                } else if !builds_succeeded {
                    Some(SkipReason::BuildNotSucceeded)
                } else if admission_closed_from_test.is_some_and(|first| ordinal >= first)
                    || capture_failure.is_some_and(|failure| ordinal > failure)
                {
                    Some(SkipReason::AdmissionClosed)
                } else {
                    own_runs.first().and_then(|e| match e.result.coverage {
                        Coverage::Skipped {
                            reason:
                                reason @ (SkipReason::BuildNotSucceeded
                                | SkipReason::AdmissionClosed
                                | SkipReason::Cancelled),
                        } => Some(reason),
                        _ => None,
                    })
                };
                let test_report = judging::finish_test(
                    &context,
                    test.clone(),
                    own_runs,
                    comparator.as_ref().expect("file comparator"),
                    config,
                    &details.roles,
                    Some((output, first, skip)),
                );
                first += own_runs.len() as u32;
                if let Some(progress) = progress
                    .as_ref()
                    .filter(|_| details.target.as_ref().is_none_or(|t| t.debug.is_none()))
                {
                    progress.result(&format!(
                        "{}  {}",
                        test.id,
                        render_test_label(
                            &judging::display(
                                &test_report,
                                &executions,
                                comparator.as_ref().expect("file comparator"),
                                target,
                                config,
                                None
                            ),
                            &test_report,
                            &executions
                        )
                    ));
                }
                tests.push(test_report);
            }
        }
        drop(submitted_by_test);
        if let Some(mut request) = stress {
            if let Some(saver) = &mut request.saver {
                saver.builds(&executions, build.as_ref(), &details.roles);
            }
            // Even a caught adapter panic must produce a stress document.
            details.stress = Some(Box::new(stress::StressReport::new(request.schedule)));
            let debug_sources: Vec<String> = ready
                .target
                .as_ref()
                .map(|t| {
                    t.sources
                        .iter()
                        .map(|s| s.value.components().join("/"))
                        .collect()
                })
                .unwrap_or_default();
            match caught(context.stress_loop(
                *request,
                &debug_sources,
                iteration_progress,
                builds_succeeded,
                report_refused,
                executor,
                persistence,
                retirement,
                &mut details,
            ))
            .await
            {
                Ok(Ok(stress)) => details.stress = Some(Box::new(stress)),
                _ => record_internal(&cancel, Invariant::JobEvidence, InternalLocus::Job),
            }
        }
        for execution in &executions {
            for detail in &execution.io_warnings {
                details.warnings.push(WireWarning {
                    kind: WarningKind::IoScratch {
                        run: execution
                            .run
                            .as_ref()
                            .expect("admitted I/O")
                            .as_str()
                            .into(),
                        detail: *detail,
                    },
                    message: format!("file I/O scratch: {}", detail.wire_token()),
                });
            }
        }
        for execution in executions.iter().filter(|e| e.judge_scratch_kept) {
            details.warnings.push(WireWarning {
                kind: WarningKind::JudgeScratch {
                    run: execution
                        .run
                        .as_ref()
                        .expect("admitted scratch")
                        .as_str()
                        .to_owned(),
                    detail: report::JudgeScratchDetail::StagedCopyKept,
                },
                message: "judge staged copies could not be removed".into(),
            });
        }
        if let Some(state) = submission.as_mut() {
            if caught(async { state.remove_external(&ready) })
                .await
                .is_err()
            {
                record_internal(&cancel, Invariant::JobEvidence, InternalLocus::Job);
            }
        }
        let scoring = details
            .target
            .as_ref()
            .and_then(|t| t.check.as_ref())
            .map_or(report::Scoring::PassFail, |c| c.scoring);
        let score = if !matches!(kind, JobKind::Test | JobKind::Submit) {
            Ok(None)
        } else if let Some(groups) = &score_groups {
            report::aggregate_groups(
                scoring,
                groups,
                &tests
                    .iter()
                    .map(|t| {
                        (
                            t.frozen.id.as_str(),
                            t.verdict.as_ref().expect("test verdict"),
                            t.score,
                        )
                    })
                    .collect::<Vec<_>>(),
            )
            .map(Some)
        } else {
            report::aggregate_score(scoring, &tests.iter().map(|t| t.score).collect::<Vec<_>>())
        };
        match score {
            Ok(score) => details.score = score,
            Err(invariant) => record_internal(&cancel, invariant, InternalLocus::Job),
        }
        if let (Some(replay), Some(observation)) =
            (&mut details.replay, context.playback_observation.take())
        {
            replay.diagnostic = observation.diagnostic;
            replay.s_bytes = observation.s_bytes;
            replay.i_bytes = observation.i_bytes;
            replay.transcript = observation.transcript;
            if let Some(judge) = &mut replay.judge {
                if let Some(execution) =
                    executions.iter().find(|e| e.plan.index == replay.execution)
                {
                    let reliable = replay.diagnostic.is_some()
                        && cancel.lock().intent.is_none()
                        && !matches!(
                            execution.result.class,
                            Some(
                                report::RunClass::Infrastructure { .. }
                                    | report::RunClass::Cancelled
                            )
                        )
                        && execution.summary.as_ref().is_some_and(|s| {
                            !s.notes.contains(&report::RunNote::CleanupUnverified)
                        });
                    if reliable {
                        let i = playback
                            .as_ref()
                            .and_then(|p| p.source.interactor.as_ref())
                            .expect("interactor playback");
                        judge.actual = judging::own_result(
                            &judging::input(
                                execution,
                                i.settings.as_ref().expect("current settings").profile.value,
                            ),
                            i.scoring,
                        );
                        judge.matches = judge.actual.as_ref().is_some_and(|a| *a == judge.recorded);
                    } else {
                        replay.diagnostic = None;
                    }
                }
            }
        }
        let primary: Vec<_> = executions
            .iter()
            .filter(|e| !cache_hits.contains(&e.plan.index))
            .map(|e| e.result.clone())
            .collect();
        let test_verdicts: Vec<_> = tests.iter().filter_map(|t| t.verdict.clone()).collect();
        // Probe/selection failures have precedence over the deliberately skipped
        // test plan. Deriving an ordinary test verdict from only NotRun entries
        // would invent JobEvidence instead of the submit failure.
        let artifact_test = submission.as_ref().is_some_and(|s| {
            s.report.test_check.is_some()
                && matches!(s.report.preparation, SubmissionPreparation::Selected)
        });
        let mut result = {
            let mut state = cancel.lock();
            let mut result = report::job_verdict(&report::JobInput {
                playback: playback.is_some(),
                roles: &details.roles,
                scoring,
                kind: if artifact_test { JobKind::Test } else { kind },
                build: build.as_ref().map(|b| &b.result),
                primary: &primary,
                tests: if kind == JobKind::Submit && !artifact_test {
                    &[]
                } else {
                    &test_verdicts
                },
                selected_tests: if kind == JobKind::Test || artifact_test {
                    tests.len() as u32
                } else {
                    0
                },
                internal_before_freeze: state.internal.as_ref(),
                internal_after_freeze: None,
            });
            if let Some(stress) = details.stress.as_ref().filter(|_| playback.is_none()) {
                let verdict = stress.verdict(result.primary_verdict, state.internal.is_some());
                result.primary_verdict = verdict;
                result.verdict = verdict;
            }
            if let Some(submission) = submission.as_mut() {
                let verdict = submission.verdict(result.primary_verdict);
                result.primary_verdict = verdict;
                result.verdict = verdict;
                submission.test_evidence(verdict, tests.len(), details.score.as_ref());
            }
            state.internal = result.internal.clone();
            state.primary = Some(result.primary_verdict);
            state.phase = if matches!(kind, JobKind::Test | JobKind::Submit) {
                CancelPhase::Fact
            } else {
                CancelPhase::Settlement
            };
            result
        };
        #[cfg(any(test, feature = "storage-test-hooks"))]
        context.phase_point(Point::AfterPrimaryFreeze);
        if let Some(mut submission) = submission {
            let mut snapshot = None;
            let mut cutoff = || *snapshot.get_or_insert_with(|| cancel.lock().intent.is_some());
            if caught(async {
                submission
                    .publish(result.primary_verdict, &mut cutoff, &ready, &cancel)
                    .await
            })
            .await
            .is_err()
            {
                record_internal(
                    &cancel,
                    Invariant::JobEvidence,
                    InternalLocus::Phase { phase: "fact" },
                );
            }
            details.warnings.append(&mut submission.warnings);
            details.submission = Some(Box::new(submission.report));
            cancel.lock().phase = CancelPhase::Settlement;
        }
        if kind == JobKind::Test {
            let eligible = eligible(result.primary_verdict);
            if caught(async {
                let fingerprints = hooks
                    .fingerprints()
                    .map(|(source, tests)| (Some(source), tests));
                if fingerprints.is_some()
                    || details
                        .target
                        .as_ref()
                        .is_none_or(|target| target.pattern.is_none())
                {
                    details.fingerprints = fingerprints;
                }
            })
            .await
            .is_err()
            {
                record_internal(
                    &cancel,
                    Invariant::JobEvidence,
                    InternalLocus::Phase { phase: "fact" },
                );
            }
            if run_fact && eligible && cancel.lock().internal.is_none() {
                let mut snapshot = None;
                let mut cutoff = || *snapshot.get_or_insert_with(|| cancel.lock().intent.is_some());
                if caught(async { hooks.fact(result.primary_verdict, &mut cutoff).await })
                    .await
                    .is_err()
                {
                    record_internal(
                        &cancel,
                        Invariant::JobEvidence,
                        InternalLocus::Phase { phase: "fact" },
                    );
                }
            }
            if caught(async {
                if let Some((fact, warnings)) = run_fact.then(|| hooks.fact_evidence()).flatten() {
                    details.fact = Some(fact);
                    details.warnings.extend(warnings);
                }
            })
            .await
            .is_err()
            {
                record_internal(
                    &cancel,
                    Invariant::JobEvidence,
                    InternalLocus::Phase { phase: "fact" },
                );
            }
            cancel.lock().phase = CancelPhase::Hooks;
            let start = || {
                let state = cancel.lock();
                if !self::eligible(state.primary.expect("primary verdict frozen at V"))
                    || state.internal.is_some()
                {
                    Some(SkipReason::JobNotEligible)
                } else if state.intent.is_some() {
                    Some(SkipReason::Cancelled)
                } else {
                    None
                }
            };
            if caught(async { hooks.hooks(result.primary_verdict, &start).await })
                .await
                .is_err()
            {
                record_internal(
                    &cancel,
                    Invariant::JobEvidence,
                    InternalLocus::Phase { phase: "hooks" },
                );
            }
            for planned in after_test {
                #[cfg(any(test, feature = "storage-test-hooks"))]
                context.phase_point(Point::BeforeHookStart(planned.index));
                let skip = start();
                let mut execution = if let Some(reason) = skip {
                    skipped(planned, reason)
                } else if admission_closed {
                    skipped(planned, SkipReason::AdmissionClosed)
                } else {
                    Box::pin(context.execute(
                        planned,
                        &target,
                        executor,
                        persistence,
                        report_refused,
                        &mut admission_closed,
                    ))
                    .await
                };
                execution.result = report::validate_execution(
                    execution.result,
                    &report::SkipConditions {
                        job: kind,
                        depends_on_unsucceeded_build: false,
                        earlier_retention_refusal: admission_closed,
                        submit_not_succeeded: false,
                        input_not_validated: false,
                        not_eligible: false,
                        keep_going: true,
                        earlier_primary_failed: false,
                        intent_before_admission: cancel.lock().intent.is_some(),
                        after_test_hook: true,
                        hooks_eligible: skip != Some(SkipReason::JobNotEligible),
                    },
                );
                if let Some(invariant) = report::execution_invariant(&execution.result) {
                    execution.result.invariant = Some(invariant);
                    record_internal(
                        &cancel,
                        invariant,
                        InternalLocus::Execution {
                            index: execution.plan.index,
                        },
                    );
                }
                record_hook(&mut details, &execution);
                events.offer(EventPayload::Progress {
                    done: executions.len() as u32 + 1,
                    total: planned_count,
                });
                executions.push(execution);
            }
            cancel.lock().phase = CancelPhase::Settlement;
        }
        if let Some(warning) = warnings::cleanup(&executions) {
            warnings.push(warning);
        }
        if kind == JobKind::Stress {
            warnings::fold(&mut details, &mut warnings);
        }
        for execution in &executions {
            if let Some(bytes) = execution
                .summary
                .as_ref()
                .and_then(|s| s.cwd_overflow_bytes)
            {
                if details.warnings.len() == 24 {
                    details.warnings_dropped += 1;
                    continue;
                }
                details.warnings.push(WireWarning {
                    kind: WarningKind::Retention {
                        detail: "cwd_overflow",
                        run: execution.run.as_ref().map(|r| r.as_str().to_owned()),
                        bytes,
                    },
                    message: format!(
                        "CwdOverflow: working directory exceeded its size limit ({})",
                        crate::human::size(bytes)
                    ),
                });
            }
        }
        let aggregates = if kind == JobKind::Cmd {
            aggregate(&executions)
        } else {
            Vec::new()
        };
        if let Some(progress) = progress.as_ref().filter(|_| kind == JobKind::Cmd) {
            for test in &tests {
                let first = test.first_execution as usize;
                let last = first + test.execution_count as usize;
                let primary: Vec<_> = executions[first..last]
                    .iter()
                    .map(|execution| execution.result.clone())
                    .collect();
                let verdict = report::job_verdict(&report::JobInput {
                    playback: false,
                    roles: &[],
                    scoring: crate::report::Scoring::PassFail,
                    kind,
                    build: None,
                    primary: &primary,
                    tests: &[],
                    selected_tests: 0,
                    internal_before_freeze: None,
                    internal_after_freeze: None,
                });
                let display = report::label(
                    report::LabelSubject::Job(verdict.verdict),
                    &report::DisplayContext::default(),
                );
                let group = aggregates
                    .iter()
                    .find(|group| group.test.as_deref() == Some(test.frozen.id.as_str()))
                    .expect("command test aggregate");
                let mut line = format!(
                    "{}  {}  {}/{} succeeded",
                    test.frozen.id,
                    report::render_label(&display),
                    group.succeeded,
                    group.iterations
                );
                if let Some([min, median, max]) = group.wall {
                    line.push_str(&format!(
                        "; wall min/median/max {} / {} / {}",
                        crate::human::duration(Some(min.as_micros() as u64)),
                        crate::human::duration(Some(median.as_micros() as u64)),
                        crate::human::duration(Some(max.as_micros() as u64))
                    ));
                }
                progress.result(&line);
            }
        }
        #[cfg(any(test, feature = "storage-test-hooks"))]
        context.phase_point(Point::Settlement);
        let settlement_warnings =
            match caught(async { persistence.settle(&mut executions).await }).await {
                Ok(warnings) => warnings,
                Err(_) => {
                    persistence::unavailable(&mut executions);
                    record_internal(
                        &cancel,
                        Invariant::JobEvidence,
                        InternalLocus::Phase {
                            phase: "settlement",
                        },
                    );
                    Vec::new()
                }
            };
        warnings.extend(settlement_warnings);
        // Retention applies at every job end (S §6.6), not only after cache use;
        // a workspace without a cache has nothing to enumerate.
        if cache_used
            || std::fs::symlink_metadata(
                ready
                    .workspace
                    .join(".cpforge")
                    .join("cache")
                    .join("builds"),
            )
            .is_ok()
        {
            build_cache::evict(executor, &ready, &mut details).await;
        }

        if kind == JobKind::Stress {
            warnings::fold(&mut details, &mut warnings);
        }
        cancel.lock().phase = CancelPhase::Closure;
        #[cfg(any(test, feature = "storage-test-hooks"))]
        context.phase_point(Point::Closure);
        let dropped = events.close();
        if let (Some(progress), Some(stress)) = (
            &progress,
            details.stress.as_ref().filter(|_| playback.is_none()),
        ) {
            if let Some(debug) = details.target.as_ref().and_then(|t| t.debug.as_ref()) {
                for line in debug.human_lines(|_| false) {
                    progress.result(&line);
                }
                if debug.safety_deadline
                    && stress
                        .classes
                        .iter()
                        .flatten()
                        .flat_map(|class| &class.diagnostics)
                        .any(|diag| diag.decision.reason == "wall_deadline")
                {
                    progress.result("TLE  debug safety deadline");
                }
            }
            for line in stress.result_lines_in(
                cancel.start.elapsed(),
                &ready.workspace,
                ready
                    .problem
                    .as_ref()
                    .and_then(|p| p.dir.strip_prefix(&ready.workspace).ok())
                    .unwrap_or_else(|| std::path::Path::new("")),
                ready
                    .owner
                    .directory()
                    .strip_prefix(&ready.workspace)
                    .unwrap_or_else(|_| std::path::Path::new("")),
            ) {
                progress.result(&line);
            }
        }
        if let Some(progress) = progress {
            let lines = progress.close();
            if lines != 0 {
                details.warnings.push(WireWarning {
                    kind: WarningKind::ProgressDropped { lines },
                    message: format!("{lines} progress lines dropped"),
                });
            }
        }
        #[cfg(any(test, feature = "storage-test-hooks"))]
        context.phase_point(Point::BeforeSnapshot);
        let hook_results: Vec<_> = executions
            .iter()
            .filter(|execution| !cache_hits.contains(&execution.plan.index))
            .skip(primary.len())
            .map(|e| e.result.clone())
            .collect();
        let counts = report::coverage_counts(&primary, &hook_results, &test_verdicts);
        details.hooks_dropped = details.hooks.len().saturating_sub(32) as u32;
        details.hooks.truncate(32);
        details.warnings_dropped = details
            .warnings_dropped
            .saturating_add(details.warnings.len().saturating_sub(24) as u32);
        details.warnings.truncate(24);

        if let Some(policy) = details
            .target
            .as_mut()
            .and_then(|t| t.judge_limits.as_mut())
        {
            let measurements: Vec<_> = executions
                .iter()
                .filter(|e| crate::judge_limits::solution(&e.plan.role))
                .filter_map(|e| match e.evidence.as_deref() {
                    Some(ExecutionRecord::Started(root)) => {
                        Some(crate::judge_limits::memory_measurement(&root.measurements).is_some())
                    }
                    _ => None,
                })
                .collect();
            policy.memory_measured = if let Some(stress) = details.stress.as_ref() {
                stress.judge_memory_measured
            } else if measurements.is_empty() {
                None
            } else {
                Some(measurements.iter().any(|measured| *measured))
            };
        }
        if let Some(target) = &mut details.target {
            if let Some(root) = executions
                .iter()
                .filter(|execution| execution.plan.stage == Stage::Run)
                .find_map(|execution| match execution.evidence.as_deref() {
                    Some(ExecutionRecord::Started(root)) => Some(root),
                    _ => None,
                })
            {
                target.local_limits.clone_from(&root.limits);
            }
        }
        if let Some(replay) = &mut details.replay {
            replay.execution -= cache_hits.range(..replay.execution).count() as u32;
        }
        build_cache::compact(
            &cache_hits,
            &mut executions,
            &mut tests,
            &mut build,
            &mut details,
        );
        if let Some(debug) = details.target.as_mut().and_then(|t| t.debug.as_mut()) {
            let sources: Vec<String> = ready
                .target
                .as_ref()
                .map(|t| {
                    t.sources
                        .iter()
                        .map(|s| s.value.components().join("/"))
                        .collect()
                })
                .unwrap_or_default();
            let failed_tests: std::collections::BTreeSet<u32> = tests
                .iter()
                .filter(|test| {
                    test.verdict.as_ref().is_some_and(|v| {
                        !matches!(
                            v,
                            report::TestVerdict::Passed | report::TestVerdict::Unchecked
                        )
                    })
                })
                .flat_map(|test| test.first_execution..test.first_execution + test.execution_count)
                .collect();
            for execution in &executions {
                let failed_test = failed_tests.contains(&execution.plan.index)
                    || (matches!(execution.plan.role, Role::Session { .. })
                        && !failed_tests.is_empty());
                if execution.plan.stage != Stage::Run
                    || (execution.result.class == Some(RunClass::ExitedZero) && !failed_test)
                {
                    continue;
                }
                if let Some(finding) = execution
                    .evidence
                    .as_deref()
                    .and_then(|record| debug::from_record(record, &sources, execution.plan.index))
                {
                    if debug.findings.len() < 16 {
                        debug.findings.push(finding);
                    } else {
                        debug.findings_dropped = debug.findings_dropped.saturating_add(1);
                    }
                }
            }
        }
        let mut report = {
            let mut state = cancel.lock();
            if state.internal.is_some() {
                result.verdict = JobVerdict::InternalError;
                result.internal = state.internal.clone();
            }
            if let Some(failure) = &mut result.internal {
                if let InternalLocus::Execution { index } = &mut failure.locus {
                    *index -= cache_hits.range(..*index).count() as u32;
                }
            }
            let cancellation = state.intent;
            let late_cancellation = cancellation.is_some_and(|c| c.phase != CancelPhase::Primary);
            // Keep the earliest ordinary warnings in serialization order, reserving
            // the final slot only when late cancellation was actually recorded.
            let warning_slots = 24 - usize::from(late_cancellation);
            details.warnings_dropped = details
                .warnings_dropped
                .saturating_add(warnings.len().saturating_sub(warning_slots) as u32);
            warnings.truncate(warning_slots);
            let detail_slots = warning_slots - warnings.len();
            details.warnings_dropped = details
                .warnings_dropped
                .saturating_add(details.warnings.len().saturating_sub(detail_slots) as u32);
            details.warnings.truncate(detail_slots);
            if late_cancellation {
                warnings.push(Warning::LateCancellation);
            }
            // A late intent leaves the stress verdict intact (§2.14), but
            // recorded cancellation still wins exit precedence (§5.2 row 5).
            details.pre_delivery_exit =
                pre_delivery_exit(kind, result.verdict, cancellation, details.score.as_ref());
            if result.verdict == JobVerdict::Diagnostic && cancellation.is_none() {
                details.pre_delivery_exit.code =
                    i64::from(!details.replay.as_ref().is_some_and(|r| r.successful()));
            }
            if let Some(failure) = details
                .submission
                .as_ref()
                .and_then(|s| s.publication.failure())
            {
                let code = crate::exit::exit_status(&crate::exit::ExitInputs {
                    failure: Some(failure),
                    verdict: Some(result.verdict),
                    cancellation: cancellation.is_some(),
                    ..Default::default()
                });
                if code != crate::exit::ExitCode::Cancelled {
                    details.pre_delivery_exit.code = code as i64;
                }
            }
            let report = FinalizedReport {
                data: Arc::new(ReportData {
                    details,
                    schema: 4,
                    document: "job_report",
                    platform: if cfg!(windows) { "windows" } else { "unix" },
                    outcome: "finished",
                    cpf_version: env!("CARGO_PKG_VERSION"),
                    command: kind,
                    job: JobIdentity {
                        id: ready.id,
                        dir: ready.dir,
                        sequence: ready.sequence,
                        kind,
                    },
                    workspace: ready.workspace,
                    problem: ready.problem,
                    target: ready.target.filter(|_| capture_enabled),
                    comparator,
                    capture: ready.capture_report.filter(|_| capture_enabled),
                    build,
                    executions,
                    tests,
                    aggregates,
                    result: ReportResult {
                        verdict: result.verdict,
                        primary_verdict: result.primary_verdict,
                        partial: counts.partial,
                        counts,
                        cancellation,
                        internal: result.internal,
                    },
                    warnings,
                    events: EventSummary { dropped },
                    timing: Timing {
                        started_at,
                        finished_at: SystemTime::now(),
                        duration: cancel.start.elapsed(),
                    },
                }),
                _owner: ready.owner,
                post_freeze_internal: false,
                persistence: ReportPersistence::Failed {
                    error: PersistError::WorkerUnavailable,
                    message: "report not yet published".into(),
                },
            };
            state.frozen = true;
            crate::process::freeze_report();
            report
        };
        #[cfg(any(test, feature = "storage-test-hooks"))]
        if let Some(observer) = &observer {
            if catch_unwind(AssertUnwindSafe(|| (observer.0)(Point::AfterSnapshot))).is_err() {
                report.post_freeze_internal = true;
            }
        }
        if !report.post_freeze_internal {
            report.persistence =
                match caught(persistence.publish_report(report.data.clone(), report_reservation))
                    .await
                {
                    Ok(result) => result,
                    Err(_) => {
                        report.post_freeze_internal = true;
                        ReportPersistence::Failed {
                            error: PersistError::WorkerUnavailable,
                            message: "report persistence worker panicked".into(),
                        }
                    }
                };
        }
        let published = matches!(report.persistence, ReportPersistence::Published { .. });
        let report = Arc::new(report);
        events.finish(
            report.clone(),
            published.then(|| report.data.job.id.clone()),
        );
        report
    }
}

struct TargetState<'probe> {
    pending: Option<Box<build::PendingBuild<'probe>>>,
    free: Option<build::PreflightedBuildFree>,
    validated: Option<ValidatedBuild>,
}
fn record_hook(details: &mut ReportDetails, execution: &ExecutionReport) {
    let Role::Hook { name, trigger } = &execution.plan.role else {
        return;
    };
    let outcome = report::hook_outcome(&execution.result);
    let result = HookResult::Planned(outcome.clone());
    if outcome != report::HookOutcome::Succeeded {
        details.warnings.push(WireWarning {
            kind: WarningKind::Hook {
                name: name.clone(),
                outcome: result.clone(),
            },
            message: format!("hook {name}: {}", outcome.wire_token()),
        });
    }
    details.hooks.push(Hook {
        name: name.clone(),
        trigger: if trigger == "after_test" {
            "after_test"
        } else {
            "on_switch"
        },
        execution: Some(execution.plan.index),
        outcome: result,
    });
}

struct Context<'a> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    judge_local_deadline_ms: Option<u64>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    playback: Option<&'a playback::Request>,
    playback_observation: std::cell::RefCell<Option<PlaybackObservation>>,
    file_io: Option<&'a report::FileIo>,
    workspace: &'a Path,
    problem: Option<&'a crate::exec::ProblemBinding>,
    job_id: &'a str,
    sequence: &'a (crate::storage::job::Epoch, u64),
    dir: &'a Path,
    owner: &'a JobOwner,
    budget: &'a Arc<JobBudget>,
    platform: Platform,
    cancel: &'a CancelState,
    events: &'a Events,
    output_events: bool,
    cwd_bytes: Option<u64>,
    progress: Option<crate::progress::ProgressQueue>,
    testlib: &'a std::collections::BTreeMap<u32, report::Scoring>,
    staged: &'a std::collections::BTreeMap<u32, Vec<crate::jobs::roles::StagedFile>>,
    runs: std::cell::RefCell<std::collections::BTreeMap<u32, RunId>>,
    frozen_outputs: std::cell::RefCell<std::collections::BTreeMap<u32, u64>>,
    external_setup_failed: std::cell::Cell<Option<i32>>,
    /// Set while this job's post-run cwd walker runs (at most one).
    cwd_walker: Arc<cwd::Walker>,
    parallel: Option<parallel::State>,
    #[cfg(any(test, feature = "storage-test-hooks"))]
    observer: Option<&'a Observation>,
    cache_hits: std::cell::Cell<u32>,
}

impl Context<'_> {
    fn playback_is_absent(&self) -> bool {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.playback.is_none()
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            true
        }
    }

    #[cfg(any(test, feature = "storage-test-hooks"))]
    fn point(&self, point: Point) {
        if let Some(observer) = self.observer {
            (observer.0)(point);
        }
    }
    #[cfg(any(test, feature = "storage-test-hooks"))]
    fn phase_point(&self, point: Point) {
        if catch_unwind(AssertUnwindSafe(|| self.point(point))).is_err() {
            let index = match point {
                Point::BeforeAdmission(index)
                | Point::AfterAdmission(index)
                | Point::BeforeCheck(index)
                | Point::AfterCheckAdmission(index)
                | Point::BeforeClass(index)
                | Point::BeforeSummary(index)
                | Point::BeforeTestVerdict(index)
                | Point::BeforeHookStart(index) => Some(index),
                #[cfg(feature = "storage-test-hooks")]
                Point::BeforeRunMkdir(index)
                | Point::BeforeRecipeCompletion(index)
                | Point::BeforeCwdMeasure(index)
                | Point::BeforeCwdClear(index)
                | Point::BeforeRecordEnqueue(index) => Some(index),
                #[cfg(feature = "storage-test-hooks")]
                Point::FileIo { execution, .. } => Some(execution),
                _ => None,
            };
            record_internal_at(
                self.cancel,
                Invariant::JobEvidence,
                InternalLocus::Phase {
                    phase: "finalization",
                },
                index,
            );
        }
    }

    async fn execute(
        &self,
        plan: PlannedExecution,
        target: &TargetState<'_>,
        executor: &mut dyn Executor,
        persistence: &mut dyn Persistence,
        report_refused: bool,
        admission_closed: &mut bool,
    ) -> ExecutionReport {
        Box::pin(self.execute_inner(
            plan,
            target,
            executor,
            persistence,
            report_refused,
            admission_closed,
            &mut None,
            None,
        ))
        .await
    }

    // The optional iteration state owns deferred persistence and release handles;
    // ordinary execution keeps the same admission and finalization path.
    #[allow(clippy::too_many_arguments)]
    async fn execute_inner(
        &self,
        plan: PlannedExecution,
        target: &TargetState<'_>,
        executor: &mut dyn Executor,
        persistence: &mut dyn Persistence,
        report_refused: bool,
        admission_closed: &mut bool,
        iteration: &mut Option<stress::IterationExecution>,
        execution_cancel: Option<crate::supervisor::CancelToken>,
    ) -> ExecutionReport {
        let execution_cancel = execution_cancel.unwrap_or_else(|| self.cancel.token());
        let execution_index = if iteration.is_some() {
            plan.index
        } else {
            plan.index - self.cache_hits.get()
        };

        let admitted_at = std::time::Instant::now();
        let report_run = if iteration.is_some() {
            None
        } else {
            Some({
                let mut state = self.cancel.lock();
                if state.intent.is_some() {
                    return skipped(plan, SkipReason::Cancelled);
                }
                let run = RunId(format!("r{:05}", state.next_run));
                state.next_run += 1;
                run
            })
        };
        let run = match (iteration.as_ref(), &report_run) {
            (Some(state), _) => RunIdentity::Iteration(state.id),
            (_, Some(run)) => RunIdentity::Report(run.clone()),
            _ => unreachable!("execution identity"),
        };
        #[cfg(any(test, feature = "storage-test-hooks"))]
        self.phase_point(Point::AfterAdmission(plan.index));
        if let Some(run) = &report_run {
            self.runs.borrow_mut().insert(plan.index, run.clone());
        }
        let directory = iteration.as_ref().map_or_else(
            || self.dir.join(&*run.as_str()),
            |state| state.id.directory(self.dir),
        );
        let planned_dir = crate::jobs::plan::RunLayout::new(self.dir, plan.index as usize).dir;
        let staged = if let Some(iteration) = iteration.as_mut() {
            std::mem::take(&mut iteration.staged)
        } else {
            self.staged
                .get(&plan.index)
                .into_iter()
                .flatten()
                .map(|file| {
                    let mut file = file.clone();
                    file.destination = file
                        .destination
                        .strip_prefix(&planned_dir)
                        .expect("planned judge scratch")
                        .components()
                        .fold(directory.clone(), |p, c| p.join(c));
                    if let Some(source) = &mut file.source {
                        if let Ok(relative) = source.strip_prefix(self.dir) {
                            let mut components = relative.components();
                            if let Some(index) = components
                                .next()
                                .and_then(|c| c.as_os_str().to_str())
                                .and_then(|c| c.strip_prefix('r'))
                                .and_then(|n| n.parse::<u32>().ok())
                            {
                                // Only the fixed `output` copies a solution capture; copy
                                // its frozen length, never what the file holds now.
                                if file.destination == directory.join("cwd").join("output")
                                    || file.destination == directory.join("cwd").join("run1")
                                    || file.destination == directory.join("input")
                                {
                                    file.bytes = self.frozen_outputs.borrow().get(&index).copied();
                                }
                                if let Some(run) = self.runs.borrow().get(&index) {
                                    *source = components
                                        .fold(self.dir.join(run.as_str()), |p, c| p.join(c));
                                }
                            }
                        }
                    }
                    file
                })
                .collect()
        };
        let io = self
            .file_io
            .filter(|_| matches!(plan.role, Role::Test { .. } | Role::Pass { .. }));
        let stage_input =
            io.and_then(|io| io.input.as_ref())
                .map(|name| crate::supervisor::StagedInput {
                    name: name.as_str().into(),
                    source: plan
                        .test
                        .as_ref()
                        .expect("frozen solution input")
                        .input
                        .path
                        .clone(),
                });
        #[cfg(any(
            target_os = "linux",
            target_os = "macos",
            all(test, feature = "storage-test-hooks")
        ))]
        let io_state = io.map(|_| crate::supervisor::file_io::FileIoState::default());
        let stdin = if stage_input.is_some() {
            None
        } else if matches!(plan.role, Role::Pass { pass: 2, .. }) {
            Some(directory.join("input"))
        } else if matches!(plan.role, Role::Validator { .. }) {
            Some(directory.join("cwd").join("input"))
        } else {
            plan.stdin.clone()
        };
        let recipe = if plan.stage == Stage::Build {
            target
                .pending
                .as_ref()
                .map(|pending| PreparationRecipe::Target(Box::new(pending.stage_recipe())))
        } else if matches!(plan.recipe, Recipe::TargetRun) {
            target
                .validated
                .as_ref()
                .map(|build| PreparationRecipe::Target(Box::new(build.stage_recipe())))
                .or_else(|| {
                    target
                        .free
                        .as_ref()
                        .map(|free| PreparationRecipe::Target(Box::new(free.stage_recipe())))
                })
        } else {
            Some(PreparationRecipe::Stage(plan.recipe.clone()))
        };
        let preparation = RunPreparation {
            release: None,
            staged,
            budget: self.budget.clone(),
            directory: directory.clone(),
            recipe,
            owner: self.owner.clone(),
            #[cfg(feature = "storage-test-hooks")]
            observation: self.observer.cloned(),
            #[cfg(feature = "storage-test-hooks")]
            execution: plan.index,
        };
        let prepared = caught(async {
            executor
                .prepare_run(preparation, execution_cancel.clone())
                .await
        })
        .await;
        let PreparedRun {
            mut stage,
            mut failure,
            writable,
            interrupted,
            scratch,
        } = prepared.unwrap_or(PreparedRun {
            stage: None,
            failure: None,
            writable: false,
            interrupted: false,
            scratch: None,
        });
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(i) = self
            .playback
            .and_then(|p| p.source.interactor.as_ref())
            .filter(|_| matches!(plan.role, Role::Interactor { .. }))
        {
            if let Some(stage) = &mut stage {
                playback::configure_interactor(stage, &directory, i);
            }
        }
        if let Some(os_error) = self.external_setup_failed.take() {
            failure = Some(StartFailure {
                reason: NotStartedReason::Setup,
                api: None,
                os_error: Some(os_error),
                invalid_limit: None,
            });
        }
        if let (Some(iteration), Some(stage)) = (iteration.as_ref(), stage.as_mut()) {
            use stress::BatchRole;
            let args = match &mut stage.command {
                crate::exec::ResolvedCommand::Argv { args, .. }
                | crate::exec::ResolvedCommand::Shell { args, .. } => args,
            };
            let cwd = directory.join("cwd");
            match iteration.id.role {
                BatchRole::Generator => {
                    if let Some(size) = iteration.size {
                        for (index, fragments) in &stage.size_arguments {
                            let mut value = std::ffi::OsString::new();
                            for fragment in fragments {
                                match fragment {
                                    Some(literal) => value.push(literal),
                                    None => value.push(size.to_string()),
                                }
                            }
                            args[*index] = value;
                        }
                    }
                    args.push(iteration.seed.to_string().into());
                }
                BatchRole::Validator
                    if iteration.validator_profile == report::JudgeProfile::Simple =>
                {
                    args.push(cwd.join("input").into())
                }
                BatchRole::Checker
                | BatchRole::BruteChecker
                | BatchRole::CandidateChecker
                | BatchRole::BruteBridge
                | BatchRole::CandidateBridge => {
                    args.extend([
                        cwd.join("input").into(),
                        cwd.join("output").into(),
                        cwd.join("answer").into(),
                    ]);
                    if iteration.checker_profile == report::JudgeProfile::Testlib
                        || matches!(
                            iteration.id.role,
                            BatchRole::BruteBridge | BatchRole::CandidateBridge
                        )
                    {
                        args.extend([cwd.join("report").into(), "-appes".into()]);
                    }
                    if iteration.checker_run1
                        && matches!(
                            iteration.id.role,
                            BatchRole::BruteChecker | BatchRole::CandidateChecker
                        )
                    {
                        args.push(cwd.join("run1").into());
                    }
                }
                _ => {}
            }
        }
        if let (Role::Pass { pass, .. }, Some(stage)) = (&plan.role, &mut stage) {
            stage.environment.retain(|(key, _)| {
                if cfg!(windows) {
                    !key.as_encoded_bytes().eq_ignore_ascii_case(b"CPF_RUN")
                } else {
                    key != "CPF_RUN"
                }
            });
            stage
                .environment
                .push(("CPF_RUN".into(), pass.to_string().into()));
            // Each pass always owns a fresh private workspace.
            stage.set_cwd(directory.join("cwd"), self.platform);
            stage.shared_cwd = false;
        }
        if plan.stage == Stage::Hook {
            if let Some(stage) = &mut stage {
                let mut injected = vec![
                    ("CPF_HOOK_DEPTH", std::ffi::OsString::from("1")),
                    ("CPF_WORKSPACE", self.workspace.as_os_str().to_owned()),
                    ("CPF_JOB_ID", std::ffi::OsString::from(self.job_id)),
                ];
                if let Some(problem) = self.problem {
                    injected.push(("CPF_PROBLEM_ID", std::ffi::OsString::from(&problem.id)));
                    injected.push(("CPF_PROBLEM_DIR", problem.dir.as_os_str().to_owned()));
                }
                for (name, value) in injected {
                    // Last, never overridable (config §4.3); Windows names
                    // compare ASCII case-insensitively like the reserved prefix.
                    stage.environment.retain(|(key, _)| {
                        if cfg!(windows) {
                            !key.as_encoded_bytes().eq_ignore_ascii_case(name.as_bytes())
                        } else {
                            key != name
                        }
                    });
                    stage.environment.push((name.into(), value));
                }
            }
        }
        // A judge-staging budget refusal is part of an iteration run's
        // admission (stress §6.2: `retention_budget`, admission closes). An
        // ordinary run keeps its established `not_started{setup}` record.
        if let Some(failure) = failure
            .as_mut()
            .filter(|f| iteration.is_none() && f.reason == NotStartedReason::RetentionBudget)
        {
            failure.reason = NotStartedReason::Setup;
        }
        if failure
            .as_ref()
            .is_some_and(|f| f.reason == NotStartedReason::RetentionBudget)
        {
            *admission_closed = true;
        }
        let command = stage
            .as_ref()
            .and_then(|s| s.launch_command(self.platform).ok());
        let policies = stage
            .as_ref()
            .map_or([crate::supervisor::Exceed::Discard; 2], |s| {
                [exceed(s.stdout.policy), exceed(s.stderr.policy)]
            });
        let mut metadata = None;
        let mut resources = None;
        if failure.is_none() && stage.is_some() && command.is_some() {
            let amount = if matches!(plan.role, Role::Raw) && self.playback_is_absent() {
                Some(0) // Console forwarding retains no output files (E §5.4).
            } else {
                stage.as_ref().and_then(|s| {
                    s.stdout
                        .bytes
                        .value
                        .checked_add(s.stderr.bytes.value)
                        .and_then(|amount| {
                            amount.checked_add(if io.is_some_and(|io| io.output.is_some()) {
                                s.stdout.bytes.value
                            } else {
                                0
                            })
                        })
                })
            };
            let reservations = if report_refused {
                None
            } else {
                amount.and_then(|amount| reserve(self.budget, amount))
            };
            let input_reservation = if stage_input.is_some() {
                Some(
                    self.budget
                        .reserve(plan.test.as_ref().expect("frozen input").input.len),
                )
            } else {
                None
            };
            let reservations =
                reservations.filter(|_| input_reservation.as_ref().is_none_or(Result::is_ok));
            if let Some((streams, meta)) = reservations {
                #[allow(unused_mut)] // Linux carves the marker out of the fixed metadata allowance.
                let mut meta = meta;
                #[cfg(target_os = "linux")]
                let cgroup_marker = meta.split(4096);
                metadata = Some(meta);
                resources = Some(RunResources {
                    #[cfg(target_os = "linux")]
                    cgroup_marker,
                    release: None,
                    #[cfg(any(
                        target_os = "linux",
                        target_os = "macos",
                        all(test, feature = "storage-test-hooks")
                    ))]
                    file_io: io_state.as_ref().map(|state| {
                        Box::new(crate::supervisor::file_io::FileIoSetup {
                            cwd: directory.join("cwd"),
                            input: stage_input.clone(),
                            output: io.and_then(|io| io.output.as_ref()).map(|name| {
                                crate::supervisor::OutputFileSpec {
                                    name: name.as_str().into(),
                                    budget: stage.as_ref().expect("stage").stdout.bytes.value,
                                }
                            }),
                            destination: directory.join("out").join("output"),
                            reservation: input_reservation.and_then(Result::ok),
                            owner: self.owner.clone(),
                            state: state.clone(),
                            #[cfg(feature = "storage-test-hooks")]
                            observation: self.observer.cloned(),
                            #[cfg(feature = "storage-test-hooks")]
                            execution: plan.index,
                            #[cfg(all(test, feature = "storage-test-hooks"))]
                            hooks: None,
                        })
                    }),
                    reservation: streams,
                    _owner: self.owner.clone(),
                    retained_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
                });
            } else {
                *admission_closed = true;
                if let Some(parallel) = &self.parallel {
                    parallel.closed.set(true);
                }
                failure = Some(StartFailure {
                    reason: NotStartedReason::RetentionBudget,
                    api: None,
                    os_error: None,
                    invalid_limit: None,
                });
            }
        }
        let spec = stage.zip(command).map(|(resolved, command)| {
            let mut spec = ExecutionSpec {
                playback: !self.playback_is_absent()
                    && matches!(plan.role, Role::Raw | Role::Interactor { .. }),
                connected_peer: None,
                run: run.clone(),
                execution: execution_index,
                stage: plan.stage,
                role: plan.role.clone(),
                command,
                stdin,
                stage_input,
                output_file: io.and_then(|io| io.output.as_ref()).map(|name| {
                    crate::supervisor::OutputFileSpec {
                        name: name.as_str().into(),
                        budget: resolved.stdout.bytes.value,
                    }
                }),
                resolved,
                directory: directory.clone(),
                digest: None,
                output_events: self.output_events,
            };
            spec.digest = Some(spec.spec_digest());
            Arc::new(spec)
        });
        let encoded_spec = spec
            .as_ref()
            .and_then(|s| crate::report::wire::encode_spec(&s.wire_spec()).ok());
        if spec.is_some() && encoded_spec.is_none() {
            failure = Some(StartFailure {
                reason: NotStartedReason::SpecTooLarge,
                api: None,
                os_error: None,
                invalid_limit: None,
            });
        }
        let retained_bytes = resources.as_ref().map_or_else(
            || Arc::new(std::sync::atomic::AtomicU64::new(0)),
            RunResources::retained_counter,
        );
        let release = if iteration.is_some() || self.parallel.is_some() {
            resources
                .as_mut()
                .map_or_else(stress::RunRelease::not_held, RunResources::track_release)
        } else {
            stress::RunRelease::not_held()
        };
        if let Some(parallel) = &self.parallel {
            parallel
                .releases
                .borrow_mut()
                .entry(plan.index)
                .or_default()
                .push(release.clone());
        }
        if iteration.is_some() && metadata.is_none() && !*admission_closed {
            metadata = self.budget.reserve(METADATA).ok();
            if metadata.is_none() {
                *admission_closed = true;
                if let Some(parallel) = &self.parallel {
                    parallel.closed.set(true);
                }
                failure = Some(StartFailure {
                    reason: NotStartedReason::RetentionBudget,
                    api: None,
                    os_error: None,
                    invalid_limit: None,
                });
            }
        }
        // Specs enter the queue at admission, before process creation. Split
        // the fixed allowance so queued requests own independent reservations.
        if iteration.is_none() {
            let spec_metadata = metadata.as_mut().and_then(|r| r.split(512 * 1024));
            let enqueued = caught(async {
                persistence
                    .enqueue(PendingArtifacts {
                        finalized: false,
                        run: report_run.clone().expect("ordinary run"),
                        execution: execution_index,
                        spec: spec.clone(),
                        record: None,
                        metadata: spec_metadata,
                        writable,
                        owner: self.owner.clone(),
                    })
                    .await
            })
            .await;
            if enqueued.is_err() {
                record_internal(
                    self.cancel,
                    Invariant::JobEvidence,
                    InternalLocus::Execution { index: plan.index },
                );
            }
        }
        let record = if let Some(failure) = failure {
            Some(Arc::new(ExecutionRecord::NotStarted(failure)))
        } else if let (Some(spec), Some(resources)) = (&spec, resources) {
            // Cancellation after admission is a record, not skipped coverage.
            if self.cancel.lock().intent.is_some() || execution_cancel.is_cancelled() {
                Some(Arc::new(ExecutionRecord::NotStarted(StartFailure {
                    reason: NotStartedReason::CancelledBeforeStart,
                    api: None,
                    os_error: None,
                    invalid_limit: None,
                })))
            } else {
                if let Some(iteration) = iteration.as_ref() {
                    self.events.offer(EventPayload::stress_run_started(
                        iteration.id,
                        plan.stage,
                        spec.digest,
                    ));
                } else {
                    self.events.offer(EventPayload::RunStarted {
                        persistent: None,
                        run: report_run.clone().expect("ordinary run"),
                        execution: execution_index,
                        stage: plan.stage,
                        role: plan.role.clone(),
                        digest: spec.digest,
                    });
                }
                caught(async {
                    let events = RunEvents {
                        events: self.events.clone(),
                        run: run.clone(),
                        output: self.output_events,
                    };
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    if let Some(playback) = self
                        .playback
                        .filter(|_| matches!(plan.role, Role::Raw | Role::Interactor { .. }))
                    {
                        let (record, observation) = executor
                            .execute_playback(
                                spec.clone(),
                                execution_cancel.clone(),
                                events,
                                resources,
                                playback.source.transcript.clone(),
                                playback.eager,
                                self.budget.clone(),
                            )
                            .await;
                        self.playback_observation.replace(Some(observation));
                        return record;
                    }
                    executor
                        .execute(spec.clone(), execution_cancel.clone(), events, resources)
                        .await
                })
                .await
                .ok()
                .map(Arc::new)
            }
        } else {
            None
        };
        if matches!(
            plan.role,
            Role::Test { .. } | Role::Pass { .. } | Role::Bridge { .. }
        ) {
            if let Some(ExecutionRecord::Started(root)) = record.as_deref() {
                let bytes = match &root.output_file {
                    Some(report::OutputFile::Collected { bytes, .. }) => Some(*bytes),
                    None => root.stdout.as_ref().map(|capture| capture.stored),
                    _ => None,
                };
                if let Some(bytes) = bytes {
                    self.frozen_outputs.borrow_mut().insert(plan.index, bytes);
                }
            }
        }
        if let Some(iteration) = iteration.as_mut() {
            iteration.finalized_at = tokio::time::Instant::now();
        }
        let writable = writable && metadata.is_some();
        #[cfg(feature = "storage-test-hooks")]
        self.point(Point::BeforeRecordEnqueue(plan.index));
        // Enqueue finalized evidence before deriving anything or comparing.
        // Iterations retain the whole metadata reservation until R5.
        if iteration.is_none() {
            let enqueued = caught(async {
                persistence
                    .enqueue(PendingArtifacts {
                        finalized: true,
                        run: report_run.clone().expect("ordinary run"),
                        execution: execution_index,
                        spec: spec.clone(),
                        record: record.clone(),
                        metadata: metadata.take(),
                        writable,
                        owner: self.owner.clone(),
                    })
                    .await
            })
            .await;
            if enqueued.is_err() {
                record_internal(
                    self.cancel,
                    Invariant::JobEvidence,
                    InternalLocus::Execution { index: plan.index },
                );
            }
        }
        let extracted_counter = scratch
            .as_ref()
            .map(judge_files::Scratch::extracted_counter);
        let staging_release = scratch
            .as_ref()
            .map_or_else(stress::RunRelease::not_held, judge_files::Scratch::release);
        let mut result = ExecutionResult {
            coverage: Coverage::Admitted,
            class: None,
            invariant: Some(Invariant::RecordMissing),
        };
        let mut summary = None;
        let mut auxiliary = Vec::new();
        // Extract judge evidence before removing staged scratch and measuring cwd.
        let judge = if matches!(
            plan.role,
            Role::Checker { .. }
                | Role::Validator { .. }
                | Role::Bridge { .. }
                | Role::Interactor { .. }
        ) || scratch.is_some()
        {
            judge_files::finish(
                self.owner.clone(),
                record.clone(),
                scratch,
                &self.cwd_walker,
                executor,
                // An iteration's plan index is its role slot, never a key of
                // the job plan's testlib map.
                match iteration.as_ref() {
                    Some(iteration) => iteration.testlib,
                    None => self.testlib.get(&plan.index).copied(),
                }
                .map(|scoring| {
                    Box::new(judge_files::ReportRequest {
                        directory: directory.clone(),
                        budget: self.budget.clone(),
                        scoring,
                        policies,
                        retained: extracted_counter,
                    })
                }),
                iteration.as_ref().map(|_| {
                    let release = stress::RunRelease::default();
                    auxiliary.push(release.clone());
                    release
                }),
            )
            .await
        } else {
            judge_files::Finished {
                evidence: None,
                stderr: None,
                kept_bytes: 0,
                kept: false,
                cwd: Ok(()),
            }
        };
        if let Some(record) = &record {
            // An invalid-limit refusal derives no summary and keeps its cwd/.
            let invalid_limit = matches!(
                record.as_ref(),
                ExecutionRecord::NotStarted(failure) if failure.invalid_limit.is_some()
            );
            let cwd_result = if let Err(note) = judge.cwd {
                // A scratch worker that did not finish may still own cwd
                // paths; never start a competing measurement or removal.
                Err(note)
            } else if let Some(limit) = self.cwd_bytes.filter(|_| {
                plan.stage != Stage::Build
                    && !invalid_limit
                    && spec.as_ref().is_some_and(|s| !s.resolved.shared_cwd)
            }) {
                cwd::finish(
                    self.owner.clone(),
                    directory.join("cwd"),
                    limit,
                    judge.kept_bytes,
                    execution_cancel.clone(),
                    &self.cwd_walker,
                    iteration.as_ref().map(|_| {
                        let release = stress::RunRelease::default();
                        auxiliary.push(release.clone());
                        release
                    }),
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    io_state.clone(),
                    #[cfg(feature = "storage-test-hooks")]
                    self.observer.cloned(),
                    #[cfg(feature = "storage-test-hooks")]
                    plan.index,
                )
                .await
            } else {
                Ok(None)
            };
            result.coverage = match record.as_ref() {
                ExecutionRecord::Started(_) => Coverage::Started,
                ExecutionRecord::Transferred => Coverage::Transferred,
                ExecutionRecord::NotStarted(failure) => Coverage::NotStarted {
                    reason: failure.reason,
                },
            };
            result.invariant = None;
            let derived = catch_unwind(AssertUnwindSafe(|| -> Result<(), Invariant> {
                #[cfg(any(test, feature = "storage-test-hooks"))]
                self.point(Point::BeforeClass(plan.index));
                if matches!(record.as_ref(), ExecutionRecord::NotStarted(failure) if failure.invalid_limit.is_some())
                {
                    return Err(Invariant::SummaryUnderivable);
                }
                let mut input = record.input(
                    matches!(
                        plan.role,
                        Role::Test { .. } | Role::Pass { .. } | Role::Bridge { .. }
                    ) && io.is_none_or(|io| io.output.is_none()),
                    policies,
                );
                input.cwd_overflow_bytes = cwd_result.ok().flatten();
                #[cfg(test)]
                {
                    input.cwd_overflow_bytes =
                        executor.cwd_overflow(&run).or(input.cwd_overflow_bytes);
                }
                let mut notes = report::run_notes(&input);
                if let Err(note) = cwd_result {
                    notes.push(note);
                }
                result.class = Some(report::classify_run(&input));
                #[cfg(any(test, feature = "storage-test-hooks"))]
                self.point(Point::BeforeSummary(plan.index));
                summary = Some(Arc::new(RunSummary {
                    observation: summary_observation(record, self.dir, admitted_at.elapsed()),
                    class: result.class.clone().expect("derived class"),
                    record: record.clone(),
                    deadline: spec.as_ref().map_or(Duration::ZERO, |s| {
                        Duration::from_millis(s.resolved.deadline.milliseconds.value)
                    }),
                    notes,
                    cwd_overflow_bytes: input.cwd_overflow_bytes,
                }));
                Ok(())
            }));
            if !matches!(derived, Ok(Ok(()))) {
                result.invariant = Some(Invariant::SummaryUnderivable);
            }
        }
        if let Some(summary) = &summary {
            if let Some(iteration) = iteration.as_ref() {
                self.events.offer(EventPayload::stress_run_finished(
                    iteration.id,
                    summary.clone(),
                ));
            } else {
                self.events.offer(EventPayload::RunFinished {
                    run: report_run.clone().expect("ordinary run"),
                    summary: summary.clone(),
                });
            }
        }
        if let Some(iteration) = iteration.as_mut() {
            if let Some(record) = &record {
                iteration.retirement = Some(stress::RetirementRun {
                    id: iteration.id,
                    encoded_spec,
                    digest: spec.as_ref().and_then(|s| s.digest),
                    record: record.clone(),
                    metadata,
                    writable,
                    release,
                    retained_bytes,
                    staging_release,
                    auxiliary,
                });
            }
        }
        ExecutionReport {
            io_warnings: {
                #[cfg(any(
                    target_os = "linux",
                    target_os = "macos",
                    all(test, feature = "storage-test-hooks")
                ))]
                {
                    io_state
                        .as_ref()
                        .map_or_else(Vec::new, |state| state.warnings())
                }
                #[cfg(not(any(
                    target_os = "linux",
                    target_os = "macos",
                    all(test, feature = "storage-test-hooks")
                )))]
                {
                    Vec::new()
                }
            },
            judge_stderr: judge.stderr,
            judge_evidence: judge.evidence,
            judge_scratch_kept: judge.kept,
            plan,
            run: report_run,
            program: spec.as_ref().map(|s| s.command.program.clone()),
            // Report §4.5: `spec` is null only for skipped executions and for
            // cancellation that interrupted run preparation (E §3.4).
            spec: (!interrupted).then(|| ArtifactRef {
                digest: spec.as_ref().and_then(|s| s.digest),
                ..ArtifactRef::memory()
            }),
            record: record.as_ref().map(|_| ArtifactRef::memory()),
            summary,
            result,
            evidence: record,
        }
    }

    fn output_file(&self, execution: &ExecutionReport) -> Option<report::OutputFile> {
        self.file_io.and_then(|io| io.output.as_ref())?;
        Some(match execution.evidence.as_deref() {
            Some(ExecutionRecord::Started(root)) => root
                .output_file
                .clone()
                .unwrap_or(report::OutputFile::NotAttempted),
            _ => report::OutputFile::NotAttempted,
        })
    }
    fn test_result(&self, execution: &ExecutionReport) -> ExecutionResult {
        let mut result = execution.result.clone();
        if let (Some(class), Some(output)) = (&result.class, self.output_file(execution)) {
            result.class = Some(report::file_test_class(class, &output));
        }
        result
    }

    fn check(
        &self,
        execution: &ExecutionReport,
        answer: &FrozenAnswer,
        comparator: &Comparator,
    ) -> report::CheckOutcome {
        let (admission, comparison) = self.comparison(execution, answer, comparator);
        catch_unwind(AssertUnwindSafe(|| {
            let _state = self.cancel.lock();
            if let Some(output) = self.output_file(execution) {
                return report::file_test_outcome(
                    &execution.result,
                    admission,
                    matches!(answer, FrozenAnswer::Present { .. }),
                    &comparison,
                    &output,
                )
                .1;
            }
            report::check_outcome(
                &execution.result,
                admission,
                matches!(answer, FrozenAnswer::Present { .. }),
                &comparison,
            )
        }))
        .unwrap_or_else(|_| report::CheckOutcome {
            kind: report::CheckKind::InternalError {
                invariant: Invariant::CheckEvidence,
            },
            diagnostic: matches!(execution.result.coverage, Coverage::Started)
                && execution
                    .result
                    .class
                    .as_ref()
                    .is_some_and(RunClass::diagnostic)
                && admission != CheckAdmission::IntentBeforeAdmission,
        })
    }

    fn comparison(
        &self,
        execution: &ExecutionReport,
        answer: &FrozenAnswer,
        comparator: &Comparator,
    ) -> (CheckAdmission, Comparison) {
        let mut admission = CheckAdmission::NoIntent;
        let comparison = catch_unwind(AssertUnwindSafe(|| {
            if self.file_io.is_some() {
                crate::storage::crash::barrier("file_io.before_check");
            }
            #[cfg(any(test, feature = "storage-test-hooks"))]
            self.point(Point::BeforeCheck(execution.plan.index));
            admission = if self.cancel.lock().intent.is_some() {
                CheckAdmission::IntentBeforeAdmission
            } else {
                CheckAdmission::NoIntent
            };
            #[cfg(any(test, feature = "storage-test-hooks"))]
            self.point(Point::AfterCheckAdmission(execution.plan.index));
            // Pure derivation decides eligibility, including orphan inputs.
            let probe =
                report::check_outcome(&execution.result, admission, false, &Comparison::NotRun);
            if !matches!(probe.kind, report::CheckKind::Unchecked) {
                return Comparison::NotRun;
            }
            if self
                .output_file(execution)
                .is_some_and(|o| !matches!(o, report::OutputFile::Collected { .. }))
            {
                return Comparison::NotRun;
            }
            let FrozenAnswer::Present { path, .. } = answer else {
                return Comparison::NotRun;
            };
            let read = || -> std::io::Result<_> {
                let answer = fs::read(path)?;
                let (output, complete) =
                    if let Some(report::OutputFile::Collected { path, .. }) =
                        self.output_file(execution)
                    {
                        let path = path
                            .split('/')
                            .fold(self.dir.to_path_buf(), |p, c| p.join(c));
                        (fs::read(path)?, true)
                    } else {
                        let capture = execution
                            .evidence
                            .as_deref()
                            .and_then(ExecutionRecord::stdout)
                            .ok_or_else(|| std::io::Error::other("missing stdout capture"))?;
                        (
                            match &capture.sink {
                                Some(path) => fs::read(path)?,
                                None => capture.retained.clone(),
                            },
                            capture.complete(),
                        )
                    };
                Ok(crate::compare::check(
                    comparator,
                    &output,
                    Some(&answer),
                    complete,
                ))
            };
            match read() {
                Ok(outcome) => Comparison::Outcome(outcome),
                Err(error) => Comparison::IoError {
                    os_error: error.raw_os_error(),
                },
            }
        }))
        .unwrap_or(Comparison::InternalError {
            invariant: Invariant::CheckEvidence,
        });
        (admission, comparison)
    }
}

fn skipped(plan: PlannedExecution, reason: SkipReason) -> ExecutionReport {
    ExecutionReport {
        io_warnings: Vec::new(),
        judge_stderr: None,
        judge_evidence: None,
        judge_scratch_kept: false,
        plan,
        run: None,
        program: None,
        spec: None,
        record: None,
        summary: None,
        evidence: None,
        result: ExecutionResult {
            coverage: Coverage::Skipped { reason },
            class: None,
            invariant: None,
        },
    }
}
fn reserve(budget: &Arc<JobBudget>, streams: u64) -> Option<(Reservation, Reservation)> {
    streams.checked_add(METADATA)?;
    let streams = budget.reserve(streams).ok()?;
    let metadata = budget.reserve(METADATA).ok()?;
    Some((streams, metadata))
}
fn eligible(verdict: JobVerdict) -> bool {
    !matches!(
        verdict,
        JobVerdict::Cancelled | JobVerdict::Infrastructure | JobVerdict::InternalError
    )
}
fn record_internal(cancel: &CancelState, invariant: Invariant, locus: InternalLocus) {
    record_internal_at(cancel, invariant, locus, None);
}
fn record_internal_at(
    cancel: &CancelState,
    invariant: Invariant,
    locus: InternalLocus,
    plan_index: Option<u32>,
) {
    let mut state = cancel.lock();
    let index = state.internal_plan.as_ref().map(|indices| {
        plan_index.unwrap_or_else(|| match &locus {
            InternalLocus::Execution { index } => *index,
            InternalLocus::Test { test } => indices.get(test).copied().unwrap_or(u32::MAX),
            InternalLocus::Build => 0,
            _ => u32::MAX,
        })
    });
    let earlier = index
        .zip(state.internal_index)
        .is_some_and(|(new, old)| new < old);
    if state.internal.is_none() || earlier {
        state.internal = Some(InternalFailure { invariant, locus });
        state.internal_index = index;
    }
}
pub(super) fn exceed(policy: CapPolicy) -> crate::supervisor::Exceed {
    match policy {
        CapPolicy::Kill => crate::supervisor::Exceed::Kill,
        CapPolicy::Discard => crate::supervisor::Exceed::Discard,
    }
}
fn caught<T>(future: impl Future<Output = T>) -> impl Future<Output = Result<T, ()>> {
    let mut future = Box::pin(future);
    poll_fn(
        move |cx| match catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(cx))) {
            Ok(Poll::Ready(value)) => Poll::Ready(Ok(value)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(_) => Poll::Ready(Err(())),
        },
    )
}
/// Count the entries the plan can serialize, including skipped commands. A
/// `cmd` job opens a `tests[]` entry for each run of consecutive commands
/// on the same test (see `run`), so runs are counted, not distinct ids.
fn report_populations(kind: JobKind, plan: &[PlannedExecution], selected: usize) -> (usize, usize) {
    let tests = match kind {
        JobKind::Test | JobKind::Submit => selected,
        JobKind::Cmd => {
            let mut previous = None;
            let mut runs = 0;
            for id in plan
                .iter()
                .filter_map(|v| v.test.as_ref().map(|v| v.id.as_str()))
            {
                if previous != Some(id) {
                    runs += 1;
                    previous = Some(id);
                }
            }
            runs
        }
        _ => 0,
    };
    let aggregates = plan
        .iter()
        .filter_map(|v| match &v.role {
            Role::Command { test, .. } => Some(test),
            _ => None,
        })
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    (tests, aggregates)
}
fn aggregate(executions: &[ExecutionReport]) -> Vec<Aggregate> {
    let mut groups: Vec<(Aggregate, Vec<Duration>)> = Vec::new();
    for execution in executions {
        let Role::Command { test, .. } = &execution.plan.role else {
            continue;
        };
        let position = groups
            .iter()
            .position(|(group, _)| &group.test == test)
            .unwrap_or_else(|| {
                groups.push((
                    Aggregate {
                        test: test.clone(),
                        iterations: 0,
                        succeeded: 0,
                        wall: None,
                    },
                    Vec::new(),
                ));
                groups.len() - 1
            });
        let (group, walls) = &mut groups[position];
        group.iterations += 1;
        if execution.result.class == Some(RunClass::ExitedZero) {
            group.succeeded += 1;
            if let Some(ExecutionRecord::Started(root)) = execution.evidence.as_deref() {
                if let Some(wall) = root.timing.wall {
                    walls.push(wall);
                }
            }
        }
    }
    groups
        .into_iter()
        .map(|(mut group, mut walls)| {
            walls.sort_unstable();
            if !walls.is_empty() {
                group.wall = Some([
                    walls[0],
                    walls[(walls.len() - 1) / 2],
                    walls[walls.len() - 1],
                ]);
            }
            group
        })
        .collect()
}

fn summary_observation(record: &ExecutionRecord, job: &Path, setup: Duration) -> SummaryEvidence {
    match record {
        ExecutionRecord::Started(root) => SummaryEvidence {
            capture_files: [&root.stdout, &root.stderr].map(|stream| {
                stream
                    .as_ref()
                    .and_then(|capture| capture.sink.as_ref())
                    .and_then(|path| path.strip_prefix(job).ok())
                    .map(Path::to_owned)
            }),
            not_started_timing: None,
        },
        ExecutionRecord::NotStarted(_) | ExecutionRecord::Transferred => SummaryEvidence {
            capture_files: [None, None],
            not_started_timing: Some((setup, "polling")),
        },
    }
}

fn report_details(
    ready: &ReadyExecutionJob<'_>,
    capture: bool,
    comparator: Option<Comparator>,
    kind: JobKind,
) -> ReportDetails {
    let target = ready.target.as_ref().filter(|_| capture);
    ReportDetails {
        sessions: Vec::new(),
        replay: None,
        submission: None,
        stress: None,
        shape: None,
        roles: ready.judging.as_ref().map_or_else(Vec::new, |j| {
            j.roles.iter().map(|r| r.report.clone()).collect()
        }),
        problem: ready
            .problem
            .as_ref()
            .zip(ready.report.as_ref())
            .map(|(problem, report)| Problem {
                // Bindings carry the full identity; a bare name is a local problem.
                identity: if problem.id.contains(':') {
                    problem.id.clone()
                } else {
                    format!("local:{}", problem.id)
                },
                name: report.problem_name.clone(),
                kind: report.problem_kind.clone(),
                dir: problem.dir.clone(),
            }),
        target: target.map(|target| {
            let deadline = &target.run.deadline.milliseconds;
            let source = if target
                .judge_limits
                .as_ref()
                .is_some_and(|p| p.enforced_deadline_ms.is_some())
            {
                "judge"
            } else {
                match &deadline.provenance {
                    crate::config::Provenance::Cli { .. } => "cli",
                    crate::config::Provenance::Derived { .. } => "derived",
                    crate::config::Provenance::BuiltIn => "default",
                    _ => "configured",
                }
            };
            Target {
                judge_limits: target.judge_limits.clone(),
                debug: target.debug.clone().map(Into::into),
                name: if target.output_only.is_some() {
                    Some("solution".into())
                } else {
                    ready
                        .report
                        .as_ref()
                        .and_then(|report| report.target_name.clone())
                },
                pattern: target.output_only.clone(),
                language: target
                    .output_only
                    .is_none()
                    .then(|| target.language.value.clone()),
                profile: target.profile.as_ref().map(|p| p.value.clone()),
                build_free: target.build.is_none(),
                compare: comparator,
                check: ready.judging.as_ref().map(|j| j.check.report_config()),
                io: None,
                run_deadline: target
                    .output_only
                    .is_none()
                    .then_some((deadline.value.saturating_mul(1000), source)),
                published_limits: ready
                    .report
                    .as_ref()
                    .and_then(|report| report.published_limits),
                local_limits: configured_limits(&target.run.limits),
            }
        }),
        score: None,
        judge_fingerprint: ready.judging.as_ref().and_then(|j| j.judge_fingerprint),
        fingerprints: if let Some(target) = target.filter(|target| target.output_only.is_some()) {
            crate::storage::facts::fingerprint::tests_fingerprint(ready.manifest.entries())
                .ok()
                .map(|tests| {
                    (
                        crate::storage::outputs::fingerprint(
                            target.output_only.as_deref().expect("file target pattern"),
                            target.run.stdout.bytes.value,
                            ready
                                .capture_report
                                .as_ref()
                                .map_or(&[][..], |capture| &capture.outputs),
                        ),
                        tests,
                    )
                })
        } else {
            ready
                .judging
                .as_ref()
                .and_then(|j| j.fingerprints)
                .map(|(source, tests)| (Some(source), tests))
        },
        fact: (kind == JobKind::Test).then_some(Fact {
            outcome: FactOutcome::NotAttempted {
                reason: "not_completed",
            },
            warnings: Vec::new(),
        }),
        hooks: Vec::new(),
        hooks_dropped: 0,
        warnings: Vec::new(),
        warnings_dropped: 0,
        pre_delivery_exit: PreDeliveryExit {
            code: 0,
            reraise: None,
        },
        internal_message: "report derivation invariant failed".into(),
    }
}

fn configured_limits(limits: &crate::config::Limits) -> Vec<crate::supervisor::InstalledLimit> {
    use crate::supervisor::{InstalledLimit, LocalLimit, OuterRestriction};
    let mut result = Vec::new();
    for configured in [
        limits
            .address_space
            .as_ref()
            .map(|v| LocalLimit::AddressSpace { bytes: v.value }),
        limits
            .job_commit
            .as_ref()
            .map(|v| LocalLimit::JobCommit { bytes: v.value }),
        limits
            .cgroup_memory
            .as_ref()
            .map(|v| LocalLimit::CgroupMemory { bytes: v.value }),
        limits
            .sampled_memory
            .as_ref()
            .map(|v| LocalLimit::SampledMemory { bytes: v.value }),
        limits
            .cgroup_pids
            .as_ref()
            .map(|v| LocalLimit::CgroupPids { tasks: v.value }),
        limits
            .cpu_time
            .as_ref()
            .map(|v| LocalLimit::CpuTime { seconds: v.value }),
    ]
    .into_iter()
    .flatten()
    {
        result.push(InstalledLimit {
            swap: None,
            configured,
            inherited: None,
            effective_soft: None,
            effective_hard: None,
            normalised: 0,
            installed: None,
            mechanism: match configured {
                LocalLimit::CpuTime { .. } => "rlimit_cpu",
                LocalLimit::CgroupPids { .. } => "cgroup_pids_max",
                _ => "not_installed",
            },
            outer: if matches!(
                configured,
                LocalLimit::CpuTime { .. } | LocalLimit::SampledMemory { .. }
            ) {
                OuterRestriction::None
            } else {
                OuterRestriction::Unknown
            },
        });
    }
    result
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rerun_suffix(test: &TestReport, original: Option<&report::SessionVerdict>) -> String {
    match test.rerun.as_ref().and_then(|v| v.reproduced) {
        Some(true) => " | reproduced".into(),
        Some(false) => {
            let verdict = match original {
                None => "not_run",
                Some(original) => match original {
                    report::SessionVerdict::Passed => "passed",
                    report::SessionVerdict::Rejected { .. } => "rejected",
                    report::SessionVerdict::Scored { .. } => "scored",
                    report::SessionVerdict::WallDeadline => "wall_deadline",
                    report::SessionVerdict::OutputBudget => "output_budget",
                    report::SessionVerdict::MemoryLimit => "memory_limit",
                    report::SessionVerdict::CpuTimeLimit => "cpu_time_limit",
                    report::SessionVerdict::RuntimeError => "runtime_error",
                    report::SessionVerdict::SessionLimit => "session_limit",
                    report::SessionVerdict::Idle => "idle",
                    report::SessionVerdict::CheckerFailed { .. } => "checker_failed",
                    report::SessionVerdict::Unchecked { .. } => "unchecked",
                    report::SessionVerdict::Cancelled => "cancelled",
                    report::SessionVerdict::Infrastructure => "infrastructure",
                    report::SessionVerdict::InternalPolicyError => "internal_policy_error",
                },
            };
            format!(" | not reproduced (was {})", crate::human::human(verdict))
        }
        None => " | not compared".into(),
    }
}

#[cfg(test)]
pub(crate) mod tests;

/// Compact measured columns, shared by serial, parallel and final debug test lines.
pub(crate) fn render_test_label(
    display: &report::DisplayLabel,
    test: &TestReport,
    executions: &[ExecutionReport],
) -> String {
    let runs = executions.iter().filter(|e| {
        e.plan.index >= test.first_execution
            && e.plan.index < test.first_execution + test.execution_count
            && e.plan.stage == Stage::Run
    });
    let mut wall = None;
    let mut memory = None;
    for e in runs {
        if let Some(ExecutionRecord::Started(root)) = e.evidence.as_deref() {
            if let Some(value) = root.timing.wall {
                wall = Some(wall.unwrap_or(Duration::ZERO) + value);
            }
            for m in &root.measurements {
                if m.unit == crate::supervisor::Unit::Bytes {
                    if let Some(value) = m.value {
                        memory = Some(memory.unwrap_or(0).max(value));
                    }
                }
            }
        }
    }
    let rendered = report::render_label(display);
    let (verdict, cause) = rendered.split_once("  ").unwrap_or((&rendered, ""));
    let mut text = format!(
        "{verdict:<3}  {}",
        crate::human::duration(
            test.session
                .as_ref()
                .map(|s| s.timing.elapsed_us)
                .or_else(|| wall.map(|d| d.as_micros() as u64))
        )
    );
    if let Some(bytes) = memory {
        text.push_str(&format!("  {}", crate::human::size(bytes)));
    }
    if !cause.is_empty() {
        text.push_str(&format!("  {cause}"));
    }
    text
}
