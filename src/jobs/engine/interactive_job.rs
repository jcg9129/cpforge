//! Test-job adapter for the connected supervisor and interactive_v7.
use super::*;
use crate::report::{self as r, interactive::InteractiveAuthority};
use crate::supervisor::{self as s, session as c};
use crate::tests_store::FrozenTest;

const TRANSCRIPT_RESERVATION: u64 = 35_684_864;
const STDERR_RESERVATION: u64 = 1024 * 1024;

struct Member {
    plan: PlannedExecution,
    spec: Option<Arc<ExecutionSpec>>,
    metadata: Option<Reservation>,
    resources: Option<c::SessionResources>,
    failure: Option<StartFailure>,
    run: RunId,
    writable: bool,
}

struct Publication<'a, 'ctx> {
    context: &'a Context<'ctx>,
    members: &'a mut [Member],
    persistence: &'a mut dyn Persistence,
    checker_metadata: Arc<std::sync::Mutex<Option<Reservation>>>,
    checker_directory_prepared: Arc<std::sync::atomic::AtomicBool>,
    records: [Option<Arc<ExecutionRecord>>; 3],
    admitted: [bool; 3],
    transcript: Option<Reservation>,
    transcript_directory: std::path::PathBuf,
    transcript_bytes: Option<u64>,
    transcript_warning: bool,
}

impl Publication<'_, '_> {
    async fn admit(&mut self, index: usize) {
        if self.admitted[index] {
            return;
        }
        self.admitted[index] = true;
        if index == 2 {
            self.context.cancel.lock().next_run += 1;
        }
        let member = &mut self.members[index];
        let metadata = member.metadata.as_mut().and_then(|m| m.split(512 * 1024));
        self.persistence
            .enqueue(PendingArtifacts {
                finalized: false,
                run: member.run.clone(),
                execution: member.plan.index,
                writable: member.writable && metadata.is_some(),
                spec: member.spec.clone(),
                record: None,
                metadata,
                owner: self.context.owner.clone(),
            })
            .await;
        self.context.events.offer(EventPayload::RunStarted {
            run: member.run.clone(),
            execution: member.plan.index,
            stage: member.plan.stage,
            role: member.plan.role.clone(),
            digest: member.spec.as_ref().and_then(|s| s.digest),
        });
    }
}

impl connected::SessionObserver for Publication<'_, '_> {
    fn pair_finalized(&mut self) -> JobFuture<'_, ()> {
        Box::pin(async move {
            if let Some(reservation) = self.transcript.take() {
                let (bytes, warning) = settle_transcript(
                    self.context.owner.clone(),
                    reservation,
                    self.transcript_directory.clone(),
                )
                .await;
                self.transcript_bytes = bytes;
                self.transcript_warning = warning;
            }
        })
    }
    fn checker_admitted(&mut self) -> JobFuture<'_, ()> {
        Box::pin(async move {
            self.members[2].writable = self
                .checker_directory_prepared
                .load(std::sync::atomic::Ordering::Acquire);
            self.members[2].metadata = self
                .checker_metadata
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            self.admit(2).await;
        })
    }
    fn finalized(&mut self, role: c::Role, record: &c::RunRecord) -> JobFuture<'_, ()> {
        let index = role as usize;
        if self.records[index].is_some() {
            return Box::pin(async {});
        }
        let member = &mut self.members[index];
        let record = Arc::new(match record {
            c::RunRecord::Transferred => ExecutionRecord::Transferred,
            c::RunRecord::Started(root) => ExecutionRecord::Started(root.clone()),
            c::RunRecord::NotStarted(failure) => {
                let reason =
                    NotStartedReason::try_from(failure.kind).unwrap_or(NotStartedReason::Setup);
                ExecutionRecord::NotStarted(
                    member
                        .failure
                        .take()
                        .filter(|own| own.reason == reason)
                        .unwrap_or(StartFailure {
                            reason,
                            api: None,
                            os_error: Some(failure.code),
                            invalid_limit: None,
                        }),
                )
            }
        });
        Box::pin(async move {
            if self.records[index].is_some() {
                return;
            }
            if index == 2 && !self.admitted[index] {
                self.checker_admitted().await;
            }
            let member = &mut self.members[index];
            self.persistence
                .enqueue(PendingArtifacts {
                    finalized: true,
                    run: member.run.clone(),
                    execution: member.plan.index,
                    writable: member.writable && member.metadata.is_some(),
                    spec: member.spec.clone(),
                    record: Some(record.clone()),
                    metadata: member.metadata.take(),
                    owner: self.context.owner.clone(),
                })
                .await;
            self.records[index] = Some(record);
        })
    }
}

impl Context<'_> {
    // The pair's identities are allocated under one verdict lock. The checker
    // keeps a prospective identity until the coordinator takes its decision.
    #[allow(clippy::too_many_arguments)] // All inputs are existing job capabilities.
    pub(super) async fn connected_test(
        &self,
        solution: PlannedExecution,
        interactor: PlannedExecution,
        checker: Option<PlannedExecution>,
        target: &TargetState<'_>,
        config: &crate::config::CheckConfig,
        executor: &mut dyn Executor,
        persistence: &mut dyn Persistence,
        admission_closed: &mut bool,
        report_refused: bool,
        recorded_seeds: Option<&r::SessionSeeds>,
    ) -> (
        Vec<ExecutionReport>,
        Option<Box<r::Session>>,
        Vec<WireWarning>,
    ) {
        let settings = config.interactive.as_ref().expect("interactive settings");
        let test = solution.test.as_ref().expect("frozen test").clone();
        let solution_run = {
            let mut state = self.cancel.lock();
            if state.intent.is_some() {
                let mut executions = vec![
                    skipped(solution, SkipReason::Cancelled),
                    skipped(interactor, SkipReason::Cancelled),
                ];
                if let Some(checker) = checker {
                    executions.push(skipped(checker, SkipReason::Cancelled));
                }
                return (executions, None, Vec::new());
            }
            let first = state.next_run;
            state.next_run += 2;
            first
        };
        let solution_seed =
            recorded_seeds.map_or_else(|| seed(settings.solution_seed.value), |v| Ok(v.solution));
        let interactor_seed = recorded_seeds.map_or_else(
            || {
                seed(
                    settings
                        .interactor
                        .seed
                        .as_ref()
                        .map_or(r::SeedMode::None, |v| v.value),
                )
            },
            |v| Ok(v.interactor),
        );
        let seed_failed = solution_seed.is_err() || interactor_seed.is_err();
        let seeds = r::SessionSeeds {
            solution: solution_seed.unwrap_or(r::SessionSeed::None),
            interactor: interactor_seed.unwrap_or(r::SessionSeed::None),
        };
        let mut members = Vec::with_capacity(3);
        members.push(
            self.prepare_member(
                solution,
                target,
                solution_run,
                seeds.solution,
                config,
                executor,
            )
            .await,
        );
        members.push(
            self.prepare_member(
                interactor,
                target,
                solution_run + 1,
                seeds.interactor,
                config,
                executor,
            )
            .await,
        );
        if let Some(checker) = checker {
            members.push(
                self.prepare_member(
                    checker,
                    target,
                    solution_run + 2,
                    r::SessionSeed::None,
                    config,
                    executor,
                )
                .await,
            );
        }
        let transcript_reservation = (settings.mode.value == r::InteractiveMode::Relay)
            .then(|| self.budget.reserve(TRANSCRIPT_RESERVATION).ok())
            .flatten();
        let retention_refused = report_refused
            || members[..2]
                .iter()
                .any(|m| m.resources.is_none() || m.metadata.is_none())
            || (settings.mode.value == r::InteractiveMode::Relay
                && transcript_reservation.is_none());
        *admission_closed |= retention_refused;
        let wall = members[0].spec.as_ref().map_or(Duration::ZERO, |s| {
            Duration::from_millis(s.resolved.deadline.milliseconds.value)
        });
        let interactor_wall = wall.saturating_add(Duration::from_millis(
            settings.interactor_allowance_ms.value,
        ));
        if let Some(interactor) = members[1].spec.as_mut().and_then(Arc::get_mut) {
            interactor.resolved.deadline.milliseconds.value =
                interactor_wall.as_millis().min(u64::MAX as u128) as u64;
            interactor.digest = Some(interactor.spec_digest());
        }
        // The allowance changes the serialized effective deadline too.
        if members[1]
            .spec
            .as_ref()
            .is_some_and(|spec| r::wire::encode_spec(&spec.wire_spec()).is_err())
        {
            members[1].spec = None;
            members[1].failure = Some(StartFailure {
                reason: NotStartedReason::SpecTooLarge,
                api: None,
                os_error: None,
                invalid_limit: None,
            });
        }
        let session_wall = interactor_wall
            .max(wall)
            .saturating_add(Duration::from_secs(1));
        let deadlines = r::SessionDeadlines {
            solution_us: micros(wall),
            interactor_us: micros(interactor_wall),
            session_us: micros(session_wall),
            peer_allowance_us: settings.peer_allowance_ms.value.saturating_mul(1000),
            idle_us: (settings.idle_ms.value != 0)
                .then_some(settings.idle_ms.value.saturating_mul(1000)),
        };
        let transcript_dir = self.dir.join(members[1].run.as_str()).join("transcript");
        let mut spec = c::SessionSpec::new(
            program(&members[0], self.dir),
            program(&members[1], self.dir),
            wall,
        );
        spec.creator = executor.session_creator();
        spec.owner = Some(self.owner.clone());
        spec.resources = [members[0].resources.take(), members[1].resources.take()];
        spec.interactor_allowance = Duration::from_millis(settings.interactor_allowance_ms.value);
        spec.peer_allowance = Duration::from_millis(settings.peer_allowance_ms.value);
        spec.mode = match settings.mode.value {
            r::InteractiveMode::Relay => c::SessionMode::Relay,
            r::InteractiveMode::Direct => c::SessionMode::Direct,
        };
        spec.transcript = (spec.mode == c::SessionMode::Relay).then_some(transcript_dir.clone());
        spec.idle =
            (settings.idle_ms.value != 0).then(|| Duration::from_millis(settings.idle_ms.value));
        spec.cancel = self.cancel.token();
        #[cfg(feature = "storage-test-hooks")]
        {
            if session_fault("interactor_cleanup_unverified") {
                spec.cleanup_override[1] = Some(s::Cleanup::Unverified {
                    reason: s::UnverifiedReason::ObserverFailed,
                });
            }
            if session_fault("solution_cleanup_incomplete") {
                spec.cleanup_override[0] = Some(s::Cleanup::Incomplete { survivors: 1 });
            }
        }
        let checker_metadata = Arc::new(std::sync::Mutex::new(None));
        let checker_directory_prepared = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let checker_refused = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let checker_spec = members.get_mut(2).map(|member| {
            Box::new(SessionChecker {
                program: program(member, self.dir),
                profile: config.checker.as_ref().expect("checker").profile.value,
                wall_deadline: member.spec.as_ref().map_or(Duration::ZERO, |s| {
                    Duration::from_millis(s.resolved.deadline.milliseconds.value)
                }),
                spawn_options: s::SpawnOptions::default(),
                resources: member.resources.take(),
                create_directory: true,
                directory_prepared: Some(checker_directory_prepared.clone()),
                retention: Some(Box::new(CheckerRetention {
                    budget: self.budget.clone(),
                    owner: self.owner.clone(),
                    streams: member.spec.as_ref().map_or(0, |s| {
                        s.resolved
                            .stdout
                            .bytes
                            .value
                            .saturating_add(s.resolved.stderr.bytes.value)
                    }),
                    metadata: checker_metadata.clone(),
                    refused: checker_refused.clone(),
                })),
                prepared_failure: member.failure.as_ref().map(|failure| c::StartFailure {
                    kind: match failure.reason {
                        NotStartedReason::CancelledBeforeStart => {
                            c::StartFailureKind::CancelledBeforeStart
                        }
                        NotStartedReason::Worker => c::StartFailureKind::Worker,
                        NotStartedReason::SpecTooLarge => c::StartFailureKind::SpecTooLarge,
                        _ => c::StartFailureKind::Setup,
                    },
                    code: failure.os_error.unwrap_or(0),
                    text: c::BoundedText::new("checker preparation failed"),
                }),
            })
        });
        let assets = [1, 2].map(|index| {
            members.get(index).map_or_else(Vec::new, |member| {
                let planned =
                    crate::jobs::plan::RunLayout::new(self.dir, member.plan.index as usize).cwd;
                self.staged
                    .get(&member.plan.index)
                    .into_iter()
                    .flatten()
                    .map(|file| {
                        let mut file = file.clone();
                        file.destination = file
                            .destination
                            .strip_prefix(&planned)
                            .expect("asset cwd")
                            .components()
                            .fold(self.dir.join(member.run.as_str()).join("cwd"), |p, c| {
                                p.join(c)
                            });
                        file
                    })
                    .collect()
            })
        });
        let judging = Box::new(SessionJudging {
            checking: settings.checking.value,
            scoring: config.report_config().scoring,
            input: test.input.path.clone(),
            answer: match &test.answer {
                FrozenAnswer::Present { path, .. } => Some(path.clone()),
                FrozenAnswer::Absent => None,
            },
            checker: checker_spec,
            owner: self.owner.clone(),
            budget: self.budget.clone(),
            cwd_bytes: self.cwd_bytes.unwrap_or(u64::MAX),
            early_reader_close: settings.early_reader_close.value,
            assets,
            arguments_prepared: true,
            #[cfg(any(test, feature = "storage-test-hooks"))]
            checker_cleanup: session_fault("checker_cleanup_unverified").then_some(
                s::Cleanup::Unverified {
                    reason: s::UnverifiedReason::ObserverFailed,
                },
            ),
            #[cfg(any(test, feature = "storage-test-hooks"))]
            before_checker: session_fault("cancel_before_checker").then(|| self.cancel.token()),
            #[cfg(test)]
            directory_cancel: None,
            #[cfg(test)]
            staging_cancel: None,
        });
        let mut publication = Publication {
            context: self,
            members: &mut members,
            persistence,
            checker_metadata,
            checker_directory_prepared,
            records: std::array::from_fn(|_| None),
            admitted: [false; 3],
            transcript: transcript_reservation,
            transcript_directory: transcript_dir.clone(),
            transcript_bytes: None,
            transcript_warning: false,
        };
        publication.admit(0).await;
        publication.admit(1).await;
        // A preparation failure closes the pair without starting either root.
        // Preserve each member's admitted coverage and cancellation reason;
        // genuine setup failures decide the test through infrastructure.
        let mut judged = if seed_failed
            || retention_refused
            || publication.members[..2]
                .iter()
                .any(|m| m.failure.is_some() || m.spec.is_none())
        {
            let cancelled = self.cancel.token().is_cancelled()
                || publication.members[..2].iter().any(|m| {
                    m.failure
                        .as_ref()
                        .is_some_and(|f| f.reason == NotStartedReason::CancelledBeforeStart)
                });
            let reason = if cancelled {
                s::NotStarted::CancelledBeforeStart
            } else {
                s::NotStarted::Setup(std::io::Error::other("session preparation failed"))
            };
            let mut failure = c::StartFailure::from_reason(&reason);
            if retention_refused && !cancelled {
                failure.kind = c::StartFailureKind::RetentionBudget;
            } else if !cancelled
                && publication.members[..2].iter().any(|m| {
                    m.failure
                        .as_ref()
                        .is_some_and(|f| f.reason == NotStartedReason::SpecTooLarge)
                })
            {
                failure.kind = c::StartFailureKind::SpecTooLarge;
            }
            let execution = s::session::failed_start(&spec, failure);
            drop(spec);
            let mut judged = Box::new(JudgedSession {
                execution,
                checker: None,
                interactor_evidence: None,
                checker_evidence: None,
                tout: None,
                notes: Vec::new(),
                cwd_overflow: Vec::new(),
                scratch_kept: Vec::new(),
            });
            if settings.checking.value != r::InteractiveChecking::Interactor {
                judged
                    .execution
                    .record
                    .wakeup(vec![c::Fact::CheckerSkipped {
                        reason: if cancelled {
                            c::CheckerSkipReason::Cancelled
                        } else {
                            c::CheckerSkipReason::NotEligible
                        },
                    }]);
            }
            judged
        } else {
            connected::run_observed_session(spec, judging, Some(&mut publication))
                .await
                .expect("validated connected configuration")
        };
        #[cfg(feature = "storage-test-hooks")]
        if session_fault("cancel_before_checker") {
            self.cancel.request_cancel(CancelSource::Api);
        }
        *admission_closed |= checker_refused.load(std::sync::atomic::Ordering::Acquire);
        use connected::SessionObserver;
        publication
            .finalized(c::Role::S, &judged.execution.solution)
            .await;
        publication
            .finalized(c::Role::I, &judged.execution.interactor)
            .await;
        if let Some(record) = &judged.checker {
            publication.finalized(c::Role::Checker, record).await;
        }
        publication.pair_finalized().await;
        let transcript_bytes = publication.transcript_bytes;
        let transcript_warning = publication.transcript_warning;
        let records = std::mem::take(&mut publication.records);
        drop(publication);
        let mut records = records.into_iter();
        let facts = judged.execution.record.events();
        let mut executions = Vec::with_capacity(members.len());
        for (index, member) in members.into_iter().enumerate() {
            let record = records.next().flatten();
            if index == 2 && record.is_none() {
                let reason = facts
                    .iter()
                    .find_map(|e| match &e.fact {
                        c::Fact::CheckerSkipped { reason } => Some(*reason),
                        _ => None,
                    })
                    .unwrap_or(c::CheckerSkipReason::Cancelled);
                executions.push(skipped(
                    member.plan,
                    match reason {
                        c::CheckerSkipReason::Cancelled => SkipReason::Cancelled,
                        c::CheckerSkipReason::NotEligible => SkipReason::NotEligible,
                    },
                ));
                continue;
            }
            let record = record.expect("pair member record");
            let role = [c::Role::S, c::Role::I, c::Role::Checker][index];
            let evidence = match role {
                c::Role::I => judged.interactor_evidence.take(),
                c::Role::Checker => judged.checker_evidence.take(),
                c::Role::S => None,
            };
            executions.push(
                self.finish_member(member, record, evidence, &judged, role)
                    .await,
            );
        }
        let solution = &executions[0];
        let interactor = &executions[1];
        let authority = InteractiveAuthority {
            checking: settings.checking.value,
            checker_profile: config
                .checker
                .as_ref()
                .map_or(r::JudgeProfile::Testlib, |c| c.profile.value),
            early_reader_close: settings.early_reader_close.value,
        };
        let outcome = r::interactive_outcome(&r::InteractiveInput {
            test: test.id.as_str(),
            solution: &solution.result,
            interactor: &interactor.result,
            checker: executions.get(2).map(|e| &e.result),
            record: facts,
            authority,
            scoring: config.report_config().scoring,
        });
        let reduction = outcome.reduction;
        let mut session = Box::new(r::Session {
            policy: r::SessionPolicy::InteractiveV7,
            checking: settings.checking.value,
            mode: settings.mode.value,
            verdict: reduction
                .as_ref()
                .map_or(r::SessionVerdict::Cancelled, |r| r.verdict.clone()),
            decided_by: outcome.transferred.unwrap_or_else(|| {
                reduction.as_ref().map_or(
                    r::SessionDecision::Invariant {
                        rule: "record_closed".into(),
                    },
                    |r| r.decided_by.clone(),
                )
            }),
            facts: facts.to_vec(),
            deadlines,
            directions: [
                (
                    &judged.execution.solution_to_interactor,
                    r::SessionDirectionName::SToI,
                ),
                (
                    &judged.execution.interactor_to_solution,
                    r::SessionDirectionName::IToS,
                ),
            ]
            .into_iter()
            .map(|(stats, name)| direction(stats, name, &judged.execution))
            .collect(),
            transcript: transcript(
                &judged.execution,
                &format!(
                    "{}/transcript",
                    interactor.run.as_ref().expect("admitted I").as_str()
                ),
                settings.mode.value,
            ),
            seeds,
            early_reader_close: settings.early_reader_close.value,
            sigpipe_normalised: reduction.as_ref().is_some_and(|r| r.sigpipe_normalised),
            timing: r::SessionTiming {
                elapsed_us: micros(judged.execution.elapsed),
                solution_cpu_us: cpu(solution),
                interactor_cpu_us: cpu(interactor),
            },
            idle: judged.execution.idle.as_ref().map(|idle| r::SessionIdle {
                limit_us: micros(idle.limit),
                elapsed_us: micros(idle.elapsed),
                read: idle.directions.iter().map(|d| d.bytes_read).collect(),
                forwarded: idle.directions.iter().map(|d| d.bytes_forwarded).collect(),
                queued: idle.directions.iter().map(|d| d.bytes_queued).collect(),
            }),
        });
        // Both transcript workers have joined. The credited post-run worker
        // owns the reservation and lease until measurement/removal really ends.
        let passed = outcome.verdict == r::TestVerdict::Passed;
        let cleanup = finish_evidence(
            self.owner.clone(),
            self.budget.clone(),
            transcript_bytes,
            transcript_dir,
            passed.then_some(judged.tout).flatten(),
            passed,
        )
        .await;
        let mut warnings = Vec::new();
        if cleanup.transcript_removed {
            session.transcript = r::SessionTranscript::Removed;
        }
        if cleanup.transcript_kept || transcript_warning {
            warnings.push(WireWarning {
                kind: WarningKind::JudgeScratch {
                    run: interactor.run.as_ref().expect("I").as_str().into(),
                    detail: r::JudgeScratchDetail::TranscriptKept,
                },
                message: "session transcript could not be removed or measured".into(),
            });
        }
        if cleanup.tout_kept {
            warnings.push(WireWarning {
                kind: WarningKind::JudgeScratch {
                    run: interactor.run.as_ref().expect("I").as_str().into(),
                    detail: r::JudgeScratchDetail::StagedCopyKept,
                },
                message: "extracted tout could not be removed".into(),
            });
        }
        (executions, Some(session), warnings)
    }

    #[allow(clippy::too_many_arguments)] // One prepared member of a connected test.
    async fn prepare_member(
        &self,
        plan: PlannedExecution,
        target: &TargetState<'_>,
        number: u32,
        seed: r::SessionSeed,
        config: &crate::config::CheckConfig,
        executor: &mut dyn Executor,
    ) -> Member {
        let run = RunId(format!("r{number:05}"));
        let directory = self.dir.join(run.as_str());
        let recipe = if matches!(plan.recipe, Recipe::TargetRun) {
            target
                .validated
                .as_ref()
                .map(|b| PreparationRecipe::Target(Box::new(b.stage_recipe())))
                .or_else(|| {
                    target
                        .free
                        .as_ref()
                        .map(|b| PreparationRecipe::Target(Box::new(b.stage_recipe())))
                })
        } else {
            Some(PreparationRecipe::Stage(plan.recipe.clone()))
        };
        let checker = matches!(plan.role, Role::Checker { .. });
        let prepared = if checker {
            // Resolve the already preflighted recipe without touching paths.
            let cwd = directory.join("cwd");
            let token = self.cancel.token();
            let owner = self.owner.clone();
            match executor.session_creator() {
                Some(creator) => creator
                    .prepare(&token, move || {
                        let _owner = owner;
                        let stage = match recipe {
                            Some(PreparationRecipe::Stage(Recipe::Resolved(stage))) => Some(*stage),
                            Some(PreparationRecipe::Stage(Recipe::Deferred(stage))) => {
                                stage.complete(&crate::exec::NativeProbe).ok()
                            }
                            _ => None,
                        }
                        .map(|mut stage| {
                            stage.cwd = cwd;
                            stage
                        });
                        PreparedRun {
                            stage,
                            failure: None,
                            writable: true,
                            interrupted: false,
                            scratch: None,
                        }
                    })
                    .await
                    .unwrap_or_else(|reason| PreparedRun::failed(executor::start_failure(reason))),
                None => PreparedRun::failed(executor::start_failure(s::NotStarted::Worker)),
            }
        } else {
            executor
                .prepare_run(
                    RunPreparation {
                        directory: directory.clone(),
                        recipe,
                        staged: Vec::new(),
                        budget: self.budget.clone(),
                        owner: self.owner.clone(),
                        #[cfg(feature = "storage-test-hooks")]
                        observation: self.observer.cloned(),
                        #[cfg(feature = "storage-test-hooks")]
                        execution: plan.index,
                    },
                    self.cancel.token(),
                )
                .await
        };
        let mut spec = prepared.stage.and_then(|mut resolved| {
            if !checker {
                resolved.stdout.bytes.value = 64 * 1024 * 1024;
                resolved.stdout.policy = crate::config::CapPolicy::Kill;
                resolved.stderr.bytes.value = STDERR_RESERVATION;
                resolved.stderr.policy = crate::config::CapPolicy::Discard;
            }
            inject_environment(&mut resolved, seed, matches!(plan.role, Role::Test { .. }));
            let mut command = resolved.launch_command(self.platform).ok()?;
            if !matches!(plan.role, Role::Test { .. }) {
                let cwd = &resolved.cwd;
                command.args.extend([
                    cwd.join("input").into_os_string(),
                    cwd.join(if checker { "output" } else { "tout" })
                        .into_os_string(),
                    cwd.join("answer").into_os_string(),
                ]);
                if !checker
                    || config.checker.as_ref().expect("checker").profile.value
                        == r::JudgeProfile::Testlib
                {
                    command
                        .args
                        .extend([cwd.join("report").into_os_string(), "-appes".into()]);
                }
            }
            if let r::SessionSeed::Argv { value } = seed {
                command.args.push(value.to_string().into());
            }
            let mut spec = ExecutionSpec {
                connected_peer: if checker {
                    None
                } else {
                    Some(RunId(format!(
                        "r{:05}",
                        if matches!(plan.role, Role::Test { .. }) {
                            number + 1
                        } else {
                            number - 1
                        }
                    )))
                },
                run: RunIdentity::Report(run.clone()),
                execution: plan.index,
                role: plan.role.clone(),
                stage: plan.stage,
                command,
                resolved,
                stdin: None,
                stage_input: None,
                output_file: None,
                directory: directory.clone(),
                output_events: false,
                digest: None,
            };
            spec.digest = Some(spec.spec_digest());
            Some(Arc::new(spec))
        });
        let mut failure = prepared.failure;
        if spec.is_none() && failure.is_none() {
            failure = Some(StartFailure {
                reason: NotStartedReason::Setup,
                api: None,
                os_error: None,
                invalid_limit: None,
            });
        }
        if spec
            .as_ref()
            .is_some_and(|s| r::wire::encode_spec(&s.wire_spec()).is_err())
        {
            spec = None;
            failure = Some(StartFailure {
                reason: NotStartedReason::SpecTooLarge,
                api: None,
                os_error: None,
                invalid_limit: None,
            });
        }
        let streams = if checker {
            config.checker.as_ref().map_or(0, |_| {
                spec.as_ref().map_or(0, |s| {
                    s.resolved
                        .stdout
                        .bytes
                        .value
                        .saturating_add(s.resolved.stderr.bytes.value)
                })
            })
        } else {
            STDERR_RESERVATION
        };
        let (resources, metadata) = if checker {
            (None, None)
        } else {
            reserve(self.budget, streams).map_or((None, None), |(reservation, metadata)| {
                let resources = RunResources {
                    reservation,
                    _owner: self.owner.clone(),
                    retained_bytes: Arc::default(),
                    release: None,
                    file_io: None,
                };
                let counter = resources.retained_counter();
                (
                    Some(c::SessionResources::new(resources, counter)),
                    Some(metadata),
                )
            })
        };
        Member {
            plan,
            spec,
            metadata,
            resources,
            failure,
            run,
            writable: prepared.writable,
        }
    }

    async fn finish_member(
        &self,
        member: Member,
        record: Arc<ExecutionRecord>,
        evidence: Option<Box<JudgeEvidence>>,
        judged: &JudgedSession,
        role: c::Role,
    ) -> ExecutionReport {
        let policies = member
            .spec
            .as_ref()
            .map_or([s::Exceed::Discard; 2], |spec| {
                [
                    exceed(spec.resolved.stdout.policy),
                    exceed(spec.resolved.stderr.policy),
                ]
            });
        let mut input = record.input(false, policies);
        input.cwd_overflow_bytes = judged
            .cwd_overflow
            .iter()
            .find_map(|(r, bytes)| (*r == role).then_some(*bytes));
        let mut run_notes = Vec::new();
        run_notes.extend(
            judged
                .notes
                .iter()
                .filter(|(r, note)| *r == role && *note != r::RunNote::CwdOverflow)
                .map(|(_, note)| *note),
        );
        if role == c::Role::S && !matches!(record.as_ref(), ExecutionRecord::Transferred) {
            if let Some(limit) = self.cwd_bytes {
                match cwd::finish(
                    self.owner.clone(),
                    self.dir.join(member.run.as_str()).join("cwd"),
                    limit,
                    0,
                    self.cancel.token(),
                    &self.cwd_walker,
                    None,
                    #[cfg(feature = "storage-test-hooks")]
                    self.observer.cloned(),
                    #[cfg(feature = "storage-test-hooks")]
                    member.plan.index,
                )
                .await
                {
                    Ok(bytes) => input.cwd_overflow_bytes = bytes,
                    Err(note) => run_notes.push(note),
                }
            }
        }
        run_notes.extend(r::run_notes(&input));
        let class = r::classify_run(&input);
        let result = ExecutionResult {
            coverage: match record.as_ref() {
                ExecutionRecord::Started(_) => Coverage::Started,
                ExecutionRecord::Transferred => Coverage::Transferred,
                ExecutionRecord::NotStarted(f) => Coverage::NotStarted { reason: f.reason },
            },
            class: Some(class.clone()),
            invariant: None,
        };
        let summary = Arc::new(RunSummary {
            observation: summary_observation(&record, self.dir, Duration::ZERO),
            class,
            record: record.clone(),
            deadline: member.spec.as_ref().map_or(Duration::ZERO, |s| {
                Duration::from_millis(s.resolved.deadline.milliseconds.value)
            }),
            notes: run_notes,
            cwd_overflow_bytes: input.cwd_overflow_bytes,
        });
        self.events.offer(EventPayload::RunFinished {
            run: member.run.clone(),
            summary: summary.clone(),
        });
        ExecutionReport {
            plan: member.plan,
            run: Some(member.run),
            program: member.spec.as_ref().map(|s| s.command.program.clone()),
            spec: member.spec.as_ref().map(|s| ArtifactRef {
                digest: s.digest,
                path: None,
                error: None,
            }),
            record: Some(ArtifactRef {
                digest: None,
                path: None,
                error: None,
            }),
            summary: Some(summary),
            result,
            evidence: Some(record.clone()),
            judge_stderr: judge_files::diagnostic(Some(&record)).ok().flatten(),
            judge_evidence: evidence,
            judge_scratch_kept: judged.scratch_kept.contains(&role),
            io_warnings: Vec::new(),
        }
    }
}

fn micros(duration: Duration) -> u64 {
    duration.as_micros().min(u64::MAX as u128) as u64
}
fn seed(mode: r::SeedMode) -> Result<r::SessionSeed, getrandom::Error> {
    if mode == r::SeedMode::None {
        return Ok(r::SessionSeed::None);
    }
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes)?;
    let value = u64::from_le_bytes(bytes);
    Ok(match mode {
        r::SeedMode::Env => r::SessionSeed::Env { value },
        r::SeedMode::Argv => r::SessionSeed::Argv { value },
        r::SeedMode::None => r::SessionSeed::None,
    })
}
fn inject_environment(
    stage: &mut crate::exec::ResolvedStage,
    seed: r::SessionSeed,
    solution: bool,
) {
    stage
        .environment
        .retain(|(name, _)| name != "CPF_SEED_SOLUTION" && name != "CPF_SEED_INTERACTOR");
    if let r::SessionSeed::Env { value } = seed {
        stage.environment.push((
            if solution {
                "CPF_SEED_SOLUTION"
            } else {
                "CPF_SEED_INTERACTOR"
            }
            .into(),
            value.to_string().into(),
        ));
    }
}
fn program(member: &Member, dir: &Path) -> s::ProgramSpec {
    let Some(spec) = &member.spec else {
        return s::ProgramSpec {
            program: dir.join("unavailable-program"),
            args: Vec::new(),
            cwd: dir.join(member.run.as_str()).join("cwd"),
            env: Vec::new(),
            stdin: s::StdinSpec::Null,
            stdout: s::OutputSpec::Null,
            stderr: s::OutputSpec::Null,
            limits: Vec::new(),
            measure: Vec::new(),
        };
    };
    s::ProgramSpec {
        program: spec.command.program.clone(),
        args: spec.command.args.clone(),
        cwd: spec.resolved.cwd.clone(),
        env: spec.resolved.environment.clone(),
        stdin: s::StdinSpec::Null,
        stdout: s::OutputSpec::Capture(s::StreamPolicy {
            sink: s::Sink::File(spec.directory.join("out").join("stdout")),
            budget: spec.resolved.stdout.bytes.value,
            on_exceed: exceed(spec.resolved.stdout.policy),
            events: false,
        }),
        stderr: s::OutputSpec::Capture(s::StreamPolicy {
            sink: s::Sink::File(spec.directory.join("out").join("stderr")),
            budget: spec.resolved.stderr.bytes.value,
            on_exceed: exceed(spec.resolved.stderr.policy),
            events: false,
        }),
        limits: spec
            .resolved
            .limits
            .address_space
            .as_ref()
            .map(|v| s::LocalLimit::AddressSpace { bytes: v.value })
            .into_iter()
            .chain(
                spec.resolved
                    .limits
                    .job_commit
                    .as_ref()
                    .map(|v| s::LocalLimit::JobCommit { bytes: v.value }),
            )
            .collect(),
        measure: vec![s::MetricKind::PeakRss, s::MetricKind::CpuTime],
    }
}
fn cpu(execution: &ExecutionReport) -> Option<u64> {
    match execution.evidence.as_deref()? {
        ExecutionRecord::Started(root) => root
            .measurements
            .iter()
            .find(|m| m.kind == s::MetricKind::CpuTime)
            .and_then(|m| m.value),
        _ => None,
    }
}
fn direction(
    stats: &c::DirectionStatistics,
    direction: r::SessionDirectionName,
    session: &c::SessionOutcome,
) -> r::SessionDirection {
    let relay = stats.as_relay();
    r::SessionDirection {
        direction,
        read: relay.map(|s| s.bytes_read),
        forwarded: relay.map(|s| s.bytes_forwarded),
        discarded_over_cap: relay.map(|s| s.discarded_over_cap),
        delivery_incomplete: relay.map(|s| s.delivery_incomplete.bytes),
        unread: if relay.is_some_and(|s| {
            s.delivery_incomplete.unread_pipe_contents == c::UnreadPipeContents::KnownZero
        }) {
            r::SessionUnread::None
        } else {
            r::SessionUnread::Unknown
        },
        queue_bytes: session.queue_bytes as u64,
        queue_records: session.queue_records as u32,
        end: if relay.is_some_and(|s| s.transitions.contains(&c::RelayState::SinkGone)) {
            r::SessionDirectionEnd::SinkGone
        } else if relay.is_some_and(|s| s.source_eof) {
            r::SessionDirectionEnd::Eof
        } else {
            r::SessionDirectionEnd::Teardown
        },
    }
}
fn transcript(
    session: &c::SessionOutcome,
    dir: &str,
    mode: r::InteractiveMode,
) -> r::SessionTranscript {
    if mode == r::InteractiveMode::Direct {
        return r::SessionTranscript::Unavailable;
    }
    let outcome = &session.transcript;
    match &outcome.status {
        c::TranscriptStatus::Failed { error, at_offset } => r::SessionTranscript::Failed {
            error: error.as_str().into(),
            at_offset: *at_offset,
        },
        c::TranscriptStatus::Gapped => {
            let gaps: Vec<_> = outcome
                .directions
                .iter()
                .flat_map(|d| d.gaps.iter().chain(d.further_gaps.iter()))
                .collect();
            r::SessionTranscript::Gapped {
                dir: dir.into(),
                gaps: gaps
                    .iter()
                    .map(|g| g.ranges.min(u32::MAX as u64) as u32)
                    .fold(0_u32, u32::saturating_add),
                dropped_records: gaps.iter().map(|g| g.records).sum(),
                // Gap ranges also cover forwarding metadata and may merge
                // across retained records. Count missing payload exactly.
                dropped_bytes: [
                    &session.solution_to_interactor,
                    &session.interactor_to_solution,
                ]
                .into_iter()
                .zip(&outcome.directions)
                .map(|(direction, transcript)| {
                    direction.as_relay().map_or(0, |relay| {
                        relay.bytes_read.saturating_sub(transcript.retained_bytes)
                    })
                })
                .sum(),
            }
        }
        c::TranscriptStatus::Unavailable => r::SessionTranscript::Unavailable,
        c::TranscriptStatus::Disabled => r::SessionTranscript::Failed {
            error: "session did not start".into(),
            at_offset: 0,
        },
        c::TranscriptStatus::Complete => r::SessionTranscript::Complete { dir: dir.into() },
    }
}
/// Conservatively retains the full bound if a worker cannot measure the
/// completed transcript, including when worker admission itself is refused.
struct TranscriptRetention(Option<Reservation>);
impl Drop for TranscriptRetention {
    fn drop(&mut self) {
        if let Some(reservation) = &mut self.0 {
            let bytes = reservation.bytes();
            reservation.commit(bytes).expect("transcript headroom");
        }
    }
}
async fn settle_transcript(
    owner: crate::storage::job::JobOwner,
    reservation: Reservation,
    directory: std::path::PathBuf,
) -> (Option<u64>, bool) {
    let mut retention = TranscriptRetention(Some(reservation));
    let cancel = s::CancelToken::new();
    s::post_run(&cancel, tokio::time::Instant::now() + Duration::from_secs(5), move || {
        let guard = crate::storage::WorkspaceGuard::leased(&owner);
        let measured = crate::storage::measure_tree(&guard, &directory);
        let reservation = retention.0.as_mut().expect("transcript reservation");
        let (bytes, warning) = match measured {
            Ok(measured) if measured.errors.is_empty() && measured.skipped.is_empty() => (measured.bytes, false),
            Err(error) if matches!(error.kind, crate::storage::ErrorKind::Io { ref source, .. } if source.kind() == std::io::ErrorKind::NotFound) => (0, false),
            _ => (reservation.bytes(), true),
        };
        reservation.commit(bytes).expect("bounded transcript");
        drop(retention.0.take());
        (Some(bytes), warning)
    }).await.unwrap_or((None, true))
}
#[derive(Default)]
struct EvidenceCleanup {
    transcript_removed: bool,
    transcript_kept: bool,
    tout_kept: bool,
}
async fn finish_evidence(
    owner: crate::storage::job::JobOwner,
    budget: Arc<crate::storage::budget::JobBudget>,
    transcript: Option<u64>,
    directory: std::path::PathBuf,
    tout: Option<std::path::PathBuf>,
    passed: bool,
) -> EvidenceCleanup {
    let transcript_present = transcript.is_some();
    let tout_present = tout.is_some();
    let fallback = EvidenceCleanup {
        transcript_removed: false,
        transcript_kept: transcript_present,
        tout_kept: tout_present,
    };
    let cancel = s::CancelToken::new();
    s::post_run(
        &cancel,
        tokio::time::Instant::now() + Duration::from_secs(5),
        move || {
            let guard = crate::storage::WorkspaceGuard::leased(&owner);
            let mut result = EvidenceCleanup::default();
            if let Some(bytes) = transcript {
                if passed {
                    if confirmed_removal(&guard, &directory) {
                        budget.release_retained(bytes).expect("retained transcript");
                        result.transcript_removed = true;
                    } else {
                        result.transcript_kept = true;
                    }
                }
            }
            if let Some(tout) = tout {
                match crate::storage::remove_tree(&guard, &tout) {
                    Ok(removed) if removed.errors.is_empty() && removed.skipped.is_empty() => {
                        budget
                            .release_retained(removed.bytes)
                            .expect("retained tout");
                    }
                    _ => result.tout_kept = true,
                }
            }
            result
        },
    )
    .await
    .unwrap_or(fallback)
}
fn confirmed_removal(guard: &crate::storage::WorkspaceGuard<'_>, path: &Path) -> bool {
    match crate::storage::remove_tree(guard, path) {
        Ok(removed) => removed.errors.is_empty() && removed.skipped.is_empty(),
        Err(error) => {
            matches!(error.kind, crate::storage::ErrorKind::Io { ref source, .. } if source.kind() == std::io::ErrorKind::NotFound)
        }
    }
}

pub(super) fn finish_test(
    context: &Context<'_>,
    test: FrozenTest,
    executions: &[ExecutionReport],
    comparator: &Comparator,
    config: &r::CheckConfig,
    roles: &[r::RoleReport],
    session: Option<Box<r::Session>>,
) -> TestReport {
    let runs: Vec<_> = executions
        .iter()
        .filter(|e| e.plan.test.as_ref().is_some_and(|t| t == &test))
        .collect();
    let solution = runs
        .iter()
        .find(|e| matches!(e.plan.role, Role::Test { .. }))
        .expect("solution");
    let interactor = runs
        .iter()
        .find(|e| matches!(e.plan.role, Role::Interactor { .. }))
        .expect("interactor");
    let checker = runs
        .iter()
        .find(|e| matches!(e.plan.role, Role::Checker { .. }));
    let profile = |name| {
        roles
            .iter()
            .find(|r| r.role == name)
            .and_then(|r| r.profile)
            .expect("judge profile")
    };
    // B1–B7 precede I1–I4. The batch adapter already owns validator
    // projection; it is used only when the pair was never admitted.
    let mut result = if let Some(session) = session {
        let interactive = config
            .interactive
            .as_ref()
            .expect("interactive report configuration");
        let outcome = r::interactive_outcome(&r::InteractiveInput {
            test: test.id.as_str(),
            solution: &solution.result,
            interactor: &interactor.result,
            checker: checker.map(|e| &e.result),
            record: &session.facts,
            authority: InteractiveAuthority {
                checking: interactive.checking,
                checker_profile: checker
                    .map_or(r::JudgeProfile::Testlib, |_| profile(r::RoleName::Checker)),
                early_reader_close: interactive.early_reader_close,
            },
            scoring: config.scoring,
        });
        TestReport {
            frozen: test.clone(),
            first_execution: runs[0].plan.index,
            execution_count: runs.len() as u32,
            class: outcome.class,
            check: None,
            verdict: Some(outcome.verdict),
            score: outcome.score,
            output_file: None,
            validation: runs
                .iter()
                .find(|e| matches!(e.plan.role, Role::Validator { .. }))
                .and_then(|_| validation(&runs, profile(r::RoleName::Validator))),
            judges: Vec::new(),
            session: Some(session),
            rerun: None,
        }
    } else {
        let mut result = judging::finish_test(context, test, executions, comparator, config, roles);
        result.check = None;
        result.judges.clear();
        result
    };
    result.judges = [Some(*interactor), checker.copied()]
        .into_iter()
        .flatten()
        .map(|execution| {
            let role = if matches!(execution.plan.role, Role::Interactor { .. }) {
                r::JudgeRole::Interactor
            } else {
                r::JudgeRole::Checker
            };
            let session_role = if role == r::JudgeRole::Interactor {
                c::Role::I
            } else {
                c::Role::Checker
            };
            r::Judge {
                role,
                execution: execution.plan.index,
                profile: profile(if session_role == c::Role::I {
                    r::RoleName::Interactor
                } else {
                    r::RoleName::Checker
                }),
                result: result.session.as_ref().and_then(|session| {
                    judge_result(
                        session,
                        session_role,
                        profile(if session_role == c::Role::I {
                            r::RoleName::Interactor
                        } else {
                            r::RoleName::Checker
                        }),
                    )
                }),
                message: execution
                    .judge_evidence
                    .as_ref()
                    .and_then(|e| e.message.clone()),
                stderr: execution.judge_stderr.clone(),
                report: execution.judge_evidence.as_ref().map(|e| e.report.clone()),
            }
        })
        .collect();
    result
}

fn validation(runs: &[&ExecutionReport], profile: r::JudgeProfile) -> Option<r::Validation> {
    runs.iter()
        .find(|e| matches!(e.plan.role, Role::Validator { .. }))
        .map(|e| r::Validation {
            execution: e.plan.index,
            profile,
            outcome: if e.result.class == Some(RunClass::ExitedZero) {
                r::ValidationOutcome::Valid
            } else {
                r::ValidationOutcome::NotRun
            },
            stderr: e.judge_stderr.clone(),
        })
}

fn judge_result(
    session: &r::Session,
    role: c::Role,
    profile: r::JudgeProfile,
) -> Option<r::JudgeResult> {
    use c::{AuthorityResult as A, Fact as F, ValidationResult as V};
    let outcome = session.facts.iter().find_map(|e| match &e.fact {
        F::ValidationDone { role: r, outcome } if *r == role => Some(outcome),
        _ => None,
    })?;
    Some(match outcome {
        V::Ok(A::Passed) => r::JudgeResult::Passed,
        V::Ok(A::Failed { kind }) => r::JudgeResult::Rejected { fail: *kind },
        V::Ok(A::Scored { raw, scale }) => r::JudgeResult::Scored {
            raw: *raw,
            scale: *scale,
        },
        V::Failed { class, reason } => r::JudgeResult::JudgeFailed {
            class: *class,
            reason: *reason,
        },
        V::Unverified => r::JudgeResult::Unverified,
        V::NotRead => {
            let cause = session.facts.iter().find_map(|e| match e.fact {
                F::StopRequested { role: r, cause } if r == role => Some(cause),
                _ => None,
            });
            let reason = match cause {
                Some(c::StopCause::OwnLimit(c::OwnLimit::Wall)) => {
                    Some(r::JudgeReason::WallDeadline)
                }
                Some(c::StopCause::OwnLimit(c::OwnLimit::DialogueOutput)) => {
                    Some(r::JudgeReason::DialogueOutput)
                }
                Some(c::StopCause::PeerAllowanceExpired) => {
                    Some(r::JudgeReason::PeerAllowanceExpired)
                }
                _ => session.facts.iter().find_map(|e| match e.fact {
                    F::RootExited {
                        role: r,
                        status: s::Termination::Exited { code },
                        provenance: c::Provenance::Natural,
                    } if r == role
                        && profile == r::JudgeProfile::Simple
                        && !matches!(code, 0 | 1) =>
                    {
                        Some(r::JudgeReason::ExitCode)
                    }
                    F::RootExited {
                        role: r,
                        status: s::Termination::Signalled { .. },
                        provenance: c::Provenance::Natural,
                    } if r == role => Some(r::JudgeReason::Signal),
                    _ => None,
                }),
            };
            if let Some(reason) = reason {
                r::JudgeResult::JudgeFailed {
                    class: r::JudgeFailClass::Crashed,
                    reason,
                }
            } else {
                let reason = if cause.is_some() {
                    r::JudgeNotRead::Stopped
                } else if session.facts.iter().any(|e| matches!(e.fact, F::CleanupResult { role: r, cleanup: s::Cleanup::Incomplete { .. } } if r == role)) {
                    r::JudgeNotRead::CleanupIncomplete
                } else {
                    r::JudgeNotRead::ExtractionFailed
                };
                r::JudgeResult::NotRead { reason }
            }
        }
    })
}

#[cfg(any(test, feature = "storage-test-hooks"))]
fn session_fault(name: &str) -> bool {
    #[cfg(feature = "storage-test-hooks")]
    {
        std::env::var("CPF_STORAGE_SESSION_FAULT")
            .is_ok_and(|value| value.split(',').any(|v| v == name))
    }
    #[cfg(not(feature = "storage-test-hooks"))]
    {
        let _ = name;
        false
    }
}
