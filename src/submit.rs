//! Submission selection, preflight and source-copy publication.
pub(crate) mod clipboard;
pub(crate) mod copy;
pub(crate) mod inspect;
pub(crate) mod link;
pub(crate) mod records;
pub(crate) mod stage;
pub(crate) use records::valid_id;
use std::path::{Path, PathBuf};

use crate::cli::SubmitArgs;
use crate::config::{self, ConfigRequest, SubmitMode, SubmitPlan, TargetPlan};
use crate::error::Error;
use crate::exec::{self, Context, InvocationDirs, ProblemBinding, SubmitBindings, TargetBindings};
use crate::exit::ExitCode;
use crate::{selection, storage, transport};

fn usage(message: &str) -> Error {
    crate::cli::usage_error(clap::error::ErrorKind::ArgumentConflict, message).into()
}
fn config_error(error: impl std::fmt::Display) -> Error {
    Error::Config(error.to_string())
}

pub(crate) fn run(
    args: SubmitArgs,
    problem: Option<&str>,
    config_path: Option<PathBuf>,
) -> Result<ExitCode, Error> {
    let mut refusal = None;
    let result = preflight(&args, problem, config_path, &mut refusal);
    match result {
        Err(error) if refusal.is_some() && !matches!(error, Error::Cli(_) | Error::Delivery(_)) => {
            let mut refusal = refusal.expect("selected stage refusal");
            let base = transport::early_refusal(crate::report::JobKind::Submit, &error);
            refusal.class = base.class;
            refusal.error = base.error;
            refusal.pre_delivery_exit = base.pre_delivery_exit;
            refusal.timing.finished_at = std::time::SystemTime::now();
            refusal.timing.duration = refusal
                .timing
                .finished_at
                .duration_since(refusal.timing.started_at)
                .unwrap_or_default();
            let machine = transport::MachineArgs {
                json: args.json,
                events: args.events.then_some(None),
            };
            let mut delivery = machine.prepare(crate::report::JobKind::Submit)?;
            crate::stderrln!("cpf: error: {error}");
            let delivered = delivery.refusal(&refusal, machine.mode());
            if let Err(error) = &delivered {
                crate::stderrln!("cpf: error: {error}");
            }
            Ok(crate::exit::exit_status(&crate::exit::ExitInputs {
                failure: if error.class() == crate::error::FailureClass::Internal {
                    Some(error.class())
                } else {
                    delivered
                        .as_ref()
                        .err()
                        .map(Error::class)
                        .or(Some(error.class()))
                },
                ..Default::default()
            }))
        }
        Err(error) if args.json && !matches!(error, Error::Cli(_) | Error::Delivery(_)) => {
            let exit = error.exit_code();
            let class = error.class();
            let bytes = crate::report::wire::encode_error(&crate::report::wire::ErrorDocument {
                platform: transport::platform(),
                command: "submit_prep".into(),
                class,
                exit: i64::from(exit as u8),
                error: crate::report::wire::DocumentError {
                    kind: class.token(),
                    message: error.to_string(),
                    path: None,
                },
                diagnostics: Vec::new(),
                diagnostics_dropped: 0,
            })
            .map_err(|e| Error::Internal(e.to_string()))?;
            let mut delivery = transport::Delivery::stdout();
            delivery.preflight()?;
            crate::stderrln!("cpf: error: {error}");
            delivery.document(&bytes)?;
            Ok(exit)
        }
        other => other,
    }
}

fn preflight(
    args: &SubmitArgs,
    problem: Option<&str>,
    config_path: Option<PathBuf>,
    refusal: &mut Option<Box<crate::report::wire::Refusal>>,
) -> Result<ExitCode, Error> {
    if args.source_copy && (args.profile.is_some() || args.judge.is_some() || args.events) {
        return Err(usage(
            "--source-copy cannot be combined with --profile, --judge or --events",
        ));
    }
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let root = crate::workspace::find_root(&cwd)?;
    let selected = selection::resolve(&root, &cwd, problem)?;
    if args.path {
        use std::io::Write;
        let path = inspect::current_path(&selected)?;
        // Path lookup remains usable even when configuration can no longer be loaded.
        let loaded = config::load_config(&crate::workspace_files::request(
            &root,
            &cwd,
            &selected.dir,
            config_path.clone(),
        ));
        let target = loaded.target().ok();
        let status = inspect::status(
            &root,
            &selected.dir,
            &selected.identity.to_string(),
            target.as_ref(),
            &mut Vec::new(),
        );
        if status.state == "stale" {
            crate::stderrln!(
                "cpf: warning: sources changed since this version was prepared; run cpf submit-prep"
            );
        }
        let mut output = std::io::stdout().lock();
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            output
                .write_all(path.as_os_str().as_bytes())
                .and_then(|()| output.write_all(b"\n"))
                .map_err(|error| {
                    Error::Workspace(format!("cannot write submission path: {error}"))
                })?;
        }
        #[cfg(not(unix))]
        writeln!(output, "{}", path.display())
            .map_err(|error| Error::Workspace(format!("cannot write submission path: {error}")))?;
        return Ok(ExitCode::Success);
    }
    // A source-copy profile is a usage error once the mode is known. Do not
    // validate an artifact-test profile until it has a stage-mode consumer.
    let mut request = selected.config_request(ConfigRequest {
        environment: config::Environment {
            home: std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(PathBuf::from),
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
            appdata: std::env::var_os("APPDATA"),
        },
        current_dir: cwd,
        config_path,
        operation: config::Operation::Inspect,
        ..ConfigRequest::default()
    });
    let mut loaded = config::load_config(&request);
    let mode = loaded.submit_mode(args.source_copy).map_err(config_error)?;
    if mode == SubmitMode::SourceCopy
        && (args.profile.is_some() || args.judge.is_some() || args.events || args.test)
    {
        return Err(usage(
            "source-copy mode does not accept --profile, --judge, --events or --test",
        ));
    }
    if mode == SubmitMode::Stage {
        let table_profile = loaded
            .submit()
            .map_err(config_error)?
            .and_then(|submit| submit.profile.map(|profile| profile.value));
        request.profile = args.profile.clone().or(table_profile);
        if request.profile.is_some() {
            loaded = config::load_config(&request);
            loaded.target().map_err(config_error)?;
        }
    }
    let kind = loaded.problem_kind().map_err(config_error)?;
    if !matches!(kind, "batch" | "interactive" | "output_only" | "run_twice") {
        return Err(Error::Config(format!(
            "problem kind {kind:?}: submit-prep unsupported in this version"
        )));
    }
    let mut target = loaded.target().map_err(config_error)?;
    if target.output_only.is_some() {
        if !selected.identity.to_string().starts_with("local:") {
            return Err(Error::Config("output-only submission is local only".into()));
        }
        let catalog = crate::tests_store::TestStore::new(selected.dir.clone())
            .catalog()
            .map_err(Error::Workspace)?;
        let mapping = storage::outputs::mapping(&target, &catalog)?;
        if mapping.is_empty() && mode == SubmitMode::SourceCopy {
            return Err(Error::Config(
                "nothing to submit: output file set is empty".into(),
            ));
        }
        if mapping.len() > 256 {
            return Err(Error::Config(
                "submission has more than 256 output files".into(),
            ));
        }
        storage::outputs::preflight(
            &selected.dir,
            &mapping,
            &catalog,
            target.run.stdout.bytes.value,
        )?;
    }
    let (artifact, stages) = if mode == SubmitMode::Stage {
        let submit = loaded
            .submit()
            .map_err(config_error)?
            .expect("stage mode has a submit table");
        let test = (submit.test.value || args.test) && !args.no_test;
        if test {
            let presentation = crate::job_command::problem_metadata(&selected)?;
            crate::judge_limits::plan(
                &mut target,
                presentation.published_limits,
                args.judge_policy,
                config::Platform::host(),
                &crate::supervisor::capabilities(),
            );
        }
        if cfg!(windows) {
            return Err(Error::Infrastructure(
                "submit-prep stage mode is unsupported on Windows".into(),
            ));
        }
        let mut evidence = transport::early_refusal(
            crate::report::JobKind::Submit,
            &Error::Internal("preparing submission".into()),
        );
        evidence.workspace = Some(selected.root.clone());
        evidence.problem = Some(crate::jobs::engine::Problem {
            identity: selected.identity.to_string(),
            name: selected.identity.name().to_string(),
            kind: kind.into(),
            dir: selected.dir.clone(),
        });
        *refusal = Some(Box::new(evidence));
        let artifact = test
            .then(|| stage::artifact::Plan::new(&loaded, &target, &selected, &submit))
            .transpose()?;
        // The remaining checks establish the selected configuration without admission.
        let stages = stage_preflight(&target, &submit, &selected, args)?;
        (artifact, Some(stages))
    } else {
        if target.solution_files.is_empty() && target.output_only.is_none() {
            return Err(Error::Config(
                "nothing to submit: `solution_files` is empty".into(),
            ));
        }
        let files: Vec<_> = target
            .solution_files
            .iter()
            .map(|file| storage::inputs::CapturedSource {
                role: storage::inputs::SourceRole::Source,
                problem_path: file.value.clone(),
            })
            .collect();
        storage::inputs::sources::validate_declarations(&files, &selected.dir)
            .map_err(config_error)?;
        (None, None)
    };
    let clipboard = loaded
        .submit_settings()
        .map_err(config_error)?
        .clipboard
        .value;
    let requested = args.copy || (clipboard && !args.no_copy);
    if mode == SubmitMode::Stage {
        let submit = loaded.submit().map_err(config_error)?.expect("stage mode");
        stage::check_current(&selected)?;
        return stage::run(
            args,
            &selected,
            &target,
            &submit,
            &loaded,
            stages.expect("stage preflight"),
            artifact,
            requested,
            refusal.as_deref_mut().expect("stage refusal"),
        );
    }
    let mut delivery = transport::Delivery::stdout();
    if args.json {
        delivery.preflight()?;
    }
    let mut outcome = copy::run(
        &selected,
        &target,
        loaded.submit_settings().map_err(config_error)?.link.value,
    )?;
    let clipboard = requested.then(|| clipboard::run(&mut outcome, &selected.root));
    let url = submit_url(
        &selected.identity.to_string(),
        problem_url(&selected.dir).as_deref(),
    );
    crate::stderrln!(
        "Prepared {} (copy of source, not tested)",
        selected.identity
    );
    crate::stderrln!(
        "{}",
        primary_file_line(
            &outcome.path,
            outcome.manifest.primary(),
            &outcome.manifest.files,
        )
    );
    for line in other_file_lines(
        &outcome.path,
        outcome.manifest.primary(),
        &outcome.manifest.files,
    ) {
        crate::stderrln!("{line}");
    }
    if let Some(url) = &url {
        crate::stderrln!("submit: {url}");
    }
    for warning in &outcome.warnings {
        let level = if cfg!(windows) && warning.kind == "submit_link" {
            "note"
        } else {
            "warning"
        };
        crate::stderrln!("cpf: {level}: {}", warning.message);
    }
    if !outcome.current {
        return Err(Error::Partial(
            "submission published, but current could not be replaced".into(),
        ));
    }
    if args.json {
        let bytes =
            crate::report::wire::encode_submit(transport::platform(), &outcome, url.as_deref())
                .map_err(|e| Error::Internal(e.to_string()))?;
        delivery.document(&bytes)?;
    }
    let status = outcome.exit();
    Ok(clipboard.map_or(status, |attempt| attempt.finish(status)))
}

fn file_size_suffix(bytes: u64) -> String {
    if bytes < 1024 {
        format!(" ({bytes} bytes)")
    } else {
        format!(" ({bytes} bytes, {:.1} KiB)", bytes as f64 / 1024.0)
    }
}

/// Pass a primary only when the printed path names that file, not a directory.
fn primary_file_line(path: &Path, primary: Option<&str>, files: &[records::File]) -> String {
    let suffix = primary
        .and_then(|primary| files.iter().find(|file| file.path == primary))
        .map_or_else(String::new, |file| file_size_suffix(file.bytes));
    format!("path: {}{suffix}", crate::human::path(path))
}

/// Published artifacts are listed in manifest order, relative to the primary.
fn other_file_lines(path: &Path, primary: Option<&str>, files: &[records::File]) -> Vec<String> {
    let Some(primary) = primary else {
        return Vec::new();
    };
    let files_dir = path
        .ancestors()
        .nth(primary.split('/').count())
        .expect("published primary beneath files directory");
    let mut others = files.iter().filter(|file| file.path != primary);
    let mut lines: Vec<_> = others
        .by_ref()
        .take(16)
        .map(|file| {
            format!(
                "also: {}{}",
                crate::human::path(&records::relative(files_dir, &file.path)),
                file_size_suffix(file.bytes)
            )
        })
        .collect();
    let remaining = others.count();
    if remaining != 0 {
        lines.push(format!(
            "also: … and {remaining} more files in {}",
            crate::human::path(files_dir)
        ));
    }
    lines
}

// Keep resolved stages boxed while carrying frozen phase-3 evidence into a job.
type StagePreflight = (
    exec::Baseline,
    Box<exec::ResolvedStage>,
    Option<Box<exec::ResolvedStage>>,
);

fn stage_preflight(
    target: &TargetPlan,
    submit: &SubmitPlan,
    selected: &selection::Selected,
    args: &SubmitArgs,
) -> Result<StagePreflight, Error> {
    // Prospective paths suffice for phase 3: nothing is created or opened in
    // this reserved subtree. Execution will allocate a real job before capture.
    let job = selected
        .root
        .join(".cpforge")
        .join("runs")
        .join(".cpf-submit-plan");
    let context = stage_context(
        target,
        submit,
        selected,
        args,
        &job,
        job.join("submit").join("cwd"),
    )?;
    let baseline = exec::Baseline::capture();
    let prepared = exec::prepare(
        &submit.stage,
        &context,
        &baseline,
        config::Platform::host(),
        &[],
    )
    .map_err(config_error)?;
    let arguments = crate::build::ExpandedArguments::from_command(&prepared.command);
    crate::jobs::guard::check_capture(
        &submit.stage,
        &arguments,
        &prepared.cwd,
        &selected.root,
        &job,
        config::Platform::host(),
    )
    .map_err(config_error)?;
    storage::inputs::sources::validate_declarations(
        &storage::inputs::CapturedSource::from_target(target),
        &selected.dir,
    )
    .map_err(config_error)?;
    let limit_errors = exec::limit_errors(&submit.stage.limits);
    if !limit_errors.is_empty() {
        return Err(Error::Config(limit_errors.join("\n")));
    }
    let stage = resolve_submit_stage(prepared)?;
    let probe = submit
        .version
        .as_ref()
        .map(|probe| {
            let context = Context::submit_probe(
                probe,
                InvocationDirs {
                    run_cwd: job.join("r00000").join("cwd"),
                    problem: Some(ProblemBinding {
                        dir: selected.dir.clone(),
                        id: selected.identity.to_string(),
                    }),
                    workspace: Some(selected.root.clone()),
                },
            );
            resolve_submit_stage(
                exec::prepare(
                    &probe.stage,
                    &context,
                    &baseline,
                    config::Platform::host(),
                    &[],
                )
                .map_err(config_error)?,
            )
        })
        .transpose()?;
    Ok((baseline, stage, probe))
}

fn resolve_submit_stage(prepared: exec::PreparedStage) -> Result<Box<exec::ResolvedStage>, Error> {
    let exec::Resolution::Resolved(stage) =
        exec::resolve(prepared, &exec::NativeProbe, config::Platform::host())
            .map_err(config_error)?
    else {
        return Err(Error::Config("submit programs cannot be generated".into()));
    };
    stage
        .launch_command(config::Platform::host())
        .map_err(config_error)?;
    Ok(Box::new(stage))
}

fn stage_context(
    target: &TargetPlan,
    submit: &SubmitPlan,
    selected: &selection::Selected,
    args: &SubmitArgs,
    job: &Path,
    cwd: PathBuf,
) -> Result<Context, Error> {
    let captured = job.join("inputs").join("src");
    let submit_dir = job.join("submit").join("out");
    let solutions: Vec<_> = target
        .sources
        .iter()
        .filter(|source| {
            target
                .solution_files
                .iter()
                .any(|solution| same_path(&solution.value, &source.value))
        })
        .collect();
    let join = |root: &Path, file: &config::ProblemPath| {
        file.components()
            .iter()
            .fold(root.to_owned(), |path, component| path.join(component))
    };
    let submit_file = match solutions.as_slice() {
        [source] => Some(join(&submit_dir, &source.value)),
        _ => None,
    };
    let identity = selected.identity.to_string();
    let site = identity
        .split_once(':')
        .map(|(site, _)| site)
        .filter(|site| *site != "local");
    let judge = args
        .judge
        .clone()
        .or_else(|| submit.judge.as_ref().map(|j| j.value.clone()))
        .or_else(|| site.map(str::to_owned));
    Context::submit(
        submit,
        target,
        InvocationDirs {
            run_cwd: cwd,
            problem: Some(ProblemBinding {
                dir: selected.dir.clone(),
                id: identity,
            }),
            workspace: Some(selected.root.clone()),
        },
        SubmitBindings {
            target: TargetBindings {
                sources: target
                    .sources
                    .iter()
                    .map(|file| join(&captured, &file.value))
                    .collect(),
                artifact: None,
                artifact_dir: None,
                entry: target.entry.as_ref().map(|e| e.value.clone()),
            },
            solution_sources: solutions
                .iter()
                .map(|file| join(&captured, &file.value))
                .collect(),
            submit_dir,
            submit_file,
            judge,
        },
    )
    .map_err(config_error)
}

fn same_path(a: &config::ProblemPath, b: &config::ProblemPath) -> bool {
    a.components().len() == b.components().len()
        && a.components().iter().zip(b.components()).all(|(a, b)| {
            if cfg!(target_os = "linux") {
                a == b
            } else {
                a.eq_ignore_ascii_case(b)
            }
        })
}

fn test_base(base: &Path, workspace: &Path) -> Result<PathBuf, Error> {
    let base = std::fs::canonicalize(base).map_err(|e| {
        Error::Config(format!(
            "the test directory base does not exist or cannot be resolved: {}: {e}",
            base.display()
        ))
    })?;
    if !base.is_dir() {
        return Err(Error::Config(
            "the test directory base must be a directory".into(),
        ));
    }
    let base = storage::paths::plain(&base);
    let workspace = storage::paths::plain(workspace);
    let inside = if cfg!(target_os = "macos") {
        let mut base = base.components();
        workspace.components().all(|component| {
            base.next().is_some_and(|part| {
                part.as_os_str()
                    .as_encoded_bytes()
                    .eq_ignore_ascii_case(component.as_os_str().as_encoded_bytes())
            })
        })
    } else {
        base.starts_with(workspace)
    };
    if inside {
        return Err(Error::Config(
            "the test directory base must be outside the workspace".into(),
        ));
    }
    Ok(base)
}

fn problem_url(problem: &Path) -> Option<String> {
    let record = storage::read_user_record(problem.join("problem.toml"), 1, |doc| {
        Ok::<_, String>(
            doc.get("problem")
                .and_then(|p| p.get("url"))
                .and_then(toml_edit::Item::as_str)
                .map(str::to_owned),
        )
    });
    match record {
        storage::Record::Valid(url) => url,
        _ => None,
    }
}

fn submit_url(identity: &str, url: Option<&str>) -> Option<String> {
    let (site, task) = identity.split_once(':')?;
    if site == "usaco"
        || crate::sites::recognized::no_parser(&crate::names::RemoteIdentity::parse(identity).ok()?)
    {
        return None;
    }
    if site == "hackerrank" {
        return Some(format!(
            "https://www.hackerrank.com/challenges/{task}/problem"
        ));
    }
    if site == "jutge" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        let fallback = format!("https://jutge.org/problems/{task}_en");
        let crate::sites::Resolved::Problem(problem) =
            crate::sites::resolve(url.unwrap_or(&fallback)).ok()?
        else {
            return None;
        };
        return (problem.identity.to_string() == identity).then_some(problem.url);
    }
    if site == "informatics" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!(
            "https://informatics.msk.ru/mod/statements/view.php?chapterid={task}"
        ));
    }
    if site == "projecteuler" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://projecteuler.net/problem={task}"));
    }
    if site == "ojuz" {
        let id = crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://oj.uz/problem/submit/{}", id.native()));
    }
    if site == "eolymp" {
        let id = crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://eolymp.com/problems/{}", id.native()));
    }
    if matches!(site, "tioj" | "ntucpc" | "codechef" | "zerojudge") {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(match site {
            "ntucpc" => format!("https://oj.ntucpc.org/problems/{task}/submissions/new"),
            "tioj" => format!("https://tioj.ck.tp.edu.tw/problems/{task}/submissions/new"),
            "codechef" => format!("https://www.codechef.com/submit/{task}"),
            _ => format!("https://zerojudge.tw/Submit?problemid={task}"),
        });
    }
    if site == "acmp" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!(
            "https://acmp.ru/index.asp?main=send&id_task={task}"
        ));
    }
    if site == "nthu" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://acm.cs.nthu.edu.tw/users/submit/{task}"));
    }
    if site == "spoj" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://www.spoj.com/submit/{task}/"));
    }
    if site == "boj" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://acmicpc.net/submit/{task}"));
    }
    if site == "quera" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://quera.org/problemset/{task}"));
    }
    if site == "luogu" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://www.luogu.com.cn/problem/{task}#submit"));
    }
    if site == "loj" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://loj.ac/p/{task}/submit"));
    }
    if matches!(site, "ucup" | "hackerearth") {
        let crate::sites::Resolved::Problem(problem) = crate::sites::resolve(url?).ok()? else {
            return None;
        };
        return (problem.identity.to_string() == identity).then_some(problem.url);
    }
    if matches!(site, "qoj" | "uoj") {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://{site}.ac/problem/{task}"));
    }
    if site == "toph" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://toph.co/p/{task}"));
    }
    if site == "matcom" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://matcomgrader.com/submit/{task}/"));
    }
    if site == "nzoi" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://train.nzoi.org.nz/problems/{task}/submit"));
    }
    if site == "aceptaelreto" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!(
            "https://aceptaelreto.com/problem/send.php?id={task}"
        ));
    }
    if site == "ecnu" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://acm.ecnu.edu.cn/problem/{task}/submit/"));
    }
    if site == "koistudy" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://koistudy.net/prob_page?NO={task}"));
    }
    if site == "infoarena" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://infoarena.ro/problema/{task}"));
    }
    if site == "algotester" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!(
            "https://algotester.com/en/ArchiveProblem/DisplayWithFile/{task}"
        ));
    }
    if site == "poj" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("http://poj.org/submit?problem_id={task}"));
    }
    if site == "timus" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!(
            "https://acm.timus.ru/submit.aspx?space=1&num={task}"
        ));
    }
    if site == "dmoj" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://dmoj.ca/problem/{task}/submit"));
    }
    if site == "husc" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://coder.husc.edu.vn/problem/{task}/submit"));
    }
    if site == "mcpt" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://mcpt.ca/problem/{task}/submit"));
    }
    if site == "laptrinhonline" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://laptrinhonline.club/problem/{task}/submit"));
    }
    if site == "yukicoder" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        return Some(format!("https://yukicoder.me/problems/no/{task}/submit"));
    }
    if site == "codeforces" {
        crate::names::RemoteIdentity::parse(identity).ok()?;
        let (contest, label) = task.split_once('-')?;
        let path = crate::sites::codeforces::contest_path(contest);
        return Some(format!(
            "https://codeforces.com{path}/submit/{}",
            label.to_ascii_uppercase()
        ));
    }
    if site == "cses" {
        return crate::names::cses_contest_native(task)
            .then(|| format!("https://cses.fi/problemset/submit/{task}/"));
    }
    if site != "atcoder" {
        return None;
    }
    let tail = url?.strip_prefix("https://atcoder.jp/contests/")?;
    let (contest, url_task) = tail.split_once("/tasks/")?;
    let valid = |s: &str| {
        (1..=56).contains(&s.len())
            && s.as_bytes()
                .first()
                .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    };
    if !valid(contest) || url_task != task {
        return None;
    }
    Some(format!(
        "https://atcoder.jp/contests/{contest}/submit?taskScreenName={task}"
    ))
}

#[cfg(test)]
mod tests;
