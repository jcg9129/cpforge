//! Adapt finalized ordinary executions to the pure batch table.
use super::{Context, ExecutionReport, PlannedExecution, Role, TestReport};
use crate::config::Comparator;
use crate::report::{self as r, Coverage, RunClass};
use crate::tests_store::{FrozenAnswer, FrozenTest};

fn same_test(a: &PlannedExecution, b: &PlannedExecution) -> bool {
    a.test
        .as_ref()
        .zip(b.test.as_ref())
        .is_some_and(|(a, b)| a == b)
}

pub(super) fn input_not_validated(plan: &PlannedExecution, earlier: &[ExecutionReport]) -> bool {
    matches!(
        plan.role,
        Role::Test { .. }
            | Role::Pass { .. }
            | Role::Checker { .. }
            | Role::Interactor { .. }
            | Role::Bridge { .. }
    ) && earlier
        .iter()
        .rev()
        .take_while(|e| same_test(plan, &e.plan))
        .find(|e| matches!(e.plan.role, Role::Validator { .. }))
        .is_some_and(|v| v.result.class != Some(RunClass::ExitedZero))
}

pub(super) fn checker_not_eligible(
    plan: &PlannedExecution,
    earlier: &[ExecutionReport],
    output_file: bool,
) -> bool {
    if matches!(
        plan.role,
        Role::Pass { pass: 2, .. } | Role::Bridge { .. } | Role::Checker { .. }
    ) {
        let predecessors: Vec<_> = earlier
            .iter()
            .rev()
            .take_while(|e| same_test(plan, &e.plan))
            .collect();
        if predecessors
            .iter()
            .any(|e| matches!(e.plan.role, Role::Pass { .. }))
        {
            return predecessors.iter().any(|e| match e.plan.role {
                Role::Pass { .. } => {
                    e.result.class != Some(RunClass::ExitedZero) || !verified_stdout(e)
                }
                Role::Bridge { .. } => {
                    own_result(&input(e, r::JudgeProfile::Testlib), r::Scoring::PassFail)
                        != Some(r::JudgeResult::Passed)
                        || !verified_stdout(e)
                }
                _ => false,
            });
        }
    }
    matches!(plan.role, Role::Checker { .. })
        && earlier
            .iter()
            .rev()
            .take_while(|e| same_test(plan, &e.plan))
            .find(|e| matches!(e.plan.role, Role::Test { .. } | Role::Pass { .. }))
            .is_none_or(|s| {
                (output_file && !collected(s))
                    || s.result.coverage != Coverage::Started
                    || s.result.class.as_ref().is_none_or(|c| {
                        matches!(c, RunClass::Infrastructure { .. } | RunClass::Cancelled)
                    })
            })
}

pub(super) fn verified_stdout(execution: &ExecutionReport) -> bool {
    execution.result.coverage == Coverage::Started
        && execution
            .evidence
            .as_deref()
            .and_then(super::ExecutionRecord::stdout)
            .is_some_and(|capture| capture.complete())
        && execution
            .summary
            .as_ref()
            .is_some_and(|s| !s.notes.contains(&r::RunNote::CleanupUnverified))
}

/// Report §2.15: with `io.output` a checker runs only on a collected file.
fn collected(solution: &ExecutionReport) -> bool {
    matches!(
        solution.evidence.as_deref(),
        Some(super::ExecutionRecord::Started(root))
            if matches!(root.output_file, Some(r::OutputFile::Collected { .. }))
    )
}

pub(super) fn validation_result(v: &ExecutionReport, profile: r::JudgeProfile) -> r::Validation {
    r::Validation {
        execution: v.plan.index,
        profile,
        outcome: match (v.result.coverage, v.result.class.as_ref()) {
            (Coverage::Started, Some(RunClass::ExitedZero)) => r::ValidationOutcome::Valid,
            (
                Coverage::Started,
                Some(
                    class @ (RunClass::MemoryLimit
                    | RunClass::CpuTimeLimit
                    | RunClass::Signal { .. }
                    | RunClass::NonzeroExit { .. }
                    | RunClass::WallDeadline
                    | RunClass::OutputBudget { .. }),
                ),
            ) => {
                if profile == r::JudgeProfile::Testlib {
                    r::ValidationOutcome::ValidationFailed
                } else if matches!(class, RunClass::NonzeroExit { code: 1 }) {
                    r::ValidationOutcome::Invalid
                } else {
                    r::ValidationOutcome::ValidatorFailed
                }
            }
            _ => r::ValidationOutcome::NotRun,
        },
        stderr: v.judge_stderr.clone(),
    }
}

pub(super) fn input(execution: &ExecutionReport, profile: r::JudgeProfile) -> r::JudgeInput {
    r::JudgeInput {
        execution: execution.result.clone(),
        profile,
        cleanup_unverified: execution
            .summary
            .as_ref()
            .is_some_and(|s| s.notes.contains(&r::RunNote::CleanupUnverified)),
        read: execution
            .judge_evidence
            .as_ref()
            .map_or(r::JudgeRead::Invalid(r::JudgeReason::ReportMissing), |e| {
                e.read.clone()
            }),
    }
}

pub(super) fn own_result(judge: &r::JudgeInput, scoring: r::Scoring) -> Option<r::JudgeResult> {
    if judge.execution.coverage != Coverage::Started {
        return None;
    }
    match judge.execution.class.as_ref()? {
        RunClass::Cancelled => {
            return Some(r::JudgeResult::NotRead {
                reason: r::JudgeNotRead::Stopped,
            });
        }
        RunClass::Infrastructure { .. } => {
            return Some(r::JudgeResult::NotRead {
                reason: r::JudgeNotRead::CleanupIncomplete,
            });
        }
        _ => {}
    }
    if matches!(judge.read, r::JudgeRead::Io { .. }) {
        return Some(r::JudgeResult::NotRead {
            reason: r::JudgeNotRead::ExtractionFailed,
        });
    }
    // The same table derives the judge's own outcome, independently of a
    // diagnostic solution failure (B16) or cancellation before admission (B13).
    let solution = r::ExecutionResult {
        coverage: Coverage::Started,
        class: Some(RunClass::ExitedZero),
        invariant: None,
    };
    let (check, _) = r::batch_outcome(&r::BatchInput {
        validator: None,
        solution: &solution,
        checker: Some(judge),
        scoring,
        admission: r::CheckAdmission::NoIntent,
        answer_present: true,
        comparison: &r::Comparison::NotRun,
        output_file: None,
    });
    Some(match check.kind {
        r::CheckKind::Passed => r::JudgeResult::Passed,
        r::CheckKind::Judged { outcome } => match *outcome {
            r::JudgedCheck::Rejected { fail, .. } => r::JudgeResult::Rejected { fail },
            r::JudgedCheck::JudgeFailed { class, reason, .. } => {
                r::JudgeResult::JudgeFailed { class, reason }
            }
            r::JudgedCheck::Scored { raw, scale, .. } => r::JudgeResult::Scored { raw, scale },
            r::JudgedCheck::Unchecked { .. } => r::JudgeResult::Unverified,
        },
        _ => return None,
    })
}

#[allow(clippy::too_many_arguments)] // Optional file capture replaces the solution execution.
pub(super) fn finish_test(
    context: &Context<'_>,
    test: FrozenTest,
    executions: &[ExecutionReport],
    comparator: &Comparator,
    config: &r::CheckConfig,
    roles: &[r::RoleReport],
    submitted: Option<(&crate::storage::outputs::Output, u32, Option<r::SkipReason>)>,
) -> TestReport {
    let effective = test
        .settings
        .check
        .as_deref()
        .map(crate::config::parse_override)
        .transpose()
        .expect("validated override");
    let comparator = match &effective {
        Some(crate::config::CheckOverride::Compare(compare)) => compare,
        _ => comparator,
    };
    let checker_name = match &effective {
        Some(crate::config::CheckOverride::Checker(name)) => Some(name.as_str()),
        _ => None,
    };
    // The caller supplies only this test's contiguous executions.
    let runs = executions;
    let solution = runs
        .iter()
        .rev()
        .find(|e| matches!(e.plan.role, Role::Test { .. } | Role::Pass { .. }));
    let validator = runs
        .iter()
        .find(|e| matches!(e.plan.role, Role::Validator { .. }));
    let checker = runs
        .iter()
        .find(|e| matches!(e.plan.role, Role::Checker { .. }));
    let profile = |role| {
        roles
            .iter()
            .find(|r| {
                r.role == role
                    && (role != r::RoleName::Checker || r.name.as_deref() == checker_name)
            })
            .and_then(|r| r.profile)
            .expect("planned judge profile")
    };
    // Report §4.6 outcomes, by the same profile reading as B5–B7.
    let validation = validator.map(|v| validation_result(v, profile(r::RoleName::Validator)));
    let v = validator.map(|v| input(v, profile(r::RoleName::Validator)));
    let c = checker.map(|c| input(c, profile(r::RoleName::Checker)));
    let run1 = runs
        .iter()
        .find(|e| matches!(e.plan.role, Role::Pass { pass: 1, .. }));
    let bridge = runs
        .iter()
        .find(|e| matches!(e.plan.role, Role::Bridge { .. }));
    let b = bridge.map(|b| input(b, r::JudgeProfile::Testlib));
    let output_file = submitted
        .map(|(o, _, _)| o.report())
        .or_else(|| solution.and_then(|s| context.output_file(s)));
    let (admission, comparison) = if checker.is_none()
        && (run1.is_none()
            || solution.is_some_and(|s| {
                s.result.class == Some(RunClass::ExitedZero) && verified_stdout(s)
            }))
        && submitted.is_none_or(|(_, _, skip)| skip.is_none())
        && v.as_ref()
            .is_none_or(|v| v.execution.class == Some(RunClass::ExitedZero))
    {
        if let Some((output, _, _)) = submitted {
            let comparison = match (&output.state, &test.answer) {
                (
                    r::SubmittedOutput::Captured { path, .. },
                    FrozenAnswer::Present { path: answer, .. },
                ) => {
                    let read = || -> std::io::Result<_> {
                        let bytes =
                            std::fs::read(crate::storage::outputs::relative(context.dir, path))?;
                        let answer = std::fs::read(answer)?;
                        Ok(crate::compare::check(
                            comparator,
                            &bytes,
                            Some(&answer),
                            true,
                        ))
                    };
                    match read() {
                        Ok(outcome) => r::Comparison::Outcome(outcome),
                        Err(error) => r::Comparison::IoError {
                            os_error: error.raw_os_error(),
                        },
                    }
                }
                _ => r::Comparison::NotRun,
            };
            (r::CheckAdmission::NoIntent, comparison)
        } else {
            context.comparison(
                solution.expect("planned solution"),
                &test.answer,
                comparator,
            )
        }
    } else {
        (r::CheckAdmission::NoIntent, r::Comparison::NotRun)
    };
    #[cfg(feature = "storage-test-hooks")]
    crate::storage::crash::barrier("judge.before_test_verdict");
    #[cfg(any(test, feature = "storage-test-hooks"))]
    context.phase_point(super::Point::BeforeTestVerdict(
        solution.map_or_else(|| submitted.expect("file capture").1, |s| s.plan.index),
    ));
    let (check, verdict) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _state = context.cancel.lock();
        if let Some((output, _, skip)) = submitted {
            return r::submitted_outcome(
                &output.state,
                v.as_ref(),
                c.as_ref(),
                config.scoring,
                &comparison,
                matches!(test.answer, FrozenAnswer::Present { .. }),
                skip,
            );
        }
        let final_input = r::BatchInput {
            validator: v.as_ref(),
            solution: &solution.expect("planned solution").result,
            checker: c.as_ref(),
            scoring: config.scoring,
            admission,
            answer_present: matches!(test.answer, FrozenAnswer::Present { .. }),
            comparison: &comparison,
            output_file: output_file.as_ref(),
        };
        if let Some(run1) = run1 {
            r::two_pass_outcome(
                &final_input,
                &run1.result,
                b.as_ref(),
                [
                    verified_stdout(run1),
                    bridge.is_none_or(verified_stdout),
                    solution.is_some_and(verified_stdout),
                ],
            )
        } else {
            r::batch_outcome(&final_input)
        }
    }))
    .unwrap_or((
        r::CheckOutcome {
            kind: r::CheckKind::InternalError {
                invariant: r::Invariant::CheckEvidence,
            },
            diagnostic: false,
        },
        r::TestVerdict::InternalError {
            invariant: r::Invariant::TestCheck,
        },
    ));
    let mut judges: Vec<_> = checker
        .zip(c.as_ref())
        .map(|(execution, input)| r::Judge {
            name: checker_name.map(str::to_owned),
            role: r::JudgeRole::Checker,
            execution: execution.plan.index,
            profile: input.profile,
            result: own_result(input, config.scoring),
            message: execution
                .judge_evidence
                .as_ref()
                .and_then(|e| e.message.clone()),
            stderr: execution.judge_stderr.clone(),
            report: execution.judge_evidence.as_ref().map(|e| e.report.clone()),
        })
        .into_iter()
        .collect();
    if let Some((execution, input)) = bridge.zip(b.as_ref()) {
        judges.insert(
            0,
            r::Judge {
                name: None,
                role: r::JudgeRole::Bridge,
                execution: execution.plan.index,
                profile: input.profile,
                result: own_result(input, r::Scoring::PassFail),
                message: execution
                    .judge_evidence
                    .as_ref()
                    .and_then(|e| e.message.clone()),
                stderr: execution.judge_stderr.clone(),
                report: execution.judge_evidence.as_ref().map(|e| e.report.clone()),
            },
        );
    }
    let raw = match &check.kind {
        r::CheckKind::Judged { outcome } => match outcome.as_ref() {
            r::JudgedCheck::Scored { raw, .. } => Some(*raw),
            _ => None,
        },
        _ => None,
    };
    let score = r::test_score(config.scoring, &verdict, raw).ok().flatten();
    TestReport {
        passes: run1.map(|r| super::Passes {
            run1: r.plan.index,
            bridge: bridge.map(|b| b.plan.index),
            run2: solution.expect("pass 2").plan.index,
        }),
        frozen: test,
        first_execution: runs.first().map_or_else(
            || submitted.expect("file insertion index").1,
            |e| e.plan.index,
        ),
        execution_count: runs.len() as u32,
        class: if let Some(run1) = run1 {
            // Pass 1 decides when it fails or its output cannot advance.
            if run1.result.class != Some(RunClass::ExitedZero) || !verified_stdout(run1) {
                run1.result.class.clone()
            } else if bridge.is_some_and(|b| {
                own_result(&input(b, r::JudgeProfile::Testlib), r::Scoring::PassFail)
                    != Some(r::JudgeResult::Passed)
                    || !verified_stdout(b)
            }) {
                None
            } else {
                solution.and_then(|s| s.result.class.clone())
            }
        } else {
            solution.and_then(|s| context.test_result(s).class)
        },
        check: Some(check),
        verdict: Some(verdict),
        output_file,
        score,
        validation,
        judges,
        session: None,
        rerun: None,
    }
}

pub(crate) fn display(
    test: &TestReport,
    executions: &[ExecutionReport],
    comparator: &Comparator,
    target: &crate::config::TargetPlan,
    config: &r::CheckConfig,
    io: Option<&r::FileIo>,
) -> r::DisplayLabel {
    let first = test.first_execution as usize;
    let count = test.execution_count as usize;
    let runs = &executions[first..first + count];
    let deciding_stage = test.passes.as_ref().and_then(|passes| {
        if test
            .validation
            .as_ref()
            .is_some_and(|v| v.outcome != r::ValidationOutcome::Valid)
        {
            return None;
        }
        let run1 = runs
            .iter()
            .find(|e| e.plan.index == passes.run1)
            .expect("pass 1");
        if run1.result.class != Some(RunClass::ExitedZero) || !verified_stdout(run1) {
            Some("run 1")
        } else if passes
            .bridge
            .and_then(|index| runs.iter().find(|e| e.plan.index == index))
            .is_some_and(|b| {
                own_result(&input(b, r::JudgeProfile::Testlib), r::Scoring::PassFail)
                    != Some(r::JudgeResult::Passed)
                    || !verified_stdout(b)
            })
        {
            Some("bridge")
        } else if runs
            .iter()
            .find(|e| e.plan.index == passes.run2)
            .is_some_and(|e| e.result.class != Some(RunClass::ExitedZero) || !verified_stdout(e))
        {
            Some("run 2")
        } else {
            None
        }
    });
    let solution = runs.iter().rev().find(|e| {
        e.plan.test.as_ref().is_some_and(|t| t == &test.frozen)
            && matches!(e.plan.role, Role::Test { .. } | Role::Pass { .. })
            && (deciding_stage != Some("run 1")
                || matches!(e.plan.role, Role::Pass { pass: 1, .. }))
    });
    let deciding_role = if test.passes.is_some() {
        Some(if deciding_stage == Some("bridge") {
            r::JudgeRole::Bridge
        } else {
            r::JudgeRole::Checker
        })
    } else {
        test.session.as_ref().map(|session| match session.verdict {
            r::SessionVerdict::Rejected { role, .. }
            | r::SessionVerdict::Scored { role, .. }
            | r::SessionVerdict::CheckerFailed { role, .. } => role,
            r::SessionVerdict::Unchecked { .. } => session
                .facts
                .iter()
                .find_map(|event| match event.fact {
                    crate::supervisor::session::Fact::ValidationDone {
                        role,
                        outcome: crate::supervisor::session::ValidationResult::Unverified,
                    } => Some(if role == crate::supervisor::session::Role::I {
                        r::JudgeRole::Interactor
                    } else {
                        r::JudgeRole::Checker
                    }),
                    _ => None,
                })
                .unwrap_or(r::JudgeRole::Interactor),
            _ if session.checking != r::InteractiveChecking::Interactor => r::JudgeRole::Checker,
            _ => r::JudgeRole::Interactor,
        })
    };
    let judged = test
        .judges
        .iter()
        .find(|j| deciding_role.is_none_or(|role| j.role == role))
        .and_then(|judge| {
            r::JudgedDisplayEvidence::from_judge(
                judge,
                executions[first..first + count]
                    .iter()
                    .find(|e| e.plan.index == judge.execution)
                    .and_then(|e| e.result.class.clone()),
            )
        })
        .map(Box::new);
    let mut display = r::label(
        r::LabelSubject::Test {
            verdict: test.verdict.as_ref().expect("derived test"),
            class: test.class.as_ref(),
            check: test.check.as_ref(),
        },
        &r::DisplayContext {
            peer_allowance_expired: test.session.as_ref().is_some_and(|session| {
                session.facts.iter().any(|e| {
                    matches!(
                        e.fact,
                        crate::supervisor::session::Fact::StopRequested {
                            role: crate::supervisor::session::Role::S,
                            cause: crate::supervisor::session::StopCause::PeerAllowanceExpired
                        }
                    )
                })
            }),
            session_deadline: test
                .session
                .as_ref()
                .map(|s| std::time::Duration::from_micros(s.deadlines.session_us)),
            idle_interval: test
                .session
                .as_ref()
                .and_then(|s| s.deadlines.idle_us.map(std::time::Duration::from_micros)),
            output_file: io
                .and_then(|io| io.output.as_ref())
                .zip(test.output_file.as_ref())
                .map(|(name, output)| (name.as_str().into(), output.clone()))
                .or_else(|| {
                    target
                        .output_only
                        .as_ref()
                        .zip(test.output_file.as_ref())
                        .map(|(pattern, output)| {
                            (
                                pattern.replace("{test}", test.frozen.id.as_str()),
                                output.clone(),
                            )
                        })
                }),
            judged,
            comparator: (config.kind == r::CheckMode::Compare)
                .then(|| r::comparator_token(comparator)),
            test_points: match (test.score, config.scoring) {
                (Some(raw), r::Scoring::Points { scale, .. }) => Some((raw, scale)),
                _ => None,
            },
            budgets: if config.kind == r::CheckMode::Interactive {
                vec![
                    (r::Stream::Stdout, 64 * 1024 * 1024),
                    (r::Stream::Stderr, 1024 * 1024),
                ]
            } else {
                vec![
                    (r::Stream::Stdout, target.run.stdout.bytes.value),
                    (r::Stream::Stderr, target.run.stderr.bytes.value),
                ]
            },
            cleanup_unverified: solution
                .and_then(|s| s.summary.as_ref())
                .is_some_and(|s| s.notes.contains(&r::RunNote::CleanupUnverified)),
            wall_deadline: solution.and_then(|s| s.summary.as_ref().map(|s| s.deadline)),
            measured_wall: solution
                .and_then(|s| s.evidence.as_deref())
                .and_then(|e| match e {
                    super::ExecutionRecord::Started(root) => root.timing.wall,
                    _ => None,
                }),
            ..r::DisplayContext::default()
                .with_execution(solution.and_then(|s| s.evidence.as_deref()))
        },
    );
    if test.verdict == Some(r::TestVerdict::WallDeadline) {
        if let Some(ms) = target
            .judge_limits
            .as_ref()
            .and_then(|p| p.enforced_deadline_ms)
        {
            display
                .qualifiers
                .retain(|q| !matches!(q, r::Qualifier::WallDeadline { .. }));
            display.qualifiers.push(r::Qualifier::JudgeTimeLimit(ms));
        }
    }
    if let Some(stage) = deciding_stage.filter(|stage| {
        test.verdict.as_ref() != Some(&r::TestVerdict::Passed)
            && test.verdict.as_ref() != Some(&r::TestVerdict::Scored)
            && (*stage != "bridge"
                || !display
                    .qualifiers
                    .iter()
                    .any(|q| matches!(q, r::Qualifier::Judged(_))))
    }) {
        display
            .qualifiers
            .insert(0, r::Qualifier::TwoPassStage(stage));
    }
    display
}
