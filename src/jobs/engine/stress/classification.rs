//! Pure retirement classification (stress §§4.1–4.2). Judging and comparison
//! supply finalized observations; admission and cleanup never invent verdicts.
use super::{BatchRole, IterationClass, LiveIteration};
use crate::report::{self, CheckKind, RunClass};

#[derive(Clone, Debug)]
pub struct BatchRunEvidence {
    pub role: BatchRole,
    pub class: RunClass,
    pub stdout_complete: bool,
}

#[derive(Debug)]
pub struct BatchEvidence<'a> {
    pub from_input: bool,
    pub runs: &'a [BatchRunEvidence],
    pub check: Option<&'a report::CheckOutcome>,
    pub validation: Option<report::ValidationOutcome>,
    pub invalid_answer: bool,
    pub min_score: Option<report::Score>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BatchDecision {
    pub class: IterationClass,
    pub role: Option<BatchRole>,
    pub reason: &'static str,
    pub invariant: bool,
}

fn decision(class: IterationClass, role: Option<BatchRole>, reason: &'static str) -> BatchDecision {
    BatchDecision {
        class,
        role,
        reason,
        invariant: false,
    }
}

fn orphan() -> BatchDecision {
    BatchDecision {
        invariant: true,
        ..decision(IterationClass::Infrastructure, None, "invariant")
    }
}

impl<T: Clone> LiveIteration<'_, T> {
    /// R2 runs under the same verdict lock as admission. A late intent alone
    /// does not cancel finished evidence: the skipped run/check or a cancelled
    /// record must witness it. R3/R4 use `begin_retirement(decision.class)`.
    pub fn classify_batch(&self, evidence: &BatchEvidence<'_>) -> BatchDecision {
        let mut state = self.owner.cancel.lock();
        let result = classify_batch(evidence, self.cancelled);
        if result.invariant && state.internal.is_none() {
            state.internal = Some(report::InternalFailure {
                invariant: report::Invariant::JobEvidence,
                locus: report::InternalLocus::Job,
            });
        }
        result
    }
}

pub fn classify_batch(evidence: &BatchEvidence<'_>, cancelled: Option<BatchRole>) -> BatchDecision {
    use BatchRole as R;
    use IterationClass as C;
    if evidence.runs.len() > 5
        || evidence
            .runs
            .windows(2)
            .any(|p| p[0].role.index() >= p[1].role.index())
    {
        return orphan();
    }
    let find = |role: BatchRole| evidence.runs.iter().find(|run| run.role == role);
    let check_role = if find(R::Checker).is_some() {
        R::Checker
    } else if find(R::Candidate).is_some() {
        R::Candidate
    } else {
        R::Brute
    };
    // S1 precedes cancellation, even when a later run was never admitted.
    for run in evidence.runs {
        if let RunClass::Infrastructure { causes } = &run.class {
            let Some(cause) = causes.primary() else {
                return orphan();
            };
            let reason = match cause {
                report::InfrastructureCause::NotStarted {
                    reason: report::NotStartedReason::RetentionBudget,
                } => "retention_budget",
                _ => cause.wire_token(),
            };
            return decision(C::Infrastructure, Some(run.role), reason);
        }
    }
    if let Some(check) = evidence.check {
        match &check.kind {
            CheckKind::CheckError { .. } => {
                return decision(C::Infrastructure, Some(check_role), "check_error");
            }
            CheckKind::InternalError { .. } => return orphan(),
            _ => {}
        }
    }
    // S2: explicit witnesses only. Transferred creation reduces to Cancelled.
    if let Some(run) = evidence
        .runs
        .iter()
        .find(|r| r.class == RunClass::Cancelled)
    {
        return decision(C::Cancelled, Some(run.role), "cancelled");
    }
    if let Some(role) = cancelled {
        return decision(
            C::Cancelled,
            (!evidence.runs.is_empty()).then_some(role),
            "cancelled",
        );
    }
    if evidence.check.is_some_and(|check| match &check.kind {
        CheckKind::NotAdmitted {
            reason: report::CheckNotAdmitted::Cancelled,
        } => true,
        CheckKind::Judged { outcome } => matches!(
            outcome.as_ref(),
            report::JudgedCheck::Unchecked {
                reason: report::CheckingUnchecked::CheckingInterrupted,
            }
        ),
        _ => false,
    }) {
        return decision(C::Cancelled, Some(check_role), "cancelled");
    }
    if let Some(generator) = find(R::Generator) {
        if evidence.from_input {
            return orphan();
        }
        if generator.class != RunClass::ExitedZero {
            return decision(
                C::GeneratorFailure,
                Some(R::Generator),
                generator.class.wire_token(),
            );
        }
        if !generator.stdout_complete {
            return orphan();
        }
    } else if !evidence.from_input {
        return orphan();
    }
    if let Some(validator) = find(R::Validator) {
        let reason = match evidence.validation {
            Some(report::ValidationOutcome::Valid) if validator.class == RunClass::ExitedZero => {
                None
            }
            Some(report::ValidationOutcome::Invalid) => Some("invalid_input"),
            Some(report::ValidationOutcome::ValidationFailed) => Some("validation_failed"),
            // B7's `<class reason>`: the class token, `exit_code` for a
            // nonzero exit (report contract §2.11).
            Some(report::ValidationOutcome::ValidatorFailed) if validator.class.diagnostic() => {
                Some(match validator.class {
                    RunClass::NonzeroExit { .. } => "exit_code",
                    _ => validator.class.wire_token(),
                })
            }
            _ => return orphan(),
        };
        if let Some(reason) = reason {
            return decision(C::ValidatorFailure, Some(R::Validator), reason);
        }
    } else if evidence.validation.is_some() {
        return orphan();
    }
    if let Some(brute) = find(R::Brute) {
        if brute.class != RunClass::ExitedZero {
            return decision(C::OracleFailure, Some(R::Brute), brute.class.wire_token());
        }
        if !brute.stdout_complete {
            return orphan();
        }
        if evidence.invalid_answer {
            return decision(C::OracleFailure, Some(R::Brute), "invalid_answer");
        }
    } else if evidence.invalid_answer {
        return orphan();
    }
    let Some(candidate) = find(R::Candidate) else {
        return orphan();
    };
    // S6 is checked before the candidate's failure. Check evidence comes from
    // the existing simple/testlib reducer, never from the checker's exit alone.
    if let Some(report::CheckOutcome {
        kind: CheckKind::Judged { outcome },
        ..
    }) = evidence.check
    {
        match outcome.as_ref() {
            report::JudgedCheck::JudgeFailed { reason, .. } => {
                return decision(C::JudgeFailure, Some(R::Checker), judge_reason(*reason));
            }
            report::JudgedCheck::Unchecked {
                reason: report::CheckingUnchecked::CheckingUnverified,
            } => return decision(C::JudgeFailure, Some(R::Checker), "checking_unverified"),
            _ => {}
        }
    }
    // S7.
    if candidate.class.diagnostic() {
        return decision(
            C::CandidateFailure,
            Some(R::Candidate),
            candidate.class.wire_token(),
        );
    }
    if candidate.class != RunClass::ExitedZero {
        return orphan();
    }
    let Some(check) = evidence.check else {
        return orphan();
    };
    match &check.kind {
        CheckKind::Failed { diag } => decision(
            C::CandidateFailure,
            Some(R::Candidate),
            report::ComparisonReason::from(diag.as_ref()).wire_token(),
        ),
        CheckKind::Judged { outcome } => match outcome.as_ref() {
            report::JudgedCheck::Rejected { fail, .. } => decision(
                C::CandidateFailure,
                Some(R::Checker),
                match fail {
                    report::JudgeFail::WrongAnswer => "wrong_answer",
                    report::JudgeFail::PresentationError => "presentation_error",
                },
            ),
            report::JudgedCheck::Scored { raw, scale, .. } => {
                if *raw < evidence.min_score.unwrap_or(*scale) {
                    decision(
                        C::CandidateFailure,
                        Some(R::Checker),
                        "score_below_threshold",
                    )
                } else {
                    decision(C::Passed, None, "passed")
                }
            }
            _ => orphan(),
        },
        // S8. A successful comparator on an incomplete capture is expressly
        // an orphan, even when its producer supplied no run-class row.
        CheckKind::Passed if candidate.stdout_complete || find(R::Checker).is_some() => {
            decision(C::Passed, None, "passed")
        }
        _ => orphan(),
    }
}

pub(super) fn judge_reason(reason: report::JudgeReason) -> &'static str {
    use report::JudgeReason as R;
    match reason {
        R::DeclaredFail => "declared_fail",
        R::ExitUnsupported => "exit_unsupported",
        R::OutcomeUnsupported => "outcome_unsupported",
        R::PointsNotEnabled => "points_not_enabled",
        R::OutsideAuthority => "outside_authority",
        R::ReportMissing => "report_missing",
        R::ReportNotRegular => "report_not_regular",
        R::ReportUnreadable => "report_unreadable",
        R::ReportTooLarge => "report_too_large",
        R::ReportUndecodable => "report_undecodable",
        R::ReportMalformed => "report_malformed",
        R::ReportSchema => "report_schema",
        R::PointsInvalid => "points_invalid",
        R::Disagreement => "disagreement",
        R::ToutMissing => "tout_missing",
        R::ToutNotRegular => "tout_not_regular",
        R::ToutUnreadable => "tout_unreadable",
        R::ToutTooLarge => "tout_too_large",
        R::Signal => "signal",
        R::ExitCode => "exit_code",
        R::WallDeadline => "wall_deadline",
        R::OutputBudget => "output_budget",
        R::MemoryLimit => "memory_limit",
        R::CpuTimeLimit => "cpu_time_limit",
        R::DialogueOutput => "dialogue_output",
        R::PeerAllowanceExpired => "peer_allowance_expired",
        R::InvalidInput => "invalid_input",
        R::ValidationFailed => "validation_failed",
    }
}

/// Reference sessions must receive full credit regardless of the candidate threshold.
pub fn reference_success(verdict: &report::SessionVerdict) -> bool {
    matches!(verdict, report::SessionVerdict::Passed)
        || matches!(verdict, report::SessionVerdict::Scored { raw, scale, .. } if raw == scale)
}

#[derive(Debug)]
pub struct SessionEvidence<'a> {
    pub verdict: &'a report::SessionVerdict,
    pub unchecked_role: report::JudgeRole,
    pub infrastructure: Option<crate::supervisor::session::InfrastructureKind>,
}

pub fn classify_interactive(
    evidence: &BatchEvidence<'_>,
    brute: Option<SessionEvidence<'_>>,
    candidate: Option<SessionEvidence<'_>>,
    cancelled: Option<BatchRole>,
) -> BatchDecision {
    use BatchRole as R;
    use IterationClass as C;
    use report::SessionVerdict as V;
    let mut prefix: Vec<_> = evidence
        .runs
        .iter()
        .filter(|r| matches!(r.role, R::Generator | R::Validator))
        .cloned()
        .collect();
    prefix.push(BatchRunEvidence {
        role: R::Candidate,
        class: RunClass::ExitedZero,
        stdout_complete: true,
    });
    let passed = report::CheckOutcome {
        kind: CheckKind::Passed,
        diagnostic: false,
    };
    let first = classify_batch(
        &BatchEvidence {
            runs: &prefix,
            check: Some(&passed),
            ..*evidence
        },
        None,
    );
    if first.class == C::Infrastructure {
        return first;
    }
    let sessions = [
        (R::Brute, brute.as_ref()),
        (R::Candidate, candidate.as_ref()),
    ];
    for (role, session) in sessions {
        if let Some(s) = session {
            if matches!(s.verdict, V::Infrastructure | V::InternalPolicyError) {
                let mut result = decision(
                    C::Infrastructure,
                    Some(role),
                    if *s.verdict == V::InternalPolicyError {
                        "internal_policy_error"
                    } else {
                        evidence
                            .runs
                            .iter()
                            .filter(|run| match role {
                                R::Brute => matches!(
                                    run.role,
                                    R::Brute | R::BruteInteractor | R::BruteChecker
                                ),
                                _ => matches!(
                                    run.role,
                                    R::Candidate | R::CandidateInteractor | R::CandidateChecker
                                ),
                            })
                            .find_map(|run| match &run.class {
                                RunClass::Infrastructure { causes } => {
                                    causes.primary().map(|cause| match cause {
                                        report::InfrastructureCause::NotStarted {
                                            reason: report::NotStartedReason::RetentionBudget,
                                        } => "retention_budget",
                                        cause => cause.wire_token(),
                                    })
                                }
                                _ => None,
                            })
                            .or_else(|| s.infrastructure.map(session_infrastructure_reason))
                            .unwrap_or("infrastructure")
                    },
                );
                result.invariant = *s.verdict == V::InternalPolicyError;
                return result;
            }
        }
    }
    if let Some(run) = evidence
        .runs
        .iter()
        .find(|run| run.class == RunClass::Cancelled)
    {
        return decision(C::Cancelled, Some(run.role), "cancelled");
    }
    if first.class == C::Cancelled {
        return first;
    }
    if let Some(role) = cancelled {
        return decision(
            C::Cancelled,
            (!evidence.runs.is_empty()).then_some(role),
            "cancelled",
        );
    }
    for (role, session) in sessions {
        if session.is_some_and(|s| *s.verdict == V::Cancelled) {
            return decision(C::Cancelled, Some(role), "cancelled");
        }
    }
    if first.class != C::Passed {
        return first;
    }
    for (role, session) in sessions {
        let Some(session) = session else {
            continue;
        };
        let judge_role = |judge| match (role, judge) {
            (R::Brute, report::JudgeRole::Interactor) => R::BruteInteractor,
            (R::Brute, _) => R::BruteChecker,
            (_, report::JudgeRole::Interactor) => R::CandidateInteractor,
            _ => R::CandidateChecker,
        };
        match session.verdict {
            V::CheckerFailed { role, reason, .. } => {
                return decision(
                    C::JudgeFailure,
                    Some(judge_role(*role)),
                    judge_reason(*reason),
                );
            }
            V::Unchecked { .. } => {
                return decision(
                    C::JudgeFailure,
                    Some(judge_role(session.unchecked_role)),
                    "checking_unverified",
                );
            }
            _ => {}
        }
    }
    let Some(brute) = brute else {
        return orphan();
    };
    if !reference_success(brute.verdict) {
        return decision(
            C::OracleFailure,
            Some(R::Brute),
            session_reason(brute.verdict, true),
        );
    }
    let Some(candidate) = candidate else {
        return orphan();
    };
    match candidate.verdict {
        V::Passed => decision(C::Passed, None, "passed"),
        V::Scored { raw, scale, .. } if *raw >= evidence.min_score.unwrap_or(*scale) => {
            decision(C::Passed, None, "passed")
        }
        verdict => decision(
            C::CandidateFailure,
            Some(R::Candidate),
            session_reason(verdict, false),
        ),
    }
}

fn session_infrastructure_reason(
    kind: crate::supervisor::session::InfrastructureKind,
) -> &'static str {
    use crate::supervisor::session::InfrastructureKind as K;
    match kind {
        K::NotStarted => "not_started",
        K::UnknownTermination => "unknown_termination",
        K::CleanupIncomplete => "cleanup_incomplete",
        K::Transport => "transport",
        K::Supervisor => "supervisor",
        K::JudgeExtraction => "judge_extraction",
    }
}

fn session_reason(verdict: &report::SessionVerdict, brute: bool) -> &'static str {
    use report::SessionVerdict as V;
    match verdict {
        V::Rejected {
            fail: report::JudgeFail::WrongAnswer,
            ..
        } => "wrong_answer",
        V::Rejected {
            fail: report::JudgeFail::PresentationError,
            ..
        } => "presentation_error",
        V::Scored { .. } => {
            if brute {
                "score_below_scale"
            } else {
                "score_below_threshold"
            }
        }
        V::WallDeadline => "wall_deadline",
        V::OutputBudget => "output_budget",
        V::MemoryLimit => "memory_limit",
        V::CpuTimeLimit => "cpu_time_limit",
        V::RuntimeError => "runtime_error",
        V::SessionLimit => "session_limit",
        V::Idle => "idle",
        _ => "invariant",
    }
}

impl<T: Clone> LiveIteration<'_, T> {
    pub fn classify_interactive(
        &self,
        evidence: &BatchEvidence<'_>,
        brute: Option<SessionEvidence<'_>>,
        candidate: Option<SessionEvidence<'_>>,
    ) -> BatchDecision {
        let mut state = self.owner.cancel.lock();
        let result = classify_interactive(evidence, brute, candidate, self.cancelled);
        if result.invariant && state.internal.is_none() {
            state.internal = Some(report::InternalFailure {
                invariant: report::Invariant::JobEvidence,
                locus: report::InternalLocus::Job,
            });
        }
        result
    }
}

/// Stress §3.2: derive a role seed from the iteration's generator seed.
pub fn derived_seed(role: &str, generator: u64) -> u64 {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"cpf-stress-seed-v1\0");
    hash.update(role.as_bytes());
    hash.update([0]);
    hash.update(generator.to_le_bytes());
    let digest = hash.finalize();
    u64::from_le_bytes(digest[..8].try_into().expect("eight bytes"))
}

#[cfg(test)]
mod memory_tests {
    use super::*;
    fn session(verdict: &report::SessionVerdict) -> SessionEvidence<'_> {
        SessionEvidence {
            verdict,
            unchecked_role: report::JudgeRole::Interactor,
            infrastructure: None,
        }
    }

    #[test]
    fn memory_batch_retirement_keeps_the_failing_role_and_reason() {
        use BatchRole as R;
        use IterationClass as C;
        for (role, expected) in [
            (R::Generator, C::GeneratorFailure),
            (R::Brute, C::OracleFailure),
            (R::Candidate, C::CandidateFailure),
        ] {
            let mut runs = vec![BatchRunEvidence {
                role: R::Brute,
                class: RunClass::ExitedZero,
                stdout_complete: true,
            }];
            if role == R::Generator {
                runs.clear();
            }
            runs.push(BatchRunEvidence {
                role,
                class: RunClass::MemoryLimit,
                stdout_complete: false,
            });
            if role == R::Brute {
                runs.remove(0);
            }
            let decision = classify_batch(
                &BatchEvidence {
                    from_input: role != R::Generator,
                    runs: &runs,
                    check: None,
                    validation: None,
                    invalid_answer: false,
                    min_score: None,
                },
                None,
            );
            assert_eq!(
                (
                    decision.class,
                    decision.role,
                    decision.reason,
                    decision.invariant
                ),
                (expected, Some(role), "memory_limit", false)
            );
        }
    }
    #[test]
    fn memory_validator_and_checker_retirement_uses_judging_rules() {
        use BatchRole as R;
        use IterationClass as C;
        for (validation, expected) in [
            (
                report::ValidationOutcome::ValidationFailed,
                "validation_failed",
            ),
            (report::ValidationOutcome::ValidatorFailed, "memory_limit"),
        ] {
            let runs = [BatchRunEvidence {
                role: R::Validator,
                class: RunClass::MemoryLimit,
                stdout_complete: true,
            }];
            let result = classify_batch(
                &BatchEvidence {
                    from_input: true,
                    runs: &runs,
                    check: None,
                    validation: Some(validation),
                    invalid_answer: false,
                    min_score: None,
                },
                None,
            );
            assert_eq!(
                (result.class, result.role, result.reason),
                (C::ValidatorFailure, Some(R::Validator), expected)
            );
        }
        let runs = [
            BatchRunEvidence {
                role: R::Candidate,
                class: RunClass::MemoryLimit,
                stdout_complete: true,
            },
            BatchRunEvidence {
                role: R::Checker,
                class: RunClass::MemoryLimit,
                stdout_complete: true,
            },
        ];
        let check = report::CheckOutcome {
            kind: CheckKind::Judged {
                outcome: Box::new(report::JudgedCheck::JudgeFailed {
                    class: report::JudgeFailClass::Crashed,
                    role: report::JudgeRole::Checker,
                    reason: report::JudgeReason::MemoryLimit,
                }),
            },
            diagnostic: true,
        };
        let result = classify_batch(
            &BatchEvidence {
                from_input: true,
                runs: &runs,
                check: Some(&check),
                validation: None,
                invalid_answer: false,
                min_score: None,
            },
            None,
        );
        assert_eq!(
            (result.class, result.role, result.reason),
            (C::JudgeFailure, Some(R::Checker), "memory_limit")
        );
    }
    #[test]
    fn memory_interactive_retirement_covers_judge_oracle_and_candidate() {
        use BatchRole as R;
        use IterationClass as C;
        use report::{JudgeFailClass, JudgeReason, JudgeRole, SessionVerdict as V};
        let evidence = BatchEvidence {
            from_input: true,
            runs: &[],
            check: None,
            validation: None,
            invalid_answer: false,
            min_score: None,
        };
        let memory = V::MemoryLimit;
        let passed = V::Passed;
        let oracle = classify_interactive(&evidence, Some(session(&memory)), None, None);
        assert_eq!(
            (oracle.class, oracle.role, oracle.reason),
            (C::OracleFailure, Some(R::Brute), "memory_limit")
        );
        let candidate = classify_interactive(
            &evidence,
            Some(session(&passed)),
            Some(session(&memory)),
            None,
        );
        assert_eq!(
            (candidate.class, candidate.role, candidate.reason),
            (C::CandidateFailure, Some(R::Candidate), "memory_limit")
        );
        for role in [JudgeRole::Interactor, JudgeRole::Checker] {
            let failed = V::CheckerFailed {
                class: JudgeFailClass::Crashed,
                role,
                reason: JudgeReason::MemoryLimit,
            };
            for (brute, candidate, expected_role) in [
                (
                    &failed,
                    None,
                    if role == JudgeRole::Interactor {
                        R::BruteInteractor
                    } else {
                        R::BruteChecker
                    },
                ),
                (
                    &passed,
                    Some(&failed),
                    if role == JudgeRole::Interactor {
                        R::CandidateInteractor
                    } else {
                        R::CandidateChecker
                    },
                ),
            ] {
                let judge = classify_interactive(
                    &evidence,
                    Some(session(brute)),
                    candidate.map(session),
                    None,
                );
                assert_eq!(
                    (judge.class, judge.role, judge.reason),
                    (C::JudgeFailure, Some(expected_role), "memory_limit")
                );
            }
        }
    }
}

#[cfg(test)]
mod cpu_tests {
    use super::*;
    fn session(verdict: &report::SessionVerdict) -> SessionEvidence<'_> {
        SessionEvidence {
            verdict,
            unchecked_role: report::JudgeRole::Interactor,
            infrastructure: None,
        }
    }

    #[test]
    fn cpu_time_batch_retirement_keeps_the_failing_role_and_reason() {
        use BatchRole as R;
        use IterationClass as C;
        for (role, expected) in [
            (R::Generator, C::GeneratorFailure),
            (R::Brute, C::OracleFailure),
            (R::Candidate, C::CandidateFailure),
        ] {
            let mut runs = vec![BatchRunEvidence {
                role: R::Brute,
                class: RunClass::ExitedZero,
                stdout_complete: true,
            }];
            if role == R::Generator {
                runs.clear();
            }
            runs.push(BatchRunEvidence {
                role,
                class: RunClass::CpuTimeLimit,
                stdout_complete: false,
            });
            if role == R::Brute {
                runs.remove(0);
            }
            let decision = classify_batch(
                &BatchEvidence {
                    from_input: role != R::Generator,
                    runs: &runs,
                    check: None,
                    validation: None,
                    invalid_answer: false,
                    min_score: None,
                },
                None,
            );
            assert_eq!(
                (
                    decision.class,
                    decision.role,
                    decision.reason,
                    decision.invariant
                ),
                (expected, Some(role), "cpu_time_limit", false)
            );
        }
    }
    #[test]
    fn cpu_time_validator_and_checker_retirement_uses_judging_rules() {
        use BatchRole as R;
        use IterationClass as C;
        for (validation, expected) in [
            (
                report::ValidationOutcome::ValidationFailed,
                "validation_failed",
            ),
            (report::ValidationOutcome::ValidatorFailed, "cpu_time_limit"),
        ] {
            let runs = [BatchRunEvidence {
                role: R::Validator,
                class: RunClass::CpuTimeLimit,
                stdout_complete: true,
            }];
            let result = classify_batch(
                &BatchEvidence {
                    from_input: true,
                    runs: &runs,
                    check: None,
                    validation: Some(validation),
                    invalid_answer: false,
                    min_score: None,
                },
                None,
            );
            assert_eq!(
                (result.class, result.role, result.reason),
                (C::ValidatorFailure, Some(R::Validator), expected)
            );
        }
        let runs = [
            BatchRunEvidence {
                role: R::Candidate,
                class: RunClass::CpuTimeLimit,
                stdout_complete: true,
            },
            BatchRunEvidence {
                role: R::Checker,
                class: RunClass::CpuTimeLimit,
                stdout_complete: true,
            },
        ];
        let check = report::CheckOutcome {
            kind: CheckKind::Judged {
                outcome: Box::new(report::JudgedCheck::JudgeFailed {
                    class: report::JudgeFailClass::Crashed,
                    role: report::JudgeRole::Checker,
                    reason: report::JudgeReason::CpuTimeLimit,
                }),
            },
            diagnostic: true,
        };
        let result = classify_batch(
            &BatchEvidence {
                from_input: true,
                runs: &runs,
                check: Some(&check),
                validation: None,
                invalid_answer: false,
                min_score: None,
            },
            None,
        );
        assert_eq!(
            (result.class, result.role, result.reason),
            (C::JudgeFailure, Some(R::Checker), "cpu_time_limit")
        );
    }
    #[test]
    fn cpu_time_interactive_retirement_covers_judge_oracle_and_candidate() {
        use BatchRole as R;
        use IterationClass as C;
        use report::{JudgeFailClass, JudgeReason, JudgeRole, SessionVerdict as V};
        let evidence = BatchEvidence {
            from_input: true,
            runs: &[],
            check: None,
            validation: None,
            invalid_answer: false,
            min_score: None,
        };
        let cpu_time = V::CpuTimeLimit;
        let passed = V::Passed;
        let oracle = classify_interactive(&evidence, Some(session(&cpu_time)), None, None);
        assert_eq!(
            (oracle.class, oracle.role, oracle.reason),
            (C::OracleFailure, Some(R::Brute), "cpu_time_limit")
        );
        let candidate = classify_interactive(
            &evidence,
            Some(session(&passed)),
            Some(session(&cpu_time)),
            None,
        );
        assert_eq!(
            (candidate.class, candidate.role, candidate.reason),
            (C::CandidateFailure, Some(R::Candidate), "cpu_time_limit")
        );
        for role in [JudgeRole::Interactor, JudgeRole::Checker] {
            let failed = V::CheckerFailed {
                class: JudgeFailClass::Crashed,
                role,
                reason: JudgeReason::CpuTimeLimit,
            };
            for (brute, candidate, expected_role) in [
                (
                    &failed,
                    None,
                    if role == JudgeRole::Interactor {
                        R::BruteInteractor
                    } else {
                        R::BruteChecker
                    },
                ),
                (
                    &passed,
                    Some(&failed),
                    if role == JudgeRole::Interactor {
                        R::CandidateInteractor
                    } else {
                        R::CandidateChecker
                    },
                ),
            ] {
                let judge = classify_interactive(
                    &evidence,
                    Some(session(brute)),
                    candidate.map(session),
                    None,
                );
                assert_eq!(
                    (judge.class, judge.role, judge.reason),
                    (C::JudgeFailure, Some(expected_role), "cpu_time_limit")
                );
            }
        }
    }
}
