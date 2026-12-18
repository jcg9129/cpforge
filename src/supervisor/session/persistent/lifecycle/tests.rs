use super::*;

fn accepted_boundary(coordinator: &mut Coordinator, now: Instant) {
    coordinator.case_started(now).unwrap();
    coordinator
        .interactor_exited(now + Duration::from_millis(10))
        .unwrap();
    coordinator.judged(CaseDisposition::Accepted).unwrap();
    coordinator.boundary_complete(0).unwrap();
}

#[test]
fn three_cases_finalize_only_at_the_next_start_or_session_finish() {
    let mut coordinator = Coordinator::new(3);
    let origin = Instant::now();
    assert_eq!(coordinator.state(), State::Starting);
    for position in 0..3 {
        assert_eq!(coordinator.next_position(), Some(position));
        accepted_boundary(
            &mut coordinator,
            origin + Duration::from_secs(position as u64),
        );
        assert!(
            coordinator.cases()[..position]
                .iter()
                .all(|case| case.final_verdict)
        );
        assert!(!coordinator.cases()[position].final_verdict);
        assert_eq!(
            coordinator.cases()[position].charged_wall,
            Some(Duration::from_millis(10))
        );
    }
    assert_eq!(coordinator.next_position(), None);
    coordinator.begin_finalizing().unwrap();
    assert_eq!(coordinator.state(), State::Finalizing { position: 2 });
    coordinator.finish().unwrap();
    assert!(
        coordinator
            .cases()
            .iter()
            .all(|case| case.final_verdict && case.disposition == Some(CaseDisposition::Accepted))
    );
    assert_eq!(coordinator.ended_by(), None);
    assert_eq!(coordinator.end_reason(), None);
}

#[test]
fn second_case_rejection_closes_admission_and_marks_third_session_ended() {
    let mut coordinator = Coordinator::new(3);
    let now = Instant::now();
    accepted_boundary(&mut coordinator, now);
    coordinator.case_started(now).unwrap();
    coordinator.interactor_exited(now).unwrap();
    coordinator.boundary_complete(0).unwrap();
    coordinator.judged(CaseDisposition::Rejected).unwrap();
    assert!(coordinator.case_started(now).is_err());
    assert_eq!(coordinator.ended_by(), Some(1));
    coordinator.begin_finalizing().unwrap();
    coordinator.finish().unwrap();
    assert_eq!(
        coordinator.cases()[0].disposition,
        Some(CaseDisposition::Accepted)
    );
    assert_eq!(
        coordinator.cases()[1].disposition,
        Some(CaseDisposition::Rejected)
    );
    assert_eq!(coordinator.not_run(2), Some(EndReason::SessionEnded));
    for position in [0, 1, 3, usize::MAX] {
        assert_eq!(coordinator.not_run(position), None);
    }
}

#[test]
fn rejection_closes_admission_before_it_finishes_boundary_work() {
    let mut coordinator = Coordinator::new(2);
    let now = Instant::now();
    coordinator.case_started(now).unwrap();
    coordinator.interactor_exited(now).unwrap();
    coordinator.judged(CaseDisposition::Rejected).unwrap();
    assert_eq!(coordinator.next_position(), None);
    assert!(coordinator.begin_finalizing().is_err());
    coordinator.boundary_complete(0).unwrap();
    coordinator.begin_finalizing().unwrap();
    coordinator.finish().unwrap();
    assert_eq!(coordinator.not_run(1), Some(EndReason::SessionEnded));
}

#[test]
fn unconsumed_overrides_accepted_judging_in_either_observation_order() {
    for boundary_first in [false, true] {
        let mut coordinator = Coordinator::new(2);
        let now = Instant::now();
        coordinator.case_started(now).unwrap();
        coordinator.interactor_exited(now).unwrap();
        if boundary_first {
            coordinator.boundary_complete(13).unwrap();
        }
        coordinator.judged(CaseDisposition::Accepted).unwrap();
        if !boundary_first {
            coordinator.boundary_complete(13).unwrap();
        }
        assert_eq!(
            coordinator.cases()[0].disposition,
            Some(CaseDisposition::Unconsumed)
        );
        assert_eq!(coordinator.cases()[0].unconsumed, 13);
        assert_eq!(coordinator.total_unconsumed(), 13);
        assert_eq!(coordinator.ended_by(), Some(0));
        assert_eq!(coordinator.next_position(), None);
        coordinator.begin_finalizing().unwrap();
        coordinator.finish().unwrap();
        assert_eq!(coordinator.not_run(1), Some(EndReason::SessionEnded));
    }
}

#[test]
fn solution_failure_between_cases_changes_the_preceding_case() {
    let mut coordinator = Coordinator::new(3);
    accepted_boundary(&mut coordinator, Instant::now());
    assert_eq!(coordinator.next_position(), Some(1));
    coordinator.solution_failed().unwrap();
    assert_eq!(coordinator.active_position(), Some(0));
    assert_eq!(coordinator.next_position(), None);
    assert_eq!(
        coordinator.cases()[0].disposition,
        Some(CaseDisposition::SolutionFailed)
    );
    coordinator.begin_finalizing().unwrap();
    coordinator.finish().unwrap();
    assert_eq!(coordinator.ended_by(), Some(0));
    assert_eq!(coordinator.not_run(1), Some(EndReason::SessionEnded));
    assert_eq!(coordinator.not_run(2), Some(EndReason::SessionEnded));
}

#[test]
fn solution_failure_after_last_acceptance_changes_only_the_last_case() {
    let mut coordinator = Coordinator::new(3);
    for _ in 0..3 {
        accepted_boundary(&mut coordinator, Instant::now());
    }
    coordinator.begin_finalizing().unwrap();
    coordinator.solution_failed().unwrap();
    coordinator.finish().unwrap();
    assert!(
        coordinator.cases()[..2]
            .iter()
            .all(|case| case.disposition == Some(CaseDisposition::Accepted))
    );
    assert_eq!(
        coordinator.cases()[2].disposition,
        Some(CaseDisposition::SolutionFailed)
    );
    assert_eq!(coordinator.ended_by(), Some(2));
    assert!(coordinator.solution_failed().is_err());
    coordinator.cancel();
    coordinator.infrastructure();
    assert_eq!(
        coordinator.cases()[2].disposition,
        Some(CaseDisposition::SolutionFailed)
    );
}

#[test]
fn solution_failure_replaces_only_accepted_judge_authority() {
    for failed_first in [false, true] {
        for disposition in [CaseDisposition::Accepted, CaseDisposition::Rejected] {
            let mut coordinator = Coordinator::new(1);
            let now = Instant::now();
            coordinator.case_started(now).unwrap();
            if failed_first {
                coordinator.solution_failed().unwrap();
            }
            coordinator.interactor_exited(now).unwrap();
            coordinator.judged(disposition).unwrap();
            coordinator.boundary_complete(0).unwrap();
            if !failed_first {
                coordinator.solution_failed().unwrap();
            }
            assert_eq!(
                coordinator.cases()[0].disposition,
                Some(if disposition == CaseDisposition::Accepted {
                    CaseDisposition::SolutionFailed
                } else {
                    disposition
                })
            );
            coordinator.begin_finalizing().unwrap();
            coordinator.finish().unwrap();
        }
    }
}

#[test]
fn cancellation_and_infrastructure_keep_finished_verdicts_at_every_active_phase() {
    for phase in 0..3 {
        for infrastructure in [false, true] {
            let mut coordinator = Coordinator::new(3);
            let now = Instant::now();
            accepted_boundary(&mut coordinator, now);
            coordinator.case_started(now).unwrap();
            if phase > 0 {
                coordinator.interactor_exited(now).unwrap();
                coordinator.judged(CaseDisposition::Accepted).unwrap();
                coordinator.boundary_complete(0).unwrap();
            }
            if phase == 2 {
                coordinator.solution_failed().unwrap();
                coordinator.begin_finalizing().unwrap();
            }
            if infrastructure {
                coordinator.infrastructure();
            } else {
                coordinator.cancel();
            }
            if phase != 2 {
                coordinator.begin_finalizing().unwrap();
            }
            coordinator.finish().unwrap();
            assert_eq!(
                coordinator.cases()[0].disposition,
                Some(CaseDisposition::Accepted)
            );
            assert_eq!(
                coordinator.cases()[1].disposition,
                Some(if infrastructure {
                    CaseDisposition::Infrastructure
                } else {
                    CaseDisposition::Cancelled
                })
            );
            assert_eq!(coordinator.not_run(2), Some(EndReason::AdmissionClosed));
        }
    }
}

#[test]
fn infrastructure_has_precedence_over_cancellation_and_judge_results() {
    for infra_first in [false, true] {
        let mut coordinator = Coordinator::new(2);
        let now = Instant::now();
        coordinator.case_started(now).unwrap();
        coordinator.interactor_exited(now).unwrap();
        if infra_first {
            coordinator.infrastructure();
        }
        coordinator.cancel();
        coordinator.judged(CaseDisposition::Accepted).unwrap();
        coordinator.boundary_complete(99).unwrap();
        coordinator.solution_failed().unwrap();
        if !infra_first {
            coordinator.infrastructure();
        }
        coordinator.begin_finalizing().unwrap();
        coordinator.finish().unwrap();
        assert_eq!(
            coordinator.cases()[0].disposition,
            Some(CaseDisposition::Infrastructure)
        );
        assert_eq!(coordinator.not_run(1), Some(EndReason::AdmissionClosed));
    }
}

#[test]
fn the_wall_charge_stops_at_interactor_exit() {
    let mut coordinator = Coordinator::new(1);
    let now = Instant::now();
    coordinator.case_started(now).unwrap();
    assert_eq!(coordinator.cases()[0].charged_wall, None);
    coordinator
        .interactor_exited(now + Duration::from_millis(123))
        .unwrap();
    coordinator.judged(CaseDisposition::Accepted).unwrap();
    coordinator.boundary_complete(0).unwrap();
    coordinator.begin_finalizing().unwrap();
    coordinator.finish().unwrap();
    assert_eq!(
        coordinator.cases()[0].charged_wall,
        Some(Duration::from_millis(123))
    );
}

#[test]
fn invalid_transitions_leave_the_current_case_provisional() {
    let mut coordinator = Coordinator::new(2);
    let now = Instant::now();
    assert!(coordinator.interactor_exited(now).is_err());
    assert!(coordinator.boundary_complete(0).is_err());
    assert!(coordinator.judged(CaseDisposition::Accepted).is_err());
    assert!(coordinator.begin_finalizing().is_err());
    assert!(coordinator.finish().is_err());
    coordinator.case_started(now).unwrap();
    assert!(coordinator.case_started(now).is_err());
    assert!(
        coordinator
            .interactor_exited(now - Duration::from_millis(1))
            .is_err()
    );
    coordinator.interactor_exited(now).unwrap();
    assert!(coordinator.interactor_exited(now).is_err());
    assert!(coordinator.judged(CaseDisposition::SolutionFailed).is_err());
    coordinator.judged(CaseDisposition::Accepted).unwrap();
    assert!(coordinator.judged(CaseDisposition::Accepted).is_err());
    assert!(coordinator.case_started(now).is_err());
    coordinator.boundary_complete(0).unwrap();
    assert!(coordinator.boundary_complete(0).is_err());
    assert!(coordinator.begin_finalizing().is_err());
    assert!(!coordinator.cases()[0].final_verdict);
    assert_eq!(coordinator.next_position(), Some(1));
}

#[test]
fn empty_and_pre_admission_cancelled_sessions_start_no_case() {
    let mut empty = Coordinator::new(0);
    assert_eq!(empty.state(), State::Finished);
    assert_eq!(empty.next_position(), None);
    empty.cancel();
    assert_eq!(empty.end_reason(), None);
    for count in [1, 3] {
        let mut coordinator = Coordinator::new(count);
        coordinator.cancel();
        assert_eq!(coordinator.next_position(), None);
        coordinator.finish().unwrap();
        assert!(coordinator.cases().is_empty());
        for position in 0..count {
            assert_eq!(
                coordinator.not_run(position),
                Some(EndReason::AdmissionClosed)
            );
        }
    }
}

#[test]
fn rejected_preparation_ends_at_the_unstarted_member_without_revising_acceptance() {
    for previous in [false, true] {
        let mut coordinator = Coordinator::new(3);
        let now = Instant::now();
        if previous {
            coordinator.case_started(now).unwrap();
            coordinator.interactor_exited(now).unwrap();
            coordinator.boundary_complete(0).unwrap();
            coordinator.judged(CaseDisposition::Accepted).unwrap();
        }
        coordinator.reject_next().unwrap();
        let ending = usize::from(previous);
        assert_eq!(coordinator.ended_by(), Some(ending));
        assert_eq!(coordinator.next_position(), None);
        if previous {
            coordinator.begin_finalizing().unwrap();
        }
        coordinator.finish().unwrap();
        if previous {
            assert_eq!(
                coordinator.cases()[0].disposition,
                Some(CaseDisposition::Accepted)
            );
            assert!(coordinator.cases()[0].final_verdict);
        }
        assert_eq!(
            coordinator.not_run(ending + 1),
            Some(EndReason::SessionEnded)
        );
        assert!(coordinator.reject_next().is_err());
    }
}
