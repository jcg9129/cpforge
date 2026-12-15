//! Bounded injected pipelines exercise shrinking without process creation.
use super::*;

fn shrinking_request(
    ready: &ReadyJob<'_>,
    clock: &Clock,
    attempts: u32,
    time: Duration,
) -> StressRequest {
    let mut req = request(ready, 1, true);
    req.schedule = Schedule::Search {
        start_seed: 19,
        budget: SearchBudget {
            iterations: 1,
            time: Duration::from_secs(60),
        },
        keep_going: false,
    };
    req.size = Some((1, i64::MAX as u64));
    req.shrink = Some(ShrinkBudget {
        attempts,
        time,
        extra_seeds: 64,
    });
    req.clock = Box::new(clock.clone());
    req
}

#[derive(Default)]
struct UsagePromotion {
    usage: IndependentUsage,
    promotion: PromoteIterations,
}
impl RetirementHooks for UsagePromotion {
    fn inspect_records(&mut self, runs: &[RetirementRun]) {
        self.usage.inspect_records(runs);
    }
    fn promote<'a>(&'a mut self, runs: &'a [RetirementRun]) -> JobFuture<'a, SaveOutcome> {
        self.promotion.promote(runs)
    }
}

#[test]
fn equal_size_bounds_report_zero_attempts_without_claiming_minimality() {
    run_test(move || async move {
        let f = Fixture::new();
        let ready = ready(&f, "python", 0, &Tools);
        let budget = ready.budget.clone();
        let clock = Clock::default();
        let mut req = shrinking_request(&ready, &clock, 10, Duration::from_secs(30));
        req.size = Some((9, 9));
        let mut persistence = JobPersistence::new(&ready).unwrap();
        let mut fake = Script {
            fail_checkers: true,
            clock,
            ..Default::default()
        };
        let report = Engine::stress(ready, req)
            .unwrap()
            .run_stress(
                &mut fake,
                &mut persistence,
                &mut PromoteIterations::default(),
            )
            .await;
        let shrink = stress(&report).shrink.as_ref().unwrap();
        assert_eq!(shrink.attempts, 0);
        assert_eq!(shrink.stop, "schedule_exhausted");
        assert_eq!(shrink.from.size, 9);
        assert_eq!(shrink.to, shrink.from);
        assert_eq!(shrink.best_attempt, None);
        assert_eq!(fake.calls, 5);
        let json = wire(&report);
        assert!(!json["stress"]["shrink"].to_string().contains("minimal"));
        drop((report, persistence, fake));
        released_budget(&budget).await;
    });
}

#[test]
fn shrink_run_records_keep_each_roles_usage_separate() {
    run_test(move || async move {
        let f = Fixture::new();
        let ready = ready(&f, "python", 0, &Tools);
        let budget = ready.budget.clone();
        let clock = Clock::default();
        let req = shrinking_request(&ready, &clock, 2, Duration::from_secs(30));
        let mut persistence = JobPersistence::new(&ready).unwrap();
        let mut fake = Script {
            fail_checkers: true,
            shrink_pass: true,
            independent_usage: true,
            clock,
            ..Default::default()
        };
        let mut hooks = UsagePromotion::default();
        let report = Engine::stress(ready, req)
            .unwrap()
            .run_stress(&mut fake, &mut persistence, &mut hooks)
            .await;
        assert_eq!(stress(&report).shrink.as_ref().unwrap().attempts, 2);
        assert_eq!(hooks.usage.checked, 15); // search and two separate shrink pipelines
        assert_eq!(stress(&report).counters.runs_started, 5);
        drop((report, persistence, fake));
        released_budget(&budget).await;
    });
}

#[test]
fn shrink_attempt_budget_does_not_grow_search_counters() {
    run_test(move || async move {
        let f = Fixture::new();
        let ready = ready(&f, "python", 0, &Tools);
        let budget = ready.budget.clone();
        let directory = ready.dir.clone();
        let clock = Clock::default();
        let req = shrinking_request(&ready, &clock, 1000, Duration::from_secs(30));
        let mut persistence = JobPersistence::new(&ready).unwrap();
        let mut fake = Script {
            fail_checkers: true,
            shrink_pass: true,
            clock,
            ..Default::default()
        };
        let report = Engine::stress(ready, req)
            .unwrap()
            .run_stress(
                &mut fake,
                &mut persistence,
                &mut PromoteIterations::default(),
            )
            .await;
        let summary = stress(&report);
        assert_eq!(summary.counters.admitted, 1);
        assert_eq!(summary.counters.retired, 1);
        assert_eq!(summary.counters.runs_started, 5);
        assert_eq!(summary.counters.failing, 1);
        assert_eq!(summary.counters.saved, 1);
        assert_eq!(summary.counters.promoted, 1);
        assert_eq!(summary.failures.len(), 1);
        let shrink = summary.shrink.as_ref().unwrap();
        assert_eq!(shrink.attempts, 1000);
        assert_eq!(shrink.stop, "attempts");
        assert_eq!(shrink.best_attempt, None);
        assert_eq!(
            report.data().result.verdict,
            report::JobVerdict::CandidateFailure
        );
        let entries: Vec<_> = fs::read_dir(directory.join("shrink"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(entries.len(), 1000);
        for path in entries {
            assert!(path.is_file());
            assert!(fs::metadata(&path).unwrap().len() <= 16 * 1024);
        }
        assert_eq!(wire(&report)["stress"]["shrink"]["attempts"], 1000);
        drop((report, persistence, fake));
        released_budget(&budget).await;
    });
}

#[test]
fn shrink_time_limits_admissions_and_wins_an_attempt_budget_tie() {
    run_test(move || async move {
        let f = Fixture::new();
        let ready = ready(&f, "python", 0, &Tools);
        let budget = ready.budget.clone();
        let clock = Clock::default();
        let req = shrinking_request(&ready, &clock, 1, Duration::from_secs(1));
        let mut persistence = JobPersistence::new(&ready).unwrap();
        let mut fake = Script {
            fail_checkers: true,
            shrink_pass: true,
            clock,
            iteration_time: Duration::from_secs(3),
            ..Default::default()
        };
        let report = Engine::stress(ready, req)
            .unwrap()
            .run_stress(
                &mut fake,
                &mut persistence,
                &mut PromoteIterations::default(),
            )
            .await;
        let shrink = stress(&report).shrink.as_ref().unwrap();
        assert_eq!(shrink.attempts, 1);
        assert_eq!(shrink.stop, "budget");
        assert_eq!(shrink.elapsed, Duration::from_secs(3));
        assert_eq!(fake.calls, 10); // The live pipeline finished every role.
        drop((report, persistence, fake));
        released_budget(&budget).await;
    });
}

#[test]
fn cancellation_after_original_promotion_admits_no_attempt() {
    run_test(move || async move {
        let f = Fixture::new();
        let ready = ready(&f, "python", 0, &Tools);
        let budget = ready.budget.clone();
        let req = shrinking_request(&ready, &Clock::default(), 64, Duration::from_secs(30));
        let cancel = CancelState::new();
        let intent = cancel.clone();
        let mut persistence = JobPersistence::new(&ready).unwrap();
        let mut fake = Script {
            fail_checkers: true,
            ..Default::default()
        };
        let report = Engine::stress_with_cancellation(ready, req, cancel)
            .unwrap()
            .observe(move |point| {
                if matches!(point, Point::StressRetired { iteration: 0, .. }) {
                    intent.request_cancel(CancelSource::Api);
                }
            })
            .run_stress(
                &mut fake,
                &mut persistence,
                &mut PromoteIterations::default(),
            )
            .await;
        let summary = stress(&report);
        assert_eq!(summary.counters.promoted, 1);
        assert_eq!(summary.shrink.as_ref().unwrap().attempts, 0);
        assert_eq!(summary.shrink.as_ref().unwrap().stop, "cancelled");
        assert_eq!(fake.calls, 5);
        drop((report, persistence, fake));
        released_budget(&budget).await;
    });
}

#[test]
fn failed_original_save_suppresses_shrinking() {
    run_test(move || async move {
        let f = Fixture::new();
        let ready = ready(&f, "python", 0, &Tools);
        let budget = ready.budget.clone();
        let req = shrinking_request(&ready, &Clock::default(), 64, Duration::from_secs(30));
        let mut persistence = JobPersistence::new(&ready).unwrap();
        let mut fake = Script {
            fail_checkers: true,
            ..Default::default()
        };
        let report = Engine::stress(ready, req)
            .unwrap()
            .run_stress(&mut fake, &mut persistence, &mut NoRetirementHooks)
            .await;
        assert!(stress(&report).shrink.is_none());
        assert_eq!(fake.calls, 5);
        assert!(
            report
                .data()
                .details
                .warnings
                .iter()
                .any(|warning| matches!(warning.kind, WarningKind::ShrinkOriginalNotSaved))
        );
        drop((report, persistence, fake));
        released_budget(&budget).await;
    });
}

struct PromotionGate {
    entered: Option<tokio::sync::oneshot::Sender<()>>,
    resume: Arc<tokio::sync::Notify>,
    promotion: PromoteIterations,
}
impl RetirementHooks for PromotionGate {
    fn promote<'a>(&'a mut self, runs: &'a [RetirementRun]) -> JobFuture<'a, SaveOutcome> {
        Box::pin(async move {
            self.entered.take().unwrap().send(()).unwrap();
            self.resume.notified().await;
            self.promotion.promote(runs).await
        })
    }
}

#[test]
fn original_publication_is_a_barrier_before_any_attempt() {
    run_test(move || async move {
        let f = Fixture::new();
        let ready = ready(&f, "python", 0, &Tools);
        let budget = ready.budget.clone();
        let directory = ready.dir.clone();
        let req = shrinking_request(&ready, &Clock::default(), 1, Duration::from_secs(30));
        let (entered, waiting) = tokio::sync::oneshot::channel();
        let resume = Arc::new(tokio::sync::Notify::new());
        let mut hooks = PromotionGate {
            entered: Some(entered),
            resume: resume.clone(),
            promotion: PromoteIterations::default(),
        };
        let mut persistence = JobPersistence::new(&ready).unwrap();
        let mut fake = Script {
            fail_checkers: true,
            shrink_pass: true,
            ..Default::default()
        };
        let engine = Engine::stress(ready, req).unwrap();
        let running = engine.run_stress(&mut fake, &mut persistence, &mut hooks);
        let release = async move {
            waiting.await.unwrap();
            assert!(!directory.join("shrink").exists());
            assert!(directory.join("iterations").join("0.generator").is_dir());
            resume.notify_one();
        };
        let (report, ()) = tokio::join!(running, release);
        assert_eq!(stress(&report).counters.promoted, 1);
        assert_eq!(stress(&report).shrink.as_ref().unwrap().attempts, 1);
        assert_eq!(fake.calls, 10);
        drop((report, persistence, fake, hooks));
        released_budget(&budget).await;
    });
}

#[test]
fn shrinking_distinguishes_closed_admission_from_summary_io_failure() {
    run_test(move || async move {
        for summary_io in [false, true] {
            let f = Fixture::new();
            let ready = ready(&f, "python", 0, &Tools);
            let budget = ready.budget.clone();
            let directory = ready.dir.clone();
            let accounting = budget.clone();
            let held = Arc::new(Mutex::new(None));
            let reservation = held.clone();
            let first = std::sync::atomic::AtomicBool::new(true);
            let req = shrinking_request(&ready, &Clock::default(), 64, Duration::from_secs(30));
            let mut persistence = JobPersistence::new(&ready).unwrap();
            let mut fake = Script {
                fail_checkers: true,
                shrink_pass: true,
                ..Default::default()
            };
            let engine = Engine::stress(ready, req).unwrap().observe(move |point| {
                if !summary_io && matches!(point, Point::StressRetired { .. }) && first.swap(false, Ordering::AcqRel) {
                    let usage = accounting.usage();
                    *reservation.lock().unwrap() = Some(accounting.reserve(accounting.limit() - usage.retained - usage.reserved).unwrap());
                }
                if summary_io && matches!(point, Point::StressRunAdmit(run) if run.shrink && run.role == BatchRole::Generator) {
                    fs::create_dir(directory.join("shrink").join("0.json")).unwrap();
                }
            });
            let report = engine
                .run_stress(
                    &mut fake,
                    &mut persistence,
                    &mut PromoteIterations::default(),
                )
                .await;
            let summary = stress(&report);
            let shrink = summary.shrink.as_ref().unwrap();
            assert_eq!(shrink.attempts, 1);
            assert_eq!(
                shrink.stop,
                if summary_io {
                    "infrastructure"
                } else {
                    "admission_closed"
                }
            );
            assert_eq!(summary.counters.retired, 1);
            assert_eq!(summary.counters.classes[6], 0);
            assert_eq!(report.data().result.verdict, JobVerdict::Infrastructure);
            assert_eq!(fake.calls, if summary_io { 10 } else { 5 });
            drop(held.lock().unwrap().take());
            drop((report, persistence, fake));
            released_budget(&budget).await;
        }
    });
}

#[test]
fn failed_original_promotion_keeps_staging_and_suppresses_shrinking() {
    run_test(move || async move {
        let f = Fixture::new();
        let (ready, mut req) = saving_fixture(&f, 1);
        let budget = ready.budget.clone();
        let directory = ready.dir.clone();
        req.schedule = Schedule::Search {
            start_seed: 19,
            budget: SearchBudget {
                iterations: 1,
                time: Duration::from_secs(60),
            },
            keep_going: false,
        };
        req.size = Some((1, 100));
        req.shrink = Some(ShrinkBudget {
            attempts: 1,
            time: Duration::from_secs(30),
            extra_seeds: 0,
        });
        f.write("problem/stress", "blocked\n");
        let mut persistence = JobPersistence::for_execution(&ready, None).unwrap();
        let mut fake = Script {
            fail_checkers: true,
            ..Default::default()
        };
        let report = Engine::stress(ready, req)
            .unwrap()
            .run_stress(&mut fake, &mut persistence, &mut NoRetirementHooks)
            .await;
        let summary = stress(&report);
        assert!(summary.shrink.is_none());
        assert_eq!(summary.counters.saved, 1);
        assert_eq!(summary.counters.promoted, 0);
        assert_eq!(
            summary.failures[0].saved,
            SaveOutcome::Staged(NotPromotedReason::PathBlocked)
        );
        assert!(
            directory
                .join("failures")
                .join(summary.failures[0].id.to_string())
                .join("failure.toml")
                .is_file()
        );
        assert!(
            report
                .data()
                .details
                .warnings
                .iter()
                .any(|warning| matches!(warning.kind, WarningKind::ShrinkOriginalNotSaved))
        );
        assert_eq!(fake.calls, 5);
        assert_eq!(report.data().result.verdict, JobVerdict::CandidateFailure);
        drop((report, persistence, fake));
        released_budget(&budget).await;
    });
}

#[derive(Default)]
struct ShrinkRetirement {
    promotion: PromoteIterations,
    fail_old_best: bool,
    fail_live: bool,
}
impl RetirementHooks for ShrinkRetirement {
    fn promote<'a>(&'a mut self, runs: &'a [RetirementRun]) -> JobFuture<'a, SaveOutcome> {
        self.promotion.promote(runs)
    }
    fn remove(
        &mut self,
        root: &Path,
        path: &Path,
    ) -> Result<crate::storage::WalkReport, crate::storage::StorageError> {
        if path.file_name().is_some_and(|name| {
            (self.fail_old_best && name == "4.generator")
                || (self.fail_live && name == "0.generator")
        }) && path
            .parent()
            .is_some_and(|parent| parent.ends_with("shrink"))
        {
            return Ok(crate::storage::WalkReport {
                errors: vec![(
                    path.to_owned(),
                    std::io::Error::other("injected removal failure"),
                )],
                ..Default::default()
            });
        }
        crate::storage::remove_owned_tree(root, path)
    }
}

#[test]
fn interrupted_attempts_preserve_original_and_exit_precedence() {
    run_test(move || async move {
        for infrastructure in [false, true] {
            let f = Fixture::new();
            let ready = ready(&f, "python", 0, &Tools);
            let budget = ready.budget.clone();
            let req = shrinking_request(&ready, &Clock::default(), 64, Duration::from_secs(30));
            let cancel = CancelState::new();
            let at = IterationRunId {
                shrink: true,
                iteration: 0,
                role: BatchRole::Candidate,
            };
            let mut fake = Script {
                fail_checkers: true,
                shrink_pass: true,
                cancel: Some((at, cancel.clone())),
                infrastructure_at: infrastructure.then_some(at),
                ..Default::default()
            };
            let mut persistence = JobPersistence::new(&ready).unwrap();
            let mut hooks = ShrinkRetirement {
                fail_live: true,
                ..Default::default()
            };
            let report = Engine::stress_with_cancellation(ready, req, cancel)
                .unwrap()
                .run_stress(&mut fake, &mut persistence, &mut hooks)
                .await;
            let summary = stress(&report);
            let shrink = summary.shrink.as_ref().unwrap();
            assert_eq!(shrink.attempts, 1);
            assert_eq!(
                shrink.stop,
                if infrastructure {
                    "infrastructure"
                } else {
                    "cancelled"
                }
            );
            assert_eq!(summary.counters.retired, 1);
            assert_eq!(summary.counters.promoted, 1);
            assert_eq!(summary.failures[0].saved, SaveOutcome::Promoted);
            assert_eq!(summary.cleanup_failed.paths.len(), 1);
            assert_eq!(
                report.data().result.verdict,
                if infrastructure {
                    JobVerdict::Infrastructure
                } else {
                    JobVerdict::Cancelled
                }
            );
            // Report §5.2 row 5: orderly cancellation precedes verdict rows,
            // so the cancelled job exits 6 even with an infrastructure verdict.
            assert_eq!(report.data().details.pre_delivery_exit.code, 6);
            assert_eq!(fake.calls, 9);
            wire(&report);
            drop((report, persistence, fake, hooks));
            released_budget(&budget).await;
        }
    });
}

#[test]
fn improving_attempt_cleanup_failure_preserves_original_and_completed_best() {
    run_test(move || async move {
        for attempt in [0, 5] {
            let f = Fixture::new();
            let (ready, mut req) = saving_fixture(&f, 1);
            let budget = ready.budget.clone();
            let directory = ready.dir.clone();
            req.schedule = Schedule::Search {
                start_seed: 19,
                budget: SearchBudget {
                    iterations: 1,
                    time: Duration::from_secs(60),
                },
                keep_going: false,
            };
            req.size = Some((3, 100));
            req.shrink = Some(ShrinkBudget {
                attempts: 64,
                time: Duration::from_secs(30),
                extra_seeds: 0,
            });
            let stalled = IterationRunId {
                shrink: true,
                iteration: attempt,
                role: BatchRole::Checker,
            };
            let mut fake = Script {
                fail_checkers: true,
                shrink_pass: true,
                shrink_failures: Some(if attempt == 0 { [0, 0] } else { [4, 5] }),
                // Hold the matching attempt's resources past R6. Its verdict
                // remains a match, but retirement cannot stage it as best.
                stall: Some(stalled),
                ..Default::default()
            };
            // Persistence has its own five-second deadline. The deliberate R6
            // stall must not consume it, nor may a slow write of attempt 4
            // prevent admission of the intended stalled attempt 5.
            let (mut persistence, mut writes) =
                JobPersistence::controlled_writer(ready.owner.clone());
            let clock = persistence.clock.clone();
            let driver = async move {
                while let Some(write) = writes.recv().await {
                    clock.advance(Duration::from_millis(4));
                    let report = write.path == Path::new("report.json");
                    let _ = write.release.send(());
                    if report {
                        break;
                    }
                }
            };
            let engine = Engine::stress(ready, req).unwrap();
            let mut hooks = NoRetirementHooks;
            let execution = engine.run_stress(&mut fake, &mut persistence, &mut hooks);
            let (report, ()) = tokio::join!(execution, driver);
            let summary = stress(&report);
            let shrink = summary.shrink.as_ref().unwrap();
            assert_eq!(
                shrink.attempts,
                (attempt + 1) as u32,
                "stall={stalled:?}, result={:?}, stress={summary:#?}, calls={}, held={}, persistence={:?}",
                report.data().result,
                fake.calls,
                fake.held.len(),
                persistence.stats(),
            );
            assert_eq!(fake.held.len(), 1, "stall was not reached: {shrink:?}");
            assert_eq!(shrink.stop, "cleanup_failed");
            assert_eq!(shrink.to.size, if attempt == 0 { 100 } else { 48 });
            assert_eq!(
                shrink.best_attempt,
                if attempt == 0 { None } else { Some(4) }
            );
            assert_eq!(summary.stop.reason, StopReason::CleanupFailed);
            assert_eq!(
                summary.cleanup_failed.paths,
                [stalled.directory(Path::new(""))]
            );
            assert_eq!(summary.counters.retired, 1);
            assert_eq!(summary.counters.failing, 1);
            assert_eq!(summary.counters.promoted, 1);
            assert_eq!(summary.failures.len(), 1);
            assert_eq!(summary.failures[0].saved, SaveOutcome::Promoted);
            assert_eq!(
                report.data().result.verdict,
                JobVerdict::StressCleanupFailed
            );
            assert_eq!(report.data().details.pre_delivery_exit.code, 10);
            let original = f
                .path("problem")
                .join("stress")
                .join("failures")
                .join(summary.failures[0].id.to_string());
            assert!(original.join("failure.toml").is_file());
            for path in [
                original.join("input"),
                original.join("out").join("brute"),
                original.join("out").join("candidate"),
            ] {
                assert_eq!(fs::read(path).unwrap(), b"yes\n");
            }
            if attempt == 5 {
                for role in BatchRole::ALL {
                    let best = IterationRunId {
                        shrink: true,
                        iteration: 4,
                        role,
                    }
                    .directory(&directory);
                    assert!(best.join("record.json").is_file());
                    assert!(best.join("spec.json").is_file());
                    assert_eq!(fs::read(best.join("out").join("stdout")).unwrap(), b"yes\n");
                }
            }
            let completed: serde_json::Value = serde_json::from_slice(
                &fs::read(directory.join("shrink").join(format!("{attempt}.json"))).unwrap(),
            )
            .unwrap();
            assert_eq!(completed["predicate"], true);
            assert_eq!(completed["class"], "candidate_failure");
            assert_eq!(fake.calls, 5 * (attempt + 2));
            wire(&report);
            drop((report, persistence, fake));
            released_budget(&budget).await;
        }
    });
}

#[test]
fn two_pass_shrinking_reuses_both_side_pipelines() {
    run_test(move || async move {
        let f = Fixture::new();
        let ready = ready(&f, "python", 0, &Tools);
        let budget = ready.budget.clone();
        let mut req = shrinking_request(&ready, &Clock::default(), 1, Duration::from_secs(30));
        req.templates = req.templates.two_pass(None).unwrap();
        req.two_pass = Some(Box::new(crate::config::RunTwiceSettings {
            bridge: None,
            checker_run1: true,
        }));
        let mut fake = Script {
            fail: Some(id(0, BatchRole::CandidateChecker)),
            observe_passes: true,
            ..Default::default()
        };
        let mut persistence = JobPersistence::new(&ready).unwrap();
        let report = Engine::stress(ready, req)
            .unwrap()
            .run_stress(&mut fake, &mut persistence, &mut PromoteOriginal)
            .await;
        let summary = stress(&report);
        assert_eq!(summary.counters.runs_started, 8);
        assert_eq!(summary.counters.retired, 1);
        assert_eq!(summary.shrink.as_ref().unwrap().attempts, 1);
        assert_eq!(summary.shrink.as_ref().unwrap().stop, "attempts");
        assert_eq!(fake.calls, 16);
        let search = &fake.pass_environments[..8];
        let attempt = &fake.pass_environments[8..];
        assert_eq!(search, attempt);
        for (role, value) in attempt {
            assert_eq!(*value, role.pass().map(|pass| pass.to_string().into()));
        }
        assert_eq!(report.data().result.verdict, JobVerdict::CandidateFailure);
        wire(&report);
        drop((report, persistence, fake));
        released_budget(&budget).await;
    });
}

#[test]
fn replacing_best_removes_old_evidence_and_stops_on_partial_removal() {
    run_test(move || async move {
        for fail_old_best in [false, true] {
            let f = Fixture::new();
            let ready = ready(&f, "python", 0, &Tools);
            let budget = ready.budget.clone();
            let directory = ready.dir.clone();
            let mut req = shrinking_request(&ready, &Clock::default(), 64, Duration::from_secs(30));
            req.size = Some((3, 100));
            req.shrink.as_mut().unwrap().extra_seeds = 0;
            let mut persistence = JobPersistence::new(&ready).unwrap();
            let mut fake = Script {
                fail_checkers: true,
                shrink_pass: true,
                shrink_failures: Some([4, 5]),
                ..Default::default()
            };
            let mut hooks = ShrinkRetirement {
                fail_old_best,
                ..Default::default()
            };
            let report = Engine::stress(ready, req)
                .unwrap()
                .run_stress(&mut fake, &mut persistence, &mut hooks)
                .await;
            let summary = stress(&report);
            let shrink = summary.shrink.as_ref().unwrap();
            assert_eq!(shrink.attempts, 6);
            assert_eq!(shrink.to.size, 26);
            assert_eq!(shrink.best_attempt, Some(5));
            assert_eq!(
                shrink.stop,
                if fail_old_best {
                    "cleanup_failed"
                } else {
                    "schedule_exhausted"
                }
            );
            assert_eq!(
                directory.join("shrink").join("4.generator").exists(),
                fail_old_best
            );
            assert!(
                directory
                    .join("shrink")
                    .join("5.generator")
                    .join("record.json")
                    .is_file()
            );
            assert_eq!(summary.counters.retired, 1);
            assert_eq!(summary.counters.failing, 1);
            assert_eq!(summary.failures.len(), 1);
            let old: serde_json::Value =
                serde_json::from_slice(&fs::read(directory.join("shrink").join("4.json")).unwrap())
                    .unwrap();
            assert!(
                old["runs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|run| run["record"].is_null())
            );
            let best: serde_json::Value =
                serde_json::from_slice(&fs::read(directory.join("shrink").join("5.json")).unwrap())
                    .unwrap();
            assert!(
                best["runs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|run| run["record"]["path"].is_string())
            );
            if fail_old_best {
                assert_eq!(
                    report.data().result.verdict,
                    report::JobVerdict::StressCleanupFailed
                );
                assert_eq!(summary.cleanup_failed.paths.len(), 1);
            }
            wire(&report);
            drop((report, persistence, fake));
            released_budget(&budget).await;
        }
    });
}

#[test]
fn saved_child_uses_best_attempt_and_preserves_original_on_publication_failure() {
    run_test(move || async move {
        for two_pass in [false, true] {
            for obstruction in ["none", "published", "staging"] {
                let f = Fixture::new();
                let (ready, mut req) = saving_fixture_for_shape(&f, 2, two_pass);
                let budget = ready.budget.clone();
                let directory = ready.dir.clone();
                let original_id = FailureId {
                    epoch: ready.sequence.0.clone(),
                    sequence: ready.sequence.1,
                    iteration: 1,
                    shrunk: false,
                };
                let child_id = format!("{original_id}-s");
                let failures = f.path("problem").join("stress").join("failures");
                let child = failures.join(&child_id);
                let staged = directory.join("failures").join(&child_id);
                let obstruction_path = match obstruction {
                    "published" => Some(child.clone()),
                    "staging" => Some(staged.clone()),
                    _ => None,
                };
                if let Some(path) = &obstruction_path {
                    fs::create_dir_all(path).unwrap();
                    fs::write(path.join("sentinel"), b"kept").unwrap();
                }
                req.schedule = Schedule::Search {
                    start_seed: 19,
                    budget: SearchBudget {
                        iterations: 2,
                        time: Duration::from_secs(60),
                    },
                    keep_going: false,
                };
                req.size = Some((1, 100));
                req.shrink = Some(ShrinkBudget {
                    attempts: 1,
                    time: Duration::from_secs(30),
                    extra_seeds: 0,
                });
                let original_bytes = Arc::new(std::sync::Mutex::new(None));
                let observed = original_bytes.clone();
                let original_path = failures.join(original_id.to_string());
                let snapshot_path = original_path.clone();
                let mut persistence = JobPersistence::for_execution(&ready, None).unwrap();
                let mut fake = Script {
                    failing_iterations: Some([1, 1, 1]),
                    shrink_failures: Some([0, 0]),
                    ..Default::default()
                };
                let report = Engine::stress(ready, req)
                    .unwrap()
                    .observe(move |point| {
                        if matches!(point, Point::StressRunAdmit(run) if run.shrink) {
                            let mut snapshot = observed.lock().unwrap();
                            if snapshot.is_none() {
                                *snapshot =
                                    Some(fs::read(snapshot_path.join("failure.toml")).unwrap());
                            }
                        }
                    })
                    .run_stress(&mut fake, &mut persistence, &mut NoRetirementHooks)
                    .await;
                let summary = stress(&report);
                let shrink = summary.shrink.as_ref().unwrap();
                assert_eq!(shrink.best_attempt, Some(0));
                assert_eq!(shrink.to.size, 1);
                assert_eq!(summary.counters.admitted, 2);
                assert_eq!(summary.counters.retired, 2);
                assert_eq!(summary.counters.saved, 1);
                assert_eq!(summary.counters.promoted, 1);
                assert_eq!(summary.failures.len(), 1);
                assert_eq!(
                    fs::read(original_path.join("failure.toml")).unwrap(),
                    original_bytes.lock().unwrap().as_ref().unwrap().as_slice()
                );
                let output = wire(&report);
                let encoded = report::wire::encode_report_data(report.data()).unwrap();
                assert_eq!(report::wire::read::read_json(&encoded).unwrap(), output);
                if obstruction == "none" {
                    assert_eq!(shrink.publication, SaveOutcome::Promoted);
                    assert_eq!(output["stress"]["shrink"]["saved"], child_id);
                    let entry = crate::storage::stress_failures::classify(&child, "local:p");
                    assert_eq!(entry.state, "valid", "{entry:?}");
                    let manifest: toml_edit::DocumentMut =
                        fs::read_to_string(child.join("failure.toml"))
                            .unwrap()
                            .parse()
                            .unwrap();
                    assert_eq!(manifest["iteration"].as_str(), Some("1"));
                    assert_eq!(manifest["size"].as_str(), Some("1"));
                    assert_eq!(manifest["seeds"]["generator"].as_str(), Some("20"));
                    assert_eq!(
                        manifest["shrunk_from"]["id"].as_str(),
                        Some(original_id.to_string().as_str())
                    );
                    assert_eq!(
                        manifest["shape"].as_str(),
                        Some(if two_pass { "run_twice" } else { "batch" })
                    );
                    assert_eq!(
                        manifest["run"].as_array_of_tables().unwrap().len(),
                        if two_pass { 8 } else { 5 }
                    );
                    for file in entry.failure.unwrap().files {
                        assert!(
                            child
                                .join(file.path.split('/').collect::<PathBuf>())
                                .is_file()
                        );
                    }
                    let (_, selected) = crate::storage::stress_failures::load(
                        &f.path("problem"),
                        "local:p",
                        &original_id.to_string(),
                    )
                    .unwrap();
                    assert_eq!(selected.id, child_id);
                    let program_bytes: u64 = manifest["file"]
                        .as_array_of_tables()
                        .unwrap()
                        .iter()
                        .filter(|file| file["path"].as_str().unwrap().starts_with("bin/"))
                        .map(|file| file["bytes"].as_str().unwrap().parse::<u64>().unwrap())
                        .sum();
                    assert!(program_bytes > 0);
                    assert_eq!(summary.binaries_bytes, program_bytes * 2);
                } else {
                    assert!(output["stress"]["shrink"]["saved"].is_null());
                    assert_eq!(
                        output["stress"]["shrink"]["publication"]["kind"],
                        if obstruction == "published" {
                            "not_promoted"
                        } else {
                            "not_saved"
                        }
                    );
                    assert_eq!(
                        fs::read(obstruction_path.as_ref().unwrap().join("sentinel")).unwrap(),
                        b"kept"
                    );
                    if obstruction == "published" {
                        assert_eq!(
                            shrink.publication,
                            SaveOutcome::Staged(NotPromotedReason::Exists)
                        );
                        assert_eq!(
                            crate::storage::stress_failures::classify(&staged, "local:p").state,
                            "valid"
                        );
                        assert!(
                            crate::storage::stress_failures::load(
                                &f.path("problem"),
                                "local:p",
                                &original_id.to_string()
                            )
                            .is_err()
                        );
                        fs::remove_dir_all(&child).unwrap();
                    } else {
                        assert_eq!(
                            shrink.publication,
                            SaveOutcome::NotSaved(NotSavedReason::Io)
                        );
                        assert!(!child.exists());
                    }
                    let (_, selected) = crate::storage::stress_failures::load(
                        &f.path("problem"),
                        "local:p",
                        &original_id.to_string(),
                    )
                    .unwrap();
                    assert_eq!(selected.id, original_id.to_string());
                }
                assert!(
                    directory
                        .join("shrink")
                        .join("0.generator")
                        .join("out")
                        .join("stdout")
                        .is_file()
                );
                drop((report, persistence, fake));
                released_budget(&budget).await;
            }
        }
    });
}
