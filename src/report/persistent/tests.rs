use super::*;
use crate::supervisor::{Cleanup, Termination, session::*};
use std::time::{Duration, Instant};

fn state(unconsumed: u64) -> persistent::Coordinator {
    let mut lifecycle = persistent::Coordinator::new(2);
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
fn project(record: &SessionRecord, lifecycle: &persistent::Coordinator) -> PersistentCaseResult {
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
    let project = |lifecycle: &persistent::Coordinator| {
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
