//! Invocation-only test throughput. Futures stay on the calling task.
use super::*;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use tokio::sync::Mutex;

#[derive(Default)]
pub(super) struct State {
    pub closed: Cell<bool>,
    pub releases: RefCell<BTreeMap<u32, Vec<stress::RunRelease>>>,
    done: Cell<u32>,
}

impl State {
    fn finished(&self, context: &Context<'_>, count: usize, total: u32) {
        self.done.set(self.done.get() + count as u32);
        context.events.offer(EventPayload::Progress {
            done: self.done.get(),
            total,
        });
    }

    async fn released(&self, first: u32, end: u32) {
        let releases: Vec<_> = {
            let mut runs = self.releases.borrow_mut();
            (first..end)
                .flat_map(|index| runs.remove(&index).unwrap_or_default())
                .collect()
        };
        for release in releases {
            release.wait().await;
        }
    }
}

// Production handles share the same FIFO creator and immutable spawn policy.
// Stateful injected executors retain their identity behind this local mutex.
struct GroupExecutor<'a, 'service> {
    shared: &'a Mutex<&'service mut dyn Executor>,
    handle: Option<Box<dyn Executor>>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    creator: Option<Arc<crate::supervisor::Creator>>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    options: crate::supervisor::SpawnOptions,
    #[cfg(test)]
    inline: bool,
}
impl Executor for GroupExecutor<'_, '_> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn session_creator(&self) -> Option<Arc<crate::supervisor::Creator>> {
        self.creator.clone()
    }
    #[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
    fn session_options(&self, run: &RunIdentity) -> crate::supervisor::SpawnOptions {
        if let Some(handle) = &self.handle {
            return handle.session_options(run);
        }
        self.shared
            .try_lock()
            .map_or_else(|_| self.options.clone(), |e| e.session_options(run))
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn playback_options(&self) -> crate::supervisor::SpawnOptions {
        self.options.clone()
    }
    #[cfg(test)]
    fn inline_judge(&self) -> bool {
        self.inline
    }
    fn prepare_run(
        &mut self,
        preparation: RunPreparation,
        cancel: crate::supervisor::CancelToken,
    ) -> JobFuture<'_, PreparedRun> {
        let shared = self.shared;
        if let Some(handle) = &mut self.handle {
            return handle.prepare_run(preparation, cancel);
        }
        Box::pin(async move { shared.lock().await.prepare_run(preparation, cancel).await })
    }
    fn finish_judge(
        &mut self,
        work: Box<dyn FnOnce() + Send>,
        deadline: tokio::time::Instant,
    ) -> JobFuture<'_, Result<(), report::RunNote>> {
        let shared = self.shared;
        if let Some(handle) = &mut self.handle {
            return handle.finish_judge(work, deadline);
        }
        Box::pin(async move { shared.lock().await.finish_judge(work, deadline).await })
    }
    fn execute(
        &mut self,
        spec: Arc<ExecutionSpec>,
        cancel: crate::supervisor::CancelToken,
        events: RunEvents,
        resources: RunResources,
    ) -> JobFuture<'_, ExecutionRecord> {
        let shared = self.shared;
        if let Some(handle) = &mut self.handle {
            return handle.execute(spec, cancel, events, resources);
        }
        Box::pin(async move {
            shared
                .lock()
                .await
                .execute(spec, cancel, events, resources)
                .await
        })
    }
}
struct GroupPersistence<'a, 'service>(&'a Mutex<&'service mut dyn Persistence>);
impl Persistence for GroupPersistence<'_, '_> {
    fn enqueue(&mut self, artifact: PendingArtifacts) -> JobFuture<'_, ()> {
        Box::pin(async move { self.0.lock().await.enqueue(artifact).await })
    }
    fn settle<'a>(
        &'a mut self,
        executions: &'a mut [ExecutionReport],
    ) -> JobFuture<'a, Vec<Warning>> {
        Box::pin(async move { self.0.lock().await.settle(executions).await })
    }
}

struct Group {
    executions: Vec<ExecutionReport>,
    test: Option<TestReport>,
    warnings: Vec<WireWarning>,
    refused: bool,
}
struct Flight<'a> {
    weight: usize,
    future: JobFuture<'a, Box<Group>>,
}

/// Only test items enter here: all builds have already used the unchanged loop.
#[allow(clippy::too_many_arguments)] // Borrow the existing job capabilities; none escape the calling task.
pub(super) async fn run(
    context: &Context<'_>,
    plan: Vec<PlannedExecution>,
    jobs: u8,
    target: &TargetState<'_>,
    executor: &mut dyn Executor,
    persistence: &mut dyn Persistence,
    ready: &ReadyExecutionJob<'_>,
    details: &mut ReportDetails,
    executions: &mut Vec<ExecutionReport>,
    tests: &mut Vec<TestReport>,
    comparator: &Comparator,
    judged: bool,
    builds_succeeded: bool,
    report_refused: bool,
    admission_closed: &mut bool,
    admission_closed_from_test: &mut Option<usize>,
    seeded: &[SeededTest],
    total: u32,
    #[cfg(any(target_os = "linux", target_os = "macos"))] interactive_config: Option<
        &crate::config::CheckConfig,
    >,
) {
    let state = context.parallel.as_ref().expect("parallel policy");
    state.closed.set(*admission_closed);
    state.done.set(executions.len() as u32);
    // A build's logical completion can precede its slot release too.
    if let Some(first) = plan.first() {
        state.released(0, first.index).await;
    }
    let mut groups: VecDeque<Vec<PlannedExecution>> = VecDeque::new();
    for item in plan {
        if let Some(group) = groups
            .back_mut()
            .filter(|g| g[0].test == item.test && !g.iter().any(|p| p.role == item.role))
        {
            group.push(item);
        } else {
            groups.push_back(vec![item]);
        }
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let creator = executor.session_creator();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let options = executor.playback_options();
    #[cfg(test)]
    let inline = executor.inline_judge();
    let handles: Vec<_> = (0..groups.len()).map(|_| executor.group_handle()).collect();
    let mut handles = handles.into_iter();
    let shared_executor = Mutex::new(executor);
    let shared_persistence = Mutex::new(persistence);
    let config = details
        .target
        .as_ref()
        .and_then(|t| t.check.as_ref())
        .cloned();
    let roles = &details.roles;
    let mut flights: BTreeMap<usize, Flight<'_>> = BTreeMap::new();
    let mut completed = BTreeMap::new();
    let mut next = 0;
    let mut commit = 0;
    let mut used = 0;
    let mut ordinal = tests.len();
    while let Some((index, group)) = poll_fn(|cx| {
        // Poll an admitted head once before considering the next head.
        // A heavy head cannot be bypassed by a later light group.
        loop {
            let mut finished = None;
            for (&index, flight) in &mut flights {
                if let Poll::Ready(group) = flight.future.as_mut().poll(cx) {
                    finished = Some((index, group));
                    break;
                }
            }
            if let Some((index, group)) = finished {
                let flight = flights.remove(&index).expect("finished group");
                used -= flight.weight;
                return Poll::Ready(Some((index, group)));
            }
            let Some(head) = groups.front() else {
                return if flights.is_empty() {
                    Poll::Ready(None)
                } else {
                    Poll::Pending
                };
            };
            let weight = if head
                .iter()
                .any(|p| matches!(p.role, Role::Interactor { .. }))
            {
                3
            } else {
                1
            };
            if flights.len() >= usize::from(jobs) || used + weight > 4 {
                return Poll::Pending;
            }
            let group = groups.pop_front().expect("head group");
            let group_ordinal = ordinal;
            ordinal += 1;
            let executor = GroupExecutor {
                shared: &shared_executor,
                handle: handles.next().expect("group handle"),
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                creator: creator.clone(),
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                options: options.clone(),
                #[cfg(test)]
                inline,
            };
            let closed = state.closed.get();
            flights.insert(
                next,
                Flight {
                    weight,
                    future: Box::pin(run_group(
                        context,
                        group,
                        target,
                        executor,
                        GroupPersistence(&shared_persistence),
                        ready,
                        comparator,
                        config.as_ref(),
                        roles,
                        judged,
                        builds_succeeded,
                        report_refused,
                        closed,
                        seeded.get(group_ordinal),
                        total,
                        #[cfg(any(target_os = "linux", target_os = "macos"))]
                        interactive_config,
                    )),
                },
            );
            next += 1;
            used += weight;
        }
    })
    .await
    {
        completed.insert(index, group);
        while let Some(group) = completed.remove(&commit) {
            let group = *group;
            if group.refused && admission_closed_from_test.is_none() {
                *admission_closed_from_test = Some(ordinal_for(ready, &group.executions) + 1);
            }
            executions.extend(group.executions);
            details.warnings.extend(group.warnings);
            if let Some(test) = group.test {
                if let Some(progress) = context
                    .progress
                    .as_ref()
                    .filter(|_| details.target.as_ref().is_none_or(|t| t.debug.is_none()))
                {
                    let display = if judged {
                        judging::display(
                            &test,
                            executions,
                            comparator,
                            ready.target.as_ref().expect("test target"),
                            config.as_ref().expect("check config"),
                            context.file_io,
                        )
                    } else {
                        plain_display(
                            &test,
                            executions,
                            comparator,
                            ready.target.as_ref().expect("test target"),
                            context.file_io,
                        )
                    };
                    // Seeded reruns exist only where sessions run.
                    #[cfg(any(target_os = "linux", target_os = "macos"))]
                    let suffix = seeded
                        .get(tests.len())
                        .map_or_else(String::new, |original| {
                            rerun_suffix(&test, original.verdict.as_ref())
                        });
                    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
                    let suffix = String::new();
                    progress.result(&format!(
                        "{}  {}{}",
                        test.frozen.id,
                        super::render_test_label(&display, &test, executions),
                        suffix
                    ));
                }
                tests.push(test);
            }
            commit += 1;
        }
    }
    *admission_closed = state.closed.get();
}

fn ordinal_for(ready: &ReadyExecutionJob<'_>, executions: &[ExecutionReport]) -> usize {
    let test = executions[0].plan.test.as_ref().expect("group test");
    ready
        .manifest
        .entries()
        .iter()
        .position(|t| t.id == test.id)
        .expect("catalog test")
}

#[allow(clippy::too_many_arguments)] // One test's immutable inputs and local service handles.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    allow(clippy::while_let_on_iterator)
)]
async fn run_group(
    context: &Context<'_>,
    plan: Vec<PlannedExecution>,
    target: &TargetState<'_>,
    mut executor: GroupExecutor<'_, '_>,
    mut persistence: GroupPersistence<'_, '_>,
    ready: &ReadyExecutionJob<'_>,
    comparator: &Comparator,
    config: Option<&report::CheckConfig>,
    roles: &[report::RoleReport],
    judged: bool,
    builds_succeeded: bool,
    report_refused: bool,
    initially_closed: bool,
    original: Option<&SeededTest>,
    total: u32,
    #[cfg(any(target_os = "linux", target_os = "macos"))] interactive_config: Option<
        &crate::config::CheckConfig,
    >,
) -> Box<Group> {
    let state = context.parallel.as_ref().expect("parallel state");
    let first = plan[0].index;
    let end = plan.last().expect("group").index + 1;
    let frozen = plan[0].test.as_ref().expect("group test").clone();
    let output_only = ready
        .target
        .as_ref()
        .is_some_and(|t| t.output_only.is_some());
    let submitted = ready
        .capture_report
        .as_ref()
        .and_then(|c| c.outputs.iter().find(|o| o.test == frozen.id));
    let capture_failure = ready.capture_report.as_ref().and_then(|c| {
        c.outputs
            .iter()
            .position(|o| matches!(o.state, report::SubmittedOutput::IoError { .. }))
    });
    let capture_closed = capture_failure.is_some_and(|failure| {
        ready
            .manifest
            .entries()
            .iter()
            .position(|t| t.id == frozen.id)
            .expect("test ordinal")
            >= failure
    });
    let mut closed = initially_closed || capture_closed;
    let mut executions = Vec::with_capacity(plan.len());
    #[allow(unused_mut)] // Connected sessions add warnings only on Unix.
    let mut warnings = Vec::new();
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let mut session = None;
    let mut plan = plan.into_iter();
    // Interactive sessions pull their interactor and checker from `plan`
    // inside the loop; that branch exists only on session platforms.
    while let Some(planned) = plan.next() {
        #[cfg(any(test, feature = "storage-test-hooks"))]
        context.phase_point(Point::BeforeAdmission(planned.index));
        let input_not_validated = judging::input_not_validated(&planned, &executions);
        let not_eligible = if output_only {
            matches!(planned.role, Role::Checker { .. })
                && submitted
                    .is_none_or(|o| !matches!(o.state, report::SubmittedOutput::Captured { .. }))
        } else {
            judging::checker_not_eligible(
                &planned,
                &executions,
                context.file_io.is_some_and(|io| io.output.is_some()),
            )
        };
        let earlier_retention_refusal = closed;
        let skip = if context.cancel.lock().intent.is_some() {
            Some(SkipReason::Cancelled)
        } else if planned.depends_on_build && !builds_succeeded {
            Some(SkipReason::BuildNotSucceeded)
        } else if closed {
            Some(SkipReason::AdmissionClosed)
        } else if input_not_validated {
            Some(SkipReason::InputNotValidated)
        } else if not_eligible {
            Some(SkipReason::NotEligible)
        } else {
            None
        };
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Some(interactive) = interactive_config
            .filter(|_| matches!(planned.role, Role::Test { .. } | Role::Pass { .. }))
        {
            let interactor = plan.next().expect("interactor");
            let checker = interactive
                .checker
                .as_ref()
                .map(|_| plan.next().expect("checker"));
            let mut members = if let Some(reason) = skip {
                let mut members = vec![skipped(planned, reason), skipped(interactor, reason)];
                if let Some(checker) = checker {
                    members.push(skipped(checker, reason));
                }
                members
            } else {
                let (members, result, notes) = Box::pin(context.connected_test(
                    planned,
                    interactor,
                    checker,
                    target,
                    interactive,
                    &mut executor,
                    &mut persistence,
                    &mut closed,
                    report_refused,
                    original.map(|v| &v.seeds),
                    None,
                ))
                .await;
                session = result;
                warnings.extend(notes);
                members
            };
            for member in &mut members {
                let not_eligible = matches!(member.plan.role, Role::Checker { .. })
                    && matches!(
                        member.result.coverage,
                        Coverage::Skipped {
                            reason: SkipReason::NotEligible
                        }
                    );
                validate(
                    context,
                    member,
                    builds_succeeded,
                    earlier_retention_refusal,
                    input_not_validated,
                    not_eligible,
                );
            }
            state.finished(context, members.len(), total);
            executions.extend(members);
            continue;
        }
        let mut execution = if let Some(reason) = skip {
            skipped(planned, reason)
        } else {
            Box::pin(context.execute(
                planned,
                target,
                &mut executor,
                &mut persistence,
                report_refused,
                &mut closed,
            ))
            .await
        };
        validate(
            context,
            &mut execution,
            builds_succeeded,
            earlier_retention_refusal,
            input_not_validated,
            not_eligible,
        );
        let index = execution.plan.index;
        executions.push(execution);
        state.finished(context, 1, total);
        // A light group owns one slot for its whole pipeline. Logical
        // finalization can leave writers in cleanup: its next validator,
        // pass, bridge or checker must not overlap that physical admission.
        state.released(index, index + 1).await;
    }
    let test = if output_only {
        None
    } else if let Some(interactive) = config.filter(|c| c.kind == report::CheckMode::Interactive) {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            Some(interactive_job::finish_test(
                context,
                frozen,
                &executions,
                comparator,
                interactive,
                roles,
                session,
            ))
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = interactive;
            None
        }
    } else if judged {
        Some(judging::finish_test(
            context,
            frozen,
            &executions,
            comparator,
            config.expect("judged config"),
            roles,
            None,
        ))
    } else {
        Some(plain_test(context, frozen, &executions[0], comparator))
    };
    let mut test = test;
    if let Some(test) = &mut test {
        if let Some(original) = original {
            let mut rerun = original.rerun.clone();
            rerun.reproduced = test
                .session
                .as_ref()
                .map(|s| original.verdict.as_ref() == Some(&s.verdict));
            test.rerun = Some(rerun);
        }
        if let Some(report::TestVerdict::InternalError { invariant }) = test.verdict {
            record_internal_at(
                context.cancel,
                invariant,
                InternalLocus::Test {
                    test: test.frozen.id.to_string(),
                },
                Some(first),
            );
        }
    }
    // A later group's refusal closes only groups which have not started.
    if closed && !initially_closed {
        state.closed.set(true);
    }
    state.released(first, end).await;
    Box::new(Group {
        executions,
        test,
        warnings,
        refused: closed && !initially_closed,
    })
}

fn validate(
    context: &Context<'_>,
    execution: &mut ExecutionReport,
    builds_succeeded: bool,
    earlier_retention_refusal: bool,
    input_not_validated: bool,
    not_eligible: bool,
) {
    execution.result = report::validate_execution(
        execution.result.clone(),
        &report::SkipConditions {
            job: JobKind::Test,
            depends_on_unsucceeded_build: execution.plan.depends_on_build && !builds_succeeded,
            earlier_retention_refusal,
            submit_not_succeeded: false,
            input_not_validated,
            not_eligible,
            keep_going: true,
            earlier_primary_failed: false,
            intent_before_admission: context.cancel.lock().intent.is_some(),
            after_test_hook: false,
            hooks_eligible: false,
        },
    );
    if let Some(invariant) = report::execution_invariant(&execution.result) {
        execution.result.invariant = Some(invariant);
        record_internal(
            context.cancel,
            invariant,
            InternalLocus::Execution {
                index: execution.plan.index,
            },
        );
    }
}

fn plain_test(
    context: &Context<'_>,
    test: crate::tests_store::FrozenTest,
    execution: &ExecutionReport,
    comparator: &Comparator,
) -> TestReport {
    let check = context.check(execution, &test.answer, comparator);
    let verdict = catch_unwind(AssertUnwindSafe(|| {
        #[cfg(any(test, feature = "storage-test-hooks"))]
        context.point(Point::BeforeTestVerdict(execution.plan.index));
        let _state = context.cancel.lock();
        report::test_verdict(&context.test_result(execution), &check)
    }))
    .unwrap_or(report::TestVerdict::InternalError {
        invariant: Invariant::TestCheck,
    });
    TestReport {
        passes: None,
        frozen: test,
        first_execution: execution.plan.index,
        execution_count: 1,
        class: context.test_result(execution).class,
        check: Some(check),
        verdict: Some(verdict),
        output_file: context.output_file(execution),
        score: None,
        validation: None,
        judges: Vec::new(),
        session: None,
        rerun: None,
    }
}

fn plain_display(
    test: &TestReport,
    executions: &[ExecutionReport],
    comparator: &Comparator,
    target: &crate::config::TargetPlan,
    file_io: Option<&report::FileIo>,
) -> report::DisplayLabel {
    let execution = &executions[test.first_execution as usize];
    let context = report::DisplayContext {
        output_file: file_io
            .and_then(|io| io.output.as_ref())
            .zip(test.output_file.as_ref())
            .map(|(name, output)| (name.as_str().into(), output.clone())),
        comparator: Some(report::comparator_token(comparator)),
        wall_deadline: execution.summary.as_ref().map(|s| s.deadline),
        measured_wall: execution.evidence.as_deref().and_then(|e| match e {
            ExecutionRecord::Started(root) => root.timing.wall,
            ExecutionRecord::NotStarted(_) | ExecutionRecord::Transferred => None,
        }),
        budgets: vec![
            (report::Stream::Stdout, target.run.stdout.bytes.value),
            (report::Stream::Stderr, target.run.stderr.bytes.value),
        ],
        cleanup_unverified: execution
            .summary
            .as_ref()
            .is_some_and(|s| s.notes.contains(&report::RunNote::CleanupUnverified)),
        ..report::DisplayContext::default().with_execution(execution.evidence.as_deref())
    };
    report::label(
        report::LabelSubject::Test {
            verdict: test.verdict.as_ref().expect("test verdict"),
            class: test.class.as_ref(),
            check: test.check.as_ref(),
        },
        &context,
    )
}
