//! Real solution roots on both supported Unix backends, with a wall-clock
//! watchdog independent of Tokio time.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use cpforge::storage::{
    WorkspaceLock,
    admission::{RegisteredJob, register_job},
    prune::PrunePolicy,
};
use cpforge::supervisor::{
    self as s,
    session::{self as c, playback::*},
};
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

static LOCK: Mutex<()> = Mutex::new(());

fn run_test<F: Future<Output = ()>>(body: impl FnOnce() -> F + Send + 'static) {
    let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (send, receive) = std::sync::mpsc::channel();
    let worker = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                s::init_process().unwrap();
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(async {
                        body().await;
                        until(|| {
                            let counters = s::debug_counters();
                            counters.slots_in_use == 0
                                && counters.service_pending == 0
                                && counters.credits_in_use == 1
                        })
                        .await;
                    });
            }));
            let _ = send.send(result);
        })
        .unwrap();
    match receive.recv_timeout(Duration::from_secs(90)) {
        Ok(Ok(())) => worker.join().unwrap(),
        Ok(Err(panic)) => std::panic::resume_unwind(panic),
        Err(_) => std::process::abort(),
    }
}

async fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "playback resources did not settle"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

struct Fixture {
    root: PathBuf,
    job: Option<RegisteredJob>,
    creator: Arc<s::Creator>,
}
impl Fixture {
    fn new(limit: u64) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "session-playback-{}",
                cpforge::build::BuildId::generate().unwrap()
            ));
        fs::create_dir_all(root.join(".cpforge")).unwrap();
        let root = cpforge::storage::paths::plain(&fs::canonicalize(root).unwrap());
        fs::write(
            root.join(".cpforge").join("job-seq"),
            "schema = 1\nepoch = '0123456789abcdef0123456789abcdef'\nnext = '0'\n",
        )
        .unwrap();
        let lock = WorkspaceLock::new(&root).unwrap();
        let job = register_job(
            lock.acquire("playback fixture").unwrap(),
            PrunePolicy::default(),
            limit,
            SystemTime::now(),
        )
        .unwrap();
        fs::create_dir_all(job.dir.join("cwd")).unwrap();
        Self {
            root,
            job: Some(job),
            creator: Arc::new(s::Creator::start().unwrap()),
        }
    }
    fn job(&self) -> &RegisteredJob {
        self.job.as_ref().unwrap()
    }
    fn program(&self, steps: &[&str]) -> s::ProgramSpec {
        s::ProgramSpec {
            program: cpf_fixture::harness::fixture_path(),
            args: steps.iter().map(Into::into).collect(),
            cwd: self.job().dir.join("cwd"),
            env: Vec::new(),
            stdin: s::StdinSpec::Null,
            stdout: capture(),
            stderr: capture(),
            limits: Vec::new(),
            measure: Vec::new(),
        }
    }
    async fn source(&self, input_bytes: usize) -> Arc<VerifiedTranscript> {
        self.source_with_idle(input_bytes, Duration::from_secs(1))
            .await
    }
    async fn source_with_idle(
        &self,
        input_bytes: usize,
        idle: Duration,
    ) -> Arc<VerifiedTranscript> {
        let input = format!("write:stdout:{input_bytes}:b");
        let read = format!("read-exactly:{input_bytes}");
        // After the exact read, echo waits for EOF without printing the
        // decimal byte count that drain-stdin would add to the source.
        let mut spec = Box::new(c::SessionSpec::new(
            self.program(&["write:stdout:6:a", &read, "echo", "exit:0"]),
            self.program(&["read-exactly:6", &input, "exit:0"]),
            Duration::from_secs(10),
        ));
        spec.creator = Some(self.creator.clone());
        spec.transcript = Some(self.root.join("source"));
        spec.idle = Some(idle);
        let outcome = Box::new(c::run_session(*spec).await);
        assert!(
            matches!(outcome.transcript.status, c::TranscriptStatus::Complete),
            "{outcome:?}"
        );
        let status = |record: &c::RunRecord| match record {
            c::RunRecord::Started(root) => Some(root.status),
            record => panic!("source did not run: {record:?}"),
        };
        let evidence = Evidence {
            termination: [status(&outcome.solution), status(&outcome.interactor)],
            read: [Some(6), Some(input_bytes as u64)],
            forwarded: [Some(6), Some(input_bytes as u64)],
        };
        Arc::new(VerifiedTranscript::open(&self.root.join("source"), &evidence).unwrap())
    }
    fn spec(
        &self,
        source: Arc<VerifiedTranscript>,
        name: &str,
        steps: &[&str],
        eager: bool,
    ) -> Box<PlaybackSpec> {
        Box::new(PlaybackSpec {
            creator: self.creator.clone(),
            program: self.program(steps),
            resources: c::SessionResources::new(self.job().owner.clone(), Arc::default()),
            owner: self.job().owner.clone(),
            budget: self.job().budget.clone(),
            source,
            eager,
            transcript: self.job().dir.join(name).join("transcript"),
            wall_deadline: Duration::from_secs(5),
            cancel: s::CancelToken::new(),
            events: None,
            spawn_options: s::SpawnOptions::default(),
            transcript_test: c::TranscriptTestOptions::default(),
        })
    }
    async fn released(&self) {
        until(|| self.job().budget.usage().reserved == 0).await;
    }
    async fn release_job(&mut self) {
        let budget = self.job().budget.clone();
        self.job.take();
        until(|| budget.usage().reserved == 0 && budget.usage().retained == 0).await;
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.job.take();
        let _ = fs::remove_dir_all(&self.root);
    }
}
fn capture() -> s::OutputSpec {
    s::OutputSpec::Capture(s::StreamPolicy {
        sink: s::Sink::Memory,
        budget: 1024 * 1024,
        on_exceed: s::Exceed::Discard,
        events: false,
    })
}
fn diagnostic(outcome: &PlaybackOutcome) -> Diagnostic {
    outcome
        .diagnostic
        .unwrap_or_else(|| panic!("no reliable comparison: {outcome:?}"))
}
fn root(outcome: &PlaybackOutcome) -> &s::RootOutcome {
    match &outcome.execution {
        c::RunRecord::Started(root) => root,
        record => panic!("solution did not run: {record:?}"),
    }
}

#[test]
fn paced_and_eager_feed_under_backpressure_and_close_after_final_prefixes() {
    run_test(move || async move {
        let mut fixture = Fixture::new(256 << 20);
        let source = fixture.source(128 * 1024).await;
        let frozen = source.freeze(fixture.job()).unwrap();
        let expected_digest = source.digest();
        fs::remove_dir_all(fixture.root.join("source")).unwrap();
        let frozen_source =
            Arc::new(VerifiedTranscript::open(&frozen, &Evidence::default()).unwrap());
        assert_eq!(frozen_source.digest(), expected_digest);
        for eager in [false, true] {
            let name = if eager { "eager" } else { "paced" };
            let spec = fixture.spec(
                frozen_source.clone(),
                name,
                &[
                    "write:stdout:6:a",
                    "sleep:50",
                    "read-exactly:131072",
                    "echo",
                    "exit:0",
                ],
                eager,
            );
            let path = spec.transcript.clone();
            let outcome = run_playback(spec).await;
            assert!(diagnostic(&outcome).successful(), "{outcome:?}");
            assert_eq!(diagnostic(&outcome).i_bytes, 128 * 1024);
            assert!(
                matches!(outcome.transcript.status, c::TranscriptStatus::Complete),
                "{outcome:?}"
            );
            let meta: serde_json::Value =
                serde_json::from_slice(&fs::read(path.join("meta.json")).unwrap()).unwrap();
            assert_eq!(meta["mode"], "playback");
            assert_eq!(meta["complete"], true);
            let events = fs::read_to_string(path.join("events.jsonl")).unwrap();
            let exits: Vec<serde_json::Value> = events
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .filter(|event: &serde_json::Value| event["kind"] == "root_exit")
                .collect();
            assert_eq!(exits.len(), 1);
            assert_eq!(exits[0]["side"], "solution");
            assert_eq!(
                VerifiedTranscript::open(&path, &Evidence::default())
                    .unwrap_err()
                    .exit_code(),
                7
            );
            fixture.released().await;
        }
        fixture.release_job().await;
    });
}

#[test]
fn matching_bytes_keep_a_separate_raw_termination_comparison() {
    run_test(move || async move {
        let mut fixture = Fixture::new(128 << 20);
        let source = fixture.source(4).await;
        for (name, exit, matches) in [("same", "exit:0", true), ("different", "exit:7", false)] {
            let outcome = run_playback(fixture.spec(
                source.clone(),
                name,
                &["write:stdout:6:a", "read-exactly:4", "echo", exit],
                false,
            ))
            .await;
            let result = diagnostic(&outcome);
            assert_eq!(result.outcome, Outcome::Matched);
            assert_eq!(result.termination_matches, Some(matches));
            assert_eq!(result.successful(), matches);
            fixture.released().await;
        }
        fixture.release_job().await;
    });
}

#[test]
fn mismatch_short_excess_and_idle_outcomes_are_stable_after_final_drain() {
    run_test(move || async move {
        let mut fixture = Fixture::new(128 << 20);
        let source = fixture.source(4).await;
        for (name, steps, expected, offset, byte) in [
            (
                "different",
                &[
                    "write:stdout:3:a",
                    "write:stdout:1:X",
                    "sleep:20",
                    "write:stdout:12:z",
                    "echo",
                    "exit:0",
                ][..],
                Outcome::Diverged,
                Some(3),
                Some(b'X'),
            ),
            (
                "short",
                &["write:stdout:3:a", "exit:0"][..],
                Outcome::PrematureEof,
                Some(3),
                None,
            ),
            (
                "excess",
                &["write:stdout:7:a", "echo", "exit:0"][..],
                Outcome::ExtraOutput,
                Some(6),
                Some(b'a'),
            ),
            (
                "idle",
                &["read-exactly:1", "exit:0"][..],
                Outcome::Stalled,
                None,
                None,
            ),
        ] {
            let started = Instant::now();
            let outcome = run_playback(fixture.spec(source.clone(), name, steps, false)).await;
            let result = diagnostic(&outcome);
            assert_eq!(
                (result.outcome, result.offset, result.actual_byte),
                (expected, offset, byte),
                "{outcome:?}"
            );
            if expected == Outcome::Diverged {
                assert_eq!(result.expected_byte, Some(b'a'));
                assert_eq!(result.i_bytes, 0);
                assert_eq!(result.s_bytes, 16);
            }
            assert!(started.elapsed() < Duration::from_secs(4));
            fixture.released().await;
        }
        fixture.release_job().await;
    });
}

#[test]
fn observation_compares_bytes_beyond_output_retention_and_preserves_wall_stop() {
    run_test(move || async move {
        let mut fixture = Fixture::new(128 << 20);
        let source = fixture.source(4).await;
        let mut spec = fixture.spec(
            source.clone(),
            "clipped",
            &["write:stdout:6:a", "read-exactly:4", "echo", "exit:0"],
            false,
        );
        if let s::OutputSpec::Capture(policy) = &mut spec.program.stdout {
            policy.budget = 2;
        }
        let outcome = run_playback(spec).await;
        assert!(diagnostic(&outcome).successful(), "{outcome:?}");
        assert_eq!(root(&outcome).stdout.as_ref().unwrap().observed, 6);
        assert_eq!(root(&outcome).stdout.as_ref().unwrap().stored, 2);
        fixture.released().await;
        let mut spec = fixture.spec(source, "wall", &["hold"], false);
        spec.wall_deadline = Duration::from_millis(50);
        let outcome = run_playback(spec).await;
        assert_eq!(
            root(&outcome).stop_trigger,
            Some(s::StopTrigger::WallDeadline)
        );
        assert_eq!(diagnostic(&outcome).outcome, Outcome::PrematureEof);
        fixture.release_job().await;
    });
}

#[test]
fn output_budget_stop_keeps_matching_observed_bytes_separate_from_termination() {
    run_test(move || async move {
        let mut fixture = Fixture::new(128 << 20);
        let source = fixture.source(4).await;
        let mut spec = fixture.spec(
            source,
            "output-limit",
            &["write:stdout:6:a", "read-exactly:4", "echo", "exit:0"],
            false,
        );
        if let s::OutputSpec::Capture(policy) = &mut spec.program.stdout {
            policy.budget = 2;
            policy.on_exceed = s::Exceed::Kill;
        }
        let outcome = run_playback(spec).await;
        assert_eq!(
            root(&outcome).stop_trigger,
            Some(s::StopTrigger::OutputBudget(s::Stream::Stdout))
        );
        let result = diagnostic(&outcome);
        assert_eq!(result.outcome, Outcome::Matched);
        assert_eq!(result.s_bytes, 6);
        assert_eq!(result.termination_matches, Some(false));
        fixture.release_job().await;
    });
}

#[test]
fn cancellation_and_capture_failure_leave_diagnostic_absent() {
    run_test(move || async move {
        let mut fixture = Fixture::new(128 << 20);
        let source = fixture.source(4).await;
        let spec = fixture.spec(source.clone(), "cancel", &["hold"], false);
        let cancel = spec.cancel.clone();
        let cancellation = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            cancel.cancel();
        });
        let outcome = run_playback(spec).await;
        cancellation.await.unwrap();
        assert!(outcome.diagnostic.is_none());
        assert_eq!(root(&outcome).stop_trigger, Some(s::StopTrigger::Cancelled));
        fixture.released().await;
        let mut spec = fixture.spec(
            source,
            "capture",
            &["write:stdout:6:a", "read-exactly:4", "echo", "exit:0"],
            false,
        );
        spec.program.stdout = s::OutputSpec::Capture(s::StreamPolicy {
            sink: s::Sink::File(fixture.job().dir.join("failed-capture")),
            budget: 1024,
            on_exceed: s::Exceed::Discard,
            events: false,
        });
        spec.spawn_options.stdout_sink.fail_after = Some(0);
        let outcome = run_playback(spec).await;
        assert!(outcome.diagnostic.is_none(), "{outcome:?}");
        assert_eq!(outcome.s_bytes, 6);
        assert_eq!(outcome.i_bytes, 4);
        assert!(
            root(&outcome)
                .stdout
                .as_ref()
                .unwrap()
                .has_infrastructure_loss()
        );
        fixture.release_job().await;
    });
}

#[test]
fn transcript_reservation_refuses_before_solution_admission() {
    run_test(move || async move {
        let mut fixture = Fixture::new(1024 * 1024);
        let source = fixture.source(4).await;
        let spec = fixture.spec(source, "refused", &["write:stdout:6:a", "exit:0"], false);
        let path = spec.transcript.clone();
        let outcome = run_playback(spec).await;
        assert!(matches!(
            outcome.execution,
            c::RunRecord::NotStarted(c::StartFailure {
                kind: c::StartFailureKind::RetentionBudget,
                ..
            })
        ));
        assert!(outcome.diagnostic.is_none());
        assert!(matches!(
            outcome.transcript.status,
            c::TranscriptStatus::Unavailable
        ));
        assert!(matches!(
            outcome.transcript.report("unused/transcript"),
            cpforge::report::SessionTranscript::Unavailable { format: None }
        ));
        assert!(!path.exists());
        assert_eq!(s::debug_counters().slots_in_use, 0);
        fixture.release_job().await;
    });
}

#[test]
fn source_freeze_preserves_budget_refusal_without_creating_destination_files() {
    run_test(move || async move {
        let mut fixture = Fixture::new(1024 * 1024);
        let source = fixture.source(4).await;
        let budget = fixture.job().budget.clone();
        let allowance = budget
            .reserve(budget.limit() - budget.usage().retained)
            .unwrap();
        assert!(matches!(
            source.freeze(fixture.job()),
            Err(cpforge::storage::inputs::InputsError::Budget(_))
        ));
        assert!(!fixture.job().dir.join("inputs").join("transcript").exists());
        drop(allowance);
        fixture.released().await;
        fixture.release_job().await;
    });
}

#[cfg(target_os = "linux")]
#[test]
fn cpu_limit_remains_ordinary_execution_evidence_with_a_reliable_comparison() {
    run_test(move || async move {
        let mut fixture = Fixture::new(128 << 20);
        let source = fixture.source_with_idle(4, Duration::from_secs(20)).await;
        let mut spec = fixture.spec(source, "cpu", &["limits", "soft"], false);
        spec.wall_deadline = Duration::from_secs(30);
        spec.program.limits = vec![s::LocalLimit::CpuTime { seconds: 1 }];
        let outcome = run_playback(spec).await;
        assert!(root(&outcome).cpu_limit.is_some(), "{outcome:?}");
        assert_eq!(root(&outcome).stop_trigger, None);
        assert_eq!(diagnostic(&outcome).outcome, Outcome::PrematureEof);
        assert_eq!(diagnostic(&outcome).termination_matches, Some(false));
        fixture.release_job().await;
    });
}

#[cfg(target_os = "macos")]
#[test]
fn sampled_memory_stop_remains_visible_with_a_reliable_comparison() {
    run_test(move || async move {
        let mut fixture = Fixture::new(128 << 20);
        let source = fixture.source_with_idle(4, Duration::from_secs(20)).await;
        let mut spec = fixture.spec(source, "memory", &["hold"], false);
        spec.wall_deadline = Duration::from_secs(30);
        spec.program.limits = vec![s::LocalLimit::SampledMemory { bytes: 1 }];
        let outcome = run_playback(spec).await;
        assert!(
            matches!(
                root(&outcome).stop_trigger,
                Some(s::StopTrigger::MemorySampleLimit { .. })
            ),
            "{outcome:?}"
        );
        assert_eq!(diagnostic(&outcome).outcome, Outcome::PrematureEof);
        fixture.release_job().await;
    });
}
