//! Two-pass stress composes the ordinary pass staging and judging reducers.
use super::*;
use crate::jobs::engine::{ExecutionReport, judging};
use crate::report::{self as r, CheckKind, RunClass};

#[derive(Debug, Default)]
pub(super) struct Pipelines {
    executions: Vec<StageEvidence>,
    pub oracle_success: bool,
    pub outcomes: [Option<(BatchRole, r::CheckOutcome)>; 2],
}

#[derive(Debug)]
struct StageEvidence {
    role: BatchRole,
    execution: r::ExecutionResult,
    verified: bool,
    judge: Option<Box<r::JudgeInput>>,
}

impl Pipelines {
    #[allow(clippy::too_many_arguments)] // Frozen judging settings and one finalized execution.
    pub fn observe(
        &mut self,
        role: BatchRole,
        execution: &ExecutionReport,
        comparison: Option<r::CheckOutcome>,
        profile: r::JudgeProfile,
        scoring: r::Scoring,
        has_checker: bool,
        invalid_answer: bool,
    ) -> RunGate {
        use BatchRole as R;
        let brute = matches!(
            role,
            R::BruteRun1 | R::BruteBridge | R::BruteRun2 | R::BruteChecker
        );
        let side = usize::from(!brute);
        let bridge = matches!(role, R::BruteBridge | R::CandidateBridge);
        let verified = judging::verified_stdout(execution);
        let success = execution.result.class == Some(RunClass::ExitedZero) && verified;
        self.executions.push(StageEvidence {
            role,
            execution: execution.result.clone(),
            verified,
            judge: (bridge || matches!(role, R::BruteChecker | R::CandidateChecker)).then(|| {
                Box::new(judging::input(
                    execution,
                    if bridge {
                        r::JudgeProfile::Testlib
                    } else {
                        profile
                    },
                ))
            }),
        });
        if role.pass() == Some(1) && success {
            return RunGate::Continue;
        }
        if bridge
            && success
            && judging::own_result(
                &judging::input(execution, r::JudgeProfile::Testlib),
                r::Scoring::PassFail,
            ) == Some(r::JudgeResult::Passed)
        {
            return RunGate::Continue;
        }
        if role.pass() == Some(2) && success && has_checker {
            return RunGate::Continue;
        }
        let roles = if brute {
            [R::BruteRun1, R::BruteBridge, R::BruteRun2, R::BruteChecker]
        } else {
            [
                R::CandidateRun1,
                R::CandidateBridge,
                R::CandidateRun2,
                R::CandidateChecker,
            ]
        };
        let find = |role: BatchRole| self.executions.iter().find(|e| e.role == role);
        let run1 = find(roles[0]).expect("admitted pass 1");
        let bridge = find(roles[1]);
        let run2 = find(roles[2]).unwrap_or(run1);
        let checker = find(roles[3]);
        let bridge_input = bridge.and_then(|e| e.judge.as_deref());
        let checker_input = checker.and_then(|e| e.judge.as_deref());
        // The comparator's real result was obtained from frozen captures by the
        // ordinary stress path. A provisional match only reduces pass eligibility.
        let provisional = r::Comparison::Outcome(crate::compare::CheckOutcome::Passed);
        let (mut check, _) = r::two_pass_outcome(
            &r::BatchInput {
                validator: None,
                solution: &run2.execution,
                checker: checker_input,
                scoring,
                admission: r::CheckAdmission::NoIntent,
                answer_present: true,
                comparison: &provisional,
                output_file: None,
            },
            &run1.execution,
            bridge_input,
            [
                run1.verified,
                bridge.is_none_or(|e| e.verified),
                run2.verified,
            ],
        );
        if !has_checker && role.pass() == Some(2) && success {
            if let Some(comparison) = comparison {
                check = comparison;
            }
        }
        let full = match &check.kind {
            CheckKind::Passed => true,
            CheckKind::Judged { outcome } => {
                matches!(outcome.as_ref(), r::JudgedCheck::Scored { raw, scale, .. } if raw == scale)
            }
            _ => false,
        };
        if brute {
            self.oracle_success = full && !invalid_answer;
        }
        self.outcomes[side] = Some((role, check));
        if brute && self.oracle_success {
            RunGate::Continue
        } else {
            RunGate::Decided
        }
    }
}

/// Every generated capture is staged with its frozen length, through the same
/// `StagedFile`/judge scratch path as ordinary two-pass tests.
pub(super) fn stage(
    role: BatchRole,
    directory: &Path,
    outputs: &[Option<(PathBuf, u64)>; ROLE_SLOTS],
    answer_none: bool,
    checker_run1: bool,
    staged: &mut Vec<crate::jobs::roles::StagedFile>,
) {
    use BatchRole as R;
    let brute = matches!(role, R::BruteBridge | R::BruteRun2 | R::BruteChecker);
    let first = if brute {
        R::BruteRun1
    } else {
        R::CandidateRun1
    };
    let bridge = if brute {
        R::BruteBridge
    } else {
        R::CandidateBridge
    };
    let last = if brute {
        R::BruteRun2
    } else {
        R::CandidateRun2
    };
    if role.pass() == Some(2) {
        let source = outputs[bridge.index()]
            .as_ref()
            .or(outputs[first.index()].as_ref());
        staged.push(crate::jobs::roles::StagedFile::pass_input(
            directory,
            source.map(|s| s.0.clone()),
            Some(source.map_or(0, |s| s.1)),
        ));
    }
    let mut copy = |destination: PathBuf, source: Option<&(PathBuf, u64)>| {
        staged.push(crate::jobs::roles::StagedFile {
            source: source.map(|s| s.0.clone()),
            bytes: Some(source.map_or(0, |s| s.1)),
            destination,
        });
    };
    if matches!(
        role,
        R::BruteBridge | R::CandidateBridge | R::BruteChecker | R::CandidateChecker
    ) {
        let is_bridge = role == bridge;
        copy(
            directory.join("cwd").join("input"),
            outputs[R::Generator.index()].as_ref(),
        );
        copy(
            directory.join("cwd").join("output"),
            outputs[if is_bridge { first } else { last }.index()].as_ref(),
        );
        copy(
            directory.join("cwd").join("answer"),
            if is_bridge || answer_none {
                None
            } else {
                outputs[R::BruteRun2.index()].as_ref()
            },
        );
        if !is_bridge && checker_run1 {
            copy(
                directory.join("cwd").join("run1"),
                outputs[first.index()].as_ref(),
            );
        }
    }
}

impl<T: Clone> LiveIteration<'_, T> {
    pub(super) fn classify_two_pass(
        &self,
        evidence: &BatchEvidence<'_>,
        pipelines: &Pipelines,
    ) -> BatchDecision {
        let mut state = self.owner.cancel.lock();
        let result = classify(evidence, pipelines, self.cancelled);
        if result.invariant && state.internal.is_none() {
            state.internal = Some(r::InternalFailure {
                invariant: r::Invariant::JobEvidence,
                locus: r::InternalLocus::Job,
            });
        }
        result
    }
}

fn classify(
    e: &BatchEvidence<'_>,
    pipelines: &Pipelines,
    cancelled: Option<BatchRole>,
) -> BatchDecision {
    use BatchRole as R;
    use IterationClass as C;
    let decision = |class, role, reason| BatchDecision {
        class,
        role,
        reason,
        invariant: false,
    };
    let invariant = || BatchDecision {
        class: C::Infrastructure,
        role: None,
        reason: "invariant",
        invariant: true,
    };
    if e.runs.len() > 10
        || e.runs
            .iter()
            .any(|run| !BatchRole::TWO_PASS.contains(&run.role))
        || e.runs
            .windows(2)
            .any(|p| p[0].role.order_index() >= p[1].role.order_index())
    {
        return invariant();
    }
    for run in e.runs {
        if let RunClass::Infrastructure { causes } = &run.class {
            return causes.primary().map_or_else(invariant, |cause| {
                decision(
                    C::Infrastructure,
                    Some(run.role),
                    match cause {
                        r::InfrastructureCause::NotStarted {
                            reason: r::NotStartedReason::RetentionBudget,
                        } => "retention_budget",
                        _ => cause.wire_token(),
                    },
                )
            });
        }
    }
    for (role, check) in pipelines.outcomes.iter().flatten() {
        match &check.kind {
            CheckKind::CheckError { .. } => {
                return decision(C::Infrastructure, Some(*role), "check_error");
            }
            CheckKind::InternalError { .. } => return invariant(),
            _ => {}
        }
    }
    if let Some(role) = e
        .runs
        .iter()
        .find(|r| r.class == RunClass::Cancelled)
        .map(|r| r.role)
        .or(cancelled)
    {
        return decision(C::Cancelled, Some(role), "cancelled");
    }
    for (role, check) in pipelines.outcomes.iter().flatten() {
        if matches!(
            &check.kind,
            CheckKind::NotAdmitted {
                reason: r::CheckNotAdmitted::Cancelled
            }
        ) {
            return decision(C::Cancelled, Some(*role), "cancelled");
        }
    }
    if let Some((role, _)) = pipelines.outcomes.iter().flatten().find(|(_, check)| {
        matches!(&check.kind, CheckKind::Judged { outcome } if matches!(outcome.as_ref(), r::JudgedCheck::Unchecked { reason: r::CheckingUnchecked::CheckingInterrupted }))
    }) {
        return decision(C::Cancelled, Some(*role), "cancelled");
    }
    // Reuse S3/S4, with no solution evidence yet. Successful input validation
    // reaches the ordinary classifier's missing-candidate invariant instead.
    let prefix: Vec<_> = e
        .runs
        .iter()
        .filter(|r| matches!(r.role, R::Generator | R::Validator))
        .cloned()
        .collect();
    let input = classify_batch(
        &BatchEvidence {
            runs: &prefix,
            check: None,
            invalid_answer: false,
            ..*e
        },
        None,
    );
    if !input.invariant {
        return input;
    }
    let generator = prefix.iter().find(|run| run.role == R::Generator);
    let validator = prefix.iter().find(|run| run.role == R::Validator);
    if e.from_input == generator.is_some()
        || generator.is_some_and(|run| run.class != RunClass::ExitedZero || !run.stdout_complete)
        || match validator {
            Some(run) => {
                run.class != RunClass::ExitedZero
                    || e.validation != Some(r::ValidationOutcome::Valid)
            }
            None => e.validation.is_some(),
        }
    {
        return invariant();
    }
    for (side, outcome) in pipelines.outcomes.iter().enumerate() {
        let Some((role, check)) = outcome else {
            continue;
        };
        let failure = if side == 0 {
            C::OracleFailure
        } else {
            C::CandidateFailure
        };
        if side == 0 && e.invalid_answer {
            return decision(failure, Some(*role), "invalid_answer");
        }
        match &check.kind {
            CheckKind::Judged { outcome } => match outcome.as_ref() {
                r::JudgedCheck::JudgeFailed { reason, .. } => {
                    return decision(
                        C::JudgeFailure,
                        Some(*role),
                        super::classification::judge_reason(*reason),
                    );
                }
                r::JudgedCheck::Rejected { fail, .. } => {
                    return decision(
                        failure,
                        Some(*role),
                        match fail {
                            r::JudgeFail::WrongAnswer => "wrong_answer",
                            r::JudgeFail::PresentationError => "presentation_error",
                        },
                    );
                }
                r::JudgedCheck::Scored { raw, scale, .. } => {
                    if *raw
                        < if side == 0 {
                            *scale
                        } else {
                            e.min_score.unwrap_or(*scale)
                        }
                    {
                        return decision(
                            failure,
                            Some(*role),
                            if side == 0 {
                                "score_below_scale"
                            } else {
                                "score_below_threshold"
                            },
                        );
                    }
                }
                r::JudgedCheck::Unchecked { reason } => {
                    return decision(
                        C::JudgeFailure,
                        Some(*role),
                        match reason {
                            r::CheckingUnchecked::CheckingInterrupted => "cancelled",
                            _ => "checking_unverified",
                        },
                    );
                }
            },
            CheckKind::Failed { diag } => {
                return decision(
                    failure,
                    Some(*role),
                    r::ComparisonReason::from(diag.as_ref()).wire_token(),
                );
            }
            CheckKind::Passed => {}
            _ => {
                if let Some(run) = e
                    .runs
                    .iter()
                    .find(|r| r.role == *role && r.class.diagnostic())
                {
                    return decision(failure, Some(*role), run.class.wire_token());
                }
                if role.pass().is_some()
                    && !check.diagnostic
                    && matches!(
                        &check.kind,
                        CheckKind::NotAdmitted {
                            reason: r::CheckNotAdmitted::RunNotEligible
                        }
                    )
                    && e.runs.iter().any(|run| {
                        run.role == *role
                            && run.class == RunClass::ExitedZero
                            && (!run.stdout_complete
                                || pipelines
                                    .executions
                                    .iter()
                                    .any(|run| run.role == *role && !run.verified))
                    })
                {
                    return decision(C::JudgeFailure, Some(*role), "checking_unverified");
                }
                return invariant();
            }
        }
    }
    if pipelines.outcomes[1].is_some() {
        decision(C::Passed, None, "passed")
    } else {
        invariant()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evidence(runs: &[BatchRunEvidence]) -> BatchEvidence<'_> {
        BatchEvidence {
            from_input: false,
            runs,
            check: None,
            validation: Some(r::ValidationOutcome::Valid),
            invalid_answer: false,
            min_score: r::Score::parse("60"),
        }
    }

    #[test]
    fn ineligible_passes_require_unverified_output_evidence() {
        for role in [
            BatchRole::BruteRun1,
            BatchRole::BruteRun2,
            BatchRole::CandidateRun1,
            BatchRole::CandidateRun2,
        ] {
            for (complete, verified) in [(false, false), (true, false), (true, true)] {
                let runs: Vec<_> = BatchRole::TWO_PASS
                    .into_iter()
                    .take_while(|r| r.order_index() <= role.order_index())
                    .map(|r| BatchRunEvidence {
                        role: r,
                        class: RunClass::ExitedZero,
                        stdout_complete: r != role || complete,
                    })
                    .collect();
                let mut pipelines = Pipelines::default();
                pipelines.executions.push(StageEvidence {
                    role,
                    execution: r::ExecutionResult {
                        coverage: r::Coverage::Started,
                        class: Some(RunClass::ExitedZero),
                        invariant: None,
                    },
                    verified,
                    judge: None,
                });
                let side = usize::from(role.token().starts_with("candidate"));
                if side == 1 {
                    pipelines.outcomes[0] = Some((
                        BatchRole::BruteChecker,
                        r::CheckOutcome {
                            kind: CheckKind::Passed,
                            diagnostic: false,
                        },
                    ));
                }
                pipelines.outcomes[side] = Some((
                    role,
                    r::CheckOutcome {
                        kind: CheckKind::NotAdmitted {
                            reason: r::CheckNotAdmitted::RunNotEligible,
                        },
                        diagnostic: false,
                    },
                ));
                let decision = classify(&evidence(&runs), &pipelines, None);
                if verified {
                    assert!(decision.invariant);
                } else {
                    assert_eq!(decision.class, IterationClass::JudgeFailure);
                    assert_eq!(decision.role, Some(role));
                    assert_eq!(decision.reason, "checking_unverified");
                    assert!(!decision.invariant);
                }
            }
        }
    }

    #[test]
    fn independent_terminal_vectors_preserve_roles_and_infrastructure_cancel_precedence() {
        let rows: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../report/wire/fixtures/two_pass_stress_vectors.json"
        ))
        .unwrap();
        for row in rows.as_array().unwrap() {
            let role = |text: &str| {
                BatchRole::TWO_PASS
                    .into_iter()
                    .find(|r| r.token() == text)
                    .unwrap()
            };
            let deciding = role(row["role"].as_str().unwrap());
            let reason = row["reason"].as_str().unwrap();
            let class = match reason {
                "nonzero_exit" | "wrong_answer" => RunClass::NonzeroExit { code: 1 },
                "presentation_error" => RunClass::NonzeroExit { code: 2 },
                "declared_fail" => RunClass::NonzeroExit { code: 3 },
                "score_below_scale" | "score_below_threshold" => RunClass::NonzeroExit { code: 7 },
                "wall_deadline" => RunClass::WallDeadline,
                "memory_limit" => RunClass::MemoryLimit,
                "cpu_time_limit" => RunClass::CpuTimeLimit,
                "signal" => RunClass::Signal {
                    signal: 9,
                    core_dumped: false,
                },
                "report_malformed" | "checking_unverified" => RunClass::ExitedZero,
                _ => panic!("unknown oracle vector"),
            };
            let judged = |outcome| r::CheckOutcome {
                kind: CheckKind::Judged {
                    outcome: Box::new(outcome),
                },
                diagnostic: false,
            };
            let check = if reason == "checking_unverified" {
                judged(r::JudgedCheck::Unchecked {
                    reason: r::CheckingUnchecked::CheckingUnverified,
                })
            } else if deciding.pass().is_some() {
                r::CheckOutcome {
                    kind: CheckKind::NotAdmitted {
                        reason: r::CheckNotAdmitted::RunNotEligible,
                    },
                    diagnostic: false,
                }
            } else {
                let judge_role = if deciding.token().ends_with("bridge") {
                    r::JudgeRole::Bridge
                } else {
                    r::JudgeRole::Checker
                };
                match reason {
                    "wrong_answer" | "presentation_error" => judged(r::JudgedCheck::Rejected {
                        fail: if reason == "wrong_answer" {
                            r::JudgeFail::WrongAnswer
                        } else {
                            r::JudgeFail::PresentationError
                        },
                        role: judge_role,
                    }),
                    "score_below_scale" | "score_below_threshold" => {
                        judged(r::JudgedCheck::Scored {
                            raw: r::Score::parse("50").unwrap(),
                            scale: r::Score::parse("100").unwrap(),
                            role: judge_role,
                        })
                    }
                    _ => judged(r::JudgedCheck::JudgeFailed {
                        class: if reason == "signal" {
                            r::JudgeFailClass::Crashed
                        } else if reason == "declared_fail" {
                            r::JudgeFailClass::DeclaredFail
                        } else {
                            r::JudgeFailClass::ReportInvalid
                        },
                        role: judge_role,
                        reason: match reason {
                            "signal" => r::JudgeReason::Signal,
                            "declared_fail" => r::JudgeReason::DeclaredFail,
                            _ => r::JudgeReason::ReportMalformed,
                        },
                    }),
                }
            };
            let side = usize::from(deciding.token().starts_with("candidate"));
            let mut pipelines = Pipelines::default();
            if side == 1 {
                pipelines.outcomes[0] = Some((
                    BatchRole::BruteChecker,
                    r::CheckOutcome {
                        kind: CheckKind::Passed,
                        diagnostic: false,
                    },
                ));
            }
            pipelines.outcomes[side] = Some((deciding, check));
            let mut runs: Vec<_> = row["runs"]
                .as_array()
                .unwrap()
                .iter()
                .map(|name| {
                    let role = role(name.as_str().unwrap());
                    BatchRunEvidence {
                        role,
                        class: if role == deciding {
                            class.clone()
                        } else {
                            RunClass::ExitedZero
                        },
                        stdout_complete: true,
                    }
                })
                .collect();
            let decision = classify(&evidence(&runs), &pipelines, None);
            assert_eq!(
                decision.class.token(),
                row["class"].as_str().unwrap(),
                "{row}"
            );
            assert_eq!(decision.role, Some(deciding));
            assert_eq!(decision.reason, reason);
            assert!(!decision.invariant);
            assert_eq!(
                classify(&evidence(&runs), &pipelines, Some(deciding)).class,
                IterationClass::Cancelled
            );
            runs.last_mut().unwrap().class = RunClass::Infrastructure {
                causes: r::InfrastructureCauses::new([r::InfrastructureCause::NotStarted {
                    reason: r::NotStartedReason::RetentionBudget,
                }]),
            };
            assert_eq!(
                classify(&evidence(&runs), &pipelines, Some(deciding)).class,
                IterationClass::Infrastructure
            );
        }
    }
}
