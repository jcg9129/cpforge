//! T1–T7 use closed session verdicts, independent of platform execution.
use super::*;
use crate::report::{self as r, SessionVerdict as V};

fn verdicts() -> Vec<(V, IterationClass, &'static str)> {
    use IterationClass as C;
    let score = |s| r::Score::parse(s).unwrap();
    vec![
        (V::Passed, C::Passed, "passed"),
        (
            V::Rejected {
                fail: r::JudgeFail::WrongAnswer,
                role: r::JudgeRole::Interactor,
            },
            C::CandidateFailure,
            "wrong_answer",
        ),
        (
            V::Rejected {
                fail: r::JudgeFail::PresentationError,
                role: r::JudgeRole::Checker,
            },
            C::CandidateFailure,
            "presentation_error",
        ),
        (
            V::Scored {
                raw: score("0.5"),
                scale: score("1"),
                role: r::JudgeRole::Checker,
            },
            C::CandidateFailure,
            "score_below_threshold",
        ),
        (
            V::Scored {
                raw: score("1"),
                scale: score("1"),
                role: r::JudgeRole::Interactor,
            },
            C::Passed,
            "passed",
        ),
        (V::WallDeadline, C::CandidateFailure, "wall_deadline"),
        (V::OutputBudget, C::CandidateFailure, "output_budget"),
        (V::RuntimeError, C::CandidateFailure, "runtime_error"),
        (V::SessionLimit, C::CandidateFailure, "session_limit"),
        (V::Idle, C::CandidateFailure, "idle"),
        (
            V::CheckerFailed {
                class: r::JudgeFailClass::DeclaredFail,
                role: r::JudgeRole::Interactor,
                reason: r::JudgeReason::DeclaredFail,
            },
            C::JudgeFailure,
            "declared_fail",
        ),
        (
            V::Unchecked {
                reason: r::SessionUnchecked::CheckingUnverified,
            },
            C::JudgeFailure,
            "checking_unverified",
        ),
        (V::Cancelled, C::Cancelled, "cancelled"),
        (V::Infrastructure, C::Infrastructure, "infrastructure"),
        (
            V::InternalPolicyError,
            C::Infrastructure,
            "internal_policy_error",
        ),
    ]
}

#[test]
fn st_i01_every_terminal_session_verdict_on_both_sides() {
    let runs = [BatchRunEvidence {
        role: BatchRole::Generator,
        class: r::RunClass::ExitedZero,
        stdout_complete: true,
    }];
    let evidence = BatchEvidence {
        from_input: false,
        runs: &runs,
        check: None,
        validation: None,
        invalid_answer: false,
        min_score: None,
    };
    for checker in [false, true] {
        for (verdict, candidate_class, reason) in verdicts() {
            let candidate = classify_interactive(
                &evidence,
                Some(session(&V::Passed, checker)),
                Some(session(&verdict, checker)),
                None,
            );
            assert_eq!(candidate.class, candidate_class, "{verdict:?}");
            assert_eq!(candidate.reason, reason);
            let brute =
                classify_interactive(&evidence, Some(session(&verdict, checker)), None, None);
            if reference_success(&verdict) {
                assert!(brute.invariant); // A candidate must follow a successful reference.
                continue;
            }
            let expected = if candidate_class == IterationClass::CandidateFailure {
                IterationClass::OracleFailure
            } else {
                candidate_class
            };
            assert_eq!(brute.class, expected, "{verdict:?}");
            assert_eq!(
                brute.reason,
                if matches!(verdict, V::Scored { .. }) {
                    "score_below_scale"
                } else {
                    reason
                }
            );
            if matches!(verdict, V::Unchecked { .. }) {
                assert_eq!(
                    brute.role,
                    Some(if checker {
                        BatchRole::BruteChecker
                    } else {
                        BatchRole::BruteInteractor
                    })
                );
            }
        }
        // Cross-session precedence: T1, T2 and T4 precede any solution failure.
        for (brute_verdict, _, _) in verdicts() {
            for (candidate_verdict, _, _) in verdicts() {
                let result = classify_interactive(
                    &evidence,
                    Some(session(&brute_verdict, checker)),
                    Some(session(&candidate_verdict, checker)),
                    None,
                );
                let pair = [&brute_verdict, &candidate_verdict];
                let expected = if pair
                    .iter()
                    .any(|v| matches!(v, V::Infrastructure | V::InternalPolicyError))
                {
                    Some(IterationClass::Infrastructure)
                } else if pair.contains(&&V::Cancelled) {
                    Some(IterationClass::Cancelled)
                } else if pair
                    .iter()
                    .any(|v| matches!(v, V::CheckerFailed { .. } | V::Unchecked { .. }))
                {
                    Some(IterationClass::JudgeFailure)
                } else {
                    None
                };
                if let Some(expected) = expected {
                    assert_eq!(result.class, expected);
                }
            }
        }
    }
}

#[test]
fn st_i01_reference_full_score_and_candidate_threshold_are_distinct() {
    let evidence = BatchEvidence {
        from_input: true,
        runs: &[],
        check: None,
        validation: None,
        invalid_answer: false,
        min_score: Some(r::Score::parse("0.5").unwrap()),
    };
    let partial = V::Scored {
        raw: r::Score::parse("0.5").unwrap(),
        scale: r::Score::parse("1").unwrap(),
        role: r::JudgeRole::Interactor,
    };
    assert_eq!(
        classify_interactive(
            &evidence,
            Some(session(&V::Passed, false)),
            Some(session(&partial, false)),
            None
        )
        .class,
        IterationClass::Passed
    );
    assert_eq!(
        classify_interactive(&evidence, Some(session(&partial, false)), None, None).class,
        IterationClass::OracleFailure
    );
}

#[test]
fn st_l01_interactive_admission_folds_exactly_eight_runs_and_retires() {
    let template = |role| RunTemplate::new(role, 4096, 1024).unwrap();
    let templates = BatchTemplates::new(
        template(BatchRole::Generator),
        Some(template(BatchRole::Validator)),
        Some(template(BatchRole::Brute)),
        template(BatchRole::Candidate),
        Some(template(BatchRole::Checker)),
    )
    .unwrap()
    .interactive(template(BatchRole::BruteInteractor))
    .unwrap();
    let mut admission = StressAdmission::new(
        templates,
        Schedule::Search {
            start_seed: 0,
            budget: SearchBudget {
                iterations: 100,
                time: Duration::from_secs(60),
            },
            keep_going: true,
        },
        CancelState::new(),
        true,
        Box::<MonotonicClock>::default(),
    )
    .unwrap();
    let completion = RunCompletion {
        started: true,
        captured_bytes: 0,
        gate: RunGate::Continue,
        retention_refused: false,
    };
    for k in 0..100 {
        let mut live = admission.admit().unwrap();
        assert_eq!(live.iteration(), k);
        for expected in [BatchRole::Generator, BatchRole::Validator] {
            assert_eq!(live.admit_run().unwrap().unwrap().id.role, expected);
            live.record_finalized(completion).unwrap();
        }
        for roles in [
            [
                BatchRole::Brute,
                BatchRole::BruteInteractor,
                BatchRole::BruteChecker,
            ],
            [
                BatchRole::Candidate,
                BatchRole::CandidateInteractor,
                BatchRole::CandidateChecker,
            ],
        ] {
            assert_eq!(live.admit_run().unwrap().unwrap().id.role, roles[0]);
            live.session_finalized(&roles.map(|role| (role, completion)))
                .unwrap();
        }
        assert!(live.admit_run().unwrap().is_none());
        live.begin_retirement(IterationClass::Passed)
            .unwrap()
            .complete(None, false)
            .unwrap();
    }
    assert_eq!(
        admission.admit().unwrap_err().reason,
        StopReason::Iterations
    );
    assert_eq!(admission.counters().retired, 100);
    assert_eq!(admission.counters().runs_admitted, 800);
    assert_eq!(admission.counters().runs_started, 800);
}

fn session(verdict: &V, checker: bool) -> SessionEvidence<'_> {
    SessionEvidence {
        verdict,
        infrastructure: None,
        unchecked_role: if checker {
            r::JudgeRole::Checker
        } else {
            r::JudgeRole::Interactor
        },
    }
}

#[test]
fn st_i01_session_infrastructure_preserves_the_cause_without_a_failed_root() {
    let evidence = BatchEvidence {
        from_input: true,
        runs: &[],
        check: None,
        validation: None,
        invalid_answer: false,
        min_score: None,
    };
    let cancelled = classify_interactive(&evidence, None, None, Some(BatchRole::Brute));
    assert_eq!(cancelled.class, IterationClass::Cancelled);
    assert_eq!(cancelled.role, None);
    for (kind, reason) in [
        (
            crate::supervisor::session::InfrastructureKind::JudgeExtraction,
            "judge_extraction",
        ),
        (
            crate::supervisor::session::InfrastructureKind::Transport,
            "transport",
        ),
    ] {
        let mut brute = session(&V::Infrastructure, false);
        brute.infrastructure = Some(kind);
        let result = classify_interactive(&evidence, Some(brute), None, None);
        assert_eq!(result.class, IterationClass::Infrastructure);
        assert_eq!(result.role, Some(BatchRole::Brute));
        assert_eq!(result.reason, reason);
    }
}

#[test]
fn st_i01_cancelled_follow_up_checker_is_the_deciding_run() {
    let runs = [
        BatchRole::Brute,
        BatchRole::BruteInteractor,
        BatchRole::BruteChecker,
        BatchRole::Candidate,
        BatchRole::CandidateInteractor,
        BatchRole::CandidateChecker,
    ]
    .map(|role| BatchRunEvidence {
        role,
        class: if role == BatchRole::CandidateChecker {
            r::RunClass::Cancelled
        } else {
            r::RunClass::ExitedZero
        },
        stdout_complete: true,
    });
    let evidence = BatchEvidence {
        from_input: true,
        runs: &runs,
        check: None,
        validation: None,
        invalid_answer: false,
        min_score: None,
    };
    let result = classify_interactive(
        &evidence,
        Some(session(&V::Passed, true)),
        Some(session(&V::Cancelled, true)),
        None,
    );
    assert_eq!(result.class, IterationClass::Cancelled);
    assert_eq!(result.role, Some(BatchRole::CandidateChecker));
}

#[test]
fn interactive_seed_derivation_matches_all_contract_vectors() {
    for (role, generator, expected) in [
        ("interactor", 0, 1070811988136109722),
        ("solution", 0, 1733034929431036035),
        ("interactor", u64::MAX, 9348864240263994029),
        ("solution", 1, 2190445126481607525),
    ] {
        assert_eq!(
            super::classification::derived_seed(role, generator),
            expected
        );
    }
}
