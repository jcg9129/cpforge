use super::*;
use crate::report::{
    self as r, InteractiveChecking as Checking, JudgeProfile, JudgeReason as Reason,
};
use crate::supervisor::{
    self as s,
    session::{
        AuthorityResult, CheckerSkipReason, Fact, InfrastructureDetail, InfrastructureKind, Role,
        RunRecord, SessionSpec, ValidationResult,
    },
};
use cpf_fixture::harness::fixture_path;
use std::process::{Command, Stdio};

// Process-wide supervisor state and descriptor setup are exercised in a single
// test thread. The parent supplies a real-time bound even if the runtime blocks.
fn isolated(name: &str, body: impl FnOnce()) {
    const CHILD: &str = "CPF_CONNECTED_JUDGE_CHILD";
    if std::env::var(CHILD).as_deref() == Ok(name) {
        s::init_process().unwrap();
        body();
        return;
    }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            &format!("jobs::engine::tests::connected_tests::{name}"),
            "--test-threads=1",
            "--nocapture",
        ])
        .env(CHILD, name)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if child.try_wait().unwrap().is_some() {
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "{output:?}"
            );
            return;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("judge test timed out");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn program(cwd: PathBuf, args: &[&str]) -> s::ProgramSpec {
    s::ProgramSpec {
        program: fixture_path(),
        args: args.iter().map(|arg| (*arg).into()).collect(),
        cwd,
        env: Vec::new(),
        stdin: s::StdinSpec::Null,
        stdout: s::OutputSpec::Null,
        stderr: s::OutputSpec::Null,
        limits: Vec::new(),
        measure: Vec::new(),
    }
}
#[derive(Default)]
struct Case {
    checker: Option<(JudgeProfile, &'static str)>,
    cleanup: [Option<s::Cleanup>; 2],
    checker_cleanup: Option<s::Cleanup>,
    cancel_decision: bool,
    extraction_failure: Option<Role>,
    small_budget: bool,
    solution_failure: bool,
    checker_spawn_failure: bool,
    points: bool,
    short_wall: bool,
    native: Option<(PathBuf, PathBuf)>,
}
async fn run(f: &Fixture, mode: Checking, interactor: &str, case: Case) -> Box<JudgedSession> {
    let job = f.job(
        if case.small_budget { 4096 } else { 256 << 20 },
        PrunePolicy::default(),
    );
    let budget = job.budget.clone();
    let i_dir = job.dir.join("i");
    let c_dir = job.dir.join("c");
    let s_cwd = job.dir.join("s").join("cwd");
    std::fs::create_dir_all(&s_cwd).unwrap();
    let input = job.dir.join("frozen-input");
    let answer = job.dir.join("frozen-answer");
    std::fs::write(&input, b"input\n").unwrap();
    std::fs::write(&answer, b"answer\n").unwrap();
    if let Some(role) = case.extraction_failure {
        let directory = if role == Role::I { &i_dir } else { &c_dir };
        std::fs::create_dir_all(directory.join("judge")).unwrap();
        // Exclusive extraction must fail even though the judge file is valid.
        std::fs::write(directory.join("judge").join("report"), b"collision").unwrap();
    }
    let mut spec = SessionSpec::new(
        program(
            s_cwd,
            if case.solution_failure {
                &["echo", "exit:1"]
            } else {
                &["echo"]
            },
        ),
        program(i_dir.join("cwd"), &["judge", "interactor", interactor]),
        Duration::from_secs(3),
    );
    if case.short_wall {
        spec.wall_deadline = Duration::from_millis(100);
        spec.interactor_allowance = Duration::ZERO;
    }
    if let Some((interactor, _)) = &case.native {
        spec.interactor.program = interactor.clone();
        spec.interactor.args.clear();
    }
    spec.creator = Some(Arc::new(s::Creator::start().unwrap()));
    spec.cleanup_override = case.cleanup;
    let cancel = spec.cancel.clone();
    let checker = case.checker.map(|(profile, scenario)| {
        let mut program = program(
            c_dir.join("cwd"),
            &[
                "judge",
                if profile == JudgeProfile::Simple {
                    "simple"
                } else {
                    "checker"
                },
                scenario,
            ],
        );
        if let Some((_, checker)) = &case.native {
            program.program = checker.clone();
            program.args.clear();
        }
        if case.checker_spawn_failure {
            program.program = job.dir.join("absent-checker");
        }
        Box::new(SessionChecker {
            program,
            profile,
            wall_deadline: Duration::from_millis(if scenario == "hold" { 100 } else { 3000 }),
            spawn_options: s::SpawnOptions::default(),
        })
    });
    let judging = Box::new(SessionJudging {
        checking: mode,
        scoring: if case.points {
            r::Scoring::Points {
                scale: r::Score::parse("1").unwrap(),
                aggregation: r::Aggregation::Sum,
            }
        } else {
            r::Scoring::PassFail
        },
        input,
        answer: Some(answer),
        checker,
        owner: job.owner.clone(),
        budget: budget.clone(),
        cwd_bytes: 1,
        early_reader_close: false,
        checker_cleanup: case.checker_cleanup,
        before_checker: case.cancel_decision.then_some(cancel),
    });
    let outcome = run_judged_session(spec, judging).await.unwrap();
    closed(&outcome, mode);
    drop(job);
    released_budget(&budget).await;
    outcome
}
fn validation(outcome: &JudgedSession, role: Role) -> &ValidationResult {
    outcome
        .execution
        .record
        .events()
        .iter()
        .find_map(|e| match &e.fact {
            Fact::ValidationDone { role: r, outcome } if *r == role => Some(outcome),
            _ => None,
        })
        .expect("started judge validation")
}
fn authority(outcome: &JudgedSession) -> Option<&AuthorityResult> {
    outcome
        .execution
        .record
        .events()
        .iter()
        .find_map(|e| match &e.fact {
            Fact::AuthorityComplete { result } => Some(result),
            _ => None,
        })
}
fn skipped(outcome: &JudgedSession, expected: CheckerSkipReason) {
    assert!(
        outcome
            .execution
            .record
            .events()
            .iter()
            .any(|e| e.fact == Fact::CheckerSkipped { reason: expected })
    );
}
fn closed(outcome: &JudgedSession, mode: Checking) {
    let record = &outcome.execution.record;
    let events = record.events();
    assert!(events.len() <= 17, "{record:?}");
    assert!(record.to_json().len() <= 16 * 1024);
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event.obs_seq, index as u64);
    }
    for role in [Role::S, Role::I, Role::Checker] {
        let starts: Vec<_> = events.iter().filter(|e| matches!(e.fact, Fact::Started { role: r } | Fact::NotStarted { role: r, .. } if r == role) || (role == Role::Checker && matches!(e.fact, Fact::CheckerSkipped { .. }))).collect();
        assert_eq!(
            starts.len(),
            usize::from(role != Role::Checker || mode != Checking::Interactor),
            "{record:?}"
        );
        if starts
            .first()
            .is_some_and(|e| matches!(e.fact, Fact::Started { .. }))
        {
            let exits: Vec<_> = events
                .iter()
                .filter(|e| matches!(e.fact, Fact::RootExited { role: r, .. } if r == role))
                .collect();
            let cleanups: Vec<_> = events
                .iter()
                .filter(|e| matches!(e.fact, Fact::CleanupResult { role: r, .. } if r == role))
                .collect();
            assert_eq!(exits.len(), 1);
            assert_eq!(cleanups.len(), 1);
            assert!(exits[0].obs_seq < cleanups[0].obs_seq);
            if role != Role::S {
                let validations: Vec<_> = events
                    .iter()
                    .filter(|e| matches!(e.fact, Fact::ValidationDone { role: r, .. } if r == role))
                    .collect();
                assert_eq!(validations.len(), 1);
                assert!(cleanups[0].obs_seq < validations[0].obs_seq);
                assert_eq!(validations[0].decision_pos, exits[0].obs_seq);
            }
        }
    }
    assert!(
        events
            .iter()
            .filter(|e| matches!(e.fact, Fact::Infrastructure { .. }))
            .count()
            <= 1
    );
    for (index, event) in events.iter().enumerate() {
        if let Fact::AuthorityComplete { result } = &event.fact {
            assert!(index > 0);
            assert!(
                matches!(&events[index - 1].fact, Fact::ValidationDone { outcome: ValidationResult::Ok(r), .. } if r == result)
            );
            assert_eq!(event.decision_pos, events[index - 1].decision_pos);
        }
        if matches!(
            event.fact,
            Fact::Started {
                role: Role::Checker
            } | Fact::NotStarted {
                role: Role::Checker,
                ..
            } | Fact::CheckerSkipped { .. }
        ) {
            // A never-started interactor has no cleanup or validation prerequisite.
            if events
                .iter()
                .any(|e| matches!(e.fact, Fact::Started { role: Role::I }))
            {
                for role in [Role::S, Role::I] {
                    assert!(events[..index].iter().any(
                        |e| matches!(e.fact, Fact::CleanupResult { role: r, .. } if r == role)
                    ));
                }
                assert!(
                    events[..index]
                        .iter()
                        .any(|e| matches!(e.fact, Fact::ValidationDone { role: Role::I, .. }))
                );
            }
        }
    }
}
#[test]
fn authority_modes_and_checker_copies() {
    isolated("authority_modes_and_checker_copies", || {
        run_test(move || async move {
            let f = Fixture::new();
            for mode in [
                Checking::Interactor,
                Checking::Checker,
                Checking::InteractorChecker,
            ] {
                for profile in [JudgeProfile::Testlib, JudgeProfile::Simple] {
                    let case = Case {
                        checker: (mode != Checking::Interactor).then_some((profile, "accepted")),
                        ..Case::default()
                    };
                    let outcome = run(&f, mode, "accepted", case).await;
                    assert_eq!(authority(&outcome), Some(&AuthorityResult::Passed));
                    assert_eq!(
                        std::fs::read(outcome.tout.as_ref().unwrap()).unwrap(),
                        b"session-output\n"
                    );
                    assert_eq!(
                        validation(&outcome, Role::I),
                        &ValidationResult::Ok(AuthorityResult::Passed)
                    );
                    if mode != Checking::Interactor {
                        assert_eq!(
                            validation(&outcome, Role::Checker),
                            &ValidationResult::Ok(AuthorityResult::Passed)
                        );
                    }
                }
            }
            let outcome = run(
                &f,
                Checking::Checker,
                "accepted",
                Case {
                    checker: Some((JudgeProfile::Testlib, "wa")),
                    ..Case::default()
                },
            )
            .await;
            assert_eq!(
                authority(&outcome),
                Some(&AuthorityResult::Failed {
                    kind: r::JudgeFail::WrongAnswer
                })
            );
            for mode in [Checking::Interactor, Checking::Checker] {
                let outcome = run(
                    &f,
                    mode,
                    "large",
                    Case {
                        checker: (mode != Checking::Interactor)
                            .then_some((JudgeProfile::Testlib, "accepted")),
                        ..Case::default()
                    },
                )
                .await;
                assert_eq!(authority(&outcome), Some(&AuthorityResult::Passed));
                assert!(outcome.notes.contains(&(Role::I, r::RunNote::CwdOverflow)));
                assert_eq!(
                    std::fs::metadata(outcome.tout.unwrap()).unwrap().len(),
                    1024 * 1024
                );
            }
        })
    });
}
#[test]
fn tout_rejections_precede_extraction() {
    isolated("tout_rejections_precede_extraction", || {
        run_test(move || async move {
            let f = Fixture::new();
            for (scenario, reason) in [
                ("deleted", Reason::ToutMissing),
                ("overflow", Reason::ToutTooLarge),
                ("symlink", Reason::ToutNotRegular),
                ("unreadable", Reason::ToutUnreadable),
            ] {
                let outcome = run(
                    &f,
                    Checking::Checker,
                    scenario,
                    Case {
                        checker: Some((JudgeProfile::Simple, "accepted")),
                        ..Case::default()
                    },
                )
                .await;
                assert_eq!(
                    validation(&outcome, Role::I),
                    &ValidationResult::Failed {
                        class: r::JudgeFailClass::ArtefactInvalid,
                        reason
                    }
                );
                assert!(outcome.interactor_evidence.is_none());
                assert!(outcome.tout.is_none());
                assert!(authority(&outcome).is_none());
                assert!(
                    !outcome
                        .execution
                        .record
                        .events()
                        .iter()
                        .any(|e| matches!(e.fact, Fact::Infrastructure { .. }))
                );
                skipped(&outcome, CheckerSkipReason::NotEligible);
            }
        })
    });
}
#[test]
fn cleanup_precedes_all_judge_reads() {
    isolated("cleanup_precedes_all_judge_reads", || {
        run_test(move || async move {
            let f = Fixture::new();
            let unverified = s::Cleanup::Unverified {
                reason: s::UnverifiedReason::Io,
            };
            for cleanup in [unverified, s::Cleanup::Incomplete { survivors: 1 }] {
                let outcome = run(
                    &f,
                    Checking::Checker,
                    "deleted",
                    Case {
                        checker: Some((JudgeProfile::Testlib, "accepted")),
                        cleanup: [None, Some(cleanup)],
                        ..Case::default()
                    },
                )
                .await;
                assert_eq!(
                    validation(&outcome, Role::I),
                    if cleanup == unverified {
                        &ValidationResult::Unverified
                    } else {
                        &ValidationResult::NotRead
                    }
                );
                assert!(outcome.interactor_evidence.is_none());
                assert!(outcome.tout.is_none());
                skipped(&outcome, CheckerSkipReason::NotEligible);
            }
            for profile in [JudgeProfile::Simple, JudgeProfile::Testlib] {
                let outcome = run(
                    &f,
                    Checking::Checker,
                    "accepted",
                    Case {
                        checker: Some((profile, "accepted")),
                        checker_cleanup: Some(unverified),
                        ..Case::default()
                    },
                )
                .await;
                assert_eq!(
                    validation(&outcome, Role::Checker),
                    &ValidationResult::Unverified
                );
                assert!(authority(&outcome).is_none());
                assert!(outcome.checker_evidence.is_none());
            }
            let stopped = run(
                &f,
                Checking::Checker,
                "hold",
                Case {
                    short_wall: true,
                    checker: Some((JudgeProfile::Simple, "accepted")),
                    ..Case::default()
                },
            )
            .await;
            assert_eq!(validation(&stopped, Role::I), &ValidationResult::NotRead);
            let incomplete = run(
                &f,
                Checking::Checker,
                "accepted",
                Case {
                    checker: Some((JudgeProfile::Simple, "accepted")),
                    checker_cleanup: Some(s::Cleanup::Incomplete { survivors: 1 }),
                    ..Case::default()
                },
            )
            .await;
            assert_eq!(
                validation(&incomplete, Role::Checker),
                &ValidationResult::NotRead
            );
            let outcome = run(
                &f,
                Checking::Checker,
                "signal",
                Case {
                    checker: Some((JudgeProfile::Simple, "accepted")),
                    cleanup: [None, Some(unverified)],
                    ..Case::default()
                },
            )
            .await;
            assert_eq!(validation(&outcome, Role::I), &ValidationResult::NotRead);
            let outcome = run(
                &f,
                Checking::Checker,
                "accepted",
                Case {
                    checker: Some((JudgeProfile::Simple, "unsupported")),
                    checker_cleanup: Some(unverified),
                    ..Case::default()
                },
            )
            .await;
            assert_eq!(
                validation(&outcome, Role::Checker),
                &ValidationResult::NotRead
            );
        })
    });
}
#[test]
fn profile_failures_scores_and_authority_rows() {
    isolated("profile_failures_scores_and_authority_rows", || {
        run_test(move || async move {
            let f = Fixture::new();
            for (scenario, class, reason) in [
                (
                    "fail",
                    r::JudgeFailClass::DeclaredFail,
                    Reason::DeclaredFail,
                ),
                (
                    "malformed",
                    r::JudgeFailClass::ReportInvalid,
                    Reason::ReportMalformed,
                ),
                (
                    "missing-report",
                    r::JudgeFailClass::ReportInvalid,
                    Reason::ReportMissing,
                ),
                (
                    "disagreement",
                    r::JudgeFailClass::ReportInvalid,
                    Reason::Disagreement,
                ),
                (
                    "unsupported",
                    r::JudgeFailClass::ProtocolUnsupported,
                    Reason::ExitUnsupported,
                ),
                (
                    "points",
                    r::JudgeFailClass::ProtocolUnsupported,
                    Reason::PointsNotEnabled,
                ),
            ] {
                let outcome = run(
                    &f,
                    Checking::Checker,
                    scenario,
                    Case {
                        checker: Some((JudgeProfile::Testlib, "accepted")),
                        ..Case::default()
                    },
                )
                .await;
                assert_eq!(
                    validation(&outcome, Role::I),
                    &ValidationResult::Failed { class, reason }
                );
                skipped(&outcome, CheckerSkipReason::NotEligible);
            }
            for mode in [
                Checking::Interactor,
                Checking::Checker,
                Checking::InteractorChecker,
            ] {
                let outcome = run(
                    &f,
                    mode,
                    "points",
                    Case {
                        points: true,
                        checker: (mode != Checking::Interactor)
                            .then_some((JudgeProfile::Testlib, "accepted")),
                        ..Case::default()
                    },
                )
                .await;
                if mode == Checking::Interactor {
                    assert!(matches!(
                        authority(&outcome),
                        Some(AuthorityResult::Scored { .. })
                    ));
                } else {
                    assert_eq!(
                        validation(&outcome, Role::I),
                        &ValidationResult::Failed {
                            class: r::JudgeFailClass::ProtocolUnsupported,
                            reason: Reason::OutsideAuthority
                        }
                    );
                }
                let rejection = run(
                    &f,
                    mode,
                    "wa",
                    Case {
                        checker: (mode != Checking::Interactor)
                            .then_some((JudgeProfile::Testlib, "accepted")),
                        ..Case::default()
                    },
                )
                .await;
                assert!(authority(&rejection).is_none());
            }
            for scenario in ["fail", "pe", "points"] {
                let outcome = run(
                    &f,
                    Checking::Checker,
                    "accepted",
                    Case {
                        points: true,
                        checker: Some((JudgeProfile::Testlib, scenario)),
                        ..Case::default()
                    },
                )
                .await;
                if scenario == "fail" {
                    assert_eq!(
                        validation(&outcome, Role::Checker),
                        &ValidationResult::Failed {
                            class: r::JudgeFailClass::DeclaredFail,
                            reason: Reason::DeclaredFail
                        }
                    );
                    assert!(authority(&outcome).is_none());
                } else {
                    assert!(authority(&outcome).is_some());
                }
            }
        })
    });
}
#[test]
fn extraction_failures_and_checker_decisions() {
    isolated("extraction_failures_and_checker_decisions", || {
        run_test(move || async move {
            let f = Fixture::new();
            for mode in [Checking::Interactor, Checking::Checker] {
                let outcome = run(
                    &f,
                    mode,
                    "large",
                    Case {
                        small_budget: true,
                        checker: (mode != Checking::Interactor)
                            .then_some((JudgeProfile::Simple, "accepted")),
                        ..Case::default()
                    },
                )
                .await;
                assert_eq!(validation(&outcome, Role::I), &ValidationResult::NotRead);
                assert!(authority(&outcome).is_none());
                assert!(outcome.execution.record.events().iter().any(|e| matches!(
                    e.fact,
                    Fact::Infrastructure {
                        detail: InfrastructureDetail {
                            kind: InfrastructureKind::JudgeExtraction,
                            ..
                        },
                        ..
                    }
                )));
            }
            for cancel in [false, true] {
                for incomplete in [false, true] {
                    let outcome = run(
                        &f,
                        Checking::Checker,
                        "accepted",
                        Case {
                            extraction_failure: Some(Role::I),
                            cancel_decision: cancel,
                            cleanup: [
                                incomplete.then_some(s::Cleanup::Incomplete { survivors: 1 }),
                                None,
                            ],
                            checker: Some((JudgeProfile::Simple, "accepted")),
                            ..Case::default()
                        },
                    )
                    .await;
                    assert_eq!(validation(&outcome, Role::I), &ValidationResult::NotRead);
                    assert!(authority(&outcome).is_none());
                    let infrastructure = outcome
                        .execution
                        .record
                        .events()
                        .iter()
                        .find_map(|e| {
                            if let Fact::Infrastructure { suppressed, .. } = e.fact {
                                Some(suppressed)
                            } else {
                                None
                            }
                        })
                        .unwrap();
                    assert_eq!(infrastructure, u32::from(incomplete));
                    skipped(
                        &outcome,
                        if cancel {
                            CheckerSkipReason::Cancelled
                        } else {
                            CheckerSkipReason::NotEligible
                        },
                    );
                }
            }
            let outcome = run(
                &f,
                Checking::Checker,
                "accepted",
                Case {
                    extraction_failure: Some(Role::Checker),
                    checker: Some((JudgeProfile::Testlib, "accepted")),
                    ..Case::default()
                },
            )
            .await;
            assert_eq!(
                validation(&outcome, Role::Checker),
                &ValidationResult::NotRead
            );
            assert!(authority(&outcome).is_none());
            for case in [
                Case {
                    cancel_decision: true,
                    checker: Some((JudgeProfile::Simple, "accepted")),
                    ..Case::default()
                },
                Case {
                    solution_failure: true,
                    checker: Some((JudgeProfile::Simple, "accepted")),
                    ..Case::default()
                },
            ] {
                let cancelled = case.cancel_decision;
                let outcome = run(&f, Checking::Checker, "accepted", case).await;
                skipped(
                    &outcome,
                    if cancelled {
                        CheckerSkipReason::Cancelled
                    } else {
                        CheckerSkipReason::NotEligible
                    },
                );
            }
            let outcome = run(
                &f,
                Checking::Checker,
                "accepted",
                Case {
                    checker_spawn_failure: true,
                    checker: Some((JudgeProfile::Simple, "accepted")),
                    ..Case::default()
                },
            )
            .await;
            assert!(matches!(outcome.checker, Some(RunRecord::NotStarted(_))));
            let outcome = run(
                &f,
                Checking::Checker,
                "accepted",
                Case {
                    checker: Some((JudgeProfile::Simple, "hold")),
                    ..Case::default()
                },
            )
            .await;
            assert_eq!(
                validation(&outcome, Role::Checker),
                &ValidationResult::NotRead
            );
        })
    });
}

#[test]
fn pinned_testlib_interactor_and_followup() {
    isolated("pinned_testlib_interactor_and_followup", || {
        run_test(move || async move {
            let f = Fixture::new();
            let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join("testlib");
            let interactor = f.path("interactor");
            let checker = f.path("checker");
            for (output, interactive) in [(&interactor, true), (&checker, false)] {
                let mut compiler = Command::new(if cfg!(target_os = "macos") {
                    "g++-14"
                } else {
                    "g++"
                });
                compiler
                    .arg("-std=gnu++17")
                    .arg("-O0")
                    .arg("-I")
                    .arg(&fixtures);
                if interactive {
                    compiler.arg("-DCPF_INTERACTOR");
                }
                let output = compiler
                    .arg(fixtures.join("session.cpp"))
                    .arg("-o")
                    .arg(output)
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{output:?}");
            }
            let outcome = run(
                &f,
                Checking::Checker,
                "accepted",
                Case {
                    native: Some((interactor, checker)),
                    checker: Some((JudgeProfile::Testlib, "accepted")),
                    ..Case::default()
                },
            )
            .await;
            assert_eq!(authority(&outcome), Some(&AuthorityResult::Passed));
            assert_eq!(
                outcome
                    .interactor_evidence
                    .as_ref()
                    .unwrap()
                    .report
                    .encoding,
                Some(r::JudgeEncoding::Windows1251)
            );
            assert_eq!(
                outcome.checker_evidence.as_ref().unwrap().report.encoding,
                Some(r::JudgeEncoding::Windows1251)
            );
        })
    });
}
