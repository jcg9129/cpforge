//! Cancellation snapshots during committed creation in an ordinary test job.
use super::*;
use crate::jobs::persist::JobPersistence;

struct Blocked {
    inner: SupervisorExecutor,
    run: &'static str,
    gate: Arc<s::CreationGate>,
}
impl Executor for Blocked {
    fn session_creator(&self) -> Option<Arc<s::Creator>> {
        Some(self.inner.creator())
    }
    fn session_options(&self, run: &RunIdentity) -> s::SpawnOptions {
        let mut options = s::SpawnOptions::default();
        if run.as_str() == self.run {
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
struct Release(Arc<s::CreationGate>);
impl Drop for Release {
    fn drop(&mut self) {
        self.0.release();
    }
}

fn engine(f: &Fixture) -> Engine<'static> {
    engine_cases(f, 1)
}
fn engine_cases(f: &Fixture, count: usize) -> Engine<'static> {
    let executable = serde_json::to_string(&fixture_path().to_string_lossy()).unwrap();
    f.write("cpforge.toml", &format!("schema = 1\n[languages.int]\nextensions = ['int']\nbuild = false\n[languages.int.run]\nargv = [{executable}, 'judge', 'interactor', 'accepted']\n[languages.chk]\nextensions = ['chk']\nbuild = false\n[languages.chk.run]\nargv = [{executable}, 'judge', 'simple', 'accepted']\n"));
    for file in ["main.py", "interactor.int", "checker.chk"] {
        f.write(&format!("problem/{file}"), "source\n");
    }
    let mut catalog = String::from("schema = 1\n");
    let ids: Vec<crate::names::Identifier> = (0..count)
        .map(|i| {
            if count == 1 {
                "a".parse().unwrap()
            } else {
                format!("t{i}").parse().unwrap()
            }
        })
        .collect();
    for id in &ids {
        catalog.push_str(&format!("[[test]]\nid = '{id}'\ninput = 'tests/{id}.in'\nanswer = 'tests/{id}.ans'\norigin = 'custom'\nenabled = true\n"));
        f.write(&format!("problem/tests/{id}.in"), "input\n");
        f.write(&format!("problem/tests/{id}.ans"), "answer\n");
    }
    f.write("problem/tests.toml", &catalog);
    f.write("problem/problem.toml", &format!("schema = 1\n[problem]\nid = 'local:p'\nkind = 'interactive'\n[config]\nlanguage = 'python'\n[config.run]\nargv = [{executable}, 'session-solution', 'echo']\n[check]\nkind = 'interactive'\nchecker = {{ sources = ['checker.chk'], language = 'chk', profile = 'simple' }}\n[check.interactive]\nchecking = 'interactor+checker'\ninteractor = {{ sources = ['interactor.int'], language = 'int', profile = 'testlib' }}\n"));
    let config = crate::config::load_config(&crate::config::ConfigRequest {
        environment: crate::config::Environment::default(),
        platform: crate::config::Platform::host(),
        current_dir: f.0.clone(),
        config_path: Some(f.path("user.toml")),
        workspace_root: Some(f.0.clone()),
        problem_file: Some(f.path("problem/problem.toml")),
        operation: crate::config::Operation::Test,
        ..crate::config::ConfigRequest::default()
    });
    let target = config.target().unwrap();
    let check = config.judging().unwrap().unwrap();
    let registered = f.job(256 << 20, PrunePolicy::default());
    let frozen = registered
        .inputs()
        .freeze_judged(&f.store(), &ids, &target, check, &f.path("problem"))
        .unwrap();
    let mut inputs = f.inputs(&Tools);
    inputs.report.problem_kind = "interactive".into();
    let ready = prepare_job(registered, frozen, &target, inputs).unwrap();
    Engine::new(
        ready,
        JobRequest::Test {
            comparator: Comparator::Exact,
        },
    )
    .unwrap()
}

async fn cancelled_creation(run: &'static str, role: r::SessionRole) {
    let f = Fixture::new();
    let engine = engine(&f);
    let budget = engine.ready.budget.clone();
    let directory = engine.ready.dir.clone();
    let intent = engine.cancellation();
    let snapshot = CancelToken::new();
    let observed = snapshot.clone();
    let engine = engine.observe(move |point| {
        if point == Point::AfterSnapshot {
            observed.cancel();
        }
    });
    let gate = Arc::new(s::CreationGate::after_commit());
    let release = Release(gate.clone());
    let mut executor = Blocked {
        inner: SupervisorExecutor::start().unwrap(),
        run,
        gate: gate.clone(),
    };
    let mut persistence = JobPersistence::for_execution(&engine.ready, None).unwrap();
    let mut hooks = NoHooks;
    let job = engine.run(&mut executor, &mut persistence, &mut hooks);
    let driver = async {
        gate.entered().await;
        intent.request_cancel(CancelSource::Api);
        snapshot.cancelled().await;
        // F has completed while the physical creation still owns its slot.
        assert!(s::debug_counters().slots_in_use > 0);
    };
    let (report, ()) = tokio::join!(job, driver);
    assert_eq!(report.data().result.verdict, r::JobVerdict::Cancelled);
    assert_eq!(
        report.data().tests[0].verdict,
        Some(r::TestVerdict::Cancelled)
    );
    let session = report.data().tests[0].session.as_ref().unwrap();
    assert_eq!(session.verdict, r::SessionVerdict::Cancelled);
    assert_eq!(session.decided_by, r::SessionDecision::Transferred { role });
    let executions = &report.data().executions;
    if role == r::SessionRole::Solution {
        assert_eq!(executions[0].result.coverage, r::Coverage::Transferred);
        assert_eq!(executions[1].result.coverage, r::Coverage::Transferred);
    } else {
        assert_eq!(executions[2].result.coverage, r::Coverage::Transferred);
    }
    let outcome = r::interactive_outcome(&r::InteractiveInput {
        test: "a",
        solution: &executions[0].result,
        interactor: &executions[1].result,
        checker: Some(&executions[2].result),
        record: &session.facts,
        authority: r::interactive::InteractiveAuthority {
            checking: Checking::InteractorChecker,
            checker_profile: JudgeProfile::Simple,
            early_reader_close: false,
        },
        scoring: r::Scoring::PassFail,
    });
    assert_eq!(outcome.verdict, r::TestVerdict::Cancelled);
    assert!(outcome.reduction.is_none());
    assert!(outcome.score.is_none());
    let frozen = r::wire::encode_report_data(report.data()).unwrap();
    let persisted = fs::read(directory.join("report.json")).unwrap();
    r::wire::read::read_document_kind(&persisted).unwrap();
    assert_eq!(
        r::wire::read::read_json(&frozen).unwrap(),
        r::wire::read::read_json(&persisted).unwrap()
    );
    drop(release);
    tokio::time::timeout(Duration::from_secs(5), async {
        while s::debug_counters().slots_in_use != 0 || s::debug_counters().service_pending != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("committed creation did not release");
    assert_eq!(r::wire::encode_report_data(report.data()).unwrap(), frozen);
    assert_eq!(fs::read(directory.join("report.json")).unwrap(), persisted);
    drop((outcome, report, executor, persistence));
    released_budget(&budget).await;
}

#[test]
fn committed_pair_creation_keeps_a_cancelled_test_snapshot() {
    isolated(
        "interactive_creation_tests::committed_pair_creation_keeps_a_cancelled_test_snapshot",
        || {
            run_test(move || async move {
                cancelled_creation("r00000", r::SessionRole::Solution).await;
            });
        },
    );
}

#[test]
fn committed_checker_creation_keeps_a_cancelled_test_snapshot() {
    isolated(
        "interactive_creation_tests::committed_checker_creation_keeps_a_cancelled_test_snapshot",
        || {
            run_test(move || async move {
                cancelled_creation("r00002", r::SessionRole::Checker).await;
            });
        },
    );
}

#[test]
fn four_interactive_groups_share_the_gate_and_keep_unique_checker_paths() {
    isolated(
        "interactive_creation_tests::four_interactive_groups_share_the_gate_and_keep_unique_checker_paths",
        || {
            run_test(move || async move {
                let f = Fixture::new();
                let engine = engine_cases(&f, 4).test_jobs(4);
                let budget = engine.ready.budget.clone();
                let engine = engine.observe(move |point| {
                    if matches!(point, Point::BeforeAdmission(3 | 6 | 9)) {
                        assert_eq!(
                            s::debug_counters().slots_in_use,
                            0,
                            "previous group's physical admissions must be released"
                        );
                    }
                });
                let mut executor = SupervisorExecutor::start().unwrap();
                let mut persistence = JobPersistence::for_execution(&engine.ready, None).unwrap();
                let report = engine
                    .run(&mut executor, &mut persistence, &mut NoHooks)
                    .await;
                assert_eq!(report.data().result.verdict, r::JobVerdict::Passed);
                assert_eq!(report.data().tests.len(), 4);
                let mut rids = std::collections::BTreeSet::new();
                for (index, execution) in report.data().executions.iter().enumerate() {
                    assert_eq!(execution.plan.index, index as u32);
                    assert_eq!(execution.result.coverage, r::Coverage::Started);
                    assert!(rids.insert(execution.run.as_ref().unwrap().as_str()));
                    assert_eq!(
                        execution.run.as_ref().unwrap().as_str(),
                        format!("r{index:05}")
                    );
                }
                for (index, test) in report.data().tests.iter().enumerate() {
                    assert_eq!(test.first_execution, (index * 3) as u32);
                    assert_eq!(test.execution_count, 3);
                    assert_eq!(test.verdict, Some(r::TestVerdict::Passed));
                }
                drop((report, executor, persistence));
                released_budget(&budget).await;
            });
        },
    );
}
