use super::super::records::{StageManifest, relative};
use super::*;
use crate::cli::SubmitArgs;
use crate::config::{LoadedConfig, Platform, TargetPlan};
use crate::exec::{self, Context, InvocationDirs, ProblemBinding};
use crate::exit::ExitCode;
use crate::jobs::engine::{
    CommandKind, Engine, Iteration, JobRequest, NoHooks, Recipe, ReportPresentation, Role,
    SupervisorExecutor,
};
use crate::storage::admission::register_job;
use crate::storage::inputs::CapturedSource;
use crate::storage::prune::PrunePolicy;
use crate::transport::{self, MachineArgs, MachineMode};

#[allow(clippy::too_many_arguments)] // Frozen preflight context and optional artifact plan.
pub(crate) fn run(
    args: &SubmitArgs,
    selected: &Selected,
    target: &TargetPlan,
    submit: &SubmitPlan,
    loaded: &LoadedConfig,
    stages: super::super::StagePreflight,
    artifact: Option<artifact::Plan>,
    requested: bool,
    refusal: &mut crate::report::wire::Refusal,
) -> Result<ExitCode, Error> {
    let machine = MachineArgs {
        json: args.json,
        events: args.events.then_some(None),
    };
    let mode = machine.mode();
    let mut delivery = Some(machine.prepare(crate::report::JobKind::Submit)?);
    let cancel = CancelState::new();
    let signals = crate::cancel_signals::CancelSignals::install(cancel.clone())
        .map_err(|e| Error::Infrastructure(e.to_string()))?;
    let retention = loaded.retention().map_err(super::super::config_error)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Error::Infrastructure(e.to_string()))?;
    storage::crash::barrier("submit.after_preflight");
    let (baseline, submit_stage, probe_stage) = stages;
    let lock = WorkspaceLock::new(&selected.root)?;
    let registered = register_job(
        lock.acquire("submit-prep")?,
        PrunePolicy::new(retention.keep_jobs.value, retention.workspace_bytes.value),
        retention.job_bytes.value,
        std::time::SystemTime::now(),
    )
    .map_err(|e| Error::Workspace(e.to_string()))?;
    refusal.job = Some(crate::jobs::engine::JobIdentity {
        id: registered.id.clone(),
        dir: registered.dir.clone(),
        sequence: registered.sequence.clone(),
        kind: crate::report::JobKind::Submit,
    });
    refusal.timing.started_at = registered.started_at;
    let outputs = if target.output_only.is_some() {
        storage::outputs::submission(
            &selected.dir,
            target,
            &registered.dir.join("inputs").join("outputs"),
            Some(&registered.budget),
        )?
    } else {
        Vec::new()
    };
    let store = crate::tests_store::TestStore::new(selected.dir.clone());
    let frozen = if let Some(artifact) = &artifact {
        if let Some(check) = loaded.judging().map_err(super::super::config_error)? {
            registered
                .inputs()
                .freeze_judged(&store, &artifact.tests, target, check, &selected.dir)
        } else {
            registered.inputs().freeze(
                &store,
                &artifact.tests,
                &CapturedSource::from_target(target),
                &selected.dir,
            )
        }
    } else {
        registered
            .inputs()
            .freeze_sources(&CapturedSource::from_target(target), &selected.dir)
    }
    .map_err(|e| Error::Workspace(e.to_string()))?;
    let mut inputs: Vec<_> = frozen
        .sources()
        .files()
        .iter()
        .map(|file| File {
            path: file.problem_path.components().join("/"),
            bytes: file.len,
            sha256: digest_hex(&file.sha256),
        })
        .collect();
    for output in &outputs {
        if let crate::report::SubmittedOutput::Captured { bytes, sha256, .. } = &output.state {
            inputs.push(File {
                path: output.path.clone(),
                bytes: *bytes,
                sha256: digest_hex(sha256),
            });
        }
    }
    let index = usize::from(submit.version.is_some());
    let context = super::super::stage_context(
        target,
        submit,
        selected,
        args,
        &registered.dir,
        registered.dir.join(format!("r{index:05}")).join("cwd"),
    )?;
    let prepared = exec::prepare(&submit.stage, &context, &baseline, Platform::host(), &[])
        .map_err(super::super::config_error)?;
    let check = crate::jobs::guard::check_capture(
        &submit.stage,
        &crate::build::ExpandedArguments::from_command(&prepared.command),
        &prepared.cwd,
        &selected.root,
        &registered.dir,
        Platform::host(),
    )
    .map_err(super::super::config_error)?;
    let submit_stage = bind(submit_stage, prepared);
    let program = submit_stage
        .launch_command(Platform::host())
        .map_err(super::super::config_error)?
        .program;
    let identity = selected.identity.to_string();
    let problem = ProblemBinding {
        dir: selected.dir.clone(),
        id: identity.clone(),
    };
    let mut iterations = Vec::new();
    let mut probe_program = None;
    if let Some(probe) = &submit.version {
        let context = Context::submit_probe(
            probe,
            InvocationDirs {
                run_cwd: registered.dir.join("r00000").join("cwd"),
                problem: Some(problem.clone()),
                workspace: Some(selected.root.clone()),
            },
        );
        let stage = bind(
            probe_stage.expect("phase-3 probe"),
            exec::prepare(&probe.stage, &context, &baseline, Platform::host(), &[])
                .map_err(super::super::config_error)?,
        );
        probe_program = Some(
            stage
                .launch_command(Platform::host())
                .map_err(super::super::config_error)?
                .program,
        );
        iterations.push(iteration(Role::SubmitProbe, stage));
    }
    iterations.push(iteration(Role::Submit, submit_stage));
    let file_io = if artifact.is_some() {
        loaded
            .file_io()
            .map_err(super::super::config_error)?
            .map(|io| io.value)
    } else {
        None
    };
    let presentation = ReportPresentation {
        problem_name: selected.identity.name().to_string(),
        problem_kind: loaded
            .problem_kind()
            .map_err(super::super::config_error)?
            .into(),
        target_name: Some("solution".into()),
        published_limits: target.judge_limits.as_ref().map(|p| {
            (
                p.time_ms.and_then(|n| u32::try_from(n).ok()),
                p.memory_bytes,
            )
        }),
    };
    let mut ready: crate::jobs::ReadyExecutionJob<'_> = if let Some(artifact) = &artifact {
        let ready = Box::new(
            crate::jobs::prepare_submit_job(
                registered,
                frozen,
                target,
                crate::jobs::PrepareJobInputs {
                    workspace_root: selected.root.clone(),
                    problem,
                    report: presentation,
                    baseline: baseline.clone(),
                    platform: Platform::host(),
                    build_bytes: retention.build_bytes.value,
                    judge_options: crate::jobs::plan::JudgeOptions {
                        hooks: 0,
                        output_file: file_io.as_ref().is_some_and(|io| io.output.is_some()),
                    },
                    probe: &exec::NativeProbe,
                },
                &artifact.external.path,
                iterations.len(),
                &check,
            )
            .map_err(|e| Error::Workspace(e.to_string()))?,
        );
        (*ready).into()
    } else {
        let mut ready = crate::jobs::prepare_command_job(
            registered,
            selected.root.clone(),
            Some((
                problem,
                ReportPresentation {
                    problem_name: selected.identity.name().to_string(),
                    problem_kind: loaded
                        .problem_kind()
                        .map_err(super::super::config_error)?
                        .into(),
                    target_name: Some("solution".into()),
                    published_limits: target.judge_limits.as_ref().map(|p| {
                        (
                            p.time_ms.and_then(|n| u32::try_from(n).ok()),
                            p.memory_bytes,
                        )
                    }),
                },
            )),
            &[],
        )
        .map_err(|e| Error::Workspace(e.to_string()))?;
        ready.target = Some(target.clone());
        let mut capture = crate::jobs::engine::CaptureReport::from_sources(
            check.clone(),
            frozen.sources().files(),
        );
        let source_paths = |role| {
            frozen
                .sources()
                .files()
                .iter()
                .filter(|f| f.role == role)
                .map(|f| f.problem_path.components().iter().collect::<PathBuf>())
                .collect::<Vec<_>>()
        };
        capture.outputs = outputs.clone();
        capture.bytes += outputs
            .iter()
            .filter_map(|o| match o.state {
                crate::report::SubmittedOutput::Captured { bytes, .. } => Some(bytes),
                _ => None,
            })
            .sum::<u64>();
        let bytes = crate::report::wire::encode_capture_manifest(
            transport::platform(),
            &ready.id,
            &check,
            &source_paths(storage::inputs::SourceRole::Source),
            &source_paths(storage::inputs::SourceRole::Support),
            &capture.lists_sha256,
            &[],
            &outputs,
        )
        .map_err(|e| Error::Internal(e.to_string()))?;
        let mut reservation = ready
            .budget
            .reserve(2 * bytes.len() as u64)
            .map_err(|e| Error::Workspace(e.to_string()))?;
        let guard = WorkspaceGuard::leased(&ready.owner);
        // Empty file sets (and source-free program stages) still publish a
        // capture manifest; no file copy may have created its parent yet.
        guard.create_dir_all(ready.dir.join("inputs"))?;
        let capture_path = ready.dir.join("inputs").join("capture.json");
        let published = storage::publish_file_noclobber(&guard, &capture_path, &bytes);
        crate::jobs::persist::account(&mut reservation, bytes.len() as u64, &published);
        ready
            .prune_report
            .publications
            .push((capture_path, published?));
        capture.manifest = Some("inputs/capture.json".into());
        ready.capture_report = Some(capture);
        drop(guard);
        ready
    };
    let mut policy = crate::config::cache::Policy::from_config(loaded.merged());
    policy.enabled = args.cache.enabled(policy.enabled);
    ready.cache_policy = policy;
    let guard = WorkspaceGuard::leased(&ready.owner);
    let out = ready.dir.join("submit").join("out");
    guard.create_dir_all(&out)?;
    for output in &outputs {
        let crate::report::SubmittedOutput::Captured {
            path,
            bytes,
            sha256,
        } = &output.state
        else {
            unreachable!("complete submission")
        };
        let source = storage::outputs::relative(&ready.dir, path);
        let destination = storage::outputs::relative(&out, &output.path);
        guard.create_dir_all(destination.parent().expect("output parent"))?;
        copy_output(&ready, &source, &destination, *bytes, sha256)?;
    }
    let primary = if uses(&submit.stage, Placeholder::SubmitFile) {
        let solutions: Vec<_> = target
            .sources
            .iter()
            .filter(|source| {
                target
                    .solution_files
                    .iter()
                    .any(|file| super::super::same_path(&file.value, &source.value))
            })
            .collect();
        let path = solutions
            .first()
            .expect("phase-3 primary source")
            .value
            .components()
            .join("/");
        guard.create_dir_all(relative(&out, &path).parent().expect("primary parent"))?;
        Some(path)
    } else {
        None
    };
    drop(guard);
    let judge = if uses(&submit.stage, Placeholder::Judge) {
        args.judge
            .clone()
            .or_else(|| submit.judge.as_ref().map(|j| j.value.clone()))
            .or_else(|| {
                identity
                    .split_once(':')
                    .filter(|(s, _)| *s != "local")
                    .map(|(s, _)| s.to_owned())
            })
    } else {
        None
    };
    let (id, created_at) = version_id()?;
    let mut warnings = Vec::new();
    if submit.version.is_none() {
        warnings.push(WireWarning {
            kind: WarningKind::ToolUnpinned,
            message: "submission tool has no version probe".into(),
        });
    }
    ready.cwd_bytes = Some(retention.cwd_bytes.value);
    let tested = artifact.is_some();
    let state = Box::new(State {
        report: Submission {
            files_pattern: target.output_only.clone(),
            tested: false,
            test_check: artifact.as_ref().map(|a| a.check.clone()),
            external_dir: None,
            id: None,
            publication: Publication::NotAttempted {
                reason: "not_eligible",
            },
            preparation: Preparation::NotReached,
            path: None,
            primary: None,
            files: Vec::new(),
            inputs_sha256: if let Some(pattern) = &target.output_only {
                storage::outputs::fingerprint(pattern, target.run.stdout.bytes.value, &outputs)
                    .expect("complete submission")
            } else {
                inputs_digest(&inputs)
            },
            tool_version: submit.version.is_none().then_some(ToolVersion::Unpinned),
            judge: judge.clone(),
            submit_url: super::super::submit_url(
                &identity,
                super::super::problem_url(&selected.dir).as_deref(),
            ),
            clipboard: if requested {
                Clipboard::Skipped("not_published")
            } else {
                Clipboard::NotRequested
            },
        },
        warnings,
        link: loaded
            .submit_settings()
            .map_err(|error| Error::Config(error.to_string()))?
            .link
            .value
            .then(|| selected.dir.clone()),
        manifest: Manifest {
            files_pattern: target.output_only.clone(),
            mapping: outputs.clone(),
            mapping_cap: target.run.stdout.bytes.value,
            id,
            problem: identity,
            created_at,
            language: target.language.value.clone(),
            files: Vec::new(),
            stage: Some(Box::new(StageManifest {
                // Reserve the maximal fixed-width test evidence at selection.
                test: tested.then(|| super::super::records::ArtifactTest {
                    verdict: "scored",
                    tests: 10_000,
                    score: Some("9".repeat(32)),
                }),
                profile: target.profile.as_ref().map(|p| p.value.clone()),
                job: ready.id.to_string(),
                judge,
                program,
                spec_sha256: "0".repeat(64),
                version: "unpinned".into(),
                probe_program,
                inputs,
                solutions: target
                    .solution_files
                    .iter()
                    .map(|f| f.value.components().join("/"))
                    .collect(),
                primary,
            })),
        },
        plan: submit.clone(),
        out,
        parent: selected
            .root
            .join(".cpforge")
            .join("submit")
            .join(selected.identity.name().as_str()),
        requested,
        probe_succeeded: submit.version.is_none(),
        infrastructure: false,
        cancelled: false,
        artifact,
        sources: target
            .sources
            .iter()
            .map(|s| s.value.components().join("/"))
            .collect(),
    });
    let (mut executor, credit) = SupervisorExecutor::start_job()
        .map_err(|e| Error::Infrastructure(format!("creation worker: {e:?}")))?;
    let mut persistence = crate::jobs::persist::JobPersistence::for_execution(&ready, Some(credit))
        .map_err(|e| Error::Infrastructure(e.to_string()))?;
    let request = if tested {
        JobRequest::Test {
            comparator: target.compare.value.clone(),
        }
    } else {
        JobRequest::Iterations {
            kind: CommandKind::Submit,
            iterations: std::mem::take(&mut iterations),
            needs_build: false,
            keep_going: true,
        }
    };
    let engine = Engine::with_cancellation(ready, request, cancel)
        .map_err(super::super::config_error)?
        .file_io(file_io)
        .map_err(super::super::config_error)?
        .submission(state, iterations)
        .map_err(super::super::config_error)?;
    let events = if let MachineMode::Events { output } = mode {
        Some(delivery.take().expect("delivery").start_events(
            engine.events().subscribe().expect("subscriber"),
            crate::report::JobKind::Submit,
            output,
        )?)
    } else {
        None
    };
    let report = runtime.block_on(Box::pin(engine.run(
        &mut executor,
        &mut persistence,
        &mut NoHooks,
    )));
    crate::process::freeze_report();
    let delivered = if let Some(events) = events {
        events.finish()
    } else if mode == MachineMode::Json {
        delivery.as_mut().expect("delivery").report(&report)
    } else {
        Ok(())
    };
    for line in crate::job_command::cache_summary(&report) {
        crate::stderrln!("{line}");
    }
    let submission = report
        .data()
        .details
        .submission
        .as_ref()
        .expect("submission evidence");
    if let Some(id) = &submission.id {
        crate::stderrln!(
            "Prepared {} (submission tool, {}; version {id})",
            selected.identity,
            if submission.tested {
                "tested"
            } else {
                "untested"
            }
        );
    }
    if let Some(path) = &submission.path {
        let published = matches!(submission.publication, Publication::Published { .. });
        // Before publication, path names out/ or a staging files/ directory,
        // even when a primary has already been selected.
        let primary = if published {
            submission.primary.as_deref()
        } else {
            None
        };
        if published {
            crate::stderrln!(
                "{}",
                crate::submit::primary_file_line(path, primary, &submission.files)
            );
        } else {
            crate::stderrln!("rejected file: {}", crate::human::path(path));
        }
        if published {
            for line in crate::submit::other_file_lines(
                path,
                submission.primary.as_deref(),
                &submission.files,
            ) {
                crate::stderrln!("{line}");
            }
        }
    }
    if let Some(url) = &submission.submit_url {
        crate::stderrln!("submit: {url}");
    }
    if submission.id.is_none() {
        for line in crate::job_command::source_diagnostics(&report, failure_lines(&report, submit))
        {
            crate::stderrln!("{line}");
        }
    }
    for line in crate::job_command::final_warnings(&report) {
        if line.contains("submission tool has no version probe") {
            continue;
        }
        crate::stderrln!("{line}");
    }
    if let Err(error) = &delivered {
        crate::stderrln!("cpf: error: {error}");
    }
    Ok(signals.finish(transport::delivered_status(&report, mode, &delivered)))
}

fn iteration(role: Role, stage: Box<exec::ResolvedStage>) -> Iteration {
    Iteration {
        role,
        recipe: Recipe::Resolved(stage),
        stdin: None,
        depends_on_build: false,
    }
}

/// Re-expand job-dependent arguments and cwd while retaining phase-3 program
/// selection and its audit record. This performs no filesystem lookup.
fn bind(
    mut stage: Box<exec::ResolvedStage>,
    prepared: exec::PreparedStage,
) -> Box<exec::ResolvedStage> {
    let args = match prepared.command {
        exec::PreparedCommand::Argv { args, .. } | exec::PreparedCommand::Shell { args, .. } => {
            args
        }
    };
    match &mut stage.command {
        exec::ResolvedCommand::Argv { args: bound, .. }
        | exec::ResolvedCommand::Shell { args: bound, .. } => *bound = args,
    }
    stage.set_cwd(prepared.cwd, Platform::host());
    stage
}

fn digest_hex(bytes: &[u8; 32]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(64);
    for byte in bytes {
        write!(&mut out, "{byte:02x}").expect("string write");
    }
    out
}

fn copy_output(
    ready: &ReadyExecutionJob<'_>,
    source: &Path,
    destination: &Path,
    bytes: u64,
    digest: &[u8; 32],
) -> Result<(), Error> {
    use std::io::Write;
    let mut reservation = ready
        .budget
        .reserve(bytes)
        .map_err(|e| Error::Infrastructure(e.to_string()))?;
    let mut written = 0;
    let result = (|| -> std::io::Result<()> {
        let mut input = storage::stress_failures::open_regular(source)?.take(bytes + 1);
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)?;
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let count = match input.read(&mut buffer) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                value => value?,
            };
            if count == 0 {
                break;
            }
            if written + count as u64 > bytes {
                return Err(std::io::Error::other("submitted staging copy grew"));
            }
            let mut offset = 0;
            while offset < count {
                let count = match output.write(&buffer[offset..count]) {
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    value => value?,
                };
                if count == 0 {
                    return Err(std::io::ErrorKind::WriteZero.into());
                }
                written += count as u64;
                offset += count;
            }
            hash.update(&buffer[..count]);
        }
        let observed: [u8; 32] = hash.finalize().into();
        if written != bytes || &observed != digest {
            return Err(std::io::Error::other("submitted staging copy differs"));
        }
        output.sync_all()
    })();
    reservation
        .commit(written)
        .map_err(|e| Error::Internal(e.to_string()))?;
    result.map_err(|e| Error::Infrastructure(e.to_string()))
}

fn failure_lines(report: &crate::jobs::engine::FinalizedReport, plan: &SubmitPlan) -> Vec<String> {
    use crate::job_command::{captured_lines, escape_output, execution_output};
    use crate::jobs::engine::{ExecutionRecord, Stage};
    use crate::report::{DisplayContext, LabelSubject, TestVerdict, label, render_label};
    let data = report.data();
    let submission = data.details.submission.as_ref().expect("submission");
    let sentence = |why: String| format!("submit-prep: not published: {why}");
    if let Publication::NotPublished { reason, message } = &submission.publication {
        let why = message.clone().unwrap_or_else(|| reason.replace('_', " "));
        return vec![sentence(format!(
            "the prepared file could not be saved: {}.",
            escape_output(&why)
        ))];
    }
    if data.result.verdict == JobVerdict::BuildFailed {
        let why =
            if data.build.as_ref().is_some_and(|build| {
                matches!(build.result, crate::report::BuildResult::Failed { .. })
            }) {
                "the prepared file does not compile."
            } else {
                "a judge needed to check the prepared file does not compile."
            };
        let mut lines = vec![sentence(why.into())];
        lines.extend(crate::job_command::build_summary(report));
        return lines;
    }
    if data.result.verdict == JobVerdict::NoTests {
        return vec![
            sentence("there are no tests to check the prepared file.".into()),
            "  add one with `cpf test add --input <file> --answer <file>`, or pass --no-test."
                .into(),
        ];
    }
    for stage in [Stage::SubmitProbe, Stage::Submit] {
        if let Some(execution) = data.executions.iter().find(|e| {
            e.plan.stage == stage
                && e.result
                    .class
                    .as_ref()
                    .is_some_and(|c| *c != RunClass::ExitedZero)
        }) {
            let tool = if stage == Stage::SubmitProbe {
                "submission tool version probe"
            } else {
                "submission tool"
            };
            let cause = match execution.result.class.as_ref().expect("class") {
                RunClass::NonzeroExit { code } => format!("exited with code {code}"),
                _ => render_label(&label(
                    LabelSubject::Run(&execution.result),
                    &DisplayContext::default().with_execution(execution.evidence.as_deref()),
                )),
            };
            let mut lines = vec![sentence(format!("the {tool} {cause}."))];
            if stage == Stage::SubmitProbe {
                lines.extend(probe_expectation(plan));
                if let Some(ExecutionRecord::Started(root)) = execution.evidence.as_deref() {
                    let printed = root.stdout.as_ref().map(captured_lines).unwrap_or_default();
                    lines.push(format!(
                        "  printed: {}",
                        printed.first().map_or("(no output)", String::as_str)
                    ));
                }
            }
            lines.extend(
                execution_output(execution)
                    .into_iter()
                    .map(|l| format!("  {l}")),
            );
            return lines;
        }
    }
    if matches!(submission.tool_version, Some(ToolVersion::Mismatch(_))) {
        let mut lines = vec![sentence(
            "the submission tool version does not match the configured expectation.".into(),
        )];
        lines.extend(probe_expectation(plan));
        if let Some(ExecutionRecord::Started(root)) = data
            .executions
            .iter()
            .find(|e| e.plan.stage == Stage::SubmitProbe)
            .and_then(|e| e.evidence.as_deref())
        {
            let printed = root.stdout.as_ref().map(captured_lines).unwrap_or_default();
            lines.push(format!(
                "  printed: {}",
                printed.first().map_or("(no output)", String::as_str)
            ));
        }
        return lines;
    }
    let check = data.details.target.as_ref().and_then(|t| t.check.as_ref());
    if let Some(test) = data.tests.iter().find(|t| match t.verdict.as_ref() {
        None | Some(TestVerdict::Passed | TestVerdict::NotRun { .. }) => false,
        Some(TestVerdict::Scored) => match check.map(|c| c.scoring) {
            Some(crate::report::Scoring::Points { scale, .. }) => {
                t.score.is_none_or(|score| score < scale)
            }
            _ => true,
        },
        _ => true,
    }) {
        let display = if let (Some(target), Some(check)) = (&data.target, check) {
            crate::jobs::engine::test_display(
                test,
                &data.executions,
                &target.compare.value,
                target,
                check,
                data.details.target.as_ref().and_then(|t| t.io.as_ref()),
            )
        } else {
            label(
                LabelSubject::Test {
                    verdict: test.verdict.as_ref().expect("verdict"),
                    class: test.class.as_ref(),
                    check: test.check.as_ref(),
                },
                &DisplayContext::default(),
            )
        };
        let verdict = render_label(&display);
        return vec![sentence(format!(
            "the prepared file failed test {} ({}).",
            test.frozen.id,
            escape_output(&verdict)
        ))];
    }
    let why = match &submission.preparation {
        Preparation::ArtifactInvalid { reason, path } => format!(
            "the submission tool produced an invalid file: {}{}.",
            reason.replace('_', " "),
            path.as_ref()
                .map_or(String::new(), |p| format!(" ({})", p.display()))
        ),
        _ => match data.result.verdict {
            JobVerdict::Cancelled => "preparation was interrupted.".into(),
            JobVerdict::Infrastructure => {
                "preparation could not complete because of an execution or storage error.".into()
            }
            _ => "preparation or verification did not complete successfully.".into(),
        },
    };
    vec![sentence(why)]
}

fn probe_expectation(plan: &SubmitPlan) -> Vec<String> {
    plan.version.as_ref().map_or_else(Vec::new, |probe| {
        vec![format!(
            "  expected: {:?} (set by {})",
            probe.expect.value, probe.expect.origin
        )]
    })
}
