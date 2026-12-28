//! Complete, bounded intent records. Decoding never consults download storage.
use super::asset::RootAsset;
use std::collections::BTreeSet;
use std::path::Path;

use toml_edit::{ArrayOfTables, DocumentMut, Item, TableLike, value};

use super::{History, PublishedFile, fields, hash, keys, number, string, txn};
use crate::storage::{self, Record, StorageError, WorkspaceGuard};

#[derive(Debug)]
pub(crate) struct Journal {
    pub txn: String,
    pub identity: String,
    pub create: bool,
    pub planned: Vec<PublishedFile>,
    pub(super) document: DocumentMut,
}

fn table<'a>(parent: &'a dyn TableLike, key: &str) -> Result<&'a dyn TableLike, String> {
    parent
        .get(key)
        .and_then(Item::as_table_like)
        .ok_or_else(|| format!("invalid {key} table"))
}

fn list<'a>(
    parent: &'a dyn TableLike,
    key: &str,
    bound: usize,
) -> Result<Option<&'a ArrayOfTables>, String> {
    parent
        .get(key)
        .map(|item| {
            item.as_array_of_tables()
                .filter(|items| items.len() <= bound)
                .ok_or_else(|| format!("invalid or oversized {key} list"))
        })
        .transpose()
}

fn digest_or(table: &dyn TableLike, key: &str, sentinel: &str) -> Result<(), String> {
    let text = string(table, key)?;
    if text == sentinel || hash(text) {
        Ok(())
    } else {
        Err(format!("invalid {key} digest"))
    }
}

fn identifier(table: &dyn TableLike, key: &str) -> Result<String, String> {
    let text = string(table, key)?;
    crate::names::Identifier::new(text).map_err(|e| e.to_string())?;
    Ok(crate::names::collision_key(text))
}

fn path(table: &dyn TableLike, key: &str) -> Result<(), String> {
    let text = string(table, key)?;
    let name = text.strip_prefix("tests/").ok_or("invalid test path")?;
    crate::names::PortableComponent::new(name).map_err(|e| e.to_string())?;
    if text.len() > 255 {
        return Err("test path too long".into());
    }
    Ok(())
}

fn planned_name(name: &str, ordinal: i64) -> bool {
    let Some(stem) = name
        .strip_prefix("tests/")
        .and_then(|name| name.strip_suffix(".in"))
    else {
        return false;
    };
    let base = format!("sample-{ordinal}");
    if stem == base {
        return true;
    }
    let prefix = format!("{base}.r");
    stem.strip_prefix(prefix.as_str()).is_some_and(|revision| {
        !revision.starts_with('0')
            && !revision.is_empty()
            && revision != "1"
            && revision.bytes().all(|b| b.is_ascii_digit())
    })
}

fn download(parent: &dyn TableLike, key: &str) -> Result<crate::tests_store::Download, String> {
    let item = table(parent, key)?;
    keys(
        item,
        &[
            "input_sha256",
            "answer_sha256",
            "ordinal",
            "fetched_at",
            "txn",
        ],
    )?;
    crate::tests_store::download(parent.get(key).expect("validated download table"))
}

fn catalog(parent: &dyn TableLike) -> Result<(), String> {
    let catalog = table(parent, "catalog")?;
    keys(catalog, &["upstream_samples", "max_ordinal", "op"])?;
    let count = |key| {
        catalog
            .get(key)
            .and_then(Item::as_integer)
            .filter(|n| (0..=64).contains(n))
            .ok_or_else(|| format!("invalid {key}"))
    };
    if count("upstream_samples")? > count("max_ordinal")? {
        // A zero-sample refetch preserves both counters, including a maximum
        // lowered by hand, while it may still update available metadata.
        let preserves_set = parent.get("create").and_then(Item::as_bool) == Some(false)
            && parent.get("planned").is_none()
            && catalog.get("op").is_none()
            && parent.get("history").and_then(|h| h.get("pair")).is_none()
            && parent
                .get("base")
                .and_then(|b| b.get("entry"))
                .and_then(Item::as_array_of_tables)
                .is_some_and(|entries| !entries.is_empty());
        if !preserves_set {
            return Err("max_ordinal below upstream_samples".into());
        }
    }
    let mut ids = BTreeSet::new();
    let mut paths = BTreeSet::new();
    for op in list(catalog, "op", 64)?.into_iter().flatten() {
        let kind = string(op, "kind")?;
        let allowed: &[&str] = match kind {
            "add" => &["kind", "id", "input", "answer", "download"],
            "replace" => &[
                "kind",
                "id",
                "input",
                "answer",
                "download",
                "expect_input",
                "expect_answer",
                "expect_download",
            ],
            "disable" => &["kind", "id", "expect_download"],
            _ => return Err("invalid catalog operation".into()),
        };
        keys(op, allowed)?;
        if !ids.insert(identifier(op, "id")?) {
            return Err("duplicate operation id".into());
        }
        if kind != "disable" {
            for key in ["input", "answer"] {
                path(op, key)?;
                if !paths.insert(crate::names::collision_key(string(op, key)?)) {
                    return Err("duplicate operation path".into());
                }
            }
            download(op, "download")?;
        }
        if kind == "replace" {
            path(op, "expect_input")?;
            path(op, "expect_answer")?;
        }
        if kind != "add" {
            download(op, "expect_download")?;
        }
    }
    Ok(())
}

fn metadata(parent: &dyn TableLike) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for diff in list(parent, "metadata", 6)?.into_iter().flatten() {
        keys(diff, &["field", "old", "new"])?;
        let field = string(diff, "field")?;
        if !seen.insert(field) {
            return Err("duplicate metadata field".into());
        }
        let new = diff.get("new").ok_or("missing metadata new value")?;
        let valid = match field {
            "url" => new
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.len() <= 2048),
            "title" | "group" => new.as_str().is_some_and(|s| s.len() <= 1024),
            "kind" => new.as_str().is_some_and(|s| s.len() <= 64),
            "limits.time_ms" | "limits.memory_bytes" => new
                .as_integer()
                .is_some_and(|n| (1..=9_007_199_254_740_992).contains(&n)),
            _ => false,
        };
        if !valid
            || diff.get("old").is_some_and(|old| {
                old.as_value().is_none()
                    || (old.as_str().is_some() && old.as_str() == new.as_str())
                    || (old.as_integer().is_some() && old.as_integer() == new.as_integer())
            })
        {
            return Err("invalid metadata diff".into());
        }
    }
    Ok(())
}

fn decode(doc: &DocumentMut) -> Result<Journal, String> {
    let root = doc.as_table();
    keys(
        root,
        &[
            "schema",
            "txn",
            "identity",
            "create",
            "phase",
            "base",
            "planned",
            "checker",
            "attachment",
            "catalog",
            "metadata",
            "metadata_step",
            "history",
        ],
    )?;
    let transaction = string(root, "txn")?;
    if !txn(transaction) {
        return Err("invalid txn".into());
    }
    let identity = string(root, "identity")?;
    crate::names::ProblemIdentity::parse(identity).map_err(|e| e.to_string())?;
    let create = root
        .get("create")
        .and_then(Item::as_bool)
        .ok_or("invalid create")?;
    let phase = string(root, "phase")?;
    match phase {
        "files" if root.get("metadata_step").is_none() => {}
        "metadata" if !create => {
            let step = table(root, "metadata_step")?;
            keys(step, &["after_sha256"])?;
            if !hash(string(step, "after_sha256")?) {
                return Err("invalid metadata digest".into());
            }
            if list(root, "metadata", 6)?.is_none_or(ArrayOfTables::is_empty) {
                return Err("metadata phase without diff".into());
            }
        }
        _ => return Err("invalid journal phase".into()),
    }
    let base = table(root, "base")?;
    keys(
        base,
        &["problem", "catalog", "entry", "checker", "attachment"],
    )?;
    for asset in RootAsset::ALL {
        if base.get(asset.key()).is_some() {
            if RootAsset::for_identity(identity) != Some(asset) {
                return Err("unexpected checker base".into());
            }
            if string(base, asset.key())? != "occupied" {
                digest_or(base, asset.key(), "missing")?;
            }
        }
    }
    digest_or(base, "problem", "absent")?;
    digest_or(base, "catalog", "absent")?;
    if create && (string(base, "problem")? != "absent" || string(base, "catalog")? != "absent") {
        return Err("creation with existing bases".into());
    }
    if !create && !hash(string(base, "problem")?) {
        return Err("refetch without a problem base".into());
    }
    let mut ids = BTreeSet::new();
    for entry in list(base, "entry", 64)?.into_iter().flatten() {
        if create {
            return Err("creation with download bases".into());
        }
        keys(entry, &["id", "input", "answer"])?;
        if !ids.insert(identifier(entry, "id")?) {
            return Err("duplicate base id".into());
        }
        digest_or(entry, "input", "missing")?;
        digest_or(entry, "answer", "missing")?;
    }
    catalog(root)?;
    metadata(root)?;
    let history = table(root, "history")?;
    keys(
        history,
        &[
            "fetched_at",
            "url",
            "pair",
            "file",
            "checker_previous_txn",
            "attachment_previous_txn",
            "provenance",
        ],
    )?;
    let mut body = DocumentMut::new();
    body["schema"] = doc["schema"].clone();
    body["txn"] = value(transaction);
    body["identity"] = value(identity);
    body["outcome"] = value("committed");
    for (key, item) in history.iter() {
        body[key] = item.clone();
    }
    let committed = fields(&body)?;
    let mut planned = Vec::new();
    let mut paths = BTreeSet::new();
    let mut previous = (0, 1);
    for file in list(root, "planned", 128)?.into_iter().flatten() {
        keys(file, &["path", "sha256", "side", "ordinal", "role"])?;
        path(file, "path")?;
        let name = string(file, "path")?;
        let digest = string(file, "sha256")?;
        let role = string(file, "role")?;
        let side = match string(file, "side")? {
            "input" => 0,
            "answer" => 1,
            _ => return Err("invalid planned side".into()),
        };
        let position = (number(file, "ordinal")?, side);
        let ordered = if side == 0 {
            previous.1 == 1 && position.0 > previous.0
        } else {
            previous == (position.0, 0)
        };
        if !ordered
            || (side == 0 && !planned_name(name, position.0))
            || !hash(digest)
            || !["registered", "unregistered-upstream"].contains(&role)
            || !paths.insert(crate::names::collision_key(name))
            || !body
                .get("file")
                .and_then(Item::as_array_of_tables)
                .into_iter()
                .flatten()
                .any(|f| {
                    f.get("path").and_then(Item::as_str) == Some(name)
                        && f.get("sha256").and_then(Item::as_str) == Some(digest)
                        && f.get("role").and_then(Item::as_str) == Some(role)
                        && f.get("side").and_then(Item::as_str)
                            == file.get("side").and_then(Item::as_str)
                        && f.get("ordinal").and_then(Item::as_integer) == Some(position.0)
                })
        {
            return Err("invalid planned file or history mismatch".into());
        }
        previous = position;
        planned.push(PublishedFile {
            path: name.into(),
            sha256: digest.into(),
            role: role.into(),
        });
    }
    if previous.1 != 1
        || committed.files.iter().any(|file| {
            file.role != "superseded"
                && !matches!(file.role.as_str(), "checker" | "attachment")
                && !planned
                    .iter()
                    .any(|p| p.path == file.path && p.sha256 == file.sha256 && p.role == file.role)
        })
    {
        return Err("incomplete planned pair or history mismatch".into());
    }
    for pair in planned.as_chunks::<2>().0 {
        if pair[0].role != pair[1].role
            || pair[0].path.strip_suffix(".in").is_none()
            || pair[0].path.strip_suffix(".in") != pair[1].path.strip_suffix(".ans")
        {
            return Err("planned files do not share a pair stem and role".into());
        }
    }
    for op in list(table(root, "catalog")?, "op", 64)?
        .into_iter()
        .flatten()
    {
        if ids.contains(&identifier(op, "id")?) == (string(op, "kind")? == "add") {
            return Err("catalog operation disagrees with base entries".into());
        }
        if string(op, "kind")? == "disable" {
            continue;
        }
        let download = download(op, "download")?;
        if download.txn != transaction || download.fetched_at != string(history, "fetched_at")? {
            return Err("operation download belongs to another response".into());
        }
        for (side, digest) in [
            ("input", download.input_sha256),
            ("answer", download.answer_sha256),
        ] {
            let name = string(op, side)?;
            if !list(root, "planned", 128)?.into_iter().flatten().any(|f| {
                f.get("path").and_then(Item::as_str) == Some(name)
                    && f.get("side").and_then(Item::as_str) == Some(side)
                    && f.get("ordinal").and_then(Item::as_integer)
                        == Some(i64::from(download.ordinal))
            }) {
                return Err("catalog download ordinal or side mismatch".into());
            }
            if !planned
                .iter()
                .any(|f| f.path == name && f.sha256 == digest && f.role == "registered")
            {
                return Err("catalog operation has no matching planned file".into());
            }
        }
    }
    for asset in RootAsset::ALL {
        if let Some(checker) = root.get(asset.key()) {
            let checker = checker.as_table_like().ok_or("invalid checker plan")?;
            keys(checker, &["base", "sha256"])?;
            digest_or(checker, "base", "missing")?;
            let sha256 = string(checker, "sha256")?;
            if RootAsset::for_identity(identity) != Some(asset)
                || !hash(sha256)
                || base.get(asset.key()).and_then(Item::as_str) != Some(string(checker, "base")?)
                || (create && string(checker, "base")? != "missing")
                || string(checker, "base")? == sha256
                || !committed
                    .files
                    .iter()
                    .any(|f| f.path == asset.path() && f.sha256 == sha256 && f.role == asset.key())
            {
                return Err("invalid checker plan or history mismatch".into());
            }
            planned.push(PublishedFile {
                path: asset.path().into(),
                sha256: sha256.into(),
                role: asset.key().into(),
            });
        } else if committed.files.iter().any(|f| f.role == asset.key()) {
            return Err("checker history without plan".into());
        }
    }
    Ok(Journal {
        txn: transaction.into(),
        identity: identity.into(),
        create,
        planned,
        document: doc.clone(),
    })
}

#[allow(dead_code)] // Byte classifier for the prepared-record transaction seam.
pub(crate) fn classify_journal(bytes: &[u8]) -> Record<Journal, String> {
    super::classify_versioned(bytes, decode)
}

pub(crate) fn read_journal(path: &Path) -> Record<Journal, String> {
    super::read_versioned(path, decode)
}

impl Journal {
    /// Only matching regular files establish publication; wrong bytes are user
    /// content and must never be recorded by a rollback.
    #[allow(dead_code)] // Present-set seam for reconciliation.
    pub(crate) fn present(&self, problem_dir: &Path) -> Vec<PublishedFile> {
        use sha2::{Digest, Sha256};
        use std::io::Read;
        self.planned
            .iter()
            .filter(|planned| {
                let path = if RootAsset::ALL.into_iter().any(|a| a.path() == planned.path) {
                    problem_dir.join(&planned.path)
                } else {
                    problem_dir
                        .join("tests")
                        .join(planned.path.strip_prefix("tests/").expect("validated path"))
                };
                let Ok(mut file) = crate::tests_store::open_regular(&path) else {
                    return false;
                };
                let mut hash = Sha256::new();
                let mut buffer = [0; 16 * 1024];
                loop {
                    match file.read(&mut buffer) {
                        Ok(0) => return format!("{:x}", hash.finalize()) == planned.sha256,
                        Ok(count) => hash.update(&buffer[..count]),
                        Err(_) => return false,
                    }
                }
            })
            .cloned()
            .collect()
    }

    /// Both live finish and recovery derive identical history from this body.
    #[allow(dead_code)] // Record seam for the transaction and its reconciler.
    pub(crate) fn history(
        &self,
        outcome: &str,
        present: &[PublishedFile],
    ) -> Result<History, String> {
        let mut doc = DocumentMut::new();
        doc["schema"] = self.document["schema"].clone();
        doc["txn"] = value(&self.txn);
        doc["identity"] = value(&self.identity);
        doc["outcome"] = value(outcome);
        let body = self.document["history"]
            .as_table_like()
            .expect("validated history");
        for (key, item) in body.iter() {
            if key != "file" || outcome == "committed" {
                doc[key] = item.clone();
            }
        }
        if outcome != "committed" {
            let mut files = ArrayOfTables::new();
            for planned in self
                .document
                .get("planned")
                .and_then(Item::as_array_of_tables)
                .into_iter()
                .flatten()
            {
                if present.iter().any(|f| {
                    Some(f.path.as_str()) == planned.get("path").and_then(Item::as_str)
                        && Some(f.sha256.as_str()) == planned.get("sha256").and_then(Item::as_str)
                }) {
                    let mut file = planned.clone();
                    file["role"] = value("unreferenced");
                    files.push(file);
                }
            }
            for asset in RootAsset::ALL {
                if present.iter().any(|f| f.path == asset.path()) {
                    let mut file = toml_edit::Table::new();
                    file["path"] = value(asset.path());
                    file["sha256"] = self.document[asset.key()]["sha256"].clone();
                    file["side"] = value(asset.key());
                    file["role"] = value("unreferenced");
                    files.push(file);
                } else {
                    doc.remove(asset.previous());
                }
            }
            if !files.is_empty() {
                doc["file"] = Item::ArrayOfTables(files);
            }
        }
        fields(&doc)
    }

    #[allow(dead_code)] // Initial no-clobber publication; the transaction owns replacement.
    pub(crate) fn publish(
        &self,
        guard: &WorkspaceGuard<'_>,
        problem: &crate::names::Identifier,
    ) -> Result<storage::Published, StorageError> {
        #[cfg(feature = "storage-test-hooks")]
        let test_guard = guard.fetch_test_step("journal");
        #[cfg(feature = "storage-test-hooks")]
        let guard = &test_guard;
        super::binding(&self.identity, problem)?;
        if self.document["phase"].as_str() != Some("files") {
            return Err(StorageError::io(
                "fetch journal",
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "initial journal must have files phase",
                ),
            ));
        }
        let bytes = super::encoded(&self.document)?;
        let directory = guard.create_dir_all(super::directory(guard.root(), problem))?;
        storage::publish_file_noclobber(guard, directory.join("journal.toml"), &bytes)
    }

    #[allow(dead_code)] // Durable phase change before publishing a prepared metadata edit.
    pub(crate) fn replace_metadata(
        &self,
        guard: &WorkspaceGuard<'_>,
        problem: &crate::names::Identifier,
        after_sha256: &str,
    ) -> Result<storage::Published, StorageError> {
        #[cfg(feature = "storage-test-hooks")]
        let test_guard = guard.fetch_test_step("journal_metadata");
        #[cfg(feature = "storage-test-hooks")]
        let guard = &test_guard;
        super::binding(&self.identity, problem)?;
        let mut doc = self.document.clone();
        doc["phase"] = value("metadata");
        let mut step = toml_edit::Table::new();
        step["after_sha256"] = value(after_sha256);
        doc["metadata_step"] = Item::Table(step);
        let bytes = super::encoded(&doc)?;
        if !matches!(classify_journal(&bytes), Record::Valid(_)) {
            return Err(StorageError::io(
                "fetch journal",
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid metadata phase"),
            ));
        }
        let path = super::directory(guard.root(), problem).join("journal.toml");
        storage::atomic_replace(guard, &path, &bytes, || {
            if matches!(read_journal(&path), Record::Valid(j) if j.txn == self.txn && j.identity == self.identity)
            {
                Ok(())
            } else {
                Err(storage::Conflict { path: path.clone() })
            }
        })
    }
}
