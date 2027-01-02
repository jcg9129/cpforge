use super::*;
use crate::report::{
    self as r, InteractiveChecking as Checking, JudgeProfile, JudgeReason as Reason,
};
use crate::supervisor::{
    self as s,
    session::{
        AuthorityResult, CheckerSkipReason, Event, Fact, InfrastructureDetail, InfrastructureKind,
        Provenance, Role, RunRecord, SessionSpec, StartFailure, StopCause, Teardown,
        ValidationResult,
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
    #[cfg(target_os = "macos")]
    memory_role: Option<Role>,
    checker: Option<(JudgeProfile, &'static str)>,
    cleanup: [Option<s::Cleanup>; 2],
    checker_cleanup: Option<s::Cleanup>,
    cancel_decision: bool,
    extraction_failure: Option<Role>,
    small_budget: bool,
    solution_failure: bool,
    pair_spawn_failure: [bool; 2],
    no_creator: bool,
    cancel_before_start: bool,
    checker_spawn_failure: bool,
    points: bool,
    short_wall: bool,
    native: Option<(PathBuf, PathBuf)>,
    preparation_cancel: Option<Preparation>,
    setup_error: Option<Preparation>,
}

#[derive(Clone, Copy)]
enum Preparation {
    CheckerDirectory,
    Scratch(Role),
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
    if let Some(preparation) = case.setup_error {
        match preparation {
            Preparation::CheckerDirectory => std::fs::write(&c_dir, b"collision").unwrap(),
            Preparation::Scratch(role) => {
                let cwd = if role == Role::I { &i_dir } else { &c_dir }.join("cwd");
                std::fs::create_dir_all(&cwd).unwrap();
                std::fs::write(cwd.join("report"), b"collision").unwrap();
            }
        }
    }
    if let Some(role) = case.extraction_failure {
        let directory = if role == Role::I { &i_dir } else { &c_dir };
        std::fs::create_dir_all(directory.join("judge")).unwrap();
        // Exclusive extraction must fail even though the judge file is valid.
        std::fs::write(directory.join("judge").join("report"), b"collision").unwrap();
    }
    let mut spec = SessionSpec::new(
        program(
            s_cwd,
            if case.pair_spawn_failure.contains(&true) {
                &["hold"]
            } else if case.solution_failure {
                &["echo", "exit:1"]
            } else {
                &["echo"]
            },
        ),
        program(i_dir.join("cwd"), &["judge", "interactor", interactor]),
        Duration::from_secs(3),
    );
    #[cfg(target_os = "macos")]
    if let Some(role @ (Role::S | Role::I)) = case.memory_role {
        sampled_memory_program(if role == Role::S {
            &mut spec.solution
        } else {
            &mut spec.interactor
        });
    }
    if case.short_wall {
        spec.wall_deadline = Duration::from_millis(100);
        spec.interactor_allowance = Duration::ZERO;
    }
    if let Some((interactor, _)) = &case.native {
        spec.interactor.program = interactor.clone();
        spec.interactor.args.clear();
    }
    if !case.no_creator {
        spec.creator = Some(Arc::new(s::Creator::start().unwrap()));
    }
    for (role, failed) in [Role::S, Role::I].into_iter().zip(case.pair_spawn_failure) {
        if failed {
            let program = if role == Role::S {
                &mut spec.solution
            } else {
                &mut spec.interactor
            };
            program.program = job.dir.join("absent-program");
        }
    }
    if case.cancel_before_start {
        spec.cancel.cancel();
    }
    spec.cleanup_override = case.cleanup;
    let cancel = spec.cancel.clone();
    // The worker cancels while it owns preparation, then stays blocked until
    // the coordinator has returned its closed record. This forces the outer
    // Creator::prepare cancellation result without relying on scheduling.
    let preparation_gate = case
        .preparation_cancel
        .map(|_| Arc::new(std::sync::Barrier::new(2)));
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
        #[cfg(target_os = "macos")]
        if case.memory_role == Some(Role::Checker) {
            sampled_memory_program(&mut program);
        }
        if case.checker_spawn_failure {
            program.program = job.dir.join("absent-checker");
        }
        Box::new(SessionChecker {
            program,
            profile,
            wall_deadline: Duration::from_millis(if scenario == "hold" { 100 } else { 3000 }),
            spawn_options: s::SpawnOptions::default(),
            resources: None,
            create_directory: matches!(
                case.preparation_cancel,
                Some(Preparation::CheckerDirectory)
            ) || matches!(case.setup_error, Some(Preparation::CheckerDirectory)),
            directory_prepared: None,
            retention: None,
            prepared_failure: None,
        })
    });
    let judging = Box::new(SessionJudging {
        walker: Arc::default(),
        tracking: None,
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
        assets: [Vec::new(), Vec::new()],
        arguments_prepared: false,
        checker_cleanup: case.checker_cleanup,
        before_checker: case.cancel_decision.then_some(cancel),
        directory_cancel: preparation_gate
            .as_ref()
            .filter(|_| matches!(case.preparation_cancel, Some(Preparation::CheckerDirectory)))
            .cloned(),
        staging_cancel: case
            .preparation_cancel
            .and_then(|preparation| match preparation {
                Preparation::Scratch(role) => {
                    Some((role, preparation_gate.as_ref().unwrap().clone()))
                }
                Preparation::CheckerDirectory => None,
            }),
    });
    let outcome = run_judged_session(spec, judging).await;
    if let Some(gate) = preparation_gate {
        gate.wait();
    }
    let outcome = outcome.unwrap();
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
            for role in [Role::S, Role::I] {
                if !events[..index]
                    .iter()
                    .any(|e| matches!(e.fact, Fact::NotStarted { role: r, .. } if r == role))
                {
                    assert!(events[..index].iter().any(
                        |e| matches!(e.fact, Fact::CleanupResult { role: r, .. } if r == role)
                    ));
                    if role == Role::I {
                        assert!(
                            events[..index].iter().any(|e| matches!(
                                e.fact,
                                Fact::ValidationDone { role: Role::I, .. }
                            ))
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn cancelled_preparation_closes_without_infrastructure() {
    isolated(
        "cancelled_preparation_closes_without_infrastructure",
        || {
            run_test(move || async move {
                let f = Fixture::new();
                for mode in [
                    Checking::Interactor,
                    Checking::Checker,
                    Checking::InteractorChecker,
                ] {
                    for preparation in [
                        Preparation::Scratch(Role::I),
                        Preparation::CheckerDirectory,
                        Preparation::Scratch(Role::Checker),
                    ] {
                        if mode == Checking::Interactor
                            && !matches!(preparation, Preparation::Scratch(Role::I))
                        {
                            continue;
                        }
                        let outcome = run(
                            &f,
                            mode,
                            "accepted",
                            Case {
                                checker: (mode != Checking::Interactor)
                                    .then_some((JudgeProfile::Simple, "accepted")),
                                preparation_cancel: Some(preparation),
                                ..Case::default()
                            },
                        )
                        .await;
                        let events = outcome.execution.record.events();
                        let cancel = events
                            .iter()
                            .find(|e| matches!(e.fact, Fact::CancelRequested))
                            .unwrap();
                        let roles: &[Role] = if matches!(preparation, Preparation::Scratch(Role::I))
                        {
                            &[Role::S, Role::I]
                        } else {
                            &[Role::Checker]
                        };
                        for role in roles {
                            let start = events.iter().find(|e| matches!(&e.fact,
                            Fact::NotStarted { role: r, reason }
                                if r == role && reason.kind == s::session::StartFailureKind::CancelledBeforeStart
                        )).unwrap();
                            assert!(cancel.obs_seq < start.obs_seq);
                        }
                        assert!(
                            !events
                                .iter()
                                .any(|e| matches!(e.fact, Fact::Infrastructure { .. }))
                        );
                        let reduced = r::interactive::reduce(
                            events,
                            r::interactive::InteractiveAuthority {
                                checking: mode,
                                checker_profile: JudgeProfile::Simple,
                                early_reader_close: false,
                            },
                            r::Scoring::PassFail,
                        );
                        // A cancelled verdict also proves that the closed record
                        // passed step 0 rather than becoming InternalPolicyError.
                        assert_eq!(reduced.verdict, r::SessionVerdict::Cancelled, "{outcome:?}");
                    }
                }
            })
        },
    );
}

#[test]
fn preparation_io_errors_remain_infrastructure() {
    isolated("preparation_io_errors_remain_infrastructure", || {
        run_test(move || async move {
            let f = Fixture::new();
            for preparation in [
                Preparation::CheckerDirectory,
                Preparation::Scratch(Role::I),
                Preparation::Scratch(Role::Checker),
            ] {
                let outcome = run(
                    &f,
                    Checking::Checker,
                    "accepted",
                    Case {
                        checker: Some((JudgeProfile::Simple, "accepted")),
                        setup_error: Some(preparation),
                        ..Case::default()
                    },
                )
                .await;
                let events = outcome.execution.record.events();
                assert!(
                    !events
                        .iter()
                        .any(|e| matches!(e.fact, Fact::CancelRequested))
                );
                assert!(events.iter().any(|e| matches!(&e.fact,
                    Fact::NotStarted { reason, .. } if reason.kind == s::session::StartFailureKind::Setup
                )));
                let reduced = r::interactive::reduce(
                    events,
                    r::interactive::InteractiveAuthority {
                        checking: Checking::Checker,
                        checker_profile: JudgeProfile::Simple,
                        early_reader_close: false,
                    },
                    r::Scoring::PassFail,
                );
                assert_eq!(
                    reduced.verdict,
                    r::SessionVerdict::Infrastructure,
                    "{outcome:?}"
                );
            }
        })
    });
}

#[test]
fn never_started_pair_members_close_in_every_mode() {
    isolated("never_started_pair_members_close_in_every_mode", || {
        run_test(move || async move {
            let f = Fixture::new();
            for mode in [
                Checking::Interactor,
                Checking::Checker,
                Checking::InteractorChecker,
            ] {
                for failed in [[true, false], [false, true], [true, true]] {
                    for cancel in [false, true] {
                        let outcome = run(
                            &f,
                            mode,
                            "hold-before-dialogue",
                            Case {
                                pair_spawn_failure: failed,
                                cancel_decision: cancel,
                                checker: (mode != Checking::Interactor)
                                    .then_some((JudgeProfile::Simple, "accepted")),
                                cleanup: [Some(s::Cleanup::Confirmed); 2],
                                ..Case::default()
                            },
                        )
                        .await;
                        let mut facts = Vec::new();
                        for (role, failed) in [Role::S, Role::I].into_iter().zip(failed) {
                            if failed {
                                facts.push(Fact::NotStarted {
                                    role,
                                    reason: StartFailure::from_reason(
                                        &s::NotStarted::CreateFailed {
                                            api: "spawn",
                                            raw_error: libc::ENOENT,
                                        },
                                    ),
                                });
                            }
                        }
                        let infrastructure = Fact::Infrastructure {
                            detail: InfrastructureDetail::new(
                                InfrastructureKind::NotStarted,
                                &format!("{:?}", facts[0]),
                            ),
                            suppressed: u32::from(failed == [true, true]),
                        };
                        let peer = match failed {
                            [true, false] => Some(Role::I),
                            [false, true] => Some(Role::S),
                            _ => None,
                        };
                        if let Some(role) = peer {
                            facts.push(Fact::Started { role });
                        }
                        facts.push(infrastructure);
                        if let Some(role) = peer {
                            let stop = facts.len() as u64;
                            facts.extend([
                                Fact::StopRequested {
                                    role,
                                    cause: StopCause::Teardown(Teardown::Infrastructure),
                                },
                                Fact::RootExited {
                                    role,
                                    status: s::Termination::Signalled {
                                        signal: libc::SIGKILL,
                                        core_dumped: false,
                                    },
                                    provenance: Provenance::Stopped(stop),
                                    memory_limit: false,
                                    cpu_limit: None,
                                },
                                Fact::CleanupResult {
                                    role,
                                    cleanup: s::Cleanup::Confirmed,
                                },
                            ]);
                            if role == Role::I {
                                facts.push(Fact::ValidationDone {
                                    role,
                                    outcome: ValidationResult::NotRead,
                                });
                            }
                        }
                        if cancel {
                            facts.push(Fact::CancelRequested);
                        }
                        expect_closed_facts(&outcome, mode, cancel, facts);
                    }
                }
            }
        })
    });
}

fn expect_closed_facts(
    outcome: &JudgedSession,
    mode: Checking,
    cancel: bool,
    mut facts: Vec<Fact>,
) {
    if mode != Checking::Interactor {
        facts.push(Fact::CheckerSkipped {
            reason: if cancel {
                CheckerSkipReason::Cancelled
            } else {
                CheckerSkipReason::NotEligible
            },
        });
    }
    let events: Vec<_> = facts
        .iter()
        .enumerate()
        .map(|(index, fact)| Event {
            obs_seq: index as u64,
            decision_pos: if let Fact::ValidationDone { role, .. } = fact {
                facts
                    .iter()
                    .position(|f| matches!(f, Fact::RootExited { role: r, .. } if r == role))
                    .unwrap() as u64
            } else {
                index as u64
            },
            fact: fact.clone(),
        })
        .collect();
    assert_eq!(outcome.execution.record.events(), events);
    assert!(outcome.checker.is_none());
    assert!(outcome.checker_evidence.is_none());
    assert!(authority(outcome).is_none());
    closed(outcome, mode);
}

#[test]
fn refused_pair_creation_closes_in_every_mode() {
    isolated("refused_pair_creation_closes_in_every_mode", || {
        run_test(move || async move {
            let f = Fixture::new();
            for mode in [
                Checking::Interactor,
                Checking::Checker,
                Checking::InteractorChecker,
            ] {
                for (no_creator, cancel) in [(true, false), (true, true), (false, true)] {
                    let outcome = run(
                        &f,
                        mode,
                        "accepted",
                        Case {
                            no_creator,
                            cancel_before_start: cancel,
                            checker: (mode != Checking::Interactor)
                                .then_some((JudgeProfile::Simple, "accepted")),
                            ..Case::default()
                        },
                    )
                    .await;
                    let reason = StartFailure::from_reason(&if no_creator {
                        s::NotStarted::Worker
                    } else {
                        s::NotStarted::CancelledBeforeStart
                    });
                    let mut facts = Vec::new();
                    if !no_creator {
                        facts.push(Fact::CancelRequested);
                    }
                    for role in [Role::S, Role::I] {
                        facts.push(Fact::NotStarted {
                            role,
                            reason: reason.clone(),
                        });
                    }
                    if no_creator {
                        facts.push(Fact::Infrastructure {
                            detail: InfrastructureDetail::new(
                                InfrastructureKind::NotStarted,
                                &format!("{:?}", facts[0]),
                            ),
                            suppressed: 1,
                        });
                        if cancel {
                            facts.push(Fact::CancelRequested);
                        }
                    }
                    expect_closed_facts(&outcome, mode, cancel, facts);
                }
            }
        })
    });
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

#[cfg(feature = "storage-test-hooks")]
#[path = "interactive_creation_tests.rs"]
mod interactive_creation_tests;

#[cfg(target_os = "macos")]
fn sampled_memory_program(program: &mut s::ProgramSpec) {
    let fixture = fixture_path().to_string_lossy().replace('\'', "'\\''");
    program.program = "/bin/sh".into();
    program.args = vec![
        "-c".into(),
        format!("exec '{fixture}' sleep:50 touch-mem:48 hold").into(),
    ];
    program.limits = vec![s::LocalLimit::SampledMemory { bytes: 32 << 20 }];
    program.measure = vec![s::MetricKind::PeakMemory];
}

#[cfg(target_os = "macos")]
#[test]
fn real_sampled_memory_closes_solution_interactor_and_checker_records() {
    isolated(
        "real_sampled_memory_closes_solution_interactor_and_checker_records",
        || {
            run_test(move || async move {
                let f = Fixture::new();
                for mode in [
                    Checking::Interactor,
                    Checking::Checker,
                    Checking::InteractorChecker,
                ] {
                    for role in [Role::S, Role::I, Role::Checker] {
                        if role == Role::Checker && mode == Checking::Interactor {
                            continue;
                        }
                        for profile in [JudgeProfile::Simple, JudgeProfile::Testlib] {
                            let case = Case {
                                memory_role: Some(role),
                                checker: (mode != Checking::Interactor)
                                    .then_some((profile, "accepted")),
                                ..Case::default()
                            };
                            let outcome = run(
                                &f,
                                mode,
                                if role == Role::S { "hold" } else { "accepted" },
                                case,
                            )
                            .await;
                            let events = outcome.execution.record.events();
                            let stop = events.iter().find(|e| matches!(e.fact, Fact::StopRequested { role: r, cause: StopCause::OwnLimit(s::session::OwnLimit::Memory) } if r == role)).expect("real memory stop");
                            let exit = events.iter().find(|e| matches!(e.fact, Fact::RootExited { role: r, provenance: Provenance::Stopped(_), memory_limit: false, .. } if r == role)).unwrap();
                            assert!(stop.obs_seq < exit.obs_seq);
                            if role != Role::Checker {
                                let peer = events
                                    .iter()
                                    .find(|e| {
                                        matches!(
                                            e.fact,
                                            Fact::StopRequested {
                                                cause: StopCause::Teardown(Teardown::PeerDecided),
                                                ..
                                            }
                                        )
                                    })
                                    .unwrap();
                                assert!(stop.obs_seq < peer.obs_seq);
                            }
                            if role != Role::S {
                                assert_eq!(validation(&outcome, role), &ValidationResult::NotRead);
                            }
                            let reduced = r::interactive::reduce(
                                events,
                                r::interactive::InteractiveAuthority {
                                    checking: mode,
                                    checker_profile: profile,
                                    early_reader_close: false,
                                },
                                r::Scoring::PassFail,
                            );
                            if role == Role::S {
                                assert_eq!(reduced.verdict, r::SessionVerdict::MemoryLimit);
                            } else {
                                assert!(matches!(
                                    reduced.verdict,
                                    r::SessionVerdict::CheckerFailed {
                                        reason: Reason::MemoryLimit,
                                        class: r::JudgeFailClass::Crashed,
                                        ..
                                    }
                                ));
                            }
                            let run = if role == Role::S {
                                &outcome.execution.solution
                            } else if role == Role::I {
                                &outcome.execution.interactor
                            } else {
                                outcome.checker.as_ref().unwrap()
                            };
                            let RunRecord::Started(run) = run else {
                                panic!("{run:?}");
                            };
                            assert!(
                                matches!(run.stop_trigger, Some(s::StopTrigger::MemorySampleLimit { bytes }) if bytes > 32 << 20)
                            );
                            assert!(
                                run.measurements
                                    .iter()
                                    .any(|m| m.kind == s::MetricKind::PeakMemory
                                        && m.sampling.is_some_and(|s| s.samples > 0))
                            );
                        }
                    }
                }
            });
        },
    );
}

async fn persistent_run(
    f: &Fixture,
    solution: &str,
    scenarios: &[&str],
    wall: Duration,
    cancel_second: bool,
) -> Box<JudgedPersistentSession> {
    use s::session::persistent as p;
    let job = f.job(256 << 20, PrunePolicy::default());
    let budget = job.budget.clone();
    let input = job.dir.join("frozen-input");
    let answer = job.dir.join("frozen-answer");
    std::fs::write(&input, b"input\n").unwrap();
    std::fs::write(&answer, b"answer\n").unwrap();
    let connected = |cwd, args: &[&str]| {
        let mut p = program(cwd, args);
        p.stdin = s::StdinSpec::Connected;
        p.stdout = s::OutputSpec::Connected;
        p.stderr = s::OutputSpec::Capture(s::StreamPolicy {
            sink: s::Sink::Memory,
            budget: 4096,
            on_exceed: s::Exceed::Kill,
            events: false,
        });
        p.measure = vec![s::MetricKind::CpuTime];
        p
    };
    let s_cwd = job.dir.join("s").join("cwd");
    std::fs::create_dir_all(&s_cwd).unwrap();
    let cancel = s::CancelToken::new();
    let cancellation = cancel_second.then(|| {
        let token = cancel.clone();
        let marker = job.dir.join("second-case");
        tokio::spawn(async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                while !marker.exists() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                token.cancel();
            })
            .await
            .expect("second interactor never started");
        })
    });
    let cases = scenarios
        .iter()
        .enumerate()
        .map(|(position, scenario)| p::SessionCase {
            transcript: None,
            interactor: connected(
                job.dir.join(format!("i{position}")).join("cwd"),
                &["judge", "interactor", scenario],
            ),
            resources: None,
            budget: p::CaseBudget {
                interactor_wall_us: None,
                wall_us: wall.as_micros() as u64,
                cpu_seconds: None,
                stdout_bytes: 4096,
                stderr_bytes: 4096,
            },
            interactor_cap: 4096,
            spawn_options: s::SpawnOptions::default(),
        })
        .collect();
    let judging = scenarios
        .iter()
        .map(|_| {
            Box::new(SessionJudging {
                tracking: None,
                walker: Arc::default(),
                checking: Checking::Interactor,
                scoring: r::Scoring::PassFail,
                input: input.clone(),
                answer: Some(answer.clone()),
                checker: None,
                owner: job.owner.clone(),
                budget: budget.clone(),
                cwd_bytes: 1024 * 1024,
                early_reader_close: false,
                assets: [Vec::new(), Vec::new()],
                arguments_prepared: false,
                checker_cleanup: None,
                before_checker: None,
                directory_cancel: None,
                staging_cancel: None,
            })
        })
        .collect();
    let mut solution_program = connected(s_cwd, &["session-solution", solution]);
    if cancel_second {
        solution_program
            .args
            .push(job.dir.join("second-case").into_os_string());
    }
    if matches!(solution, "persistent-extra" | "persistent-crash-between") {
        solution_program.args.push(
            job.dir
                .join("i0")
                .join("cwd")
                .join("report")
                .into_os_string(),
        );
    }
    let spec = p::Spec {
        creator: Arc::new(s::Creator::start().unwrap()),
        owner: Some(job.owner.clone()),
        solution: solution_program,
        resources: None,
        cases,
        interactor_allowance: Duration::from_secs(1),
        peer_allowance: Duration::from_millis(100),
        idle: None,
        queue_bytes: 64 * 1024,
        queue_records: 64,
        cancel,
        spawn_options: s::SpawnOptions::default(),
    };
    let outcome = run_judged_persistent_session(spec, judging).await.unwrap();
    if let Some(task) = cancellation {
        task.await.unwrap();
    }
    drop(job);
    released_budget(&budget).await;
    outcome
}

#[test]
fn persistent_judging_reuses_one_solution_and_retains_each_appes_result() {
    isolated(
        "persistent_judging_reuses_one_solution_and_retains_each_appes_result",
        || {
            run_test(move || async move {
                let f = Fixture::new();
                let outcome = persistent_run(
                    &f,
                    "persistent",
                    &["accepted"; 3],
                    Duration::from_secs(2),
                    false,
                )
                .await;
                assert_eq!(outcome.cases.len(), 3);
                assert!(
                    outcome
                        .cases
                        .iter()
                        .all(|c| c.result.accepted() && c.interactor_evidence.is_some())
                );
                assert_eq!(outcome.execution.lifecycle.ended_by(), None);
                let RunRecord::Started(solution) = outcome.execution.solution.as_ref().unwrap()
                else {
                    panic!("shared S was not started")
                };
                let stderr = String::from_utf8_lossy(&solution.stderr.as_ref().unwrap().retained);
                let pids: Vec<_> = stderr
                    .lines()
                    .filter_map(|line| line.strip_prefix("persistent pid="))
                    .map(|line| line.split_whitespace().next().unwrap())
                    .collect();
                assert_eq!(pids.len(), 3);
                assert!(pids.iter().all(|pid| *pid == pids[0]));
                assert!(
                    outcome
                        .execution
                        .cases
                        .iter()
                        .all(|c| c.solution_wall.is_some())
                );
                let wall: Duration = outcome
                    .execution
                    .cases
                    .iter()
                    .filter_map(|c| c.solution_wall)
                    .sum();
                if let Some(total) = solution.timing.wall {
                    assert!(wall <= total);
                }
                let participation = outcome.participation(0, 1).unwrap();
                assert_eq!(
                    (
                        participation.session,
                        participation.position,
                        participation.unconsumed
                    ),
                    (0, 1, 0)
                );
                assert!(participation.s_wall_us.is_some());

                let outcome = persistent_run(
                    &f,
                    "persistent",
                    &["accepted", "wa", "accepted"],
                    Duration::from_secs(2),
                    false,
                )
                .await;
                assert_eq!(outcome.cases.len(), 2);
                assert!(outcome.cases[0].result.accepted());
                assert_eq!(
                    outcome.cases[1].result.verdict,
                    r::SessionVerdict::Rejected {
                        fail: r::JudgeFail::WrongAnswer,
                        role: r::JudgeRole::Interactor
                    }
                );
                assert_eq!(
                    outcome.execution.lifecycle.not_run(2),
                    Some(s::session::persistent::EndReason::SessionEnded)
                );
                assert_eq!(
                    outcome.not_run(2),
                    Some(r::TestVerdict::NotRun {
                        reason: r::SkipReason::SessionEnded
                    })
                );
            });
        },
    );
}

#[test]
fn persistent_judging_attributes_boundary_and_final_solution_failures() {
    isolated(
        "persistent_judging_attributes_boundary_and_final_solution_failures",
        || {
            run_test(move || async move {
                let f = Fixture::new();
                let extra = persistent_run(
                    &f,
                    "persistent-extra",
                    &["accepted"; 3],
                    Duration::from_secs(2),
                    false,
                )
                .await;
                assert_eq!(extra.cases.len(), 1);
                assert_eq!(
                    extra.cases[0].result.message.as_deref(),
                    Some("solution wrote 4 bytes after the case ended")
                );
                let crash = persistent_run(
                    &f,
                    "persistent-crash-between",
                    &["accepted"; 3],
                    Duration::from_secs(2),
                    false,
                )
                .await;
                assert_eq!(crash.cases.len(), 1);
                assert_eq!(
                    crash.cases[0].result.verdict,
                    r::SessionVerdict::RuntimeError
                );
                let final_exit = persistent_run(
                    &f,
                    "persistent-final-nonzero",
                    &["accepted"; 3],
                    Duration::from_secs(2),
                    false,
                )
                .await;
                assert_eq!(final_exit.cases.len(), 3);
                assert!(final_exit.cases[..2].iter().all(|c| c.result.accepted()));
                assert_eq!(
                    final_exit.cases[2].result.verdict,
                    r::SessionVerdict::RuntimeError
                );
            });
        },
    );
}

#[test]
fn persistent_judging_wall_and_cancellation_keep_finished_cases() {
    isolated(
        "persistent_judging_wall_and_cancellation_keep_finished_cases",
        || {
            run_test(move || async move {
                let f = Fixture::new();
                let wall = persistent_run(
                    &f,
                    "persistent",
                    &["accepted", "hold-before-dialogue", "accepted"],
                    Duration::from_millis(500),
                    false,
                )
                .await;
                assert!(wall.cases[0].result.accepted());
                assert_eq!(
                    wall.cases[1].result.verdict,
                    r::SessionVerdict::WallDeadline
                );
                let cancelled = persistent_run(
                    &f,
                    "persistent",
                    &["accepted", "hold", "accepted"],
                    Duration::from_secs(2),
                    true,
                )
                .await;
                assert!(cancelled.cases[0].result.accepted());
                assert_eq!(
                    cancelled.cases[1].result.verdict,
                    r::SessionVerdict::Cancelled
                );
                assert_eq!(
                    cancelled.execution.lifecycle.not_run(2),
                    Some(s::session::persistent::EndReason::AdmissionClosed)
                );
                assert_eq!(
                    cancelled.not_run(2),
                    Some(r::TestVerdict::NotRun {
                        reason: r::SkipReason::AdmissionClosed
                    })
                );
            });
        },
    );
}

#[path = "persistent_engine_tests.rs"]
mod persistent_engine_tests;
