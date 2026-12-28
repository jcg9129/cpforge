//! Fetch provenance records. Schema classification precedes all field decoding.
use super::{Record, classify_tool_record};
use std::collections::BTreeSet;
use toml_edit::{DocumentMut, Item, TableLike};

mod asset;
pub(crate) mod download;
pub(crate) mod engine;
mod inspect;
mod observe;
pub(crate) use observe::downloads;
mod journal;
pub(crate) mod placeholder;
mod status;
pub(crate) use inspect::{Incomplete, incomplete};
pub(crate) use journal::read_journal;
#[cfg(test)]
pub(crate) use status::Status;
pub(crate) use status::read_status;
pub(crate) use status::{FetchState, FetchStateToken, fetch_state, inspect_status};

pub(crate) fn hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn time(value: &str) -> bool {
    value.len() == 20 && value.ends_with('Z') && crate::organisation::timestamp_valid(value)
}
pub(crate) fn txn(value: &str) -> bool {
    super::job::JobId::parse(value).is_ok()
}
pub(crate) fn ordinal(value: i64) -> bool {
    (1..=64).contains(&value)
}
fn keys(table: &dyn TableLike, allowed: &[&str]) -> Result<(), String> {
    for (key, _) in table.iter() {
        if !allowed.contains(&key) {
            return Err(format!("unknown key {key}"));
        }
    }
    Ok(())
}
fn string<'a>(table: &'a dyn TableLike, key: &str) -> Result<&'a str, String> {
    table
        .get(key)
        .and_then(Item::as_str)
        .ok_or_else(|| format!("missing or invalid {key}"))
}
fn number(table: &dyn TableLike, key: &str) -> Result<i64, String> {
    table
        .get(key)
        .and_then(Item::as_integer)
        .filter(|n| ordinal(*n))
        .ok_or_else(|| format!("invalid {key}"))
}

#[derive(Clone, Debug)]
pub(crate) struct PublishedFile {
    pub path: String,
    pub sha256: String,
    pub role: String,
}
#[derive(Debug)]
pub(crate) struct History {
    pub txn: String,
    pub identity: String,
    pub files: Vec<PublishedFile>,
    pub outcome: String,
    document: DocumentMut,
}

fn fields(doc: &DocumentMut) -> Result<History, String> {
    let table = doc.as_table();
    keys(
        table,
        &[
            "schema",
            "txn",
            "identity",
            "outcome",
            "fetched_at",
            "url",
            "pair",
            "file",
            "checker_previous_txn",
            "attachment_previous_txn",
            "provenance",
        ],
    )?;
    let transaction = string(table, "txn")?;
    if !txn(transaction) {
        return Err("invalid txn".into());
    }
    let identity = string(table, "identity")?;
    crate::names::ProblemIdentity::parse(identity).map_err(|e| e.to_string())?;
    let outcome = string(table, "outcome")?;
    if !["committed", "rolled_back", "conflict", "failed"].contains(&outcome)
        || !time(string(table, "fetched_at")?)
        || (string(table, "url")?.is_empty() && !identity.starts_with("local:"))
        || string(table, "url")?.len() > 2048
    {
        return Err("invalid history header".into());
    }
    match (doc["schema"].as_integer(), table.get("provenance")) {
        (Some(1), None) => {}
        (Some(2), Some(provenance)) => {
            let p = provenance.as_table_like().ok_or("invalid provenance")?;
            keys(
                p,
                &[
                    "source",
                    "url",
                    "final_url",
                    "fetched_at",
                    "body_sha256",
                    "from_cache",
                ],
            )?;
            if !["file", "companion"].contains(&string(p, "source")?)
                || string(p, "url")? != string(table, "url")?
                || string(p, "final_url")? != string(table, "url")?
                || string(p, "fetched_at")? != string(table, "fetched_at")?
                || !hash(string(p, "body_sha256")?)
                || p.get("from_cache").and_then(Item::as_bool) != Some(false)
            {
                return Err("invalid file/companion provenance".into());
            }
        }
        _ => return Err("provenance disagrees with history schema".into()),
    }
    let mut ordinals = BTreeSet::new();
    if let Some(pairs) = table.get("pair") {
        let pairs = pairs.as_array_of_tables().ok_or("invalid pair list")?;
        if pairs.len() > 64 {
            return Err("too many pairs".into());
        }
        for pair in pairs {
            keys(pair, &["ordinal", "outcome"])?;
            if !ordinals.insert(number(pair, "ordinal")?)
                || ![
                    "added",
                    "removed_locally",
                    "unchanged",
                    "updated",
                    "kept_edited",
                    "removed_upstream",
                ]
                .contains(&string(pair, "outcome")?)
            {
                return Err("invalid pair".into());
            }
        }
    }
    let mut files = Vec::new();
    let mut paths = BTreeSet::new();
    let mut counts = std::collections::BTreeMap::<i64, usize>::new();
    if let Some(items) = table.get("file") {
        let items = items.as_array_of_tables().ok_or("invalid file list")?;
        if items.len() > 257 {
            return Err("too many files".into());
        }
        for file in items {
            keys(file, &["path", "sha256", "side", "ordinal", "role", "test"])?;
            let path = string(file, "path")?;
            if let Some(asset) = asset::RootAsset::ALL.into_iter().find(|a| a.path() == path) {
                keys(file, &["path", "sha256", "side", "role"])?;
                let sha256 = string(file, "sha256")?;
                let role = string(file, "role")?;
                if asset::RootAsset::for_identity(identity) != Some(asset)
                    || !hash(sha256)
                    || string(file, "side")? != asset.key()
                    || role
                        != if outcome == "committed" {
                            asset.key()
                        } else {
                            "unreferenced"
                        }
                    || !paths.insert(crate::names::collision_key(path))
                {
                    return Err("invalid checker provenance".into());
                }
                files.push(PublishedFile {
                    path: path.into(),
                    sha256: sha256.into(),
                    role: role.into(),
                });
                continue;
            }
            let component = path.strip_prefix("tests/").ok_or("invalid file path")?;
            crate::names::PortableComponent::new(component).map_err(|e| e.to_string())?;
            if path.len() > 255 || !paths.insert(crate::names::collision_key(path)) {
                return Err("invalid or duplicate file path".into());
            }
            let ordinal = number(file, "ordinal")?;
            let count = counts.entry(ordinal).or_default();
            *count += 1;
            if *count > 4 || !ordinals.contains(&ordinal) {
                return Err("invalid file ordinal".into());
            }
            let sha256 = string(file, "sha256")?;
            let role = string(file, "role")?;
            if (outcome == "committed") == (role == "unreferenced") {
                return Err("file role disagrees with transaction outcome".into());
            }
            if !hash(sha256)
                || !["input", "answer"].contains(&string(file, "side")?)
                || ![
                    "registered",
                    "superseded",
                    "unregistered-upstream",
                    "unreferenced",
                ]
                .contains(&role)
            {
                return Err("invalid file provenance".into());
            }
            if let Some(test) = file.get("test") {
                crate::names::Identifier::new(test.as_str().ok_or("invalid test")?)
                    .map_err(|e| e.to_string())?;
            }
            files.push(PublishedFile {
                path: path.into(),
                sha256: sha256.into(),
                role: role.into(),
            });
        }
    }
    if outcome != "committed" && files.is_empty() {
        return Err("a non-committed history requires published files".into());
    }
    for asset in asset::RootAsset::ALL {
        if let Some(previous) = table.get(asset.previous()) {
            if !previous
                .as_str()
                .is_some_and(|p| txn(p) && p != transaction)
                || asset::RootAsset::for_identity(identity) != Some(asset)
                || !files.iter().any(|f| f.path == asset.path())
            {
                return Err("invalid checker predecessor".into());
            }
        }
    }
    Ok(History {
        txn: transaction.into(),
        identity: identity.into(),
        files,
        outcome: outcome.into(),
        document: doc.clone(),
    })
}

/// These two fetch records retain schema-1 readers. The general storage
/// classifier intentionally accepts exactly one version, so dispatch from the
/// same bounded byte snapshot before decoding any fields.
fn classify_versioned<T>(
    bytes: &[u8],
    decode: impl Fn(&DocumentMut) -> Result<T, String>,
) -> Record<T, String> {
    match classify_tool_record(bytes, 2, &decode) {
        Record::Malformed(super::MalformedRecord::SchemaTooOld { schema: 1, .. }) => {
            classify_tool_record(bytes, 1, decode)
        }
        other => other,
    }
}
fn read_versioned<T>(
    path: &std::path::Path,
    decode: impl Fn(&DocumentMut) -> Result<T, String>,
) -> Record<T, String> {
    match super::read_record_bytes(path) {
        super::RecordBytes::Present(bytes) => classify_versioned(&bytes, decode),
        super::RecordBytes::Missing => Record::Missing,
        super::RecordBytes::Unreadable(error) => Record::Unreadable(error),
        super::RecordBytes::TooLarge => Record::Malformed(super::MalformedRecord::TooLarge {
            limit: super::RECORD_SIZE_LIMIT,
        }),
    }
}

pub(crate) fn classify_history(bytes: &[u8]) -> Record<History, String> {
    classify_versioned(bytes, fields)
}

pub(crate) fn read_history(path: &std::path::Path) -> Record<History, String> {
    read_versioned(path, fields)
}

/// The caller supplies a checked problem directory component, never a path.
pub(crate) fn directory(
    root: &std::path::Path,
    problem: &crate::names::Identifier,
) -> std::path::PathBuf {
    root.join(".cpforge").join("fetch").join(problem.as_str())
}

impl History {
    /// Durable provenance is never replaced, including an invalid existing record.
    #[allow(dead_code)] // Storage writer seam, consumed by the problem transaction.
    pub(crate) fn publish(
        &self,
        guard: &super::WorkspaceGuard<'_>,
        problem: &crate::names::Identifier,
    ) -> Result<super::Published, super::StorageError> {
        #[cfg(feature = "storage-test-hooks")]
        let test_guard = guard.fetch_test_step("history");
        #[cfg(feature = "storage-test-hooks")]
        let guard = &test_guard;
        binding(&self.identity, problem)?;
        let bytes = encoded(&self.document)?;
        let path = guard.create_dir_all(directory(guard.root(), problem))?;
        super::publish_file_noclobber(guard, path.join(format!("txn-{}.toml", self.txn)), &bytes)
    }
}

fn binding(identity: &str, problem: &crate::names::Identifier) -> Result<(), super::StorageError> {
    if crate::names::ProblemIdentity::parse(identity).is_ok_and(|id| id.name() == problem) {
        Ok(())
    } else {
        Err(super::StorageError::io(
            "fetch record",
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "identity does not match fetch directory",
            ),
        ))
    }
}

fn encoded(doc: &DocumentMut) -> Result<Vec<u8>, super::StorageError> {
    let bytes = doc.to_string().into_bytes();
    if bytes.len() > super::RECORD_SIZE_LIMIT {
        return Err(super::StorageError::io(
            "fetch record",
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "record_too_large"),
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) mod placeholder_tests;
