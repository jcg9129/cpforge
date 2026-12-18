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

#[cfg(test)]
mod tests;
