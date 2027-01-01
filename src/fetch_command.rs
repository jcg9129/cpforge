//! Non-job fetch dispatch. Network waits never hold the workspace lock.
use crate::{
    cli::FetchArgs,
    config::{self, EffectiveNode, TypedValue},
    error::Error,
    exit::ExitCode,
    fetch::{self, SelectionError, SelectionOptions},
    http::{
        cache::CachedDispatcher,
        dispatcher::Dispatcher,
        permit::{self, PermitStore, Timing},
    },
    jobs::engine::CancelState,
    report::wire,
    selection,
    sites::{self, Resolved, atcoder::Language},
    storage::{self, Record, WorkspaceLock},
    transport,
};
use std::{
    fs,
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};
use toml_edit::Item;

fn usage(message: impl Into<String>) -> Error {
    crate::cli::usage_error(clap::error::ErrorKind::InvalidValue, message).into()
}

pub(crate) fn run(args: FetchArgs, config: Option<PathBuf>) -> Result<ExitCode, Error> {
    let mut delivery = transport::Delivery::stdout();
    if args.json {
        delivery.preflight()?;
    }
    let cancel = CancelState::new();
    let mut signals = Some(
        crate::cancel_signals::CancelSignals::install(cancel.clone())
            .map_err(|e| Error::Internal(format!("fetch signal listener: {e}")))?,
    );
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        execute(&args, config, &cancel, &mut delivery, &mut signals)
    }));
    let result = match result {
        Ok(Ok(code)) => Ok(code),
        Ok(Err(error)) if args.json && error.class() != crate::error::FailureClass::Delivery => {
            crate::stderrln!("cpf: error: {error}");
            let code = error.exit_code();
            let bytes = wire::encode_error(&wire::ErrorDocument {
                platform: transport::platform(),
                command: "fetch".into(),
                class: error.class(),
                exit: i64::from(code as u8),
                error: wire::DocumentError {
                    kind: error.class().token(),
                    message: error.to_string(),
                    path: None,
                },
                diagnostics: Vec::new(),
                diagnostics_dropped: 0,
            })
            .map_err(|e| Error::Internal(e.to_string()))?;
            delivery.document(&bytes).map(|()| code)
        }
        Ok(Err(error)) => Err(error),
        Err(payload) => {
            if args.json {
                let _ = delivery.escaped_panic("fetch");
            }
            std::panic::resume_unwind(payload)
        }
    };
    match result {
        Ok(code) => Ok(signals.map_or(code, |signals| signals.finish(code))),
        Err(error) if error.class() == crate::error::FailureClass::Cancelled => Ok(signals
            .map_or(ExitCode::Cancelled, |signals| {
                signals.finish(ExitCode::Cancelled)
            })),
        Err(error) => Err(error),
    }
}

fn execute(
    args: &FetchArgs,
    config: Option<PathBuf>,
    cancel: &CancelState,
    delivery: &mut transport::Delivery<io::Stdout>,
    signals: &mut Option<crate::cancel_signals::CancelSignals>,
) -> Result<ExitCode, Error> {
    if !args.extra_references.is_empty() {
        return Err(usage(if args.from_html.is_some() {
            "--from-html requires exactly one problem target"
        } else {
            "fetch requires exactly one target"
        }));
    }
    if args.from_html.is_some()
        && args
            .reference
            .as_deref()
            .is_some_and(|r| r.starts_with("contest:"))
    {
        return Err(usage(
            "--from-html requires a problem, not a contest reference",
        ));
    }
    let root = crate::workspace_commands::root()?;
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    if args.history {
        return history(&root, &cwd, args.reference.as_deref());
    }
    let reference = resolve(
        &root,
        &cwd,
        args.reference.as_deref().expect("clap requires reference"),
    )
    .map_err(|error| {
        if args.from_html.is_some() && args.reference.as_deref().is_some_and(|r| r.contains("://"))
        {
            usage(format!(
                "--from-html requires one recognised problem URL: {error}"
            ))
        } else {
            error
        }
    })?;
    let saved_page = if let Some(path) = &args.from_html {
        let Resolved::Problem(problem) = &reference else {
            return Err(usage(
                "--from-html requires exactly one problem, not a contest or section",
            ));
        };
        sites::supports_from_html(problem).map_err(|e| e.into_error())?;
        let body = read_saved_page(path, sites::saved_page_cap(problem))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| Error::Internal(e.to_string()))?;
        Some((body, now.as_millis().min(u128::from(u64::MAX)) as u64))
    } else {
        None
    };
    let reference = if args.all_in_section {
        match reference {
            Resolved::Problem(task)
                if task.identity.site().as_str() == "cses" && task.contest.is_none() =>
            {
                Resolved::Section(sites::SectionRef { task: Some(task) })
            }
            _ => return Err(usage("--all-in-section requires a CSES task URL")),
        }
    } else {
        reference
    };
    let config = config.map(|path| {
        if path.is_absolute() {
            path
        } else {
            cwd.join(path)
        }
    });
    let mut request = crate::workspace_files::request(&root, &cwd, &root, config.clone());
    request.problem_file = None;
    let loaded = config::load_config(&request);
    for diagnostic in loaded.diagnostics() {
        crate::stderrln!("cpf: {diagnostic}");
    }
    if loaded.has_errors() {
        return Err(Error::Config("invalid fetch configuration".into()));
    }
    let merged = loaded.merged();
    let switch = !args.no_switch
        && (args.switch
            || merged
                .at(&["fetch", "switch"])
                .and_then(EffectiveNode::boolean)
                .unwrap_or(false));
    let offline = args.offline
        || merged
            .at(&["http", "offline"])
            .and_then(EffectiveNode::boolean)
            .unwrap_or(false);
    let configured = merged
        .at(&["http", "cache_dir"])
        .and_then(|node| match &node.typed {
            Some(TypedValue::Path(path)) => Some(path.as_path()),
            _ => None,
        });
    // Offline operation must not inspect the per-user permit directory or its environment.
    let base = if offline || saved_page.is_some() {
        root.clone()
    } else {
        permit::cache_base(configured).map_err(|e| e.into_error())?
    };
    let language = match merged
        .at(&["sites", "atcoder", "language"])
        .and_then(EffectiveNode::string)
    {
        Some("ja") => Language::Japanese,
        _ => Language::English,
    };
    let timing = Timing::default();
    #[cfg(feature = "http-test-hooks")]
    let (timing, transport, replay) = if saved_page.is_some() {
        (timing, None, None)
    } else {
        crate::http::test_hooks::invocation(timing)?
    };
    let dispatcher = Dispatcher::new(PermitStore::new(base, timing));
    #[cfg(feature = "http-test-hooks")]
    let dispatcher = match transport {
        Some(transport) => dispatcher.with_test_transport(transport),
        None => dispatcher,
    };
    let mut http = CachedDispatcher::new(root.clone(), dispatcher, offline);
    if let Some((body, fetched_at_ms)) = saved_page {
        http = http.with_saved_page(body, fetched_at_ms);
    }
    let lock = WorkspaceLock::new(&root)?;
    #[cfg(feature = "storage-test-hooks")]
    let clock = crate::organisation::now()?;
    #[cfg(not(feature = "storage-test-hooks"))]
    let clock = wire::timestamp(std::time::SystemTime::now())
        .map_err(|e| Error::Internal(e.to_string()))?;
    let attempted_at = format!("{}Z", &clock[..19]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Error::Internal(format!("fetch runtime: {e}")))?;
    let started = Instant::now();
    crate::storage::crash::stderr_barrier("fetch.before_selection");
    let terminal = io::stdin().is_terminal() && io::stderr().is_terminal();
    #[cfg(feature = "http-test-hooks")]
    let terminal = terminal || std::env::var("CPF_TEST_FETCH_TERMINAL").as_deref() == Ok("1");
    let placeholders = if args.from_html.is_some() {
        fetch::PlaceholderPolicy::Never
    } else if args.create_on_failure {
        fetch::PlaceholderPolicy::Always
    } else if !args.json && terminal {
        let token = cancel.token();
        fetch::PlaceholderPolicy::Ask(Box::new(move |candidates| prompt(candidates, &token)))
    } else {
        fetch::PlaceholderPolicy::Never
    };
    let result = runtime.block_on(fetch::selection(
        &lock,
        &mut http,
        &reference,
        language,
        &attempted_at,
        &cancel.token(),
        &mut SelectionOptions {
            only: args.only.clone(),
            require_single: args.switch,
            placeholders,
            problem: fetch::Options {
                disable_removed: args.disable_removed,
                config_path: config.clone(),
            },
        },
    ));
    #[cfg(feature = "http-test-hooks")]
    if !cancel.token().is_cancelled() {
        if let Some(replay) = replay {
            replay
                .finish(http.dispatcher.wire_requests())
                .map_err(|error| {
                    Error::Workspace(format!(
                        "invalid HTTP replay: {error}; {}; elapsed_ms={}",
                        replay_result(&result),
                        started.elapsed().as_millis(),
                    ))
                })?;
        }
    }
    let mut outcome = result.map_err(|error| match error {
        SelectionError::Site(failure) => failure.into_error(),
        SelectionError::Cancelled => Error::Cancelled("fetch cancelled".into()),
        other => usage(other.to_string()),
    })?;
    outcome.cancelled |= cancel.cancellation().is_some();
    human(&root, &outcome);
    if args.from_html.is_some() && outcome.problems.iter().all(|p| p.failure.is_none()) {
        crate::stderrln!("  parsed from saved page");
    }
    let switched =
        if switch && !outcome.cancelled && !cancel.token().is_cancelled() && outcome.members == 1 {
            outcome
                .problems
                .first()
                .filter(|p| {
                    (p.failure.is_none()
                        && matches!(p.storage.outcome.as_str(), "committed" | "unchanged"))
                        || p.placeholder == Some(fetch::PlaceholderState::Created)
                })
                .map(|p| {
                    // Switch hooks own their signal listener, just as for an explicit switch.
                    drop(signals.take());
                    selection::switch(&p.identity, config, !args.json)
                })
                .transpose()?
        } else {
            None
        };
    if args.json {
        let bytes = wire::encode_fetch(
            transport::platform(),
            &outcome,
            &http,
            started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
        )
        .map_err(|e| Error::Internal(e.to_string()))?;
        delivery.document(&bytes)?;
    }
    if let Some(code) = switched {
        if code != ExitCode::Success {
            return Ok(code);
        }
    }
    Ok(match outcome.exit_code() {
        0 => ExitCode::Success,
        8 => ExitCode::Workspace,
        9 => ExitCode::Partial,
        12 => ExitCode::Site,
        130 => ExitCode::Cancelled,
        _ => return Err(Error::Internal("unexpected fetch exit code".into())),
    })
}

/// Read at most cap + 1 bytes; an oversized page is never truncated and parsed.
fn read_saved_page(path: &Path, cap: usize) -> Result<Vec<u8>, Error> {
    let mut reader: Box<dyn Read> = if path == Path::new("-") {
        Box::new(io::stdin())
    } else {
        let metadata = fs::metadata(path)
            .map_err(|e| usage(format!("--from-html: cannot read saved page: {e}")))?;
        if !metadata.is_file() {
            return Err(usage("--from-html requires a regular file or - for stdin"));
        }
        let file = fs::File::open(path)
            .map_err(|e| usage(format!("--from-html: cannot read saved page: {e}")))?;
        if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
            return Err(usage("--from-html requires a regular file"));
        }
        Box::new(file)
    };
    let mut bytes = Vec::new();
    reader
        .by_ref()
        .take(cap as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| usage(format!("--from-html: cannot read saved page: {e}")))?;
    if bytes.len() > cap {
        return Err(crate::http::Failure {
            class: "network",
            reason: "too_large_decoded",
            retry_at_ms: None,
            http_status: None,
        }
        .into_error());
    }
    Ok(bytes)
}

/// Preserve the fetch failure that caused an incomplete fixture, rather than
/// replacing all evidence with the secondary replay-completion complaint.
#[cfg(feature = "http-test-hooks")]
fn replay_result(result: &Result<fetch::SelectionOutcome, SelectionError>) -> String {
    let outcome = match result {
        Err(error) => return format!("fetch exit={}, error={error}", error.exit_code()),
        Ok(outcome) => outcome,
    };
    let mut summary = format!(
        "fetch exit={}, attempted_members={}/{}, cancelled={}",
        outcome.exit_code(),
        outcome.problems.len(),
        outcome.members,
        outcome.cancelled,
    );
    for problem in outcome.problems.iter().filter(|problem| {
        problem.failure.is_some()
            || !matches!(problem.storage.outcome.as_str(), "committed" | "unchanged")
    }) {
        summary.push_str(&format!(
            "; unsuccessful member={}: outcome={}, failure={}, findings={:?}",
            problem.identity,
            problem.storage.outcome,
            problem
                .failure
                .as_ref()
                .map_or_else(|| "none".into(), ToString::to_string),
            problem.storage.findings,
        ));
    }
    if let Some(error) = &outcome.membership_error {
        summary.push_str(&format!("; membership_error={error}"));
    }
    summary
}

fn resolve(root: &Path, cwd: &Path, operand: &str) -> Result<Resolved, Error> {
    if operand.contains("://") {
        return sites::resolve(operand).map_err(|e| e.into_error());
    }
    // New Jutge and MatCom references use defaults; existing problems keep
    // their recorded translation/slug through the metadata path below.
    if (operand.starts_with("jutge:") || operand.starts_with("matcom:"))
        && matches!(
            selection::lookup(root, operand),
            Err(selection::SelectionError::NotFound { .. })
        )
    {
        return sites::resolve(operand).map_err(|e| e.into_error());
    }
    let document = if let Some(contest) = operand.strip_prefix("contest:") {
        selection::read_contest(root, contest)?
    } else {
        let selected = selection::resolve_argument(root, cwd, (operand != ".").then_some(operand))
            .map_err(|error| {
                if error.is_not_found() {
                    Error::Workspace(format!(
                        "{operand:?} is not a URL or an existing problem; see cpf fetch --help"
                    ))
                } else {
                    error.into()
                }
            })?;
        if matches!(selected.identity, crate::names::ProblemIdentity::Local(_)) {
            return Err(Error::Workspace("a local problem cannot be fetched".into()));
        }
        selection::record_result(storage::read_user_record(
            selected.dir.join("problem.toml"),
            1,
            |doc| Ok::<_, String>(doc.clone()),
        ))
        .map_err(Error::Workspace)?
    };
    let table = if operand.starts_with("contest:") {
        "contest"
    } else {
        "problem"
    };
    let identity = document
        .get(table)
        .and_then(|t| t.get("id"))
        .and_then(Item::as_str);
    let stored_url = document.get(table).and_then(|t| t.get("url"));
    if stored_url.is_none() && table == "problem" {
        if let Some(identity) =
            identity.filter(|id| id.starts_with("jutge:") || id.starts_with("matcom:"))
        {
            return sites::resolve(identity).map_err(|e| e.into_error());
        }
    }
    let url = stored_url
        .and_then(Item::as_str)
        .ok_or_else(|| Error::Workspace("no recorded URL to fetch".into()))?;
    let resolved = sites::resolve(url).map_err(|e| e.into_error())?;
    let bound = match &resolved {
        Resolved::Problem(p) if table == "problem" => {
            identity == Some(p.identity.to_string().as_str())
        }
        Resolved::Contest(c) if table == "contest" => identity == Some(c.identity.as_str()),
        _ => false,
    };
    if !bound {
        return Err(Error::Workspace("recorded URL has another identity".into()));
    }
    Ok(resolved)
}

fn human(root: &Path, outcome: &fetch::SelectionOutcome) {
    for problem in &outcome.problems {
        crate::stderrln!(
            "{}: {}",
            problem.identity,
            crate::human::human(&problem.storage.outcome)
        );
        if let Some(failure) = &problem.failure {
            if failure.class == "offline_miss" {
                crate::stderrln!(
                    "  this page is not in the cache and --offline is set; run again without --offline."
                );
            } else if failure.class == "unsupported" && failure.reason == "no_parser" {
                crate::stderrln!("  {}", failure.for_problem(&problem.identity));
            } else {
                crate::stderrln!("  {}", failure.clone().into_error());
            }
        }
        match problem.placeholder {
            Some(fetch::PlaceholderState::Created) => {
                if let Ok(identity) = crate::names::ProblemIdentity::parse(&problem.identity) {
                    if let Ok(dir) = crate::workspace::layout::problem(root, &identity) {
                        crate::stderrln!(
                            "  placeholder created: {}/ (add tests with cpf test add; cpf fetch . fills it in)",
                            crate::workspace::layout::display_relative(
                                dir.strip_prefix(root).expect("mapped problem")
                            )
                        );
                    }
                }
            }
            Some(fetch::PlaceholderState::Existing) => crate::stderrln!("  placeholder exists"),
            Some(fetch::PlaceholderState::Declined) => {
                crate::stderrln!("  placeholder not created: declined")
            }
            Some(fetch::PlaceholderState::Failed) => crate::stderrln!(
                "  placeholder not created: {}",
                problem
                    .storage
                    .findings
                    .iter()
                    .find_map(|f| f.strip_prefix("placeholder_failed:"))
                    .unwrap_or("io")
            ),
            Some(fetch::PlaceholderState::NotRequested) | None => {}
        }
        for finding in &problem.storage.findings {
            if problem.failure.as_ref().is_some_and(|failure| {
                failure.class == "offline_miss" && finding == &failure.to_string()
            }) {
                continue;
            }
            crate::stderrln!("  {}", crate::human::human(finding));
        }
        for warning in &problem.storage.warnings {
            if warning == "placeholder_not_found" {
                continue;
            }
            if let Some(detail) = warning.strip_prefix("file_io_recorded:") {
                crate::stderrln!("cpf: {}: file I/O: {detail}", problem.identity);
            } else {
                crate::stderrln!("cpf: warning: {}: {warning}", problem.identity);
            }
        }
        http_warnings(&problem.cache_warnings, &problem.http_warnings);
        if problem.storage.attachment {
            crate::stderrln!("{}", sites::ojuz::ATTACHMENT_HINT);
        }
        if problem.storage.checker {
            crate::stderrln!("{}", sites::librarychecker::CHECKER_HINT);
        }
    }
    if outcome
        .problems
        .iter()
        .any(|p| p.placeholder == Some(fetch::PlaceholderState::NotRequested))
    {
        crate::stderrln!(
            "cpf: hint: rerun with --create-on-failure to create {} without samples",
            if outcome.kind == "problem" {
                outcome.identity.as_deref().unwrap_or("them")
            } else {
                "them"
            }
        );
    }
    for finding in &outcome.findings {
        crate::stderrln!("cpf: {finding}");
    }
    for warning in &outcome.warnings {
        crate::stderrln!("cpf: warning: {warning}");
    }
    if let Some(error) = &outcome.membership_error {
        crate::stderrln!("cpf: contest membership not updated: {error}");
    }
    http_warnings(&outcome.cache_warnings, &outcome.http_warnings);
    if outcome.cancelled {
        crate::stderrln!("cpf: fetch cancelled");
    }
}
fn http_warnings(cache: &[crate::http::cache::Warning], http: &[crate::http::Warning]) {
    for warning in cache {
        crate::stderrln!(
            "cpf: warning: cache {}: {}",
            warning.operation,
            warning.entry.display()
        );
    }
    for warning in http {
        match warning {
            crate::http::Warning::DurabilityUncertain { host } => {
                crate::stderrln!("cpf: warning: {host}: cache changes may not survive a restart")
            }
            crate::http::Warning::CooldownNotPersisted { host, .. } => {
                crate::stderrln!("cpf: warning: {host}: could not save the retry time")
            }
        }
    }
}

fn history(root: &Path, cwd: &Path, operand: Option<&str>) -> Result<ExitCode, Error> {
    let selected = selection::resolve_argument(root, cwd, operand.filter(|r| *r != "."))?;
    let mut output = format!("{}\n", selected.identity);
    let directory = storage::checked_path(
        root,
        &storage::fetch::directory(root, selected.identity.name()),
        false,
    )?;
    let entries = match fs::read_dir(&directory) {
        Ok(entries) => entries
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| Error::Workspace(e.to_string()))?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(Error::Workspace(e.to_string())),
    };
    if entries.is_empty() {
        return Ok(ExitCode::Success);
    }
    let status_missing = !entries
        .iter()
        .any(|entry| entry.file_name() == "status.toml");
    let mut entries = entries;
    entries.sort_by_key(|e| (e.file_name() == "status.toml", e.file_name()));
    for entry in entries {
        let filename = entry.file_name();
        let filename = filename.to_string_lossy();
        let record = match storage::checked_path(root, &entry.path(), false) {
            Ok(path) if filename.starts_with("txn-") && filename.ends_with(".toml") => {
                match storage::fetch::read_history(&path) {
                    Record::Valid(history)
                        if history.identity == selected.identity.to_string()
                            && filename == format!("txn-{}.toml", history.txn) =>
                    {
                        format!("valid {} {}", history.txn, history.outcome)
                    }
                    Record::Valid(_) => "identity mismatch".into(),
                    other => classification(&other).into(),
                }
            }
            Ok(path) if filename == "status.toml" => match storage::fetch::read_status(&path) {
                Record::Valid(status) => format!(
                    "valid {} {}{}",
                    status.attempted_at,
                    status.outcome,
                    if status.recovered { " recovered" } else { "" }
                ),
                other => classification(&other).into(),
            },
            Ok(_) => "unexpected entry".into(),
            Err(error) => format!("unreadable: {error}"),
        };
        use std::fmt::Write as _;
        let _ = writeln!(output, "  {filename}: {record}");
    }
    if status_missing {
        output.push_str("  status.toml: missing\n");
    }
    if let Some(incomplete) = storage::fetch::incomplete(root, selected.identity.name()) {
        output.push_str(&format!("  {}\n", incomplete.message()));
    }
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(output.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|e| Error::Workspace(e.to_string()))?;
    Ok(ExitCode::Success)
}
fn classification<T, E>(record: &Record<T, E>) -> &'static str {
    match record {
        Record::Valid(_) => "valid",
        Record::Missing => "missing",
        Record::Malformed(_) => "malformed",
        Record::TooNew { .. } => "too_new",
        Record::Unreadable(_) => "unreadable",
    }
}

fn prompt_line(candidates: &[fetch::Candidate]) -> String {
    let first = &candidates[0];
    if let Some(selection) = &first.selection {
        let mut members = candidates
            .iter()
            .take(10)
            .map(|c| format!("{} ({})", c.label, c.reason))
            .collect::<Vec<_>>();
        if candidates.len() > 10 {
            members.push(format!("and {} more", candidates.len() - 10));
        }
        format!(
            "Fetch failed for {} of {} members of {}: {}. Create them without samples? [y/N] ",
            candidates.len(),
            first.members,
            selection,
            members.join(", ")
        )
    } else {
        format!(
            "Fetch failed ({}). Create {} without samples? [y/N] ",
            first.reason, first.identity
        )
    }
}
fn approves(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}
fn prompt(
    candidates: &[fetch::Candidate],
    cancel: &crate::supervisor::CancelToken,
) -> fetch::Approval {
    if cancel.is_cancelled() {
        return fetch::Approval::Cancelled;
    }
    for candidate in candidates {
        if candidate.not_found {
            crate::stderrln!(
                "cpf: warning: {}: the site reported this problem as nonexistent (not_found)",
                candidate.identity
            );
        }
    }
    {
        let mut stderr = io::stderr().lock();
        if stderr
            .write_all(prompt_line(candidates).as_bytes())
            .and_then(|()| stderr.flush())
            .is_err()
        {
            return fetch::Approval::No;
        }
    }
    let (send, receive) = std::sync::mpsc::channel();
    // This worker can remain blocked until process exit. The command thread
    // always observes cancellation without waiting for stdin to become readable.
    std::thread::spawn(move || {
        let mut answer = String::new();
        let approved = io::stdin().read_line(&mut answer).is_ok_and(|n| n > 0) && approves(&answer);
        let _ = send.send(approved);
    });
    loop {
        if cancel.is_cancelled() {
            return fetch::Approval::Cancelled;
        }
        match receive.recv_timeout(std::time::Duration::from_millis(20)) {
            Ok(approved) => {
                return if cancel.is_cancelled() {
                    fetch::Approval::Cancelled
                } else if approved {
                    fetch::Approval::Yes
                } else {
                    fetch::Approval::No
                };
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return fetch::Approval::No,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod placeholder_tests {
    use super::*;

    /// SG-81: one invocation, stable selection order, at most ten labels.
    #[test]
    fn prompt_format_and_answers() {
        let one = fetch::Candidate {
            identity: "codeforces:1950-a".into(),
            label: "A".into(),
            reason: "challenge".into(),
            not_found: false,
            selection: None,
            members: 1,
        };
        assert_eq!(
            prompt_line(std::slice::from_ref(&one)),
            "Fetch failed (challenge). Create codeforces:1950-a without samples? [y/N] "
        );
        for count in [3, 12] {
            let candidates: Vec<_> = (0..count)
                .map(|i| fetch::Candidate {
                    label: (i + 1).to_string(),
                    selection: Some("CSES section Introductory Problems".into()),
                    members: count,
                    ..one.clone()
                })
                .collect();
            let line = prompt_line(&candidates);
            let members = (1..=count.min(10))
                .map(|k| format!("{k} (challenge)"))
                .collect::<Vec<_>>()
                .join(", ");
            assert_eq!(
                line,
                format!(
                    "Fetch failed for {count} of {count} members of CSES section Introductory Problems: {members}{}. Create them without samples? [y/N] ",
                    if count == 12 { ", and 2 more" } else { "" }
                )
            );
        }
        for yes in ["y", "YES", " yes ", "y\n"] {
            assert!(approves(yes));
        }
        for no in ["n", "", "\n", "yess"] {
            assert!(!approves(no));
        }
        let cancel = crate::supervisor::CancelToken::new();
        cancel.cancel();
        assert_eq!(prompt(&[one], &cancel), fetch::Approval::Cancelled);
    }
}
