use super::*;
use crate::supervisor::{Cleanup, Termination, session::*};
use std::time::{Duration, Instant};

fn state(unconsumed: u64) -> crate::supervisor::session::persistent::Coordinator {
    let mut lifecycle = crate::supervisor::session::persistent::Coordinator::new(2);
    let now = Instant::now();
    lifecycle.case_started(now).unwrap();
    lifecycle
        .interactor_exited(now + Duration::from_millis(1))
        .unwrap();
    lifecycle.boundary_complete(unconsumed).unwrap();
    lifecycle
}
fn record(accepted: bool) -> SessionRecord {
    let mut record = SessionRecord::default();
    record.wakeup(vec![
        Fact::Started { role: Role::S },
        Fact::Started { role: Role::I },
    ]);
    record.wakeup(vec![Fact::RootExited {
        role: Role::I,
        status: Termination::Exited {
            code: if accepted { 0 } else { 1 },
        },
        provenance: Provenance::Natural,
        cpu_limit: None,
        memory_limit: false,
    }]);
    record.wakeup(vec![Fact::CleanupResult {
        role: Role::I,
        cleanup: Cleanup::Confirmed,
    }]);
    record.wakeup(vec![Fact::ValidationDone {
        role: Role::I,
        outcome: ValidationResult::Ok(if accepted {
            AuthorityResult::Passed
        } else {
            AuthorityResult::Failed {
                kind: JudgeFail::WrongAnswer,
            }
        }),
    }]);
    if accepted {
        record.wakeup(vec![Fact::AuthorityComplete {
            result: AuthorityResult::Passed,
        }]);
    }
    record
}
fn project(
    record: &SessionRecord,
    lifecycle: &crate::supervisor::session::persistent::Coordinator,
) -> PersistentCaseResult {
    persistent_case_result(
        record.events(),
        &lifecycle.cases()[0],
        None,
        Scoring::PassFail,
    )
}

#[test]
fn accepted_participation_requires_no_fabricated_solution_exit_or_cleanup() {
    let mut lifecycle = state(0);
    lifecycle.judged(CaseDisposition::Accepted).unwrap();
    let record = record(true);
    assert_eq!(project(&record, &lifecycle).verdict, SessionVerdict::Passed);
    assert_eq!(
        interactive::reduce(
            record.events(),
            interactive::InteractiveAuthority {
                checking: InteractiveChecking::Interactor,
                checker_profile: JudgeProfile::Testlib,
                early_reader_close: false,
            },
            Scoring::PassFail
        )
        .verdict,
        SessionVerdict::InternalPolicyError
    );
}

#[test]
fn solution_failure_replaces_accepted_authority_but_preserves_interactor_rejection() {
    for accepted in [true, false] {
        let mut lifecycle = state(0);
        lifecycle.solution_failed().unwrap();
        lifecycle
            .judged(if accepted {
                CaseDisposition::Accepted
            } else {
                CaseDisposition::Rejected
            })
            .unwrap();
        let mut record = record(accepted);
        record.wakeup(vec![Fact::RootExited {
            role: Role::S,
            status: Termination::Exited { code: 9 },
            provenance: Provenance::Natural,
            cpu_limit: None,
            memory_limit: false,
        }]);
        let verdict = project(&record, &lifecycle).verdict;
        assert_eq!(
            verdict,
            if accepted {
                SessionVerdict::RuntimeError
            } else {
                SessionVerdict::Rejected {
                    fail: JudgeFail::WrongAnswer,
                    role: JudgeRole::Interactor,
                }
            }
        );
    }
}

#[test]
fn boundary_failure_has_the_exact_byte_diagnostic_and_global_failures_take_precedence() {
    let mut lifecycle = state(19);
    lifecycle.judged(CaseDisposition::Accepted).unwrap();
    let record = record(true);
    let result = project(&record, &lifecycle);
    assert_eq!(
        result.verdict,
        SessionVerdict::Rejected {
            fail: JudgeFail::WrongAnswer,
            role: JudgeRole::Interactor,
        }
    );
    assert_eq!(
        result.message.as_deref(),
        Some("solution wrote 19 bytes after the case ended")
    );
    lifecycle.cancel();
    assert_eq!(
        project(&record, &lifecycle).verdict,
        SessionVerdict::Cancelled
    );
    lifecycle.infrastructure();
    assert_eq!(
        project(&record, &lifecycle).verdict,
        SessionVerdict::Infrastructure
    );
}

#[test]
fn points_are_missing_for_global_failures_and_zero_for_boundary_wa() {
    let mut lifecycle = state(19);
    let record = record(true);
    let scoring = Scoring::Points {
        scale: Score::parse("100").unwrap(),
        aggregation: Aggregation::Sum,
    };
    let project = |lifecycle: &crate::supervisor::session::persistent::Coordinator| {
        persistent_case_result(record.events(), &lifecycle.cases()[0], None, scoring)
    };
    assert_eq!(project(&lifecycle).score, Score::new(0));
    lifecycle.cancel();
    assert_eq!(project(&lifecycle).score, None);
}

#[test]
fn malformed_interactor_evidence_never_becomes_acceptance() {
    let lifecycle = state(0);
    let mut events = record(true).events().to_vec();
    let mut duplicate = events
        .iter()
        .find(|e| matches!(e.fact, Fact::ValidationDone { .. }))
        .unwrap()
        .clone();
    duplicate.obs_seq = events.len() as u64;
    events.push(duplicate);
    let verdict =
        persistent_case_result(&events, &lifecycle.cases()[0], None, Scoring::PassFail).verdict;
    assert_eq!(verdict, SessionVerdict::InternalPolicyError);
}

#[test]
fn test_projection_uses_only_the_current_cases_solution_evidence() {
    let interactor = ExecutionResult {
        coverage: Coverage::Started,
        class: Some(RunClass::ExitedZero),
        invariant: None,
    };
    let mut lifecycle = state(0);
    lifecycle.judged(CaseDisposition::Accepted).unwrap();
    let mut events = record(true);
    let result = project(&events, &lifecycle);
    let accepted = persistent_test_outcome(
        None,
        "a",
        &result,
        events.events(),
        &interactor,
        Scoring::PassFail,
    );
    assert_eq!(accepted.verdict, TestVerdict::Passed);
    assert_eq!(accepted.class, Some(RunClass::ExitedZero));
    assert!(accepted.internal.is_none());
    events.wakeup(vec![Fact::RootExited {
        role: Role::S,
        status: Termination::Exited { code: 9 },
        provenance: Provenance::Natural,
        cpu_limit: None,
        memory_limit: false,
    }]);
    lifecycle.solution_failed().unwrap();
    let result = project(&events, &lifecycle);
    let failed = persistent_test_outcome(
        None,
        "b",
        &result,
        events.events(),
        &interactor,
        Scoring::PassFail,
    );
    assert_eq!(failed.verdict, TestVerdict::NonzeroExit);
    assert_eq!(failed.class, Some(RunClass::NonzeroExit { code: 9 }));
    assert!(failed.internal.is_none());
    // A previously returned outcome is immutable despite late shared-root failure.
    assert_eq!(accepted.verdict, TestVerdict::Passed);
}

#[test]
fn interrupted_projection_accepts_transferred_interactor_evidence() {
    let interactor = ExecutionResult {
        coverage: Coverage::Transferred,
        class: Some(RunClass::Cancelled),
        invariant: None,
    };
    for (verdict, expected) in [
        (SessionVerdict::Cancelled, TestVerdict::Cancelled),
        (SessionVerdict::Infrastructure, TestVerdict::Infrastructure),
    ] {
        let result = PersistentCaseResult {
            verdict,
            score: None,
            message: None,
        };
        let outcome =
            persistent_test_outcome(None, "a", &result, &[], &interactor, Scoring::PassFail);
        assert_eq!(outcome.verdict, expected);
        assert!(outcome.internal.is_none());
        assert_eq!(outcome.score, None);
    }
}

#[test]
fn boundary_projection_preserves_wa_and_its_decision_rule() {
    let lifecycle = state(4);
    let events = record(true);
    let result = project(&events, &lifecycle);
    let interactor = ExecutionResult {
        coverage: Coverage::Started,
        class: Some(RunClass::ExitedZero),
        invariant: None,
    };
    let outcome = persistent_test_outcome(
        None,
        "a",
        &result,
        events.events(),
        &interactor,
        Scoring::PassFail,
    );
    assert_eq!(outcome.verdict, TestVerdict::WrongAnswer);
    assert_eq!(
        persistent_case_decision(&result, events.events()),
        SessionDecision::Invariant {
            rule: "persistent_boundary".into()
        }
    );
}

#[test]
fn rejection_preserves_attributed_stderr_output_limit_as_informative_class() {
    let mut lifecycle = state(0);
    lifecycle.judged(CaseDisposition::Rejected).unwrap();
    let mut events = record(false);
    events.wakeup(vec![Fact::StopRequested {
        role: Role::S,
        cause: StopCause::OwnLimit(OwnLimit::DialogueOutput),
    }]);
    let result = project(&events, &lifecycle);
    let interactor = ExecutionResult {
        coverage: Coverage::Started,
        class: Some(RunClass::NonzeroExit { code: 1 }),
        invariant: None,
    };
    let shared = RunClass::OutputBudget {
        streams: BudgetStreams {
            stdout: false,
            stderr: true,
            output_file: false,
        },
    };
    let outcome = persistent_test_outcome(
        Some(&shared),
        "a",
        &result,
        events.events(),
        &interactor,
        Scoring::PassFail,
    );
    assert_eq!(outcome.verdict, TestVerdict::WrongAnswer);
    assert_eq!(outcome.class, Some(shared));
}

#[test]
fn cancelling_subordinate_preparation_after_session_end_is_not_job_cancellation() {
    for coverage in [
        crate::report::Coverage::Transferred,
        crate::report::Coverage::NotStarted {
            reason: crate::report::NotStartedReason::CancelledBeforeStart,
        },
    ] {
        let primary = [crate::report::ExecutionResult {
            coverage,
            class: Some(crate::report::RunClass::Cancelled),
            invariant: None,
        }];
        for (active, expected) in [
            (
                crate::report::TestVerdict::NonzeroExit,
                crate::report::JobVerdict::NonzeroExit,
            ),
            (
                crate::report::TestVerdict::Cancelled,
                crate::report::JobVerdict::Cancelled,
            ),
            (
                crate::report::TestVerdict::Infrastructure,
                crate::report::JobVerdict::Infrastructure,
            ),
        ] {
            let tests = [
                active,
                crate::report::TestVerdict::NotRun {
                    reason: crate::report::SkipReason::SessionEnded,
                },
            ];
            let result = crate::report::job_verdict(&crate::report::JobInput {
                playback: false,
                roles: &[],
                scoring: crate::report::Scoring::PassFail,
                kind: crate::report::JobKind::Test,
                build: None,
                primary: &primary,
                tests: &tests,
                selected_tests: 2,
                internal_before_freeze: None,
                internal_after_freeze: None,
            });
            assert_eq!(result.verdict, expected);
        }
    }
}
