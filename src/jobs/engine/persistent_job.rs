//! Main-engine publication for one shared S and lazily admitted interactors.
use super::*;
use crate::supervisor::session::persistent as p;

pub(in crate::jobs::engine) struct CasePlan {
    pub validator: Option<PlannedExecution>,
    pub interactor: PlannedExecution,
}

struct CaseMember {
    plan: CasePlan,
    validator: Option<ExecutionReport>,
    member: Option<Member>,
    seed: r::SessionSeed,
    record: Option<Arc<ExecutionRecord>>,
    admitted: bool,
    original: Option<SeededTest>,
    transcript: Option<Reservation>,
    transcript_bytes: Option<u64>,
    transcript_warning: bool,
    // Reuse the early result in report order, including failed removals.
    cleanup: Option<EvidenceCleanup>,
    cleanup_task: Option<tokio::task::JoinHandle<EvidenceCleanup>>,
}

impl CaseMember {
    async fn join_cleanup(&mut self) -> bool {
        if let Some(task) = self.cleanup_task.take() {
            // Retain the conservative result if the worker panics. In particular,
            // never retry a failed removal or lose its warning at report assembly.
            self.cleanup = Some(
                task.await
                    .unwrap_or_else(|_| self.cleanup.take().expect("background cleanup fallback")),
            );
            true
        } else {
            false
        }
    }
}

struct PersistentPublication<'a, 'ctx, 'target> {
    context: &'a Context<'ctx>,
    target: &'a TargetState<'target>,
    config: &'a crate::config::CheckConfig,
    executor: &'a mut dyn Executor,
    persistence: &'a mut dyn Persistence,
    solution: RunId,
    session: u32,
    cases: Vec<CaseMember>,
    admission_closed: &'a mut bool,
}

impl connected::PersistentObserver for PersistentPublication<'_, '_, '_> {
    fn prepare_case<'a>(
        &'a mut self,
        position: usize,
        case: &'a mut p::SessionCase,
        judging: &'a mut SessionJudging,
        cancel: s::CancelToken,
    ) -> JobFuture<'a, Result<(), p::PreparationError>> {
        Box::pin(async move {
            // Only one passed predecessor may remain in flight. Join the older
            // removal under the driver's normal preparation supervision before
            // reserving for another case; cache its result in report order.
            if let Some(previous) = position.checked_sub(2) {
                if self.cases[previous].join_cleanup().await {
                    #[cfg(any(test, feature = "storage-test-hooks"))]
                    self.context
                        .phase_point(Point::PersistentEvidenceJoined(previous as u32));
                }
            }
            let total = self.cases.len() as u32;
            let item = &mut self.cases[position];
            // Validator work also stays under shared-S supervision. Its run
            // belongs to this test's range, before that test's interactor.
            if let Some(plan) = &item.plan.validator {
                // The driver cancels and settles this work if S fails or the
                // job is interrupted; an admitted validator is never dropped.
                #[cfg(any(test, feature = "storage-test-hooks"))]
                self.context.phase_point(Point::BeforeAdmission(plan.index));
                let validation = self
                    .context
                    .execute_inner(
                        plan.clone(),
                        self.target,
                        self.executor,
                        self.persistence,
                        false,
                        self.admission_closed,
                        &mut None,
                        Some(cancel.clone()),
                    )
                    .await;
                let valid = validation.result.class == Some(RunClass::ExitedZero);
                item.validator = Some(validation);
                if !valid {
                    return Err(
                        if item.validator.as_ref().is_some_and(|v| {
                            v.result.coverage.is_cancelled()
                                || v.result.class == Some(RunClass::Cancelled)
                        }) {
                            s::NotStarted::CancelledBeforeStart.into()
                        } else if item.validator.as_ref().is_some_and(|v| {
                            matches!(v.result.class, Some(RunClass::Infrastructure { .. }))
                        }) {
                            s::NotStarted::Setup(std::io::Error::other(
                                "persistent input validation could not run",
                            ))
                            .into()
                        } else {
                            p::PreparationError::Rejected
                        },
                    );
                }
            }
            if cancel.is_cancelled() {
                return Err(s::NotStarted::CancelledBeforeStart.into());
            }
            item.seed = item
                .original
                .as_ref()
                .filter(|o| o.verdict.is_some())
                .map_or_else(
                    || {
                        seed(
                            self.config
                                .interactive
                                .as_ref()
                                .expect("interactive")
                                .interactor
                                .seed
                                .as_ref()
                                .map_or(r::SeedMode::None, |v| v.value),
                        )
                    },
                    |o| Ok(o.seeds.interactor),
                )
                .map_err(|error| s::NotStarted::Setup(std::io::Error::other(error.to_string())))?;
            #[cfg(any(test, feature = "storage-test-hooks"))]
            self.context
                .phase_point(Point::BeforeAdmission(item.plan.interactor.index));
            let number = allocate(self.context, &item.plan.interactor)
                .ok_or(s::NotStarted::CancelledBeforeStart)?;
            // Preserve the committed identity throughout asynchronous setup,
            // including cancellation before its worker returns.
            item.member = Some(placeholder(item.plan.interactor.clone(), number));
            let member = self
                .context
                .prepare_member(
                    item.plan.interactor.clone(),
                    self.target,
                    number,
                    item.seed,
                    self.config,
                    self.executor,
                    None,
                    None,
                    Some((self.solution.clone(), None)),
                )
                .await;
            item.member = Some(member);
            let member = item.member.as_mut().expect("committed I identity");
            if let Some(spec) = member.spec.as_mut().map(Arc::make_mut) {
                spec.resolved.deadline.milliseconds.value = case
                    .budget
                    .interactor_wall_us(
                        self.config
                            .interactive
                            .as_ref()
                            .expect("interactive")
                            .interactor_allowance_ms
                            .value
                            * 1000,
                    )
                    .expect("planned interactor wall")
                    / 1000;
                spec.digest = Some(spec.spec_digest());
            }
            member.encoded_spec = member
                .spec
                .as_ref()
                .and_then(|spec| r::wire::encode_spec(&spec.wire_spec()).ok());
            if member.spec.is_some() && member.encoded_spec.is_none() {
                member.spec = None;
                member.failure = Some(StartFailure {
                    reason: NotStartedReason::SpecTooLarge,
                    api: None,
                    os_error: None,
                    invalid_limit: None,
                });
            }
            item.transcript = self.context.budget.reserve(TRANSCRIPT_RESERVATION).ok();
            if item.transcript.is_none() {
                member.resources = None;
            }
            #[cfg(any(test, feature = "storage-test-hooks"))]
            self.context
                .phase_point(Point::PersistentTranscriptReserved(position as u32));
            case.transcript = Some((
                run_directory(self.context.dir, &member.run).join("transcript"),
                self.session,
            ));
            let failure = prepare_failure(member);
            *self.admission_closed |= member.resources.is_none() || member.metadata.is_none();
            // Publish even a failed preparation: its committed run id, spec
            // and eventual NotStarted record remain inspectable.
            admit(
                self.context,
                member,
                self.persistence,
                Some((position as u32, total)),
            )
            .await;
            item.admitted = true;
            case.interactor = connected_program(member, self.context.dir);
            case.resources = member.resources.take();
            #[cfg(test)]
            {
                case.spawn_options = self
                    .executor
                    .session_options(&RunIdentity::Report(member.run.clone()));
            }
            judging.assets[0] = assets(self.context, member);
            match failure {
                Some(reason) => Err(reason.into()),
                None => Ok(()),
            }
        })
    }

    fn committed(&mut self, previous: Option<&mut connected::JudgedPersistentCase>) {
        if let Some(previous) = previous {
            if previous.result.verdict == r::SessionVerdict::Passed {
                let item = &mut self.cases[previous.position];
                let member = item.member.as_ref().expect("final I");
                #[cfg(any(test, feature = "storage-test-hooks"))]
                self.context
                    .phase_point(Point::PersistentEvidence(previous.position as u32));
                let owner = self.context.owner.clone();
                let budget = self.context.budget.clone();
                let bytes = item.transcript_bytes;
                let directory = run_directory(self.context.dir, &member.run).join("transcript");
                let tout = previous.tout.take();
                item.cleanup = Some(EvidenceCleanup {
                    transcript_kept: bytes.is_some(),
                    tout_kept: tout.is_some(),
                    ..EvidenceCleanup::default()
                });
                // Join the actual disk worker, without a timeout that could
                // transfer it beyond job end. Its owner holds the workspace lease.
                item.cleanup_task = Some(tokio::task::spawn_blocking(move || {
                    super::finish_evidence_blocking(owner, budget, bytes, directory, tout, true)
                }));
            }
        }
    }

    fn finalized<'a>(
        &'a mut self,
        position: usize,
        physical: &'a c::RunRecord,
    ) -> JobFuture<'a, ()> {
        Box::pin(async move {
            let item = &mut self.cases[position];
            let member = item.member.as_mut().expect("prepared I");
            let physical = record(member, physical);
            publish(self.context, member, physical.clone(), self.persistence).await;
            item.record = Some(physical);
            if let Some(reservation) = item.transcript.take() {
                let (bytes, warning) = settle_transcript(
                    self.context.owner.clone(),
                    reservation,
                    run_directory(self.context.dir, &member.run).join("transcript"),
                    None,
                    None,
                )
                .await;
                item.transcript_bytes = bytes;
                item.transcript_warning = warning;
            }
        })
    }
}

fn placeholder(plan: PlannedExecution, number: u32) -> Member {
    Member {
        iteration: None,
        encoded_spec: None,
        plan,
        spec: None,
        metadata: None,
        resources: None,
        failure: None,
        run: RunId(format!("r{number:05}")),
        writable: false,
    }
}

fn allocate(context: &Context<'_>, plan: &PlannedExecution) -> Option<u32> {
    let number = {
        let mut state = context.cancel.lock();
        if state.intent.is_some() {
            return None;
        }
        let number = state.next_run;
        state.next_run += 1;
        number
    };
    context
        .runs
        .borrow_mut()
        .insert(plan.index, RunId(format!("r{number:05}")));
    #[cfg(any(test, feature = "storage-test-hooks"))]
    context.phase_point(Point::AfterAdmission(plan.index));
    Some(number)
}

fn prepare_failure(member: &mut Member) -> Option<s::NotStarted> {
    if let Some(failure) = &member.failure {
        return Some(match failure.reason {
            NotStartedReason::CancelledBeforeStart => s::NotStarted::CancelledBeforeStart,
            NotStartedReason::Worker => s::NotStarted::Worker,
            _ => s::NotStarted::Setup(std::io::Error::other("session preparation failed")),
        });
    }
    if member.resources.is_none() || member.metadata.is_none() {
        member.failure = Some(StartFailure {
            reason: NotStartedReason::RetentionBudget,
            api: None,
            os_error: None,
            invalid_limit: None,
        });
        return Some(s::NotStarted::Setup(std::io::Error::other(
            "session retention refused",
        )));
    }
    if member.spec.is_none() {
        return Some(s::NotStarted::Setup(std::io::Error::other(
            "session specification unavailable",
        )));
    }
    None
}

async fn admit(
    context: &Context<'_>,
    member: &mut Member,
    persistence: &mut dyn Persistence,
    persistent: Option<(u32, u32)>,
) {
    let metadata = member.metadata.as_mut().and_then(|m| m.split(512 * 1024));
    persistence
        .enqueue(PendingArtifacts {
            finalized: false,
            run: member.run.clone(),
            execution: member.plan.index - context.cache_hits.get(),
            writable: member.writable && metadata.is_some(),
            spec: member.spec.clone(),
            record: None,
            metadata,
            owner: context.owner.clone(),
        })
        .await;
    context.events.offer(EventPayload::RunStarted {
        persistent,
        run: member.run.clone(),
        execution: member.plan.index - context.cache_hits.get(),
        stage: member.plan.stage,
        role: member.plan.role.clone(),
        digest: member.spec.as_ref().and_then(|s| s.digest),
    });
}

fn record(member: &mut Member, record: &c::RunRecord) -> Arc<ExecutionRecord> {
    Arc::new(match record {
        c::RunRecord::Started(root) => ExecutionRecord::Started(root.clone()),
        c::RunRecord::Transferred => ExecutionRecord::Transferred,
        c::RunRecord::NotStarted(failure) => {
            let reason =
                NotStartedReason::try_from(failure.kind).unwrap_or(NotStartedReason::Setup);
            ExecutionRecord::NotStarted(
                member
                    .failure
                    .take()
                    .filter(|f| f.reason == reason || reason == NotStartedReason::Setup)
                    .unwrap_or(StartFailure {
                        reason,
                        api: None,
                        os_error: Some(failure.code),
                        invalid_limit: None,
                    }),
            )
        }
    })
}

async fn publish(
    context: &Context<'_>,
    member: &mut Member,
    record: Arc<ExecutionRecord>,
    persistence: &mut dyn Persistence,
) {
    persistence
        .enqueue(PendingArtifacts {
            finalized: true,
            run: member.run.clone(),
            execution: member.plan.index - context.cache_hits.get(),
            writable: member.writable && member.metadata.is_some(),
            spec: member.spec.clone(),
            record: Some(record),
            metadata: member.metadata.take(),
            owner: context.owner.clone(),
        })
        .await;
}

fn connected_program(member: &Member, dir: &Path) -> s::ProgramSpec {
    let mut program = program(member, dir);
    program.stdin = s::StdinSpec::Connected;
    program.stdout = s::OutputSpec::Connected;
    program
}

fn assets(context: &Context<'_>, member: &Member) -> Vec<crate::jobs::roles::StagedFile> {
    let planned = crate::jobs::plan::RunLayout::new(context.dir, member.plan.index as usize).cwd;
    let cwd = run_directory(context.dir, &member.run).join("cwd");
    context
        .staged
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
                .fold(cwd.clone(), |p, c| p.join(c));
            file
        })
        .collect()
}

impl Context<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::jobs::engine) async fn persistent_tests(
        &self,
        solution: PlannedExecution,
        plans: Vec<CasePlan>,
        target: &TargetState<'_>,
        target_plan: &crate::config::TargetPlan,
        config: &crate::config::CheckConfig,
        executor: &mut dyn Executor,
        persistence: &mut dyn Persistence,
        admission_closed: &mut bool,
        skip: Option<SkipReason>,
        report_refused: bool,
        originals: &[SeededTest],
    ) -> (
        Vec<ExecutionReport>,
        Vec<TestReport>,
        r::PersistentSession,
        Vec<WireWarning>,
    ) {
        let Role::Session { session: index } = solution.role else {
            unreachable!("shared S plan")
        };
        let membership = plans
            .iter()
            .map(|p| p.interactor.test.as_ref().expect("test").id.to_string())
            .collect();
        let mut session = r::PersistentSession {
            index,
            solution: solution.index,
            tests: membership,
            ended_by: None,
            unconsumed: 0,
        };
        let number = skip.is_none().then(|| allocate(self, &solution)).flatten();
        let skip = skip.or_else(|| number.is_none().then_some(SkipReason::Cancelled));
        if let Some(reason) = skip {
            let mut executions = vec![skipped(solution, reason)];
            let mut tests = Vec::new();
            for plan in plans {
                let test = plan.interactor.test.as_ref().expect("test").clone();
                let first = plan
                    .validator
                    .as_ref()
                    .map_or(plan.interactor.index, |v| v.index);
                let count = 1 + u32::from(plan.validator.is_some());
                if let Some(validator) = plan.validator {
                    executions.push(skipped(validator, reason));
                }
                executions.push(skipped(plan.interactor, reason));
                let mut test = unstarted(test, first, count, reason);
                test.validation = validation(
                    &executions[executions.len() - count as usize..]
                        .iter()
                        .collect::<Vec<_>>(),
                    config
                        .validator
                        .as_ref()
                        .map_or(r::JudgeProfile::Simple, |v| v.profile.value),
                );
                attach_rerun(&mut test, originals.get(tests.len()));
                tests.push(test);
            }
            return (executions, tests, session, Vec::new());
        }
        let settings = config.interactive.as_ref().expect("persistent settings");
        let case_budget = p::CaseBudget {
            interactor_wall_us: self.judge_local_deadline_ms.map(|ms| {
                ms.saturating_add(settings.interactor_allowance_ms.value)
                    .saturating_mul(1000)
            }),
            wall_us: target_plan
                .run
                .deadline
                .milliseconds
                .value
                .checked_mul(1000)
                .expect("planned wall"),
            cpu_seconds: target_plan.run.limits.cpu_time.as_ref().map(|c| c.value),
            stdout_bytes: target_plan.run.stdout.bytes.value,
            stderr_bytes: target_plan.run.stderr.bytes.value,
        };
        let budgets = p::Budgets::repeated(
            case_budget,
            plans.len(),
            settings
                .interactor_allowance_ms
                .value
                .checked_mul(1000)
                .expect("planned allowance"),
        )
        .expect("checked persistent plan");
        let solution_seed = originals.first().map_or_else(
            || seed(settings.solution_seed.value),
            |o| Ok(o.seeds.solution),
        );
        let number = number.expect("admitted S identity");
        let first_i = number + 1 + u32::from(plans[0].validator.is_some());
        let mut member = self
            .prepare_member(
                solution,
                target,
                number,
                solution_seed
                    .as_ref()
                    .copied()
                    .unwrap_or(r::SessionSeed::None),
                config,
                executor,
                None,
                None,
                Some((RunId(format!("r{first_i:05}")), Some(budgets))),
            )
            .await;
        let solution_seed_failed = solution_seed.is_err();
        let solution_seed = solution_seed.unwrap_or(r::SessionSeed::None);
        let failure = prepare_failure(&mut member);
        *admission_closed |=
            report_refused || member.resources.is_none() || member.metadata.is_none();
        let creator = executor.session_creator();
        admit(self, &mut member, persistence, None).await;
        let judging: Vec<_> = plans
            .iter()
            .map(|plan| {
                let test = plan.interactor.test.as_ref().expect("test");
                Box::new(SessionJudging {
                    walker: self.cwd_walker.clone(),
                    tracking: None,
                    checking: r::InteractiveChecking::Interactor,
                    scoring: config.report_config().scoring,
                    input: test.input.path.clone(),
                    answer: match &test.answer {
                        FrozenAnswer::Present { path, .. } => Some(path.clone()),
                        FrozenAnswer::Absent => None,
                    },
                    checker: None,
                    owner: self.owner.clone(),
                    budget: self.budget.clone(),
                    cwd_bytes: self.cwd_bytes.unwrap_or(u64::MAX),
                    early_reader_close: false,
                    assets: [Vec::new(), Vec::new()],
                    arguments_prepared: true,
                    #[cfg(any(test, feature = "storage-test-hooks"))]
                    checker_cleanup: None,
                    #[cfg(any(test, feature = "storage-test-hooks"))]
                    before_checker: None,
                    #[cfg(test)]
                    directory_cancel: None,
                    #[cfg(test)]
                    staging_cancel: None,
                })
            })
            .collect();
        // Placeholders have valid connected topology, but no paths are created
        // until prepare_case replaces them under supervision.
        let cases = plans
            .iter()
            .map(|plan| {
                let mut interactor = connected_program(&member, self.dir);
                interactor.cwd =
                    crate::jobs::plan::RunLayout::new(self.dir, plan.interactor.index as usize).cwd;
                p::SessionCase {
                    transcript: None,
                    interactor,
                    resources: None,
                    budget: case_budget,
                    interactor_cap: 64 * 1024 * 1024,
                    spawn_options: s::SpawnOptions::default(),
                }
            })
            .collect();
        let mut publication = PersistentPublication {
            context: self,
            target,
            config,
            executor,
            persistence,
            solution: member.run.clone(),
            session: index,
            cases: plans
                .into_iter()
                .enumerate()
                .map(|(position, plan)| CaseMember {
                    plan,
                    validator: None,
                    member: None,
                    seed: r::SessionSeed::None,
                    record: None,
                    admitted: false,
                    original: originals.get(position).cloned(),
                    transcript: None,
                    transcript_bytes: None,
                    transcript_warning: false,
                    cleanup: None,
                    cleanup_task: None,
                })
                .collect(),
            admission_closed,
        };
        // The else branch runs only after the creator was checked to be present.
        #[allow(clippy::unnecessary_unwrap)]
        let mut judged =
            if failure.is_some() || report_refused || solution_seed_failed || creator.is_none() {
                let reason = failure.unwrap_or_else(|| {
                    if creator.is_none() {
                        s::NotStarted::Worker
                    } else {
                        s::NotStarted::Setup(std::io::Error::other(
                            "persistent session preparation failed",
                        ))
                    }
                });
                let mut lifecycle = p::Coordinator::new(publication.cases.len());
                if matches!(reason, s::NotStarted::CancelledBeforeStart) {
                    lifecycle.cancel();
                } else {
                    lifecycle.infrastructure();
                }
                lifecycle.finish().expect("unstarted session");
                Box::new(connected::JudgedPersistentSession {
                    execution: p::Outcome {
                        solution: Some(c::RunRecord::NotStarted(c::StartFailure::from_reason(
                            &reason,
                        ))),
                        cases: Vec::new(),
                        unstarted_interactor: None,
                        lifecycle,
                    },
                    cases: Vec::new(),
                })
            } else {
                let spec = p::Spec {
                    creator: creator.expect("checked creator"),
                    owner: Some(self.owner.clone()),
                    solution: connected_program(&member, self.dir),
                    resources: member.resources.take(),
                    cases,
                    interactor_allowance: Duration::from_millis(
                        settings.interactor_allowance_ms.value,
                    ),
                    peer_allowance: Duration::from_millis(settings.peer_allowance_ms.value),
                    idle: (settings.idle_ms.value != 0)
                        .then(|| Duration::from_millis(settings.idle_ms.value)),
                    queue_bytes: 64 * 1024,
                    queue_records: 64,
                    cancel: self.cancel.token(),
                    spawn_options: {
                        #[cfg(test)]
                        {
                            publication
                                .executor
                                .session_options(&RunIdentity::Report(member.run.clone()))
                        }
                        #[cfg(not(test))]
                        {
                            s::SpawnOptions::default()
                        }
                    },
                };
                connected::run_observed_persistent_session(spec, judging, Some(&mut publication))
                    .await
                    .expect("validated persistent configuration")
            };
        // Freeze pre-admission interruption evidence with the driver outcome;
        // later publication/cleanup waits must not revise a finished session.
        let cancelled_at_finish = self.cancel.token().is_cancelled();
        session.ended_by = judged
            .execution
            .lifecycle
            .ended_by()
            .map(|position| session.tests[position].clone());
        session.unconsumed = judged.execution.lifecycle.total_unconsumed();
        let solution_record = record(
            &mut member,
            judged
                .execution
                .solution
                .as_ref()
                .expect("nonempty session"),
        );
        publish(
            self,
            &mut member,
            solution_record.clone(),
            publication.persistence,
        )
        .await;
        let mut executions = vec![
            self.finish_member(
                member,
                solution_record,
                None,
                FinishEvidence {
                    notes: &[],
                    cwd_overflow: &[],
                    scratch_kept: &[],
                },
                c::Role::S,
                None,
                None,
            )
            .await,
        ];
        let mut tests = Vec::new();
        let mut warnings = Vec::new();
        let failed_before_first_case = judged.execution.cases.is_empty();
        for (position, mut item) in publication.cases.into_iter().enumerate() {
            // All outcomes (including cancellation, infrastructure and unstarted
            // members) reach this drain while self still holds the job owner.
            // Join before any per-case early continue, and reuse the cached result.
            if item.join_cleanup().await {
                #[cfg(any(test, feature = "storage-test-hooks"))]
                self.phase_point(Point::PersistentEvidenceJoined(position as u32));
            }
            let test = item.plan.interactor.test.as_ref().expect("test").clone();
            let first = item
                .plan
                .validator
                .as_ref()
                .map_or(item.plan.interactor.index, |v| v.index);
            let count = 1 + u32::from(item.plan.validator.is_some());
            if let Some(validator) = item.validator.take() {
                executions.push(validator);
            } else if let Some(plan) = item.plan.validator.take() {
                let reason = not_run_reason(&judged, position);
                executions.push(skipped(plan, reason));
            }
            let Some(mut member) = item.member.take() else {
                let reason = not_run_reason(&judged, position);
                let validator_failed = judged.execution.lifecycle.ended_by() == Some(position)
                    && judged.execution.lifecycle.end_reason() == Some(p::EndReason::SessionEnded)
                    && executions.last().is_some_and(|v| {
                        matches!(v.plan.role, Role::Validator { .. })
                            && v.plan.test.as_ref().is_some_and(|t| t.id == test.id)
                            && v.result.coverage == Coverage::Started
                            && v.result.class.as_ref().is_some_and(RunClass::diagnostic)
                    });
                executions.push(skipped(
                    item.plan.interactor,
                    if validator_failed {
                        SkipReason::InputNotValidated
                    } else {
                        reason
                    },
                ));
                let mut test = unstarted(test, first, count, reason);
                test.validation = validation(
                    &executions[executions.len() - count as usize..]
                        .iter()
                        .collect::<Vec<_>>(),
                    config
                        .validator
                        .as_ref()
                        .map_or(r::JudgeProfile::Simple, |v| v.profile.value),
                );
                let before_first = position == 0 && failed_before_first_case;
                let startup_infrastructure = before_first
                    && matches!(
                        executions[0].result.class,
                        Some(RunClass::Infrastructure { .. })
                    );
                if startup_infrastructure {
                    test.verdict = Some(r::TestVerdict::Infrastructure);
                } else if before_first && cancelled_at_finish {
                    test.verdict = Some(r::TestVerdict::Cancelled);
                } else if validator_failed {
                    test.verdict = Some(r::TestVerdict::CheckerFailed);
                } else if before_first {
                    test.verdict = Some(r::TestVerdict::Infrastructure);
                }
                if before_first {
                    session.ended_by = Some(test.frozen.id.to_string());
                }
                tests.push(test);
                continue;
            };
            // Preparation or interrupted physical publication can leave its
            // reservation here. Settle it exactly once, including unstarted cases.
            if let Some(reservation) = item.transcript.take() {
                let (bytes, warning) = settle_transcript(
                    self.owner.clone(),
                    reservation,
                    run_directory(self.dir, &member.run).join("transcript"),
                    None,
                    None,
                )
                .await;
                item.transcript_bytes = bytes;
                item.transcript_warning = warning;
            }
            let case = judged.execution.cases.get(position);
            let fallback_reason = if cancelled_at_finish {
                s::NotStarted::CancelledBeforeStart
            } else {
                s::NotStarted::Setup(std::io::Error::other(
                    "case admission closed during preparation",
                ))
            };
            let fallback = c::RunRecord::NotStarted(c::StartFailure::from_reason(&fallback_reason));
            let physical = case
                .map(|case| &case.interactor)
                .or(judged.execution.unstarted_interactor.as_ref())
                .unwrap_or(&fallback);
            let physical = match item.record.take() {
                Some(record) => record,
                None => {
                    let physical = record(&mut member, physical);
                    publish(self, &mut member, physical.clone(), publication.persistence).await;
                    physical
                }
            };
            let mut judged_case = judged.cases.get_mut(position);
            let evidence = judged_case
                .as_mut()
                .and_then(|c| c.interactor_evidence.take());
            let finish =
                judged_case
                    .as_deref()
                    .map(FinishEvidence::from)
                    .unwrap_or(FinishEvidence {
                        notes: &[],
                        cwd_overflow: &[],
                        scratch_kept: &[],
                    });
            executions.push(
                self.finish_member(member, physical, evidence, finish, c::Role::I, None, None)
                    .await,
            );
            if !item.admitted {
                let execution = executions.last_mut().expect("prepared I");
                if let Some(reference) = &mut execution.spec {
                    let error = if cancelled_at_finish {
                        PersistError::Cancelled
                    } else {
                        PersistError::WorkerUnavailable
                    };
                    reference.error = Some(error.clone());
                    warnings.push(WireWarning {
                        kind: WarningKind::Persist {
                            artefact: "spec",
                            run: execution.run.as_ref().expect("committed I").as_str().into(),
                            error,
                        },
                        message: "interactor spec publication was interrupted".into(),
                    });
                }
            }
            let interactor = executions.last().expect("published I");
            let Some(case) = case else {
                let mut test = unstarted(test, first, count, not_run_reason(&judged, position));
                if position == 0 && failed_before_first_case {
                    test.verdict = Some(if cancelled_at_finish {
                        r::TestVerdict::Cancelled
                    } else {
                        r::TestVerdict::Infrastructure
                    });
                    session.ended_by = Some(test.frozen.id.to_string());
                }
                tests.push(test);
                continue;
            };
            let judged_case = judged_case.expect("judged admitted case");
            let participation = r::PersistentParticipation {
                session: index,
                position: position as u32,
                unconsumed: case.unconsumed.unwrap_or(0),
                s_cpu_us: case.solution_cpu_us,
                s_wall_us: case.solution_wall.map(micros),
            };
            let projected = r::persistent_test_outcome(
                executions[0].result.class.as_ref(),
                test.id.as_str(),
                &judged_case.result,
                case.record.events(),
                &interactor.result,
                config.report_config().scoring,
            );
            let mut session_report = Box::new(r::Session {
                persistent: Some(participation),
                policy: r::SessionPolicy::InteractiveV7,
                checking: r::InteractiveChecking::Interactor,
                mode: r::InteractiveMode::Relay,
                verdict: judged_case.result.verdict.clone(),
                decided_by: r::persistent_case_decision(&judged_case.result, case.record.events()),
                facts: case.record.events().to_vec(),
                deadlines: r::SessionDeadlines {
                    solution_us: case_budget.wall_us,
                    interactor_us: case_budget
                        .interactor_wall_us(settings.interactor_allowance_ms.value * 1000)
                        .expect("planned interactor wall"),
                    session_us: budgets.session_us,
                    peer_allowance_us: settings.peer_allowance_ms.value * 1000,
                    idle_us: (settings.idle_ms.value != 0).then_some(settings.idle_ms.value * 1000),
                },
                directions: [
                    (&case.solution_to_interactor, r::SessionDirectionName::SToI),
                    (&case.interactor_to_solution, r::SessionDirectionName::IToS),
                ]
                .into_iter()
                .map(|(stats, name)| persistent_direction(stats.as_ref(), name))
                .collect(),
                transcript: case.transcript.report_format(
                    &format!(
                        "{}/transcript",
                        interactor.run.as_ref().expect("admitted I").as_str()
                    ),
                    3,
                ),
                seeds: r::SessionSeeds {
                    solution: solution_seed,
                    interactor: item.seed,
                },
                early_reader_close: false,
                sigpipe_normalised: false,
                timing: r::SessionTiming {
                    elapsed_us: case.solution_wall.map_or(0, micros),
                    solution_cpu_us: case.solution_cpu_us,
                    interactor_cpu_us: cpu(interactor),
                },
                idle: None,
            });
            let mut message = interactor
                .judge_evidence
                .as_ref()
                .and_then(|e| e.message.clone());
            if let Some(text) = &judged_case.result.message {
                message = Some(r::JudgeText::new(text.as_bytes(), 4096));
            }
            let judge = r::Judge {
                name: None,
                role: r::JudgeRole::Interactor,
                execution: interactor.plan.index,
                profile: r::JudgeProfile::Testlib,
                result: judge_result(&session_report, c::Role::I, r::JudgeProfile::Testlib),
                message,
                stderr: interactor.judge_stderr.clone(),
                report: interactor.judge_evidence.as_ref().map(|e| e.report.clone()),
            };
            let cleanup = match item.cleanup.take() {
                Some(cleanup) => cleanup,
                None => {
                    finish_evidence(
                        self.owner.clone(),
                        self.budget.clone(),
                        item.transcript_bytes,
                        run_directory(self.dir, interactor.run.as_ref().expect("admitted I"))
                            .join("transcript"),
                        projected
                            .verdict
                            .eq(&r::TestVerdict::Passed)
                            .then(|| judged_case.tout.take())
                            .flatten(),
                        projected.verdict == r::TestVerdict::Passed,
                    )
                    .await
                }
            };
            if cleanup.transcript_removed {
                session_report.transcript = r::SessionTranscript::Removed { format: None };
            }
            if cleanup.transcript_kept || item.transcript_warning {
                warnings.push(WireWarning {
                    kind: WarningKind::JudgeScratch {
                        run: interactor.run.as_ref().expect("admitted I").as_str().into(),
                        detail: r::JudgeScratchDetail::TranscriptKept,
                    },
                    message: "session transcript could not be removed or measured".into(),
                });
            }
            if cleanup.tout_kept {
                warnings.push(WireWarning {
                    kind: WarningKind::JudgeScratch {
                        run: interactor.run.as_ref().expect("admitted I").as_str().into(),
                        detail: r::JudgeScratchDetail::StagedCopyKept,
                    },
                    message: "extracted tout could not be removed".into(),
                });
            }
            tests.push(TestReport {
                passes: None,
                frozen: test,
                first_execution: first,
                execution_count: count,
                class: projected.class,
                check: None,
                verdict: Some(projected.verdict),
                output_file: None,
                score: projected.score,
                validation: validation(
                    &executions[executions.len() - count as usize..]
                        .iter()
                        .collect::<Vec<_>>(),
                    config
                        .validator
                        .as_ref()
                        .map_or(r::JudgeProfile::Simple, |v| v.profile.value),
                ),
                judges: vec![judge],
                session: Some(session_report),
                rerun: None,
            });
        }
        for (test, original) in tests.iter_mut().zip(originals) {
            attach_rerun(test, Some(original));
        }
        (executions, tests, session, warnings)
    }
}

fn not_run_reason(judged: &connected::JudgedPersistentSession, position: usize) -> SkipReason {
    match judged.not_run(position) {
        Some(r::TestVerdict::NotRun { reason }) => reason,
        _ => SkipReason::AdmissionClosed,
    }
}

fn unstarted(test: FrozenTest, first: u32, count: u32, reason: SkipReason) -> TestReport {
    TestReport {
        passes: None,
        frozen: test,
        first_execution: first,
        execution_count: count,
        class: None,
        check: None,
        verdict: Some(if reason == SkipReason::Cancelled {
            r::TestVerdict::Cancelled
        } else {
            r::TestVerdict::NotRun { reason }
        }),
        output_file: None,
        score: None,
        validation: None,
        judges: Vec::new(),
        session: None,
        rerun: None,
    }
}

fn persistent_direction(
    stats: Option<&c::RelayStatistics>,
    direction: r::SessionDirectionName,
) -> r::SessionDirection {
    r::SessionDirection {
        direction,
        read: Some(stats.map_or(0, |s| s.bytes_read)),
        forwarded: Some(stats.map_or(0, |s| s.bytes_forwarded)),
        discarded_over_cap: Some(stats.map_or(0, |s| s.discarded_over_cap)),
        delivery_incomplete: Some(stats.map_or(0, |s| s.delivery_incomplete.bytes)),
        unread: if stats.is_some_and(|s| {
            s.delivery_incomplete.unread_pipe_contents == c::UnreadPipeContents::KnownZero
        }) {
            r::SessionUnread::None
        } else {
            r::SessionUnread::Unknown
        },
        queue_bytes: 64 * 1024,
        queue_records: 64,
        end: if stats.is_some_and(|s| s.transitions.contains(&c::RelayState::SinkGone)) {
            r::SessionDirectionEnd::SinkGone
        } else if stats.is_some_and(|s| s.source_eof) {
            r::SessionDirectionEnd::Eof
        } else {
            r::SessionDirectionEnd::Teardown
        },
    }
}

fn attach_rerun(test: &mut TestReport, original: Option<&SeededTest>) {
    if let Some(original) = original {
        let mut rerun = original.rerun.clone();
        rerun.reproduced = test
            .session
            .as_ref()
            .map(|s| original.verdict.as_ref() == Some(&s.verdict));
        test.rerun = Some(rerun);
    }
}
