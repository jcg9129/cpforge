//! Pure interactive-v7 policy (checkers design §§6.1–6.5).
//!
//! No process status is inferred from a run class. All decisions refer to facts
//! in the closed record, and all positions used for arbitration are attributed
//! positions, not the order in which reports happened to be read.
use super::{
    InteractiveChecking, JudgeFailClass, JudgeProfile, JudgeReason, JudgeRole, Score, Scoring,
    SessionDecision, SessionUnchecked, SessionVerdict,
};
use crate::supervisor::session::Role;
use crate::supervisor::{
    Cleanup, Termination,
    session::{
        AuthorityResult, CheckerSkipReason, Event, Fact, OwnLimit, Provenance, StartFailureKind,
        StopCause, Teardown, ValidationResult,
    },
};

/// Configuration that cannot be recovered from execution facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InteractiveAuthority {
    pub checking: InteractiveChecking,
    pub checker_profile: JudgeProfile,
    pub early_reader_close: bool,
}

/// Borrowed closed-record view. Session facts do not encode wakeup boundaries;
/// exclusive end indices supply that causal information without changing the
/// fact wire format or the execution producer. Empty wakeups are omitted.
#[derive(Clone, Copy, Debug)]
pub struct ClosedSessionRecord<'a> {
    pub events: &'a [Event],
    pub wakeup_ends: &'a [usize],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionReduction {
    pub verdict: SessionVerdict,
    pub decided_by: SessionDecision,
    pub sigpipe_normalised: bool,
}

fn judge_role(role: Role) -> JudgeRole {
    match role {
        Role::I => JudgeRole::Interactor,
        Role::Checker => JudgeRole::Checker,
        Role::S => unreachable!("solution is not a judge"),
    }
}

fn crash(status: Termination, profile: JudgeProfile) -> bool {
    match status {
        Termination::Exited { code } => profile == JudgeProfile::Simple && !matches!(code, 0 | 1),
        Termination::Signalled { .. } | Termination::Unknown => true,
    }
}

fn profile(role: Role, authority: InteractiveAuthority) -> JudgeProfile {
    match role {
        Role::S | Role::I => JudgeProfile::Testlib,
        Role::Checker => authority.checker_profile,
    }
}

fn validation(events: &[Event], role: Role) -> Option<&ValidationResult> {
    events.iter().find_map(|e| match &e.fact {
        Fact::ValidationDone { role: r, outcome } if *r == role => Some(outcome),
        _ => None,
    })
}

/// §6.5: the recognised signal number is a property of the recorded Unix
/// status, so replay also works on Windows without a libc dependency.
fn normalised(events: &[Event], authority: InteractiveAuthority) -> bool {
    if !authority.early_reader_close
        || !matches!(
            validation(events, Role::I),
            Some(ValidationResult::Ok(
                AuthorityResult::Passed | AuthorityResult::Scored { .. }
            ))
        )
    {
        return false;
    }
    let interactor = events
        .iter()
        .find(|e| matches!(e.fact, Fact::RootExited { role: Role::I, .. }));
    let solution = events
        .iter()
        .find(|e| matches!(e.fact, Fact::RootExited { role: Role::S, .. }));
    matches!((interactor, solution), (Some(i), Some(s)) if i.obs_seq < s.obs_seq
    && matches!(s.fact, Fact::RootExited {
        status: Termination::Signalled { signal: 13, .. }, ..
    }))
}

fn failed(role: Role, class: JudgeFailClass, reason: JudgeReason) -> SessionVerdict {
    SessionVerdict::CheckerFailed {
        class,
        role: judge_role(role),
        reason,
    }
}

/// §6.2 decisive table, in table order. Teardown, NotRead, other Ok results,
/// cancelled starts and CheckerSkipped are explicitly non-decisive.
fn decisive(
    event: &Event,
    events: &[Event],
    authority: InteractiveAuthority,
) -> Option<SessionVerdict> {
    use SessionVerdict as V;
    match &event.fact {
        // Rows 1–3: S's own wall/output limit and peer allowance.
        Fact::StopRequested {
            role: Role::S,
            cause: StopCause::OwnLimit(OwnLimit::Wall) | StopCause::PeerAllowanceExpired,
        } => Some(V::WallDeadline),
        Fact::StopRequested {
            role: Role::S,
            cause: StopCause::OwnLimit(OwnLimit::DialogueOutput),
        } => Some(V::OutputBudget),
        // Row 4: S's natural crash, except §6.5 normalisation.
        Fact::RootExited {
            role: Role::S,
            status,
            provenance: Provenance::Natural,
        } => match status {
            Termination::Exited { code: 0 } | Termination::Unknown => None,
            Termination::Signalled { signal: 13, .. } if normalised(events, authority) => None,
            Termination::Exited { .. } | Termination::Signalled { .. } => Some(V::RuntimeError),
        },
        // Row 5: a judge's own limit or peer allowance.
        Fact::StopRequested {
            role: role @ (Role::I | Role::Checker),
            cause,
        } => match cause {
            StopCause::OwnLimit(OwnLimit::Wall) => Some(failed(
                *role,
                JudgeFailClass::Crashed,
                JudgeReason::WallDeadline,
            )),
            StopCause::OwnLimit(OwnLimit::DialogueOutput) => Some(failed(
                *role,
                JudgeFailClass::Crashed,
                JudgeReason::DialogueOutput,
            )),
            StopCause::PeerAllowanceExpired => Some(failed(
                *role,
                JudgeFailClass::Crashed,
                JudgeReason::PeerAllowanceExpired,
            )),
            StopCause::SessionLimit => Some(V::SessionLimit),
            StopCause::Idle => Some(V::Idle),
            StopCause::Teardown(_) => None,
        },
        // Row 6: natural judge crash (rule 5.1; testlib nonzero is read).
        Fact::RootExited {
            role: role @ (Role::I | Role::Checker),
            status,
            provenance: Provenance::Natural,
        } if crash(*status, profile(*role, authority)) => Some(failed(
            *role,
            JudgeFailClass::Crashed,
            match status {
                Termination::Signalled { .. } => JudgeReason::Signal,
                _ => JudgeReason::ExitCode,
            },
        )),
        // Rows 7–8: session-wide deadline and idle triggers.
        Fact::StopRequested {
            cause: StopCause::SessionLimit,
            ..
        } => Some(V::SessionLimit),
        Fact::StopRequested {
            cause: StopCause::Idle,
            ..
        } => Some(V::Idle),
        // Rows 9–11: validated failures, uncertainty, I's rejection.
        Fact::ValidationDone {
            role: role @ (Role::I | Role::Checker),
            outcome: ValidationResult::Failed { class, reason },
        } => Some(failed(*role, *class, *reason)),
        Fact::ValidationDone {
            outcome: ValidationResult::Unverified,
            ..
        } => Some(V::Unchecked {
            reason: SessionUnchecked::CheckingUnverified,
        }),
        Fact::ValidationDone {
            role: Role::I,
            outcome: ValidationResult::Ok(AuthorityResult::Failed { kind }),
        } => Some(V::Rejected {
            fail: *kind,
            role: JudgeRole::Interactor,
        }),
        Fact::Started { .. }
        | Fact::NotStarted { .. }
        | Fact::CheckerSkipped { .. }
        | Fact::StopRequested {
            cause: StopCause::Teardown(_),
            ..
        }
        | Fact::RootExited { .. }
        | Fact::CleanupResult { .. }
        | Fact::ValidationDone { .. }
        | Fact::AuthorityComplete { .. }
        | Fact::CancelRequested
        | Fact::Infrastructure { .. } => None,
    }
}

fn authority_result(result: &AuthorityResult, authority: InteractiveAuthority) -> SessionVerdict {
    let role = match authority.checking {
        InteractiveChecking::Interactor => JudgeRole::Interactor,
        InteractiveChecking::Checker | InteractiveChecking::InteractorChecker => JudgeRole::Checker,
    };
    match result {
        AuthorityResult::Passed => SessionVerdict::Passed,
        AuthorityResult::Failed { kind } => SessionVerdict::Rejected { fail: *kind, role },
        AuthorityResult::Scored { raw, scale } => SessionVerdict::Scored {
            raw: *raw,
            scale: *scale,
            role,
        },
    }
}

fn valid_score(
    result: &AuthorityResult,
    role: Role,
    authority: InteractiveAuthority,
    scoring: Scoring,
) -> bool {
    match result {
        AuthorityResult::Passed | AuthorityResult::Failed { .. } => true,
        AuthorityResult::Scored { raw, scale } => {
            matches!(scoring, Scoring::Points { scale: configured, .. } if configured == *scale)
                && *raw <= *scale
                && valid_scale(*scale)
                && raw.to_string().len() <= 20
                && (role != Role::I || authority.checking == InteractiveChecking::Interactor)
                && profile(role, authority) != JudgeProfile::Simple
        }
    }
}

fn valid_scale(scale: Score) -> bool {
    // §4: an integral scale in 1..=10^9, using fixed-point nanounits.
    (Score::UNIT..=1_000_000_000 * Score::UNIT).contains(&scale.nanounits())
        && scale.nanounits() % Score::UNIT == 0
}

fn invariant(rule: &'static str) -> SessionReduction {
    SessionReduction {
        verdict: SessionVerdict::InternalPolicyError,
        decided_by: SessionDecision::Invariant { rule: rule.into() },
        sigpipe_normalised: false,
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct RoleFacts<'a> {
    start: Option<&'a Event>,
    stop: Option<&'a Event>,
    exit: Option<&'a Event>,
    cleanup: Option<&'a Event>,
    validation: Option<&'a Event>,
}

fn once<'a>(
    slot: &mut Option<&'a Event>,
    event: &'a Event,
    rule: &'static str,
) -> Result<(), &'static str> {
    if slot.replace(event).is_some() {
        Err(rule)
    } else {
        Ok(())
    }
}

fn fact_key(fact: &Fact) -> (u8, Option<StopCause>, Option<Role>) {
    match fact {
        Fact::NotStarted { role, .. } => (0, None, Some(*role)),
        Fact::RootExited { role, .. } => (1, None, Some(*role)),
        Fact::CleanupResult { role, .. } => (2, None, Some(*role)),
        Fact::ValidationDone { role, .. } => (3, None, Some(*role)),
        Fact::AuthorityComplete { .. } => (4, None, None),
        Fact::CheckerSkipped { .. } => (5, None, None),
        Fact::Started { role } => (6, None, Some(*role)),
        Fact::StopRequested { role, cause } => (7, Some(*cause), Some(*role)),
        Fact::CancelRequested => (8, None, None),
        Fact::Infrastructure { .. } => (9, None, None),
    }
}

fn visible_condition(fact: &Fact) -> Option<crate::supervisor::session::InfrastructureKind> {
    use crate::supervisor::session::InfrastructureKind as K;
    match fact {
        Fact::NotStarted { reason, .. }
            if reason.kind != StartFailureKind::CancelledBeforeStart =>
        {
            Some(K::NotStarted)
        }
        Fact::RootExited {
            status: Termination::Unknown,
            ..
        } => Some(K::UnknownTermination),
        Fact::CleanupResult {
            cleanup: Cleanup::Incomplete { .. },
            ..
        } => Some(K::CleanupIncomplete),
        _ => None,
    }
}

fn extraction_condition(events: &[Event], event: &Event, authority: InteractiveAuthority) -> bool {
    let Fact::ValidationDone {
        role,
        outcome: ValidationResult::NotRead,
    } = event.fact
    else {
        return false;
    };
    events.iter().any(|e| matches!(e.fact, Fact::CleanupResult { role: r, cleanup: Cleanup::Confirmed } if r == role))
        && events.iter().any(|e| matches!(e.fact, Fact::RootExited { role: r, status, provenance: Provenance::Natural } if r == role && !crash(status, profile(role, authority))))
}

/// §6.1 same-wakeup order: choose the smallest currently eligible fact,
/// re-evaluating causal prerequisites after each observation.
fn eligible(fact: &Fact, prefix: &[Event], authority: InteractiveAuthority) -> bool {
    let checker_ready = || {
        [Role::S, Role::I].into_iter().all(|role| {
            prefix
                .iter()
                .any(|e| matches!(e.fact, Fact::CleanupResult { role: r, .. } if r == role))
        }) && validation(prefix, Role::I).is_some()
    };
    match fact {
        Fact::Started {
            role: Role::Checker,
        }
        | Fact::NotStarted {
            role: Role::Checker,
            ..
        }
        | Fact::CheckerSkipped { .. }
            if !checker_ready() =>
        {
            false
        }
        Fact::NotStarted { reason, .. }
            if reason.kind == StartFailureKind::CancelledBeforeStart =>
        {
            prefix
                .iter()
                .any(|e| matches!(e.fact, Fact::CancelRequested))
        }
        Fact::RootExited {
            role, provenance, ..
        } => {
            prefix
                .iter()
                .any(|e| matches!(e.fact, Fact::Started { role: r } if r == *role))
                && (matches!(provenance, Provenance::Natural)
                    || prefix.iter().any(
                        |e| matches!(e.fact, Fact::StopRequested { role: r, .. } if r == *role),
                    ))
        }
        Fact::CleanupResult { role, .. } => prefix
            .iter()
            .any(|e| matches!(e.fact, Fact::RootExited { role: r, .. } if r == *role)),
        Fact::ValidationDone { role, .. } => prefix
            .iter()
            .any(|e| matches!(e.fact, Fact::CleanupResult { role: r, .. } if r == *role)),
        Fact::AuthorityComplete { .. } => matches!(
            prefix.last().map(|e| &e.fact),
            Some(Fact::ValidationDone { .. })
        ),
        Fact::StopRequested { role, cause } => {
            prefix
                .iter()
                .any(|e| matches!(e.fact, Fact::Started { role: r } if r == *role))
                && match cause {
                    StopCause::Teardown(Teardown::PeerDecided) => prefix
                        .iter()
                        .any(|e| decisive(e, prefix, authority).is_some()),
                    StopCause::Teardown(Teardown::Cancel) => prefix
                        .iter()
                        .any(|e| matches!(e.fact, Fact::CancelRequested)),
                    StopCause::Teardown(Teardown::Infrastructure) => prefix
                        .iter()
                        .any(|e| matches!(e.fact, Fact::Infrastructure { .. })),
                    _ => true,
                }
        }
        Fact::Infrastructure { detail, .. } => match detail.kind {
            crate::supervisor::session::InfrastructureKind::NotStarted
            | crate::supervisor::session::InfrastructureKind::UnknownTermination
            | crate::supervisor::session::InfrastructureKind::CleanupIncomplete => prefix
                .iter()
                .any(|e| visible_condition(&e.fact) == Some(detail.kind)),
            crate::supervisor::session::InfrastructureKind::JudgeExtraction => prefix
                .iter()
                .any(|e| extraction_condition(prefix, e, authority)),
            crate::supervisor::session::InfrastructureKind::Transport
            | crate::supervisor::session::InfrastructureKind::Supervisor => true,
        },
        _ => true,
    }
}

fn validate_wakeups(
    record: ClosedSessionRecord<'_>,
    authority: InteractiveAuthority,
) -> Result<(), &'static str> {
    let mut start = 0;
    for &end in record.wakeup_ends {
        if end <= start || end > record.events.len() {
            return Err("wakeup_boundaries");
        }
        for (offset, event) in record.events[start..end].iter().enumerate() {
            let index = start + offset;
            let prefix = &record.events[..index];
            if !eligible(&event.fact, prefix, authority) {
                return Err("causal_order");
            }
            if record.events[index + 1..end].iter().any(|later| {
                eligible(&later.fact, prefix, authority)
                    && fact_key(&later.fact) < fact_key(&event.fact)
            }) {
                return Err("wakeup_order");
            }
        }
        start = end;
    }
    if start != record.events.len() {
        return Err("wakeup_boundaries");
    }
    Ok(())
}

// Step 0: §6.1 items 1–8, §6.2 domain invariants. The rule tokens are
// stable report tokens identifying the violated normative requirement.
fn validate(
    record: ClosedSessionRecord<'_>,
    authority: InteractiveAuthority,
    scoring: Scoring,
) -> Result<(), &'static str> {
    let events = record.events;
    if events.len() > 17 {
        return Err("record_bound");
    }
    if let Scoring::Points { scale, .. } = scoring {
        if !valid_scale(scale) {
            return Err("scoring_scale");
        }
    }
    validate_wakeups(record, authority)?;
    let mut roles = [RoleFacts::default(); 3];
    let mut cancel = None;
    let mut infrastructure = None;
    let mut completed = None;
    let mut previous = None;
    for (index, event) in events.iter().enumerate() {
        if previous.is_some_and(|seq| seq >= event.obs_seq) || event.obs_seq > u64::from(u32::MAX) {
            return Err("observation_order");
        }
        previous = Some(event.obs_seq);
        // Item 8: visible infrastructure is emitted in its condition's wakeup,
        // or coalesced into the already recorded fact, never deferred.
        if visible_condition(&event.fact).is_some() && !extraction_supported(record, index) {
            return Err("infrastructure_required");
        }
        // §6.1 attribution exceptions are checked against their prerequisites below.
        if !matches!(
            event.fact,
            Fact::ValidationDone { .. } | Fact::AuthorityComplete { .. }
        ) && event.decision_pos != event.obs_seq
        {
            return Err("decision_position");
        }
        match &event.fact {
            // Item 1: exactly one start decision per planned role.
            Fact::Started { role } | Fact::NotStarted { role, .. } => {
                once(&mut roles[*role as usize].start, event, "start_once")?;
                if *role == Role::Checker {
                    checker_decision(&events[..index], &event.fact, authority)?;
                }
                if let Fact::NotStarted { reason, .. } = &event.fact {
                    if reason.kind == StartFailureKind::CancelledBeforeStart {
                        if cancel.is_none() {
                            return Err("cancel_before_start");
                        }
                    } else if !events
                        .iter()
                        .any(|e| matches!(e.fact, Fact::Infrastructure { .. }))
                    {
                        return Err("infrastructure_required");
                    }
                }
            }
            Fact::CheckerSkipped { .. } => {
                once(
                    &mut roles[Role::Checker as usize].start,
                    event,
                    "start_once",
                )?;
                checker_decision(&events[..index], &event.fact, authority)?;
            }
            // Items 2–3: one first trigger; teardown must follow its cause.
            Fact::StopRequested { role, cause } => {
                let facts = &mut roles[*role as usize];
                if !matches!(facts.start.map(|e| &e.fact), Some(Fact::Started { .. })) {
                    return Err("stop_after_start");
                }
                once(&mut facts.stop, event, "stop_once")?;
                let justified = match cause {
                    StopCause::Teardown(Teardown::PeerDecided) => events[..index]
                        .iter()
                        .any(|e| decisive(e, events, authority).is_some()),
                    StopCause::Teardown(Teardown::Cancel) => cancel.is_some(),
                    StopCause::Teardown(Teardown::Infrastructure) => infrastructure.is_some(),
                    _ => true,
                };
                if !justified {
                    return Err("teardown_cause");
                }
            }
            Fact::CancelRequested => once(&mut cancel, event, "cancel_once")?,
            // Item 4 and Stopped(n)'s role-specific reference.
            Fact::RootExited {
                role,
                provenance,
                status,
            } => {
                let facts = &mut roles[*role as usize];
                if !matches!(facts.start.map(|e| &e.fact), Some(Fact::Started { .. })) {
                    return Err("exit_after_start");
                }
                once(&mut facts.exit, event, "exit_once")?;
                if let Provenance::Stopped(seq) = provenance {
                    if facts.stop.map(|e| e.obs_seq) != Some(*seq) {
                        return Err("stopped_reference");
                    }
                }
                if *status == Termination::Unknown
                    && !events
                        .iter()
                        .any(|e| matches!(e.fact, Fact::Infrastructure { .. }))
                {
                    return Err("infrastructure_required");
                }
            }
            Fact::CleanupResult { role, cleanup } => {
                // E §4.4 Released belongs only to the clipboard helper.
                if *cleanup == Cleanup::Released {
                    return Err("session_cleanup");
                }
                let facts = &mut roles[*role as usize];
                if facts.exit.is_none() {
                    return Err("cleanup_after_exit");
                }
                once(&mut facts.cleanup, event, "cleanup_once")?;
                if matches!(cleanup, Cleanup::Incomplete { .. })
                    && !events
                        .iter()
                        .any(|e| matches!(e.fact, Fact::Infrastructure { .. }))
                {
                    return Err("infrastructure_required");
                }
            }
            // Item 5, first applicable rule 5.1–5.4, in that order.
            Fact::ValidationDone { role, outcome } => {
                if *role == Role::S {
                    return Err("judge_role");
                }
                let facts = &mut roles[*role as usize];
                once(&mut facts.validation, event, "validation_once")?;
                let Some(Event {
                    fact:
                        Fact::RootExited {
                            status, provenance, ..
                        },
                    obs_seq,
                    ..
                }) = facts.exit
                else {
                    return Err("validation_after_cleanup");
                };
                let Some(Event {
                    fact: Fact::CleanupResult { cleanup, .. },
                    ..
                }) = facts.cleanup
                else {
                    return Err("validation_after_cleanup");
                };
                if event.decision_pos != *obs_seq {
                    return Err("validation_position");
                }
                let valid = if matches!(provenance, Provenance::Stopped(_))
                    || crash(*status, profile(*role, authority))
                {
                    // Rule 5.1, before cleanup uncertainty.
                    matches!(outcome, ValidationResult::NotRead)
                } else {
                    match cleanup {
                        Cleanup::Released => false,
                        // Rules 5.2 and 5.3.
                        Cleanup::Incomplete { .. } => matches!(outcome, ValidationResult::NotRead),
                        Cleanup::Unverified { .. } => {
                            matches!(outcome, ValidationResult::Unverified)
                        }
                        // Rule 5.4: report validation and §6.3 authority/scoring.
                        Cleanup::Confirmed => match outcome {
                            ValidationResult::Ok(result) => {
                                let agrees = matches!(
                                    (status, result),
                                    (Termination::Exited { code: 0 }, AuthorityResult::Passed)
                                        | (
                                            Termination::Exited { code: 1 },
                                            AuthorityResult::Failed {
                                                kind: super::JudgeFail::WrongAnswer,
                                            },
                                        )
                                        | (
                                            Termination::Exited { code: 2 },
                                            AuthorityResult::Failed {
                                                kind: super::JudgeFail::PresentationError,
                                            },
                                        )
                                        | (
                                            Termination::Exited { code: 7 },
                                            AuthorityResult::Scored { .. },
                                        )
                                );
                                agrees && valid_score(result, *role, authority, scoring)
                            }
                            ValidationResult::Failed { class, reason } => match class {
                                JudgeFailClass::DeclaredFail => {
                                    *status == Termination::Exited { code: 3 }
                                        && *reason == JudgeReason::DeclaredFail
                                }
                                JudgeFailClass::ProtocolUnsupported
                                | JudgeFailClass::ReportInvalid
                                | JudgeFailClass::ArtefactInvalid => {
                                    profile(*role, authority) == JudgeProfile::Testlib
                                }
                                JudgeFailClass::Crashed | JudgeFailClass::TestDataError => false,
                            },
                            ValidationResult::Unverified => false,
                            ValidationResult::NotRead => extraction_supported(record, index),
                        },
                    }
                };
                if !valid {
                    return Err("validation_rule");
                }
            }
            // Item 7: iff prerequisites hold, immediately after completing validation.
            Fact::AuthorityComplete { result } => {
                once(&mut completed, event, "authority_once")?;
                let Some(completing) = index.checked_sub(1).and_then(|i| events.get(i)) else {
                    return Err("authority_prerequisites");
                };
                if authority_completion(&events[..index], authority) != Some(result)
                    || event.decision_pos != completing.decision_pos
                {
                    return Err("authority_prerequisites");
                }
            }
            // Item 8: one infrastructure condition, subsequent ones coalesced.
            Fact::Infrastructure { .. } => once(&mut infrastructure, event, "infrastructure_once")?,
        }
    }
    // Item 8: every additional visible infrastructure condition is counted.
    if let Some(Event {
        fact: Fact::Infrastructure { detail, suppressed },
        ..
    }) = infrastructure
    {
        let conditions = events
            .iter()
            .filter(|e| {
                visible_condition(&e.fact).is_some() || extraction_condition(events, e, authority)
            })
            .count();
        let first_visible = events.iter().any(|e| {
            visible_condition(&e.fact) == Some(detail.kind)
                || (detail.kind == crate::supervisor::session::InfrastructureKind::JudgeExtraction
                    && extraction_condition(events, e, authority))
        });
        if (*suppressed as usize) < conditions.saturating_sub(usize::from(first_visible)) {
            return Err("infrastructure_suppressed");
        }
    }
    for role in [Role::S, Role::I, Role::Checker] {
        let facts = roles[role as usize];
        if role == Role::Checker && authority.checking == InteractiveChecking::Interactor {
            if facts.start.is_some() {
                return Err("unplanned_checker");
            }
            continue;
        }
        let Some(start) = facts.start else {
            return Err("start_required");
        };
        if matches!(start.fact, Fact::Started { .. })
            && (facts.exit.is_none()
                || facts.cleanup.is_none()
                || (role != Role::S && facts.validation.is_none()))
        {
            return Err("record_closed");
        }
    }
    // Item 7's converse: authority must be emitted at every completing validation.
    for (index, event) in events.iter().enumerate() {
        if matches!(event.fact, Fact::ValidationDone { .. })
            && authority_completion(&events[..=index], authority).is_some()
            && !matches!(
                events.get(index + 1).map(|e| &e.fact),
                Some(Fact::AuthorityComplete { .. })
            )
        {
            return Err("authority_required");
        }
    }
    // §6.2: no tie order exists between decisive facts.
    for (index, event) in events.iter().enumerate() {
        if decisive(event, events, authority).is_some()
            && events[..index].iter().any(|other| {
                other.decision_pos == event.decision_pos
                    && decisive(other, events, authority).is_some()
            })
        {
            return Err("decisive_positions");
        }
    }
    Ok(())
}

fn authority_completion(
    events: &[Event],
    authority: InteractiveAuthority,
) -> Option<&AuthorityResult> {
    let Fact::ValidationDone {
        role,
        outcome: ValidationResult::Ok(result),
    } = &events.last()?.fact
    else {
        return None;
    };
    match authority.checking {
        InteractiveChecking::Interactor
            if *role == Role::I
                && matches!(
                    result,
                    AuthorityResult::Passed | AuthorityResult::Scored { .. }
                ) =>
        {
            Some(result)
        }
        InteractiveChecking::Checker | InteractiveChecking::InteractorChecker
            if *role == Role::Checker
                && matches!(
                    validation(events, Role::I),
                    Some(ValidationResult::Ok(AuthorityResult::Passed))
                ) =>
        {
            Some(result)
        }
        _ => None,
    }
}

fn checker_decision(
    events: &[Event],
    fact: &Fact,
    authority: InteractiveAuthority,
) -> Result<(), &'static str> {
    if authority.checking == InteractiveChecking::Interactor {
        return Err("unplanned_checker");
    }
    // §6.1 item 6: S and I must have closed before the single checker decision.
    for role in [Role::S, Role::I] {
        if !events
            .iter()
            .any(|e| matches!(e.fact, Fact::CleanupResult { role: r, .. } if r == role))
        {
            return Err("checker_after_closure");
        }
    }
    if validation(events, Role::I).is_none() {
        return Err("checker_after_validation");
    }
    let cancelled = events
        .iter()
        .any(|e| matches!(e.fact, Fact::CancelRequested));
    let eligible = !cancelled
        && !events.iter().any(|e| {
            matches!(e.fact, Fact::Infrastructure { .. })
                || decisive(e, events, authority).is_some()
        })
        && matches!(
            validation(events, Role::I),
            Some(ValidationResult::Ok(AuthorityResult::Passed))
        );
    let valid = match fact {
        Fact::Started {
            role: Role::Checker,
        }
        | Fact::NotStarted {
            role: Role::Checker,
            ..
        } => eligible,
        Fact::CheckerSkipped {
            reason: CheckerSkipReason::Cancelled,
        } => cancelled,
        Fact::CheckerSkipped {
            reason: CheckerSkipReason::NotEligible,
        } => !eligible && !cancelled,
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err("checker_eligibility")
    }
}

fn extraction_supported(record: ClosedSessionRecord<'_>, index: usize) -> bool {
    let end = record
        .wakeup_ends
        .iter()
        .copied()
        .find(|end| *end > index)
        .unwrap_or(0);
    // Rule 5.4 as amended by report §10: infrastructure at or before this
    // validation's wakeup. Item 8 separately checks the suppressed count,
    // including another condition whose first fact is in this same wakeup.
    record.events[..end]
        .iter()
        .any(|e| matches!(e.fact, Fact::Infrastructure { .. }))
}

/// Reduce a closed, lossless session event record. Step 0 rejects snapshots.
pub fn reduce(
    record: ClosedSessionRecord<'_>,
    authority: InteractiveAuthority,
    scoring: Scoring,
) -> SessionReduction {
    if let Err(rule) = validate(record, authority, scoring) {
        return invariant(rule);
    }
    let events = record.events;
    let sigpipe_normalised = normalised(events, authority);
    let result = |verdict, decided_by| SessionReduction {
        verdict,
        decided_by,
        sigpipe_normalised,
    };
    // Step 1: infrastructure overrides even an earlier decisive fact.
    if let Some(event) = events
        .iter()
        .find(|e| matches!(e.fact, Fact::Infrastructure { .. }))
    {
        return result(
            SessionVerdict::Infrastructure,
            SessionDecision::Infrastructure {
                fact: event.obs_seq as u32,
            },
        );
    }
    let cancel = events
        .iter()
        .find(|e| matches!(e.fact, Fact::CancelRequested));
    // Step 2: choose the smallest decision_pos, not the first observed report.
    // A secondary I exit remains evidence after an earlier decisive S fact.
    let earliest = events
        .iter()
        .filter_map(|event| decisive(event, events, authority).map(|v| (event, v)))
        .min_by_key(|(e, _)| e.decision_pos);
    if let Some((event, verdict)) = earliest {
        // Step 3: cancellation before d wins; later cancellation preserves d.
        if let Some(cancel) = cancel.filter(|c| c.decision_pos < event.decision_pos) {
            return result(
                SessionVerdict::Cancelled,
                SessionDecision::Cancelled {
                    fact: cancel.obs_seq as u32,
                },
            );
        }
        return result(
            verdict,
            SessionDecision::Decisive {
                fact: event.obs_seq as u32,
            },
        );
    }
    let complete = events
        .iter()
        .find(|e| matches!(e.fact, Fact::AuthorityComplete { .. }));
    // Step 4: judging alone cannot protect a still-running execution.
    if let Some(cancel) = cancel {
        let required: &[Role] = match authority.checking {
            InteractiveChecking::Interactor => &[Role::S, Role::I],
            InteractiveChecking::Checker | InteractiveChecking::InteractorChecker => {
                &[Role::S, Role::I, Role::Checker]
            }
        };
        let execution_complete = required.iter().all(|role| events.iter().any(|e| {
            e.decision_pos < cancel.decision_pos && matches!(e.fact, Fact::RootExited { role: r, provenance: Provenance::Natural, .. } if r == *role)
        }));
        if !execution_complete || complete.is_none_or(|e| e.decision_pos >= cancel.decision_pos) {
            return result(
                SessionVerdict::Cancelled,
                SessionDecision::Cancelled {
                    fact: cancel.obs_seq as u32,
                },
            );
        }
    }
    match complete {
        Some(Event {
            obs_seq,
            fact: Fact::AuthorityComplete { result: value },
            ..
        }) => result(
            authority_result(value, authority),
            SessionDecision::Authority {
                fact: *obs_seq as u32,
            },
        ),
        // §6.2 completeness: this is a violated domain invariant, never a new
        // checking_interrupted verdict or an inferred acceptance.
        _ => invariant("authority_required"),
    }
}

#[cfg(test)]
#[path = "interactive/builder.rs"]
mod builder;
#[cfg(test)]
mod tests;
