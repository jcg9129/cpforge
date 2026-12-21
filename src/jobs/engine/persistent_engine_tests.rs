//! Main-engine integration for shared-root publication and admission.
use super::*;
use crate::jobs::persist::JobPersistence;
use serde_json::Value as Json;
use std::fs;

fn engine(f: &Fixture, solution: &str, scenarios: &[&str], wall_ms: u64) -> Engine<'static> {
    engine_with_validation(f, solution, scenarios, wall_ms, false)
}

fn engine_with_validation(
    f: &Fixture,
    solution: &str,
    scenarios: &[&str],
    wall_ms: u64,
    validated: bool,
) -> Engine<'static> {
    let executable = serde_json::to_string(&fixture_path().to_string_lossy()).unwrap();
    f.write("cpforge.toml", &format!("schema = 1\n[languages.int]\nextensions = ['int']\nbuild = false\n[languages.int.run]\nargv = [{executable}, 'judge', 'interactor', 'accepted']\n"));
    if validated {
        let mut workspace = fs::read_to_string(f.path("cpforge.toml")).unwrap();
        workspace.push_str(&format!("[languages.val]\nextensions = ['val']\nbuild = false\n[languages.val.run]\nargv = [{executable}, 'judge', 'validator', 'accepted']\n"));
        f.write("cpforge.toml", &workspace);
        f.write("problem/validator.val", "source\n");
    }
    let validator = if validated {
        "validator = { sources = ['validator.val'], language = 'val', profile = 'simple' }\n"
    } else {
        ""
    };
    f.write("problem/main.py", "source\n");
    f.write("problem/interactor.int", "source\n");
    let registered = f.job(256 << 20, PrunePolicy::default());
    let marker = serde_json::to_string(
        &registered
            .dir
            .join(
                if matches!(solution, "persistent-extra" | "persistent-crash-between") {
                    "r00001/cwd/report"
                } else if solution == "persistent-crash-validator" {
                    "r00003/cwd/argv.txt"
                } else {
                    "second-case"
                },
            )
            .to_string_lossy(),
    )
    .unwrap();
    f.write("problem/problem.toml", &format!("schema = 1\n[problem]\nid = 'local:p'\nkind = 'interactive'\n[config]\nlanguage = 'python'\n[config.run]\nargv = [{executable}, 'session-solution', '{solution}', {marker}]\ndeadline_s = '{wall_ms}ms'\n[check]\nkind = 'interactive'\n{validator}[check.interactive]\nchecking = 'interactor'\nmode = 'relay'\npersistent = true\nsolution_seed = 'env'\ninteractor_allowance_s = 1\npeer_allowance_s = '100ms'\ninteractor = {{ sources = ['interactor.int'], language = 'int', profile = 'testlib', seed = 'env' }}\n"));
    let mut catalog = String::from("schema = 1\n");
    let ids: Vec<crate::names::Identifier> = (0..scenarios.len())
        .map(|i| format!("t{i}").parse().unwrap())
        .collect();
    for id in &ids {
        catalog.push_str(&format!("[[test]]\nid = '{id}'\ninput = 'tests/{id}.in'\nanswer = 'tests/{id}.ans'\norigin = 'custom'\nenabled = true\n"));
        f.write(&format!("problem/tests/{id}.in"), "input\n");
        f.write(&format!("problem/tests/{id}.ans"), "answer\n");
    }
    f.write("problem/tests.toml", &catalog);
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
    let frozen = registered
        .inputs()
        .freeze_judged(&f.store(), &ids, &target, check, &f.path("problem"))
        .unwrap();
    let mut inputs = f.inputs(&Tools);
    inputs.report.problem_kind = "interactive".into();
    let ready = prepare_job(registered, frozen, &target, inputs).unwrap();
    let mut engine = Engine::new(
        ready,
        JobRequest::Test {
            comparator: Comparator::Exact,
        },
    )
    .unwrap();
    let mut position = 0;
    for execution in &mut engine.plan {
        if matches!(execution.role, crate::jobs::engine::Role::Interactor { .. }) {
            let Recipe::Resolved(stage) = &mut execution.recipe else {
                panic!("fixture recipe")
            };
            let crate::exec::ResolvedCommand::Argv { args, .. } = &mut stage.command else {
                panic!("fixture argv")
            };
            assert_eq!(args[2], "accepted");
            args[2] = scenarios[position].into();
            position += 1;
        }
    }
    engine
}

async fn execute(engine: Engine<'_>) -> Arc<FinalizedReport> {
    let mut executor = SupervisorExecutor::start().unwrap();
    let mut persistence = JobPersistence::for_execution(&engine.ready, None).unwrap();
    engine
        .run(&mut executor, &mut persistence, &mut NoHooks)
        .await
}

fn wire(report: &FinalizedReport) -> Json {
    let bytes = r::wire::encode_report_data(report.data()).unwrap();
    let value: Json = serde_json::from_slice(&bytes).unwrap();
    // This is the same full reader used by fsck, not just JSON parsing.
    r::wire::read::validate_job_source(&value, bytes.len()).unwrap();
    value
}

#[test]
fn shared_solution_and_each_admitted_interactor_publish_specs_and_records() {
    isolated(
        "persistent_engine_tests::shared_solution_and_each_admitted_interactor_publish_specs_and_records",
        || {
            run_test(move || async move {
                let f = Fixture::new();
                let engine = engine(&f, "persistent", &["accepted"; 3], 2000);
                let directory = engine.ready.dir.clone();
                let budget = engine.ready.budget.clone();
                let report = execute(engine).await;
                let value = wire(&report);
                assert_eq!(value["result"]["verdict"], "passed");
                assert_eq!(
                    value["sessions"][0]["tests"],
                    serde_json::json!(["t0", "t1", "t2"])
                );
                assert_eq!(value["executions"].as_array().unwrap().len(), 4);
                assert_eq!(
                    value["executions"][0]["role"],
                    serde_json::json!({"kind":"session","session":0})
                );
                for (position, test) in value["tests"].as_array().unwrap().iter().enumerate() {
                    assert_eq!(test["solution"], 0);
                    assert_eq!(
                        test["executions"],
                        serde_json::json!({"first":position + 1,"count":1})
                    );
                    assert_eq!(test["session"]["persistent"]["position"], position);
                    assert_eq!(
                        test["session"]["seeds"]["solution"],
                        value["tests"][0]["session"]["seeds"]["solution"]
                    );
                }
                for (index, execution) in value["executions"].as_array().unwrap().iter().enumerate()
                {
                    assert_eq!(execution["run"], format!("r{index:05}"));
                    for name in ["spec", "record"] {
                        let path = execution[name]["path"].as_str().unwrap();
                        assert!(directory.join(path).is_file());
                        assert!(execution[name]["error"].is_null());
                    }
                    let spec: Json = serde_json::from_slice(
                        &fs::read(directory.join(execution["spec"]["path"].as_str().unwrap()))
                            .unwrap(),
                    )
                    .unwrap();
                    assert_eq!(
                        r::wire::read::spec_digest(&spec).unwrap(),
                        report.data().executions[index]
                            .spec
                            .as_ref()
                            .unwrap()
                            .digest
                            .unwrap()
                    );
                    assert_eq!(spec["deadline_group"], "r00000");
                    assert_eq!(
                        spec["wall_deadline_us"],
                        if index == 0 { "10000000" } else { "3000000" }
                    );
                    assert_eq!(
                        spec["stdin"]["peer"],
                        if index == 0 { "r00001" } else { "r00000" }
                    );
                    let (role, variable, other) = if index == 0 {
                        ("solution", "CPF_SEED_SOLUTION", "CPF_SEED_INTERACTOR")
                    } else {
                        ("interactor", "CPF_SEED_INTERACTOR", "CPF_SEED_SOLUTION")
                    };
                    let seed =
                        &value["tests"][index.saturating_sub(1)]["session"]["seeds"][role]["value"];
                    let env = spec["env"].as_array().unwrap();
                    assert_eq!(
                        env.iter().find(|e| e["name"]["utf8"] == variable).unwrap()["value"]["utf8"],
                        *seed
                    );
                    assert!(!env.iter().any(|e| e["name"]["utf8"] == other));
                }
                let stderr = fs::read_to_string(directory.join("r00000/out/stderr")).unwrap();
                let pids: Vec<_> = stderr
                    .lines()
                    .filter_map(|line| line.strip_prefix("persistent pid="))
                    .map(|s| s.split_whitespace().next().unwrap())
                    .collect();
                assert_eq!(pids.len(), 3);
                assert!(pids.iter().all(|p| *p == pids[0]));
                assert_eq!(
                    serde_json::from_slice::<Json>(
                        &fs::read(directory.join("report.json")).unwrap()
                    )
                    .unwrap(),
                    value
                );
                drop(report);
                released_budget(&budget).await;
            });
        },
    );
}

#[test]
fn case_failure_stops_admission_and_final_solution_failure_stays_on_last_case() {
    isolated(
        "persistent_engine_tests::case_failure_stops_admission_and_final_solution_failure_stays_on_last_case",
        || {
            run_test(move || async move {
                for (solution, scenarios, verdicts, ended_by, admitted) in [
                    (
                        "persistent",
                        ["accepted", "wa", "accepted"],
                        ["passed", "wrong_answer", "not_run"],
                        "t1",
                        3,
                    ),
                    (
                        "persistent-extra",
                        ["accepted"; 3],
                        ["wrong_answer", "not_run", "not_run"],
                        "t0",
                        2,
                    ),
                    (
                        "persistent-crash-between",
                        ["accepted"; 3],
                        ["nonzero_exit", "not_run", "not_run"],
                        "t0",
                        2,
                    ),
                    (
                        "persistent-final-nonzero",
                        ["accepted"; 3],
                        ["passed", "passed", "nonzero_exit"],
                        "t2",
                        4,
                    ),
                ] {
                    let f = Fixture::new();
                    let engine = engine(&f, solution, &scenarios, 2000);
                    let directory = engine.ready.dir.clone();
                    let budget = engine.ready.budget.clone();
                    let report = execute(engine).await;
                    let value = wire(&report);
                    assert_eq!(value["sessions"][0]["ended_by"], ended_by, "{value}");
                    for (test, verdict) in value["tests"].as_array().unwrap().iter().zip(verdicts) {
                        assert_eq!(test["verdict"]["kind"], verdict, "{value}");
                        if verdict == "not_run" {
                            assert_eq!(test["verdict"]["reason"], "session_ended");
                        }
                    }
                    assert_eq!(
                        fs::read_dir(&directory)
                            .unwrap()
                            .filter_map(Result::ok)
                            .filter(|e| e
                                .file_name()
                                .to_str()
                                .is_some_and(|name| name.starts_with('r')
                                    && name.len() == 6
                                    && name[1..].bytes().all(|b| b.is_ascii_digit())))
                            .count(),
                        admitted
                    );
                    if solution == "persistent-extra" {
                        assert_eq!(value["sessions"][0]["unconsumed"], "4");
                        assert_eq!(
                            value["tests"][0]["judges"][0]["message"]["head"]["utf8"],
                            "solution wrote 4 bytes after the case ended"
                        );
                    }
                    drop(report);
                    released_budget(&budget).await;
                }
            });
        },
    );
}

#[test]
fn per_case_deadline_and_cancellation_keep_the_first_case_final() {
    isolated(
        "persistent_engine_tests::per_case_deadline_and_cancellation_keep_the_first_case_final",
        || {
            run_test(move || async move {
                for cancel in [false, true] {
                    let f = Fixture::new();
                    let engine = engine(
                        &f,
                        "persistent",
                        &["accepted", "hold", "accepted"],
                        if cancel { 2000 } else { 500 },
                    );
                    let directory = engine.ready.dir.clone();
                    let budget = engine.ready.budget.clone();
                    let intent = engine.cancellation();
                    let cancellation = cancel.then(|| {
                        tokio::spawn(async move {
                            tokio::time::timeout(Duration::from_secs(10), async {
                                while !directory.join("second-case").exists() {
                                    tokio::time::sleep(Duration::from_millis(5)).await;
                                }
                                intent.request_cancel(CancelSource::Api);
                            })
                            .await
                            .expect("I2 never started");
                        })
                    });
                    let report = execute(engine).await;
                    if let Some(task) = cancellation {
                        task.await.unwrap();
                    }
                    let value = wire(&report);
                    assert_eq!(value["tests"][0]["verdict"]["kind"], "passed");
                    assert_eq!(
                        value["tests"][1]["verdict"]["kind"],
                        if cancel { "cancelled" } else { "wall_deadline" }
                    );
                    assert_eq!(
                        value["tests"][2]["verdict"]["reason"],
                        if cancel {
                            "admission_closed"
                        } else {
                            "session_ended"
                        }
                    );
                    drop(report);
                    released_budget(&budget).await;
                }
            });
        },
    );
}

#[test]
fn preparation_failure_keeps_the_committed_run_and_a_failure_verdict() {
    isolated(
        "persistent_engine_tests::preparation_failure_keeps_the_committed_run_and_a_failure_verdict",
        || {
            run_test(move || async move {
                let f = Fixture::new();
                let engine = engine(&f, "persistent", &["accepted"; 3], 2000);
                let directory = engine.ready.dir.clone();
                let budget = engine.ready.budget.clone();
                fs::write(directory.join("r00000"), "collision").unwrap();
                let report = execute(engine).await;
                let value = wire(&report);
                assert_eq!(value["tests"][0]["verdict"]["kind"], "infrastructure");
                assert_eq!(value["tests"][1]["verdict"]["reason"], "admission_closed");
                assert_eq!(value["executions"][0]["run"], "r00000");
                assert_eq!(
                    fs::read_to_string(directory.join("r00000")).unwrap(),
                    "collision"
                );
                assert!(!directory.join("r00001").exists());
                drop(report);
                released_budget(&budget).await;
            });
        },
    );
}

#[test]
fn validator_rejection_ends_the_session_without_admitting_that_interactor() {
    isolated(
        "persistent_engine_tests::validator_rejection_ends_the_session_without_admitting_that_interactor",
        || {
            run_test(move || async move {
                for failed_position in [0, 1] {
                    let f = Fixture::new();
                    let mut engine =
                        engine_with_validation(&f, "persistent", &["accepted"; 3], 2000, true);
                    let mut position = 0;
                    for execution in &mut engine.plan {
                        if matches!(execution.role, crate::jobs::engine::Role::Validator { .. }) {
                            if position == failed_position {
                                let Recipe::Resolved(stage) = &mut execution.recipe else {
                                    panic!("validator recipe")
                                };
                                let crate::exec::ResolvedCommand::Argv { args, .. } =
                                    &mut stage.command
                                else {
                                    panic!("validator argv")
                                };
                                args[2] = "invalid".into();
                            }
                            position += 1;
                        }
                    }
                    let budget = engine.ready.budget.clone();
                    let directory = engine.ready.dir.clone();
                    let report = execute(engine).await;
                    let value = wire(&report);
                    assert_eq!(value["result"]["verdict"], "checker_failed");
                    assert_eq!(
                        value["sessions"][0]["ended_by"],
                        format!("t{failed_position}")
                    );
                    if failed_position == 1 {
                        assert_eq!(value["tests"][0]["verdict"]["kind"], "passed");
                    }
                    assert_eq!(
                        value["tests"][failed_position]["verdict"]["kind"],
                        "checker_failed"
                    );
                    assert_eq!(
                        value["tests"][failed_position]["validation"]["outcome"],
                        "invalid"
                    );
                    assert!(value["tests"][failed_position]["session"].is_null());
                    let interactor_index = failed_position * 2 + 2;
                    assert_eq!(
                        value["executions"][interactor_index]["coverage"]["reason"],
                        "input_not_validated"
                    );
                    assert!(!directory.join(format!("r{interactor_index:05}")).exists());
                    assert_eq!(value["tests"][2]["verdict"]["reason"], "session_ended");
                    drop(report);
                    released_budget(&budget).await;
                }
            });
        },
    );
}

#[test]
fn interrupted_validators_settle_their_admitted_records_without_admitting_the_interactor() {
    isolated(
        "persistent_engine_tests::interrupted_validators_settle_their_admitted_records_without_admitting_the_interactor",
        || {
            run_test(move || async move {
                for (position, crash) in [(0, false), (1, false), (1, true)] {
                    let f = Fixture::new();
                    let mut engine = engine_with_validation(
                        &f,
                        if crash {
                            "persistent-crash-validator"
                        } else {
                            "persistent"
                        },
                        &["accepted"; 3],
                        5000,
                        true,
                    );
                    let directory = engine.ready.dir.clone();
                    let budget = engine.ready.budget.clone();
                    let validator_index = position * 2 + 1;
                    let marker = directory.join(format!("r{validator_index:05}/cwd/argv.txt"));
                    for execution in &mut engine.plan {
                        let Recipe::Resolved(stage) = &mut execution.recipe else {
                            continue;
                        };
                        let crate::exec::ResolvedCommand::Argv { args, .. } = &mut stage.command
                        else {
                            panic!("fixture argv")
                        };
                        if execution.index as usize == validator_index {
                            args[2] = "hold".into();
                        }
                    }
                    let cancel = engine.cancellation();
                    let reported = CancelToken::new();
                    let mut executor = SupervisorExecutor::start().unwrap();
                    executor.root_reported = Some((validator_index as u32, reported.clone()));
                    let mut persistence =
                        JobPersistence::for_execution(&engine.ready, None).unwrap();
                    let cancellation = (!crash).then(|| {
                        tokio::spawn(async move {
                            // Exec/argv publication precedes the creation reply. Wait
                            // for the reply so this tests a started validator, rather
                            // than cancellation transferring committed creation.
                            tokio::time::timeout(Duration::from_secs(30), async {
                                while !marker.is_file() {
                                    tokio::time::sleep(Duration::from_millis(1)).await;
                                }
                                reported.cancelled().await;
                            })
                            .await
                            .unwrap_or_else(|error| {
                                panic!(
                                    "validator {validator_index} readiness timed out: {error:?}; root_reported={}, marker={marker:?}, marker_exists={}, counters={:?}\n{}",
                                    reported.is_cancelled(),
                                    marker.is_file(),
                                    supervisor::debug_counters(),
                                    supervisor::thread_report(),
                                )
                            });
                            cancel.request_cancel(CancelSource::Api);
                        })
                    });
                    let report = engine
                        .run(&mut executor, &mut persistence, &mut NoHooks)
                        .await;
                    drop(persistence);
                    drop(executor);
                    if let Some(task) = cancellation {
                        task.await.unwrap();
                    }
                    let value = wire(&report);
                    assert_eq!(
                        value["result"]["verdict"],
                        if crash { "nonzero_exit" } else { "cancelled" }
                    );
                    let validator = &value["executions"][validator_index];
                    assert_eq!(validator["run"], format!("r{validator_index:05}"));
                    assert_eq!(validator["coverage"]["kind"], "started");
                    // Report §4.5: ordinary finalized executions carry their
                    // class in the summary; the fallback class stays null.
                    assert_eq!(validator["summary"]["class"]["kind"], "cancelled");
                    assert!(validator["class"].is_null());
                    assert!(validator["invariant"].is_null());
                    for name in ["spec", "record"] {
                        assert!(validator[name]["error"].is_null(), "{value}");
                        assert!(
                            directory
                                .join(validator[name]["path"].as_str().unwrap())
                                .is_file()
                        );
                    }
                    assert!(
                        !directory
                            .join(format!("r{:05}", validator_index + 1))
                            .exists()
                    );
                    let active = position.saturating_sub(1);
                    assert_eq!(
                        value["tests"][active]["verdict"]["kind"],
                        if crash { "nonzero_exit" } else { "cancelled" }
                    );
                    for test in &value["tests"].as_array().unwrap()[active + 1..] {
                        assert_eq!(
                            test["verdict"]["reason"],
                            if crash {
                                "session_ended"
                            } else {
                                "admission_closed"
                            }
                        );
                    }
                    drop(report);
                    released_budget(&budget).await;
                }
            });
        },
    );
}

#[test]
fn cancellation_at_validator_admission_does_not_allocate_a_run() {
    isolated(
        "persistent_engine_tests::cancellation_at_validator_admission_does_not_allocate_a_run",
        || {
            run_test(move || async move {
                let f = Fixture::new();
                let engine = engine_with_validation(&f, "persistent", &["accepted"; 3], 2000, true);
                let directory = engine.ready.dir.clone();
                let budget = engine.ready.budget.clone();
                let cancel = engine.cancellation();
                let engine = engine.observe(move |point| {
                    if point == Point::BeforeAdmission(3) {
                        cancel.request_cancel(CancelSource::Api);
                    }
                });
                let report = execute(engine).await;
                let value = wire(&report);
                assert_eq!(value["tests"][0]["verdict"]["kind"], "cancelled");
                assert_eq!(value["tests"][1]["verdict"]["reason"], "admission_closed");
                assert!(value["executions"][3]["run"].is_null());
                assert!(!directory.join("r00003").exists());
                drop(report);
                released_budget(&budget).await;
            });
        },
    );
}

#[test]
fn quota_refusal_at_the_next_interactor_keeps_the_run_and_closes_admission() {
    isolated(
        "persistent_engine_tests::quota_refusal_at_the_next_interactor_keeps_the_run_and_closes_admission",
        || {
            run_test(move || async move {
                let f = Fixture::new();
                let engine = engine(&f, "persistent", &["accepted"; 3], 2000);
                let budget = engine.ready.budget.clone();
                let held = Arc::new(std::sync::Mutex::new(None));
                let held_at_admission = held.clone();
                let constrained = budget.clone();
                let engine = engine.observe(move |point| {
                    if point == Point::BeforeAdmission(2) {
                        let usage = constrained.usage();
                        *held_at_admission.lock().unwrap() = Some(
                            constrained
                                .reserve(constrained.limit() - usage.reserved - usage.retained)
                                .unwrap(),
                        );
                    }
                });
                let report = execute(engine).await;
                let value = wire(&report);
                assert_eq!(value["tests"][0]["verdict"]["kind"], "infrastructure");
                assert_eq!(value["tests"][1]["verdict"]["reason"], "admission_closed");
                assert_eq!(value["tests"][2]["verdict"]["reason"], "admission_closed");
                assert_eq!(value["executions"][2]["run"], "r00002");
                assert_eq!(value["executions"][2]["coverage"]["kind"], "not_started");
                assert!(value["executions"][3]["run"].is_null());
                drop(report);
                held.lock().unwrap().take();
                released_budget(&budget).await;
            });
        },
    );
}

struct ValidatorCreditWait {
    inner: JobPersistence,
    cancel: crate::supervisor::CancelToken,
    entered: crate::supervisor::CancelToken,
    finalized: bool,
}
impl Persistence for ValidatorCreditWait {
    fn configure(&mut self, planned: u32, cancel: crate::supervisor::CancelToken) {
        self.cancel = cancel.clone();
        self.inner.configure(planned, cancel);
    }
    fn enqueue(&mut self, artifact: PendingArtifacts) -> JobFuture<'_, ()> {
        Box::pin(async move {
            if artifact.execution == 1 {
                if artifact.finalized {
                    self.finalized = true;
                } else {
                    self.entered.cancel();
                    self.cancel.cancelled().await;
                }
            }
            self.inner.enqueue(artifact).await;
        })
    }
    fn settle<'a>(
        &'a mut self,
        executions: &'a mut [ExecutionReport],
    ) -> JobFuture<'a, Vec<Warning>> {
        self.inner.settle(executions)
    }
    fn publish_report(
        &mut self,
        report: Arc<ReportData>,
        reservation: Option<Reservation>,
    ) -> JobFuture<'_, ReportPersistence> {
        self.inner.publish_report(report, reservation)
    }
}

#[test]
fn cancelled_validator_metadata_credit_wait_still_finalizes_its_record() {
    isolated(
        "persistent_engine_tests::cancelled_validator_metadata_credit_wait_still_finalizes_its_record",
        || {
            run_test(move || async move {
                let f = Fixture::new();
                let engine = engine_with_validation(&f, "persistent", &["accepted"; 3], 2000, true);
                let budget = engine.ready.budget.clone();
                let cancel = engine.cancellation();
                let entered = crate::supervisor::CancelToken::new();
                let mut persistence = ValidatorCreditWait {
                    inner: JobPersistence::for_execution(&engine.ready, None).unwrap(),
                    cancel: crate::supervisor::CancelToken::new(),
                    entered: entered.clone(),
                    finalized: false,
                };
                let mut executor = SupervisorExecutor::start().unwrap();
                let cancellation = tokio::spawn(async move {
                    entered.cancelled().await;
                    cancel.request_cancel(CancelSource::Api);
                });
                let report = engine
                    .run(&mut executor, &mut persistence, &mut NoHooks)
                    .await;
                cancellation.await.unwrap();
                let value = wire(&report);
                assert!(persistence.finalized);
                assert_eq!(value["executions"][1]["run"], "r00001");
                assert_eq!(value["executions"][1]["coverage"]["kind"], "not_started");
                assert_eq!(
                    value["executions"][1]["coverage"]["reason"]["kind"],
                    "cancelled_before_start"
                );
                assert_eq!(value["tests"][0]["verdict"]["kind"], "cancelled");
                assert_eq!(value["tests"][1]["verdict"]["reason"], "admission_closed");
                drop(report);
                drop(persistence);
                released_budget(&budget).await;
            });
        },
    );
}
