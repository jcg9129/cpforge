use super::builder::*;
use super::*;
use crate::report::{Aggregation, JudgeFail, SessionUnchecked};
use crate::supervisor::session::{BoundedText, InfrastructureKind, StartFailure};

fn normal() -> RecordBuilder {
    RecordBuilder::new(InteractiveChecking::Interactor)
}

fn memory_exit(b: &mut RecordBuilder, role: Role, status: Termination) {
    b.exit(role, status);
    let index = exit_index(b, role);
    if let Fact::RootExited { memory_limit, .. } = &mut b.events[index].fact {
        *memory_limit = true;
    }
}

#[test]
fn j_im01_solution_memory_exit_in_every_checking_mode() {
    for mode in [
        InteractiveChecking::Interactor,
        InteractiveChecking::Checker,
        InteractiveChecking::InteractorChecker,
    ] {
        let mut b = RecordBuilder::new(mode);
        b.points();
        memory_exit(&mut b, Role::S, Termination::Exited { code: 0 });
        let decisive = exit_index(&b, Role::S) as u32;
        b.wakeup(vec![stopped(
            Role::I,
            StopCause::Teardown(Teardown::PeerDecided),
        )]);
        b.expect(SessionVerdict::MemoryLimit);
        assert_eq!(
            b.reduction().decided_by,
            SessionDecision::Decisive { fact: decisive }
        );
        assert!(!b.has(|f| matches!(f, Fact::AuthorityComplete { .. })));
        assert_eq!(
            crate::report::test_score(b.scoring, &crate::report::TestVerdict::MemoryLimit, None)
                .unwrap(),
            Score::new(0)
        );
    }
}

#[test]
fn j_im02_judge_memory_exit_precedes_status_cleanup_and_reading() {
    for role in [Role::I, Role::Checker] {
        for profile in [JudgeProfile::Testlib, JudgeProfile::Simple] {
            for cleanup in [Cleanup::Confirmed, unverified()] {
                for status in [
                    Termination::Exited { code: 0 },
                    Termination::Exited { code: 1 },
                    signal(13),
                ] {
                    let mut b = checker();
                    b.authority.checker_profile = profile;
                    if role == Role::Checker {
                        // §6.1 item 6 requires both roles closed before checker admission.
                        b.finish_role(Role::S, passed());
                        b.finish_role(Role::I, passed());
                        b.decide_checker();
                    }
                    memory_exit(&mut b, role, status);
                    if role == Role::I {
                        b.wakeup(vec![stopped(
                            Role::S,
                            StopCause::Teardown(Teardown::PeerDecided),
                        )]);
                    }
                    b.cleanup(role, cleanup);
                    b.validate(role, passed());
                    b.expect(failed(
                        role,
                        JudgeFailClass::Crashed,
                        JudgeReason::MemoryLimit,
                    ));
                    assert!(matches!(
                        validation(&b.events, role),
                        Some(ValidationResult::NotRead)
                    ));
                    assert!(!b.has(|f| matches!(
                        f,
                        Fact::AuthorityComplete { .. } | Fact::Infrastructure { .. }
                    )));
                    if role == Role::I {
                        assert!(b.has(|f| matches!(
                            f,
                            Fact::CheckerSkipped {
                                reason: CheckerSkipReason::NotEligible
                            }
                        )));
                    }
                    let index = b
                        .events
                        .iter()
                        .position(
                            |e| matches!(e.fact, Fact::ValidationDone { role: r, .. } if r == role),
                        )
                        .unwrap();
                    b.events[index].fact = Fact::ValidationDone {
                        role,
                        outcome: passed(),
                    };
                    assert_policy_error(&b);
                }
            }
        }
    }
}

#[test]
fn j_im03_memory_stop_is_decisive_for_solution_and_judges() {
    for role in [Role::S, Role::I, Role::Checker] {
        let mut b = checker();
        if role == Role::Checker {
            // §6.1 item 6 requires both roles closed before checker admission.
            b.finish_role(Role::S, passed());
            b.finish_role(Role::I, passed());
            b.decide_checker();
        }
        b.wakeup(vec![stopped(role, StopCause::OwnLimit(OwnLimit::Memory))]);
        if role != Role::Checker {
            let peer = if role == Role::S { Role::I } else { Role::S };
            b.wakeup(vec![stopped(
                peer,
                StopCause::Teardown(Teardown::PeerDecided),
            )]);
        }
        b.expect(if role == Role::S {
            SessionVerdict::MemoryLimit
        } else {
            failed(role, JudgeFailClass::Crashed, JudgeReason::MemoryLimit)
        });
    }
}

#[test]
fn j_im04_memory_obeys_decision_positions_cancellation_and_infrastructure() {
    for prior in 0..3 {
        let mut b = normal();
        match prior {
            0 => b.wakeup(vec![stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall))]),
            1 => b.wakeup(vec![Fact::CancelRequested]),
            _ => b.wakeup(vec![infrastructure(InfrastructureKind::Supervisor)]),
        }
        memory_exit(&mut b, Role::I, Termination::Exited { code: 0 });
        b.expect(match prior {
            0 => SessionVerdict::WallDeadline,
            1 => SessionVerdict::Cancelled,
            _ => SessionVerdict::Infrastructure,
        });
    }
    for later in 0..3 {
        let mut b = normal();
        memory_exit(&mut b, Role::S, Termination::Exited { code: 0 });
        let decisive = exit_index(&b, Role::S) as u32;
        match later {
            0 => b.wakeup(vec![stopped(Role::I, StopCause::OwnLimit(OwnLimit::Wall))]),
            1 => b.wakeup(vec![Fact::CancelRequested]),
            _ => b.wakeup(vec![infrastructure(InfrastructureKind::Supervisor)]),
        }
        b.expect(if later == 2 {
            SessionVerdict::Infrastructure
        } else {
            SessionVerdict::MemoryLimit
        });
        if later != 2 {
            assert_eq!(
                b.reduction().decided_by,
                SessionDecision::Decisive { fact: decisive }
            );
        }
    }
}

#[test]
fn j_im05_stopped_memory_exit_does_not_replace_its_stop() {
    for (limit, expected) in [
        (OwnLimit::Wall, SessionVerdict::WallDeadline),
        (OwnLimit::DialogueOutput, SessionVerdict::OutputBudget),
        (OwnLimit::Memory, SessionVerdict::MemoryLimit),
    ] {
        let mut b = normal();
        b.wakeup(vec![stopped(Role::S, StopCause::OwnLimit(limit))]);
        memory_exit(&mut b, Role::S, Termination::Exited { code: 0 });
        b.expect(expected);
    }
    let mut b = normal();
    b.finish_role(Role::I, rejected());
    b.wakeup(vec![stopped(
        Role::S,
        StopCause::Teardown(Teardown::PeerDecided),
    )]);
    memory_exit(&mut b, Role::S, Termination::Exited { code: 0 });
    b.expect(wa());
}

#[test]
fn j_im06_local_counter_policy_never_infers_evidence() {
    use crate::supervisor::{MemoryEvidence as M, Note};
    for evidence in [
        M::LocalEvents {
            oom: 0,
            oom_kill: 1,
        },
        M::LocalEvents {
            oom: 1,
            oom_kill: 0,
        },
        M::LocalEvents {
            oom: 0,
            oom_kill: 0,
        },
        M::NoCgroup,
        M::EventsUnavailable,
        M::EventsUnreadable,
    ] {
        assert!(!evidence.memory_limit());
        let mut b = normal();
        b.expect(SessionVerdict::Passed);
    }
    assert_eq!(
        M::LocalEvents {
            oom: 0,
            oom_kill: 1
        }
        .note(),
        Some(Note::OomKillObserved { count: 1, oom: 0 })
    );
    assert!(
        M::LocalEvents {
            oom: 1,
            oom_kill: 1
        }
        .memory_limit()
    );
    assert_eq!(
        M::LocalEvents {
            oom: 1,
            oom_kill: 0
        }
        .note(),
        None
    );
    assert_eq!(M::NoCgroup.note(), None);
    assert_eq!(
        M::EventsUnavailable.note(),
        Some(Note::MemoryEventsUnavailable)
    );
    assert_eq!(
        M::EventsUnreadable.note(),
        Some(Note::MemoryEventsUnreadable)
    );
}

#[test]
fn j_im07_first_memory_stop_survives_later_triggers() {
    for role in [Role::S, Role::I] {
        let mut b = normal();
        b.wakeup(vec![stopped(role, StopCause::OwnLimit(OwnLimit::Memory))]);
        b.wakeup(vec![stopped(role, StopCause::OwnLimit(OwnLimit::Wall))]);
        memory_exit(&mut b, role, Termination::Exited { code: 0 });
        b.expect(if role == Role::S {
            SessionVerdict::MemoryLimit
        } else {
            failed(role, JudgeFailClass::Crashed, JudgeReason::MemoryLimit)
        });
    }
}

#[test]
fn j_im08_simultaneous_memory_triggers_have_one_canonical_order() {
    use crate::supervisor::{StopTrigger as T, select_trigger};
    let memory = T::MemorySampleLimit { bytes: 8193 };
    for (other, expected) in [
        (T::WallDeadline, T::WallDeadline),
        (
            T::OutputBudget(crate::supervisor::Stream::Stdout),
            T::OutputBudget(crate::supervisor::Stream::Stdout),
        ),
        (T::Cancelled, T::Cancelled),
    ] {
        assert_eq!(select_trigger(&[memory, other]), Some(expected));
        assert_eq!(select_trigger(&[other, memory]), Some(expected));
    }
    for cause in [
        StopCause::OwnLimit(OwnLimit::Wall),
        StopCause::OwnLimit(OwnLimit::DialogueOutput),
        StopCause::PeerAllowanceExpired,
        StopCause::SessionLimit,
        StopCause::Idle,
    ] {
        let delivery = [
            stopped(Role::S, StopCause::OwnLimit(OwnLimit::Memory)),
            stopped(Role::S, cause),
        ];
        for delivered in [delivery.to_vec(), delivery.iter().rev().cloned().collect()] {
            let mut b = normal();
            b.wakeup(delivered);
            let first = b
                .events
                .iter()
                .find_map(|e| match e.fact {
                    Fact::StopRequested { cause, .. } => Some(cause),
                    _ => None,
                })
                .unwrap();
            assert_eq!(first, cause.min(StopCause::OwnLimit(OwnLimit::Memory)));
            b.close();
            assert_ne!(b.reduction().verdict, SessionVerdict::InternalPolicyError);
        }
    }
    let delivery = [
        stopped(Role::S, StopCause::OwnLimit(OwnLimit::Memory)),
        Fact::CancelRequested,
        stopped(Role::S, StopCause::Teardown(Teardown::Cancel)),
    ];
    for delivered in [delivery.to_vec(), delivery.iter().rev().cloned().collect()] {
        let mut b = normal();
        b.wakeup(delivered);
        assert!(!b.has(|f| matches!(
            f,
            Fact::StopRequested {
                cause: StopCause::OwnLimit(_),
                ..
            }
        )));
        assert!(b.has(|f| matches!(
            f,
            Fact::StopRequested {
                role: Role::S,
                cause: StopCause::Teardown(Teardown::Cancel)
            }
        )));
        b.expect(SessionVerdict::Cancelled);
    }
    let mut b = normal();
    b.wakeup(vec![
        stopped(Role::S, StopCause::OwnLimit(OwnLimit::Memory)),
        Fact::RootExited {
            role: Role::S,
            status: Termination::Exited { code: 0 },
            provenance: Provenance::Natural,
            memory_limit: false,
            cpu_limit: None,
        },
    ]);
    assert!(!b.has(|f| matches!(f, Fact::StopRequested { role: Role::S, .. })));
    b.expect(SessionVerdict::Passed);
}
fn checker() -> RecordBuilder {
    RecordBuilder::new(InteractiveChecking::Checker)
}
fn wa() -> SessionVerdict {
    SessionVerdict::Rejected {
        fail: JudgeFail::WrongAnswer,
        role: JudgeRole::Interactor,
    }
}
fn unchecked() -> SessionVerdict {
    SessionVerdict::Unchecked {
        reason: SessionUnchecked::CheckingUnverified,
    }
}
fn not_started(role: Role, kind: StartFailureKind) -> Fact {
    Fact::NotStarted {
        role,
        reason: StartFailure {
            kind,
            code: 0,
            text: BoundedText::new("start"),
        },
    }
}
fn assert_policy_error(b: &RecordBuilder) {
    let r = b.reduction();
    assert_eq!(r.verdict, SessionVerdict::InternalPolicyError, "{r:?}");
    assert!(matches!(r.decided_by, SessionDecision::Invariant { ref rule } if !rule.is_empty()));
}
fn expect_crashed(b: &mut RecordBuilder, role: JudgeRole, reason: JudgeReason) {
    b.expect(SessionVerdict::CheckerFailed {
        class: JudgeFailClass::Crashed,
        role,
        reason,
    });
}
fn exit_index(b: &RecordBuilder, role: Role) -> usize {
    b.events
        .iter()
        .position(|e| matches!(e.fact, Fact::RootExited { role: r, .. } if r == role))
        .unwrap()
}

#[test]
fn j_r01() {
    let mut b = checker();
    b.close();
    assert!(b.events.windows(2).all(|w| w[0].obs_seq < w[1].obs_seq));
    b.events[1].obs_seq = b.events[0].obs_seq;
    assert_policy_error(&b);
}
#[test]
fn j_r02() {
    let mut b = checker();
    b.close();
    for role in [Role::I, Role::Checker] {
        let exit = b.events[exit_index(&b, role)].obs_seq;
        let validation = b
            .events
            .iter()
            .find(|e| matches!(e.fact, Fact::ValidationDone { role: r, .. } if r == role))
            .unwrap();
        assert_eq!(validation.decision_pos, exit);
    }
}
#[test]
fn j_r03() {
    let mut b = checker();
    b.close();
    let index = b
        .events
        .iter()
        .position(|e| matches!(e.fact, Fact::AuthorityComplete { .. }))
        .unwrap();
    assert_eq!(
        b.events[index].decision_pos,
        b.events[index - 1].decision_pos
    );
    b.events[index].decision_pos += 1;
    assert_policy_error(&b);
}
#[test]
fn j_r04() {
    let mut b = normal();
    b.exit(Role::I, Termination::Exited { code: 1 });
    b.wakeup(vec![stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall))]);
    b.finish_role(Role::I, rejected());
    b.expect(wa());
    let r = b.reduction();
    let validation = b
        .events
        .iter()
        .find(|e| matches!(e.fact, Fact::ValidationDone { role: Role::I, .. }))
        .unwrap();
    assert_eq!(
        r.decided_by,
        SessionDecision::Decisive {
            fact: validation.obs_seq as u32
        }
    );
}
// J-R05 and J-R19–J-R21 are covered by report::wire::session_tests and
// tests/verify_session.py; the existing envelope/canonical-score tests remain.
#[test]
fn j_r06() {
    for mode in [
        InteractiveChecking::Interactor,
        InteractiveChecking::Checker,
        InteractiveChecking::InteractorChecker,
    ] {
        let mut b = RecordBuilder::new(mode);
        b.expect(SessionVerdict::Passed);
        for role in [Role::S, Role::I] {
            assert_eq!(b.events.iter().filter(|e| matches!(e.fact, Fact::Started { role: r } | Fact::NotStarted { role: r, .. } if r == role)).count(), 1);
        }
        assert_eq!(
            b.events
                .iter()
                .filter(|e| matches!(
                    e.fact,
                    Fact::Started {
                        role: Role::Checker
                    } | Fact::NotStarted {
                        role: Role::Checker,
                        ..
                    } | Fact::CheckerSkipped { .. }
                ))
                .count(),
            usize::from(mode != InteractiveChecking::Interactor)
        );
    }
    let mut b = RecordBuilder::empty(InteractiveChecking::Interactor);
    b.wakeup(vec![
        not_started(Role::I, StartFailureKind::CancelledBeforeStart),
        not_started(Role::S, StartFailureKind::CancelledBeforeStart),
        Fact::CancelRequested,
    ]);
    b.expect(SessionVerdict::Cancelled);
    let mut b = checker();
    b.finish_role(Role::S, passed());
    b.finish_role(Role::I, passed());
    b.wakeup(vec![not_started(Role::Checker, StartFailureKind::Worker)]);
    b.expect(SessionVerdict::Infrastructure);
}

#[test]
fn cancellation_during_eligible_checker_preparation_passes_step_zero() {
    for mode in [
        InteractiveChecking::Checker,
        InteractiveChecking::InteractorChecker,
    ] {
        for profile in [JudgeProfile::Simple, JudgeProfile::Testlib] {
            let mut b = RecordBuilder::new(mode);
            b.authority.checker_profile = profile;
            b.finish_role(Role::S, passed());
            b.finish_role(Role::I, passed());
            b.wakeup(vec![Fact::CancelRequested]);
            b.wakeup(vec![not_started(
                Role::Checker,
                StartFailureKind::CancelledBeforeStart,
            )]);
            b.expect(SessionVerdict::Cancelled);
            assert!(!b.has(|f| matches!(f, Fact::Infrastructure { .. })));

            // A cancelled NotStarted still requires its cancellation fact.
            b.events
                .retain(|e| !matches!(e.fact, Fact::CancelRequested));
            assert_policy_error(&b);
        }
    }
}

#[test]
fn cancelled_checker_preparation_requires_eligibility_before_cancellation() {
    for closed_role in [Role::S, Role::I] {
        let mut b = checker();
        b.finish_role(closed_role, passed());
        b.wakeup(vec![Fact::CancelRequested]);
        b.finish_role(
            if closed_role == Role::S {
                Role::I
            } else {
                Role::S
            },
            passed(),
        );
        b.wakeup(vec![not_started(
            Role::Checker,
            StartFailureKind::CancelledBeforeStart,
        )]);
        assert_policy_error(&b);
    }
    let mut b = checker();
    b.finish_role(Role::S, passed());
    b.finish_role(Role::I, rejected());
    b.wakeup(vec![Fact::CancelRequested]);
    b.wakeup(vec![not_started(
        Role::Checker,
        StartFailureKind::CancelledBeforeStart,
    )]);
    assert_policy_error(&b);
}

#[test]
fn j_r07() {
    let mut b = normal();
    b.wakeup(vec![
        stopped(Role::S, StopCause::Idle),
        stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall)),
    ]);
    b.wakeup(vec![stopped(
        Role::S,
        StopCause::OwnLimit(OwnLimit::DialogueOutput),
    )]);
    b.expect(SessionVerdict::WallDeadline);
    assert_eq!(
        b.events
            .iter()
            .filter(|e| matches!(e.fact, Fact::StopRequested { role: Role::S, .. }))
            .count(),
        1
    );
}
#[test]
fn j_r08() {
    for teardown in [
        Teardown::PeerDecided,
        Teardown::Cancel,
        Teardown::Infrastructure,
    ] {
        let mut b = normal();
        let cause = match teardown {
            Teardown::PeerDecided => stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall)),
            Teardown::Cancel => Fact::CancelRequested,
            Teardown::Infrastructure => infrastructure(InfrastructureKind::Supervisor),
        };
        b.wakeup(vec![
            stopped(Role::I, StopCause::Teardown(teardown)),
            cause.clone(),
        ]);
        let cause_pos = b.events.iter().position(|e| e.fact == cause).unwrap();
        let stop_pos = b
            .events
            .iter()
            .position(|e| matches!(e.fact, Fact::StopRequested { role: Role::I, .. }))
            .unwrap();
        assert!(cause_pos < stop_pos);
        b.close();
        assert_ne!(b.reduction().verdict, SessionVerdict::InternalPolicyError);
    }
}
#[test]
fn j_r09() {
    let mut b = checker();
    b.expect(SessionVerdict::Passed);
    for role in [Role::S, Role::I, Role::Checker] {
        let exit = exit_index(&b, role);
        let cleanup = b
            .events
            .iter()
            .position(|e| matches!(e.fact, Fact::CleanupResult { role: r, .. } if r == role))
            .unwrap();
        assert!(exit < cleanup);
        assert_eq!(
            b.events
                .iter()
                .filter(|e| matches!(e.fact, Fact::RootExited { role: r, .. } if r == role))
                .count(),
            1
        );
    }
}
#[test]
fn j_r10() {
    let mut b = checker();
    b.close();
    for role in [Role::I, Role::Checker] {
        let validation = b
            .events
            .iter()
            .position(|e| matches!(e.fact, Fact::ValidationDone { role: r, .. } if r == role))
            .unwrap();
        let cleanup = b
            .events
            .iter()
            .position(|e| matches!(e.fact, Fact::CleanupResult { role: r, .. } if r == role))
            .unwrap();
        assert!(cleanup < validation);
        assert_eq!(
            b.events
                .iter()
                .filter(|e| matches!(e.fact, Fact::ValidationDone { role: r, .. } if r == role))
                .count(),
            1
        );
    }
}
#[test]
fn j_r11() {
    let mut b = normal();
    b.exit(Role::I, signal(9));
    expect_crashed(&mut b, JudgeRole::Interactor, JudgeReason::Signal);
    assert_eq!(
        validation(&b.events, Role::I),
        Some(&ValidationResult::NotRead)
    );
    let mut b = normal();
    b.wakeup(vec![stopped(Role::I, StopCause::OwnLimit(OwnLimit::Wall))]);
    expect_crashed(&mut b, JudgeRole::Interactor, JudgeReason::WallDeadline);
    for code in [-1, 2, 3, 7, 42] {
        let mut b = checker();
        b.authority.checker_profile = JudgeProfile::Simple;
        b.finish_role(Role::S, passed());
        b.finish_role(Role::I, passed());
        b.decide_checker();
        b.exit(Role::Checker, Termination::Exited { code });
        expect_crashed(&mut b, JudgeRole::Checker, JudgeReason::ExitCode);
        assert_eq!(
            validation(&b.events, Role::Checker),
            Some(&ValidationResult::NotRead)
        );
    }
}
#[test]
fn j_r12() {
    for role in [Role::S, Role::I, Role::Checker] {
        let mut b = if role == Role::Checker {
            checker()
        } else {
            normal()
        };
        if role == Role::Checker {
            b.finish_role(Role::S, passed());
            b.finish_role(Role::I, passed());
            b.decide_checker();
        }
        b.exit(role, Termination::Exited { code: 0 });
        b.cleanup(role, Cleanup::Incomplete { survivors: 1 });
        b.expect(SessionVerdict::Infrastructure);
        if role != Role::S {
            assert_eq!(
                validation(&b.events, role),
                Some(&ValidationResult::NotRead)
            );
        }
    }
}
#[test]
fn j_r13() {
    for profile in [JudgeProfile::Testlib, JudgeProfile::Simple] {
        for role in [Role::I, Role::Checker] {
            let mut b = if role == Role::Checker {
                checker()
            } else {
                normal()
            };
            b.authority.checker_profile = profile;
            if role == Role::Checker {
                b.finish_role(Role::S, passed());
                b.finish_role(Role::I, passed());
                b.decide_checker();
            }
            b.exit(role, Termination::Exited { code: 0 });
            b.cleanup(role, unverified());
            b.expect(unchecked());
            assert_eq!(
                validation(&b.events, role),
                Some(&ValidationResult::Unverified)
            );
        }
    }
    let mut b = normal();
    b.exit(Role::I, signal(9));
    b.cleanup(Role::I, unverified());
    expect_crashed(&mut b, JudgeRole::Interactor, JudgeReason::Signal);
    assert_eq!(
        validation(&b.events, Role::I),
        Some(&ValidationResult::NotRead)
    );
}
#[test]
fn j_r14() {
    for (outcome, expected) in [
        (passed(), SessionVerdict::Passed),
        (rejected(), wa()),
        (
            ValidationResult::Failed {
                class: JudgeFailClass::DeclaredFail,
                reason: JudgeReason::DeclaredFail,
            },
            SessionVerdict::CheckerFailed {
                class: JudgeFailClass::DeclaredFail,
                role: JudgeRole::Interactor,
                reason: JudgeReason::DeclaredFail,
            },
        ),
    ] {
        let mut b = normal();
        b.finish_role(Role::I, outcome);
        b.expect(expected);
    }
    let mut b = checker();
    b.points();
    b.finish_role(Role::I, scored());
    b.expect(SessionVerdict::CheckerFailed {
        class: JudgeFailClass::ProtocolUnsupported,
        role: JudgeRole::Interactor,
        reason: JudgeReason::OutsideAuthority,
    });
    let mut b = checker();
    b.finish_role(
        Role::I,
        ValidationResult::Failed {
            class: JudgeFailClass::DeclaredFail,
            reason: JudgeReason::DeclaredFail,
        },
    );
    b.expect(SessionVerdict::CheckerFailed {
        class: JudgeFailClass::DeclaredFail,
        role: JudgeRole::Interactor,
        reason: JudgeReason::DeclaredFail,
    });
}
#[test]
fn j_r15() {
    let mut b = checker();
    b.expect(SessionVerdict::Passed);
    let decision = b
        .events
        .iter()
        .position(|e| {
            matches!(
                e.fact,
                Fact::Started {
                    role: Role::Checker
                }
            )
        })
        .unwrap();
    assert!(
        b.events[..decision]
            .iter()
            .any(|e| matches!(e.fact, Fact::CleanupResult { role: Role::S, .. }))
    );
    assert!(
        b.events[..decision]
            .iter()
            .any(|e| matches!(e.fact, Fact::ValidationDone { role: Role::I, .. }))
    );
    for cancel in [false, true] {
        let mut b = checker();
        b.finish_role(Role::I, rejected());
        if cancel {
            b.wakeup(vec![Fact::CancelRequested]);
        }
        b.close();
        assert!(b.has(|f| matches!(f, Fact::CheckerSkipped { reason } if *reason == if cancel { CheckerSkipReason::Cancelled } else { CheckerSkipReason::NotEligible })));
        assert_ne!(b.reduction().verdict, SessionVerdict::InternalPolicyError);
    }
}
#[test]
fn j_r16() {
    for outcome in [passed(), rejected(), scored()] {
        let mut b = normal();
        b.points();
        b.finish_role(Role::I, outcome.clone());
        b.close();
        let complete = b
            .events
            .iter()
            .position(|e| matches!(e.fact, Fact::AuthorityComplete { .. }));
        assert_eq!(complete.is_some(), outcome != rejected());
        if let Some(index) = complete {
            assert!(matches!(
                b.events[index - 1].fact,
                Fact::ValidationDone { role: Role::I, .. }
            ));
        }
        assert_ne!(b.reduction().verdict, SessionVerdict::InternalPolicyError);
    }
}
#[test]
fn j_r17() {
    for mode in [
        InteractiveChecking::Checker,
        InteractiveChecking::InteractorChecker,
    ] {
        for result in [passed(), rejected(), scored()] {
            let mut b = RecordBuilder::new(mode);
            b.points();
            b.checker_result = result.clone();
            b.close();
            let index = b
                .events
                .iter()
                .position(|e| matches!(e.fact, Fact::AuthorityComplete { .. }))
                .unwrap();
            assert!(
                matches!(&b.events[index].fact, Fact::AuthorityComplete { result: r } if Some(r) == match &result { ValidationResult::Ok(r) => Some(r), _ => None })
            );
            assert!(matches!(
                b.events[index - 1].fact,
                Fact::ValidationDone {
                    role: Role::Checker,
                    ..
                }
            ));
            assert_ne!(b.reduction().verdict, SessionVerdict::InternalPolicyError);
        }
    }
}
#[test]
fn j_r18() {
    let mut b = normal();
    b.wakeup(vec![infrastructure(InfrastructureKind::Supervisor)]);
    b.wakeup(vec![Fact::Infrastructure {
        detail: crate::supervisor::session::InfrastructureDetail::new(
            InfrastructureKind::Transport,
            "later",
        ),
        suppressed: u32::MAX,
    }]);
    b.wakeup(vec![infrastructure(InfrastructureKind::Supervisor)]);
    b.expect(SessionVerdict::Infrastructure);
    assert_eq!(
        b.events
            .iter()
            .filter(|e| matches!(e.fact, Fact::Infrastructure { .. }))
            .count(),
        1
    );
    assert!(b.has(|f| matches!(
        f,
        Fact::Infrastructure {
            suppressed: u32::MAX,
            ..
        }
    )));
}

fn order_pair(row: u8) {
    let mut b = normal();
    let pair = match row {
        22 => {
            b = RecordBuilder::empty(InteractiveChecking::Interactor);
            b.wakeup(vec![Fact::Started { role: Role::S }]);
            [
                not_started(Role::I, StartFailureKind::Worker),
                Fact::RootExited {
                    role: Role::S,
                    status: Termination::Exited { code: 0 },
                    provenance: Provenance::Natural,
                    memory_limit: false,
                    cpu_limit: None,
                },
            ]
        }
        23 => [
            Fact::RootExited {
                role: Role::S,
                status: Termination::Exited { code: 0 },
                provenance: Provenance::Natural,
                memory_limit: false,
                cpu_limit: None,
            },
            Fact::CleanupResult {
                role: Role::S,
                cleanup: Cleanup::Confirmed,
            },
        ],
        24 => {
            b.exit(Role::I, Termination::Exited { code: 0 });
            [
                Fact::CleanupResult {
                    role: Role::I,
                    cleanup: Cleanup::Confirmed,
                },
                Fact::ValidationDone {
                    role: Role::I,
                    outcome: passed(),
                },
            ]
        }
        25 => {
            b.exit(Role::I, Termination::Exited { code: 0 });
            b.cleanup(Role::I, Cleanup::Confirmed);
            [
                Fact::ValidationDone {
                    role: Role::I,
                    outcome: passed(),
                },
                Fact::AuthorityComplete {
                    result: AuthorityResult::Passed,
                },
            ]
        }
        28 => {
            b = RecordBuilder::empty(InteractiveChecking::Interactor);
            b.wakeup(vec![Fact::Started { role: Role::I }]);
            [
                Fact::Started { role: Role::S },
                stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall)),
            ]
        }
        29 => [
            stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall)),
            stopped(Role::I, StopCause::OwnLimit(OwnLimit::DialogueOutput)),
        ],
        30 => [
            stopped(Role::S, StopCause::OwnLimit(OwnLimit::DialogueOutput)),
            stopped(Role::I, StopCause::PeerAllowanceExpired),
        ],
        31 => [
            stopped(Role::S, StopCause::PeerAllowanceExpired),
            stopped(Role::I, StopCause::SessionLimit),
        ],
        32 => [
            stopped(Role::S, StopCause::SessionLimit),
            stopped(Role::I, StopCause::Idle),
        ],
        33 => [
            stopped(Role::S, StopCause::Idle),
            stopped(Role::I, StopCause::Teardown(Teardown::PeerDecided)),
        ],
        34 => {
            b.exit(Role::I, Termination::Exited { code: 0 });
            b.cleanup(Role::I, unverified());
            b.validate(Role::I, passed());
            b.wakeup(vec![Fact::CancelRequested]);
            [
                stopped(Role::S, StopCause::Teardown(Teardown::PeerDecided)),
                stopped(Role::I, StopCause::Teardown(Teardown::Cancel)),
            ]
        }
        35 => {
            b.wakeup(vec![
                Fact::CancelRequested,
                infrastructure(InfrastructureKind::Supervisor),
            ]);
            [
                stopped(Role::S, StopCause::Teardown(Teardown::Cancel)),
                stopped(Role::I, StopCause::Teardown(Teardown::Infrastructure)),
            ]
        }
        36 => {
            b.wakeup(vec![infrastructure(InfrastructureKind::Supervisor)]);
            [
                Fact::CancelRequested,
                stopped(Role::S, StopCause::Teardown(Teardown::Infrastructure)),
            ]
        }
        37 => [
            Fact::CancelRequested,
            infrastructure(InfrastructureKind::Supervisor),
        ],
        _ => unreachable!(),
    };
    let ordered = crate::supervisor::session::order_wakeup(
        &b.events,
        vec![pair[1].clone(), pair[0].clone()],
        b.authority.checker_profile,
    )
    .unwrap();
    assert_eq!(ordered, pair, "row {row}");
    b.wakeup(ordered);
    let left = b.events.iter().position(|e| e.fact == pair[0]).unwrap();
    let right = b.events.iter().position(|e| e.fact == pair[1]).unwrap();
    assert!(left < right, "row {row}");
    b.close();
    assert_ne!(
        b.reduction().verdict,
        SessionVerdict::InternalPolicyError,
        "row {row}: {:?}",
        b.reduction()
    );
}

#[test]
fn j_r22() {
    order_pair(22);
}
#[test]
fn j_r23() {
    order_pair(23);
}
#[test]
fn j_r24() {
    order_pair(24);
}
#[test]
fn j_r25() {
    order_pair(25);
}
// These pairs cannot coexist in a valid session (items 6–7), so exercise
// the pure ordering function without recording the conflicting decisions.
#[test]
fn j_r26() {
    let mut b = checker();
    memory_exit(&mut b, Role::S, Termination::Exited { code: 0 });
    b.cleanup(Role::S, Cleanup::Confirmed);
    b.finish_role(Role::I, passed());
    assert_delivery_pair(
        &b,
        [
            Fact::AuthorityComplete {
                result: AuthorityResult::Passed,
            },
            Fact::CheckerSkipped {
                reason: CheckerSkipReason::NotEligible,
            },
        ],
    );
}
#[test]
fn j_r27() {
    let mut b = checker();
    memory_exit(&mut b, Role::S, Termination::Exited { code: 0 });
    b.cleanup(Role::S, Cleanup::Confirmed);
    b.finish_role(Role::I, passed());
    assert_delivery_pair(
        &b,
        [
            Fact::CheckerSkipped {
                reason: CheckerSkipReason::NotEligible,
            },
            Fact::Started {
                role: Role::Checker,
            },
        ],
    );
}
#[test]
fn j_r28() {
    order_pair(28);
}
#[test]
fn j_r29() {
    order_pair(29);
}
#[test]
fn j_r30() {
    order_pair(30);
}
#[test]
fn j_r31() {
    order_pair(31);
}
#[test]
fn j_r32() {
    order_pair(32);
}
#[test]
fn j_r33() {
    order_pair(33);
}
#[test]
fn j_r34() {
    order_pair(34);
}
#[test]
fn j_r35() {
    order_pair(35);
}
#[test]
fn j_r36() {
    order_pair(36);
}
#[test]
fn j_r37() {
    order_pair(37);
}

#[test]
fn j_r38() {
    assert!(
        Fact::Started { role: Role::S }.order_key() < Fact::Started { role: Role::I }.order_key()
    );
    assert!(
        Fact::Started { role: Role::I }.order_key()
            < Fact::Started {
                role: Role::Checker
            }
            .order_key()
    );
    let mut b = RecordBuilder::empty(InteractiveChecking::Checker);
    b.wakeup(vec![
        Fact::Started { role: Role::I },
        Fact::Started { role: Role::S },
    ]);
    assert!(matches!(b.events[0].fact, Fact::Started { role: Role::S }));
    assert!(matches!(b.events[1].fact, Fact::Started { role: Role::I }));
    b.expect(SessionVerdict::Passed);
    let mut b = checker();
    b.finish_role(Role::S, passed());
    b.finish_role(Role::I, passed());
    b.decide_checker();
    b.wakeup(vec![Fact::CancelRequested]);
    b.wakeup(vec![
        stopped(Role::Checker, StopCause::Teardown(Teardown::Cancel)),
        stopped(Role::I, StopCause::Teardown(Teardown::Cancel)),
    ]);
    let i = b
        .events
        .iter()
        .position(|e| matches!(e.fact, Fact::StopRequested { role: Role::I, .. }))
        .unwrap();
    let c = b
        .events
        .iter()
        .position(|e| {
            matches!(
                e.fact,
                Fact::StopRequested {
                    role: Role::Checker,
                    ..
                }
            )
        })
        .unwrap();
    assert!(i < c);
    b.expect(SessionVerdict::Cancelled);
}
#[test]
fn j_r39() {
    let mut b = RecordBuilder::empty(InteractiveChecking::Interactor);
    b.wakeup(vec![
        not_started(Role::S, StartFailureKind::CancelledBeforeStart),
        not_started(Role::I, StartFailureKind::CancelledBeforeStart),
        Fact::CancelRequested,
    ]);
    assert!(matches!(b.events[0].fact, Fact::CancelRequested));
    b.expect(SessionVerdict::Cancelled);
    let mut b = normal();
    b.wakeup(vec![
        Fact::CleanupResult {
            role: Role::S,
            cleanup: Cleanup::Confirmed,
        },
        Fact::RootExited {
            role: Role::S,
            status: Termination::Exited { code: 0 },
            provenance: Provenance::Stopped(0),
            memory_limit: false,
            cpu_limit: None,
        },
        stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall)),
    ]);
    b.expect(SessionVerdict::WallDeadline);
}
#[test]
fn ordering_rechecks_the_full_closure_chain_and_preserves_the_record() {
    use crate::supervisor::session::order_wakeup;
    let mut completed = normal();
    completed.close();
    let delivered: Vec<_> = completed
        .events
        .iter()
        .rev()
        .map(|e| e.fact.clone())
        .collect();
    let first = order_wakeup(&[], delivered.clone(), JudgeProfile::Testlib).unwrap();
    assert_eq!(
        order_wakeup(&[], delivered, JudgeProfile::Testlib).unwrap(),
        first
    );
    let mut b = RecordBuilder::empty(InteractiveChecking::Interactor);
    b.wakeup(first);
    b.expect(SessionVerdict::Passed);
    let snapshot = b.events.clone();
    assert_eq!(
        order_wakeup(
            &b.events,
            vec![Fact::CleanupResult {
                role: Role::Checker,
                cleanup: Cleanup::Confirmed,
            }],
            JudgeProfile::Testlib,
        ),
        Err("missing fact prerequisite")
    );
    assert_eq!(b.events, snapshot);
}

#[test]
fn ordering_waits_for_refused_role_closure_and_skip_causes() {
    use crate::supervisor::session::order_wakeup;
    for cancel in [false, true] {
        let skipped = Fact::CheckerSkipped {
            reason: if cancel {
                CheckerSkipReason::Cancelled
            } else {
                CheckerSkipReason::NotEligible
            },
        };
        let failures = [Some(StartFailureKind::Worker); 2];
        let mut b = RecordBuilder::start_decisions(InteractiveChecking::Checker, failures, cancel);
        b.close();
        let delivered = b.events.iter().rev().map(|e| e.fact.clone()).collect();
        let ordered = order_wakeup(&[], delivered, JudgeProfile::Testlib).unwrap();
        let skip = ordered.iter().position(|f| *f == skipped).unwrap();
        for (index, fact) in ordered.iter().enumerate() {
            if matches!(fact, Fact::NotStarted { .. })
                || (cancel && matches!(fact, Fact::CancelRequested))
                || (!cancel && matches!(fact, Fact::Infrastructure { .. }))
            {
                assert!(index < skip);
            }
        }
    }
}

#[test]
fn j_r40() {
    let mut b = normal();
    b.wakeup(vec![
        stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall)),
        Fact::RootExited {
            role: Role::S,
            status: Termination::Exited { code: 0 },
            provenance: Provenance::Natural,
            memory_limit: false,
            cpu_limit: None,
        },
    ]);
    assert!(!b.has(|f| matches!(f, Fact::StopRequested { role: Role::S, .. })));
    b.expect(SessionVerdict::Passed);
}
#[test]
fn j_r41() {
    let mut b = normal();
    b.wakeup(vec![
        stopped(Role::S, StopCause::OwnLimit(OwnLimit::DialogueOutput)),
        stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall)),
    ]);
    b.expect(SessionVerdict::WallDeadline);
    assert!(!b.has(|f| matches!(
        f,
        Fact::StopRequested {
            cause: StopCause::OwnLimit(OwnLimit::DialogueOutput),
            ..
        }
    )));
}
#[test]
fn j_r42() {
    let mut b = normal();
    assert_policy_error(&b);
    b.close();
    let expected = SessionReduction {
        verdict: SessionVerdict::Passed,
        decided_by: SessionDecision::Authority { fact: 7 },
        sigpipe_normalised: false,
    };
    for _ in 0..20 {
        assert_eq!(b.reduction(), expected);
    }
    assert_eq!(expected.verdict, SessionVerdict::Passed);
}

fn decisive_row(row: u8) {
    let mut b = normal();
    let expected = match row {
        43 => {
            b.wakeup(vec![stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall))]);
            SessionVerdict::WallDeadline
        }
        44 => {
            b.wakeup(vec![stopped(
                Role::S,
                StopCause::OwnLimit(OwnLimit::DialogueOutput),
            )]);
            SessionVerdict::OutputBudget
        }
        45 => {
            b.finish_role(Role::I, passed());
            b.wakeup(vec![stopped(Role::S, StopCause::PeerAllowanceExpired)]);
            SessionVerdict::WallDeadline
        }
        46 => {
            b.exit(Role::S, signal(9));
            SessionVerdict::RuntimeError
        }
        47 => {
            b.wakeup(vec![stopped(
                Role::I,
                StopCause::OwnLimit(OwnLimit::DialogueOutput),
            )]);
            SessionVerdict::CheckerFailed {
                class: JudgeFailClass::Crashed,
                role: JudgeRole::Interactor,
                reason: JudgeReason::DialogueOutput,
            }
        }
        48 => {
            b.exit(Role::I, signal(9));
            SessionVerdict::CheckerFailed {
                class: JudgeFailClass::Crashed,
                role: JudgeRole::Interactor,
                reason: JudgeReason::Signal,
            }
        }
        49 => {
            b.wakeup(vec![stopped(Role::S, StopCause::SessionLimit)]);
            SessionVerdict::SessionLimit
        }
        50 => {
            b.wakeup(vec![stopped(Role::I, StopCause::Idle)]);
            SessionVerdict::Idle
        }
        51 => {
            b.finish_role(
                Role::I,
                ValidationResult::Failed {
                    class: JudgeFailClass::DeclaredFail,
                    reason: JudgeReason::DeclaredFail,
                },
            );
            SessionVerdict::CheckerFailed {
                class: JudgeFailClass::DeclaredFail,
                role: JudgeRole::Interactor,
                reason: JudgeReason::DeclaredFail,
            }
        }
        52 => {
            b.exit(Role::I, Termination::Exited { code: 0 });
            b.cleanup(Role::I, unverified());
            unchecked()
        }
        53 => {
            b.finish_role(Role::I, rejected());
            wa()
        }
        _ => unreachable!(),
    };
    b.expect(expected);
    assert!(matches!(
        b.reduction().decided_by,
        SessionDecision::Decisive { .. }
    ));
}
#[test]
fn j_r43() {
    decisive_row(43);
}
#[test]
fn j_r44() {
    decisive_row(44);
}
#[test]
fn j_r45() {
    decisive_row(45);
}
#[test]
fn j_r46() {
    decisive_row(46);
}
#[test]
fn j_r47() {
    decisive_row(47);
}
#[test]
fn j_r48() {
    decisive_row(48);
}
#[test]
fn j_r49() {
    decisive_row(49);
}
#[test]
fn j_r50() {
    decisive_row(50);
}
#[test]
fn j_r51() {
    decisive_row(51);
}
#[test]
fn j_r52() {
    decisive_row(52);
}
#[test]
fn j_r53() {
    decisive_row(53);
}

#[test]
fn j_r54() {
    let mut b = normal();
    b.wakeup(vec![
        stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall)),
        stopped(Role::I, StopCause::Teardown(Teardown::PeerDecided)),
    ]);
    b.expect(SessionVerdict::WallDeadline);
    let teardown = b
        .events
        .iter()
        .find(|e| {
            matches!(
                e.fact,
                Fact::StopRequested {
                    cause: StopCause::Teardown(_),
                    ..
                }
            )
        })
        .unwrap();
    assert_eq!(decisive(teardown, &b.events, b.authority), None);
}
#[test]
fn j_r55() {
    let mut b = normal();
    b.exit(Role::I, signal(9));
    b.close();
    let event = b
        .events
        .iter()
        .find(|e| {
            matches!(
                e.fact,
                Fact::ValidationDone {
                    outcome: ValidationResult::NotRead,
                    ..
                }
            )
        })
        .unwrap();
    assert_eq!(decisive(event, &b.events, b.authority), None);
    expect_crashed(&mut b, JudgeRole::Interactor, JudgeReason::Signal);
}
#[test]
fn j_r56() {
    for outcome in [passed(), scored()] {
        let mut b = normal();
        b.points();
        b.finish_role(Role::I, outcome);
        b.close();
        let event = b
            .events
            .iter()
            .find(|e| matches!(e.fact, Fact::ValidationDone { .. }))
            .unwrap();
        assert_eq!(decisive(event, &b.events, b.authority), None);
        b.events
            .retain(|e| !matches!(e.fact, Fact::AuthorityComplete { .. }));
        b.reindex();
        assert_policy_error(&b);
    }
}
#[test]
fn j_r57() {
    let mut b = RecordBuilder::empty(InteractiveChecking::Interactor);
    b.wakeup(vec![
        not_started(Role::S, StartFailureKind::CancelledBeforeStart),
        Fact::CancelRequested,
        not_started(Role::I, StartFailureKind::CancelledBeforeStart),
    ]);
    b.expect(SessionVerdict::Cancelled);
    for event in &b.events {
        assert_eq!(decisive(event, &b.events, b.authority), None);
    }
}
#[test]
fn j_r58() {
    let mut b = checker();
    b.finish_role(Role::I, rejected());
    b.expect(wa());
    let event = b
        .events
        .iter()
        .find(|e| matches!(e.fact, Fact::CheckerSkipped { .. }))
        .unwrap();
    assert_eq!(decisive(event, &b.events, b.authority), None);
}
#[test]
fn j_r59() {
    let mut b = normal();
    b.exit(Role::S, Termination::Exited { code: 42 });
    b.exit(Role::I, signal(9));
    b.expect(SessionVerdict::RuntimeError);
    assert_eq!(
        b.reduction().decided_by,
        SessionDecision::Decisive {
            fact: b.events[exit_index(&b, Role::S)].obs_seq as u32
        }
    );
}

fn mutation(row: u8) {
    let mut b = if row == 61 { checker() } else { normal() };
    b.close();
    match row {
        60 => {
            b.events
                .retain(|e| !matches!(e.fact, Fact::CleanupResult { role: Role::S, .. }));
            b.reindex();
        }
        61 => {
            let event = b
                .events
                .iter_mut()
                .find(|e| {
                    matches!(
                        e.fact,
                        Fact::Started {
                            role: Role::Checker
                        }
                    )
                })
                .unwrap();
            event.fact = Fact::CheckerSkipped {
                reason: CheckerSkipReason::NotEligible,
            };
        }
        62 => {
            let event = b
                .events
                .iter_mut()
                .find(|e| matches!(e.fact, Fact::ValidationDone { .. }))
                .unwrap();
            event.fact = Fact::ValidationDone {
                role: Role::I,
                outcome: ValidationResult::Unverified,
            };
        }
        63 => {
            b.events
                .retain(|e| !matches!(e.fact, Fact::AuthorityComplete { .. }));
            b.reindex();
        }
        64 => {
            b = normal();
            b.wakeup(vec![
                stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall)),
                stopped(Role::I, StopCause::OwnLimit(OwnLimit::Wall)),
            ]);
            b.close();
            let index = exit_index(&b, Role::I);
            if let Fact::RootExited { provenance, .. } = &mut b.events[index].fact {
                *provenance = Provenance::Stopped(2); // S's stop, not I's.
            }
        }
        65 => {
            b = RecordBuilder::empty(InteractiveChecking::Interactor);
            b.wakeup(vec![
                Fact::CancelRequested,
                not_started(Role::S, StartFailureKind::CancelledBeforeStart),
                not_started(Role::I, StartFailureKind::CancelledBeforeStart),
            ]);
            b.events.remove(0);
            b.reindex();
        }
        66 => {
            b = normal();
            b.wakeup(vec![
                stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall)),
                stopped(Role::I, StopCause::Idle),
            ]);
            b.close();
            let pos = b.events[2].decision_pos;
            b.events[3].decision_pos = pos;
        }
        67 => {
            while b.events.len() < 18 {
                let seq = b.events.len() as u64;
                b.events.push(Event {
                    obs_seq: seq,
                    decision_pos: seq,
                    fact: Fact::CancelRequested,
                });
            }
        }
        _ => unreachable!(),
    }
    assert_policy_error(&b);
}
#[test]
fn j_r60() {
    mutation(60);
}
#[test]
fn j_r61() {
    mutation(61);
}
#[test]
fn j_r62() {
    mutation(62);
}
#[test]
fn j_r63() {
    mutation(63);
}
#[test]
fn j_r64() {
    mutation(64);
}
#[test]
fn j_r65() {
    mutation(65);
}
#[test]
fn j_r66() {
    mutation(66);
}
#[test]
fn j_r67() {
    mutation(67);
}
#[test]
fn j_r68() {
    let mut b = normal();
    b.wakeup(vec![stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall))]);
    b.wakeup(vec![infrastructure(InfrastructureKind::Transport)]);
    b.expect(SessionVerdict::Infrastructure);
    assert!(matches!(
        b.reduction().decided_by,
        SessionDecision::Infrastructure { fact: 3 }
    ));
}
#[test]
fn j_r69() {
    let mut b = normal();
    b.exit(Role::I, Termination::Exited { code: 1 });
    b.exit(Role::S, signal(9));
    b.finish_role(Role::I, rejected());
    b.expect(wa());
    let mut b = normal();
    b.exit(Role::S, signal(9));
    b.finish_role(Role::I, rejected());
    b.expect(SessionVerdict::RuntimeError);
}
#[test]
fn j_r70() {
    for cancel_first in [false, true] {
        let mut b = normal();
        if cancel_first {
            b.wakeup(vec![Fact::CancelRequested]);
        }
        b.wakeup(vec![stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall))]);
        if !cancel_first {
            b.wakeup(vec![Fact::CancelRequested]);
        }
        b.expect(if cancel_first {
            SessionVerdict::Cancelled
        } else {
            SessionVerdict::WallDeadline
        });
    }
}
#[test]
fn j_r71() {
    for (outcome, expected) in [
        (passed(), SessionVerdict::Passed),
        (
            rejected(),
            SessionVerdict::Rejected {
                fail: JudgeFail::WrongAnswer,
                role: JudgeRole::Checker,
            },
        ),
        (
            ValidationResult::Ok(AuthorityResult::Failed {
                kind: JudgeFail::PresentationError,
            }),
            SessionVerdict::Rejected {
                fail: JudgeFail::PresentationError,
                role: JudgeRole::Checker,
            },
        ),
        (
            scored(),
            SessionVerdict::Scored {
                raw: Score::parse("12.5").unwrap(),
                scale: Score::parse("100").unwrap(),
                role: JudgeRole::Checker,
            },
        ),
    ] {
        let mut b = checker();
        b.points();
        b.checker_result = outcome;
        b.expect(expected);
        assert!(matches!(
            b.reduction().decided_by,
            SessionDecision::Authority { .. }
        ));
    }
}

fn coverage(row: u8) {
    let mut b = normal();
    let expected = match row {
        72 => {
            b.wakeup(vec![stopped(Role::I, StopCause::OwnLimit(OwnLimit::Wall))]);
            SessionVerdict::CheckerFailed {
                class: JudgeFailClass::Crashed,
                role: JudgeRole::Interactor,
                reason: JudgeReason::WallDeadline,
            }
        }
        73 => {
            b.wakeup(vec![stopped(
                Role::S,
                StopCause::OwnLimit(OwnLimit::DialogueOutput),
            )]);
            b.finish_role(Role::I, passed());
            SessionVerdict::OutputBudget
        }
        74 => {
            b.wakeup(vec![
                stopped(Role::S, StopCause::OwnLimit(OwnLimit::DialogueOutput)),
                stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall)),
            ]);
            SessionVerdict::WallDeadline
        }
        75 => {
            b.exit(Role::S, Termination::Exited { code: 1 });
            b.wakeup(vec![stopped(
                Role::I,
                StopCause::Teardown(Teardown::PeerDecided),
            )]);
            SessionVerdict::RuntimeError
        }
        76 => {
            b.finish_role(Role::S, passed());
            b.wakeup(vec![stopped(Role::I, StopCause::PeerAllowanceExpired)]);
            SessionVerdict::CheckerFailed {
                class: JudgeFailClass::Crashed,
                role: JudgeRole::Interactor,
                reason: JudgeReason::PeerAllowanceExpired,
            }
        }
        77 => {
            b = checker();
            b.checker_result = rejected();
            SessionVerdict::Rejected {
                fail: JudgeFail::WrongAnswer,
                role: JudgeRole::Checker,
            }
        }
        78 => {
            b = checker();
            b.finish_role(Role::S, passed());
            b.finish_role(Role::I, passed());
            b.decide_checker();
            b.wakeup(vec![stopped(
                Role::Checker,
                StopCause::OwnLimit(OwnLimit::Wall),
            )]);
            SessionVerdict::CheckerFailed {
                class: JudgeFailClass::Crashed,
                role: JudgeRole::Checker,
                reason: JudgeReason::WallDeadline,
            }
        }
        79 => {
            b = checker();
            b.finish_role(Role::S, passed());
            b.finish_role(Role::I, passed());
            b.wakeup(vec![not_started(
                Role::Checker,
                StartFailureKind::CreateFailed,
            )]);
            SessionVerdict::Infrastructure
        }
        80 => {
            b = checker();
            b.finish_role(Role::I, rejected());
            wa()
        }
        81 => {
            b.wakeup(vec![Fact::CancelRequested]);
            b.wakeup(vec![stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall))]);
            SessionVerdict::Cancelled
        }
        82 => {
            b = checker();
            b.finish_role(Role::S, passed());
            b.finish_role(Role::I, passed());
            b.wakeup(vec![Fact::CancelRequested]);
            SessionVerdict::Cancelled
        }
        83 => {
            b.points();
            b.finish_role(Role::I, scored());
            b.exit(Role::S, signal(9));
            SessionVerdict::RuntimeError
        }
        84 => {
            b.authority.early_reader_close = true;
            b.finish_role(Role::I, passed());
            b.exit(Role::S, signal(13));
            SessionVerdict::Passed
        }
        85 => {
            b.wakeup(vec![
                stopped(Role::S, StopCause::Idle),
                stopped(Role::I, StopCause::Idle),
            ]);
            SessionVerdict::Idle
        }
        86 => {
            b.wakeup(vec![stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall))]);
            b.finish_role(Role::I, rejected());
            SessionVerdict::WallDeadline
        }
        87 => {
            b.exit(Role::S, signal(9));
            b.finish_role(Role::I, rejected());
            SessionVerdict::RuntimeError
        }
        88 => {
            b.authority.early_reader_close = true;
            b.finish_role(Role::I, rejected());
            b.exit(Role::S, signal(13));
            wa()
        }
        89 => {
            b = RecordBuilder::empty(InteractiveChecking::Interactor);
            b.wakeup(vec![
                Fact::Started { role: Role::S },
                not_started(Role::I, StartFailureKind::CreateFailed),
            ]);
            SessionVerdict::Infrastructure
        }
        90 => {
            b.exit(Role::I, signal(9));
            b.cleanup(Role::I, unverified());
            SessionVerdict::CheckerFailed {
                class: JudgeFailClass::Crashed,
                role: JudgeRole::Interactor,
                reason: JudgeReason::Signal,
            }
        }
        91 => {
            b.exit(Role::I, Termination::Exited { code: 0 });
            b.cleanup(Role::I, unverified());
            unchecked()
        }
        92 => {
            b = checker();
            b.finish_role(Role::S, passed());
            b.finish_role(Role::I, passed());
            b.decide_checker();
            b.wakeup(vec![
                Fact::CancelRequested,
                stopped(Role::Checker, StopCause::Teardown(Teardown::Cancel)),
            ]);
            SessionVerdict::Cancelled
        }
        93 => {
            b = checker();
            b.checker_result = rejected();
            b.close();
            b.wakeup(vec![Fact::CancelRequested]);
            SessionVerdict::Rejected {
                fail: JudgeFail::WrongAnswer,
                role: JudgeRole::Checker,
            }
        }
        94 => {
            b.finish_role(Role::I, passed());
            b.wakeup(vec![
                Fact::CancelRequested,
                stopped(Role::S, StopCause::Teardown(Teardown::Cancel)),
            ]);
            SessionVerdict::Cancelled
        }
        95 => {
            b.finish_role(
                Role::I,
                ValidationResult::Failed {
                    class: JudgeFailClass::ReportInvalid,
                    reason: JudgeReason::Disagreement,
                },
            );
            SessionVerdict::CheckerFailed {
                class: JudgeFailClass::ReportInvalid,
                role: JudgeRole::Interactor,
                reason: JudgeReason::Disagreement,
            }
        }
        96 => {
            b = checker();
            b.checker_result = ValidationResult::Failed {
                class: JudgeFailClass::DeclaredFail,
                reason: JudgeReason::DeclaredFail,
            };
            SessionVerdict::CheckerFailed {
                class: JudgeFailClass::DeclaredFail,
                role: JudgeRole::Checker,
                reason: JudgeReason::DeclaredFail,
            }
        }
        _ => unreachable!(),
    };
    b.expect(expected);
    if row == 84 {
        assert!(b.reduction().sigpipe_normalised);
    }
    if matches!(row, 80 | 82) {
        assert!(b.has(|f| matches!(f, Fact::CheckerSkipped { .. })));
    }
}
#[test]
fn j_r72() {
    coverage(72);
}
#[test]
fn j_r73() {
    coverage(73);
}
#[test]
fn j_r74() {
    coverage(74);
}
#[test]
fn j_r75() {
    coverage(75);
}
#[test]
fn j_r76() {
    coverage(76);
}
#[test]
fn j_r77() {
    coverage(77);
}
#[test]
fn j_r78() {
    coverage(78);
}
#[test]
fn j_r79() {
    coverage(79);
}
#[test]
fn j_r80() {
    coverage(80);
}
#[test]
fn j_r81() {
    coverage(81);
}
#[test]
fn j_r82() {
    coverage(82);
}
#[test]
fn j_r83() {
    coverage(83);
}
#[test]
fn j_r84() {
    coverage(84);
}
#[test]
fn j_r85() {
    coverage(85);
}
#[test]
fn j_r86() {
    coverage(86);
}
#[test]
fn j_r87() {
    coverage(87);
}
#[test]
fn j_r88() {
    coverage(88);
}
#[test]
fn j_r89() {
    coverage(89);
}
#[test]
fn j_r90() {
    coverage(90);
}
#[test]
fn j_r91() {
    coverage(91);
}
#[test]
fn j_r92() {
    coverage(92);
}
#[test]
fn j_r93() {
    coverage(93);
}
#[test]
fn j_r94() {
    coverage(94);
}
#[test]
fn j_r95() {
    coverage(95);
}
#[test]
fn j_r96() {
    coverage(96);
}

fn cancellation(mode: InteractiveChecking, phase: u8) {
    let mut b = RecordBuilder::new(mode);
    let expected = match phase {
        0 => {
            b.wakeup(vec![Fact::CancelRequested]);
            b.wakeup(vec![stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall))]);
            SessionVerdict::Cancelled
        }
        1 => {
            b.wakeup(vec![stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall))]);
            b.wakeup(vec![Fact::CancelRequested]);
            SessionVerdict::WallDeadline
        }
        2 => {
            b.finish_role(Role::I, passed());
            if mode != InteractiveChecking::Interactor {
                b.finish_role(Role::S, passed());
                b.decide_checker();
            }
            b.wakeup(vec![Fact::CancelRequested]);
            SessionVerdict::Cancelled
        }
        3 => {
            b.finish_role(Role::S, passed());
            let judge = if mode == InteractiveChecking::Interactor {
                Role::I
            } else {
                b.finish_role(Role::I, passed());
                b.decide_checker();
                Role::Checker
            };
            b.exit(judge, Termination::Exited { code: 0 });
            b.wakeup(vec![Fact::CancelRequested]);
            b.cleanup(judge, Cleanup::Confirmed);
            b.validate(judge, passed());
            let cancel = b
                .events
                .iter()
                .find(|e| matches!(e.fact, Fact::CancelRequested))
                .unwrap();
            let complete = b
                .events
                .iter()
                .find(|e| matches!(e.fact, Fact::AuthorityComplete { .. }))
                .unwrap();
            assert!(complete.obs_seq > cancel.obs_seq);
            assert!(complete.decision_pos < cancel.decision_pos);
            SessionVerdict::Passed
        }
        4 => {
            b.close();
            b.wakeup(vec![Fact::CancelRequested]);
            SessionVerdict::Passed
        }
        _ => unreachable!(),
    };
    b.expect(expected);
}
#[test]
fn j_r97() {
    cancellation(InteractiveChecking::Interactor, 0);
}
#[test]
fn j_r98() {
    cancellation(InteractiveChecking::Interactor, 1);
}
#[test]
fn j_r99() {
    cancellation(InteractiveChecking::Interactor, 2);
}
#[test]
fn j_r100() {
    cancellation(InteractiveChecking::Interactor, 3);
}
#[test]
fn j_r105() {
    cancellation(InteractiveChecking::Checker, 3);
}
#[test]
fn j_r110() {
    cancellation(InteractiveChecking::InteractorChecker, 3);
}
#[test]
fn j_r101() {
    cancellation(InteractiveChecking::Interactor, 4);
}
#[test]
fn j_r102() {
    cancellation(InteractiveChecking::Checker, 0);
}
#[test]
fn j_r103() {
    cancellation(InteractiveChecking::Checker, 1);
}
#[test]
fn j_r104() {
    cancellation(InteractiveChecking::Checker, 2);
}
#[test]
fn j_r106() {
    cancellation(InteractiveChecking::Checker, 4);
}
#[test]
fn j_r107() {
    cancellation(InteractiveChecking::InteractorChecker, 0);
}
#[test]
fn j_r108() {
    cancellation(InteractiveChecking::InteractorChecker, 1);
}
#[test]
fn j_r109() {
    cancellation(InteractiveChecking::InteractorChecker, 2);
}
#[test]
fn j_r111() {
    cancellation(InteractiveChecking::InteractorChecker, 4);
}

fn validation_failure(class: JudgeFailClass, reason: JudgeReason) {
    let mut b = normal();
    if class == JudgeFailClass::ProtocolUnsupported && reason == JudgeReason::ExitUnsupported {
        b.exit(Role::I, Termination::Exited { code: 42 });
    }
    b.finish_role(Role::I, ValidationResult::Failed { class, reason });
    b.expect(SessionVerdict::CheckerFailed {
        class,
        role: JudgeRole::Interactor,
        reason,
    });
}
#[test]
fn j_r112() {
    validation_failure(JudgeFailClass::DeclaredFail, JudgeReason::DeclaredFail);
}
#[test]
fn j_r113() {
    validation_failure(
        JudgeFailClass::ProtocolUnsupported,
        JudgeReason::ExitUnsupported,
    );
}
#[test]
fn j_r114() {
    validation_failure(JudgeFailClass::ReportInvalid, JudgeReason::ReportMalformed);
}
#[test]
fn j_r115() {
    validation_failure(JudgeFailClass::ArtefactInvalid, JudgeReason::ToutMissing);
}
#[test]
fn j_r116() {
    let mut b = normal();
    b.exit(Role::I, signal(9));
    expect_crashed(&mut b, JudgeRole::Interactor, JudgeReason::Signal);
}
// J-R117 is exercised through B5 in report::batch_tests::j_r117, before admission.
#[test]
fn j_r118() {
    let mut b = normal();
    b.finish_role(Role::I, scored());
    b.expect(SessionVerdict::CheckerFailed {
        class: JudgeFailClass::ProtocolUnsupported,
        role: JudgeRole::Interactor,
        reason: JudgeReason::OutcomeUnsupported,
    });
    assert!(!b.has(|f| matches!(f, Fact::AuthorityComplete { .. })));
}
#[test]
fn j_r119() {
    for mode in [
        InteractiveChecking::Checker,
        InteractiveChecking::InteractorChecker,
    ] {
        let mut b = RecordBuilder::new(mode);
        b.points();
        b.finish_role(Role::I, scored());
        b.expect(SessionVerdict::CheckerFailed {
            class: JudgeFailClass::ProtocolUnsupported,
            role: JudgeRole::Interactor,
            reason: JudgeReason::OutsideAuthority,
        });
        let exit = b.events[exit_index(&b, Role::I)].obs_seq;
        let event = b
            .events
            .iter()
            .find(|e| matches!(e.fact, Fact::ValidationDone { role: Role::I, .. }))
            .unwrap();
        assert_eq!(event.decision_pos, exit);
        assert_eq!(
            b.reduction().decided_by,
            SessionDecision::Decisive {
                fact: event.obs_seq as u32
            }
        );
    }
}

#[test]
fn never_started_pair_roles_close_without_cleanup_or_validation() {
    for mode in [
        InteractiveChecking::Interactor,
        InteractiveChecking::Checker,
        InteractiveChecking::InteractorChecker,
    ] {
        for failed_role in [Role::S, Role::I] {
            for kind in [
                StartFailureKind::Worker,
                StartFailureKind::CancelledBeforeStart,
            ] {
                for cancel in [false, true] {
                    if kind == StartFailureKind::CancelledBeforeStart && !cancel {
                        continue;
                    }
                    let mut failures = [None; 2];
                    failures[failed_role as usize] = Some(kind);
                    let mut b = RecordBuilder::start_decisions(mode, failures, cancel);
                    b.expect(if kind == StartFailureKind::CancelledBeforeStart {
                        SessionVerdict::Cancelled
                    } else {
                        SessionVerdict::Infrastructure
                    });
                    assert!(!b.has(|f| matches!(f,
                        Fact::RootExited { role, .. } | Fact::CleanupResult { role, .. }
                            | Fact::ValidationDone { role, .. } if *role == failed_role)));
                    if mode != InteractiveChecking::Interactor {
                        assert!(b.has(|f| matches!(f, Fact::CheckerSkipped { reason }
                            if *reason == if cancel { CheckerSkipReason::Cancelled } else { CheckerSkipReason::NotEligible })));
                    }
                }
            }
        }
    }
}

/// All shuffles of per-role chains; the role's internal order is preserved.
/// No random choices, OS scheduling, process execution or clock is involved.
fn interleavings(remaining: [u8; 3], prefix: &mut Vec<usize>, all: &mut Vec<Vec<usize>>) {
    if remaining == [0; 3] {
        all.push(prefix.clone());
        return;
    }
    for (role, count) in remaining.iter().enumerate() {
        if *count == 0 {
            continue;
        }
        let mut rest = remaining;
        rest[role] -= 1;
        prefix.push(role);
        interleavings(rest, prefix, all);
        let _ = prefix.pop();
    }
}

fn model_records() -> Vec<(RecordBuilder, SessionVerdict)> {
    let mut records = Vec::new();
    for with_cancel in [false, true] {
        let mut schedules = Vec::new();
        interleavings(
            [2, 3, u8::from(with_cancel)],
            &mut Vec::new(),
            &mut schedules,
        );
        assert_eq!(schedules.len(), if with_cancel { 60 } else { 10 });
        for mode in [
            InteractiveChecking::Interactor,
            InteractiveChecking::Checker,
            InteractiveChecking::InteractorChecker,
        ] {
            for outcome in 0..6 {
                for solution_code in [0, 42] {
                    for schedule in &schedules {
                        let mut b = RecordBuilder::new(mode);
                        if outcome == 2 {
                            b.points();
                        }
                        let requested = match outcome {
                            1 => rejected(),
                            2 => scored(),
                            5 => ValidationResult::NotRead,
                            _ => passed(),
                        };
                        let i_status = match outcome {
                            1 => Termination::Exited { code: 1 },
                            2 => Termination::Exited { code: 7 },
                            4 => signal(9),
                            _ => Termination::Exited { code: 0 },
                        };
                        let mut next = [0; 2];
                        for &role in schedule {
                            match role {
                                0 => {
                                    if next[0] == 0 {
                                        b.exit(
                                            Role::S,
                                            Termination::Exited {
                                                code: solution_code,
                                            },
                                        );
                                    } else {
                                        b.cleanup(Role::S, Cleanup::Confirmed);
                                    }
                                    next[0] += 1;
                                }
                                1 => {
                                    match next[1] {
                                        0 => b.exit(Role::I, i_status),
                                        1 => b.cleanup(
                                            Role::I,
                                            if outcome == 3 {
                                                unverified()
                                            } else {
                                                Cleanup::Confirmed
                                            },
                                        ),
                                        2 => b.validate(Role::I, requested.clone()),
                                        _ => unreachable!(),
                                    }
                                    next[1] += 1;
                                }
                                2 => b.wakeup(vec![Fact::CancelRequested]),
                                _ => unreachable!(),
                            }
                        }
                        // Independent verdict oracle from the scenario and
                        // schedule, without calling any reducer helpers.
                        let s_exit = schedule.iter().position(|&role| role == 0).unwrap();
                        let i_exit = schedule.iter().position(|&role| role == 1).unwrap();
                        let mut expected = match outcome {
                            0 => SessionVerdict::Passed,
                            1 => SessionVerdict::Rejected {
                                fail: JudgeFail::WrongAnswer,
                                role: JudgeRole::Interactor,
                            },
                            2 if mode == InteractiveChecking::Interactor => {
                                SessionVerdict::Scored {
                                    raw: Score::parse("12.5").unwrap(),
                                    scale: Score::parse("100").unwrap(),
                                    role: JudgeRole::Interactor,
                                }
                            }
                            2 => SessionVerdict::CheckerFailed {
                                class: JudgeFailClass::ProtocolUnsupported,
                                role: JudgeRole::Interactor,
                                reason: JudgeReason::OutsideAuthority,
                            },
                            3 => SessionVerdict::Unchecked {
                                reason: SessionUnchecked::CheckingUnverified,
                            },
                            4 => SessionVerdict::CheckerFailed {
                                class: JudgeFailClass::Crashed,
                                role: JudgeRole::Interactor,
                                reason: JudgeReason::Signal,
                            },
                            5 => SessionVerdict::Infrastructure,
                            _ => unreachable!(),
                        };
                        let i_decisive = matches!(outcome, 1 | 3 | 4)
                            || (outcome == 2 && mode != InteractiveChecking::Interactor);
                        let decision = if solution_code != 0 && (!i_decisive || s_exit < i_exit) {
                            expected = SessionVerdict::RuntimeError;
                            Some(s_exit)
                        } else if i_decisive {
                            Some(i_exit)
                        } else {
                            None
                        };
                        if let Some(cancel) = schedule.iter().position(|&role| role == 2) {
                            let cancelled = match decision {
                                Some(pos) => cancel < pos,
                                None => {
                                    mode != InteractiveChecking::Interactor
                                        || s_exit > cancel
                                        || i_exit > cancel
                                }
                            };
                            if cancelled {
                                expected = SessionVerdict::Cancelled;
                            }
                        }
                        if outcome == 5 {
                            expected = SessionVerdict::Infrastructure;
                        }
                        b.close();
                        records.push((b, expected));
                    }
                }
            }
        }
    }
    assert_eq!(records.len(), 2520);
    // After admission refusal, all shuffles of any surviving role's closure
    // and cancellation. Refused roles get no validation or cleanup.
    for mode in [
        InteractiveChecking::Interactor,
        InteractiveChecking::Checker,
        InteractiveChecking::InteractorChecker,
    ] {
        for failures in [
            [Some(StartFailureKind::Worker), None],
            [None, Some(StartFailureKind::Worker)],
            [Some(StartFailureKind::Worker); 2],
            [Some(StartFailureKind::CancelledBeforeStart), None],
            [None, Some(StartFailureKind::CancelledBeforeStart)],
            [Some(StartFailureKind::CancelledBeforeStart); 2],
        ] {
            for with_cancel in [false, true] {
                if !with_cancel && failures.contains(&Some(StartFailureKind::CancelledBeforeStart))
                {
                    continue;
                }
                let mut schedules = Vec::new();
                interleavings(
                    [
                        if failures[0].is_none() { 2 } else { 0 },
                        if failures[1].is_none() { 3 } else { 0 },
                        u8::from(with_cancel),
                    ],
                    &mut Vec::new(),
                    &mut schedules,
                );
                for schedule in schedules {
                    let cancel_at_start =
                        failures.contains(&Some(StartFailureKind::CancelledBeforeStart));
                    let mut b = RecordBuilder::start_decisions(mode, failures, cancel_at_start);
                    let mut next = [0; 2];
                    for role in schedule {
                        match role {
                            0 | 1 => {
                                let actual = if role == 0 { Role::S } else { Role::I };
                                match next[role] {
                                    0 => b.exit(actual, Termination::Exited { code: 0 }),
                                    1 => b.cleanup(actual, Cleanup::Confirmed),
                                    2 => b.validate(actual, passed()),
                                    _ => unreachable!(),
                                }
                                next[role] += 1;
                            }
                            2 => b.wakeup(vec![Fact::CancelRequested]),
                            _ => unreachable!(),
                        }
                    }
                    let expected = if cancel_at_start {
                        SessionVerdict::Cancelled
                    } else {
                        SessionVerdict::Infrastructure
                    };
                    b.close();
                    records.push((b, expected));
                }
            }
        }
    }
    assert_eq!(records.len(), 2577);
    records
}

#[test]
fn j_r120() {
    for (mut b, expected) in model_records()
        .into_iter()
        .filter(|(b, _)| b.authority.checking == InteractiveChecking::Checker)
    {
        assert_eq!(b.reduction().verdict, expected);
        b.authority.checking = InteractiveChecking::InteractorChecker;
        assert_eq!(b.reduction().verdict, expected);
    }
}
#[test]
fn j_r121() {
    for (b, expected) in model_records() {
        let result = b.reduction();
        assert_eq!(result.verdict, expected, "{result:?}\n{:#?}", b.events);
        assert_ne!(
            result.verdict,
            SessionVerdict::InternalPolicyError,
            "{result:?}\n{:#?}",
            b.events
        );
        assert!(!matches!(
            result.decided_by,
            SessionDecision::Invariant { .. }
        ));
    }
}
#[test]
fn j_r122() {
    for (mut b, _) in model_records() {
        // Exactly one invariant changes: an ordinary fact's attributed position.
        // Observation order, prerequisites and payloads stay intact.
        b.events[0].decision_pos = 1000;
        assert_eq!(
            b.reduction().decided_by,
            SessionDecision::Invariant {
                rule: "decision_position".into()
            }
        );
    }
}
#[test]
fn j_r123() {
    for (mut b, _) in model_records() {
        if matches!(
            b.reduction().verdict,
            SessionVerdict::Passed | SessionVerdict::Scored { .. }
        ) {
            assert!(b.has(|f| matches!(f, Fact::AuthorityComplete { .. })));
        }
        b.events
            .retain(|e| !matches!(e.fact, Fact::AuthorityComplete { .. }));
        b.reindex();
        assert!(!matches!(
            b.reduction().verdict,
            SessionVerdict::Passed | SessionVerdict::Scored { .. }
        ));
    }
}
#[test]
fn j_r124() {
    for (b, _) in model_records() {
        assert!(b.events.len() <= 17);
        let mut bytes = 2 + b.events.len().saturating_sub(1);
        for event in &b.events {
            bytes += crate::report::wire::encode_session_fact(event)
                .unwrap()
                .len();
        }
        assert!(bytes <= 13_074);
        assert!(bytes <= 16 * 1024);
    }
}
#[test]
fn j_r125() {
    for (b, _) in model_records() {
        assert!(
            !serde_json::to_string(&b.reduction().verdict)
                .unwrap()
                .contains("checking_interrupted")
        );
    }
}
#[test]
fn j_r126() {
    let mut b = normal();
    b.exit(Role::I, Termination::Exited { code: 0 });
    b.cleanup(Role::I, Cleanup::Confirmed);
    b.validate(Role::I, ValidationResult::NotRead);
    b.expect(SessionVerdict::Infrastructure);
    let validation = b
        .events
        .iter()
        .position(|e| matches!(e.fact, Fact::ValidationDone { .. }))
        .unwrap();
    let infra = b
        .events
        .iter()
        .position(|e| matches!(e.fact, Fact::Infrastructure { .. }))
        .unwrap();
    assert!(validation < infra);
    let mut no_infra = b.clone();
    no_infra.events.remove(infra);
    no_infra.reindex();
    assert_policy_error(&no_infra);
    let mut b = normal();
    b.exit(Role::S, Termination::Exited { code: 0 });
    b.cleanup(Role::S, Cleanup::Incomplete { survivors: 1 });
    b.exit(Role::I, Termination::Exited { code: 0 });
    b.cleanup(Role::I, Cleanup::Confirmed);
    b.validate(Role::I, ValidationResult::NotRead);
    b.expect(SessionVerdict::Infrastructure);
    assert_eq!(
        b.events
            .iter()
            .filter(|e| matches!(e.fact, Fact::Infrastructure { .. }))
            .count(),
        1
    );
    assert!(b.has(|f| matches!(f, Fact::Infrastructure { suppressed: 1, .. })));
    assert!(b.events.len() <= 17);

    let mut b = checker();
    b.close();
    b.events.push(Event {
        obs_seq: b.events.len() as u64,
        decision_pos: b.events.len() as u64,
        fact: Fact::CheckerSkipped {
            reason: CheckerSkipReason::NotEligible,
        },
    });
    assert_policy_error(&b);
}

fn judge_with_confirmed_cleanup(
    role: Role,
    checker_profile: JudgeProfile,
    status: Termination,
) -> RecordBuilder {
    let mut b = checker();
    b.authority.checker_profile = checker_profile;
    b.finish_role(Role::S, passed());
    if role == Role::Checker {
        b.finish_role(Role::I, passed());
        b.decide_checker();
    }
    b.exit(role, status);
    b.cleanup(role, Cleanup::Confirmed);
    b
}

#[test]
fn extraction_requires_infrastructure_in_the_current_or_an_earlier_wakeup() {
    use crate::supervisor::session::order_wakeup;

    for role in [Role::I, Role::Checker] {
        for profile in [JudgeProfile::Testlib, JudgeProfile::Simple] {
            for code in [0, 1, 2, 7, 42] {
                if role == Role::Checker && profile == JudgeProfile::Simple && code > 1 {
                    continue; // These exits are crashes under rule 5.1.
                }
                let b = judge_with_confirmed_cleanup(role, profile, Termination::Exited { code });
                let validation = Fact::ValidationDone {
                    role,
                    outcome: ValidationResult::NotRead,
                };
                let snapshot = b.events.clone();
                assert_eq!(
                    order_wakeup(&b.events, vec![validation.clone()], profile),
                    Err("infrastructure_required")
                );
                // A future delivery cannot repair the rejected delivery.
                let future = infrastructure(InfrastructureKind::Supervisor);
                assert_eq!(
                    order_wakeup(&b.events, vec![future.clone()], profile),
                    Ok(vec![future])
                );
                assert_eq!(b.events, snapshot);

                // Both input positions must permit the dependency on a
                // JudgeExtraction condition that is recorded after NotRead.
                for kind in [
                    InfrastructureKind::JudgeExtraction,
                    InfrastructureKind::Supervisor,
                ] {
                    let mut evidence = infrastructure(kind);
                    if let Fact::Infrastructure { suppressed, .. } = &mut evidence {
                        // Supervisor's first condition is not the extraction.
                        *suppressed = u32::from(kind == InfrastructureKind::Supervisor);
                    }
                    for evidence_first in [false, true] {
                        let mut accepted = b.clone();
                        let mut delivered = vec![validation.clone(), evidence.clone()];
                        if evidence_first {
                            delivered.reverse();
                        }
                        assert_eq!(
                            order_wakeup(&accepted.events, delivered.clone(), profile),
                            Ok(vec![validation.clone(), evidence.clone()])
                        );
                        accepted.wakeup(delivered);
                        accepted.expect(SessionVerdict::Infrastructure);
                        assert_eq!(
                            validate(accepted.record(), accepted.authority, accepted.scoring),
                            Ok(())
                        );
                    }
                }

                let mut earlier = b;
                earlier.wakeup(vec![infrastructure(InfrastructureKind::Supervisor)]);
                assert_eq!(
                    order_wakeup(&earlier.events, vec![validation.clone()], profile),
                    Ok(vec![validation])
                );
                earlier.validate(role, ValidationResult::NotRead);
                earlier.expect(SessionVerdict::Infrastructure);
                assert_eq!(
                    validate(earlier.record(), earlier.authority, earlier.scoring),
                    Ok(())
                );
            }
        }
    }
}

#[test]
fn ordering_checks_extraction_after_prerequisites_in_the_same_delivery() {
    use crate::supervisor::session::order_wakeup;

    let mut b = normal();
    let mut delivered = vec![
        Fact::RootExited {
            role: Role::I,
            status: Termination::Exited { code: 0 },
            provenance: Provenance::Natural,
            memory_limit: false,
            cpu_limit: None,
        },
        Fact::CleanupResult {
            role: Role::I,
            cleanup: Cleanup::Confirmed,
        },
        Fact::ValidationDone {
            role: Role::I,
            outcome: ValidationResult::NotRead,
        },
    ];
    assert_eq!(
        order_wakeup(&b.events, delivered.clone(), JudgeProfile::Testlib),
        Err("infrastructure_required")
    );
    delivered.push(infrastructure(InfrastructureKind::JudgeExtraction));
    assert_eq!(
        order_wakeup(&b.events, delivered.clone(), JudgeProfile::Testlib),
        Ok(delivered.clone())
    );
    b.wakeup(delivered);
    b.expect(SessionVerdict::Infrastructure);
}

#[test]
fn same_wakeup_infrastructure_can_precede_a_stopped_judges_not_read() {
    use crate::supervisor::session::order_wakeup;

    let mut b = normal();
    let delivered = vec![
        infrastructure(InfrastructureKind::Supervisor),
        stopped(Role::I, StopCause::Teardown(Teardown::Infrastructure)),
        Fact::RootExited {
            role: Role::I,
            status: Termination::Exited { code: 0 },
            provenance: Provenance::Stopped(0),
            memory_limit: false,
            cpu_limit: None,
        },
        Fact::CleanupResult {
            role: Role::I,
            cleanup: Cleanup::Confirmed,
        },
        Fact::ValidationDone {
            role: Role::I,
            outcome: ValidationResult::NotRead,
        },
    ];
    assert_eq!(
        order_wakeup(&b.events, delivered.clone(), JudgeProfile::Testlib),
        Ok(delivered.clone())
    );
    b.wakeup(delivered);
    b.expect(SessionVerdict::Infrastructure);
}

#[test]
fn extraction_wakeup_timing_is_not_recoverable_from_record_positions() {
    use crate::supervisor::session::order_wakeup;

    for role in [Role::I, Role::Checker] {
        let mut together = judge_with_confirmed_cleanup(
            role,
            JudgeProfile::Testlib,
            Termination::Exited { code: 0 },
        );
        let mut late = together.clone();
        let validation = Fact::ValidationDone {
            role,
            outcome: ValidationResult::NotRead,
        };
        let mut evidence = infrastructure(InfrastructureKind::Supervisor);
        if let Fact::Infrastructure { suppressed, .. } = &mut evidence {
            *suppressed = 1; // The additional extraction condition is counted.
        }
        assert_eq!(
            order_wakeup(
                &late.events,
                vec![validation.clone()],
                JudgeProfile::Testlib
            ),
            Err("infrastructure_required")
        );
        together.wakeup(vec![validation.clone(), evidence.clone()]);
        together.expect(SessionVerdict::Infrastructure);

        // Deliberately bypass the rejected producer call to model an invalid
        // history: validation in one wakeup, Supervisor in the next. §6.1
        // assigns precisely the same positions as the valid combined delivery.
        let seq = late.events.len() as u64;
        let decision_pos = late.events[exit_index(&late, role)].obs_seq;
        late.events.push(Event {
            obs_seq: seq,
            decision_pos,
            fact: validation,
        });
        assert_eq!(
            validate(late.record(), late.authority, late.scoring),
            Err("validation_rule")
        );
        late.wakeup(vec![evidence]);
        late.close();
        assert_eq!(late.events, together.events);
        // No comparison of obs_seq or decision_pos can reject this history
        // while accepting the identical record above. No wakeup field exists.
        assert_eq!(
            validate(late.record(), late.authority, late.scoring),
            Ok(())
        );

        // Infrastructure before validation is also valid when already recorded;
        // moving its observation position must not be confused with attribution.
        let mut before = together;
        let validation_index = before
            .events
            .iter()
            .position(|e| matches!(e.fact, Fact::ValidationDone { role: r, .. } if r == role))
            .unwrap();
        before.events.swap(validation_index, validation_index + 1);
        before.reindex();
        assert_eq!(
            validate(before.record(), before.authority, before.scoring),
            Ok(())
        );
    }
}

#[test]
fn rule_5_1_crash_not_read_needs_no_infrastructure() {
    use crate::supervisor::session::order_wakeup;

    for (role, profile, status, expected_role, reason) in [
        (
            Role::I,
            JudgeProfile::Testlib,
            signal(9),
            JudgeRole::Interactor,
            JudgeReason::Signal,
        ),
        (
            Role::Checker,
            JudgeProfile::Testlib,
            signal(9),
            JudgeRole::Checker,
            JudgeReason::Signal,
        ),
        (
            Role::Checker,
            JudgeProfile::Simple,
            Termination::Exited { code: 2 },
            JudgeRole::Checker,
            JudgeReason::ExitCode,
        ),
    ] {
        let mut b = judge_with_confirmed_cleanup(role, profile, status);
        let validation = Fact::ValidationDone {
            role,
            outcome: ValidationResult::NotRead,
        };
        assert_eq!(
            order_wakeup(&b.events, vec![validation.clone()], profile),
            Ok(vec![validation.clone()])
        );
        b.wakeup(vec![validation]);
        b.expect(SessionVerdict::CheckerFailed {
            class: JudgeFailClass::Crashed,
            role: expected_role,
            reason,
        });
        assert!(!b.has(|f| matches!(f, Fact::Infrastructure { .. })));
        assert_eq!(validate(b.record(), b.authority, b.scoring), Ok(()));
    }
}

#[test]
fn model_extraction_deliveries_cannot_defer_infrastructure() {
    use crate::supervisor::session::order_wakeup;

    let mut extractions = 0;
    for (b, _) in model_records() {
        for (index, pair) in b.events.windows(2).enumerate() {
            if !matches!(
                pair[0].fact,
                Fact::ValidationDone {
                    outcome: ValidationResult::NotRead,
                    ..
                }
            ) || !matches!(&pair[1].fact, Fact::Infrastructure { detail, .. }
                    if detail.kind == InfrastructureKind::JudgeExtraction)
            {
                continue;
            }
            assert_eq!(
                order_wakeup(
                    &b.events[..index],
                    vec![pair[0].fact.clone()],
                    b.authority.checker_profile
                ),
                Err("infrastructure_required")
            );
            extractions += 1;
        }
    }
    assert_eq!(extractions, 420);
}

#[test]
fn late_authority_uses_the_judge_exit_position() {
    for mode in [
        InteractiveChecking::Interactor,
        InteractiveChecking::Checker,
        InteractiveChecking::InteractorChecker,
    ] {
        let expected_role = if mode == InteractiveChecking::Interactor {
            JudgeRole::Interactor
        } else {
            JudgeRole::Checker
        };
        for (outcome, expected) in [
            (passed(), SessionVerdict::Passed),
            (
                scored(),
                SessionVerdict::Scored {
                    raw: Score::parse("12.5").unwrap(),
                    scale: Score::parse("100").unwrap(),
                    role: expected_role,
                },
            ),
            (
                rejected(),
                SessionVerdict::Rejected {
                    fail: JudgeFail::WrongAnswer,
                    role: JudgeRole::Checker,
                },
            ),
        ] {
            // I's rejection is decisive and cannot complete authority.
            if mode == InteractiveChecking::Interactor && outcome == rejected() {
                continue;
            }
            let mut b = RecordBuilder::new(mode);
            b.points();
            b.finish_role(Role::S, passed());
            let judge = if mode == InteractiveChecking::Interactor {
                Role::I
            } else {
                b.finish_role(Role::I, passed());
                b.decide_checker();
                Role::Checker
            };
            let ValidationResult::Ok(result) = &outcome else {
                unreachable!()
            };
            let code = match result {
                AuthorityResult::Passed => 0,
                AuthorityResult::Failed { .. } => 1,
                AuthorityResult::Scored { .. } => 7,
            };
            b.exit(judge, Termination::Exited { code });
            b.cleanup(judge, Cleanup::Confirmed);
            b.wakeup(vec![Fact::CancelRequested]);
            b.finish_role(judge, outcome);
            b.expect(expected);
            assert!(matches!(
                b.reduction().decided_by,
                SessionDecision::Authority { .. }
            ));
        }
    }
}

#[test]
fn sigpipe_normalisation_requires_every_declared_condition() {
    for early_close in [false, true] {
        for i_first in [false, true] {
            for status in [signal(13), signal(9), Termination::Exited { code: 1 }] {
                for (result, normalised_verdict) in [
                    (passed(), SessionVerdict::Passed),
                    (
                        scored(),
                        SessionVerdict::Scored {
                            raw: Score::parse("12.5").unwrap(),
                            scale: Score::parse("100").unwrap(),
                            role: JudgeRole::Interactor,
                        },
                    ),
                ] {
                    let mut b = normal();
                    b.points();
                    b.authority.early_reader_close = early_close;
                    if !i_first {
                        b.exit(Role::S, status);
                    }
                    b.finish_role(Role::I, result.clone());
                    if i_first {
                        b.exit(Role::S, status);
                    }
                    let expected_normalised = early_close && i_first && status == signal(13);
                    let expected = if expected_normalised {
                        normalised_verdict
                    } else {
                        SessionVerdict::RuntimeError
                    };
                    b.expect(expected);
                    assert_eq!(b.reduction().sigpipe_normalised, expected_normalised);
                }
            }
        }
    }
}

#[test]
fn i4_reduces_and_preserves_the_decision_and_score() {
    use crate::report::{
        Coverage, ExecutionResult, InteractiveInput, RunClass, TestVerdict, interactive_outcome,
    };
    let mut b = normal();
    b.points();
    b.finish_role(Role::I, scored());
    b.close();
    let execution = ExecutionResult {
        coverage: Coverage::Started,
        class: Some(RunClass::ExitedZero),
        invariant: None,
    };
    let interactor = ExecutionResult {
        coverage: Coverage::Started,
        class: Some(RunClass::NonzeroExit { code: 7 }),
        invariant: None,
    };
    let outcome = interactive_outcome(&InteractiveInput {
        test: "a",
        solution: &execution,
        interactor: &interactor,
        checker: None,
        record: b.record(),
        authority: b.authority,
        scoring: b.scoring,
    });
    assert_eq!(outcome.verdict, TestVerdict::Scored);
    assert_eq!(outcome.score, Score::parse("12.5"));
    assert_eq!(
        outcome.reduction,
        Some(SessionReduction {
            verdict: SessionVerdict::Scored {
                raw: Score::parse("12.5").unwrap(),
                scale: Score::parse("100").unwrap(),
                role: JudgeRole::Interactor,
            },
            decided_by: SessionDecision::Authority { fact: 5 },
            sigpipe_normalised: false,
        })
    );
    assert_eq!(outcome.class, Some(RunClass::ExitedZero));
    assert_eq!(outcome.check, None);
    assert!(!outcome.diagnostic);
    let open = normal();
    let outcome = interactive_outcome(&InteractiveInput {
        test: "a",
        solution: &execution,
        interactor: &execution,
        checker: None,
        record: open.record(),
        authority: open.authority,
        scoring: Scoring::PassFail,
    });
    assert!(matches!(outcome.verdict, TestVerdict::InternalError { .. }));
    assert!(outcome.internal.is_some());
}

#[test]
fn i1_i2_i3_bypass_the_reducer_on_snapshots() {
    use crate::report::{
        Coverage, ExecutionResult, InteractiveInput, RunClass, SkipReason, TestVerdict,
        interactive_outcome,
    };
    for (coverage, expected) in [
        (
            Coverage::Skipped {
                reason: SkipReason::Cancelled,
            },
            TestVerdict::Cancelled,
        ),
        (
            Coverage::Skipped {
                reason: SkipReason::BuildNotSucceeded,
            },
            TestVerdict::NotRun {
                reason: SkipReason::BuildNotSucceeded,
            },
        ),
        (Coverage::Transferred, TestVerdict::Cancelled),
    ] {
        let mut b = RecordBuilder::empty(InteractiveChecking::Interactor);
        if coverage == Coverage::Transferred {
            b.wakeup(vec![Fact::CancelRequested]);
        }
        let execution = ExecutionResult {
            coverage,
            class: (coverage == Coverage::Transferred).then_some(RunClass::Cancelled),
            invariant: None,
        };
        let outcome = interactive_outcome(&InteractiveInput {
            test: "a",
            solution: &execution,
            interactor: &execution,
            checker: None,
            record: b.record(),
            authority: b.authority,
            scoring: Scoring::Points {
                scale: Score::parse("100").unwrap(),
                aggregation: Aggregation::Sum,
            },
        });
        assert_eq!(outcome.verdict, expected);
        assert_eq!(outcome.reduction, None);
        assert_eq!(outcome.internal, None);
        assert_eq!(outcome.score, None);
    }
    let mut b = checker();
    b.finish_role(Role::S, passed());
    b.finish_role(Role::I, passed());
    b.wakeup(vec![Fact::CancelRequested]);
    let started = ExecutionResult {
        coverage: Coverage::Started,
        class: Some(RunClass::ExitedZero),
        invariant: None,
    };
    let transferred = ExecutionResult {
        coverage: Coverage::Transferred,
        class: Some(RunClass::Cancelled),
        invariant: None,
    };
    let outcome = interactive_outcome(&InteractiveInput {
        test: "a",
        solution: &started,
        interactor: &started,
        checker: Some(&transferred),
        record: b.record(),
        authority: b.authority,
        scoring: Scoring::PassFail,
    });
    assert_eq!(outcome.verdict, TestVerdict::Cancelled);
    assert_eq!(outcome.reduction, None);
}

#[test]
fn every_stop_cause_has_the_specified_role_sensitive_verdict() {
    for role in [Role::S, Role::I, Role::Checker] {
        for (cause, reason) in [
            (
                StopCause::OwnLimit(OwnLimit::Wall),
                JudgeReason::WallDeadline,
            ),
            (
                StopCause::OwnLimit(OwnLimit::DialogueOutput),
                JudgeReason::DialogueOutput,
            ),
            (
                StopCause::PeerAllowanceExpired,
                JudgeReason::PeerAllowanceExpired,
            ),
            (StopCause::SessionLimit, JudgeReason::WallDeadline),
            (StopCause::Idle, JudgeReason::WallDeadline),
        ] {
            let mut b = if role == Role::Checker {
                checker()
            } else {
                normal()
            };
            if role == Role::Checker {
                b.finish_role(Role::S, passed());
                b.finish_role(Role::I, passed());
                b.decide_checker();
            }
            b.wakeup(vec![stopped(role, cause)]);
            let expected = match cause {
                StopCause::SessionLimit => SessionVerdict::SessionLimit,
                StopCause::Idle => SessionVerdict::Idle,
                StopCause::OwnLimit(OwnLimit::DialogueOutput) if role == Role::S => {
                    SessionVerdict::OutputBudget
                }
                _ if role == Role::S => SessionVerdict::WallDeadline,
                _ => SessionVerdict::CheckerFailed {
                    class: JudgeFailClass::Crashed,
                    role: match role {
                        Role::I => JudgeRole::Interactor,
                        Role::Checker => JudgeRole::Checker,
                        Role::S => unreachable!(),
                    },
                    reason,
                },
            };
            b.expect(expected);
        }
    }
}

#[test]
fn step_zero_checks_infrastructure_timing_and_suppression() {
    let mut b = normal();
    b.exit(Role::S, Termination::Unknown);
    b.cleanup(Role::S, Cleanup::Incomplete { survivors: 1 });
    b.expect(SessionVerdict::Infrastructure);
    let event = b
        .events
        .iter_mut()
        .find(|e| matches!(e.fact, Fact::Infrastructure { .. }))
        .unwrap();
    if let Fact::Infrastructure { suppressed, .. } = &mut event.fact {
        *suppressed = 0;
    }
    assert_eq!(
        b.reduction().decided_by,
        SessionDecision::Invariant {
            rule: "infrastructure_suppressed".into()
        }
    );

    let mut b = normal();
    b.exit(Role::S, Termination::Unknown);
    b.close();
    let infra = b
        .events
        .iter()
        .position(|e| matches!(e.fact, Fact::Infrastructure { .. }))
        .unwrap();
    let event = b.events.remove(infra);
    b.events.insert(0, event); // A reported condition cannot follow its Infrastructure.
    b.reindex();
    assert_policy_error(&b);
}

#[test]
fn step_zero_checks_authority_result_and_immediacy() {
    let mut b = normal();
    b.close();
    let authority = b
        .events
        .iter()
        .position(|e| matches!(e.fact, Fact::AuthorityComplete { .. }))
        .unwrap();
    b.events[authority].fact = Fact::AuthorityComplete {
        result: AuthorityResult::Failed {
            kind: JudgeFail::WrongAnswer,
        },
    };
    assert_policy_error(&b);
    b.events[authority].fact = Fact::AuthorityComplete {
        result: AuthorityResult::Passed,
    };
    let event = b.events.remove(authority);
    b.events.insert(authority - 1, event);
    b.reindex();
    assert_policy_error(&b);
}

#[test]
fn step_zero_checks_duplicates_and_unplanned_roles() {
    let mut base = normal();
    base.close();
    for original in &base.events {
        let mut b = base.clone();
        b.events.push(original.clone());
        b.reindex();
        assert_policy_error(&b);
    }
    let mut b = checker();
    b.close();
    b.authority.checking = InteractiveChecking::Interactor;
    assert_policy_error(&b);
    let mut b = base;
    let event = b
        .events
        .iter_mut()
        .find(|e| matches!(e.fact, Fact::ValidationDone { .. }))
        .unwrap();
    event.fact = Fact::ValidationDone {
        role: Role::S,
        outcome: passed(),
    };
    assert_policy_error(&b);
}

#[test]
fn step_zero_rejects_invalid_scores_and_outside_authority_ok() {
    let mut base = normal();
    base.points();
    base.finish_role(Role::I, scored());
    base.close();
    for scoring in [
        Scoring::PassFail,
        Scoring::Points {
            scale: Score::parse("10").unwrap(),
            aggregation: Aggregation::Sum,
        },
    ] {
        let mut b = base.clone();
        b.scoring = scoring;
        assert_policy_error(&b);
    }
    let mut b = base.clone();
    let event = b
        .events
        .iter_mut()
        .find(|e| matches!(e.fact, Fact::ValidationDone { .. }))
        .unwrap();
    event.fact = Fact::ValidationDone {
        role: Role::I,
        outcome: ValidationResult::Ok(AuthorityResult::Scored {
            raw: Score::parse("101").unwrap(),
            scale: Score::parse("100").unwrap(),
        }),
    };
    assert_policy_error(&b);
    let mut b = base;
    b.authority.checking = InteractiveChecking::Checker;
    assert_policy_error(&b);
}

#[test]
fn step_zero_rejects_non_report_failure_classes() {
    for class in [JudgeFailClass::Crashed, JudgeFailClass::TestDataError] {
        let mut b = normal();
        b.close();
        let event = b
            .events
            .iter_mut()
            .find(|e| matches!(e.fact, Fact::ValidationDone { .. }))
            .unwrap();
        event.fact = Fact::ValidationDone {
            role: Role::I,
            outcome: ValidationResult::Failed {
                class,
                reason: JudgeReason::Signal,
            },
        };
        assert_policy_error(&b);
    }
}

#[test]
fn clipboard_cleanup_is_not_a_session_cleanup() {
    let mut b = normal();
    b.close();
    let event = b
        .events
        .iter_mut()
        .find(|e| matches!(e.fact, Fact::CleanupResult { role: Role::S, .. }))
        .unwrap();
    event.fact = Fact::CleanupResult {
        role: Role::S,
        cleanup: Cleanup::Released,
    };
    assert_eq!(
        b.reduction().decided_by,
        SessionDecision::Invariant {
            rule: "session_cleanup".into()
        }
    );
}

#[test]
fn i4_uses_the_record_status_for_runtime_error_and_keeps_the_run_class() {
    use crate::report::{
        Coverage, ExecutionResult, InteractiveInput, RunClass, TestVerdict, interactive_outcome,
    };
    for (status, expected) in [
        (signal(9), TestVerdict::Signal),
        (Termination::Exited { code: 42 }, TestVerdict::NonzeroExit),
    ] {
        let mut b = normal();
        b.exit(Role::S, status);
        b.close();
        let class = match status {
            Termination::Signalled {
                signal,
                core_dumped,
            } => RunClass::Signal {
                signal,
                core_dumped,
            },
            Termination::Exited { code } => RunClass::NonzeroExit { code },
            Termination::Unknown => unreachable!(),
        };
        let execution = ExecutionResult {
            coverage: Coverage::Started,
            class: Some(class.clone()),
            invariant: None,
        };
        let interactor = ExecutionResult {
            coverage: Coverage::Started,
            class: Some(RunClass::ExitedZero),
            invariant: None,
        };
        let outcome = interactive_outcome(&InteractiveInput {
            test: "a",
            solution: &execution,
            interactor: &interactor,
            checker: None,
            record: b.record(),
            authority: b.authority,
            scoring: Scoring::PassFail,
        });
        assert_eq!(outcome.verdict, expected);
        assert_eq!(outcome.class, Some(class));
    }
}

#[test]
fn solution_cleanup_uncertainty_does_not_block_authority() {
    let mut b = normal();
    b.exit(Role::S, Termination::Exited { code: 0 });
    b.cleanup(Role::S, unverified());
    b.expect(SessionVerdict::Passed);
}

#[test]
fn late_rejection_precedes_cancellation_by_its_exit_position() {
    let mut b = normal();
    b.exit(Role::I, Termination::Exited { code: 1 });
    b.wakeup(vec![Fact::CancelRequested]);
    b.finish_role(Role::I, rejected());
    b.expect(wa());
}

#[test]
fn a_natural_checker_signal_is_a_crash_for_both_profiles() {
    for profile in [JudgeProfile::Simple, JudgeProfile::Testlib] {
        let mut b = checker();
        b.authority.checker_profile = profile;
        b.finish_role(Role::S, passed());
        b.finish_role(Role::I, passed());
        b.decide_checker();
        b.exit(Role::Checker, signal(9));
        expect_crashed(&mut b, JudgeRole::Checker, JudgeReason::Signal);
    }
}

#[test]
fn reduction_does_not_infer_wakeups_from_observation_order() {
    let mut b = normal();
    b.close();
    b.events.swap(0, 1); // These starts could have arrived in separate wakeups.
    b.reindex();
    assert_eq!(b.reduction().verdict, SessionVerdict::Passed);
}

#[test]
fn step_zero_rejects_invalid_scoring_scales_even_without_points_facts() {
    for scale in ["0", "0.5", "1.5", "1000000001"] {
        let mut b = normal();
        b.close();
        b.scoring = Scoring::Points {
            scale: Score::parse(scale).unwrap(),
            aggregation: Aggregation::Sum,
        };
        assert_eq!(
            b.reduction().decided_by,
            SessionDecision::Invariant {
                rule: "scoring_scale".into()
            }
        );
    }
}

#[test]
fn j_r127_and_amended_adjacent_pairs_use_order_wakeup() {
    for pair in [
        [Fact::Started { role: Role::S }, Fact::CancelRequested],
        [
            Fact::CancelRequested,
            stopped(Role::S, StopCause::OwnLimit(OwnLimit::Wall)),
        ],
        [
            stopped(Role::S, StopCause::OwnLimit(OwnLimit::DialogueOutput)),
            stopped(Role::I, StopCause::OwnLimit(OwnLimit::Memory)),
        ],
        [
            stopped(Role::S, StopCause::OwnLimit(OwnLimit::Memory)),
            stopped(Role::I, StopCause::PeerAllowanceExpired),
        ],
    ] {
        let b = if matches!(pair[0], Fact::Started { .. }) {
            RecordBuilder::empty(InteractiveChecking::Interactor)
        } else {
            normal()
        };
        assert_delivery_pair(&b, pair);
    }
    let mut b = normal();
    b.wakeup(vec![infrastructure(InfrastructureKind::Supervisor)]);
    assert_delivery_pair(
        &b,
        [
            stopped(Role::S, StopCause::Teardown(Teardown::Infrastructure)),
            infrastructure(InfrastructureKind::Transport),
        ],
    );
}

fn assert_delivery_pair(b: &RecordBuilder, pair: [Fact; 2]) {
    for delivered in [pair.to_vec(), pair.iter().rev().cloned().collect()] {
        assert_eq!(
            crate::supervisor::session::order_wakeup(
                &b.events,
                delivered,
                b.authority.checker_profile
            )
            .unwrap(),
            pair
        );
    }
}

fn cpu_exit(b: &mut RecordBuilder, role: Role) {
    b.exit(role, signal(24));
    let index = exit_index(b, role);
    if let Fact::RootExited { cpu_limit, .. } = &mut b.events[index].fact {
        *cpu_limit = Some(crate::supervisor::CpuLimitEvidence {
            signal: 24,
            cpu_us: 2_000_000,
        });
    }
}

#[test]
fn solution_cpu_exit_is_decisive_in_every_checking_mode() {
    for mode in [
        InteractiveChecking::Interactor,
        InteractiveChecking::Checker,
        InteractiveChecking::InteractorChecker,
    ] {
        let mut b = RecordBuilder::new(mode);
        b.points();
        cpu_exit(&mut b, Role::S);
        let index = exit_index(&b, Role::S) as u32;
        b.wakeup(vec![stopped(
            Role::I,
            StopCause::Teardown(Teardown::PeerDecided),
        )]);
        b.expect(SessionVerdict::CpuTimeLimit);
        assert_eq!(
            b.reduction().decided_by,
            SessionDecision::Decisive { fact: index }
        );
        assert!(!b.has(|f| matches!(f, Fact::AuthorityComplete { .. })));
        assert_eq!(
            crate::report::test_score(b.scoring, &crate::report::TestVerdict::CpuTimeLimit, None)
                .unwrap(),
            Score::new(0)
        );
    }
}

#[test]
fn judge_cpu_crash_is_not_read_and_memory_wins_when_both_qualify() {
    for role in [Role::I, Role::Checker] {
        for cleanup in [Cleanup::Confirmed, unverified()] {
            for memory in [false, true] {
                let mut b = checker();
                if role == Role::Checker {
                    b.finish_role(Role::S, passed());
                    b.finish_role(Role::I, passed());
                    b.decide_checker();
                }
                cpu_exit(&mut b, role);
                let index = exit_index(&b, role);
                if let Fact::RootExited { memory_limit, .. } = &mut b.events[index].fact {
                    *memory_limit = memory;
                }
                if role == Role::I {
                    b.wakeup(vec![stopped(
                        Role::S,
                        StopCause::Teardown(Teardown::PeerDecided),
                    )]);
                }
                b.cleanup(role, cleanup);
                b.validate(role, passed());
                b.expect(failed(
                    role,
                    JudgeFailClass::Crashed,
                    if memory {
                        JudgeReason::MemoryLimit
                    } else {
                        JudgeReason::CpuTimeLimit
                    },
                ));
                assert!(matches!(
                    validation(&b.events, role),
                    Some(ValidationResult::NotRead)
                ));
                assert!(!b.has(|f| matches!(f, Fact::AuthorityComplete { .. })));
                // A stopped root or mismatched evidence is an invalid record.
                if let Fact::RootExited {
                    cpu_limit: Some(cpu),
                    ..
                } = &mut b.events[index].fact
                {
                    cpu.signal = 9;
                }
                assert_policy_error(&b);
            }
        }
    }
}

#[test]
fn earlier_judge_rejection_survives_later_solution_cpu_exit() {
    let mut b = normal();
    b.finish_role(Role::I, rejected());
    cpu_exit(&mut b, Role::S);
    b.expect(SessionVerdict::Rejected {
        fail: JudgeFail::WrongAnswer,
        role: JudgeRole::Interactor,
    });
}
