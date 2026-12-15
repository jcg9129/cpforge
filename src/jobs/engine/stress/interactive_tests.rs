//! T1–T7 use closed session verdicts, independent of platform execution.
use super::*;
use crate::report::{self as r, SessionVerdict as V};

/// Feed the closed coordinator record through the same classification and
/// admission gate used by the engine, without consulting any run summary.
fn retire_closed_session(
    record: &r::interactive::builder::RecordBuilder,
    candidate: bool,
    expected: (IterationClass, BatchRole, &'static str),
) {
    use crate::supervisor::session::{Fact, Role};
    let reduced = record.reduction();
    let template = |role| RunTemplate::new(role, 4096, 1024).unwrap();
    let checking = record.authority.checking != r::InteractiveChecking::Interactor;
    let templates = BatchTemplates::new(
        template(BatchRole::Generator),
        None,
        Some(template(BatchRole::Brute)),
        template(BatchRole::Candidate),
        checking.then(|| template(BatchRole::Checker)),
    )
    .unwrap()
    .interactive(template(BatchRole::BruteInteractor))
    .unwrap();
    let mut admission = StressAdmission::new(
        templates,
        Schedule::Replay {
            iteration: 0,
            seed: 0,
        },
        CancelState::new(),
        true,
        Box::<MonotonicClock>::default(),
    )
    .unwrap();
    let mut live = admission.admit().unwrap();
    let completion = RunCompletion {
        started: true,
        captured_bytes: 0,
        gate: RunGate::Continue,
        retention_refused: false,
    };
    assert_eq!(
        live.admit_run().unwrap().unwrap().id.role,
        BatchRole::Generator
    );
    live.record_finalized(completion).unwrap();
    if candidate {
        assert_eq!(live.admit_run().unwrap().unwrap().id.role, BatchRole::Brute);
        let mut roles = vec![BatchRole::Brute, BatchRole::BruteInteractor];
        if checking {
            roles.push(BatchRole::BruteChecker);
        }
        live.session_finalized(
            &roles
                .into_iter()
                .map(|role| (role, completion))
                .collect::<Vec<_>>(),
        )
        .unwrap();
    }
    let side = if candidate {
        BatchRole::Candidate
    } else {
        BatchRole::Brute
    };
    assert_eq!(live.admit_run().unwrap().unwrap().id.role, side);
    let mut completions: Vec<_> = record
        .events
        .iter()
        .filter_map(|event| {
            let Fact::Started { role } = event.fact else {
                return None;
            };
            let role = match (candidate, role) {
                (false, Role::S) => BatchRole::Brute,
                (false, Role::I) => BatchRole::BruteInteractor,
                (false, Role::Checker) => BatchRole::BruteChecker,
                (true, Role::S) => BatchRole::Candidate,
                (true, Role::I) => BatchRole::CandidateInteractor,
                (true, Role::Checker) => BatchRole::CandidateChecker,
            };
            Some((role, completion))
        })
        .collect();
    completions.sort_by_key(|(role, _)| role.index());
    completions.last_mut().unwrap().1.gate = RunGate::Decided;
    live.session_finalized(&completions).unwrap();
    assert!(
        live.admit_run().unwrap().is_none(),
        "no candidate after a failed brute"
    );
    let evidence = BatchEvidence {
        from_input: true,
        runs: &[],
        check: None,
        validation: None,
        invalid_answer: false,
        min_score: None,
    };
    let failed = session(&reduced.verdict, checking);
    let decision = if candidate {
        live.classify_interactive(&evidence, Some(session(&V::Passed, checking)), Some(failed))
    } else {
        live.classify_interactive(&evidence, Some(failed), None)
    };
    assert_eq!(
        (decision.class, decision.role, decision.reason),
        (expected.0, Some(expected.1), expected.2)
    );
    assert!(!decision.invariant);
    live.begin_retirement(decision.class)
        .unwrap()
        .complete(None, false)
        .unwrap();
    assert_eq!(admission.counters().retired, 1);
    assert_eq!(admission.counters().classes[expected.0.index()], 1);
}

#[test]
fn closed_memory_and_cpu_facts_gate_stress_sessions_in_every_mode() {
    use crate::supervisor::session::{Fact, Role, StopCause, Teardown, ValidationResult};
    use crate::supervisor::{CpuLimitEvidence, Termination};
    for mode in [
        r::InteractiveChecking::Interactor,
        r::InteractiveChecking::Checker,
        r::InteractiveChecking::InteractorChecker,
    ] {
        for candidate in [false, true] {
            for role in [Role::S, Role::I, Role::Checker] {
                if role == Role::Checker && mode == r::InteractiveChecking::Interactor {
                    continue;
                }
                for memory in [false, true] {
                    let mut record = r::interactive::builder::RecordBuilder::new(mode);
                    if role == Role::Checker {
                        record.finish_role(
                            Role::S,
                            ValidationResult::Ok(
                                crate::supervisor::session::AuthorityResult::Passed,
                            ),
                        );
                        record.finish_role(
                            Role::I,
                            ValidationResult::Ok(
                                crate::supervisor::session::AuthorityResult::Passed,
                            ),
                        );
                        record.decide_checker();
                    }
                    record.exit(
                        role,
                        if memory {
                            Termination::Exited { code: 0 }
                        } else {
                            Termination::Signalled {
                                signal: 24,
                                core_dumped: false,
                            }
                        },
                    );
                    let event = record.events.iter_mut().find(|event| matches!(event.fact, Fact::RootExited { role: r, .. } if r == role)).unwrap();
                    if let Fact::RootExited {
                        memory_limit,
                        cpu_limit,
                        ..
                    } = &mut event.fact
                    {
                        *memory_limit = memory;
                        *cpu_limit = (!memory).then_some(CpuLimitEvidence {
                            signal: 24,
                            cpu_us: 2_000_000,
                        });
                    }
                    if role != Role::Checker {
                        record.wakeup(vec![Fact::StopRequested {
                            role: if role == Role::S { Role::I } else { Role::S },
                            cause: StopCause::Teardown(Teardown::PeerDecided),
                        }]);
                    }
                    record.close();
                    assert!(
                        !record
                            .events
                            .iter()
                            .any(|event| matches!(event.fact, Fact::AuthorityComplete { .. }))
                    );
                    if role != Role::S {
                        assert!(record.events.iter().any(|event| matches!(event.fact, Fact::ValidationDone { role: r, outcome: ValidationResult::NotRead } if r == role)));
                    }
                    if role == Role::I {
                        assert!(!record.events.iter().any(|event| matches!(
                            event.fact,
                            Fact::Started {
                                role: Role::Checker
                            }
                        )));
                    }
                    let class = if role == Role::S {
                        if candidate {
                            IterationClass::CandidateFailure
                        } else {
                            IterationClass::OracleFailure
                        }
                    } else {
                        IterationClass::JudgeFailure
                    };
                    let deciding = match (candidate, role) {
                        (false, Role::S) => BatchRole::Brute,
                        (false, Role::I) => BatchRole::BruteInteractor,
                        (false, Role::Checker) => BatchRole::BruteChecker,
                        (true, Role::S) => BatchRole::Candidate,
                        (true, Role::I) => BatchRole::CandidateInteractor,
                        (true, Role::Checker) => BatchRole::CandidateChecker,
                    };
                    retire_closed_session(
                        &record,
                        candidate,
                        (
                            class,
                            deciding,
                            if memory {
                                "memory_limit"
                            } else {
                                "cpu_time_limit"
                            },
                        ),
                    );
                }
            }
        }
    }
}

#[test]
fn sampled_stop_arbitration_and_commitment_feed_stress_retirement() {
    use crate::supervisor::session::{Fact, OwnLimit, Role, StopCause, Teardown};
    let memory = Fact::StopRequested {
        role: Role::S,
        cause: StopCause::OwnLimit(OwnLimit::Memory),
    };
    for other in [
        StopCause::OwnLimit(OwnLimit::Wall),
        StopCause::OwnLimit(OwnLimit::DialogueOutput),
        StopCause::PeerAllowanceExpired,
        StopCause::SessionLimit,
        StopCause::Idle,
        StopCause::Teardown(Teardown::Cancel),
    ] {
        for memory_first in [false, true] {
            let mut record =
                r::interactive::builder::RecordBuilder::new(r::InteractiveChecking::Interactor);
            let trigger = if other == StopCause::Teardown(Teardown::Cancel) {
                Fact::CancelRequested
            } else {
                Fact::StopRequested {
                    role: Role::S,
                    cause: other,
                }
            };
            if other == StopCause::PeerAllowanceExpired {
                record.finish_role(
                    Role::I,
                    crate::supervisor::session::ValidationResult::Ok(
                        crate::supervisor::session::AuthorityResult::Passed,
                    ),
                );
            }
            record.wakeup(if memory_first {
                vec![memory.clone(), trigger]
            } else {
                vec![trigger, memory.clone()]
            });
            record.close();
            let (class, reason) = match other {
                StopCause::OwnLimit(OwnLimit::Wall) => {
                    (IterationClass::OracleFailure, "wall_deadline")
                }
                StopCause::OwnLimit(OwnLimit::DialogueOutput) => {
                    (IterationClass::OracleFailure, "output_budget")
                }
                StopCause::Teardown(Teardown::Cancel) => (IterationClass::Cancelled, "cancelled"),
                _ => (IterationClass::OracleFailure, "memory_limit"),
            };
            retire_closed_session(&record, false, (class, BatchRole::Brute, reason));
        }
    }
    let mut record =
        r::interactive::builder::RecordBuilder::new(r::InteractiveChecking::Interactor);
    record.wakeup(vec![memory]);
    let mut snapshot = record.clone();
    snapshot.close();
    let committed = snapshot.reduction();
    record.wakeup(vec![Fact::StopRequested {
        role: Role::S,
        cause: StopCause::OwnLimit(OwnLimit::Wall),
    }]);
    record.close();
    assert_eq!(record.reduction(), committed);
    retire_closed_session(
        &record,
        false,
        (
            IterationClass::OracleFailure,
            BatchRole::Brute,
            "memory_limit",
        ),
    );
}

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
        (
            V::Scored {
                raw: score("100"),
                scale: score("100"),
                role: r::JudgeRole::Checker,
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
    use IterationClass::{
        Cancelled as X, CandidateFailure as F, Infrastructure as I, JudgeFailure as J,
        OracleFailure as O, Passed as P,
    };
    // Each row is a brute verdict; columns are candidate verdicts in verdicts() order:
    // OK, WA, PE, partial, full(1), full(100), wall, output, runtime, limit,
    // idle, judge failure, unchecked, cancelled, infrastructure, internal policy.
    // T1/T2/T4 override solution failures. Only OK and full-scale scores
    // satisfy reference success (§3.4); the remaining solution rows hit T5.
    let expected_classes = [
        [P, F, F, F, P, P, F, F, F, F, F, J, J, X, I, I], // OK
        [O, O, O, O, O, O, O, O, O, O, O, J, J, X, I, I], // WA
        [O, O, O, O, O, O, O, O, O, O, O, J, J, X, I, I], // PE
        [O, O, O, O, O, O, O, O, O, O, O, J, J, X, I, I], // partial
        [P, F, F, F, P, P, F, F, F, F, F, J, J, X, I, I], // full(1)
        [P, F, F, F, P, P, F, F, F, F, F, J, J, X, I, I], // full(100)
        [O, O, O, O, O, O, O, O, O, O, O, J, J, X, I, I], // wall
        [O, O, O, O, O, O, O, O, O, O, O, J, J, X, I, I], // output
        [O, O, O, O, O, O, O, O, O, O, O, J, J, X, I, I], // runtime
        [O, O, O, O, O, O, O, O, O, O, O, J, J, X, I, I], // limit
        [O, O, O, O, O, O, O, O, O, O, O, J, J, X, I, I], // idle
        [J, J, J, J, J, J, J, J, J, J, J, J, J, X, I, I], // judge failure
        [J, J, J, J, J, J, J, J, J, J, J, J, J, X, I, I], // unchecked
        [X, X, X, X, X, X, X, X, X, X, X, X, X, X, I, I], // cancelled
        [I, I, I, I, I, I, I, I, I, I, I, I, I, I, I, I], // infrastructure
        [I, I, I, I, I, I, I, I, I, I, I, I, I, I, I, I], // internal policy
    ];
    // Without a candidate, a successful reference is incomplete evidence.
    let brute_only = [
        (I, "invariant", true),
        (O, "wrong_answer", false),
        (O, "presentation_error", false),
        (O, "score_below_scale", false),
        (I, "invariant", true),
        (I, "invariant", true),
        (O, "wall_deadline", false),
        (O, "output_budget", false),
        (O, "runtime_error", false),
        (O, "session_limit", false),
        (O, "idle", false),
        (J, "declared_fail", false),
        (J, "checking_unverified", false),
        (X, "cancelled", false),
        (I, "infrastructure", false),
        (I, "internal_policy_error", true),
    ];
    let cases = verdicts();
    assert_eq!(cases.len(), expected_classes.len());
    assert_eq!(cases.len(), brute_only.len());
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
        for ((verdict, candidate_class, reason), expected) in cases.iter().zip(brute_only) {
            let candidate = classify_interactive(
                &evidence,
                Some(session(&V::Passed, checker)),
                Some(session(verdict, checker)),
                None,
            );
            assert_eq!(candidate.class, *candidate_class, "{verdict:?}");
            assert_eq!(candidate.reason, *reason);
            let brute =
                classify_interactive(&evidence, Some(session(verdict, checker)), None, None);
            assert_eq!(
                (brute.class, brute.reason, brute.invariant),
                expected,
                "brute={verdict:?}, checker={checker}"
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
        for ((brute_verdict, _, _), row) in cases.iter().zip(expected_classes) {
            for ((candidate_verdict, _, _), expected) in cases.iter().zip(row) {
                let result = classify_interactive(
                    &evidence,
                    Some(session(brute_verdict, checker)),
                    Some(session(candidate_verdict, checker)),
                    None,
                );
                assert_eq!(
                    result.class, expected,
                    "brute={brute_verdict:?}, candidate={candidate_verdict:?}, checker={checker}"
                );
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
