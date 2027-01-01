//! Explicit quarantine inspection and disposal. Retention is consulted only here.
use super::{io, list, maintenance};
use crate::cli::QuarantineCommand;
use crate::config;
use crate::error::Error;
use crate::exit::ExitCode;
use crate::storage::{self, Record};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

const DAY_MS: i64 = 86_400_000;

struct Quarantined {
    id: String,
    path: PathBuf,
    state: &'static str,
    open: bool,
    record: Option<serde_json::Value>,
    age_ms: Option<i64>,
}

impl Quarantined {
    fn summary(&self) -> String {
        let record = self.record.as_ref();
        let items = record.and_then(|r| r["items"].as_array());
        let bytes = items.and_then(|items| {
            items.iter().try_fold(0_u64, |total, item| {
                let field = if item["kind"] == "subtree" {
                    "bytes"
                } else {
                    "size"
                };
                total.checked_add(item[field].as_str()?.parse::<u64>().ok()?)
            })
        });
        let text = |value: Option<&str>| {
            value
                .map(|value| value.escape_debug().to_string())
                .unwrap_or_else(|| "?".into())
        };
        format!(
            "{} state={} created_at={} age_days={} origin={} snapshot={} items={} bytes={} unsettled={}",
            self.id,
            self.state,
            text(record.and_then(|r| r["created_at"].as_str())),
            self.age_ms
                .map_or_else(|| "?".into(), |age| age.div_euclid(DAY_MS).to_string()),
            text(record.and_then(|r| r["origin"]["identity"].as_str())),
            text(record.and_then(|r| r["origin"]["snapshot"].as_str())),
            items.map_or_else(|| "?".into(), |items| items.len().to_string()),
            bytes.map_or_else(|| "?".into(), |bytes| bytes.to_string()),
            items.map_or_else(
                || "?".into(),
                |items| items
                    .iter()
                    .filter(|item| item["outcome"] == "unsettled")
                    .count()
                    .to_string()
            ),
        )
    }
}

fn millis(text: &str) -> Result<i64, Error> {
    text.parse::<jiff::Timestamp>()
        .map(|time| time.as_millisecond())
        .map_err(|e| Error::Workspace(format!("clock: {e}")))
}

fn scan(root: &Path, now: i64) -> Result<Vec<Quarantined>, Error> {
    let parent = storage::checked_path(root, &root.join(".cpforge").join("quarantine"), false)?;
    let mut found = Vec::new();
    for path in list(&parent)? {
        let Some(id) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if storage::job::JobId::parse(id).is_err() {
            continue;
        }
        // Unexpected files and links are maintenance findings, never purge candidates.
        if storage::checked_path(root, &path, false).is_err()
            || !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && !storage::is_link(&m))
        {
            continue;
        }
        let transaction = root.join(".cpforge").join("archive").join(id);
        // Unreadable transaction metadata cannot prove that the owner is closed.
        let pending = storage::checked_path(root, &transaction, false).is_err()
            || !matches!(fs::symlink_metadata(transaction), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        let record = maintenance::quarantine_record(&path.join("record.json"), id);
        let (state, record) = match record {
            Record::Valid(value) => ("ready", Some(value)),
            Record::Missing if pending => ("pending", None),
            Record::Missing => ("record_missing", None),
            Record::Malformed(_) => ("malformed", None),
            Record::Unreadable(_) => ("unreadable", None),
            Record::TooNew { .. } => ("too_new", None),
        };
        let age_ms = record
            .as_ref()
            .and_then(|r| r["created_at"].as_str())
            .and_then(|time| millis(time).ok())
            .map(|created| now - created);
        found.push(Quarantined {
            id: id.to_owned(),
            path,
            state,
            open: pending,
            record,
            age_ms,
        });
    }
    Ok(found)
}

fn retention(root: &Path, cwd: &Path, config_path: Option<PathBuf>) -> Result<u64, Error> {
    let mut request = crate::workspace_files::request(root, cwd, root, config_path);
    request.problem_file = None;
    let loaded = config::load_config(&request);
    if loaded.has_errors() {
        return Err(Error::Workspace(
            loaded
                .diagnostics()
                .iter()
                .map(crate::human::diagnostic_message)
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }
    let node = loaded
        .merged()
        .at(&["archive", "quarantine", "retention_days"]);
    // User layers carry the validated Count; a raw scalar was range-checked
    // by phase-1 validation; an absent key takes the contract default (30).
    match node.map(|n| (&n.typed, &n.value)) {
        None => Ok(30),
        Some((Some(config::TypedValue::Count(days)), _)) => Ok(*days),
        Some((None, config::EffectiveValue::Scalar(config::RawValue::Integer(days))))
            if *days >= 0 =>
        {
            Ok(*days as u64)
        }
        _ => Err(Error::Workspace(
            "archive.quarantine.retention_days is unavailable".into(),
        )),
    }
}

fn select(entries: Vec<Quarantined>, ids: &[String], days: u64) -> Result<Vec<Quarantined>, Error> {
    // Validate the entire selection before renaming its first entry.
    for entry in &entries {
        if ids.contains(&entry.id) && (entry.open || entry.state == "too_new") {
            return Err(Error::Workspace(format!(
                "{}: {}; kept",
                entry.id,
                if entry.open { "pending" } else { entry.state }
            )));
        }
    }
    Ok(entries
        .into_iter()
        .filter(|entry| {
            if ids.is_empty() {
                !entry.open
                    && entry.state == "ready"
                    && entry
                        .age_ms
                        .is_some_and(|age| age >= (days as i64) * DAY_MS)
            } else {
                ids.contains(&entry.id)
            }
        })
        .collect())
}

fn stage(entry: &Quarantined) -> Result<Option<PathBuf>, Error> {
    let object = match storage::cleanup_inspect(&entry.path) {
        Ok(object) if object.kind == "dir" => object,
        Ok(_) => {
            return Err(Error::Workspace(format!(
                "{}: entry changed kind",
                entry.id
            )));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io(&entry.path, e)),
    };
    let target = entry.path.with_file_name(format!(".purge-{}", entry.id));
    if let Err(error) = storage::cleanup_move(&entry.path, &target, &object.object) {
        // A directory-sync error can follow a successful rename. Still reclaim
        // that exact object; reporting it as vanished would strand the purge.
        if storage::cleanup_inspect(&target).is_ok_and(|actual| actual.object == object.object) {
            crate::stderrln!(
                "cpf: purge {}: rename durability warning: {error}",
                entry.id
            );
        } else if matches!(fs::symlink_metadata(&entry.path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(None);
        } else {
            return Err(io(&entry.path, error));
        }
    }
    Ok(Some(target))
}

struct PurgeResult {
    entry: Quarantined,
    outcome: &'static str,
    error: Option<String>,
}

fn execute(
    command: QuarantineCommand,
    config_path: Option<PathBuf>,
) -> Result<(String, ExitCode), Error> {
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let root = crate::workspace::find_root(&cwd)?;
    let now = millis(&crate::organisation::now()?)?;
    let QuarantineCommand::Purge { ids, apply } = command else {
        let mut output = String::new();
        for entry in scan(&root, now)? {
            let _ = writeln!(output, "{}", entry.summary());
        }
        if output.is_empty() {
            output.push_str("quarantine is empty\n");
        }
        return Ok((output, ExitCode::Success));
    };
    let days = retention(&root, &cwd, config_path)?;
    let lock = storage::WorkspaceLock::new(&root)?;
    // Plans, like ls, do not acquire a lock or run recovery.
    let guard = if apply {
        let guard = lock.acquire("quarantine purge")?;
        crate::workspace_commands::recovery_warnings(&guard);
        Some(guard)
    } else {
        None
    };
    let selected = select(scan(&root, now)?, &ids, days)?;
    let mut results = Vec::new();
    let mut renamed = Vec::new();
    let mut partial = false;
    for entry in selected {
        let mut outcome = "would remove";
        let mut error = None;
        if apply {
            match stage(&entry) {
                Ok(Some(target)) => {
                    storage::crash::point("purge.renamed");
                    renamed.push((results.len(), target));
                    outcome = "renamed";
                }
                Ok(None) => outcome = "removed",
                Err(e) => {
                    partial = true;
                    outcome = "failed";
                    error = Some(e.to_string());
                }
            }
        }
        results.push(PurgeResult {
            entry,
            outcome,
            error,
        });
    }
    drop(guard);
    for (index, path) in renamed {
        let result = storage::remove_purge_tree(&root, &path);
        let error = match result {
            Ok(report) if report.errors.is_empty() && report.skipped.is_empty() => None,
            Ok(report) => Some(format!(
                "purge left {} errors and {} boundaries",
                report.errors.len(),
                report.skipped.len()
            )),
            Err(e) => Some(e.to_string()),
        };
        partial |= error.is_some();
        results[index].outcome = if error.is_some() { "failed" } else { "removed" };
        results[index].error = error;
    }
    let exit = if partial {
        ExitCode::Partial
    } else {
        ExitCode::Success
    };
    let mut output = String::new();
    for result in results {
        let _ = write!(output, "{} {}", result.outcome, result.entry.summary());
        if let Some(error) = result.error {
            let _ = write!(output, ": {}", error.escape_debug());
        }
        output.push('\n');
    }
    Ok((output, exit))
}

pub(crate) fn run(
    command: QuarantineCommand,
    config_path: Option<PathBuf>,
) -> Result<ExitCode, Error> {
    let (output, exit) = execute(command, config_path)?;
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(output.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|e| Error::Workspace(format!("cannot write quarantine report: {e}")))?;
    Ok(exit)
}
