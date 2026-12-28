//! Loopback Competitive Companion receiver. Publication belongs to fetch's engine.
mod http;
mod payload;
use crate::{
    cli::ListenArgs,
    error::Error,
    exit::ExitCode,
    jobs::engine::CancelState,
    names::{Identifier, ProblemIdentity},
    report::{
        DocumentKind,
        wire::{self, ListenBatch, ListenDocument, ListenProblem},
    },
    storage::{
        WorkspaceLock,
        fetch::engine::{Attempt, ParsedProblem},
    },
    transport,
};
use payload::{Input, Payload};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io,
    net::TcpListener,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug)]
struct BatchState {
    size: usize,
    seen: BTreeMap<String, bool>,
}
impl BatchState {
    fn row(&self, id: &str) -> ListenBatch {
        ListenBatch {
            id: id.into(),
            received: self.seen.len(),
            size: self.size,
        }
    }
}

pub(crate) fn run(args: ListenArgs, config: Option<PathBuf>) -> Result<ExitCode, Error> {
    let mut delivery = transport::Delivery::stdout();
    if args.json || args.events {
        delivery.preflight()?;
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        execute(&args, config, &mut delivery)
    }));
    let result = match result {
        Ok(result) => result,
        Err(payload) => {
            if args.json || args.events {
                let _ = delivery.escaped_panic("listen");
            }
            std::panic::resume_unwind(payload)
        }
    };
    match result {
        Err(error)
            if (args.json || args.events)
                && error.class() != crate::error::FailureClass::Delivery =>
        {
            crate::stderrln!("cpf: error: {error}");
            let code = error.exit_code();
            let bytes = wire::encode_error(&wire::ErrorDocument {
                platform: transport::platform(),
                command: "listen".into(),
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
            delivery.document(&bytes)?;
            Ok(code)
        }
        other => other,
    }
}
fn encoded(value: wire::Result<Vec<u8>>) -> Result<Vec<u8>, Error> {
    value.map_err(|e| Error::Internal(e.to_string()))
}
fn execute(
    args: &ListenArgs,
    config: Option<PathBuf>,
    delivery: &mut transport::Delivery<io::Stdout>,
) -> Result<ExitCode, Error> {
    let root = crate::workspace_commands::root()?;
    let config = config.map(|p| {
        if p.is_absolute() {
            p
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| root.clone())
                .join(p)
        }
    });
    let lock = WorkspaceLock::new(&root)?;
    let alternative = if args.port == 10043 { 27121 } else { 10043 };
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, args.port)).map_err(|e| Error::Infrastructure(format!("cannot listen on 127.0.0.1:{}: {e}; try --port {alternative} (another Competitive Companion default port)", args.port)))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| Error::Infrastructure(e.to_string()))?;
    let cancel = CancelState::new();
    let signals = crate::cancel_signals::CancelSignals::install(cancel.clone())
        .map_err(|e| Error::Internal(e.to_string()))?;
    let mut report = ListenDocument {
        schema: 1,
        document: DocumentKind::Listen,
        platform: transport::platform().into(),
        port: args.port,
        cancelled: false,
        problems: Vec::new(),
        batches: Vec::new(),
    };
    let mut batches: BTreeMap<String, BatchState> = BTreeMap::new();
    let mut status = ExitCode::Success;
    if args.events {
        delivery.stream_line(&encoded(wire::encode_listen_header(transport::platform()))?)?;
    }
    crate::stderrln!("listening on 127.0.0.1:{}", args.port);
    while !cancel.token().is_cancelled() {
        let (mut stream, _) = match listener.accept() {
            Ok(connection) => connection,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Error::Infrastructure(format!("listen accept: {e}"))),
        };
        let bytes = match http::receive(&mut stream, args.port) {
            Ok(bytes) => bytes,
            Err((code, message)) => {
                reject(&mut stream, code, message);
                continue;
            }
        };
        let payload = match Payload::parse(&bytes) {
            Ok(payload) => payload,
            Err(_) => {
                reject(&mut stream, 400, "invalid Companion payload");
                continue;
            }
        };
        // Identity recognition is the same registry as fetch, including parserless sites.
        let remote = match crate::sites::resolve(&payload.url) {
            Ok(crate::sites::Resolved::Problem(p)) => Some(p),
            _ => None,
        };
        let key = remote
            .as_ref()
            .map(|p| p.identity.to_string())
            .unwrap_or_else(|| {
                if payload.url.is_empty() {
                    format!("name:{}", payload.name)
                } else {
                    format!("url:{}", payload.url)
                }
            });
        if let Some(batch) = &payload.batch {
            if let Some(state) = batches.get(&batch.id) {
                if state.size != batch.size {
                    reject(&mut stream, 400, "inconsistent batch size");
                    continue;
                }
                if let Some(stored) = state.seen.get(&key) {
                    http::respond(&mut stream, if *stored { 200 } else { 500 });
                    continue;
                }
                if state.seen.len() == state.size {
                    reject(&mut stream, 400, "batch already complete");
                    continue;
                }
            }
        }
        let local = remote.is_none();
        let mut identity = match remote {
            Some(p) => p.identity.to_string(),
            None => local_identity(&root, &payload.name, &lock)?,
        };
        let now = crate::organisation::now()?;
        let at = format!("{}Z", &now[..19]);
        let mut warnings = Vec::new();
        if matches!(payload.input, Some(Input::Regex { .. })) {
            warnings.push("regex input cannot be represented; io left unset".into());
        }
        if payload.interactive {
            warnings.push(
                "interactive problem: configure an interactor; sent tests were dropped".into(),
            );
        }
        let test_count = if payload.interactive {
            0
        } else {
            payload.tests.len()
        };
        let provenance = crate::sites::Provenance {
            source: Some("companion"),
            url: payload.url.clone(),
            final_url: payload.url.clone(),
            fetched_at: at.clone(),
            status: None,
            from_cache: false,
            body_sha256: format!("{:x}", Sha256::digest(&bytes)),
        };
        let mut retries = 0;
        let outcome = loop {
            // Test the allocation/prepare gap without changing production I/O.
            if local && retries == 0 {
                crate::storage::crash::stderr_barrier("listen.local_allocated");
            }
            let attempt = if local {
                Attempt::prepare_create_report(&lock, &identity, &at)
            } else {
                Attempt::prepare_report(&lock, &identity, &at)
            };
            if local && retries == 0 && attempt.is_ok() {
                crate::storage::crash::stderr_barrier("listen.local_prepared");
            }
            let outcome = match attempt {
                Ok(attempt) => {
                    let parsed = ParsedProblem {
                        identity: identity.clone(),
                        url: payload.url.clone(),
                        title: Some(payload.name.clone()),
                        kind: Some(
                            if payload.interactive {
                                "interactive"
                            } else {
                                "batch"
                            }
                            .into(),
                        ),
                        io: payload.io().map_err(Error::Internal)?,
                        time_ms: payload.time_limit,
                        memory_bytes: payload.memory_limit.map(|n| n * 1024 * 1024),
                        samples: if payload.interactive {
                            Vec::new()
                        } else {
                            payload
                                .tests
                                .iter()
                                .map(|t| {
                                    [t.input.as_bytes().to_vec(), t.output.as_bytes().to_vec()]
                                })
                                .collect()
                        },
                        checker: None,
                        attachment: None,
                        fetched_at: at.clone(),
                    };
                    attempt
                        .with_config_path(config.clone())
                        .with_provenance(&provenance)
                        .with_companion_group(payload.group.clone())
                        .finish(&lock, Ok(Box::new(parsed)), &at)
                }
                Err(refusal) => refusal,
            };
            // A new name may be taken before prepare or before commit. Neither
            // case may refetch it; allocate again, with bounded contention retries.
            if local
                && retries < 100
                && ((outcome.outcome == "refused"
                    && outcome.findings.iter().any(|f| f == "name_taken"))
                    || (outcome.outcome == "conflict"
                        && outcome.findings.iter().any(|f| f == "base_changed")))
            {
                retries += 1;
                identity = local_identity(&root, &payload.name, &lock)?;
                continue;
            }
            break outcome;
        };
        if outcome.partial() && status == ExitCode::Success {
            status = ExitCode::Partial;
        }
        warnings.extend(outcome.warnings);
        // Pair dispositions are report evidence; only exceptional findings
        // need extra warning lines during normal receipt progress.
        let findings = outcome.findings;
        let stored = matches!(outcome.outcome.as_str(), "committed" | "unchanged");
        if !stored && outcome.outcome != "conflict" {
            status = ExitCode::Workspace;
        }
        for finding in &findings {
            if (!stored || finding.starts_with("metadata_") || finding.ends_with("_pending"))
                && !warnings.contains(finding)
            {
                warnings.push(finding.clone());
            }
        }
        if stored && args.switch && !cancel.token().is_cancelled() {
            match crate::selection::switch_with_cancellation(
                &identity,
                config.clone(),
                false,
                Some(cancel.clone()),
            ) {
                Ok(code) if code != ExitCode::Success => status = code,
                Ok(_) => {}
                Err(error) => {
                    status = error.exit_code();
                    warnings.push(format!("switch failed: {error}"));
                }
            }
        }
        let batch = payload.batch.map(|batch| {
            let state = batches
                .entry(batch.id.clone())
                .or_insert_with(|| BatchState {
                    size: batch.size,
                    seen: BTreeMap::new(),
                });
            state.seen.insert(key, stored);
            state.row(&batch.id)
        });
        for warning in &warnings {
            crate::stderrln!("cpf: warning: {}", one_line(warning));
        }
        let suffix = batch.as_ref().map_or_else(String::new, |b| {
            format!("  [batch {}/{}]", b.received, b.size)
        });
        crate::stderrln!(
            "{} {}  {}  ({} test{}){}",
            if stored { "received" } else { "failed" },
            identity,
            payload.name,
            test_count,
            if test_count == 1 { "" } else { "s" },
            suffix
        );
        for finding in findings {
            if !warnings.contains(&finding) {
                warnings.push(finding);
            }
        }
        let row = ListenProblem {
            identity,
            title: payload.name,
            tests: test_count,
            outcome: if stored {
                outcome.outcome
            } else {
                "failed".into()
            },
            warnings,
            batch,
        };
        http::respond(&mut stream, if stored { 200 } else { 500 });
        if args.events {
            delivery.stream_line(&encoded(wire::encode_listen_receipt(
                report.problems.len() + 1,
                &row,
            ))?)?;
        }
        let complete = row
            .batch
            .as_ref()
            .is_none_or(|batch| batch.received == batch.size);
        report.problems.push(row);
        if args.once && complete {
            break;
        }
    }
    // Fold in a pending signal even if the control thread has not run yet.
    report.cancelled = cancel.cancellation().is_some();
    report.batches = batches.iter().map(|(id, b)| b.row(id)).collect();
    for batch in report.batches.iter().filter(|b| b.received < b.size) {
        crate::stderrln!(
            "cpf: partial batch: {}/{} problems received",
            batch.received,
            batch.size
        );
    }
    if report.cancelled {
        status = ExitCode::Cancelled;
    }
    if args.json {
        delivery.document(&encoded(wire::encode_listen(&report))?)?;
    } else if args.events {
        delivery.document(&encoded(wire::encode_listen_final(&report))?)?;
    }
    Ok(signals.finish(status))
}
fn reject(stream: &mut std::net::TcpStream, code: u16, message: &str) {
    crate::stderrln!("cpf: warning: rejected request ({code}): {message}");
    http::respond_rejected(stream, code);
}
fn one_line(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
fn local_identity(root: &Path, title: &str, lock: &WorkspaceLock) -> Result<String, Error> {
    let _guard = lock.acquire("listen local name")?;
    let mut slug = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 48 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-');
    let base = if Identifier::new(slug).is_ok() {
        slug
    } else {
        "problem"
    };
    for n in 1..=100000 {
        let name = Identifier::new(if n == 1 {
            base.to_owned()
        } else {
            format!("{base}-{n}")
        })
        .map_err(|e| Error::Internal(e.to_string()))?;
        let identity = ProblemIdentity::local(name.clone());
        let (resolution, _, _) =
            crate::selection::inspect_problem_for(root, &name, Some(&identity))?;
        if matches!(resolution, crate::names::Resolution::Create)
            && crate::workspace::layout::check_creation_key(root, "problems", &identity).is_ok()
        {
            return Ok(identity.to_string());
        }
    }
    Err(Error::Workspace(
        "cannot allocate a local problem name".into(),
    ))
}
