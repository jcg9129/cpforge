//! Stress lends one live iteration to the execution and session paths.
use std::path::PathBuf;
use std::sync::Arc;

use super::*;
use crate::config::Comparator;
use crate::exec::ResolvedStage;
use crate::jobs::engine::{self as e, *};
use crate::report::{self as r, Coverage, RunClass};

/// Already validated templates. Role planning belongs to the command planner;
/// this adapter performs no configuration reads or OS creation. Instantiation
/// substitutes the run directory, the stdin path and the generator seed
/// argument (stress §§3.1-3.2), so a generator template carries no seed.
#[derive(Debug)]
pub struct StressRequest {
    pub size: Option<(u64, u64)>,
    pub shrink: Option<ShrinkBudget>,
    pub two_pass: Option<Box<crate::config::RunTwiceSettings>>,
    pub answer_none: bool,
    pub interactive: Option<Box<crate::config::CheckConfig>>,
    pub seeds: Option<r::SessionSeeds>,
    pub replay: Option<ReplayReport>,
    pub role_reports: Vec<r::RoleReport>,
    pub check_config: Option<Box<r::CheckConfig>>,
    pub input: Option<(PathBuf, u64)>,
    pub(crate) saver: Option<Box<FailureSaver>>,
    pub templates: BatchTemplates<Recipe>,
    pub assets: [Vec<crate::jobs::roles::StagedFile>; ROLE_SLOTS],
    pub schedule: Schedule,
    pub clock: Box<dyn StressClock>,
    pub comparator: Comparator,
    pub validator_profile: r::JudgeProfile,
    pub checker_profile: r::JudgeProfile,
    pub scoring: r::Scoring,
    pub min_score: Option<r::Score>,
    #[cfg(any(test, feature = "storage-test-hooks"))]
    pub counters: StressCounters,
}

impl StressRequest {
    pub(crate) fn generated(
        &self,
    ) -> impl Iterator<Item = (Role, crate::exec::DeferredStage)> + '_ {
        BatchRole::ORDER.into_iter().filter_map(move |role| {
            let template = self.templates.roles[role.index()].as_ref()?;
            let Recipe::Deferred(stage) = &template.value else {
                return None;
            };
            let producer = role
                .build_role()
                .map_or(Role::Build, |role| Role::RoleBuild { role });
            Some((producer, stage.as_ref().clone()))
        })
    }

    pub fn new(
        templates: BatchTemplates<Box<ResolvedStage>>,
        schedule: Schedule,
        comparator: Comparator,
    ) -> Self {
        Self::planned(templates.map(Recipe::Resolved), schedule, comparator)
    }

    pub(crate) fn planned(
        templates: BatchTemplates<Recipe>,
        schedule: Schedule,
        comparator: Comparator,
    ) -> Self {
        Self {
            templates,
            size: None,
            shrink: None,
            two_pass: None,
            answer_none: false,
            interactive: None,
            seeds: None,
            replay: None,
            role_reports: Vec::new(),
            check_config: None,
            input: None,
            saver: None,
            assets: Default::default(),
            schedule,
            comparator,
            clock: Box::<MonotonicClock>::default(),
            validator_profile: r::JudgeProfile::Simple,
            checker_profile: r::JudgeProfile::Simple,
            scoring: r::Scoring::PassFail,
            min_score: None,
            #[cfg(any(test, feature = "storage-test-hooks"))]
            counters: StressCounters::default(),
        }
    }
}

/// Per-run state is owned by the live iteration, never by `executions[]`.
#[derive(Debug)]
pub(crate) struct IterationExecution {
    pub id: IterationRunId,
    pub seed: u64,
    pub size: Option<u64>,
    pub validator_profile: r::JudgeProfile,
    pub checker_profile: r::JudgeProfile,
    pub checker_run1: bool,
    pub staged: Vec<crate::jobs::roles::StagedFile>,
    pub retirement: Option<RetirementRun>,
    pub finalized_at: tokio::time::Instant,
    pub testlib: Option<r::Scoring>,
}

impl<'probe> Engine<'probe> {
    pub fn stress(
        ready: impl Into<crate::jobs::ReadyExecutionJob<'probe>>,
        request: StressRequest,
    ) -> Result<Self, PlanError> {
        Self::stress_with_cancellation(ready, request, CancelState::new())
    }

    pub fn stress_with_cancellation(
        ready: impl Into<crate::jobs::ReadyExecutionJob<'probe>>,
        request: StressRequest,
        cancel: CancelState,
    ) -> Result<Self, PlanError> {
        request
            .schedule
            .validate()
            .map_err(|_| PlanError::InvalidIteration)?;
        if request.input.is_some() && !matches!(request.schedule, Schedule::Replay { .. }) {
            return Err(PlanError::InvalidIteration);
        }
        for role in BatchRole::ORDER {
            let Some(template) = &request.templates.roles[role.index()] else {
                continue;
            };
            let bound = match &template.value {
                Recipe::Resolved(stage) => stage
                    .stdout
                    .bytes
                    .value
                    .checked_add(stage.stderr.bytes.value),
                Recipe::Deferred(stage) => stage.capture_bound(),
                Recipe::TargetRun => None,
            };
            let bound = if request.interactive.is_some()
                && matches!(
                    role,
                    BatchRole::Brute
                        | BatchRole::Candidate
                        | BatchRole::BruteInteractor
                        | BatchRole::CandidateInteractor
                ) {
                bound.map(|n| n.max(1024 * 1024))
            } else {
                bound
            };
            if bound != Some(template.capture_bound) {
                return Err(PlanError::InvalidIteration);
            }
        }
        if request.shrink.is_some_and(|budget| {
            !(1..=1000).contains(&budget.attempts)
                || budget.extra_seeds > 64
                || budget.time.is_zero()
        }) || (request.shrink.is_some()
            && (request.size.is_none()
                || !matches!(
                    request.schedule,
                    Schedule::Search {
                        keep_going: false,
                        ..
                    }
                )))
            || request
                .size
                .is_some_and(|(min, max)| min == 0 || min > max || max > i64::MAX as u64)
        {
            return Err(PlanError::InvalidIteration);
        }
        let mut engine = Self::with_cancellation(
            ready,
            JobRequest::Test {
                comparator: request.comparator.clone(),
            },
            cancel,
        )?;
        engine.kind = r::JobKind::Stress;
        engine.comparator = Some(request.comparator.clone());
        engine.stress = Some(Box::new(request));
        Ok(engine)
    }

    /// Promotion/removal are bounded retirement operations, separate from the
    /// phase hooks used by test jobs. The same hook is lent across iterations.
    pub async fn run_stress(
        self,
        executor: &mut dyn Executor,
        persistence: &mut dyn Persistence,
        retirement: &mut dyn RetirementHooks,
    ) -> Arc<FinalizedReport> {
        Box::pin(self.run_phases(executor, persistence, &mut NoHooks, retirement)).await
    }
}

impl e::Context<'_> {
    #[allow(clippy::too_many_arguments)] // Fixed job services and the frozen request.
    pub(crate) async fn stress_loop(
        &self,
        request: StressRequest,
        debug_sources: &[String],
        iteration_progress: bool,
        builds_succeeded: bool,
        report_refused: bool,
        executor: &mut dyn Executor,
        persistence: &mut dyn Persistence,
        hooks: &mut dyn RetirementHooks,
        details: &mut ReportDetails,
    ) -> Result<StressReport, AdmissionError> {
        let StressRequest {
            mut saver,
            size,
            shrink,
            two_pass,
            answer_none,
            interactive,
            seeds: recorded_seeds,
            replay,
            role_reports,
            check_config,
            input,
            mut templates,
            assets,
            schedule,
            clock,
            comparator,
            validator_profile,
            checker_profile,
            scoring,
            min_score,
            #[cfg(any(test, feature = "storage-test-hooks"))]
            counters,
        } = request;
        if let (Some(target), Some(check)) = (&mut details.target, check_config) {
            target.check = Some(*check);
        }
        if !role_reports.is_empty() {
            details.roles = role_reports;
        }
        let from_input = input.is_some();
        if from_input {
            templates.roles[BatchRole::Generator.index()] = None;
        }
        let has_checker = templates.roles[BatchRole::Checker.index()].is_some()
            || templates.roles[BatchRole::CandidateChecker.index()].is_some();
        let mut admission = StressAdmission::new(
            templates,
            schedule,
            self.cancel.clone(),
            builds_succeeded,
            clock,
        )?;
        admission.save_slots = if shrink.is_some() { 2 } else { 1 };
        #[cfg(any(test, feature = "storage-test-hooks"))]
        {
            if !matches!(schedule, Schedule::Replay { .. }) {
                admission.set_counters(counters)?;
            }
            if let Some(observer) = self.observer.cloned() {
                admission.observe_engine(move |point| (observer.0)(point));
            }
        }
        let mut report = StressReport::new(schedule);
        report.interactive = interactive.is_some();
        report.two_pass = two_pass.is_some();
        report.replay = replay;
        let mut shrinking: Option<ShrinkSearch> = None;
        let mut search_counters = None;
        let mut best_runs = Vec::new();
        let mut best_publication: Option<Box<super::promotion::BestAttempt>> = None;
        let mut best_summary: Option<super::shrink::AttemptSummary> = None;
        let mut shrink_size = None;
        let mut attempt_counted = false;
        let mut progress_at = Instant::now();
        let mut unverified = 0u32;
        // No directory or run of a later iteration is instantiated in advance.
        // mkdir of this fixed parent is safe even if admission stops at zero.
        let _ = std::fs::create_dir(self.dir.join("iterations"));
        loop {
            if let Some(search) = &mut shrinking {
                let interrupted = if matches!(
                    admission.previous_stop,
                    Some(StopReason::Infrastructure | StopReason::AdmissionClosed)
                ) {
                    admission.previous_stop.map(StopReason::token)
                } else if self.cancel.lock().intent.is_some() {
                    Some("cancelled")
                } else {
                    admission.previous_stop.and_then(|stop| match stop {
                        StopReason::Infrastructure => Some("infrastructure"),
                        StopReason::AdmissionClosed => Some("admission_closed"),
                        StopReason::CleanupFailed => Some("cleanup_failed"),
                        StopReason::Cancelled => Some("cancelled"),
                        _ => None,
                    })
                };
                match search.next(admission.clock.now(), interrupted) {
                    Ok((attempt, attempt_size, seed)) => {
                        admission.shrink_attempt(attempt, seed);
                        shrink_size = Some(attempt_size);
                        attempt_counted = false;
                    }
                    Err(stop) => {
                        search.report.stop = stop;
                        search.report.elapsed =
                            admission.clock.now().saturating_sub(search.started);
                        report.stop = Stop {
                            reason: match stop {
                                "cancelled" => StopReason::Cancelled,
                                "infrastructure" => StopReason::Infrastructure,
                                "admission_closed" => StopReason::AdmissionClosed,
                                "cleanup_failed" => StopReason::CleanupFailed,
                                _ => StopReason::Failure,
                            },
                            iteration: Some(search.report.original.iteration),
                        };
                        report.shrink = Some(search.report.clone());
                        break;
                    }
                }
            }
            let admission_at = admission.clock.now();
            let mut live = match admission.admit() {
                Ok(live) => live,
                Err(stop) => {
                    report.stop = stop;
                    if let Some(search) = &mut shrinking {
                        search.report.stop = stop.reason.token();
                        search.report.elapsed = admission_at.saturating_sub(search.started);
                        report.shrink = Some(search.report.clone());
                    }
                    break;
                }
            };
            let k = live.iteration();
            let seed = live.seed();
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let session_seeds = interactive.as_ref().map(|config| {
                if shrinking.is_some() {
                    super::session::seeds(config, seed)
                } else {
                    recorded_seeds
                        .clone()
                        .unwrap_or_else(|| super::session::seeds(config, seed))
                }
            });
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let session_seeds = recorded_seeds.clone();
            if shrinking.is_none() {
                self.events.offer(EventPayload::IterationStarted {
                    iteration: k,
                    seed,
                    seeds: session_seeds.clone(),
                });
            }
            let mut finalized_at = tokio::time::Instant::now();
            let mut runs = Vec::with_capacity(5);
            let mut evidence = Vec::with_capacity(5);
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let mut interactor_result = None;
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let interactor_result = None;
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let mut sessions: [Option<Box<r::Session>>; 2] = [None, None];
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let sessions: [Option<Box<r::Session>>; 2] = [None, None];
            let mut validation = None;
            let mut check = None;
            let mut invalid_answer = false;
            let mut passes = super::two_pass::Pipelines::default();
            let mut diagnostics = Vec::with_capacity(5);
            let mut outputs: [Option<(PathBuf, u64)>; ROLE_SLOTS] = Default::default();
            outputs[BatchRole::Generator.index()] = input.clone();
            let target = e::TargetState {
                pending: None,
                free: None,
                validated: None,
            };
            while let Some(run) = live.admit_run()? {
                if let Some(search) = &mut shrinking {
                    if !attempt_counted {
                        search.admitted();
                        attempt_counted = true;
                        self.events.offer(EventPayload::ShrinkAttemptStarted {
                            attempt: k as u32,
                            size: shrink_size.expect("attempt size"),
                            seed,
                            seeds: session_seeds.clone(),
                        });
                    }
                }
                let role = run.id.role;
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                if let Some(config) = interactive
                    .as_ref()
                    .filter(|_| matches!(role, BatchRole::Brute | BatchRole::Candidate))
                {
                    let completed = Box::pin(super::session::run(
                        self,
                        run,
                        &live,
                        config,
                        session_seeds.as_ref().expect("session seeds"),
                        outputs[BatchRole::Generator.index()]
                            .as_ref()
                            .ok_or(AdmissionError::State)?,
                        &assets,
                        executor,
                        persistence,
                        report_refused,
                    ))
                    .await?;
                    let super::session::CompletedSession {
                        executions,
                        record: session,
                        state,
                        warnings,
                    } = *completed;
                    finalized_at = tokio::time::Instant::now();
                    let gate = if role == BatchRole::Brute && reference_success(&session.verdict) {
                        RunGate::Continue
                    } else {
                        RunGate::Decided
                    };
                    let mut completions = Vec::with_capacity(3);
                    for (execution, retirement) in executions
                        .iter()
                        .filter(|e| e.evidence.is_some())
                        .zip(state.runs)
                    {
                        let role = retirement.id.role;
                        if role == BatchRole::CandidateInteractor {
                            interactor_result = e::judging::own_result(
                                &e::judging::input(execution, r::JudgeProfile::Testlib),
                                scoring,
                            );
                        }
                        let class = execution
                            .result
                            .class
                            .clone()
                            .ok_or(AdmissionError::State)?;
                        let captured_bytes = match retirement.record.as_ref() {
                            ExecutionRecord::Started(root) => root
                                .stdout
                                .iter()
                                .chain(root.stderr.iter())
                                .try_fold(0u64, |n, c| n.checked_add(c.stored))
                                .ok_or(AdmissionError::CaptureBound)?,
                            _ => 0,
                        };
                        let retention_refused = matches!(
                            execution.result.coverage,
                            Coverage::NotStarted {
                                reason: r::NotStartedReason::RetentionBudget
                            }
                        );
                        completions.push((
                            role,
                            RunCompletion {
                                started: execution.result.coverage == Coverage::Started,
                                captured_bytes,
                                gate: RunGate::Continue,
                                retention_refused: false,
                            },
                        ));
                        if retention_refused {
                            live.retention_refused = true;
                        }
                        if matches!(retirement.record.as_ref(), ExecutionRecord::Started(root) if matches!(root.termination.cleanup, crate::supervisor::Cleanup::Unverified { .. }))
                        {
                            unverified = unverified.saturating_add(1);
                        }
                        if shrinking.is_none() {
                            report.fold_run(role, execution)?;
                            report.judge_observation(
                                details
                                    .target
                                    .as_ref()
                                    .and_then(|t| t.judge_limits.as_ref()),
                                retirement.id,
                                execution,
                            );
                        }
                        super::report::run_warnings(details, retirement.id, execution);
                        diagnostics.push((
                            role,
                            execution
                                .judge_evidence
                                .as_ref()
                                .and_then(|e| e.message.clone())
                                .map(|m| ("message", m))
                                .or_else(|| execution.judge_stderr.clone().map(|m| ("stderr", m))),
                        ));
                        evidence.push(BatchRunEvidence {
                            role,
                            class,
                            stdout_complete: true,
                        });
                        runs.push(retirement);
                    }
                    completions.last_mut().ok_or(AdmissionError::State)?.1.gate = gate;
                    live.session_finalized(&completions)?;
                    for warning in warnings {
                        e::warnings::push(details, warning);
                    }
                    sessions[usize::from(role == BatchRole::Candidate)] = Some(session);
                    continue;
                }
                let (stage, mut execution_role) = match role {
                    BatchRole::Generator => (
                        Stage::Generator,
                        Role::Test {
                            test: String::new(),
                        },
                    ),
                    BatchRole::Brute | BatchRole::BruteRun1 | BatchRole::BruteRun2 => (
                        Stage::Brute,
                        Role::Test {
                            test: String::new(),
                        },
                    ),
                    BatchRole::Candidate | BatchRole::CandidateRun1 | BatchRole::CandidateRun2 => (
                        Stage::Run,
                        Role::Test {
                            test: String::new(),
                        },
                    ),
                    BatchRole::Validator => (
                        Stage::Validator,
                        Role::Validator {
                            test: String::new(),
                        },
                    ),
                    BatchRole::Checker | BatchRole::BruteChecker | BatchRole::CandidateChecker => (
                        Stage::Checker,
                        Role::Checker {
                            test: String::new(),
                        },
                    ),
                    BatchRole::BruteBridge | BatchRole::CandidateBridge => (
                        Stage::Bridge,
                        Role::Bridge {
                            test: String::new(),
                        },
                    ),
                    BatchRole::BruteInteractor | BatchRole::CandidateInteractor => {
                        unreachable!("session member")
                    }
                };
                if let Some(pass) = role.pass() {
                    execution_role = Role::Pass {
                        test: String::new(),
                        pass,
                    };
                }
                let directory = run.id.directory(self.dir);
                let mut staged: Vec<_> = assets[role.index()]
                    .iter()
                    .cloned()
                    .map(|mut file| {
                        file.destination = file
                            .destination
                            .components()
                            .fold(directory.join("cwd"), |p, c| p.join(c));
                        file
                    })
                    .collect();
                let mut copy = |name: &str, source: Option<&(PathBuf, u64)>| {
                    staged.push(crate::jobs::roles::StagedFile {
                        source: source.map(|s| s.0.clone()),
                        bytes: Some(source.map_or(0, |s| s.1)),
                        destination: directory.join("cwd").join(name),
                    });
                };
                if matches!(role, BatchRole::Validator | BatchRole::Checker) {
                    copy("input", outputs[BatchRole::Generator.index()].as_ref());
                    if role == BatchRole::Checker {
                        copy("answer", outputs[BatchRole::Brute.index()].as_ref());
                        copy("output", outputs[BatchRole::Candidate.index()].as_ref());
                    }
                }
                if two_pass.is_some() {
                    super::two_pass::stage(
                        role,
                        &directory,
                        &outputs,
                        answer_none,
                        two_pass.as_ref().is_some_and(|r| r.checker_run1),
                        &mut staged,
                    );
                }
                let stdin = if matches!(
                    role,
                    BatchRole::Brute
                        | BatchRole::Candidate
                        | BatchRole::BruteRun1
                        | BatchRole::CandidateRun1
                ) {
                    outputs[BatchRole::Generator.index()]
                        .as_ref()
                        .map(|v| v.0.clone())
                } else {
                    None
                };
                let plan = PlannedExecution {
                    index: role.index() as u32,
                    stage,
                    role: execution_role,
                    depends_on_build: false,
                    recipe: run.template,
                    stdin,
                    test: None,
                };
                let mut iteration = Some(IterationExecution {
                    id: run.id,
                    seed: run.seed,
                    size: shrink_size.or(size.map(|(_, max)| max)),
                    validator_profile,
                    checker_profile,
                    checker_run1: two_pass.as_ref().is_some_and(|r| r.checker_run1),
                    staged,
                    retirement: None,
                    finalized_at,
                    testlib: if matches!(role, BatchRole::BruteBridge | BatchRole::CandidateBridge)
                    {
                        Some(r::Scoring::PassFail)
                    } else {
                        (matches!(
                            role,
                            BatchRole::Checker
                                | BatchRole::BruteChecker
                                | BatchRole::CandidateChecker
                        ) && checker_profile == r::JudgeProfile::Testlib)
                            .then_some(scoring)
                    },
                });
                let mut refused = false;
                let execution = Box::pin(self.execute_inner(
                    plan,
                    &target,
                    executor,
                    persistence,
                    report_refused,
                    &mut refused,
                    &mut iteration,
                    None,
                ))
                .await;
                let state = iteration.take().expect("iteration state");
                finalized_at = state.finalized_at;
                let Some(retirement) = state.retirement else {
                    return Err(AdmissionError::State);
                };
                let class = execution
                    .result
                    .class
                    .clone()
                    .ok_or(AdmissionError::State)?;
                let complete = retirement
                    .record
                    .stdout()
                    .is_some_and(crate::supervisor::StreamCapture::complete);
                if let Some(capture) = retirement.record.stdout() {
                    if let Some(path) = &capture.sink {
                        outputs[role.index()] = Some((path.clone(), capture.stored));
                    }
                }
                let started = execution.result.coverage == Coverage::Started;
                let captured = match retirement.record.as_ref() {
                    ExecutionRecord::Started(root) => root
                        .stdout
                        .iter()
                        .chain(root.stderr.iter())
                        .try_fold(0u64, |sum, stream| sum.checked_add(stream.stored))
                        .ok_or(AdmissionError::CaptureBound)?,
                    _ => 0,
                };
                let mut gate = if class == RunClass::ExitedZero && complete {
                    RunGate::Continue
                } else {
                    RunGate::Decided
                };
                if role == BatchRole::Validator {
                    validation = Some(match &class {
                        RunClass::ExitedZero => r::ValidationOutcome::Valid,
                        RunClass::NonzeroExit { code: 1 }
                            if validator_profile == r::JudgeProfile::Simple =>
                        {
                            r::ValidationOutcome::Invalid
                        }
                        class
                            if class.diagnostic()
                                && validator_profile == r::JudgeProfile::Testlib =>
                        {
                            r::ValidationOutcome::ValidationFailed
                        }
                        _ => r::ValidationOutcome::ValidatorFailed,
                    });
                    // Validator stdout is not an input or answer capture.
                    gate = if validation == Some(r::ValidationOutcome::Valid) {
                        RunGate::Continue
                    } else {
                        RunGate::Decided
                    };
                }
                if matches!(role, BatchRole::Brute | BatchRole::BruteRun2)
                    && gate == RunGate::Continue
                    && !has_checker
                {
                    match read_output(&retirement.record) {
                        Ok(answer) => {
                            invalid_answer = matches!(
                                crate::compare::check(&comparator, &answer, Some(&answer), true),
                                crate::compare::CheckOutcome::CheckerFailed(_)
                            )
                        }
                        Err(error) => {
                            check = Some(r::CheckOutcome {
                                kind: r::CheckKind::CheckError {
                                    os_error: error.raw_os_error(),
                                },
                                diagnostic: false,
                            });
                            gate = RunGate::Decided;
                        }
                    }
                    if invalid_answer {
                        gate = RunGate::Decided;
                    }
                }
                if matches!(role, BatchRole::Candidate | BatchRole::CandidateRun2)
                    && class == RunClass::ExitedZero
                    && !has_checker
                {
                    // Check admission is separately arbitrated. Late intent does
                    // not rewrite a comparison that already finished.
                    let intent = self.cancel.lock().intent.is_some();
                    let comparison = if intent {
                        r::Comparison::NotRun
                    } else {
                        let read = || -> std::io::Result<_> {
                            let output = read_output(&retirement.record)?;
                            let answer = outputs[if two_pass.is_some() {
                                BatchRole::BruteRun2
                            } else {
                                BatchRole::Brute
                            }
                            .index()]
                            .as_ref()
                            .map(|v| std::fs::read(&v.0))
                            .transpose()?
                            .unwrap_or_default();
                            Ok(crate::compare::check(
                                &comparator,
                                &output,
                                Some(&answer),
                                complete,
                            ))
                        };
                        match read() {
                            Ok(value) => r::Comparison::Outcome(value),
                            Err(e) => r::Comparison::IoError {
                                os_error: e.raw_os_error(),
                            },
                        }
                    };
                    check = Some(r::check_outcome(
                        &execution.result,
                        if intent {
                            r::CheckAdmission::IntentBeforeAdmission
                        } else {
                            r::CheckAdmission::NoIntent
                        },
                        true,
                        &comparison,
                    ));
                }
                if matches!(
                    role,
                    BatchRole::Checker | BatchRole::BruteChecker | BatchRole::CandidateChecker
                ) && class != RunClass::Cancelled
                {
                    let solution = r::ExecutionResult {
                        coverage: Coverage::Started,
                        class: Some(RunClass::ExitedZero),
                        invariant: None,
                    };
                    let judge = e::judging::input(&execution, checker_profile);
                    check = Some(
                        r::batch_outcome(&r::BatchInput {
                            validator: None,
                            solution: &solution,
                            checker: Some(&judge),
                            scoring,
                            admission: r::CheckAdmission::NoIntent,
                            answer_present: true,
                            comparison: &r::Comparison::NotRun,
                            output_file: None,
                        })
                        .0,
                    );
                }
                if two_pass.is_some()
                    && !matches!(role, BatchRole::Generator | BatchRole::Validator)
                {
                    gate = passes.observe(
                        role,
                        &execution,
                        check.take(),
                        checker_profile,
                        scoring,
                        has_checker,
                        invalid_answer,
                    );
                }
                live.record_finalized(RunCompletion {
                    started,
                    captured_bytes: captured,
                    gate,
                    retention_refused: refused,
                })?;
                if shrinking.is_none() {
                    report.fold_run(role, &execution)?;
                    report.judge_observation(
                        details
                            .target
                            .as_ref()
                            .and_then(|t| t.judge_limits.as_ref()),
                        run.id,
                        &execution,
                    );
                }
                super::report::run_warnings(details, run.id, &execution);
                if matches!(retirement.record.as_ref(), ExecutionRecord::Started(root)
                    if matches!(root.termination.cleanup, crate::supervisor::Cleanup::Unverified { .. }))
                {
                    unverified = unverified.saturating_add(1);
                }
                // Judges already read their message and frozen stderr head.
                let diagnostic = execution
                    .judge_evidence
                    .as_ref()
                    .and_then(|e| e.message.clone())
                    .map(|m| ("message", m))
                    .or_else(|| execution.judge_stderr.clone().map(|m| ("stderr", m)));
                diagnostics.push((role, diagnostic));
                evidence.push(BatchRunEvidence {
                    role,
                    class,
                    stdout_complete: complete,
                });
                runs.push(retirement);
            }
            // R1 is the last record's finalization, before classification/folding.
            #[cfg(any(test, feature = "storage-test-hooks"))]
            for step in [RetirementStep::Finalize, RetirementStep::Classify] {
                self.phase_point(Point::StressRetire { iteration: k, step });
            }
            let classification = BatchEvidence {
                from_input,
                runs: &evidence,
                check: check.as_ref(),
                validation,
                invalid_answer,
                min_score,
            };
            let decision = if interactive.is_some() {
                let session = |index: usize| {
                    sessions[index].as_ref().map(|session| SessionEvidence {
                        verdict: &session.verdict,
                        infrastructure: session.facts.iter().find_map(|event| match &event.fact {
                            crate::supervisor::session::Fact::Infrastructure { detail, .. } => {
                                Some(detail.kind)
                            }
                            _ => None,
                        }),
                        unchecked_role: session
                            .facts
                            .iter()
                            .rev()
                            .find_map(|event| match event.fact {
                                crate::supervisor::session::Fact::ValidationDone {
                                    role,
                                    outcome:
                                        crate::supervisor::session::ValidationResult::Unverified,
                                } => Some(if role == crate::supervisor::session::Role::Checker {
                                    r::JudgeRole::Checker
                                } else {
                                    r::JudgeRole::Interactor
                                }),
                                _ => None,
                            })
                            .unwrap_or(r::JudgeRole::Interactor),
                    })
                };
                live.classify_interactive(&classification, session(0), session(1))
            } else if two_pass.is_some() {
                live.classify_two_pass(&classification, &passes)
            } else {
                live.classify_batch(&classification)
            };
            if let Some(debug) = details.target.as_mut().and_then(|t| t.debug.as_mut()) {
                for run in runs.iter().filter(|run| {
                    matches!(
                        run.id.role,
                        BatchRole::Candidate | BatchRole::CandidateRun1 | BatchRole::CandidateRun2
                    )
                }) {
                    if decision.class == IterationClass::Passed {
                        continue;
                    }
                    if let Some(mut finding) = e::debug::from_record(&run.record, debug_sources, 0)
                    {
                        finding.execution = None;
                        finding.iteration = Some(k.to_string());
                        if debug.findings.len() < 16 {
                            debug.findings.push(finding);
                        } else {
                            debug.findings_dropped = debug.findings_dropped.saturating_add(1);
                        }
                    }
                }
            }
            // Stress §9: the deciding run's evidence text. A file sink keeps no
            // stderr in memory, so a non-judge's head is one read bounded by
            // its frozen length, outside the verdict lock and only for an
            // iteration that reports a diagnostic (never for `passed`).
            let diagnostic = decision
                .role
                .filter(|_| decision.class != IterationClass::Passed)
                .and_then(|role| {
                    diagnostics
                        .into_iter()
                        .find(|(r, _)| *r == role)
                        .and_then(|(_, d)| d)
                        .or_else(|| {
                            runs.iter()
                                .find(|run| run.id.role == role)
                                .and_then(|run| {
                                    e::judge_files::diagnostic(Some(run.record.as_ref()))
                                        .ok()
                                        .flatten()
                                })
                                .map(|text| ("stderr", text))
                        })
                })
                .or_else(|| {
                    match check
                        .as_ref()
                        .or_else(|| {
                            passes.outcomes.iter().flatten().find_map(|(role, check)| {
                                (Some(*role) == decision.role).then_some(check)
                            })
                        })
                        .map(|c| &c.kind)
                    {
                        Some(r::CheckKind::Failed { diag }) => Some((
                            "compare_diag",
                            r::JudgeText::new(diag.to_string().as_bytes(), 1024),
                        )),
                        _ => None,
                    }
                });
            #[cfg(any(test, feature = "storage-test-hooks"))]
            self.phase_point(Point::StressRetire {
                iteration: k,
                step: RetirementStep::Fold,
            });
            if shrinking.is_none() {
                report.fold(k, seed, decision, diagnostic);
            }
            #[cfg(any(test, feature = "storage-test-hooks"))]
            self.phase_point(Point::StressRetire {
                iteration: k,
                step: RetirementStep::Disposition,
            });
            let input_bytes = outputs[BatchRole::Generator.index()]
                .as_ref()
                .map(|(_, bytes)| *bytes);
            let predicate = shrinking
                .as_ref()
                .is_some_and(|search| search.predicate(decision));
            let mut keep_best = false;
            if let Some(search) = &shrinking {
                keep_best = attempt_counted
                    && predicate
                    && (shrink_size.expect("size"), input_bytes.unwrap_or(0))
                        < (search.report.to.size, search.report.to.bytes);
            }
            let mut lease = live.begin_retirement(decision.class)?;
            if shrinking.is_some() {
                lease.retain_shrink_best(keep_best);
            }
            if let Some(replay) = &mut report.replay {
                replay.reproduced = decision.class.token() == replay.original_class;
            }
            let delivered_seeds = session_seeds.as_ref().map(|seeds| {
                let delivered = |roles: &[BatchRole], seed| {
                    if runs.iter().any(|run| {
                        roles.contains(&run.id.role)
                            && matches!(run.record.as_ref(), ExecutionRecord::Started(_))
                    }) {
                        seed
                    } else {
                        r::SessionSeed::None
                    }
                };
                r::SessionSeeds {
                    solution: delivered(&[BatchRole::Brute, BatchRole::Candidate], seeds.solution),
                    interactor: delivered(
                        &[BatchRole::BruteInteractor, BatchRole::CandidateInteractor],
                        seeds.interactor,
                    ),
                }
            });
            drop(sessions);
            let publication = (keep_best && saver.is_some()).then(|| {
                Box::new(super::promotion::BestAttempt {
                    iteration: super::promotion::SavingIteration {
                        decision,
                        size: shrink_size,
                        candidate_verdict: super::shrink::candidate_verdict(decision),
                        seed,
                        seeds: delivered_seeds.clone(),
                        interactor_result: interactor_result.clone(),
                        start: match schedule {
                            Schedule::Search { start_seed, .. } => start_seed,
                            Schedule::Replay { seed, .. } => seed,
                        },
                        answer: if two_pass.is_some() {
                            passes.oracle_success
                        } else {
                            interactive.is_none()
                                && !invalid_answer
                                && evidence.iter().any(|run| {
                                    run.role == BatchRole::Brute
                                        && run.class == RunClass::ExitedZero
                                        && run.stdout_complete
                                })
                        },
                        evidence: evidence.clone(),
                    },
                    runs: runs
                        .iter()
                        .map(RetirementRun::publication_snapshot)
                        .collect(),
                })
            });
            let batch = RetirementBatch::new(runs, finalized_at)?;
            #[cfg(any(test, feature = "storage-test-hooks"))]
            let batch = if let Some(observer) = self.observer.cloned() {
                batch.observe(move |point| (observer.0)(point))
            } else {
                batch
            };
            #[cfg(any(test, feature = "storage-test-hooks"))]
            let probe = batch.probe();
            if let Some(saver) = saver
                .as_mut()
                .filter(|_| lease.disposition() == Disposition::Save)
            {
                saver.iteration(super::promotion::SavingIteration {
                    decision,
                    size: size.map(|(_, max)| max),
                    candidate_verdict: super::shrink::candidate_verdict(decision),
                    seed,
                    start: match schedule {
                        Schedule::Search { start_seed, .. } => start_seed,
                        Schedule::Replay { seed, .. } => seed,
                    },
                    seeds: delivered_seeds.clone(),
                    interactor_result: interactor_result.clone(),
                    answer: if two_pass.is_some() {
                        passes.oracle_success
                    } else {
                        interactive.is_none()
                            && outputs[BatchRole::Brute.index()].is_some()
                            && !invalid_answer
                            && evidence.iter().any(|e| {
                                e.role == BatchRole::Brute
                                    && e.class == RunClass::ExitedZero
                                    && e.stdout_complete
                            })
                    },
                    evidence: evidence.clone(),
                });
            }
            let retirement_hooks: &mut dyn RetirementHooks = match saver.as_mut() {
                Some(saver) => saver.as_mut(),
                None => &mut *hooks,
            };
            let result = batch
                .retire(
                    lease,
                    self.owner.clone(),
                    self.budget,
                    persistence,
                    retirement_hooks,
                )
                .await?;
            #[cfg(any(test, feature = "storage-test-hooks"))]
            self.phase_point(Point::StressRetired {
                iteration: k,
                debug: probe.snapshot(persistence),
            });
            #[cfg(feature = "storage-test-hooks")]
            crate::storage::crash::stress_retired(k, self.owner.directory());
            if iteration_progress
                && shrinking.is_none()
                && (decision.class.failing() || progress_at.elapsed() >= Duration::from_millis(250))
            {
                if let Some(progress) = &self.progress {
                    progress.offer(&format!(
                        "iteration {k}: {}",
                        crate::human::human(decision.class.token())
                    ));
                }
                progress_at = Instant::now();
            }
            if let Some(search) = &mut shrinking {
                super::report::persistence_warnings(details, &result.records);
                let cleanup_failed = !result.cleanup_failed.paths.is_empty()
                    || result.cleanup_failed.paths_dropped != 0;
                let staged = keep_best
                    && !result.kept.is_empty()
                    && !cleanup_failed
                    && result.records.iter().all(|run| {
                        run.record.path.is_some()
                            && run.spec.path.is_some()
                            && run.cleanup.path.is_some()
                            && !run.uncertain.contains(&true)
                            && !run.cleanup_pending.contains(&true)
                    });
                if staged {
                    let cleared = best_summary
                        .as_mut()
                        .map(|summary| summary.clear_records(self))
                        .transpose();
                    if let Err(stop) = cleared {
                        admission.previous_stop = Some(stop);
                    } else if !super::shrink::remove_best(
                        &mut best_runs,
                        self.owner.directory(),
                        self.budget,
                        hooks,
                    ) {
                        admission.previous_stop = Some(StopReason::CleanupFailed);
                        for (path, _) in &best_runs {
                            report
                                .cleanup_failed
                                .push(path.strip_prefix(self.dir).unwrap_or(path).to_owned());
                        }
                    }
                    best_runs.extend(result.kept);
                    best_publication = publication;
                }
                if attempt_counted {
                    search.completed(
                        ShrinkTuple {
                            seed,
                            size: shrink_size.expect("size"),
                            bytes: input_bytes.unwrap_or(0),
                        },
                        predicate && (!keep_best || staged),
                        decision.class == IterationClass::Passed,
                    );
                    // Cleanup can prevent staging an otherwise matching attempt.
                    // Let its stop reason below retain ordinary exit precedence.
                    if keep_best && !staged && !cleanup_failed {
                        admission.previous_stop = Some(StopReason::Infrastructure);
                    }
                    match super::shrink::write_summary(
                        self,
                        k as u32,
                        seed,
                        shrink_size.expect("size"),
                        delivered_seeds.as_ref(),
                        decision,
                        predicate,
                        input_bytes,
                        &evidence,
                        if staged { &result.records } else { &[] },
                    ) {
                        Ok(summary) => {
                            if staged {
                                best_summary = Some(summary);
                            }
                        }
                        Err(stop) => {
                            if !matches!(
                                admission.previous_stop,
                                Some(StopReason::Infrastructure | StopReason::AdmissionClosed)
                            ) && (matches!(
                                stop,
                                StopReason::Infrastructure | StopReason::AdmissionClosed
                            ) || admission.previous_stop.is_none())
                            {
                                admission.previous_stop = Some(stop);
                            }
                        }
                    }
                    self.events.offer(EventPayload::ShrinkAttemptFinished {
                        attempt: k as u32,
                        decision,
                        candidate_verdict: super::shrink::candidate_verdict(decision),
                        predicate,
                    });
                }
                if cleanup_failed {
                    report.cleanup_failed = result.cleanup_failed;
                    if !matches!(
                        admission.previous_stop,
                        Some(StopReason::Infrastructure | StopReason::AdmissionClosed)
                    ) {
                        admission.previous_stop = Some(StopReason::CleanupFailed);
                    }
                }
                // Attempt classes never enter the search aggregates. Preserve
                // their ordinary exit precedence even when retirement itself
                // also failed, or cancellation arrived during retirement.
                match decision.class {
                    IterationClass::Infrastructure => {
                        admission.previous_stop = Some(if decision.reason == "retention_budget" {
                            StopReason::AdmissionClosed
                        } else {
                            StopReason::Infrastructure
                        });
                    }
                    IterationClass::Cancelled
                        if !matches!(
                            admission.previous_stop,
                            Some(StopReason::Infrastructure | StopReason::AdmissionClosed)
                        ) =>
                    {
                        admission.previous_stop = Some(StopReason::Cancelled);
                    }
                    _ => {}
                }
                if !attempt_counted && admission.previous_stop.is_none() {
                    admission.previous_stop = Some(StopReason::Cancelled);
                }
                search.report.elapsed = admission.clock.now().saturating_sub(search.started);
                self.runs.borrow_mut().clear();
                self.frozen_outputs.borrow_mut().clear();
                tokio::task::yield_now().await;
                continue;
            }
            let id = FailureId {
                shrunk: false,
                epoch: self.sequence.0.clone(),
                sequence: self.sequence.1,
                iteration: k,
            };
            let saved = result
                .saved
                .filter(|s| !matches!(s, SaveOutcome::NotSaved(_)))
                .map(|_| id.clone());
            super::report::persistence_warnings(details, &result.records);
            let attempted = result.saved.is_some();
            report.finish_iteration(id, seed, decision, result, &evidence);
            if let Some(saver) = &mut saver {
                report.binaries_bytes = saver.binaries_bytes;
                if attempted {
                    report.failures.last_mut().expect("save ref").binaries = saver.binaries;
                }
                for warning in saver.warnings() {
                    e::warnings::push(details, warning);
                }
            }
            self.events.offer(EventPayload::IterationFinished {
                iteration: k,
                decision,
                saved,
            });
            if decision.class == IterationClass::CandidateFailure {
                if let Some(budget) = shrink {
                    let original = report.failures.last();
                    if let Some(original) =
                        original.filter(|failure| failure.saved == SaveOutcome::Promoted)
                    {
                        let (min, max) = size.ok_or(AdmissionError::State)?;
                        let tuple = ShrinkTuple {
                            seed,
                            size: max,
                            bytes: input_bytes.ok_or(AdmissionError::State)?,
                        };
                        let mut search = ShrinkSearch::new(
                            min,
                            tuple,
                            original.id.clone(),
                            super::shrink::candidate_verdict(decision).expect("candidate verdict"),
                            budget,
                            admission.clock.now(),
                        );
                        search.report.original_binaries = original.binaries;
                        search.report.publication_binaries = original.binaries;
                        if let Some(problem) = self.problem {
                            search.report.original_path = problem
                                .dir
                                .strip_prefix(self.workspace)
                                .map_err(|_| AdmissionError::State)?
                                .join("stress")
                                .join("failures")
                                .join(original.id.to_string());
                        }
                        search.report.publication_path = search.report.original_path.clone();
                        self.events.offer(EventPayload::ShrinkStarted {
                            from: tuple,
                            budget,
                        });
                        search_counters = Some(admission.counters());
                        shrinking = Some(search);
                        // The original failure is the reason ordinary search stopped.
                        if admission.previous_stop == Some(StopReason::Failure) {
                            admission.previous_stop = None;
                        }
                        if std::fs::create_dir(self.dir.join("shrink")).is_err() {
                            admission.previous_stop = Some(StopReason::Infrastructure);
                        }
                    } else {
                        e::warnings::push(
                            details,
                            WireWarning {
                                kind: WarningKind::ShrinkOriginalNotSaved,
                                message: "shrinking skipped: original failure was not promoted"
                                    .into(),
                            },
                        );
                    }
                }
            }
            // No iteration evidence is retained in the ordinary execution maps.
            self.runs.borrow_mut().clear();
            self.frozen_outputs.borrow_mut().clear();
            // An injected executor may return only ready futures. Let event
            // consumers and cancellation producers run between retirements.
            tokio::task::yield_now().await;
        }
        if let Some(shrink) = &mut report.shrink {
            if let (Some(saver), Some(best)) = (&mut saver, &best_publication) {
                saver.child(shrink, &best.iteration, &best.runs);
                report.binaries_bytes = saver.binaries_bytes;
                for warning in saver.warnings() {
                    e::warnings::push(details, warning);
                }
                let leftovers = saver.take_cleanup_failures();
                if !leftovers.is_empty()
                    && !matches!(
                        report.stop.reason,
                        StopReason::Infrastructure
                            | StopReason::AdmissionClosed
                            | StopReason::Cancelled
                    )
                {
                    report.stop.reason = StopReason::CleanupFailed;
                    shrink.stop = "cleanup_failed";
                }
                for path in leftovers {
                    report.cleanup_failed.push(path);
                }
            }
            self.events.offer(EventPayload::ShrinkFinished {
                shrink: Box::new(shrink.clone()),
            });
        }
        if unverified != 0 {
            e::warnings::push(
                details,
                WireWarning {
                    kind: WarningKind::CleanupUnverified { runs: unverified },
                    message: "cleanup not verified".into(),
                },
            );
        }
        report.counters = search_counters.unwrap_or_else(|| admission.counters());
        Ok(report)
    }
}

fn read_output(record: &ExecutionRecord) -> std::io::Result<Vec<u8>> {
    let capture = record
        .stdout()
        .ok_or_else(|| std::io::Error::other("missing frozen stdout"))?;
    capture
        .sink
        .as_ref()
        .map_or_else(|| Ok(capture.retained.clone()), std::fs::read)
}
