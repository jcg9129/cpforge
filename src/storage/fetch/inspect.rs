//! Read-only prefix of the reconciliation decision rules (§5.8.7).
use std::fs;
use std::path::Path;

use toml_edit::Item;

use super::journal::{Journal, read_journal};
use super::{directory, read_history};
use crate::storage::{self, Record};

#[derive(Debug)]
pub(crate) struct Incomplete {
    pub phase: &'static str,
    pub reason: Option<String>,
}

impl Incomplete {
    fn phase(phase: &'static str) -> Self {
        Self {
            phase,
            reason: None,
        }
    }
    fn undetermined(reason: impl Into<String>) -> Self {
        Self {
            phase: "undetermined",
            reason: Some(reason.into()),
        }
    }
    pub(crate) fn message(&self) -> String {
        self.reason.as_ref().map_or_else(
            || format!("fetch_incomplete: {}", self.phase),
            |reason| format!("fetch_incomplete: {}: {reason}", self.phase),
        )
    }
}

pub(crate) fn classification<T, E>(record: &Record<T, E>) -> &'static str {
    match record {
        Record::Missing => "missing",
        Record::Unreadable(_) => "unreadable",
        Record::Malformed(_) => "malformed",
        Record::TooNew { .. } => "too_new",
        Record::Valid(_) => "valid",
    }
}

/// A missing/dangling link is still a journal entry, never an absent intent.
pub(crate) fn incomplete(root: &Path, problem: &crate::names::Identifier) -> Option<Incomplete> {
    let directory = directory(root, problem);
    let path = directory.join("journal.toml");
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return Some(Incomplete::undetermined(e.to_string())),
        Ok(_) => {}
    }
    if let Err(error) = storage::checked_path(root, &path, false) {
        return Some(Incomplete::undetermined(error.to_string()));
    }
    let journal = match read_journal(&path) {
        Record::Valid(journal) => journal,
        other => {
            return Some(Incomplete::undetermined(format!(
                "journal {}",
                classification(&other)
            )));
        }
    };
    if crate::names::ProblemIdentity::parse(&journal.identity).is_ok_and(|id| id.name() != problem)
    {
        return Some(Incomplete::undetermined("journal identity mismatch"));
    }
    let path = directory.join(format!("txn-{}.toml", journal.txn));
    if let Err(error) = storage::checked_path(root, &path, false) {
        return Some(Incomplete::undetermined(format!(
            "history_blocked: {error}"
        )));
    }
    let history = read_history(&path);
    match history {
        Record::Valid(history)
            if history.txn == journal.txn && history.identity == journal.identity =>
        {
            if history.outcome == "committed" {
                return Some(Incomplete::phase("finished"));
            }
            if marker(root, problem, &journal) == Some(true) {
                Some(Incomplete::undetermined("fetch_inconsistent"))
            } else {
                Some(Incomplete::phase("finished"))
            }
        }
        Record::Missing => Some(match marker(root, problem, &journal) {
            Some(true) => Incomplete::phase("committed"),
            Some(false) => Incomplete::phase("pending"),
            None => Incomplete::undetermined("commit marker undeterminable"),
        }),
        other => Some(Incomplete::undetermined(format!(
            "history_blocked: {}: {}",
            path.display(),
            classification(&other)
        ))),
    }
}

pub(super) fn marker(
    root: &Path,
    _problem: &crate::names::Identifier,
    journal: &Journal,
) -> Option<bool> {
    let identity = crate::names::ProblemIdentity::parse(&journal.identity).ok()?;
    let directory = crate::workspace::layout::problem(root, &identity).ok()?;
    if journal.create {
        match fs::metadata(&directory) {
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Some(false);
            }
            Ok(m) if !m.is_dir() => return Some(false),
            Err(_) => return None,
            Ok(_) => {}
        }
        match storage::read_user_record(directory.join("problem.toml"), 1, |doc| {
            crate::workspace_files::check_problem(doc)?;
            crate::selection::problem_identity(doc)
        }) {
            Record::Valid(identity) if identity == journal.identity => {}
            Record::Valid(_) => return Some(false),
            _ => return None,
        }
    }
    let path = directory.join("tests.toml");
    // Decode and classify from one byte snapshot, so the marker and
    // catalog validity cannot come from different editor saves.
    match storage::read_record_bytes(&path) {
        storage::RecordBytes::Missing => Some(false),
        storage::RecordBytes::Present(bytes) => {
            if !matches!(
                crate::tests_store::classify_catalog(&bytes, &path),
                Record::Valid(_)
            ) {
                return None;
            }
            match storage::classify_user_record(&bytes, 1, |doc| {
                Ok::<_, String>(
                    doc.get("fetch")
                        .and_then(|f| f.get("txn"))
                        .and_then(Item::as_str)
                        .map(str::to_owned),
                )
            }) {
                Record::Valid(transaction) => {
                    Some(transaction.as_deref() == Some(journal.txn.as_str()))
                }
                _ => None,
            }
        }
        _ => None,
    }
}
