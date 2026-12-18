//! Per-case policy for a shared solution. S's record is participation evidence,
//! not a fictitious fresh execution; accepted cases need no S exit or cleanup.
use super::{interactive, *};
use crate::supervisor::session::{
    AuthorityResult, Event, Fact, Role, ValidationResult,
    persistent::{CaseDisposition, CaseState},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersistentCaseResult {
    pub verdict: SessionVerdict,
    pub score: Option<Score>,
    /// Boundary diagnostics are separate from the interactor's APPES message.
    pub message: Option<String>,
}

impl PersistentCaseResult {
    pub fn accepted(&self) -> bool {
        matches!(self.verdict, SessionVerdict::Passed)
            || matches!(self.verdict, SessionVerdict::Scored { raw, scale, .. } if raw == scale)
    }
}

/// Called again after next-case admission or session finalization: boundary
/// extraction, S teardown and cancellation can revise the active case only.
/// The lifecycle supplies global precedence and protects already final cases.
pub fn persistent_case_result(
    record: &[Event],
    state: &CaseState,
    solution_error: Option<&str>,
    scoring: Scoring,
) -> PersistentCaseResult {
    let result = |verdict, message| {
        let raw = match verdict {
            SessionVerdict::Scored { raw, .. } => Some(raw),
            _ => None,
        };
        let projected = if matches!(verdict, SessionVerdict::Passed) {
            TestVerdict::Passed
        } else if raw.is_some() {
            TestVerdict::Scored
        } else if matches!(
            verdict,
            SessionVerdict::Rejected { .. }
                | SessionVerdict::WallDeadline
                | SessionVerdict::OutputBudget
                | SessionVerdict::MemoryLimit
                | SessionVerdict::CpuTimeLimit
                | SessionVerdict::RuntimeError
                | SessionVerdict::SessionLimit
                | SessionVerdict::Idle
        ) {
            TestVerdict::WrongAnswer
        } else {
            TestVerdict::Unchecked
        };
        PersistentCaseResult {
            verdict,
            score: test_score(scoring, &projected, raw).ok().flatten(),
            message,
        }
    };
    if state.disposition == Some(CaseDisposition::Infrastructure)
        || record
            .iter()
            .any(|e| matches!(e.fact, Fact::Infrastructure { .. }))
    {
        return result(SessionVerdict::Infrastructure, None);
    }
    if state.disposition == Some(CaseDisposition::Cancelled) {
        return result(SessionVerdict::Cancelled, None);
    }
    let authority = interactive::InteractiveAuthority {
        checking: InteractiveChecking::Interactor,
        checker_profile: JudgeProfile::Testlib,
        // A persistent S never loses its stdin reader at an ordinary boundary.
        early_reader_close: false,
    };
    if let Err(rule) = interactive::validate_record(record, authority, scoring, true) {
        return result(SessionVerdict::InternalPolicyError, Some(rule.into()));
    }
    if state.unconsumed != 0 {
        return result(
            SessionVerdict::Rejected {
                fail: JudgeFail::WrongAnswer,
                role: JudgeRole::Interactor,
            },
            Some(format!(
                "solution wrote {} bytes after the case ended",
                state.unconsumed
            )),
        );
    }
    // Ik retains its own non-accepted verdict even if S also failed. Reuse
    // interactive_v7's exit/APPES rules and attributed decision positions.
    let judge = record.iter().filter(|e| {
        matches!(
            e.fact,
            Fact::StopRequested { role: Role::I, .. }
                | Fact::RootExited { role: Role::I, .. }
                | Fact::ValidationDone { role: Role::I, .. }
        )
    });
    if let Some((_, verdict)) = judge
        .filter_map(|e| interactive::decisive(e, record, authority).map(|v| (e, v)))
        .min_by_key(|(e, _)| e.decision_pos)
    {
        return result(verdict, None);
    }
    let solution = record.iter().filter(|e| {
        matches!(
            e.fact,
            Fact::StopRequested { role: Role::S, .. } | Fact::RootExited { role: Role::S, .. }
        )
    });
    if let Some((_, verdict)) = solution
        .filter_map(|e| interactive::decisive(e, record, authority).map(|v| (e, v)))
        .min_by_key(|(e, _)| e.decision_pos)
    {
        return result(verdict, None);
    }
    if let Some(error) = solution_error {
        return result(SessionVerdict::RuntimeError, Some(error.into()));
    }
    let accepted = record.iter().find_map(|e| match &e.fact {
        Fact::ValidationDone {
            role: Role::I,
            outcome: ValidationResult::Ok(value),
        } => Some(value),
        _ => None,
    });
    match accepted {
        Some(AuthorityResult::Passed) => result(SessionVerdict::Passed, None),
        Some(AuthorityResult::Scored { raw, scale }) => result(
            SessionVerdict::Scored {
                raw: *raw,
                scale: *scale,
                role: JudgeRole::Interactor,
            },
            None,
        ),
        _ => result(
            SessionVerdict::InternalPolicyError,
            Some("authority_required".into()),
        ),
    }
}

/// Project only the S evidence attributed to this case. The shared execution's
/// final class belongs to the whole process and must not overwrite earlier AC.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
pub(crate) fn persistent_test_outcome(
    shared_class: Option<&RunClass>,
    test: &str,
    result: &PersistentCaseResult,
    record: &[Event],
    interactor: &ExecutionResult,
    scoring: Scoring,
) -> InteractiveOutcome {
    use crate::supervisor::{
        Termination,
        session::{OwnLimit, Provenance, StopCause},
    };
    let status = record.iter().find_map(|e| match e.fact {
        Fact::RootExited {
            role: Role::S,
            status,
            provenance: Provenance::Natural,
            ..
        } => Some(status),
        _ => None,
    });
    let output_class = || {
        shared_class
            .filter(|class| matches!(class, RunClass::OutputBudget { .. }))
            .cloned()
            .unwrap_or(RunClass::OutputBudget {
                streams: BudgetStreams {
                    stdout: true,
                    stderr: false,
                    output_file: false,
                },
            })
    };
    let own_limit = record.iter().find_map(|e| match e.fact {
        Fact::StopRequested {
            role: Role::S,
            cause: StopCause::OwnLimit(limit),
        } => Some(limit),
        _ => None,
    });
    // Natural resource evidence remains informative when I's rejection wins.
    let natural_resource = record.iter().find_map(|e| match e.fact {
        Fact::RootExited {
            role: Role::S,
            provenance: Provenance::Natural,
            memory_limit: true,
            ..
        } => Some(RunClass::MemoryLimit),
        Fact::RootExited {
            role: Role::S,
            provenance: Provenance::Natural,
            cpu_limit: Some(_),
            ..
        } => Some(RunClass::CpuTimeLimit),
        _ => None,
    });
    let class = match own_limit {
        Some(OwnLimit::Wall) => RunClass::WallDeadline,
        Some(OwnLimit::Memory) => RunClass::MemoryLimit,
        Some(OwnLimit::DialogueOutput) => output_class(),
        None => match result.verdict {
            SessionVerdict::WallDeadline => RunClass::WallDeadline,
            SessionVerdict::OutputBudget => output_class(),
            SessionVerdict::MemoryLimit => RunClass::MemoryLimit,
            SessionVerdict::CpuTimeLimit => RunClass::CpuTimeLimit,
            _ => natural_resource.unwrap_or_else(|| match status {
                Some(Termination::Signalled {
                    signal,
                    core_dumped,
                }) => RunClass::Signal {
                    signal,
                    core_dumped,
                },
                Some(Termination::Exited { code }) if code != 0 => RunClass::NonzeroExit { code },
                _ => RunClass::ExitedZero,
            }),
        },
    };
    let solution = ExecutionResult {
        coverage: Coverage::Started,
        class: Some(class),
        invariant: None,
    };
    let mut outcome = project_interactive_outcome(&InteractiveProjectionInput {
        test,
        solution: &solution,
        interactor,
        checker: None,
        solution_status: status,
        reduced: &result.verdict,
        scoring,
    });
    // Persistent cancellation/infra belongs to the active case even when
    // I ownership transferred before a closed root record was available.
    match result.verdict {
        SessionVerdict::Cancelled => {
            outcome.verdict = TestVerdict::Cancelled;
            outcome.score = None;
            outcome.internal = None;
        }
        SessionVerdict::Infrastructure => {
            outcome.verdict = TestVerdict::Infrastructure;
            outcome.score = None;
            outcome.internal = None;
        }
        _ => {}
    }
    // A closed S stdin is meaningful failure evidence even when no natural
    // failure status exists (including an early, nominally zero S exit).
    if matches!(result.verdict, SessionVerdict::RuntimeError)
        && status.is_none_or(|status| matches!(status, Termination::Exited { code: 0 }))
        && result.message.is_some()
    {
        outcome.verdict = TestVerdict::NonzeroExit;
        outcome.internal = None;
    }
    outcome
}

/// Decision references use the same attributed facts as persistent policy;
/// boundary counts have no fresh-pair decisive event and name their rule.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
pub(crate) fn persistent_case_decision(
    result: &PersistentCaseResult,
    record: &[Event],
) -> SessionDecision {
    if matches!(result.verdict, SessionVerdict::InternalPolicyError) {
        return SessionDecision::Invariant {
            rule: result
                .message
                .clone()
                .unwrap_or_else(|| "persistent_policy".into()),
        };
    }
    if result
        .message
        .as_ref()
        .is_some_and(|m| m.starts_with("solution wrote "))
    {
        return SessionDecision::Invariant {
            rule: "persistent_boundary".into(),
        };
    }
    if matches!(result.verdict, SessionVerdict::Infrastructure) {
        return record
            .iter()
            .find_map(|e| {
                matches!(e.fact, Fact::Infrastructure { .. }).then_some(
                    SessionDecision::Infrastructure {
                        fact: e.obs_seq as u32,
                    },
                )
            })
            .unwrap_or(SessionDecision::Invariant {
                rule: "persistent_infrastructure".into(),
            });
    }
    if matches!(result.verdict, SessionVerdict::Cancelled) {
        return record
            .iter()
            .find_map(|e| {
                matches!(e.fact, Fact::CancelRequested).then_some(SessionDecision::Cancelled {
                    fact: e.obs_seq as u32,
                })
            })
            .unwrap_or(SessionDecision::Invariant {
                rule: "persistent_cancelled".into(),
            });
    }
    let authority = interactive::InteractiveAuthority {
        checking: InteractiveChecking::Interactor,
        checker_profile: JudgeProfile::Testlib,
        early_reader_close: false,
    };
    if let Some(event) = record
        .iter()
        .filter(|e| interactive::decisive(e, record, authority).as_ref() == Some(&result.verdict))
        .min_by_key(|e| e.decision_pos)
    {
        return SessionDecision::Decisive {
            fact: event.obs_seq as u32,
        };
    }
    if matches!(result.verdict, SessionVerdict::RuntimeError) && result.message.is_some() {
        return SessionDecision::Invariant {
            rule: "persistent_solution".into(),
        };
    }
    record
        .iter()
        .find_map(|e| {
            matches!(e.fact, Fact::AuthorityComplete { .. }).then_some(SessionDecision::Authority {
                fact: e.obs_seq as u32,
            })
        })
        .unwrap_or(SessionDecision::Invariant {
            rule: "persistent_solution".into(),
        })
}

#[cfg(test)]
mod tests;
