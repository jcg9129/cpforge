//! Full session retirement, with controlled cancellation and creation holds.
use super::*;

fn interactive_request(ready: &ReadyJob<'_>, f: &Fixture, iterations: u64) -> StressRequest {
    interactive_request_for(ready, f, iterations, false)
}

fn interactive_request_for(
    ready: &ReadyJob<'_>,
    f: &Fixture,
    iterations: u64,
    shrinking: bool,
) -> StressRequest {
    f.write("problem/problem.toml", "schema=1\n[problem]\nid='local:p'\nkind='interactive'\n[config]\nlanguage='python'\n[check]\nkind='interactive'\nanswer='none'\nchecker={sources=['checker.py'],language='python',profile='testlib'}\nvalidator={sources=['val.py'],language='python',profile='simple'}\n[check.interactive]\nchecking='interactor+checker'\ninteractor={sources=['int.py'],language='python',profile='testlib'}\n");
    let config = crate::config::load_config(&crate::config::ConfigRequest {
        environment: crate::config::Environment::default(),
        platform: crate::config::Platform::host(),
        current_dir: f.0.clone(),
        config_path: Some(f.path("user.toml")),
        workspace_root: Some(f.0.clone()),
        problem_file: Some(f.path("problem/problem.toml")),
        ..crate::config::ConfigRequest::default()
    });
    let check = config.judging().unwrap().unwrap();
    let Some(PlannedTarget::BuildFree(free)) = &ready.planned_target else {
        panic!("build-free fixture");
    };
    let base = free.run(ready.dir.join("template").join("cwd")).unwrap();
    let template = |body: &str| {
        let mut stage = base.clone();
        let crate::exec::ResolvedCommand::Argv { program, args } = &mut stage.command else {
            panic!("argv");
        };
        program.path = PathBuf::from("/bin/sh");
        program.record.chosen_path = program.path.clone();
        program.record.request = crate::exec::ProgramRequest::Path(program.path.clone());
        *args = vec!["-c".into(), body.into(), "fixture".into()];
        stage.stdout.bytes.value = 1024;
        stage.stderr.bytes.value = 1024 * 1024;
        stage.stdout.policy = CapPolicy::Kill;
        RunTemplate::new(Box::new(stage), 1024, 1024 * 1024).unwrap()
    };
    let solution = r#"read -r x; printf '%s\n' "$x""#;
    let interactor = r#"printf 'hello\n'; read -r x; printf '%s\n' "$x" > "$2"; printf '<result outcome="accepted"/>' > "$4""#;
    let checker = if shrinking {
        r#"case "$2" in *brute_checker*) printf '<result outcome="accepted"/>' > "$4"; exit 0;; esac; read -r size seed < "$1"; if [ "$size" = 2 ] || [ "$seed" != 0 ]; then printf '<result outcome="wrong-answer"/>' > "$4"; exit 1; else printf '<result outcome="accepted"/>' > "$4"; fi"#
    } else {
        r#"printf '<result outcome="accepted"/>' > "$4""#
    };
    let mut generator = template(if shrinking {
        r#"printf '%s %s\n' "$1" "$2""#
    } else {
        "printf '0\\n'"
    });
    if shrinking {
        let crate::exec::ResolvedCommand::Argv { args, .. } = &mut generator.value_mut().command
        else {
            panic!("argv");
        };
        args.push("0".into());
        generator.value_mut().size_arguments = vec![(3, vec![None])];
    }
    let templates = BatchTemplates::new(
        generator,
        Some(template("exit 0")),
        Some(template(solution)),
        template(solution),
        Some(template(checker)),
    )
    .unwrap()
    .interactive(template(interactor))
    .unwrap();
    let mut request = StressRequest::new(
        templates,
        Schedule::Search {
            start_seed: 0,
            budget: SearchBudget {
                iterations,
                time: Duration::from_secs(60),
            },
            keep_going: true,
        },
        Comparator::Exact,
    );
    request.interactive = Some(Box::new(check.clone()));
    request.check_config = Some(Box::new(check.report_config()));
    request.checker_profile = report::JudgeProfile::Testlib;
    request.clock = Box::<Clock>::default();
    request
}

#[test]
fn shrinking_uses_the_session_pipeline_and_attempt_role_seeds() {
    if !isolated(
        "interactive::shrinking_uses_the_session_pipeline_and_attempt_role_seeds",
        false,
    ) {
        return;
    }
    run_test(move || async move {
        supervisor::init_process().unwrap();
        let f = Fixture::new();
        let ready = ready(&f, "python", 0, &Tools);
        let budget = ready.budget.clone();
        let directory = ready.dir.clone();
        let mut request = interactive_request_for(&ready, &f, 1, true);
        request.schedule = Schedule::Search {
            start_seed: 0,
            budget: SearchBudget {
                iterations: 1,
                time: Duration::from_secs(60),
            },
            keep_going: false,
        };
        request.size = Some((1, 2));
        request.shrink = Some(ShrinkBudget {
            attempts: 64,
            time: Duration::from_secs(30),
            extra_seeds: 8,
        });
        let config = request.interactive.as_mut().unwrap();
        let settings = config.interactive.as_mut().unwrap();
        settings.solution_seed.value = report::SeedMode::Env;
        settings.interactor.seed = Some(settings.solution_seed.clone());
        request.check_config = Some(Box::new(config.report_config()));
        let engine = Engine::stress(ready, request).unwrap();
        let mut executor = SupervisorExecutor::start().unwrap();
        let mut persistence = JobPersistence::for_execution(&engine.ready, None).unwrap();
        let report = engine
            .run_stress(&mut executor, &mut persistence, &mut PromoteOriginal)
            .await;
        let summary = stress(&report);
        assert_eq!(summary.counters.retired, 1);
        assert_eq!(summary.counters.runs_started, 8);
        assert_eq!(summary.counters.failing, 1);
        let shrink = summary.shrink.as_ref().unwrap();
        assert_eq!(shrink.attempts, 2);
        assert_eq!(shrink.best_attempt, Some(1));
        assert_eq!(shrink.to.size, 1);
        assert_eq!(shrink.stop, "schedule_exhausted");
        assert_ne!(shrink.to.seed, shrink.from.seed);
        let attempt: serde_json::Value =
            serde_json::from_slice(&fs::read(directory.join("shrink").join("1.json")).unwrap())
                .unwrap();
        assert_eq!(attempt["seeds"]["generator"], shrink.to.seed.to_string());
        for (role, key, kind) in [
            (BatchRole::Candidate, "CPF_SEED_SOLUTION", "solution"),
            (BatchRole::Brute, "CPF_SEED_SOLUTION", "solution"),
            (
                BatchRole::CandidateInteractor,
                "CPF_SEED_INTERACTOR",
                "interactor",
            ),
            (
                BatchRole::BruteInteractor,
                "CPF_SEED_INTERACTOR",
                "interactor",
            ),
        ] {
            let expected = derived_seed(kind, shrink.to.seed).to_string();
            assert_eq!(attempt["seeds"][kind], expected);
            let path = directory
                .join("shrink")
                .join(format!("1.{}", role.token()))
                .join("spec.json");
            let spec: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            let entry = spec["env"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["name"]["utf8"] == key)
                .unwrap();
            assert_eq!(entry["value"]["utf8"], expected);
        }
        assert_eq!(
            report.data().result.verdict,
            report::JobVerdict::CandidateFailure
        );
        wire(&report);
        drop((report, executor, persistence));
        released_budget(&budget).await;
    });
}

#[cfg(target_os = "macos")]
#[derive(Debug, Default)]
struct MemoryRecords {
    checked: u64,
}

#[cfg(target_os = "macos")]
impl RetirementHooks for MemoryRecords {
    fn inspect_records(&mut self, runs: &[RetirementRun]) {
        for run in runs {
            // Every role uses a fresh sampler, including very short zero-sample
            // runs. Passing iterations discard these records without publishing.
            let spec = ArtifactRef {
                digest: run.digest,
                path: None,
                error: None,
            };
            let bytes = report::wire::encode_record(&report::wire::Record {
                platform: "unix",
                spec: &spec,
                execution: run.record.as_ref(),
            })
            .unwrap();
            let record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let peak = record["measurements"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["kind"] == "peak_memory")
                .unwrap();
            assert_eq!(peak["scope"], "root");
            assert_eq!(peak["sampling"]["interval_us"], "10000");
            let attempted = peak["sampling"]["samples"]
                .as_str()
                .unwrap()
                .parse::<u64>()
                .unwrap();
            let incomplete = peak["sampling"]["incomplete_samples"]
                .as_str()
                .unwrap()
                .parse::<u64>()
                .unwrap();
            assert!(incomplete <= attempted);
            self.checked += 1;
        }
    }
}

async fn passing(iterations: u64) {
    supervisor::init_process().unwrap();
    let f = Fixture::new();
    let ready = ready(&f, "python", 0, &Tools);
    let request = interactive_request(&ready, &f, iterations);
    let budget = ready.budget.clone();
    let directory = ready.dir.clone();
    type Sample = (
        (u64, u64),
        crate::storage::budget::BudgetUsage,
        supervisor::ProcessSample,
    );
    let samples = Arc::new(Mutex::new(None::<Sample>));
    let observed = samples.clone();
    let retired = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let observed_retired = retired.clone();
    let accounting = budget.clone();
    let first_observer_failure = Arc::new(Mutex::new(None));
    let observer_failure = first_observer_failure.clone();
    let engine = Engine::stress(ready, request)
        .unwrap()
        .observe(move |point| {
            let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                match point {
                    Point::StressIterationAdmit(k) => {
                        assert_eq!(observed_retired.load(Ordering::Acquire), k);
                        assert_eq!(supervisor::debug_counters().slots_in_use, 0);
                    }
                    Point::StressRunAdmit(run) => {
                        assert_eq!(observed_retired.load(Ordering::Acquire), run.iteration);
                        assert!(
                            !id(run.iteration + 1, BatchRole::Generator)
                                .directory(&directory)
                                .exists()
                        );
                        assert!(supervisor::debug_counters().slots_in_use <= 2);
                    }
                    _ => {}
                }
                if let Point::StressRetired { iteration, debug } = point {
                    observed_retired.store(iteration + 1, Ordering::Release);
                    assert_eq!(debug, RetirementDebug::default());
                    let resources = supervisor::debug_counters();
                    assert_eq!(resources.slots_in_use, 0);
                    assert_eq!(resources.credits_in_use, 3); // job 2 + cleanup 1
                    assert_eq!(resources.service_pending, 0);
                    assert_eq!(resources.transferred_workers, 0);
                    #[cfg(feature = "storage-test-hooks")]
                    assert_eq!(resources.owned_resources, 0, "{resources:?}");
                    assert_eq!(
                        fs::read_dir(directory.join("iterations")).unwrap().count(),
                        0
                    );
                    if (iteration + 1) % (iterations / 10) == 0 {
                        let measured = (
                            tree_size(&directory),
                            accounting.usage(),
                            supervisor::process_sample(),
                        );
                        assert_eq!(measured.1.reserved, 2 * STRESS_REPORT_BOUND as u64);
                        let mut samples = observed.lock().unwrap();
                        if let Some((files, usage, process)) = samples.as_ref() {
                            assert_eq!(measured.0, *files);
                            assert_eq!(measured.1, *usage);
                            // Linux can still enumerate an exiting task after
                            // pthread_join returns. Thread ownership is checked
                            // above by the credits and pending-worker counters,
                            // which must agree at every retirement. A procfs
                            // task count is not that release barrier.
                            assert_eq!(
                                measured.2.descriptors,
                                process.descriptors,
                                "iteration {iteration}: first={process:?}, current={:?}\n{}",
                                measured.2,
                                supervisor::thread_report(),
                            );
                            assert!(
                                measured.2.resident <= process.resident + (16 << 20),
                                "iteration {iteration}: first={process:?}, current={:?}",
                                measured.2,
                            );
                        } else {
                            *samples = Some(measured);
                        }
                    }
                }
            }));
            if let Err(panic) = checked {
                observer_failure.lock().unwrap().get_or_insert(point);
                std::panic::resume_unwind(panic);
            }
        });
    let mut executor = SupervisorExecutor::start().unwrap();
    let mut persistence = JobPersistence::for_execution(&engine.ready, None).unwrap();
    #[cfg(target_os = "macos")]
    let mut retirement = MemoryRecords::default();
    #[cfg(not(target_os = "macos"))]
    let mut retirement = NoRetirementHooks;
    let report = engine
        .run_stress(&mut executor, &mut persistence, &mut retirement)
        .await;
    assert_eq!(
        report.data().result.verdict,
        report::JobVerdict::Passed,
        "internal={:?}, first failed observation={:?}, last retired iteration={:?}, stress={:#?}",
        report.data().result.internal,
        first_observer_failure.lock().unwrap(),
        retired.load(Ordering::Acquire).checked_sub(1),
        stress(&report),
    );
    assert_eq!(stress(&report).counters.retired, iterations);
    assert_eq!(retired.load(Ordering::Acquire), iterations);
    assert_eq!(stress(&report).counters.runs_started, iterations * 8);
    #[cfg(target_os = "macos")]
    assert_eq!(retirement.checked, iterations * 8);
    assert_eq!(stress(&report).counters.classes[0], iterations);
    assert!(
        report::wire::encode_report_data(report.data())
            .unwrap()
            .len()
            <= STRESS_REPORT_BOUND
    );
    drop((report, executor, persistence));
    released_budget(&budget).await;
}

#[test]
fn st_l01_interactive_engine_one_hundred_iterations() {
    if !isolated(
        "interactive::st_l01_interactive_engine_one_hundred_iterations",
        false,
    ) {
        return;
    }
    run_test(move || async move {
        passing(100).await;
    });
}

#[test]
#[ignore = "ten thousand full interactive iterations; weekly plateau workflow"]
fn st_l07_interactive_plateau_ten_thousand_iterations() {
    if !isolated(
        "interactive::st_l07_interactive_plateau_ten_thousand_iterations",
        true,
    ) {
        return;
    }
    run_test(move || async move {
        passing(10_000).await;
    });
}

#[test]
fn st_l03_intent_before_candidate_pair_keeps_the_eighth_iteration() {
    if !isolated(
        "interactive::st_l03_intent_before_candidate_pair_keeps_the_eighth_iteration",
        false,
    ) {
        return;
    }
    run_test(move || async move {
        let f = Fixture::new();
        let ready = ready(&f, "python", 0, &Tools);
        let request = interactive_request(&ready, &f, 10);
        let budget = ready.budget.clone();
        let directory = ready.dir.clone();
        let cancel = CancelState::new();
        let observed = cancel.clone();
        let engine = Engine::stress_with_cancellation(ready, request, cancel)
            .unwrap()
            .observe(move |point| {
                if point == Point::StressRunAdmit(id(7, BatchRole::Candidate)) {
                    observed.request_cancel(CancelSource::Api);
                }
            });
        let mut executor = SupervisorExecutor::start().unwrap();
        let mut persistence = JobPersistence::for_execution(&engine.ready, None).unwrap();
        let report = engine
            .run(&mut executor, &mut persistence, &mut NoHooks)
            .await;
        assert_eq!(stress(&report).counters.retired, 8);
        assert_eq!(stress(&report).counters.classes[7], 1);
        assert_eq!(report.data().result.verdict, report::JobVerdict::Cancelled);
        assert!(!id(7, BatchRole::Candidate).directory(&directory).exists());
        for role in [
            BatchRole::Generator,
            BatchRole::Validator,
            BatchRole::Brute,
            BatchRole::BruteInteractor,
            BatchRole::BruteChecker,
        ] {
            for name in ["spec.json", "record.json", "cleanup.log"] {
                assert!(id(7, role).directory(&directory).join(name).is_file());
            }
        }
        drop((report, executor, persistence));
        released_budget(&budget).await;
    });
}

#[cfg(feature = "storage-test-hooks")]
struct Blocked {
    inner: SupervisorExecutor,
    role: BatchRole,
    gate: Arc<supervisor::CreationGate>,
}
#[cfg(feature = "storage-test-hooks")]
impl Executor for Blocked {
    fn session_creator(&self) -> Option<Arc<supervisor::Creator>> {
        Some(self.inner.creator())
    }
    fn session_options(&self, run: &RunIdentity) -> supervisor::SpawnOptions {
        let mut options = supervisor::SpawnOptions::default();
        if matches!(run, RunIdentity::Iteration(id) if id.role == self.role) {
            options.creation_gate = Some(self.gate.clone());
        }
        options
    }
    fn prepare_run(
        &mut self,
        preparation: RunPreparation,
        cancel: CancelToken,
    ) -> JobFuture<'_, PreparedRun> {
        self.inner.prepare_run(preparation, cancel)
    }
    fn execute(
        &mut self,
        spec: Arc<ExecutionSpec>,
        cancel: CancelToken,
        events: RunEvents,
        resources: RunResources,
    ) -> JobFuture<'_, ExecutionRecord> {
        self.inner.execute(spec, cancel, events, resources)
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn st_l19_transferred_pair_and_checker_finalize_before_the_creation_returns() {
    if !isolated(
        "interactive::st_l19_transferred_pair_and_checker_finalize_before_the_creation_returns",
        false,
    ) {
        return;
    }
    run_test(move || async move {
        for role in [BatchRole::Candidate, BatchRole::CandidateChecker] {
            let f = Fixture::new();
            let ready = ready(&f, "python", 0, &Tools);
            let request = interactive_request(&ready, &f, 1);
            let budget = ready.budget.clone();
            let cancel = CancelState::new();
            let intent = cancel.clone();
            let finalized = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let observed = finalized.clone();
            let engine = Engine::stress_with_cancellation(ready, request, cancel)
                .unwrap()
                .observe(move |point| {
                    if matches!(
                        point,
                        Point::StressRetire {
                            step: RetirementStep::Finalize,
                            ..
                        }
                    ) {
                        observed.store(true, Ordering::Release);
                    }
                });
            let gate = Arc::new(supervisor::CreationGate::after_commit());
            let mut executor = Blocked {
                inner: SupervisorExecutor::start().unwrap(),
                role,
                gate: gate.clone(),
            };
            let mut persistence = JobPersistence::for_execution(&engine.ready, None).unwrap();
            let mut hooks = NoHooks;
            let run = engine.run(&mut executor, &mut persistence, &mut hooks);
            let driver = async {
                gate.entered().await;
                intent.request_cancel(CancelSource::Api);
                yield_until("interactive cancellation snapshot", || {
                    finalized.load(Ordering::Acquire)
                })
                .await;
                assert!(supervisor::debug_counters().slots_in_use > 0);
                // Leave the physical creation blocked beyond the R6 bound.
                tokio::time::sleep(Duration::from_millis(5200)).await;
            };
            let (report, ()) = tokio::join!(run, driver);
            assert_eq!(report.data().result.verdict, report::JobVerdict::Cancelled);
            assert!(!stress(&report).cleanup_failed.paths.is_empty());
            assert_eq!(stress(&report).counters.classes[7], 1);
            gate.release();
            drop((report, executor, persistence));
            released_budget(&budget).await;
        }
    });
}
