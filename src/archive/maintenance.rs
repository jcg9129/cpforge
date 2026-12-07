//! Read-only archive diagnostics. Inspection never runs cleanup or takes a root lock.
use super::*;
use std::fmt::Write as _;
use storage::job::{self, ProbeOutcome};

type Json = serde_json::Value;

fn note(output: &mut String, root: &Path, path: &Path, message: impl std::fmt::Display) {
    let path = path.strip_prefix(root).unwrap_or(path);
    let _ = writeln!(output, "{}: {message}", path.display());
}
fn entries(root: &Path, path: &Path, output: &mut String) -> Vec<PathBuf> {
    match storage::checked_path(root, path, false)
        .map_err(|e| e.to_string())
        .and_then(|path| list(&path).map_err(|e| e.to_string()))
    {
        Ok(paths) => paths,
        Err(error) => {
            note(output, root, path, format!("unreadable: {error}; kept"));
            Vec::new()
        }
    }
}
fn directory(root: &Path, path: &Path, output: &mut String) -> bool {
    if storage::checked_path(root, path, false).is_ok()
        && fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !storage::is_link(&m))
    {
        true
    } else {
        note(
            output,
            root,
            path,
            "unexpected entry (expected directory); kept",
        );
        false
    }
}
fn classification<T, E: std::fmt::Display>(record: &Record<T, E>) -> String {
    match record {
        Record::Valid(_) => "valid (schema 1)".into(),
        Record::Missing => "missing".into(),
        Record::Unreadable(e) => format!("unreadable: {e}; kept"),
        Record::Malformed(e) => format!("malformed: {e}; kept"),
        Record::TooNew { schema, supported } => {
            format!("too_new: schema {schema}, supported {supported}; kept")
        }
    }
}
fn json_record(path: &Path, limit: usize, kind: &str) -> Record<Json, String> {
    let bytes = match cleanup::replay::bytes(path, limit) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Record::Missing,
        Err(e) => return Record::Unreadable(std::io::Error::other(e.to_string())),
    };
    let value = match wire::read::read_json(&bytes) {
        Ok(value) => value,
        Err(e) => return Record::Malformed(storage::MalformedRecord::Fields(e.to_string())),
    };
    match value["schema"].as_i64() {
        Some(schema) if schema > 1 => Record::TooNew {
            schema,
            supported: 1,
        },
        Some(1)
            if value["document"] == kind
                && matches!(value["platform"].as_str(), Some("unix" | "windows")) =>
        {
            Record::Valid(value)
        }
        _ => Record::Malformed(storage::MalformedRecord::Fields(
            "invalid record envelope".into(),
        )),
    }
}

fn decimal(value: &Json) -> bool {
    value
        .as_str()
        .is_some_and(|s| s.parse::<u64>().is_ok_and(|n| n.to_string() == s))
}
fn quarantine_valid(value: &Json, id: &str) -> bool {
    let Some(items) = value["items"].as_array() else {
        return false;
    };
    if value["id"] != id
        || items.len() > 56_390
        || !value["created_at"]
            .as_str()
            .is_some_and(|s| matches!(s.len(), 20 | 24) && crate::organisation::timestamp_valid(s))
        || value["origin"]["kind"] != "archive"
    {
        return false;
    }
    let origin = &value["origin"];
    if origin["identity"].is_null() {
        if ["identity", "dir", "snapshot", "snapshot_path"]
            .iter()
            .any(|key| origin.get(key) != Some(&Json::Null))
        {
            return false;
        }
    } else {
        let identity = origin["identity"]
            .as_str()
            .and_then(|s| crate::names::ProblemIdentity::parse(s).ok());
        if identity.is_none_or(|id| {
            if origin["snapshot"]
                .as_str()
                .is_some_and(|s| s.starts_with("c-"))
            {
                origin["dir"]
                    .as_str()
                    .is_none_or(|s| crate::names::Identifier::new(s).is_err())
            } else {
                origin["dir"].as_str() != Some(id.name().as_str())
            }
        }) || !origin["snapshot"]
            .as_str()
            .is_some_and(manifest::snapshot_id)
            || !wire::decode_native(origin["snapshot_path"].to_string().as_bytes())
                .is_ok_and(|p| Path::new(&p).is_absolute())
        {
            return false;
        }
    }
    let mut seen = BTreeSet::new();
    for item in items {
        let Some(path) = item["path"].as_str() else {
            return false;
        };
        let pass = item["pass"].as_str().unwrap_or("");
        let tree = item["tree"].as_str().unwrap_or("");
        let kind = item["kind"].as_str().unwrap_or("");
        let relative = path.is_empty()
            || (path.len() <= 1024
                && path.split('/').count() <= 32
                && path
                    .split('/')
                    .all(|c| crate::names::PortableComponent::new(c).is_ok()));
        if item.to_string().len() > 1_600
            || !relative
            || !matches!(pass, "1" | "2" | "3" | "redirect" | "close")
            || !(matches!(tree, "problem" | "contest" | "fetch" | "submit")
                || (pass == "close" && matches!(tree, "retired" | "facts" | "trash" | "delete")))
            || !matches!(kind, "file" | "subtree" | "link" | "special")
            || (path.is_empty() && kind != "subtree" && pass != "close")
            || !decimal(&item["size"])
            || !item.get("sha256").is_some_and(|hash| {
                hash.is_null() || hash.as_str().is_some_and(storage::fetch::hash)
            })
            || !matches!(item["outcome"].as_str(), Some("quarantined" | "unsettled"))
            || cleanup::replay::reason(item, "reason")
                .ok()
                .flatten()
                .is_none()
            || (kind == "subtree" && (!decimal(&item["files"]) || !decimal(&item["bytes"])))
            || !seen.insert((pass, tree, path))
        {
            return false;
        }
    }
    true
}

/// The command and maintenance surfaces share schema-first classification.
pub(super) fn quarantine_record(path: &Path, id: &str) -> Record<Json, String> {
    match json_record(path, 1_048_576 + 56_390 * 1_600, "quarantine_record") {
        Record::Valid(value) if !quarantine_valid(&value, id) => Record::Malformed(
            storage::MalformedRecord::Fields("quarantine id or items".into()),
        ),
        record => record,
    }
}

pub(crate) fn transactions(root: &Path, locked: bool) -> String {
    let mut output = String::new();
    for path in entries(root, &root.join(".cpforge").join("archive"), &mut output) {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if job::JobId::parse(name).is_err() || !directory(root, &path, &mut output) {
            note(&mut output, root, &path, "unexpected archive entry; kept");
            continue;
        }
        // Only fsck has the workspace lock. A lock-free status reader must
        // never hold a lease probe while teardown could remove that lease.
        let probe = locked.then(|| job::probe(&path));
        let lease = match &probe {
            Some(ProbeOutcome::Held) => "held",
            Some(ProbeOutcome::Acquired(_)) => "free",
            Some(ProbeOutcome::Absent) => "absent",
            Some(ProbeOutcome::Failed(_)) => "failed",
            None => "unprobed",
        };
        let journal_path = path.join("journal.toml");
        if let Err(e) = storage::checked_path(root, &journal_path, false) {
            note(
                &mut output,
                root,
                &journal_path,
                format!("unreadable: {e}; kept"),
            );
            continue;
        }
        let record = retire::read(&journal_path);
        note(
            &mut output,
            root,
            &path.join("journal.toml"),
            classification(&record),
        );
        let phase = if path.join("closing").exists() {
            "closing"
        } else if path.join("finishing").exists() {
            "finishing"
        } else if let Record::Valid(journal) = &record {
            &journal.phase
        } else {
            "unknown"
        };
        let mut count = None;
        if !matches!(lease, "held" | "failed") {
            if let Record::Valid(journal) = &record {
                if matches!(phase, "retiring" | "retired") {
                    let report = cleanup::inspect_report(root, &path, journal);
                    count = Some(report.unsettled_count());
                    for (label, reason) in report.unsettled_items() {
                        note(
                            &mut output,
                            root,
                            &path,
                            format!("incomplete {label}: {reason}"),
                        );
                    }
                }
            }
        }
        let count = count.map_or_else(|| "unknown".into(), |n| n.to_string());
        let kind = if let Record::Valid(journal) = &record {
            journal.kind.as_str()
        } else {
            "unknown"
        };
        note(
            &mut output,
            root,
            &path,
            format!(
                "archive_incomplete: {name}: open transaction: kind={kind} phase={phase} lease={lease} unsettled={count}"
            ),
        );
        for (name, kind, limit) in [
            ("cleanup.json", "archive_cleanup", 20_000),
            ("sweep-2.json", "archive_cleanup", 4_096),
            ("sweep-3.json", "archive_cleanup", 4_096),
            ("trash-result.json", "archive_trash_result", 20_000),
        ] {
            let file = path.join(name);
            let record = json_record(&file, 1_048_576 + limit * 1_600, kind);
            if !matches!(record, Record::Missing) {
                note(&mut output, root, &file, classification(&record));
            }
        }
    }
    output
}

pub(crate) fn purge_leftovers(root: &Path) -> String {
    let mut output = String::new();
    for path in entries(root, &root.join(".cpforge").join("quarantine"), &mut output) {
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix(".purge-"))
            .is_some_and(|id| job::JobId::parse(id).is_ok())
        {
            note(&mut output, root, &path, "purge leftover; recovery pending");
        }
    }
    output
}

fn snapshots(workspace: &Path, archive: &Path, output: &mut String) {
    // Only layout directories (at most eight segments), never snapshot payloads.
    let mut pending = vec![(archive.to_owned(), 0)];
    while let Some((parent, depth)) = pending.pop() {
        for path in entries(archive, &parent, output) {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || crate::names::PortableComponent::new(name).is_err() {
                continue;
            }
            if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && !storage::is_link(&m)) {
                continue;
            }
            if manifest::snapshot_id(name) {
                let file = path.join("manifest.json");
                let record = json_record(
                    &file,
                    manifest::BYTE_LIMIT,
                    if name.starts_with("c-") {
                        "archive_contest_manifest"
                    } else {
                        "archive_manifest"
                    },
                );
                note(output, workspace, &file, classification(&record));
            } else if depth < 8 {
                pending.push((path, depth + 1));
            }
        }
    }
}

pub(crate) fn inspect(root: &Path, config_path: Option<PathBuf>) -> String {
    let mut output = transactions(root, true);
    let parent = root.join(".cpforge").join("quarantine");
    for path in entries(root, &parent, &mut output) {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name
            .strip_prefix(".purge-")
            .is_some_and(|s| job::JobId::parse(s).is_ok())
        {
            note(&mut output, root, &path, "purge leftover; recovery pending");
            continue;
        }
        if job::JobId::parse(name).is_err() || !directory(root, &path, &mut output) {
            note(
                &mut output,
                root,
                &path,
                "unexpected quarantine entry; kept",
            );
            continue;
        }
        let file = path.join("record.json");
        let record = quarantine_record(&file, name);
        let state = match &record {
            Record::Missing if root.join(".cpforge").join("archive").join(name).exists() => {
                "pending".into()
            }
            Record::Missing => "record_missing".into(),
            Record::Valid(_) => "ready".into(),
            _ => classification(&record),
        };
        note(&mut output, root, &path, state);
        for entry in entries(root, &path, &mut output) {
            if !entry
                .file_name()
                .is_some_and(|n| n == "files" || n == "record.json")
            {
                note(
                    &mut output,
                    root,
                    &entry,
                    "unexpected quarantine entry; kept",
                );
            }
        }
    }
    // Roots from configuration and snapshots referenced by open transactions.
    // Neither discovery nor classification bootstraps or locks an archive root.
    let mut request = crate::workspace_files::request(root, root, root, config_path);
    request.problem_file = None;
    let loaded = config::load_config(&request);
    let mut roots = BTreeSet::new();
    if let Some(nodes) = loaded
        .merged()
        .at(&["archive", "roots"])
        .and_then(config::EffectiveNode::array)
    {
        for node in nodes {
            if let Some(config::TypedValue::Path(path)) = &node.typed {
                roots.insert(path.clone());
            }
        }
    }
    for path in entries(root, &root.join(".cpforge").join("archive"), &mut output) {
        if !directory(root, &path, &mut output) {
            continue;
        }
        if let Record::Valid(journal) = retire::read(&path.join("journal.toml")) {
            if let Ok(snapshot) = journal.snapshot_path() {
                if let Some(archive) = snapshot
                    .ancestors()
                    .skip(1)
                    .find(|p| p.join(".cpforge-archive").is_dir())
                {
                    roots.insert(archive.into());
                    let file = snapshot.join("manifest.json");
                    if storage::checked_path(archive, &file, false).is_ok() {
                        let kind = if journal.kind == "problem" {
                            "archive_manifest"
                        } else {
                            "archive_contest_manifest"
                        };
                        let record = json_record(&file, manifest::BYTE_LIMIT, kind);
                        note(&mut output, root, &file, classification(&record));
                    }
                }
            }
        }
    }
    if let Some(config::TypedValue::Path(path)) = loaded
        .merged()
        .at(&["archive", "default_root"])
        .and_then(|n| n.typed.as_ref())
    {
        roots.insert(path.clone());
    }
    for archive in roots {
        match storage::resolve_archive_root(root, &archive) {
            Ok(archive) => {
                let file = archive.join(".cpforge-archive").join("root.toml");
                match storage::checked_path(&archive, &file, false) {
                    Ok(file) => {
                        let record = storage::read_tool_record(&file, 1, |doc| {
                            if doc.len() == 1 {
                                Ok(())
                            } else {
                                Err("unknown root field")
                            }
                        });
                        note(&mut output, root, &file, classification(&record));
                        if matches!(record, Record::Valid(())) {
                            snapshots(root, &archive, &mut output);
                        }
                    }
                    Err(e) => note(&mut output, root, &file, format!("unreadable: {e}; kept")),
                }
            }
            Err(e) => note(
                &mut output,
                root,
                &archive,
                format!("unavailable: {e}; kept"),
            ),
        }
    }
    output
}
