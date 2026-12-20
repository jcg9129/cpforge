use std::path::Path;

use toml_edit::{DocumentMut, Item};

use super::{keys, number, string, time, txn};
use crate::storage::{self, Record, WorkspaceGuard};

#[derive(Debug)]
pub(crate) struct Status {
    pub attempted_at: String,
    pub outcome: String,
    pub txn: Option<String>,
    pub recovered: bool,
    document: DocumentMut,
}

fn decode(doc: &DocumentMut) -> Result<Status, String> {
    let root = doc.as_table();
    keys(
        root,
        &[
            "schema",
            "attempted_at",
            "outcome",
            "txn",
            "recovered",
            "reason",
            "finding",
        ],
    )?;
    let attempted_at = string(root, "attempted_at")?;
    let outcome = string(root, "outcome")?;
    if !time(attempted_at)
        || ![
            "committed",
            "unchanged",
            "conflict",
            "refused",
            "failed",
            "rolled_back",
        ]
        .contains(&outcome)
        || string(root, "reason")?.len() > 1024
    {
        return Err("invalid status header".into());
    }
    let transaction = root
        .get("txn")
        .map(|item| item.as_str().filter(|s| txn(s)).ok_or("invalid status txn"))
        .transpose()?;
    let recovered = root
        .get("recovered")
        .and_then(Item::as_bool)
        .ok_or("invalid recovered flag")?;
    if let Some(items) = root.get("finding") {
        let findings = items
            .as_array_of_tables()
            .filter(|a| a.len() <= 128)
            .ok_or("invalid findings")?;
        for finding in findings {
            keys(finding, &["kind", "ordinal", "test"])?;
            if string(finding, "kind")?.is_empty() {
                return Err("empty finding kind".into());
            }
            if finding.contains_key("ordinal") {
                number(finding, "ordinal")?;
            }
            if finding.contains_key("test") {
                crate::names::Identifier::new(string(finding, "test")?)
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(Status {
        attempted_at: attempted_at.into(),
        outcome: outcome.into(),
        txn: transaction.map(str::to_owned),
        recovered,
        document: doc.clone(),
    })
}

pub(crate) fn read_status(path: &Path) -> Record<Status, String> {
    storage::read_tool_record(path, 1, decode)
}

impl Status {
    #[allow(dead_code)] // Validated construction for the storage transaction seam.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        match storage::classify_tool_record(bytes, 1, decode) {
            Record::Valid(status) => Ok(status),
            record => Err(format!("invalid fetch status: {record:?}")),
        }
    }

    /// A future schema is never downgraded, including a race before replacement.
    #[allow(dead_code)] // Attempt writer, independent of journal/history publication.
    pub(crate) fn replace(
        &self,
        guard: &WorkspaceGuard<'_>,
        problem: &crate::names::Identifier,
    ) -> Result<storage::Published, storage::StorageError> {
        #[cfg(feature = "storage-test-hooks")]
        let test_guard = guard.fetch_test_step("status");
        #[cfg(feature = "storage-test-hooks")]
        let guard = &test_guard;
        let directory = guard.create_dir_all(super::directory(guard.root(), problem))?;
        let path = directory.join("status.toml");
        storage::atomic_replace(guard, &path, &super::encoded(&self.document)?, || {
            if matches!(read_status(&path), Record::TooNew { .. }) {
                Err(storage::Conflict { path: path.clone() })
            } else {
                Ok(())
            }
        })
    }
}

#[derive(Debug)]
pub(crate) struct FetchState {
    pub record: &'static str,
    pub state: FetchStateToken,
    pub status: Option<Status>,
    pub incomplete: Option<super::Incomplete>,
}

pub(crate) fn inspect_status(
    root: &Path,
    identity: &crate::names::ProblemIdentity,
) -> Option<FetchState> {
    if matches!(identity, crate::names::ProblemIdentity::Local(_)) {
        return None;
    }
    let path = super::directory(root, identity.name()).join("status.toml");
    let record = match storage::checked_path(root, &path, false) {
        Ok(_) => read_status(&path),
        Err(error) => Record::Unreadable(std::io::Error::other(error)),
    };
    Some(FetchState {
        state: crate::workspace::layout::problem(root, identity)
            .map(|dir| fetch_state(&dir))
            .unwrap_or(FetchStateToken::Unknown),
        record: super::inspect::classification(&record),
        status: match record {
            Record::Valid(status) => Some(status),
            _ => None,
        },
        incomplete: super::incomplete(root, identity.name()),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FetchStateToken {
    Fetched,
    NotFetched,
    Unknown,
}
impl FetchStateToken {
    pub(crate) fn token(self) -> &'static str {
        match self {
            Self::Fetched => "fetched",
            Self::NotFetched => "not_fetched",
            Self::Unknown => "unknown",
        }
    }
}

/// Derive state from one committed catalog snapshot; never consult attempts.
pub(crate) fn fetch_state(problem_dir: &Path) -> FetchStateToken {
    let path = problem_dir.join("tests.toml");
    match storage::read_record_bytes(&path) {
        storage::RecordBytes::Missing => FetchStateToken::NotFetched,
        storage::RecordBytes::Present(bytes) => {
            if !matches!(
                crate::tests_store::classify_catalog(&bytes, &path),
                Record::Valid(_)
            ) {
                return FetchStateToken::Unknown;
            }
            match storage::classify_user_record(&bytes, 1, |doc| {
                Ok::<_, String>(doc.contains_key("fetch"))
            }) {
                Record::Valid(true) => FetchStateToken::Fetched,
                Record::Valid(false) => FetchStateToken::NotFetched,
                _ => FetchStateToken::Unknown,
            }
        }
        _ => FetchStateToken::Unknown,
    }
}
