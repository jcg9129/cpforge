//! Pure restore admission. No paths are joined or opened here.
use super::{CLASSES, Value, array, digest, payload, snapshot_id, timestamp, wire};
use crate::names::{PortableComponent, ProblemIdentity, collision_key};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// A stable reason token and the manifest member or tree-relative entry it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestInvalid {
    pub reason: &'static str,
    pub entry: String,
}

impl ManifestInvalid {
    pub(super) fn new(reason: &'static str, entry: impl Into<String>) -> Self {
        Self {
            reason,
            entry: entry.into(),
        }
    }
}

impl fmt::Display for ManifestInvalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.entry, self.reason)
    }
}

impl std::error::Error for ManifestInvalid {}

/// An immutable view admitted by the §4.4 and §7.2 lexical checks.
/// Payload type, size and hash checks still belong to the later restore copier.
#[derive(Debug)]
pub struct ValidatedManifest<'a> {
    value: &'a Value,
    total_bytes: u64,
}

impl ValidatedManifest<'_> {
    pub fn value(&self) -> &Value {
        self.value
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }
}

/// Validate a value decoded by [`super::decode_restore_manifest`] or the §4.4
/// reader, against the snapshot directory's final component. This performs no I/O.
/// Raw JSON rejections (duplicates, UTF-8, fractions and byte cap) are the reader's
/// responsibility: a `Value` cannot retain duplicate keys or its encoded length.
pub fn validate_restore_manifest<'a>(
    value: &'a Value,
    snapshot_directory: &str,
) -> Result<ValidatedManifest<'a>, ManifestInvalid> {
    let invalid = ManifestInvalid::new;
    if !value.is_object() {
        return Err(invalid("expected_object", "manifest.json"));
    }
    let schema = value
        .get("schema")
        .ok_or_else(|| invalid("missing_member", "schema"))?;
    if schema.as_u64().is_some_and(|schema| schema > 1) {
        return Err(invalid("manifest_too_new", "schema"));
    }
    if schema.as_u64() != Some(1) {
        return Err(invalid("invalid_schema", "schema"));
    }
    let contest = string(value, "kind", "kind")? == "contest";
    if contest && value["document"] == "archive_manifest" {
        return Err(invalid("invalid_manifest_kind", "kind"));
    }
    for (member, expected, reason) in [
        (
            "document",
            if contest {
                "archive_contest_manifest"
            } else {
                "archive_manifest"
            },
            "invalid_document",
        ),
        (
            "kind",
            if contest { "contest" } else { "problem" },
            "invalid_manifest_kind",
        ),
    ] {
        if string(value, member, member)? != expected {
            return Err(invalid(reason, member));
        }
    }
    if !matches!(string(value, "platform", "platform")?, "unix" | "windows") {
        return Err(invalid("invalid_platform", "platform"));
    }
    let snapshot = string(value, "snapshot", "snapshot")?;
    if snapshot != snapshot_directory {
        return Err(invalid("snapshot_mismatch", "snapshot"));
    }
    if !snapshot.starts_with(if contest { "c-" } else { "p-" }) || !snapshot_id(snapshot) {
        return Err(invalid("invalid_snapshot", "snapshot"));
    }
    if !timestamp(string(value, "created_at", "created_at")?) {
        return Err(invalid("invalid_timestamp", "created_at"));
    }
    let identity = string(value, "identity", "identity")?;
    if identity.len() > 256 {
        return Err(invalid("identity_too_long", "identity"));
    }
    if contest && !identity.starts_with("local:") {
        crate::names::ContestIdentity::parse(identity)
            .map_err(|_| invalid("invalid_identity", "identity"))?;
    }
    let identity =
        ProblemIdentity::parse(identity).map_err(|_| invalid("invalid_identity", "identity"))?;
    let dir = string(value, "dir", "dir")?;
    if identity.name().as_str() != dir {
        return Err(invalid("identity_directory_mismatch", "dir"));
    }
    let total_bytes = entries(value)?;
    super::validate_fields(value).map_err(|reason| invalid(reason, "manifest.json"))?;
    if contest {
        super::contest::members(value).map_err(|reason| invalid(reason, "members"))?;
    }
    Ok(ValidatedManifest { value, total_bytes })
}

fn string<'a>(value: &'a Value, member: &str, entry: &str) -> Result<&'a str, ManifestInvalid> {
    let value = value
        .get(member)
        .ok_or_else(|| ManifestInvalid::new("missing_member", entry))?;
    value
        .as_str()
        .ok_or_else(|| ManifestInvalid::new("invalid_string", entry))
}

fn path_valid(path: &str) -> Result<(), &'static str> {
    if path.len() > payload::PATH_BYTES {
        return Err("path_too_long");
    }
    if path.starts_with("\\\\?\\") || path.starts_with("\\\\.\\") {
        return Err("path_verbatim");
    }
    if path.starts_with("//") || path.starts_with("\\\\") {
        return Err("path_unc");
    }
    if path.starts_with(['/', '\\']) {
        return Err("path_absolute");
    }
    if path.as_bytes().get(1) == Some(&b':') && path.as_bytes()[0].is_ascii_alphabetic() {
        return Err("path_drive");
    }
    if path.contains('\\') {
        return Err("path_separator");
    }
    if path.split('/').count() > payload::PATH_COMPONENTS {
        return Err("path_too_deep");
    }
    for component in path.split('/') {
        match component {
            "" => return Err("empty_component"),
            "." => return Err("dot_component"),
            ".." => return Err("parent_component"),
            _ => {}
        }
        PortableComponent::new(component).map_err(|_| "non_portable_component")?;
    }
    Ok(())
}

fn entries(value: &Value) -> Result<u64, ManifestInvalid> {
    let entries =
        array(value, "entries").map_err(|_| ManifestInvalid::new("invalid_entries", "entries"))?;
    if entries.len() > payload::ENTRY_LIMIT {
        return Err(ManifestInvalid::new("entry_limit", "entries"));
    }
    let mut paths = BTreeMap::new();
    let mut keys = BTreeSet::new();
    let mut previous = None;
    let mut total = 0;
    let mut metadata = false;
    for (index, entry) in entries.iter().enumerate() {
        let location = match (
            entry.get("tree").and_then(Value::as_str),
            entry.get("path").and_then(Value::as_str),
        ) {
            (Some(tree), Some(path)) => format!("{tree}/{path}"),
            _ => format!("entries[{index}]"),
        };
        let invalid = |reason| ManifestInvalid::new(reason, location.as_str());
        if !entry.is_object() {
            return Err(invalid("expected_object"));
        }
        for member in [
            "tree",
            "path",
            "kind",
            "class",
            "size",
            "sha256",
            "source_sha256",
            "exec",
        ] {
            if entry.get(member).is_none() {
                return Err(ManifestInvalid::new(
                    "missing_member",
                    format!("{location}/{member}"),
                ));
            }
        }
        let tree = string(entry, "tree", &location)?;
        let order = match tree {
            "contest" if value["kind"] == "contest" => 0,
            "problem" if value["kind"] == "problem" => 0,
            "fetch" if value["kind"] == "problem" => 1,
            "submit" if value["kind"] == "problem" => 2,
            _ => return Err(invalid("invalid_tree")),
        };
        let path = string(entry, "path", &location)?;
        path_valid(path).map_err(invalid)?;
        let directory = match string(entry, "kind", &location)? {
            "dir" => true,
            "file" => false,
            _ => return Err(invalid("invalid_entry_kind")),
        };
        let key: Vec<_> = path.split('/').map(collision_key).collect();
        if !keys.insert((tree, key)) {
            return Err(invalid("entry_collision"));
        }
        if path
            .rsplit_once('/')
            .is_some_and(|(parent, _)| paths.get(&(tree, parent)) != Some(&true))
        {
            return Err(invalid("missing_parent_directory"));
        }
        if previous.is_some_and(|last| last >= (order, path)) {
            return Err(invalid("invalid_entry_order"));
        }
        previous = Some((order, path));
        paths.insert((tree, path), directory);
        let exec = entry["exec"]
            .as_bool()
            .ok_or_else(|| invalid("invalid_exec"))?;
        if value["platform"] == "windows" && exec {
            return Err(invalid("invalid_windows_exec"));
        }
        let size = wire::read::read_u64(&entry["size"]).map_err(|_| invalid("invalid_size"))?;
        if directory {
            if size != 0 {
                return Err(invalid("directory_size"));
            }
            if !entry["class"].is_null() {
                return Err(invalid("directory_class"));
            }
            if !entry["sha256"].is_null() || !entry["source_sha256"].is_null() {
                return Err(invalid("directory_hash"));
            }
        } else {
            if !entry["class"]
                .as_str()
                .is_some_and(|class| CLASSES.contains(&class))
            {
                return Err(invalid("invalid_class"));
            }
            if !digest(&entry["sha256"]) {
                return Err(invalid("invalid_sha256"));
            }
            if size > payload::FILE_BYTES {
                return Err(invalid("file_size_limit"));
            }
            if tree == "problem" && path == "problem.toml" {
                metadata = true;
                if !digest(&entry["source_sha256"]) {
                    return Err(invalid("invalid_source_sha256"));
                }
            } else if tree == "contest" && path == "contest.toml" {
                metadata = true;
                if !entry["source_sha256"].is_null() {
                    return Err(invalid("unexpected_source_sha256"));
                }
            } else if !entry["source_sha256"].is_null() {
                return Err(invalid("unexpected_source_sha256"));
            }
            total += size;
            if total > payload::TOTAL_BYTES {
                return Err(invalid("total_size_limit"));
            }
        }
    }
    if !metadata {
        return Err(ManifestInvalid::new(
            if value["kind"] == "contest" {
                "missing_contest_metadata"
            } else {
                "missing_problem_metadata"
            },
            if value["kind"] == "contest" {
                "contest/contest.toml"
            } else {
                "problem/problem.toml"
            },
        ));
    }
    Ok(total)
}
