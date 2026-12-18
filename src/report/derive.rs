//! Pure first-matching-row derivations from report §§2.1–2.7.

use super::OutputFile;
use super::judging::*;
use super::types::*;
use crate::compare::{self, Diag};
use crate::supervisor::{CaptureLoss, Cleanup, StopTrigger, Termination};

/// Derive a class only when a finalized record exists. Missing records use
/// `ExecutionResult { class: None, .. }`, never a fabricated `RunInput`.
pub fn classify_run(record: &RunInput) -> RunClass {
    let mut causes = Vec::new();
    if let ExecutionEvidence::NotStarted(reason) = record.execution {
        if reason != NotStartedReason::CancelledBeforeStart {
            causes.push(InfrastructureCause::NotStarted { reason });
        }
    }
    if matches!(
        record.execution,
        ExecutionEvidence::Started(Termination::Unknown)
    ) {
        causes.push(InfrastructureCause::StatusUnknown);
    }
    if let Cleanup::Incomplete { survivors } = record.cleanup {
        causes.push(InfrastructureCause::CleanupIncomplete { survivors });
    }
    causes.extend(
        record
            .supervisor_errors
            .iter()
            .map(|&error| InfrastructureCause::SupervisorError { error }),
    );
    for loss in &record.stdout.losses {
        let loss = match loss {
            CaptureLoss::BudgetDiscard => continue,
            CaptureLoss::WriteError(_) => LossKind::WriteError,
            CaptureLoss::WriteStalled => LossKind::WriteStalled,
            CaptureLoss::PipeRead(_) => LossKind::PipeRead,
            CaptureLoss::NoEofBeforeDrainDeadline => LossKind::NoEofBeforeDrainDeadline,
            CaptureLoss::ForwardIncomplete => LossKind::ForwardIncomplete,
        };
        causes.push(InfrastructureCause::CaptureLoss {
            stream: Stream::Stdout,
            loss,
        });
    }
    if !causes.is_empty() {
        return RunClass::Infrastructure {
            causes: InfrastructureCauses::new(causes),
        };
    }
    if matches!(
        record.execution,
        ExecutionEvidence::Transferred
            | ExecutionEvidence::NotStarted(NotStartedReason::CancelledBeforeStart)
    ) || record.stop_trigger == Some(StopTrigger::Cancelled)
    {
        return RunClass::Cancelled;
    }
    if record.stop_trigger == Some(StopTrigger::WallDeadline)
        || (record.stop_trigger.is_none() && record.cpu_limit.is_none() && record.wall_violation)
    {
        return RunClass::WallDeadline;
    }
    let stdout = record.stdout.breached()
        && (record.consumes_stdout || record.stdout.kill_on_breach)
        || record.budget_violations.stdout && record.stdout.kill_on_breach
        || record.stop_trigger
            == Some(StopTrigger::OutputBudget(crate::supervisor::Stream::Stdout));
    let stderr = (record.stderr.breached() || record.budget_violations.stderr)
        && record.stderr.kill_on_breach
        || record.stop_trigger
            == Some(StopTrigger::OutputBudget(crate::supervisor::Stream::Stderr));
    if (record.stop_trigger.is_none()
        || matches!(record.stop_trigger, Some(StopTrigger::OutputBudget(_))))
        && (stdout || stderr)
    {
        return RunClass::OutputBudget {
            streams: BudgetStreams {
                stdout,
                stderr,
                output_file: false,
            },
        };
    }
    if record.memory_limit
        || matches!(
            record.stop_trigger,
            Some(StopTrigger::MemorySampleLimit { .. })
        )
    {
        return RunClass::MemoryLimit;
    }
    if record.cpu_limit.is_some() && record.stop_trigger.is_none() {
        return RunClass::CpuTimeLimit;
    }
    match record.execution {
        ExecutionEvidence::Started(Termination::Signalled {
            signal,
            core_dumped,
        }) => RunClass::Signal {
            signal,
            core_dumped,
        },
        ExecutionEvidence::Started(Termination::Exited { code: 0 }) => RunClass::ExitedZero,
        ExecutionEvidence::Started(Termination::Exited { code }) => RunClass::NonzeroExit { code },
        // These cases were consumed by rows 1 and 2.
        ExecutionEvidence::Started(Termination::Unknown)
        | ExecutionEvidence::NotStarted(_)
        | ExecutionEvidence::Transferred => {
            unreachable!("earlier classification row")
        }
    }
}

/// Notes for informative observations that do not change the run class.
/// The record's original supervisor notes remain the caller's evidence.
pub fn run_notes(record: &RunInput) -> Vec<RunNote> {
    let mut notes = Vec::new();
    if matches!(record.cleanup, Cleanup::Unverified { .. }) {
        notes.push(RunNote::CleanupUnverified);
    }
    if record.cwd_overflow_bytes.is_some() {
        notes.push(RunNote::CwdOverflow);
    }
    if record.stdout.breached() && !record.consumes_stdout && !record.stdout.kill_on_breach {
        notes.push(RunNote::TruncatedStdout);
    }
    if record.stderr.breached() && !record.stderr.kill_on_breach {
        notes.push(RunNote::TruncatedStderr);
    }
    notes
}

/// Plan facts required to validate skipped coverage. These describe the
/// particular execution, including its dependency and earlier plan entries.
#[derive(Clone, Copy, Debug)]
pub struct SkipConditions {
    pub job: JobKind,
    pub depends_on_unsucceeded_build: bool,
    pub earlier_retention_refusal: bool,
    pub submit_not_succeeded: bool,
    pub input_not_validated: bool,
    pub not_eligible: bool,
    pub keep_going: bool,
    pub earlier_primary_failed: bool,
    pub intent_before_admission: bool,
    pub after_test_hook: bool,
    pub hooks_eligible: bool,
}

/// Validate skipped conditions without altering the observed coverage or class.
/// Use this before aggregating results; a caller-supplied invariant is retained.
pub fn validate_execution(
    mut execution: ExecutionResult,
    conditions: &SkipConditions,
) -> ExecutionResult {
    if execution.invariant.is_none() {
        execution.invariant = execution_invariant(&execution);
    }
    if execution.invariant.is_none() {
        if let Coverage::Skipped { reason } = execution.coverage {
            let legal = match reason {
                // Persistent membership is validated with its session, rather
                // than with the independent-run skip conditions below.
                SkipReason::SessionEnded => false,
                SkipReason::SubmitNotSucceeded => conditions.submit_not_succeeded,
                SkipReason::InputNotValidated => conditions.input_not_validated,
                SkipReason::NotEligible => conditions.not_eligible,
                SkipReason::BuildNotSucceeded => conditions.depends_on_unsucceeded_build,
                SkipReason::AdmissionClosed => conditions.earlier_retention_refusal,
                SkipReason::StopPolicy => {
                    conditions.job == JobKind::Cmd
                        && !conditions.keep_going
                        && conditions.earlier_primary_failed
                }
                SkipReason::Cancelled => conditions.intent_before_admission,
                SkipReason::JobNotEligible => {
                    conditions.job == JobKind::Test
                        && conditions.after_test_hook
                        && !conditions.hooks_eligible
                }
            };
            if !legal {
                execution.invariant = Some(Invariant::SkipCondition);
            }
        }
    }
    execution
}

/// Structural evidence failures, independent of the job's plan conditions.
pub fn execution_invariant(execution: &ExecutionResult) -> Option<Invariant> {
    if let Some(invariant) = execution.invariant {
        return Some(invariant);
    }
    match (execution.coverage, execution.class.as_ref()) {
        (Coverage::Admitted, _) => Some(Invariant::RecordMissing),
        (Coverage::Skipped { .. }, None) => None,
        (Coverage::Started | Coverage::NotStarted { .. } | Coverage::Transferred, None) => {
            Some(Invariant::SummaryUnderivable)
        }
        (Coverage::Started, Some(class)) if valid_class(class) => None,
        (Coverage::Transferred, Some(RunClass::Cancelled)) => None,
        (
            Coverage::NotStarted {
                reason: NotStartedReason::CancelledBeforeStart,
            },
            Some(RunClass::Cancelled),
        ) => None,
        (Coverage::NotStarted { reason }, Some(class @ RunClass::Infrastructure { .. }))
            if reason != NotStartedReason::CancelledBeforeStart && valid_class(class) =>
        {
            None
        }
        _ => Some(Invariant::CoverageClass),
    }
}
fn valid_class(class: &RunClass) -> bool {
    match class {
        RunClass::Infrastructure { causes } => causes.primary().is_some(),
        RunClass::OutputBudget { streams } => streams.primary().is_some(),
        RunClass::NonzeroExit { code } => *code != 0,
        _ => true,
    }
}

/// Producer class precedes post-build observations. No filesystem is inspected.
pub fn build_result(execution: &ExecutionResult, post: &PostBuild) -> BuildResult {
    if let Some(invariant) = execution_invariant(execution) {
        return BuildResult::InternalError { invariant };
    }
    if let Coverage::Skipped { reason } = execution.coverage {
        return if reason == SkipReason::Cancelled {
            BuildResult::Cancelled
        } else if reason == SkipReason::SubmitNotSucceeded {
            BuildResult::Skipped { reason }
        } else {
            BuildResult::InternalError {
                invariant: Invariant::BuildCoverage,
            }
        };
    }
    match execution.class.as_ref() {
        Some(RunClass::Infrastructure { causes }) => BuildResult::Infrastructure {
            causes: causes.clone(),
        },
        Some(RunClass::Cancelled) => BuildResult::Cancelled,
        Some(RunClass::ExitedZero) => {
            if let Some(invariant) = post.invariant {
                return BuildResult::InternalError { invariant };
            }
            if !post.missing_outputs.is_empty() {
                let names_dropped = post
                    .missing_outputs
                    .len()
                    .saturating_sub(16)
                    .min(u32::MAX as usize) as u32;
                BuildResult::Failed {
                    cause: BuildCause::MissingOutput {
                        names: post.missing_outputs.iter().take(16).cloned().collect(),
                        names_dropped,
                    },
                }
            } else if let Some((name, reason)) = &post.generated_program_invalid {
                BuildResult::Failed {
                    cause: BuildCause::GeneratedProgramInvalid {
                        name: name.clone(),
                        reason: reason.clone(),
                    },
                }
            } else if let Some((bytes, cap)) = post.output_too_large {
                if bytes <= cap {
                    return BuildResult::InternalError {
                        invariant: Invariant::BuildEvidence,
                    };
                }
                BuildResult::Failed {
                    cause: BuildCause::OutputTooLarge { bytes, cap },
                }
            } else {
                BuildResult::Succeeded
            }
        }
        Some(class) => BuildResult::Failed {
            cause: BuildCause::Run(class.clone()),
        },
        None => BuildResult::InternalError {
            invariant: Invariant::BuildCoverage,
        },
    }
}

/// The state machine consumes a completed comparator outcome or an explicit
/// I/O/panic observation. `answer_present` includes an empty frozen answer.
/// Admission intent precedes answer absence, and intent after admission is inert.
pub fn check_outcome(
    execution: &ExecutionResult,
    admission: CheckAdmission,
    answer_present: bool,
    comparison: &Comparison,
) -> CheckOutcome {
    let outcome = |kind, diagnostic| CheckOutcome { kind, diagnostic };
    if let Some(invariant) = execution_invariant(execution) {
        return outcome(CheckKind::InternalError { invariant }, false);
    }
    if let Comparison::InternalError { invariant } = comparison {
        let diagnostic = matches!(execution.coverage, Coverage::Started)
            && execution.class.as_ref().is_some_and(RunClass::diagnostic)
            && admission != CheckAdmission::IntentBeforeAdmission;
        return outcome(
            CheckKind::InternalError {
                invariant: *invariant,
            },
            diagnostic,
        );
    }
    if let Coverage::Skipped { reason } = execution.coverage {
        return outcome(
            CheckKind::NotAdmitted {
                reason: if reason == SkipReason::Cancelled {
                    CheckNotAdmitted::Cancelled
                } else {
                    CheckNotAdmitted::RunNotEligible
                },
            },
            false,
        );
    }
    let Some(class) = &execution.class else {
        return outcome(
            CheckKind::InternalError {
                invariant: Invariant::CheckEvidence,
            },
            false,
        );
    };
    if matches!(execution.coverage, Coverage::NotStarted { .. })
        || matches!(class, RunClass::Infrastructure { .. } | RunClass::Cancelled)
    {
        return outcome(
            CheckKind::NotAdmitted {
                reason: CheckNotAdmitted::RunNotEligible,
            },
            false,
        );
    }
    if admission == CheckAdmission::IntentBeforeAdmission {
        return outcome(
            CheckKind::NotAdmitted {
                reason: CheckNotAdmitted::Cancelled,
            },
            false,
        );
    }
    let diagnostic = class.diagnostic();
    if !answer_present {
        return outcome(CheckKind::Unchecked, diagnostic);
    }
    let kind = match comparison {
        Comparison::Outcome(compare::CheckOutcome::Passed) => CheckKind::Passed,
        Comparison::Outcome(compare::CheckOutcome::Failed(diag))
            if !matches!(**diag, Diag::InvalidAnswer { .. }) =>
        {
            CheckKind::Failed { diag: diag.clone() }
        }
        Comparison::Outcome(compare::CheckOutcome::CheckerFailed(diag))
            if matches!(**diag, Diag::InvalidAnswer { .. }) =>
        {
            CheckKind::CheckerFailed { diag: diag.clone() }
        }
        Comparison::IoError { os_error } => CheckKind::CheckError {
            os_error: *os_error,
        },
        Comparison::InternalError { invariant } => CheckKind::InternalError {
            invariant: *invariant,
        },
        _ => CheckKind::InternalError {
            invariant: Invariant::CheckEvidence,
        },
    };
    outcome(kind, diagnostic)
}

/// The execution class remains evidence; only the test class is raised (§2.15.1).
pub fn file_test_class(class: &RunClass, output: &OutputFile) -> RunClass {
    if !matches!(output, OutputFile::TooLarge { .. }) {
        return class.clone();
    }
    match class {
        RunClass::OutputBudget { streams } => RunClass::OutputBudget {
            streams: BudgetStreams {
                output_file: true,
                ..*streams
            },
        },
        RunClass::ExitedZero | RunClass::NonzeroExit { .. } | RunClass::Signal { .. } => {
            RunClass::OutputBudget {
                streams: BudgetStreams {
                    stdout: false,
                    stderr: false,
                    output_file: true,
                },
            }
        }
        _ => class.clone(),
    }
}

/// Collection precedes answer absence and comparison, but never check admission.
/// This adapter also returns the widened test class without mutating the record.
pub fn file_test_outcome(
    execution: &ExecutionResult,
    admission: CheckAdmission,
    answer_present: bool,
    comparison: &Comparison,
    output: &OutputFile,
) -> (ExecutionResult, CheckOutcome, TestVerdict) {
    let mut test = execution.clone();
    test.class = test
        .class
        .as_ref()
        .map(|class| file_test_class(class, output));
    let mut check = check_outcome(&test, admission, false, &Comparison::NotRun);
    if matches!(check.kind, CheckKind::Unchecked) {
        if matches!(output, OutputFile::Collected { .. }) {
            check = check_outcome(&test, admission, answer_present, comparison);
        } else {
            check.kind = match (output.rejection_reason(), output) {
                (Some(reason), _) => CheckKind::OutputRejected { reason },
                (_, OutputFile::NotCollected { os_error, .. }) => CheckKind::CheckError {
                    os_error: *os_error,
                },
                _ => CheckKind::InternalError {
                    invariant: Invariant::CheckEvidence,
                },
            };
        }
    }
    let verdict = test_verdict(&test, &check);
    (test, check, verdict)
}

/// Total over representable inputs. Illegal combinations return an internal
/// verdict with an invariant; no ordinary verdict is guessed for an orphan.
pub fn test_verdict(execution: &ExecutionResult, check: &CheckOutcome) -> TestVerdict {
    let internal = |invariant| TestVerdict::InternalError { invariant };
    // Internal checks dominate even diagnostic checks (§2.5 row 3).
    if let CheckKind::InternalError { invariant } = check.kind {
        return internal(invariant);
    }
    if let Some(invariant) = execution_invariant(execution) {
        return internal(invariant);
    }
    if let Coverage::Skipped { reason } = execution.coverage {
        if check.diagnostic {
            return internal(Invariant::DiagnosticFlag);
        }
        return match (reason, &check.kind) {
            (
                SkipReason::Cancelled,
                CheckKind::NotAdmitted {
                    reason: CheckNotAdmitted::Cancelled,
                },
            ) => TestVerdict::Cancelled,
            (
                SkipReason::BuildNotSucceeded
                | SkipReason::AdmissionClosed
                | SkipReason::SubmitNotSucceeded,
                CheckKind::NotAdmitted {
                    reason: CheckNotAdmitted::RunNotEligible,
                },
            ) => TestVerdict::NotRun { reason },
            (
                SkipReason::StopPolicy
                | SkipReason::JobNotEligible
                | SkipReason::InputNotValidated
                | SkipReason::NotEligible,
                _,
            ) => internal(Invariant::TestCoverage),
            _ => internal(Invariant::TestCheck),
        };
    }
    let Some(class) = &execution.class else {
        return internal(Invariant::SummaryUnderivable);
    };
    if matches!(class, RunClass::Infrastructure { .. } | RunClass::Cancelled) {
        if check.diagnostic {
            return internal(Invariant::DiagnosticFlag);
        }
        return match (&check.kind, class) {
            (
                CheckKind::NotAdmitted {
                    reason: CheckNotAdmitted::RunNotEligible,
                },
                RunClass::Infrastructure { .. },
            ) => TestVerdict::Infrastructure,
            (
                CheckKind::NotAdmitted {
                    reason: CheckNotAdmitted::RunNotEligible,
                },
                RunClass::Cancelled,
            ) => TestVerdict::Cancelled,
            _ => internal(Invariant::TestCheck),
        };
    }
    if matches!(
        check.kind,
        CheckKind::NotAdmitted {
            reason: CheckNotAdmitted::Cancelled
        }
    ) {
        return if check.diagnostic {
            internal(Invariant::DiagnosticFlag)
        } else {
            TestVerdict::Cancelled
        };
    }
    if check.diagnostic != class.diagnostic() {
        return internal(Invariant::DiagnosticFlag);
    }
    let ordinary = match &check.kind {
        CheckKind::Unchecked
        | CheckKind::Passed
        | CheckKind::CheckError { .. }
        | CheckKind::MissingOutput
        | CheckKind::OutputRejected { .. } => true,
        CheckKind::Failed { diag } => !matches!(**diag, Diag::InvalidAnswer { .. }),
        CheckKind::CheckerFailed { diag } => matches!(**diag, Diag::InvalidAnswer { .. }),
        _ => false,
    };
    if !ordinary {
        return internal(Invariant::TestCheck);
    }
    match class {
        RunClass::WallDeadline => TestVerdict::WallDeadline,
        RunClass::OutputBudget { .. } => TestVerdict::OutputBudget,
        RunClass::MemoryLimit => TestVerdict::MemoryLimit,
        RunClass::CpuTimeLimit => TestVerdict::CpuTimeLimit,
        RunClass::Signal { .. } => TestVerdict::Signal,
        RunClass::NonzeroExit { .. } => TestVerdict::NonzeroExit,
        RunClass::ExitedZero => match &check.kind {
            CheckKind::CheckError { .. } => TestVerdict::Infrastructure,
            CheckKind::CheckerFailed { .. } => TestVerdict::CheckerFailed,
            CheckKind::Failed { diag } if matches!(**diag, Diag::IncompleteOutput) => {
                internal(Invariant::IncompleteZeroExit)
            }
            CheckKind::MissingOutput
            | CheckKind::Failed { .. }
            | CheckKind::OutputRejected { .. } => TestVerdict::WrongAnswer,
            CheckKind::Unchecked => TestVerdict::Unchecked,
            CheckKind::Passed => TestVerdict::Passed,
            _ => internal(Invariant::TestCheck),
        },
        _ => internal(Invariant::TestCheck),
    }
}

/// Command failure for stop policy: a record exists and its class is not zero.
/// Missing or underivable evidence returns an invariant, not success/failure.
pub fn command_failed(execution: &CommandOutcome) -> Result<bool, Invariant> {
    if let Some(invariant) = execution_invariant(execution) {
        return Err(invariant);
    }
    Ok(execution
        .class
        .as_ref()
        .is_some_and(|class| !matches!(class, RunClass::ExitedZero)))
}
pub fn hook_outcome(execution: &ExecutionResult) -> HookOutcome {
    if let Some(invariant) = execution_invariant(execution) {
        return HookOutcome::InternalError { invariant };
    }
    if let Coverage::Skipped { reason } = execution.coverage {
        return HookOutcome::Skipped { reason };
    }
    match &execution.class {
        Some(RunClass::ExitedZero) => HookOutcome::Succeeded,
        Some(RunClass::Cancelled) => HookOutcome::Cancelled,
        Some(class) => HookOutcome::Failed {
            class: class.clone(),
        },
        None => HookOutcome::InternalError {
            invariant: Invariant::SummaryUnderivable,
        },
    }
}

/// Primary executions include the build and, for `hook` jobs, the hooks.
/// `after_test` executions belong only in `coverage_counts`' hooks population.
#[derive(Clone, Copy, Debug)]
pub struct JobInput<'a> {
    pub playback: bool,
    pub kind: JobKind,
    pub scoring: Scoring,
    pub build: Option<&'a BuildResult>,
    pub roles: &'a [super::RoleReport],
    pub primary: &'a [ExecutionResult],
    pub tests: &'a [TestVerdict],
    pub selected_tests: u32,
    pub internal_before_freeze: Option<&'a InternalFailure>,
    pub internal_after_freeze: Option<&'a InternalFailure>,
}
/// Compute the primary verdict and final override separately. Cancellation
/// intent by itself is deliberately absent: only affected evidence changes V.
pub fn job_verdict(input: &JobInput<'_>) -> JobResult {
    let primary_verdict = primary_verdict(input);
    let internal = input
        .internal_before_freeze
        .cloned()
        .or_else(|| {
            // In the absence of a recorded failure, discover malformed evidence in
            // plan order. Callers supply the first recorded failure when available.
            input
                .primary
                .iter()
                .enumerate()
                .find_map(|(index, execution)| {
                    execution_invariant(execution).map(|invariant| InternalFailure {
                        invariant,
                        locus: InternalLocus::Execution {
                            index: index as u32,
                        },
                    })
                })
        })
        .or(match input.build {
            Some(BuildResult::InternalError { invariant }) => Some(InternalFailure {
                invariant: *invariant,
                locus: InternalLocus::Build,
            }),
            _ => None,
        })
        .or_else(|| {
            input
                .roles
                .iter()
                .find_map(|r| match r.build.as_ref().map(|b| &b.result) {
                    Some(super::RoleBuildResult::InternalError { invariant }) => {
                        Some(InternalFailure {
                            invariant: *invariant,
                            locus: InternalLocus::Build,
                        })
                    }
                    _ => None,
                })
        })
        .or_else(|| {
            input.tests.iter().find_map(|test| match test {
                TestVerdict::InternalError { invariant } => Some(InternalFailure {
                    invariant: *invariant,
                    locus: InternalLocus::Job,
                }),
                _ => None,
            })
        })
        .or_else(|| {
            (primary_verdict == JobVerdict::InternalError).then_some(InternalFailure {
                invariant: Invariant::JobEvidence,
                locus: InternalLocus::Job,
            })
        })
        .or_else(|| input.internal_after_freeze.cloned());
    JobResult {
        primary_verdict,
        verdict: if input.internal_after_freeze.is_some() {
            JobVerdict::InternalError
        } else {
            primary_verdict
        },
        internal,
    }
}
fn primary_verdict(input: &JobInput<'_>) -> JobVerdict {
    if input.kind == JobKind::Build && input.build.is_none() && !input.primary.is_empty()
        || input.internal_before_freeze.is_some()
        || input
            .primary
            .iter()
            .any(|e| execution_invariant(e).is_some())
        || matches!(input.build, Some(BuildResult::InternalError { .. }))
        || input.roles.iter().any(|r| {
            matches!(
                r.build.as_ref().map(|b| &b.result),
                Some(super::RoleBuildResult::InternalError { .. })
            )
        })
        || input
            .tests
            .iter()
            .any(|v| matches!(v, TestVerdict::InternalError { .. }))
        || matches!(input.scoring, Scoring::PassFail | Scoring::Groups)
            && input.tests.iter().any(|v| matches!(v, TestVerdict::Scored))
        || test_score(input.scoring, &TestVerdict::Passed, None).is_err()
        || input.kind != JobKind::Test && !input.tests.is_empty()
        || input.kind == JobKind::Test && (input.selected_tests == 0) != input.tests.is_empty()
    {
        return JobVerdict::InternalError;
    }
    let has_class = |token: &str| {
        input
            .primary
            .iter()
            .any(|e| e.class.as_ref().is_some_and(|c| c.wire_token() == token))
    };
    let has_test = |token: &str| input.tests.iter().any(|v| v.wire_token() == token);
    let relevant = |token: &str| {
        if input.kind == JobKind::Test && !input.playback {
            has_test(token)
        } else {
            has_class(token)
        }
    };
    if matches!(input.build, Some(BuildResult::Infrastructure { .. }))
        || input.roles.iter().any(|r| {
            matches!(
                r.build.as_ref().map(|b| &b.result),
                Some(super::RoleBuildResult::Infrastructure { .. })
            )
        })
        || relevant("infrastructure")
    {
        return JobVerdict::Infrastructure;
    }
    if matches!(input.build, Some(BuildResult::Cancelled))
        || input.roles.iter().any(|r| {
            matches!(
                r.build.as_ref().map(|b| &b.result),
                Some(super::RoleBuildResult::Cancelled)
            )
        })
        || relevant("cancelled")
        // A normally ended persistent session may cancel an admitted next
        // validator during preparation. That physical cancellation is cleanup,
        // not job intent. Its active case retains S's failure; actual global
        // interruption is already represented by the affected test above.
        || (!input.tests.iter().any(|test| matches!(test,
            TestVerdict::NotRun { reason: SkipReason::SessionEnded }))
            && input.primary.iter().any(|e| e.coverage.is_cancelled()))
    {
        return JobVerdict::Cancelled;
    }
    if matches!(input.build, Some(BuildResult::Failed { .. }))
        || input.roles.iter().any(|r| {
            matches!(
                r.build.as_ref().map(|b| &b.result),
                Some(super::RoleBuildResult::Failed { .. })
            )
        })
    {
        return JobVerdict::BuildFailed;
    }
    if input.playback {
        return JobVerdict::Diagnostic;
    }
    for (token, verdict) in [
        ("wall_deadline", JobVerdict::WallDeadline),
        ("session_limit", JobVerdict::SessionLimit),
        ("idle", JobVerdict::Idle),
        ("output_budget", JobVerdict::OutputBudget),
        ("memory_limit", JobVerdict::MemoryLimit),
        ("cpu_time_limit", JobVerdict::CpuTimeLimit),
        ("signal", JobVerdict::Signal),
        ("nonzero_exit", JobVerdict::NonzeroExit),
        ("checker_failed", JobVerdict::CheckerFailed),
        ("output_rejected", JobVerdict::OutputRejected),
        ("wrong_answer", JobVerdict::WrongAnswer),
        ("presentation_error", JobVerdict::PresentationError),
        ("unchecked", JobVerdict::Unchecked),
    ] {
        if relevant(token) {
            return verdict;
        }
    }
    if input.kind == JobKind::Test {
        if input.selected_tests == 0 {
            JobVerdict::NoTests
        } else if input
            .tests
            .iter()
            .all(|v| matches!(v, TestVerdict::Passed | TestVerdict::Scored))
            && matches!(input.scoring, Scoring::Points { .. })
        {
            JobVerdict::Scored
        } else if input.tests.iter().all(|v| matches!(v, TestVerdict::Passed)) {
            JobVerdict::Passed
        } else {
            JobVerdict::InternalError
        }
    } else {
        JobVerdict::Succeeded
    }
}

/// Counts are over the bounded plan (at most 10,000 executions). Invalidity is
/// orthogonal to coverage and class; neither observation is rewritten.
pub fn coverage_counts(
    primary: &[ExecutionResult],
    hooks: &[ExecutionResult],
    tests: &[TestVerdict],
) -> Counts {
    fn cov(executions: &[ExecutionResult]) -> Cov {
        let mut counts = Cov::default();
        for execution in executions {
            counts.planned += 1;
            match execution.coverage {
                Coverage::Started => counts.started += 1,
                Coverage::Transferred => counts.transferred += 1,
                Coverage::NotStarted { .. } => counts.not_started += 1,
                Coverage::Skipped { .. } => counts.skipped += 1,
                Coverage::Admitted => counts.admitted += 1,
            }
            if execution_invariant(execution).is_some() {
                counts.invalid += 1;
            }
        }
        counts
    }
    let mut counts = Counts {
        primary: cov(primary),
        hooks: cov(hooks),
        ..Counts::default()
    };
    counts.partial = counts.primary.started != counts.primary.planned;
    for execution in primary {
        let field = match &execution.class {
            Some(RunClass::ExitedZero) => &mut counts.by_class.exited_zero,
            Some(RunClass::NonzeroExit { .. }) => &mut counts.by_class.nonzero_exit,
            Some(RunClass::Signal { .. }) => &mut counts.by_class.signal,
            Some(RunClass::WallDeadline) => &mut counts.by_class.wall_deadline,
            Some(RunClass::OutputBudget { .. }) => &mut counts.by_class.output_budget,
            Some(RunClass::MemoryLimit) => &mut counts.by_class.memory_limit,
            Some(RunClass::CpuTimeLimit) => &mut counts.by_class.cpu_time_limit,
            Some(RunClass::Cancelled) => &mut counts.by_class.cancelled,
            Some(RunClass::Infrastructure { .. }) => &mut counts.by_class.infrastructure,
            None if matches!(execution.coverage, Coverage::Skipped { .. }) => {
                &mut counts.by_class.skipped
            }
            None => &mut counts.by_class.unknown,
        };
        *field += 1;
    }
    for verdict in tests {
        counts.tests += 1;
        let field = match verdict {
            TestVerdict::PresentationError => &mut counts.by_verdict.presentation_error,
            TestVerdict::Scored => &mut counts.by_verdict.scored,
            TestVerdict::SessionLimit => &mut counts.by_verdict.session_limit,
            TestVerdict::Idle => &mut counts.by_verdict.idle,
            TestVerdict::Passed => &mut counts.by_verdict.passed,
            TestVerdict::WrongAnswer | TestVerdict::MissingOutput => {
                &mut counts.by_verdict.wrong_answer
            }
            TestVerdict::OutputRejected => &mut counts.by_verdict.output_rejected,
            TestVerdict::Unchecked => &mut counts.by_verdict.unchecked,
            TestVerdict::CheckerFailed => &mut counts.by_verdict.checker_failed,
            TestVerdict::WallDeadline => &mut counts.by_verdict.wall_deadline,
            TestVerdict::OutputBudget => &mut counts.by_verdict.output_budget,
            TestVerdict::MemoryLimit => &mut counts.by_verdict.memory_limit,
            TestVerdict::CpuTimeLimit => &mut counts.by_verdict.cpu_time_limit,
            TestVerdict::Signal => &mut counts.by_verdict.signal,
            TestVerdict::NonzeroExit => &mut counts.by_verdict.nonzero_exit,
            TestVerdict::Cancelled => &mut counts.by_verdict.cancelled,
            TestVerdict::Infrastructure => &mut counts.by_verdict.infrastructure,
            TestVerdict::NotRun { .. } => &mut counts.by_verdict.not_run,
            TestVerdict::InternalError { .. } => &mut counts.by_verdict.internal_error,
        };
        *field += 1;
    }
    counts
}

/// Per-test points depend on the final verdict, never a diagnostic check.
pub fn test_score(
    scoring: Scoring,
    verdict: &TestVerdict,
    raw: Option<Score>,
) -> Result<Option<Score>, Invariant> {
    let Scoring::Points { scale, .. } = scoring else {
        return Ok(None);
    };
    if scale.nanounits() < Score::UNIT
        || scale.nanounits() % Score::UNIT != 0
        || scale.nanounits() > 1_000_000_000 * Score::UNIT
    {
        return Err(Invariant::CheckEvidence);
    }
    Ok(match verdict {
        TestVerdict::Passed => Some(scale),
        TestVerdict::Scored => Some(
            raw.filter(|v| *v <= scale)
                .ok_or(Invariant::CheckEvidence)?,
        ),
        TestVerdict::WrongAnswer
        | TestVerdict::MissingOutput
        | TestVerdict::OutputRejected
        | TestVerdict::PresentationError
        | TestVerdict::WallDeadline
        | TestVerdict::SessionLimit
        | TestVerdict::Idle
        | TestVerdict::OutputBudget
        | TestVerdict::MemoryLimit
        | TestVerdict::CpuTimeLimit
        | TestVerdict::Signal
        | TestVerdict::NonzeroExit => Score::new(0),
        _ => None,
    })
}
/// Checked arithmetic also makes malformed producer input an invariant.
pub fn aggregate_score(
    scoring: Scoring,
    scores: &[Option<Score>],
) -> Result<Option<AggregateScore>, Invariant> {
    let Scoring::Points { scale, aggregation } = scoring else {
        return Ok(None);
    };
    test_score(scoring, &TestVerdict::Passed, None)?;
    if scores.len() > 10_000 || scores.iter().flatten().any(|v| *v > scale) {
        return Err(Invariant::JobEvidence);
    }
    if scores.is_empty() {
        return Ok(Some(AggregateScore::NoTests {
            selection: None,
            groups: None,
        }));
    }
    let missing = scores.iter().filter(|v| v.is_none()).count() as u32;
    if missing != 0 {
        return Ok(Some(AggregateScore::Incomplete {
            aggregation,
            missing,
            selection: None,
            groups: None,
            full: None,
        }));
    }
    let (value, max) = match aggregation {
        Aggregation::Sum => (
            scores.iter().flatten().map(|v| v.nanounits()).sum(),
            scale.nanounits() * scores.len() as i128,
        ),
        Aggregation::Groups => return Err(Invariant::JobEvidence),
        Aggregation::Min => (
            scores
                .iter()
                .flatten()
                .map(|v| v.nanounits())
                .min()
                .ok_or(Invariant::JobEvidence)?,
            scale.nanounits(),
        ),
    };
    Ok(Some(AggregateScore::Points {
        aggregation,
        value: Score::new(value).ok_or(Invariant::JobEvidence)?,
        max: Score::new(max).ok_or(Invariant::JobEvidence)?,
        full: value == max,
        selection: None,
        groups: None,
    }))
}

#[derive(Clone, Copy, Debug)]
pub struct BatchInput<'a> {
    pub validator: Option<&'a JudgeInput>,
    pub solution: &'a ExecutionResult,
    /// None selects B8's built-in comparison path.
    pub checker: Option<&'a JudgeInput>,
    pub scoring: Scoring,
    pub admission: CheckAdmission,
    pub answer_present: bool,
    pub comparison: &'a Comparison,
    pub output_file: Option<&'a OutputFile>,
}
fn judged(outcome: JudgedCheck) -> CheckKind {
    CheckKind::Judged {
        outcome: Box::new(outcome),
    }
}
fn judge_failure(class: JudgeFailClass, role: JudgeRole, reason: JudgeReason) -> CheckKind {
    judged(JudgedCheck::JudgeFailed {
        class,
        role,
        reason,
    })
}
fn batch_pair(kind: CheckKind, verdict: TestVerdict) -> (CheckOutcome, TestVerdict) {
    (
        CheckOutcome {
            kind,
            diagnostic: false,
        },
        verdict,
    )
}
fn batch_internal() -> (CheckOutcome, TestVerdict) {
    batch_pair(
        CheckKind::InternalError {
            invariant: Invariant::CheckEvidence,
        },
        TestVerdict::InternalError {
            invariant: Invariant::CheckEvidence,
        },
    )
}
/// B1–B4 and B9–B12 share this coverage prefix, before profile decisions.
fn batch_coverage(execution: &ExecutionResult) -> Option<(CheckOutcome, TestVerdict)> {
    let (reason, verdict) = match execution.coverage {
        Coverage::Skipped {
            reason: SkipReason::Cancelled,
        } => (CheckNotAdmitted::Cancelled, TestVerdict::Cancelled),
        Coverage::Skipped { reason }
            if matches!(
                reason,
                SkipReason::BuildNotSucceeded
                    | SkipReason::AdmissionClosed
                    | SkipReason::SubmitNotSucceeded
            ) =>
        {
            (
                CheckNotAdmitted::RunNotEligible,
                TestVerdict::NotRun { reason },
            )
        }
        Coverage::NotStarted {
            reason: NotStartedReason::CancelledBeforeStart,
        }
        | Coverage::Transferred => (CheckNotAdmitted::RunNotEligible, TestVerdict::Cancelled),
        Coverage::NotStarted { .. } => (
            CheckNotAdmitted::RunNotEligible,
            TestVerdict::Infrastructure,
        ),
        _ => match execution.class {
            Some(RunClass::Infrastructure { .. }) => (
                CheckNotAdmitted::RunNotEligible,
                TestVerdict::Infrastructure,
            ),
            Some(RunClass::Cancelled) => (CheckNotAdmitted::RunNotEligible, TestVerdict::Cancelled),
            _ => return None,
        },
    };
    Some(batch_pair(CheckKind::NotAdmitted { reason }, verdict))
}
/// B18–B37: profile, crash, cleanup, extraction, syntax, protocol, matrix.
/// `read` carries finalized stage-2–4 observations; parsing belongs to producers.
fn checker_outcome(checker: &JudgeInput, scoring: Scoring) -> (CheckOutcome, TestVerdict) {
    use JudgeFailClass as C;
    use JudgeReason as R;
    let Some(class) = checker.execution.class.as_ref() else {
        return batch_internal();
    };
    let failed = |class, reason| {
        batch_pair(
            judge_failure(class, JudgeRole::Checker, reason),
            TestVerdict::CheckerFailed,
        )
    };
    if checker.profile == JudgeProfile::Simple {
        if !matches!(
            class,
            RunClass::ExitedZero | RunClass::NonzeroExit { code: 1 }
        ) {
            return JudgeReason::from_class(class)
                .map_or_else(batch_internal, |reason| failed(C::Crashed, reason));
        }
    } else if matches!(
        class,
        RunClass::MemoryLimit
            | RunClass::CpuTimeLimit
            | RunClass::Signal { .. }
            | RunClass::WallDeadline
            | RunClass::OutputBudget { .. }
    ) {
        return failed(
            C::Crashed,
            JudgeReason::from_class(class).unwrap_or(R::ExitCode),
        );
    }
    if checker.cleanup_unverified {
        return batch_pair(
            judged(JudgedCheck::Unchecked {
                reason: CheckingUnchecked::CheckingUnverified,
            }),
            TestVerdict::Unchecked,
        );
    }
    let reject = |fail| {
        batch_pair(
            judged(JudgedCheck::Rejected {
                fail,
                role: JudgeRole::Checker,
            }),
            if fail == JudgeFail::WrongAnswer {
                TestVerdict::WrongAnswer
            } else {
                TestVerdict::PresentationError
            },
        )
    };
    if checker.profile == JudgeProfile::Simple {
        return if matches!(class, RunClass::ExitedZero) {
            batch_pair(CheckKind::Passed, TestVerdict::Passed)
        } else {
            reject(JudgeFail::WrongAnswer)
        };
    }
    let (outcome, raw) = match &checker.read {
        JudgeRead::Io { os_error } => {
            return batch_pair(
                CheckKind::CheckError {
                    os_error: *os_error,
                },
                TestVerdict::Infrastructure,
            );
        }
        JudgeRead::Invalid(reason)
            if matches!(
                reason,
                R::ReportMissing
                    | R::ReportNotRegular
                    | R::ReportUnreadable
                    | R::ReportTooLarge
                    | R::ReportUndecodable
                    | R::ReportMalformed
                    | R::ReportSchema
                    | R::PointsInvalid
            ) =>
        {
            return failed(C::ReportInvalid, *reason);
        }
        // Points outside a `points` outcome are a stage-4 schema error (B28)
        // that the producer classifies; reaching here they are an orphan.
        JudgeRead::Parsed { outcome, raw }
            if raw.is_none() || *outcome == TestlibOutcome::Points =>
        {
            (*outcome, *raw)
        }
        _ => return batch_internal(),
    };
    if outcome == TestlibOutcome::Points
        && raw.is_none_or(|raw| match scoring {
            Scoring::Points { scale, .. } => raw > scale,
            Scoring::PassFail | Scoring::Groups => false,
        })
    {
        return failed(C::ReportInvalid, R::PointsInvalid);
    }
    let exit = match class {
        RunClass::ExitedZero => 0,
        RunClass::NonzeroExit { code } => *code,
        _ => return batch_internal(),
    };
    if ![0, 1, 2, 3, 7].contains(&exit) {
        return failed(C::ProtocolUnsupported, R::ExitUnsupported);
    }
    if outcome == TestlibOutcome::Unsupported {
        return failed(C::ProtocolUnsupported, R::OutcomeUnsupported);
    }
    if outcome == TestlibOutcome::Points && matches!(scoring, Scoring::PassFail | Scoring::Groups) {
        return failed(C::ProtocolUnsupported, R::PointsNotEnabled);
    }
    const MATRIX: &[(i64, TestlibOutcome)] = &[
        (0, TestlibOutcome::Accepted),
        (1, TestlibOutcome::WrongAnswer),
        (2, TestlibOutcome::PresentationError),
        (3, TestlibOutcome::Fail),
        (7, TestlibOutcome::Points),
    ];
    if !MATRIX.contains(&(exit, outcome)) {
        return failed(C::ReportInvalid, R::Disagreement);
    }
    match outcome {
        TestlibOutcome::Accepted => batch_pair(CheckKind::Passed, TestVerdict::Passed),
        TestlibOutcome::WrongAnswer => reject(JudgeFail::WrongAnswer),
        TestlibOutcome::PresentationError => reject(JudgeFail::PresentationError),
        TestlibOutcome::Fail => failed(C::DeclaredFail, R::DeclaredFail),
        TestlibOutcome::Points => match (raw, scoring) {
            (Some(raw), Scoring::Points { scale, .. }) => batch_pair(
                judged(JudgedCheck::Scored {
                    raw,
                    scale,
                    role: JudgeRole::Checker,
                }),
                TestVerdict::Scored,
            ),
            _ => batch_internal(),
        },
        TestlibOutcome::Unsupported => batch_internal(),
    }
}
/// Report §2.17: transport stages precede ordinary final judging. The three
/// verification flags describe complete frozen stdout and confirmed cleanup
/// for run 1, bridge (true when absent), and run 2 respectively.
pub fn two_pass_outcome(
    final_input: &BatchInput<'_>,
    run1: &ExecutionResult,
    bridge: Option<&JudgeInput>,
    verified: [bool; 3],
) -> (CheckOutcome, TestVerdict) {
    if [
        Some(run1),
        Some(final_input.solution),
        final_input.validator.map(|j| &j.execution),
        bridge.map(|j| &j.execution),
        final_input.checker.map(|j| &j.execution),
    ]
    .into_iter()
    .flatten()
    .any(|e| execution_invariant(e).is_some())
    {
        return batch_internal();
    }
    if let Some(pair) = final_input.validator.and_then(validation_outcome) {
        return pair;
    }
    let unchecked = || {
        batch_pair(
            judged(JudgedCheck::Unchecked {
                reason: CheckingUnchecked::CheckingUnverified,
            }),
            TestVerdict::Unchecked,
        )
    };
    let pass_failure = |solution: &ExecutionResult| {
        let mut check = check_outcome(
            solution,
            CheckAdmission::NoIntent,
            false,
            &Comparison::NotRun,
        );
        let verdict = test_verdict(solution, &check);
        // Two-pass judging stops at an unsuccessful pass; no diagnostic
        // final check is admitted, unlike ordinary batch execution.
        if check.diagnostic {
            check.kind = CheckKind::NotAdmitted {
                reason: CheckNotAdmitted::RunNotEligible,
            };
            check.diagnostic = false;
        }
        (check, verdict)
    };
    if run1.coverage != Coverage::Started || run1.class != Some(RunClass::ExitedZero) {
        return pass_failure(run1);
    }
    if !verified[0] {
        return unchecked();
    }
    if let Some(bridge) = bridge {
        let solution = ExecutionResult {
            coverage: Coverage::Started,
            class: Some(RunClass::ExitedZero),
            invariant: None,
        };
        let (mut check, verdict) = batch_outcome(&BatchInput {
            validator: None,
            solution: &solution,
            checker: Some(bridge),
            scoring: Scoring::PassFail,
            admission: CheckAdmission::NoIntent,
            answer_present: true,
            comparison: &Comparison::NotRun,
            output_file: None,
        });
        if let CheckKind::Judged { outcome } = &mut check.kind {
            match outcome.as_mut() {
                JudgedCheck::Rejected { role, .. }
                | JudgedCheck::JudgeFailed { role, .. }
                | JudgedCheck::Scored { role, .. } => *role = JudgeRole::Bridge,
                JudgedCheck::Unchecked { .. } => {}
            }
        }
        if verdict != TestVerdict::Passed {
            return (check, verdict);
        }
        if !verified[1] {
            return unchecked();
        }
    }
    if final_input.solution.coverage != Coverage::Started
        || final_input.solution.class != Some(RunClass::ExitedZero)
    {
        return pass_failure(final_input.solution);
    }
    if !verified[2] {
        return unchecked();
    }
    batch_outcome(final_input)
}

/// First matching batch row, over evidence only. Orphans never invent success.
pub fn batch_outcome(input: &BatchInput<'_>) -> (CheckOutcome, TestVerdict) {
    if [input.validator, input.checker]
        .into_iter()
        .flatten()
        .any(|v| execution_invariant(&v.execution).is_some())
        || execution_invariant(input.solution).is_some()
    {
        return batch_internal();
    }
    if let Some(pair) = input.validator.and_then(validation_outcome) {
        return pair;
    }
    let Some(checker) = input.checker else {
        // B8: kind `compare` keeps §§2.4, 2.5 and 2.15 unchanged.
        return if let Some(output) = input.output_file {
            let (_, check, verdict) = file_test_outcome(
                input.solution,
                input.admission,
                input.answer_present,
                input.comparison,
                output,
            );
            (check, verdict)
        } else {
            let check = check_outcome(
                input.solution,
                input.admission,
                input.answer_present,
                input.comparison,
            );
            let verdict = test_verdict(input.solution, &check);
            (check, verdict)
        };
    };
    if let Some(pair) = batch_coverage(input.solution) {
        return pair;
    }
    let mut solution = input.solution.clone();
    if let (Some(class), Some(output)) = (&solution.class, input.output_file) {
        solution.class = Some(file_test_class(class, output));
    }
    let Some(class) = solution.class.as_ref() else {
        return batch_internal();
    };
    if checker.execution.coverage
        == (Coverage::Skipped {
            reason: SkipReason::Cancelled,
        })
    {
        return batch_pair(
            CheckKind::NotAdmitted {
                reason: CheckNotAdmitted::Cancelled,
            },
            TestVerdict::Cancelled,
        );
    }
    if matches!(class, RunClass::ExitedZero)
        && checker.execution.coverage
            == (Coverage::Skipped {
                reason: SkipReason::AdmissionClosed,
            })
    {
        return batch_pair(
            CheckKind::NotAdmitted {
                reason: CheckNotAdmitted::RunNotEligible,
            },
            TestVerdict::NotRun {
                reason: SkipReason::AdmissionClosed,
            },
        );
    }
    if checker.execution.coverage.is_cancelled()
        || checker.execution.class == Some(RunClass::Cancelled)
    {
        return batch_pair(
            judged(JudgedCheck::Unchecked {
                reason: CheckingUnchecked::CheckingInterrupted,
            }),
            TestVerdict::Cancelled,
        );
    }
    let collection = input
        .output_file
        .filter(|v| !matches!(v, OutputFile::Collected { .. }));
    let ineligible = matches!(
        checker.execution.coverage,
        Coverage::Skipped {
            reason: SkipReason::AdmissionClosed
        } | Coverage::NotStarted { .. }
    ) || matches!(
        checker.execution.class,
        Some(RunClass::Infrastructure { .. })
    );
    let not_eligible = checker.execution.coverage
        == (Coverage::Skipped {
            reason: SkipReason::NotEligible,
        });
    let mut pair = if let (true, Some(output)) = (not_eligible, collection) {
        // B14a, or B16's diagnostic collection check.
        let (_, check, verdict) = file_test_outcome(
            &solution,
            CheckAdmission::NoIntent,
            false,
            &Comparison::NotRun,
            output,
        );
        (check, verdict)
    } else if ineligible {
        batch_pair(
            CheckKind::NotAdmitted {
                reason: CheckNotAdmitted::RunNotEligible,
            },
            TestVerdict::Infrastructure,
        )
    } else if checker.execution.coverage == Coverage::Started {
        checker_outcome(checker, input.scoring)
    } else {
        return batch_internal();
    };
    if matches!(pair.1, TestVerdict::InternalError { .. }) {
        return pair;
    }
    if class.diagnostic() {
        pair.0.diagnostic = !matches!(pair.0.kind, CheckKind::NotAdmitted { .. });
        pair.1 = match class {
            RunClass::WallDeadline => TestVerdict::WallDeadline,
            RunClass::OutputBudget { .. } => TestVerdict::OutputBudget,
            RunClass::MemoryLimit => TestVerdict::MemoryLimit,
            RunClass::CpuTimeLimit => TestVerdict::CpuTimeLimit,
            RunClass::Signal { .. } => TestVerdict::Signal,
            RunClass::NonzeroExit { .. } => TestVerdict::NonzeroExit,
            _ => return batch_internal(),
        };
    }
    pair
}

fn validation_outcome(validator: &JudgeInput) -> Option<(CheckOutcome, TestVerdict)> {
    // A transferred validator has class `cancelled`: B4.
    if let Some(pair) = batch_coverage(&validator.execution) {
        return Some(pair);
    }
    match validator.execution.class.as_ref() {
        Some(RunClass::ExitedZero) => {}
        Some(class) => {
            let (failure, reason) = if validator.profile == JudgeProfile::Testlib {
                (JudgeFailClass::TestDataError, JudgeReason::ValidationFailed)
            } else if matches!(class, RunClass::NonzeroExit { code: 1 }) {
                (JudgeFailClass::TestDataError, JudgeReason::InvalidInput)
            } else if let Some(reason) = JudgeReason::from_class(class) {
                (JudgeFailClass::Crashed, reason)
            } else {
                return Some(batch_internal());
            };
            return Some(batch_pair(
                judge_failure(failure, JudgeRole::Validator, reason),
                TestVerdict::CheckerFailed,
            ));
        }
        None => return Some(batch_internal()),
    }
    None
}

/// File-set derivation has no solution result or execution class.
pub fn submitted_outcome(
    output: &super::SubmittedOutput,
    validator: Option<&JudgeInput>,
    checker: Option<&JudgeInput>,
    scoring: Scoring,
    comparison: &Comparison,
    answer: bool,
    skip: Option<SkipReason>,
) -> (CheckOutcome, TestVerdict) {
    if let Some(reason) = skip {
        return batch_pair(
            CheckKind::NotAdmitted {
                reason: CheckNotAdmitted::RunNotEligible,
            },
            if reason == SkipReason::Cancelled {
                TestVerdict::Cancelled
            } else {
                TestVerdict::NotRun { reason }
            },
        );
    }
    if let super::SubmittedOutput::IoError { os_error } = output {
        return batch_pair(
            CheckKind::CheckError {
                os_error: *os_error,
            },
            TestVerdict::Infrastructure,
        );
    }
    if let Some(pair) = validator.and_then(validation_outcome) {
        return pair;
    }
    match output {
        super::SubmittedOutput::Missing => {
            return batch_pair(CheckKind::MissingOutput, TestVerdict::MissingOutput);
        }
        super::SubmittedOutput::TooLarge { .. } => {
            return batch_pair(
                CheckKind::OutputRejected {
                    reason: super::OutputRejectReason::TooLarge,
                },
                TestVerdict::OutputRejected,
            );
        }
        _ => {}
    }
    if let Some(checker) = checker {
        return batch_coverage(&checker.execution)
            .unwrap_or_else(|| checker_outcome(checker, scoring));
    }
    if !answer {
        return batch_pair(CheckKind::Unchecked, TestVerdict::Unchecked);
    }
    match comparison {
        Comparison::Outcome(compare::CheckOutcome::Passed) => {
            batch_pair(CheckKind::Passed, TestVerdict::Passed)
        }
        Comparison::Outcome(compare::CheckOutcome::Failed(diag)) => batch_pair(
            CheckKind::Failed { diag: diag.clone() },
            TestVerdict::WrongAnswer,
        ),
        Comparison::Outcome(compare::CheckOutcome::CheckerFailed(diag)) => batch_pair(
            CheckKind::CheckerFailed { diag: diag.clone() },
            TestVerdict::CheckerFailed,
        ),
        Comparison::IoError { os_error } => batch_pair(
            CheckKind::CheckError {
                os_error: *os_error,
            },
            TestVerdict::Infrastructure,
        ),
        _ => batch_internal(),
    }
}
