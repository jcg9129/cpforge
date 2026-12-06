//! Fetch provenance records. Schema classification precedes all field decoding.
use super::{Record, classify_tool_record};
use std::collections::BTreeSet;
use toml_edit::{DocumentMut, Item, TableLike};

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

#[derive(Debug)]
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
        ],
    )?;
    let transaction = string(table, "txn")?;
    if !txn(transaction) {
        return Err("invalid txn".into());
    }
    let identity = string(table, "identity")?;
    crate::names::ProblemIdentity::parse(identity).map_err(|e| e.to_string())?;
    if !["committed", "rolled_back", "conflict", "failed"].contains(&string(table, "outcome")?)
        || !time(string(table, "fetched_at")?)
        || string(table, "url")?.is_empty()
    {
        return Err("invalid history header".into());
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
        if items.len() > 256 {
            return Err("too many files".into());
        }
        for file in items {
            keys(file, &["path", "sha256", "side", "ordinal", "role", "test"])?;
            let path = string(file, "path")?;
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
    Ok(History {
        txn: transaction.into(),
        identity: identity.into(),
        files,
    })
}

pub(crate) fn classify_history(bytes: &[u8]) -> Record<History, String> {
    classify_tool_record(bytes, 1, fields)
}
