//! One diagnostic role execution with ordinary job evidence and persistence.
#[cfg(any(target_os = "linux", target_os = "macos"))]
use super::*;

#[derive(Debug)]
pub(super) struct Request {
    pub source: Box<crate::storage::transcripts::Source>,
    pub eager: bool,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[allow(clippy::too_many_arguments)] // Job admission capabilities and immutable playback policy.
pub(super) async fn execute(
    creator: Option<Arc<crate::supervisor::Creator>>,
    options: crate::supervisor::SpawnOptions,
    spec: Arc<ExecutionSpec>,
    cancel: crate::supervisor::CancelToken,
    events: RunEvents,
    mut resources: RunResources,
    source: Arc<crate::supervisor::session::playback::VerifiedTranscript>,
    eager: bool,
    budget: Arc<JobBudget>,
) -> (ExecutionRecord, PlaybackObservation) {
    use crate::supervisor::{self as s, session as c};
    let Some(creator) = creator else {
        return (
            ExecutionRecord::NotStarted(StartFailure {
                reason: NotStartedReason::Unsupported,
                api: None,
                os_error: None,
                invalid_limit: None,
            }),
            PlaybackObservation {
                diagnostic: None,
                s_bytes: 0,
                i_bytes: 0,
                transcript: report::SessionTranscript::Unavailable { format: None },
            },
        );
    };
    let owner = resources._owner.clone();
    let retained = resources.retained_counter();
    #[cfg(target_os = "linux")]
    let marker = resources.cgroup_marker.take();
    #[cfg(target_os = "macos")]
    let _ = &mut resources;
    let mut held = c::SessionResources::new(resources, retained);
    #[cfg(target_os = "linux")]
    {
        held.cgroup_marker = marker;
    }
    #[cfg(target_os = "macos")]
    let _ = &mut held;
    let output = s::EventSender::forwarding(move |stream, bytes| events.output(stream, bytes));
    let outcome = c::playback::run_playback(Box::new(c::playback::PlaybackSpec {
        creator,
        program: interactive_job::program_spec(&spec),
        resources: held,
        owner,
        budget,
        source,
        eager,
        transcript: spec.directory.join("transcript"),
        wall_deadline: Duration::from_millis(spec.resolved.deadline.milliseconds.value),
        cancel,
        events: Some(output),
        spawn_options: options,
        transcript_test: Default::default(),
    }))
    .await;
    let observation = PlaybackObservation {
        diagnostic: outcome.diagnostic,
        s_bytes: outcome.s_bytes,
        i_bytes: outcome.i_bytes,
        transcript: outcome
            .transcript
            .report(&format!("{}/transcript", spec.run.as_str())),
    };
    let record = match outcome.execution {
        c::RunRecord::Transferred => ExecutionRecord::Transferred,
        c::RunRecord::NotStarted(failure) => ExecutionRecord::NotStarted(StartFailure {
            reason: NotStartedReason::try_from(failure.kind).unwrap_or(NotStartedReason::Setup),
            api: None,
            os_error: Some(failure.code),
            invalid_limit: None,
        }),
        c::RunRecord::Started(mut root) => {
            if outcome.transport_error.is_some() {
                // The feeder is a managed transport worker. Preserve stdout's
                // actual capture evidence instead of inventing a pipe-read loss.
                root.errors.push(s::SupervisorError::Worker);
            }
            ExecutionRecord::Started(root)
        }
    };
    (record, observation)
}

/// Legacy failure bundles preserve the APPES bytes and both raw root exits.
/// Reuse the ordinary judge table to recover their recorded judge outcome.
pub(crate) fn recorded_interactor_result(
    termination: crate::supervisor::Termination,
    appes: Option<&[u8]>,
    scoring: crate::report::Scoring,
    recorded_class: Option<&str>,
) -> Option<crate::report::JudgeResult> {
    use crate::report as r;
    use crate::supervisor::Termination as T;
    let class = match termination {
        T::Exited { code: 0 } => r::RunClass::ExitedZero,
        T::Exited { code } => r::RunClass::NonzeroExit { code },
        T::Signalled {
            signal,
            core_dumped,
        } => r::RunClass::Signal {
            signal,
            core_dumped,
        },
        T::Unknown => return None,
    };
    let class = match recorded_class {
        Some("wall_deadline") => r::RunClass::WallDeadline,
        Some("memory_limit") => r::RunClass::MemoryLimit,
        Some("cpu_time_limit") => r::RunClass::CpuTimeLimit,
        Some("output_budget") => r::RunClass::OutputBudget {
            streams: r::BudgetStreams {
                stdout: true,
                stderr: false,
                output_file: false,
            },
        },
        _ => class,
    };
    super::judging::own_result(
        &r::JudgeInput {
            execution: r::ExecutionResult {
                coverage: r::Coverage::Started,
                class: Some(class),
                invariant: None,
            },
            profile: r::JudgeProfile::Testlib,
            cleanup_unverified: false,
            read: appes.map_or(r::JudgeRead::Invalid(r::JudgeReason::ReportMissing), |b| {
                super::testlib::parse(b, scoring).0
            }),
        },
        scoring,
    )
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn configure_interactor(
    stage: &mut crate::exec::ResolvedStage,
    directory: &std::path::Path,
    i: &crate::storage::transcripts::InteractorSource,
) {
    use crate::report::{JudgeProfile, SeedMode};
    let settings = i.settings.as_ref().expect("current interactor settings");
    let cwd = directory.join("cwd");
    stage.cwd = cwd.clone();
    stage.shared_cwd = false;
    stage.stdout.bytes.value = 64 * 1024 * 1024;
    stage.stdout.policy = crate::config::CapPolicy::Kill;
    stage.stderr.bytes.value = 64 * 1024;
    stage.stderr.policy = crate::config::CapPolicy::Discard;
    let args = match &mut stage.command {
        crate::exec::ResolvedCommand::Argv { args, .. }
        | crate::exec::ResolvedCommand::Shell { args, .. } => args,
    };
    args.extend([
        cwd.join("input").into(),
        cwd.join("tout").into(),
        cwd.join("answer").into(),
    ]);
    if settings.profile.value == JudgeProfile::Testlib {
        args.extend([cwd.join("report").into(), "-appes".into()]);
    }
    stage
        .environment
        .retain(|(name, _)| name != "CPF_SEED_SOLUTION" && name != "CPF_SEED_INTERACTOR");
    if let Some(value) = i.seed {
        match settings.seed.as_ref().map_or(SeedMode::None, |s| s.value) {
            SeedMode::Argv => args.push(value.to_string().into()),
            SeedMode::Env => stage
                .environment
                .push(("CPF_SEED_INTERACTOR".into(), value.to_string().into())),
            SeedMode::None => {}
        }
    }
}
