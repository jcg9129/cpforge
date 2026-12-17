//! Portable scheduler rows; real interactive groups live beside creation fixtures.
use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct Trace {
    starts: RefCell<Vec<u32>>,
    finishes: RefCell<Vec<u32>>,
    active: Cell<usize>,
    peak: Cell<usize>,
    changed: tokio::sync::Notify,
    physical: Arc<AtomicUsize>,
    physical_peak: Arc<AtomicUsize>,
}
#[derive(Clone)]
struct ParallelFake {
    trace: Rc<Trace>,
    wait_cancel: bool,
    panic: bool,
    delayed_release: bool,
    first_wait_for: usize,
}
impl Executor for ParallelFake {
    fn group_handle(&self) -> Option<Box<dyn Executor>> {
        Some(Box::new(self.clone()))
    }
    fn inline_judge(&self) -> bool {
        true
    }
    fn execute(
        &mut self,
        spec: Arc<ExecutionSpec>,
        cancel: CancelToken,
        events: RunEvents,
        resources: RunResources,
    ) -> JobFuture<'_, ExecutionRecord> {
        Box::pin(async move {
            if spec.stage == Stage::Build {
                let mut compiler = Fake::default();
                return compiler.execute(spec, cancel, events, resources).await;
            }
            if self.delayed_release {
                let count = self.trace.physical.fetch_add(1, Ordering::AcqRel) + 1;
                self.trace.physical_peak.fetch_max(count, Ordering::AcqRel);
            }
            self.trace.starts.borrow_mut().push(spec.execution);
            self.trace.active.set(self.trace.active.get() + 1);
            self.trace
                .peak
                .set(self.trace.peak.get().max(self.trace.active.get()));
            self.trace.changed.notify_one();
            let mut outcome = root(0);
            if self.wait_cancel {
                cancel.cancelled().await;
                outcome.stop_trigger = Some(supervisor::StopTrigger::Cancelled);
            } else {
                if spec.execution == 0 {
                    loop {
                        let changed = self.trace.changed.notified();
                        if self.trace.finishes.borrow().len() >= self.first_wait_for {
                            break;
                        }
                        changed.await;
                    }
                }
                // Every later member of the first wave finishes before its head.
                tokio::time::sleep(Duration::from_millis(
                    80 - u64::from(spec.execution.min(3)) * 20,
                ))
                .await;
            }
            self.trace.active.set(self.trace.active.get() - 1);
            self.trace.finishes.borrow_mut().push(spec.execution);
            self.trace.changed.notify_one();
            if self.panic {
                assert!(
                    !matches!(spec.execution, 0 | 2),
                    "injected execution failure"
                );
            }
            fs::write(spec.directory.join("out").join("stdout"), b"yes\n").unwrap();
            resources.retained_counter().fetch_add(4, Ordering::AcqRel);
            events.output(Stream::Stdout, b"yes\n");
            if self.delayed_release {
                let physical = self.trace.physical.clone();
                drop(tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    drop(resources);
                    physical.fetch_sub(1, Ordering::AcqRel);
                }));
            } else {
                drop(resources);
            }
            ExecutionRecord::Started(Box::new(outcome))
        })
    }
}
fn fake() -> ParallelFake {
    ParallelFake {
        trace: Rc::default(),
        wait_cancel: false,
        panic: false,
        delayed_release: false,
        first_wait_for: 3,
    }
}
fn engine(f: &Fixture, count: usize) -> Engine<'static> {
    Engine::new(
        ready_with_budget(f, "python", count, &Tools, 1 << 30),
        JobRequest::Test {
            comparator: Comparator::Tokens,
        },
    )
    .unwrap()
}
fn projection(report: &FinalizedReport) -> serde_json::Value {
    let doc: serde_json::Value =
        serde_json::from_slice(&report::wire::encode_report(report).unwrap()).unwrap();
    serde_json::json!({
        "executions": doc["executions"].as_array().unwrap().iter().map(|e| serde_json::json!([e["index"],e["role"],e["coverage"],e["summary"]["class"]])).collect::<Vec<_>>(),
        "tests": doc["tests"].as_array().unwrap().iter().map(|t| serde_json::json!([t["id"],t["executions"],t["verdict"],t["check"]])).collect::<Vec<_>>(),
        "result": doc["result"]
    })
}

#[test]
fn jobs_one_preserves_reports_events_and_result_lines() {
    run_test(move || async move {
        let mut reports = Vec::new();
        let mut lines = Vec::new();
        let mut events = Vec::new();
        for explicit in [false, true] {
            let f = Fixture::new();
            let stderr = HeldStderr::new(4);
            let mut engine = engine(&f, 4).progress(stderr.writer.queue());
            if explicit {
                engine = engine.test_jobs(1);
            }
            let mut receiver = engine.events().subscribe().unwrap();
            let report = engine
                .run(
                    &mut Fake::default(),
                    &mut MemoryPersistence::default(),
                    &mut NoHooks,
                )
                .await;
            reports.push(projection(&report));
            lines.push(stderr.finish(&[]));
            let mut sequence = Vec::new();
            while let Some(event) = receiver.recv().await {
                sequence.push((
                    event.seq,
                    match event.payload {
                        EventPayload::Progress { done, .. } => format!("progress:{done}"),
                        EventPayload::RunStarted { run, execution, .. } => {
                            format!("start:{run:?}:{execution}")
                        }
                        EventPayload::RunFinished { run, .. } => format!("finish:{run:?}"),
                        EventPayload::JobStarted { .. } => "job".into(),
                        _ => panic!("unexpected event"),
                    },
                ));
            }
            events.push(sequence);
        }
        assert_eq!(reports[0], reports[1]);
        assert_eq!(events[0], events[1]);
        assert_eq!(lines[0], lines[1]);
    });
}

#[test]
fn later_groups_finish_first_but_report_and_stderr_commit_in_plan_order() {
    run_test(move || async move {
        let f = Fixture::new();
        let stderr = HeldStderr::new(8);
        let engine = engine(&f, 8)
            .test_jobs(4)
            .output_events(true)
            .progress(stderr.writer.queue());
        let mut receiver = engine.events().subscribe().unwrap();
        let mut executor = fake();
        let report = engine
            .run(
                &mut executor,
                &mut MemoryPersistence::default(),
                &mut NoHooks,
            )
            .await;
        assert_eq!(report.data().result.verdict, JobVerdict::Passed);
        assert_eq!(executor.trace.peak.get(), 4);
        assert_eq!(
            &*executor.trace.starts.borrow(),
            &(0..8).collect::<Vec<_>>()
        );
        assert_ne!(executor.trace.finishes.borrow()[0], 0);
        for (index, (execution, test)) in report
            .data()
            .executions
            .iter()
            .zip(&report.data().tests)
            .enumerate()
        {
            assert_eq!(execution.plan.index, index as u32);
            assert_eq!(
                execution.run.as_ref().unwrap().as_str(),
                format!("r{index:05}")
            );
            assert_eq!(test.first_execution, index as u32);
            assert_eq!(test.execution_count, 1);
        }
        let stderr = stderr.finish(&[]);
        let lines: Vec<_> = stderr
            .lines()
            .filter(|line| line.starts_with('t'))
            .collect();
        for (index, line) in lines.iter().enumerate() {
            assert!(line.starts_with(&format!("t{index}  ")), "{stderr}");
        }
        assert_eq!(lines.len(), 8);
        let mut done = 0;
        let mut seq = 0;
        while let Some(event) = receiver.recv().await {
            assert_eq!(event.seq, seq);
            seq += 1;
            if let EventPayload::Progress { done: next, total } = event.payload {
                assert!(next > done);
                assert_eq!(total, 8);
                done = next;
            }
        }
        let terminal = receiver.terminal().await;
        assert_eq!(done, 8);
        assert_eq!(terminal.seq, seq + terminal.dropped);
    });
}

#[test]
fn gate_waits_for_physical_release_after_logical_completion() {
    run_test(move || async move {
        let f = Fixture::new();
        let mut executor = fake();
        executor.delayed_release = true;
        let report = engine(&f, 12)
            .test_jobs(4)
            .run(
                &mut executor,
                &mut MemoryPersistence::default(),
                &mut NoHooks,
            )
            .await;
        assert_eq!(report.data().result.verdict, JobVerdict::Passed);
        assert!(executor.trace.physical_peak.load(Ordering::Acquire) <= 4);
        assert_eq!(executor.trace.physical.load(Ordering::Acquire), 0);
    });
}

#[test]
fn cancellation_finishes_inflight_groups_and_skips_the_tail_in_plan_order() {
    run_test(move || async move {
        let f = Fixture::new();
        let engine = engine(&f, 8).test_jobs(4);
        let cancel = engine.cancellation();
        let mut executor = fake();
        executor.wait_cancel = true;
        let trace = executor.trace.clone();
        let driver = async {
            loop {
                let changed = trace.changed.notified();
                if trace.starts.borrow().len() == 4 {
                    break;
                }
                changed.await;
            }
            cancel.request_cancel(CancelSource::Api);
        };
        let mut persistence = MemoryPersistence::default();
        let mut hooks = NoHooks;
        let job = engine.run(&mut executor, &mut persistence, &mut hooks);
        let (report, ()) = tokio::join!(job, driver);
        assert_eq!(report.data().result.verdict, JobVerdict::Cancelled);
        assert_eq!(&*trace.starts.borrow(), &[0, 1, 2, 3]);
        for (index, execution) in report.data().executions.iter().enumerate() {
            assert_eq!(execution.plan.index, index as u32);
            if index >= 4 {
                assert_eq!(
                    execution.result.coverage,
                    Coverage::Skipped {
                        reason: SkipReason::Cancelled
                    }
                );
            }
        }
    });
}

#[test]
fn refusal_closes_unstarted_groups_while_earlier_groups_finish_normally() {
    run_test(move || async move {
        let f = Fixture::new();
        let engine = engine(&f, 8).test_jobs(4);
        let budget = engine.ready.budget.clone();
        let observed_budget = budget.clone();
        let held = Arc::new(std::sync::Mutex::new(None));
        let observation = held.clone();
        let engine = engine.observe(move |point| {
            if point == Point::AfterAdmission(2) {
                let usage = observed_budget.usage();
                *observation.lock().unwrap() = Some(
                    observed_budget
                        .reserve(observed_budget.limit() - usage.retained - usage.reserved)
                        .unwrap(),
                );
            }
        });
        let mut executor = fake();
        executor.first_wait_for = 1;
        let report = engine
            .run(
                &mut executor,
                &mut MemoryPersistence::default(),
                &mut NoHooks,
            )
            .await;
        let runs = &report.data().executions;
        assert_eq!(&*executor.trace.starts.borrow(), &[0, 1]);
        assert_eq!(runs[0].result.class, Some(RunClass::ExitedZero));
        assert_eq!(runs[1].result.class, Some(RunClass::ExitedZero));
        assert_eq!(
            runs[2].result.coverage,
            Coverage::NotStarted {
                reason: NotStartedReason::RetentionBudget
            }
        );
        for execution in &runs[3..] {
            assert_eq!(
                execution.result.coverage,
                Coverage::Skipped {
                    reason: SkipReason::AdmissionClosed
                }
            );
        }
        drop(report);
        drop(held.lock().unwrap().take());
        released_budget(&budget).await;
    });
}

#[test]
fn internal_locus_uses_plan_index_when_failures_finish_in_reverse_order() {
    run_test(move || async move {
        let f = Fixture::new();
        let mut executor = fake();
        executor.panic = true;
        let report = engine(&f, 4)
            .test_jobs(4)
            .run(
                &mut executor,
                &mut MemoryPersistence::default(),
                &mut NoHooks,
            )
            .await;
        assert_eq!(report.data().result.verdict, JobVerdict::InternalError);
        let finishes = executor.trace.finishes.borrow();
        assert!(
            finishes.iter().position(|i| *i == 2).unwrap()
                < finishes.iter().position(|i| *i == 0).unwrap()
        );
        assert_eq!(
            report.data().result.internal.as_ref().unwrap().locus,
            InternalLocus::Execution { index: 0 }
        );
    });
}

#[test]
fn builds_finish_before_parallel_test_admission() {
    run_test(move || async move {
        let f = Fixture::new();
        let ready = ready_with_budget(&f, "cpp", 4, &Tools, 1 << 30);
        let engine = Engine::new(
            ready,
            JobRequest::Test {
                comparator: Comparator::Tokens,
            },
        )
        .unwrap()
        .test_jobs(4);
        let mut executor = fake();
        let report = engine
            .run(
                &mut executor,
                &mut MemoryPersistence::default(),
                &mut NoHooks,
            )
            .await;
        assert_eq!(report.data().result.verdict, JobVerdict::Passed);
        assert_eq!(report.data().executions[0].plan.stage, Stage::Build);
        assert_eq!(
            report.data().build.as_ref().unwrap().result,
            BuildResult::Succeeded
        );
        assert_eq!(&*executor.trace.starts.borrow(), &[1, 2, 3, 4]);
        assert_eq!(executor.trace.peak.get(), 4);
    });
}

#[test]
fn concurrent_event_drops_preserve_the_terminal_gap_equation() {
    run_test(move || async move {
        let f = Fixture::new();
        let mut engine = engine(&f, 8).test_jobs(4).output_events(true);
        engine.events = Events::with_budget(3 * EVENT_BOUND);
        let mut receiver = engine.events().subscribe().unwrap();
        let report = engine
            .run(&mut fake(), &mut MemoryPersistence::default(), &mut NoHooks)
            .await;
        assert_eq!(report.data().result.verdict, JobVerdict::Passed);
        let mut received = 0;
        let mut previous = None;
        while let Some(event) = receiver.recv().await {
            assert!(previous.is_none_or(|seq| event.seq > seq));
            previous = Some(event.seq);
            received += 1;
        }
        let terminal = receiver.terminal().await;
        assert!(terminal.dropped > 0);
        assert_eq!(terminal.seq, received + terminal.dropped);
        assert_eq!(report.data().events.dropped, terminal.dropped);
    });
}

#[test]
fn a_judged_pipeline_releases_each_admission_before_its_next_run() {
    run_test(move || async move {
        let f = Fixture::new();
        for name in ["main.py", "validator.py", "checker.py"] {
            f.write(&format!("problem/{name}"), "source\n");
        }
        let target = f.target("python", "[check]\nkind='checker'\nvalidator={sources=['validator.py'],language='python',profile='simple',stdout_cap=4096,stderr_cap=4096}\nchecker={sources=['checker.py'],language='python',profile='simple',stdout_cap=4096,stderr_cap=4096}\n");
        let mut catalog = String::from("schema=1\n");
        let ids: Vec<crate::names::Identifier> =
            (0..4).map(|i| format!("t{i}").parse().unwrap()).collect();
        for id in &ids {
            catalog.push_str(&format!("[[test]]\nid='{id}'\ninput='tests/{id}.in'\nanswer='tests/{id}.ans'\norigin='custom'\nenabled=true\n"));
            f.write(&format!("problem/tests/{id}.in"), "input\n");
            f.write(&format!("problem/tests/{id}.ans"), "yes\n");
        }
        f.write("problem/tests.toml", &catalog);
        let config = crate::config::load_config(&crate::config::ConfigRequest {
            environment: crate::config::Environment::default(),
            platform: Platform::host(),
            current_dir: f.0.clone(),
            config_path: Some(f.path("user.toml")),
            workspace_root: Some(f.0.clone()),
            problem_file: Some(f.path("problem/problem.toml")),
            operation: crate::config::Operation::Test,
            ..crate::config::ConfigRequest::default()
        });
        let registered = f.job(1 << 30, PrunePolicy::default());
        let frozen = registered
            .inputs()
            .freeze_judged(
                &f.store(),
                &ids,
                &target,
                config.judging().unwrap().unwrap(),
                &f.path("problem"),
            )
            .unwrap();
        let ready = prepare_job(registered, frozen, &target, f.inputs(&Tools)).unwrap();
        let engine = Engine::new(
            ready,
            JobRequest::Test {
                comparator: Comparator::Tokens,
            },
        )
        .unwrap()
        .test_jobs(4);
        let mut executor = fake();
        executor.delayed_release = true;
        let report = engine
            .run(
                &mut executor,
                &mut MemoryPersistence::default(),
                &mut NoHooks,
            )
            .await;
        assert_eq!(report.data().result.verdict, JobVerdict::Passed);
        assert_eq!(report.data().executions.len(), 12);
        assert_eq!(report.data().tests.len(), 4);
        assert!(executor.trace.physical_peak.load(Ordering::Acquire) <= 4);
        assert_eq!(executor.trace.physical.load(Ordering::Acquire), 0);
    });
}
