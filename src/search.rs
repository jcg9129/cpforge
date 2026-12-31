//! Bounded, lock-free search and shared cancellable archive-reader delivery.
use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use crate::cli::SearchArgs;
use crate::error::Error;
use crate::exit::ExitCode;
use crate::jobs::engine::CancelState;
use crate::organisation_read::Source;
use crate::{report::wire, transport};

pub(crate) mod reader;

pub(super) const REASONS: [&str; 5] = [
    "entry_limit",
    "byte_limit",
    "notes_truncated",
    "unreadable_source",
    "cancelled",
];

#[derive(Clone, Debug)]
pub(crate) struct Hit {
    pub score: Option<i64>,
    pub problem: String,
    pub origin: &'static str,
    pub fields: Vec<&'static str>,
    pub notes_lines: Vec<u32>,
    pub notes_lines_dropped: u32,
    pub notes_truncated: bool,
    pub snapshot: Option<crate::archive::reader::Snapshot>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Results {
    pub hits: Vec<Hit>,
    pub findings: Vec<Source>,
    pub reasons: [bool; 5],
    pub entries: u32,
    pub bytes_read: u64,
    pub snapshots: Vec<crate::archive::reader::Summary>,
    pub no_roots: bool,
}
impl Results {
    pub fn reasons(&self) -> Vec<&'static str> {
        REASONS
            .into_iter()
            .zip(self.reasons)
            .filter_map(|(name, set)| set.then_some(name))
            .collect()
    }
}

pub(crate) fn run(args: SearchArgs, config: Option<PathBuf>) -> Result<ExitCode, Error> {
    run_reader(args, config, None)
}

pub(crate) fn archived_list(
    args: crate::cli::ListArgs,
    config: Option<PathBuf>,
) -> Result<ExitCode, Error> {
    let search = SearchArgs {
        terms: Vec::new(),
        filters: args.filters.clone(),
        no_notes: true,
        no_archives: false,
        root: args.root.clone(),
        json: args.json,
    };
    run_reader(search, config, Some(args))
}

fn run_reader(
    args: SearchArgs,
    config: Option<PathBuf>,
    listing: Option<crate::cli::ListArgs>,
) -> Result<ExitCode, Error> {
    let json = args.json;
    let command = if listing.is_some() { "ls" } else { "search" };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        deliver(args, config, listing)
    })) {
        Ok(result) => result,
        Err(payload) => {
            if json {
                let _ = transport::Delivery::stdout().escaped_panic(command);
            }
            std::panic::resume_unwind(payload)
        }
    }
}

fn deliver(
    mut args: SearchArgs,
    config: Option<PathBuf>,
    listing: Option<crate::cli::ListArgs>,
) -> Result<ExitCode, Error> {
    let command = if listing.is_some() { "ls" } else { "search" };
    let mut delivery = transport::Delivery::stdout();
    if args.json {
        delivery.preflight()?;
    }
    let prepared = args.filters.prepare();
    let ranked = args.filters.ranked();
    args.filters.query_archived = true;
    let cancel = CancelState::new();
    let signals = crate::cancel_signals::CancelSignals::install(cancel.clone())
        .map_err(|error| Error::Workspace(format!("cannot listen for cancellation: {error}")))?;
    let query_text = args.filters.query.clone();
    let terms = args.terms.clone();
    let notes = !args.no_notes;
    let json = args.json;
    let archives = !args.no_archives;
    let contest_mode = listing.as_ref().map(|args| args.contests);
    let shared = Arc::new(Mutex::new(Results::default()));
    let published = shared.clone();
    let stopping = cancel.clone();
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("cpf-search".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                prepared?;
                let root = crate::workspace_commands::root()?;
                if contest_mode.is_some() {
                    for status in &args.filters.status {
                        crate::organisation::vocabulary(
                            &root,
                            std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?,
                            config.clone(),
                            status,
                        )?;
                    }
                }
                reader::inspect(&root, &args, config, contest_mode, &stopping, &published)
            }));
            let _ = tx.send(result);
        })
        .map_err(|error| Error::Workspace(format!("cannot start search reader: {error}")))?;
    let result = loop {
        if cancel.cancellation().is_some() {
            break Ok(());
        }
        match rx.recv_timeout(Duration::from_millis(5)) {
            Ok(Ok(result)) => break result,
            Ok(Err(payload)) => std::panic::resume_unwind(payload),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(Error::Internal("search worker disconnected".into()));
            }
        }
    };
    let mut results = shared
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    if cancel.cancellation().is_some() {
        results.reasons[4] = true;
    }
    if ranked {
        results
            .hits
            .sort_by_key(|hit| std::cmp::Reverse(hit.score.unwrap_or(0)));
        results
            .snapshots
            .sort_by_key(|summary| std::cmp::Reverse(summary.score.unwrap_or(0)));
    }
    let outcome = match result {
        Ok(()) => {
            if json && contest_mode.is_some() && results.no_roots {
                crate::stderrln!("no roots are configured");
            }
            let bytes = if let Some(contests) = contest_mode {
                wire::encode_archived_ls(
                    transport::platform(),
                    contests,
                    &results,
                    query_text.as_deref(),
                )
            } else {
                wire::encode_search(
                    transport::platform(),
                    &terms,
                    notes,
                    archives,
                    &results,
                    query_text.as_deref(),
                )
            };
            crate::storage::crash::barrier("search.stdout");
            let delivered = if json {
                delivery.document(&bytes)
            } else {
                let output = if contest_mode.is_some() {
                    crate::archive::reader::human(&results)
                } else {
                    human(&results)
                };
                io::stdout()
                    .lock()
                    .write_all(output.as_bytes())
                    .and_then(|()| io::stdout().flush())
                    .map_err(|error| Error::Workspace(format!("cannot write search: {error}")))
            };
            if results.reasons.iter().any(|set| *set) {
                crate::stderrln!("{command} incomplete: {}", results.reasons().join(", "));
            }
            delivered.map(|()| {
                if results.reasons[4] {
                    ExitCode::Cancelled
                } else {
                    ExitCode::Success
                }
            })
        }
        Err(error) if json => {
            let exit = error.exit_code();
            let class = error.class();
            let bytes = wire::encode_error(&wire::ErrorDocument {
                platform: transport::platform(),
                command: command.into(),
                class,
                exit: i64::from(exit as u8),
                error: wire::DocumentError {
                    kind: class.token(),
                    message: error.to_string(),
                    path: None,
                },
                diagnostics: Vec::new(),
                diagnostics_dropped: 0,
            })
            .map_err(|error| Error::Internal(error.to_string()))?;
            crate::stderrln!("cpf: error: {error}");
            delivery.document(&bytes).map(|()| exit)
        }
        Err(error) => Err(error),
    };
    // Keep the listener through the delivery decision, including error paths.
    // A failed document must never fall through to orderly signal re-raising.
    let status = match &outcome {
        Ok(status) => *status,
        Err(error) => error.exit_code(),
    };
    let status = signals.finish(status);
    outcome.map(|_| status)
}

fn human(results: &Results) -> String {
    let mut output = String::new();
    for hit in &results.hits {
        let _ = writeln!(
            output,
            "{}\t{}\t{}\tnotes lines: {:?}\tnotes_truncated: {}",
            hit.problem,
            hit.snapshot.as_ref().map_or_else(
                || hit.origin.to_owned(),
                |snapshot| format!(
                    "snapshot {} {} {} complete={}",
                    snapshot.root.display(),
                    snapshot.path,
                    snapshot.id,
                    snapshot.complete
                )
            ),
            hit.fields.join(", "),
            hit.notes_lines,
            hit.notes_truncated
        );
    }
    if results.hits.is_empty() {
        output.push_str("no matches\n");
    }
    for finding in &results.findings {
        let _ = writeln!(
            output,
            "{}{}: {}: {}",
            finding.path.display(),
            finding
                .field
                .map_or(String::new(), |field| format!(" {field}")),
            finding.kind,
            finding.message
        );
    }
    output
}

fn contains(text: &str, terms: &[String]) -> Vec<bool> {
    let key = crate::names::collision_key(text);
    terms.iter().map(|term| key.contains(term)).collect()
}

pub(crate) fn match_problem(
    problem: &crate::organisation_read::Problem,
    notes: Option<&str>,
    truncated: bool,
    terms: &[String],
) -> Option<Hit> {
    let identity = problem.selected.identity.to_string();
    let fields = problem.fields();
    let mut matched = vec![false; terms.len()];
    let mut names = Vec::new();
    let mut lines = Vec::new();
    let mut dropped = 0;
    let tags =
        crate::organisation::tags(fields.and_then(|fields| fields.get("tags"))).unwrap_or_default();
    let stored = |field: &str| {
        fields
            .and_then(|fields| fields.get(field))
            .and_then(toml_edit::Item::as_str)
    };
    let mut values = vec![("identity", identity.clone())];
    for field in ["title", "url"] {
        if let Some(value) = stored(field) {
            values.push((field, value.to_owned()));
        }
    }
    // Tags are matched separately: substrings must not cross element boundaries.
    for value in tags {
        values.push(("tags", value));
    }
    if let Some(status) = stored("status").filter(|status| crate::cli::status_name(status).is_ok())
    {
        values.push(("status", status.to_owned()));
    }
    if let Some(notes) = notes {
        values.push(("notes", notes.to_owned()));
    }
    for (field, value) in values {
        let matches = contains(&value, terms);
        if matches.iter().any(|found| *found) && !names.contains(&field) {
            names.push(field);
        }
        for (found, value) in matched.iter_mut().zip(matches) {
            *found |= value;
        }
        if field == "notes" {
            for (index, line) in value.split('\n').enumerate() {
                if contains(line.strip_suffix('\r').unwrap_or(line), terms)
                    .iter()
                    .any(|found| *found)
                {
                    if lines.len() < 16 {
                        lines.push(index as u32 + 1);
                    } else {
                        dropped += 1;
                    }
                }
            }
        }
    }
    matched.iter().all(|found| *found).then_some(Hit {
        score: None,
        problem: identity,
        origin: "active",
        fields: names,
        notes_lines: lines,
        notes_lines_dropped: dropped,
        notes_truncated: truncated,
        snapshot: None,
    })
}

pub(super) fn source(path: &Path, kind: &'static str, message: impl ToString) -> Source {
    Source {
        path: path.to_owned(),
        kind,
        field: None,
        message: message.to_string(),
    }
}
