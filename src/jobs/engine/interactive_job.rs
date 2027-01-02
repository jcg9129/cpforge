//! Test-job adapter for the connected supervisor and interactive_v7.
use super::*;
use crate::report::{self as r, interactive::InteractiveAuthority};
use crate::supervisor::{self as s, session as c};
use crate::tests_store::FrozenTest;

pub(super) const TRANSCRIPT_RESERVATION: u64 = 69_273_600;
const STDERR_RESERVATION: u64 = 1024 * 1024;

#[derive(Debug)]
pub(super) struct StressSession {
    pub iteration: u64,
    pub shrink: bool,
    pub roles: [super::stress::BatchRole; 3],
    pub assets: [Vec<crate::jobs::roles::StagedFile>; 2],
    pub runs: Vec<super::stress::RetirementRun>,
}

struct Member {
    iteration: Option<super::stress::IterationRunId>,
    encoded_spec: Option<Vec<u8>>,
    plan: PlannedExecution,
    spec: Option<Arc<ExecutionSpec>>,
    metadata: Option<Reservation>,
    resources: Option<c::SessionResources>,
    failure: Option<StartFailure>,
    run: RunId,
    writable: bool,
}

/// Cwd/diagnostic evidence is shared by fresh-pair and persistent adapters.
struct FinishEvidence<'a> {
    notes: &'a [(c::Role, r::RunNote)],
    cwd_overflow: &'a [(c::Role, u64)],
    scratch_kept: &'a [c::Role],
}
impl<'a> From<&'a JudgedSession> for FinishEvidence<'a> {
    fn from(value: &'a JudgedSession) -> Self {
        Self {
            notes: &value.notes,
            cwd_overflow: &value.cwd_overflow,
            scratch_kept: &value.scratch_kept,
        }
    }
}
impl<'a> From<&'a connected::JudgedPersistentCase> for FinishEvidence<'a> {
    fn from(value: &'a connected::JudgedPersistentCase) -> Self {
        Self {
            notes: &value.notes,
            cwd_overflow: &value.cwd_overflow,
            scratch_kept: &value.scratch_kept,
        }
    }
}

struct Publication<'a, 'ctx> {
    context: &'a Context<'ctx>,
    members: &'a mut [Member],
    persistence: &'a mut dyn Persistence,
    checker_metadata: Arc<std::sync::Mutex<Option<Reservation>>>,
    checker_directory_prepared: Arc<std::sync::atomic::AtomicBool>,
    records: [Option<Arc<ExecutionRecord>>; 3],
    admitted: [bool; 3],
    checker_numbered: bool,
    transcript: Option<Reservation>,
    transcript_directory: std::path::PathBuf,
    transcript_bytes: Option<u64>,
    transcript_warning: bool,
    transcript_release: Option<super::stress::RunRelease>,
    transcript_worker_release: Option<super::stress::RunRelease>,
}

impl Publication<'_, '_> {
    fn number_checker(&mut self) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
        if self.checker_numbered || self.members[2].iteration.is_some() {
            return None;
        }
        self.checker_numbered = true;
        let member = &mut self.members[2];
        let run = {
            let mut state = self.context.cancel.lock();
            let run = RunId(format!("r{:05}", state.next_run));
            state.next_run += 1;
            run
        };
        let old = run_directory(self.context.dir, &member.run);
        let new = run_directory(self.context.dir, &run);
        member.run = run.clone();
        let Some(spec) = member.spec.as_mut() else {
            return Some((old, new));
        };
        let spec = Arc::make_mut(spec);
        spec.run = RunIdentity::Report(run);
        spec.directory = new.clone();
        spec.resolved
            .set_cwd(new.join("cwd"), self.context.platform);
        for arg in &mut spec.command.args {
            rebase_argument(arg, &old, &new);
        }
        let (crate::exec::ResolvedCommand::Argv { args, .. }
        | crate::exec::ResolvedCommand::Shell { args, .. }) = &mut spec.resolved.command;
        for arg in args {
            rebase_argument(arg, &old, &new);
        }
        spec.digest = Some(spec.spec_digest());
        Some((old, new))
    }
    async fn admit(&mut self, index: usize) {
        if self.admitted[index] {
            return;
        }
        self.admitted[index] = true;
        if index == 2 {
            let _ = self.number_checker();
        }
        let member = &mut self.members[index];
        if let Some(run) = member.iteration {
            self.context.events.offer(EventPayload::stress_run_started(
                run,
                member.plan.stage,
                member.spec.as_ref().and_then(|s| s.digest),
            ));
            return;
        }
        let metadata = member.metadata.as_mut().and_then(|m| m.split(512 * 1024));
        self.persistence
            .enqueue(PendingArtifacts {
                finalized: false,
                run: member.run.clone(),
                execution: member.plan.index - self.context.cache_hits.get(),
                writable: member.writable && metadata.is_some(),
                spec: member.spec.clone(),
                record: None,
                metadata,
                owner: self.context.owner.clone(),
            })
            .await;
        self.context.events.offer(EventPayload::RunStarted {
            persistent: None,
            run: member.run.clone(),
            execution: member.plan.index - self.context.cache_hits.get(),
            stage: member.plan.stage,
            role: member.plan.role.clone(),
            digest: member.spec.as_ref().and_then(|s| s.digest),
        });
    }
}

impl connected::SessionObserver for Publication<'_, '_> {
    fn admission_closed(&mut self) {
        if let Some(parallel) = &self.context.parallel {
            parallel.closed.set(true);
        }
    }
    fn checker_start(
        &mut self,
        checker: &mut SessionChecker,
        assets: &mut [Vec<crate::jobs::roles::StagedFile>; 2],
    ) {
        if let Some((old, new)) = self.number_checker() {
            checker.program.cwd = new.join("cwd");
            if let Some(spec) = &self.members[2].spec {
                checker.program.env = spec.resolved.environment.clone();
            }
            for arg in &mut checker.program.args {
                rebase_argument(arg, &old, &new);
            }
            for output in [&mut checker.program.stdout, &mut checker.program.stderr] {
                if let s::OutputSpec::Capture(policy) = output {
                    if let s::Sink::File(path) = &mut policy.sink {
                        rebase_path(path, &old, &new);
                    }
                }
            }
            for asset in &mut assets[1] {
                rebase_path(&mut asset.destination, &old, &new);
            }
        }
    }
    fn pair_finalized(&mut self) -> JobFuture<'_, ()> {
        Box::pin(async move {
            if let Some(reservation) = self.transcript.take() {
                let (bytes, warning) = settle_transcript(
                    self.context.owner.clone(),
                    reservation,
                    self.transcript_directory.clone(),
                    self.transcript_release.clone(),
                    self.transcript_worker_release.clone(),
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
            if member.iteration.is_some() {
                self.records[index] = Some(record);
                return;
            }
            self.persistence
                .enqueue(PendingArtifacts {
                    finalized: true,
                    run: member.run.clone(),
                    execution: member.plan.index - self.context.cache_hits.get(),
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
    // Allocate the pair under one verdict lock. The checker's temporary paths
    // are rebased at its admission, before any directory or scratch is created.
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
        mut stress: Option<&mut StressSession>,
    ) -> (
        Vec<ExecutionReport>,
        Option<Box<r::Session>>,
        Vec<WireWarning>,
    ) {
        let settings = config.interactive.as_ref().expect("interactive settings");
        let test = solution.test.as_ref().expect("frozen test").clone();
        let solution_run = if stress.is_some() {
            0
        } else {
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
        let tracking = (stress.is_some() || self.parallel.is_some())
            .then(|| Arc::new(std::sync::Mutex::new(connected::SessionTracking::default())));
        let iteration_id = |index: usize| {
            stress.as_ref().map(|s| super::stress::IterationRunId {
                shrink: s.shrink,
                iteration: s.iteration,
                role: s.roles[index],
            })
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
                iteration_id(0),
                tracking.as_ref(),
                None,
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
                iteration_id(1),
                tracking.as_ref(),
                None,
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
                    iteration_id(2),
                    tracking.as_ref(),
                    None,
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
        if retention_refused {
            if let Some(parallel) = &self.parallel {
                parallel.closed.set(true);
            }
        }
        let wall = members[0].spec.as_ref().map_or(Duration::ZERO, |s| {
            Duration::from_millis(s.resolved.deadline.milliseconds.value)
        });
        // Judge time belongs only to the candidate. Preserve the pre-judge
        // local deadline when deriving its interactor's existing allowance.
        let judge_applies = stress
            .as_ref()
            .is_none_or(|s| s.roles[0] != super::stress::BatchRole::Brute);
        let local_wall = self
            .judge_local_deadline_ms
            .filter(|_| judge_applies)
            .map_or(wall, Duration::from_millis);
        let interactor_wall = local_wall.saturating_add(Duration::from_millis(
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
        for member in members.iter_mut().take(2) {
            member.encoded_spec = member
                .spec
                .as_ref()
                .and_then(|spec| r::wire::encode_spec(&spec.wire_spec()).ok());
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
        let transcript_dir = run_directory(self.dir, &members[1].run).join("transcript");
        let mut spec = c::SessionSpec::new(
            program(&members[0], self.dir),
            program(&members[1], self.dir),
            wall,
        );
        #[cfg(test)]
        {
            for (index, options) in spec.spawn_options.iter_mut().enumerate() {
                if let Some(member) = &members[index].spec {
                    *options = executor.session_options(&member.run);
                }
            }
        }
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
                spawn_options: {
                    #[cfg(test)]
                    {
                        member
                            .spec
                            .as_ref()
                            .map_or_else(s::SpawnOptions::default, |s| {
                                executor.session_options(&s.run)
                            })
                    }
                    #[cfg(not(test))]
                    {
                        s::SpawnOptions::default()
                    }
                },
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
                    tracking: tracking.clone(),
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
        let assets = if let Some(stress) = &stress {
            [1, 2].map(|index| {
                let Some(member) = members.get(index) else {
                    return Vec::new();
                };
                let cwd = run_directory(self.dir, &member.run).join("cwd");
                stress.assets[index - 1]
                    .iter()
                    .cloned()
                    .map(|mut file| {
                        file.destination = file
                            .destination
                            .components()
                            .fold(cwd.clone(), |p, c| p.join(c));
                        file
                    })
                    .collect()
            })
        } else {
            [1, 2].map(|index| {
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
                                .fold(run_directory(self.dir, &member.run).join("cwd"), |p, c| {
                                    p.join(c)
                                });
                            file
                        })
                        .collect()
                })
            })
        };
        let judging = Box::new(SessionJudging {
            walker: if self.parallel.is_some() {
                self.cwd_walker.clone()
            } else {
                Arc::default()
            },
            tracking: tracking.clone(),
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
            checker_numbered: false,
            transcript_release: (stress.is_some() && transcript_reservation.is_some())
                .then(super::stress::RunRelease::default),
            transcript_worker_release: (stress.is_some() && transcript_reservation.is_some())
                .then(super::stress::RunRelease::default),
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
        if *admission_closed {
            if let Some(parallel) = &self.parallel {
                parallel.closed.set(true);
            }
        }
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
        let transcript_release = publication.transcript_release.clone();
        let transcript_worker_release = publication.transcript_worker_release.clone();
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
                self.finish_member(
                    member,
                    record,
                    evidence,
                    FinishEvidence::from(&*judged),
                    role,
                    stress.as_deref_mut(),
                    tracking.as_ref(),
                )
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
            persistent: None,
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
        // The transcript worker has joined. The credited post-run worker
        // owns the reservation and lease until measurement/removal really ends.
        let passed = stress.is_none() && outcome.verdict == r::TestVerdict::Passed;
        let cleanup = if stress.is_some() {
            EvidenceCleanup::default()
        } else {
            finish_evidence(
                self.owner.clone(),
                self.budget.clone(),
                transcript_bytes,
                transcript_dir,
                passed.then_some(judged.tout).flatten(),
                passed,
            )
            .await
        };
        if let (Some(stress), Some(release)) = (stress, transcript_release) {
            let interactor_role = stress.roles[1];
            if let Some(run) = stress
                .runs
                .iter_mut()
                .find(|run| run.id.role == interactor_role)
            {
                if let Some(worker) = transcript_worker_release {
                    run.auxiliary.push(worker);
                }
                run.auxiliary.push(release);
            }
        }
        let mut warnings = Vec::new();
        let interactor_run = interactor.run.as_ref().expect("I").as_str();
        let warning_run = interactor_run
            .strip_prefix("iterations/")
            .or_else(|| interactor_run.strip_prefix("shrink/"))
            .unwrap_or(interactor_run);
        if cleanup.transcript_removed {
            session.transcript = r::SessionTranscript::Removed { format: None };
        }
        if cleanup.transcript_kept || transcript_warning {
            warnings.push(WireWarning {
                kind: WarningKind::JudgeScratch {
                    run: warning_run.into(),
                    detail: r::JudgeScratchDetail::TranscriptKept,
                },
                message: "session transcript could not be removed or measured".into(),
            });
        }
        if cleanup.tout_kept {
            warnings.push(WireWarning {
                kind: WarningKind::JudgeScratch {
                    run: warning_run.into(),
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
        iteration: Option<super::stress::IterationRunId>,
        tracking: Option<&Arc<std::sync::Mutex<connected::SessionTracking>>>,
        persistent: Option<(RunId, Option<c::persistent::Budgets>)>,
    ) -> Member {
        let run = RunId(iteration.map_or_else(
            || format!("r{number:05}"),
            |id| format!("{}/{id}", if id.shrink { "shrink" } else { "iterations" }),
        ));
        let directory = run_directory(self.dir, &run);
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
        let release = tracking.filter(|_| !checker).map(|tracking| {
            let release = super::stress::RunRelease::default();
            tracking
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .preparation[usize::from(!matches!(
                plan.role,
                Role::Test { .. } | Role::Session { .. }
            ))] = release.clone();
            super::executor::PreparationRelease(release)
        });
        let prepared = if checker {
            // Resolve the already preflighted recipe without touching paths.
            let cwd = directory.join("cwd");
            let token = self.cancel.token();
            let owner = self.owner.clone();
            let platform = self.platform;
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
                            stage.set_cwd(cwd, platform);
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
                        release,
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
            if let Some((_, Some(budgets))) = &persistent {
                resolved.stdout.bytes.value = budgets.stdout_bytes;
                resolved.stdout.policy = crate::config::CapPolicy::Kill;
                resolved.stderr.bytes.value = budgets.stderr_bytes;
                resolved.deadline.milliseconds.value = budgets.session_us.div_ceil(1000);
                if let Some(cpu) = &mut resolved.limits.cpu_time {
                    cpu.value = budgets.cpu_seconds.expect("configured session CPU limit");
                }
            }
            if !checker && !matches!(plan.role, Role::Session { .. }) {
                resolved.stdout.bytes.value = 64 * 1024 * 1024;
                resolved.stdout.policy = crate::config::CapPolicy::Kill;
                resolved.stderr.bytes.value = STDERR_RESERVATION;
                resolved.stderr.policy = crate::config::CapPolicy::Discard;
            }
            inject_environment(
                &mut resolved,
                seed,
                matches!(plan.role, Role::Test { .. } | Role::Session { .. }),
            );
            let mut command = resolved.launch_command(self.platform).ok()?;
            if !matches!(plan.role, Role::Test { .. } | Role::Session { .. }) {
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
                playback: false,
                connected_peer: if let Some((peer, _)) = &persistent {
                    Some(peer.clone())
                } else if checker {
                    None
                } else if let Some(id) = iteration {
                    use super::stress::BatchRole as B;
                    let peer = match id.role {
                        B::Brute => B::BruteInteractor,
                        B::Candidate => B::CandidateInteractor,
                        B::BruteInteractor => B::Brute,
                        B::CandidateInteractor => B::Candidate,
                        _ => unreachable!("pair role"),
                    };
                    Some(RunId(format!(
                        "{}.{peer}",
                        id.iteration,
                        peer = peer.token()
                    )))
                } else {
                    Some(RunId(format!(
                        "r{:05}",
                        if matches!(plan.role, Role::Test { .. } | Role::Session { .. }) {
                            number + 1
                        } else {
                            number - 1
                        }
                    )))
                },
                run: iteration
                    .map_or_else(|| RunIdentity::Report(run.clone()), RunIdentity::Iteration),
                execution: if iteration.is_some() {
                    plan.index
                } else {
                    plan.index - self.cache_hits.get()
                },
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
        if let Some(os_error) = self.external_setup_failed.take() {
            failure = Some(StartFailure {
                reason: NotStartedReason::Setup,
                api: None,
                os_error: Some(os_error),
                invalid_limit: None,
            });
        }
        if spec.is_none() && failure.is_none() {
            failure = Some(StartFailure {
                reason: NotStartedReason::Setup,
                api: None,
                os_error: None,
                invalid_limit: None,
            });
        }
        let encoded_spec = spec
            .as_ref()
            .and_then(|s| r::wire::encode_spec(&s.wire_spec()).ok());
        if spec.is_some() && encoded_spec.is_none() {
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
        } else if matches!(plan.role, Role::Session { .. }) {
            spec.as_ref().map_or(0, |s| s.resolved.stderr.bytes.value)
        } else {
            STDERR_RESERVATION
        };
        let (resources, metadata) = if checker {
            (None, None)
        } else {
            reserve(self.budget, streams).map_or((None, None), |(reservation, metadata)| {
                let mut resources = RunResources {
                    #[cfg(target_os = "linux")]
                    cgroup_marker: None,
                    reservation,
                    _owner: self.owner.clone(),
                    retained_bytes: Arc::default(),
                    release: None,
                    file_io: None,
                };
                let counter = resources.retained_counter();
                let release = tracking.map(|tracking| {
                    let release = resources.track_release();
                    tracking.lock().unwrap_or_else(|e| e.into_inner()).streams[usize::from(
                        !matches!(plan.role, Role::Test { .. } | Role::Session { .. }),
                    )] = (release.clone(), counter.clone());
                    release
                });
                #[allow(unused_mut)] // Linux borrows from this run's fixed metadata allowance.
                let mut metadata = metadata;
                #[allow(unused_mut)]
                let mut resources = c::SessionResources::new(resources, counter);
                #[cfg(target_os = "linux")]
                {
                    resources.cgroup_marker = metadata.split(4096);
                }
                (
                    Some(match release {
                        Some(release) => resources.on_admission(move |ticket| release.bind(ticket)),
                        None => resources,
                    }),
                    Some(metadata),
                )
            })
        };
        Member {
            iteration,
            encoded_spec,
            plan,
            spec,
            metadata,
            resources,
            failure,
            run,
            writable: prepared.writable,
        }
    }

    #[allow(clippy::too_many_arguments)] // Shared test/stress session finalization capabilities.
    async fn finish_member(
        &self,
        member: Member,
        record: Arc<ExecutionRecord>,
        evidence: Option<Box<JudgeEvidence>>,
        judged: FinishEvidence<'_>,
        role: c::Role,
        stress: Option<&mut StressSession>,
        tracking: Option<&Arc<std::sync::Mutex<connected::SessionTracking>>>,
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
                let release = tracking.map(|tracking| {
                    let release = super::stress::RunRelease::default();
                    tracking.lock().unwrap_or_else(|e| e.into_inner()).cwd[role as usize] =
                        release.clone();
                    release
                });
                match cwd::finish(
                    self.owner.clone(),
                    run_directory(self.dir, &member.run).join("cwd"),
                    limit,
                    0,
                    self.cancel.token(),
                    &self.cwd_walker,
                    release,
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
        if let (Some(parallel), Some(tracking)) = (&self.parallel, tracking) {
            let tracking = tracking.lock().unwrap_or_else(|e| e.into_inner());
            parallel
                .releases
                .borrow_mut()
                .entry(member.plan.index)
                .or_default()
                .push(tracking.streams[role as usize].0.clone());
        }
        if let Some(id) = member.iteration {
            self.events
                .offer(EventPayload::stress_run_finished(id, summary.clone()));
            let tracking = tracking
                .expect("stress tracking")
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let (release, retained_bytes) = &tracking.streams[role as usize];
            stress
                .expect("stress session")
                .runs
                .push(super::stress::RetirementRun {
                    id,
                    encoded_spec: member.encoded_spec,
                    digest: member.spec.as_ref().and_then(|s| s.digest),
                    record: record.clone(),
                    metadata: member.metadata,
                    writable: member.writable,
                    release: release.clone(),
                    retained_bytes: retained_bytes.clone(),
                    staging_release: tracking.scratch[role as usize].clone(),
                    auxiliary: vec![
                        tracking.preparation[role as usize].clone(),
                        tracking.cwd[role as usize].clone(),
                    ],
                });
        } else {
            self.events.offer(EventPayload::RunFinished {
                run: member.run.clone(),
                summary: summary.clone(),
            });
        }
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

fn rebase_path(path: &mut std::path::PathBuf, old: &Path, new: &Path) {
    if let Ok(relative) = path.strip_prefix(old) {
        *path = relative.components().fold(new.to_owned(), |p, c| p.join(c));
    }
}
fn rebase_argument(arg: &mut std::ffi::OsString, old: &Path, new: &Path) {
    let mut path = std::path::PathBuf::from(&*arg);
    rebase_path(&mut path, old, new);
    *arg = path.into_os_string();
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
            cwd: run_directory(dir, &member.run).join("cwd"),
            env: Vec::new(),
            stdin: s::StdinSpec::Null,
            stdout: s::OutputSpec::Null,
            stderr: s::OutputSpec::Null,
            limits: Vec::new(),
            measure: Vec::new(),
        };
    };
    program_spec(spec)
}

pub(super) fn program_spec(spec: &ExecutionSpec) -> s::ProgramSpec {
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
            .chain(
                spec.resolved
                    .limits
                    .cgroup_memory
                    .as_ref()
                    .map(|v| s::LocalLimit::CgroupMemory { bytes: v.value }),
            )
            .chain(
                spec.resolved
                    .limits
                    .sampled_memory
                    .as_ref()
                    .map(|v| s::LocalLimit::SampledMemory { bytes: v.value }),
            )
            .chain(
                spec.resolved
                    .limits
                    .cgroup_pids
                    .as_ref()
                    .map(|v| s::LocalLimit::CgroupPids { tasks: v.value }),
            )
            .chain(
                spec.resolved
                    .limits
                    .cpu_time
                    .as_ref()
                    .map(|v| s::LocalLimit::CpuTime { seconds: v.value }),
            )
            .collect(),
        measure: vec![
            s::MetricKind::PeakMemory,
            s::MetricKind::PeakRss,
            s::MetricKind::CpuTime,
        ],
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
        return r::SessionTranscript::Unavailable { format: None };
    }
    session.transcript.report(dir)
}
/// Conservatively retains the full bound if a worker cannot measure the
/// completed transcript, including when worker admission itself is refused.
struct TranscriptRetention {
    reservation: Option<Reservation>,
    release: Option<super::stress::RunRelease>,
    committed: Option<u64>,
}
impl Drop for TranscriptRetention {
    fn drop(&mut self) {
        if let Some(mut reservation) = self.reservation.take() {
            let bytes = self.committed.unwrap_or_else(|| reservation.bytes());
            reservation.commit(bytes).expect("transcript headroom");
            drop(reservation);
            if let Some(release) = &self.release {
                release.released(bytes);
            }
        }
    }
}
async fn settle_transcript(
    owner: crate::storage::job::JobOwner,
    reservation: Reservation,
    directory: std::path::PathBuf,
    release: Option<super::stress::RunRelease>,
    worker_release: Option<super::stress::RunRelease>,
) -> (Option<u64>, bool) {
    let mut retention = TranscriptRetention {
        reservation: Some(reservation),
        release,
        committed: None,
    };
    let cancel = s::CancelToken::new();
    let work = move || {
        let guard = crate::storage::WorkspaceGuard::leased(&owner);
        let measured = crate::storage::measure_tree(&guard, &directory);
        let reservation = retention
            .reservation
            .as_ref()
            .expect("transcript reservation");
        let (bytes, warning) = match measured {
            Ok(measured) if measured.errors.is_empty() && measured.skipped.is_empty() => {
                (measured.bytes, false)
            }
            Err(error) if matches!(error.kind, crate::storage::ErrorKind::Io { ref source, .. } if source.kind() == std::io::ErrorKind::NotFound) => {
                (0, false)
            }
            _ => (reservation.bytes(), true),
        };
        retention.committed = Some(bytes);
        drop(retention);
        (Some(bytes), warning)
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    match worker_release {
        Some(release) => {
            s::post_run_observed(&cancel, deadline, work, move || release.released(0)).await
        }
        None => s::post_run(&cancel, deadline, work).await,
    }
    .unwrap_or((None, true))
}
#[derive(Default)]
pub(super) struct EvidenceCleanup {
    pub(super) transcript_removed: bool,
    pub(super) transcript_kept: bool,
    pub(super) tout_kept: bool,
}
pub(super) async fn finish_evidence(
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
        move || finish_evidence_blocking(owner, budget, transcript, directory, tout, passed),
    )
    .await
    .unwrap_or(fallback)
}

// Shared by session-end cleanup and the joined persistent-session worker.
pub(super) fn finish_evidence_blocking(
    owner: crate::storage::job::JobOwner,
    budget: Arc<crate::storage::budget::JobBudget>,
    transcript: Option<u64>,
    directory: std::path::PathBuf,
    tout: Option<std::path::PathBuf>,
    passed: bool,
) -> EvidenceCleanup {
    #[cfg(test)]
    let delay = TRANSCRIPT_REMOVAL_DELAY
        .lock()
        .expect("removal delay")
        .clone()
        .filter(|delay| delay.directory == directory);
    #[cfg(test)]
    if let Some(delay) = &delay {
        delay.entered.cancel();
        std::thread::sleep(delay.duration);
    }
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
    #[cfg(test)]
    if let Some(delay) = delay {
        delay.finished.cancel();
    }
    result
}
// Path-scoped so concurrently running jobs cannot consume another test's fault.
#[cfg(test)]
pub(super) static TRANSCRIPT_REMOVAL_FAILURE: std::sync::Mutex<Option<std::path::PathBuf>> =
    std::sync::Mutex::new(None);

#[cfg(test)]
#[derive(Clone)]
pub(super) struct TranscriptRemovalDelay {
    pub(super) directory: std::path::PathBuf,
    pub(super) duration: Duration,
    pub(super) entered: s::CancelToken,
    pub(super) finished: s::CancelToken,
}
#[cfg(test)]
pub(super) static TRANSCRIPT_REMOVAL_DELAY: std::sync::Mutex<Option<TranscriptRemovalDelay>> =
    std::sync::Mutex::new(None);

fn confirmed_removal(guard: &crate::storage::WorkspaceGuard<'_>, path: &Path) -> bool {
    #[cfg(test)]
    if TRANSCRIPT_REMOVAL_FAILURE
        .lock()
        .expect("removal fault")
        .as_deref()
        == Some(path)
    {
        return false;
    }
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
    let mut runs: Vec<_> = executions
        .iter()
        .rev()
        .take_while(|e| e.plan.test.as_ref().is_some_and(|t| t == &test))
        .collect();
    runs.reverse();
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
            passes: None,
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
        let mut result = judging::finish_test(
            context,
            test,
            &executions[executions.len() - runs.len()..],
            comparator,
            config,
            roles,
            None,
        );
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
                name: None,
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
        .map(|e| judging::validation_result(e, profile))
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
                Some(c::StopCause::OwnLimit(c::OwnLimit::Memory)) => {
                    Some(r::JudgeReason::MemoryLimit)
                }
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
                        provenance: c::Provenance::Natural,
                        memory_limit: true,
                        ..
                    } if r == role => Some(r::JudgeReason::MemoryLimit),
                    F::RootExited {
                        role: r,
                        provenance: c::Provenance::Natural,
                        cpu_limit: Some(_),
                        ..
                    } if r == role => Some(r::JudgeReason::CpuTimeLimit),
                    F::RootExited {
                        role: r,
                        status: s::Termination::Exited { code },
                        provenance: c::Provenance::Natural,
                        ..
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
                        memory_limit: false,
                        cpu_limit: None,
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

fn run_directory(root: &Path, run: &RunId) -> std::path::PathBuf {
    run.as_str()
        .split('/')
        .fold(root.to_owned(), |p, c| p.join(c))
}

#[cfg(test)]
mod transcript_reservation_tests {
    #[test]
    fn transcript_release_converts_the_bound_to_exact_retained_bytes() {
        for bytes in [0, 1024, 4097, super::TRANSCRIPT_RESERVATION] {
            let budget = std::sync::Arc::new(crate::storage::budget::JobBudget::new(
                super::TRANSCRIPT_RESERVATION,
            ));
            let release = super::super::stress::RunRelease::default();
            let retention = super::TranscriptRetention {
                reservation: Some(budget.reserve(super::TRANSCRIPT_RESERVATION).unwrap()),
                release: Some(release.clone()),
                committed: Some(bytes),
            };
            assert_eq!(budget.usage().reserved, super::TRANSCRIPT_RESERVATION);
            assert_eq!(budget.usage().retained, 0);
            drop(retention);
            assert_eq!(budget.usage().reserved, 0);
            assert_eq!(budget.usage().retained, bytes);
            release.moved(bytes).unwrap();
            assert!(release.moved(1).is_err());
        }
    }

    #[test]
    fn recording_reserves_both_direction_caps_gap_markers_and_meta() {
        assert_eq!(
            super::TRANSCRIPT_RESERVATION,
            2 * (1024 * 1024 + (65_536 + 64 + 1) * 512) + 1024
        );
    }
}

#[path = "persistent_job.rs"]
mod persistent_job;
pub(super) use persistent_job::CasePlan;
