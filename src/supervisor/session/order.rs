//! Producer ordering for one delivery; no wakeup metadata enters the record.
use super::{
    AuthorityResult, CheckerSkipReason, Event, Fact, InfrastructureKind, OwnLimit, Provenance,
    Role, StartFailureKind, StopCause, Teardown, ValidationResult,
};
use crate::report::JudgeProfile;
use crate::supervisor::{Cleanup, Termination};

pub(crate) fn role_closed(events: &[Event], role: Role) -> bool {
    let facts: Vec<_> = events.iter().map(|e| &e.fact).collect();
    closed(&facts, role)
}

fn closed(facts: &[&Fact], role: Role) -> bool {
    facts
        .iter()
        .any(|f| matches!(f, Fact::NotStarted { role: r, .. } if *r == role))
        || (facts
            .iter()
            .any(|f| matches!(f, Fact::CleanupResult { role: r, .. } if *r == role))
            && (role != Role::I
                || facts
                    .iter()
                    .any(|f| matches!(f, Fact::ValidationDone { role: Role::I, .. }))))
}

// A supplied PeerDecided trigger asserts that its witness is decisive under the
// producer's checking configuration. Ordering only needs the causal witness;
// the reducer separately checks the full policy assertion, including SIGPIPE
// and checking mode, which are not part of a delivery.
fn decision_witness(fact: &Fact) -> bool {
    matches!(fact,
        Fact::StopRequested { cause, .. } if !matches!(cause, StopCause::Teardown(_)))
        || matches!(fact, Fact::RootExited { provenance: Provenance::Natural, status, memory_limit, .. }
            if *memory_limit || !matches!(status, Termination::Exited { code: 0 }))
        || matches!(
            fact,
            Fact::ValidationDone {
                outcome: ValidationResult::Failed { .. }
                    | ValidationResult::Unverified
                    | ValidationResult::Ok(AuthorityResult::Failed { .. }),
                ..
            }
        )
}

fn eligible(fact: &Fact, prefix: &[&Fact]) -> bool {
    let has = |predicate: fn(&Fact) -> bool| prefix.iter().any(|f| predicate(f));
    let checker_decision = matches!(
        fact,
        Fact::Started {
            role: Role::Checker
        } | Fact::NotStarted {
            role: Role::Checker,
            ..
        } | Fact::CheckerSkipped { .. }
    );
    if checker_decision && ![Role::S, Role::I].into_iter().all(|r| closed(prefix, r)) {
        return false;
    }
    match fact {
        Fact::NotStarted { reason, .. }
            if reason.kind == StartFailureKind::CancelledBeforeStart =>
        {
            has(|f| matches!(f, Fact::CancelRequested))
        }
        Fact::RootExited { role, provenance, .. } => {
            prefix.iter().any(|f| matches!(f, Fact::Started { role: r } if r == role))
                && (matches!(provenance, Provenance::Natural)
                    || prefix.iter().any(|f| matches!(f, Fact::StopRequested { role: r, .. } if r == role)))
        }
        Fact::CleanupResult { role, .. } => prefix.iter().any(|f| matches!(f, Fact::RootExited { role: r, .. } if r == role)),
        Fact::ValidationDone { role, .. } => prefix.iter().any(|f| matches!(f, Fact::CleanupResult { role: r, .. } if r == role)),
        Fact::AuthorityComplete { result } => matches!(prefix.last(),
            Some(Fact::ValidationDone { outcome: ValidationResult::Ok(validated), .. }) if validated == result),
        Fact::CheckerSkipped { reason: CheckerSkipReason::Cancelled } => has(|f| matches!(f, Fact::CancelRequested)),
        Fact::CheckerSkipped { reason: CheckerSkipReason::NotEligible } => {
            has(|f| matches!(f, Fact::Infrastructure { .. }))
                || has(decision_witness)
                || has(|f| matches!(f, Fact::ValidationDone { role: Role::I, outcome }
                    if !matches!(outcome, ValidationResult::Ok(AuthorityResult::Passed))))
        }
        Fact::StopRequested { role, cause } => {
            prefix.iter().any(|f| matches!(f, Fact::Started { role: r } if r == role))
                && match cause {
                    StopCause::Teardown(Teardown::PeerDecided) => has(decision_witness),
                    StopCause::Teardown(Teardown::Cancel) => has(|f| matches!(f, Fact::CancelRequested)),
                    StopCause::Teardown(Teardown::Infrastructure) => has(|f| matches!(f, Fact::Infrastructure { .. })),
                    _ => true,
                }
        }
        Fact::Infrastructure { detail, .. } => match detail.kind {
            InfrastructureKind::NotStarted => has(|f| matches!(f, Fact::NotStarted { reason, .. } if reason.kind != StartFailureKind::CancelledBeforeStart)),
            InfrastructureKind::UnknownTermination => has(|f| matches!(f, Fact::RootExited { status: Termination::Unknown, .. })),
            InfrastructureKind::CleanupIncomplete => has(|f| matches!(f, Fact::CleanupResult { cleanup: Cleanup::Incomplete { .. }, .. })),
            InfrastructureKind::JudgeExtraction => prefix.iter().any(|f| {
                let Fact::ValidationDone { role, outcome: ValidationResult::NotRead } = f else { return false; };
                prefix.iter().any(|f| matches!(f, Fact::CleanupResult { role: r, cleanup: Cleanup::Confirmed } if r == role))
                    && prefix.iter().any(|f| matches!(f, Fact::RootExited { role: r, provenance: Provenance::Natural, status: Termination::Exited { .. }, memory_limit: false, cpu_limit: None } if r == role))
            }),
            InfrastructureKind::Transport | InfrastructureKind::Supervisor => true,
        },
        _ => true,
    }
}

/// Order facts delivered by one wakeup after `recorded` (design §6.1).
/// Repeatedly selects the smallest eligible kind, stop subcause, then role.
/// Later stops for a role, and timers for an already exited role, are omitted;
/// dialogue-output and teardown triggers can still follow a natural exit.
///
/// Callers supply all resulting facts, including validation, authority and
/// infrastructure. This pure function neither invents facts nor assigns
/// positions or merges infrastructure counts. Those remain recorder duties;
/// returned `Stopped` references must be filled with the recorded stop position.
/// `checker_profile` distinguishes rule-5.1 simple exits from extraction
/// failures; I always uses testlib. Other policy validity is checked by the
/// reducer. Missing causal prerequisites return an error without changing
/// `recorded` or recording a partial delivery. Duplicate cancellation and
/// infrastructure are left for the recorder to coalesce. Input deliveries are
/// bounded by the session contract.
pub fn order_wakeup(
    recorded: &[Event],
    delivered: Vec<Fact>,
    checker_profile: JudgeProfile,
) -> Result<Vec<Fact>, &'static str> {
    order_wakeup_with_diagnostics(recorded, delivered, checker_profile, &mut |_| {})
}

pub(super) fn order_wakeup_with_diagnostics(
    recorded: &[Event],
    mut delivered: Vec<Fact>,
    checker_profile: JudgeProfile,
    diagnostic: &mut dyn FnMut(super::TransportDiagnostic),
) -> Result<Vec<Fact>, &'static str> {
    // Rule 5.4 permits evidence anywhere in this delivery, including after
    // validation in the topological order, but never in a future wakeup.
    let infrastructure_present = recorded
        .iter()
        .map(|e| &e.fact)
        .chain(delivered.iter())
        .any(|f| matches!(f, Fact::Infrastructure { .. }));
    let mut ordered = Vec::with_capacity(delivered.len());
    while !delivered.is_empty() {
        let prefix: Vec<_> = recorded
            .iter()
            .map(|e| &e.fact)
            .chain(ordered.iter())
            .collect();
        let index = delivered
            .iter()
            .enumerate()
            .filter(|(_, f)| eligible(f, &prefix))
            .min_by_key(|(_, f)| f.order_key())
            .map(|(index, _)| index)
            .ok_or("missing fact prerequisite")?;
        let fact = delivered.remove(index);
        match &fact {
            Fact::ValidationDone {
                role: role @ (Role::I | Role::Checker),
                outcome: ValidationResult::NotRead,
            } if !infrastructure_present
                && prefix.iter().any(|f| {
                    matches!(f,
                    Fact::CleanupResult { role: r, cleanup: Cleanup::Confirmed } if r == role)
                })
                && prefix.iter().any(|f| {
                    matches!(f,
                    Fact::RootExited { role: r, provenance: Provenance::Natural,
                        status: Termination::Exited { code }, memory_limit: false, cpu_limit: None }
                    if r == role && (*role == Role::I
                        || checker_profile == JudgeProfile::Testlib
                        || matches!(*code, 0 | 1)))
                }) =>
            {
                return Err("infrastructure_required");
            }
            Fact::StopRequested { role, cause }
                if prefix
                    .iter()
                    .any(|f| matches!(f, Fact::StopRequested { role: r, .. } if r == role))
                    || (!matches!(cause, StopCause::Teardown(_))
                        && prefix.iter().any(|f| matches!(f, Fact::CancelRequested))
                        && !prefix.iter().any(|f| matches!(f, Fact::RootExited { role: r, .. } if r == role))
                        && delivered.iter().any(|f| matches!(f, Fact::StopRequested { role: r, cause: StopCause::Teardown(Teardown::Cancel) } if r == role)))
                    || (prefix
                        .iter()
                        .any(|f| matches!(f, Fact::RootExited { role: r, .. } if r == role))
                        && !matches!(
                            cause,
                            StopCause::OwnLimit(OwnLimit::DialogueOutput) | StopCause::Teardown(_)
                        )) =>
            {
                diagnostic(super::TransportDiagnostic {
                    role: *role,
                    cause: *cause,
                });
                continue;
            }
            _ => {}
        }
        ordered.push(fact);
    }
    Ok(ordered)
}
