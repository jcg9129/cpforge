//! Read-only discovery at the expanded layout, without a root lock or marker creation.
use super::{CLASSES, Error, io, list, payload, storage, wire};
use crate::names::{Identifier, PortableComponent, ProblemIdentity, collision_key};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::Path;

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, &'static str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or("invalid string")
}
fn array<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], &'static str> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or("invalid array")
}
fn members(value: &Value, names: &[&str]) -> Result<(), &'static str> {
    let object = value.as_object().ok_or("expected object")?;
    if names.iter().any(|name| !object.contains_key(*name)) {
        return Err("missing member");
    }
    Ok(())
}
fn object_identity(value: &str) -> bool {
    let parts: Vec<_> = value.split(':').collect();
    parts.len() == 3
        && matches!(parts[0], "unix" | "windows")
        && parts[1..]
            .iter()
            .all(|s| s.parse::<u64>().is_ok_and(|n| n.to_string() == *s))
}
fn timestamp(value: &str) -> bool {
    value.len() == 24 && value.ends_with('Z') && crate::organisation::timestamp_valid(value)
}
fn digest(value: &Value) -> bool {
    value.as_str().is_some_and(storage::fetch::hash)
}
pub(super) fn snapshot_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    if !(bytes.len() == 38
        && matches!(&bytes[..2], b"p-" | b"c-")
        && bytes[10] == b'T'
        && bytes[20] == b'Z'
        && bytes[21] == b'-'
        && bytes[2..10]
            .iter()
            .chain(&bytes[11..20])
            .all(u8::is_ascii_digit)
        && bytes[22..]
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b)))
    {
        return false;
    }
    timestamp(&format!(
        "{}-{}-{}T{}:{}:{}.{}Z",
        &value[2..6],
        &value[6..8],
        &value[8..10],
        &value[11..13],
        &value[13..15],
        &value[15..17],
        &value[17..20]
    ))
}

// Planning needs manifest validity to distinguish complete snapshots from directories
// which merely look like snapshots. Payload rehashing belongs to reuse/restore.
fn validate(value: &Value, sid: &str) -> Result<(), &'static str> {
    members(
        value,
        &[
            "schema",
            "document",
            "platform",
            "snapshot",
            "kind",
            "created_at",
            "cpf_version",
            "identity",
            "dir",
            "layout",
            "plan",
            "profile",
            "cleanup",
            "contests",
            "contests_dropped",
            "source_object",
            "entries",
            "omissions",
            "externals",
            "externals_dropped",
            "summary_sha256",
            "config_sha256",
        ],
    )?;
    if value.get("schema").and_then(Value::as_u64) != Some(1)
        || text(value, "document")? != "archive_manifest"
        || text(value, "kind")? != "problem"
        || !matches!(text(value, "platform")?, "unix" | "windows")
        || text(value, "snapshot")? != sid
        || !sid.starts_with("p-")
        || !snapshot_id(sid)
        || !timestamp(text(value, "created_at")?)
    {
        return Err("invalid manifest envelope");
    }
    let identity = text(value, "identity")?;
    let identity = ProblemIdentity::parse(identity).map_err(|_| "invalid identity")?;
    if text(value, "identity")?.len() > 256 || identity.name().as_str() != text(value, "dir")? {
        return Err("identity not bound to directory");
    }
    if !digest(&value["plan"])
        || !digest(&value["summary_sha256"])
        || !(value["config_sha256"].is_null() || digest(&value["config_sha256"]))
        || !matches!(
            text(value, "cleanup")?,
            "trash" | "quarantine" | "delete" | "keep"
        )
        || (!value["profile"].is_null() && Identifier::new(text(value, "profile")?).is_err())
        || text(value, "cpf_version")?.is_empty()
        || text(value, "cpf_version")?.len() > 32
        || !text(value, "cpf_version")?.is_ascii()
        || !object_identity(text(value, "source_object")?)
    {
        return Err("invalid manifest fields");
    }
    let layout = &value["layout"];
    members(layout, &["template", "values", "path"])?;
    if text(layout, "template")?.len() > 1024 {
        return Err("invalid layout");
    }
    let path = text(layout, "path")?;
    if path.len() > 1024
        || path.split('/').count() > 8
        || path
            .split('/')
            .any(|c| c.starts_with('.') || PortableComponent::new(c).is_err())
        || array(layout, "values")?.len() > 5
    {
        return Err("invalid layout");
    }
    let mut names = BTreeSet::new();
    for item in array(layout, "values")? {
        members(item, &["name", "value"])?;
        let name = text(item, "name")?;
        if ![
            "site",
            "problem_id",
            "contest_id",
            "label",
            "contest_date_year",
        ]
        .contains(&name)
            || !names.insert(name)
            || text(item, "value")?.len() > 255
        {
            return Err("invalid layout value");
        }
    }
    let entries = array(value, "entries")?;
    if entries.len() > payload::ENTRY_LIMIT {
        return Err("entry limit");
    }
    let mut paths = BTreeMap::new();
    let mut keys = BTreeSet::new();
    let mut total = 0_u64;
    let mut metadata = false;
    for entry in entries {
        members(
            entry,
            &[
                "tree",
                "path",
                "kind",
                "class",
                "size",
                "sha256",
                "source_sha256",
                "exec",
            ],
        )?;
        let tree = text(entry, "tree")?;
        let path = text(entry, "path")?;
        let directory = match text(entry, "kind")? {
            "dir" => true,
            "file" => false,
            _ => return Err("invalid entry kind"),
        };
        if !["problem", "fetch", "submit"].contains(&tree)
            || path.len() > 1024
            || path.split('/').count() > 32
            || path.split('/').any(|c| PortableComponent::new(c).is_err())
            || entry.get("exec").and_then(Value::as_bool).is_none()
        {
            return Err("invalid entry");
        }
        if path
            .rsplit_once('/')
            .is_some_and(|(parent, _)| paths.get(&(tree, parent)) != Some(&true))
        {
            return Err("missing parent directory");
        }
        if !keys.insert((tree, collision_key(path))) {
            return Err("entry collision");
        }
        paths.insert((tree, path), directory);
        let size = wire::read::read_u64(&entry["size"]).map_err(|_| "invalid size")?;
        if directory {
            if size != 0
                || !entry["class"].is_null()
                || !entry["sha256"].is_null()
                || !entry["source_sha256"].is_null()
            {
                return Err("invalid directory entry");
            }
        } else {
            if !CLASSES.contains(&text(entry, "class")?)
                || !digest(&entry["sha256"])
                || size > payload::FILE_BYTES
            {
                return Err("invalid file entry");
            }
            if tree == "problem" && path == "problem.toml" {
                metadata = true;
                if !digest(&entry["source_sha256"]) {
                    return Err("missing source hash");
                }
            } else if !entry["source_sha256"].is_null() {
                return Err("unexpected source hash");
            }
            total = total.checked_add(size).ok_or("size overflow")?;
        }
    }
    if !metadata || total > payload::TOTAL_BYTES {
        return Err("invalid payload limits");
    }
    if array(value, "contests")?.len() > 64
        || array(value, "omissions")?.len() > 16
        || array(value, "externals")?.len() > 256
    {
        return Err("invalid list bounds");
    }
    for item in array(value, "contests")? {
        members(item, &["dir", "identity", "label"])?;
        Identifier::new(text(item, "dir")?).map_err(|_| "invalid contest dir")?;
        if !item["identity"].is_null() && text(item, "identity")?.len() > 256 {
            return Err("invalid contest identity");
        }
        if !item["label"].is_null()
            && (text(item, "label")?.is_empty()
                || text(item, "label")?.len() > 16
                || !text(item, "label")?
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        {
            return Err("invalid contest label");
        }
    }
    wire::read::read_u32(&value["contests_dropped"]).map_err(|_| "invalid dropped count")?;
    wire::read::read_u32(&value["externals_dropped"]).map_err(|_| "invalid dropped count")?;
    for item in array(value, "omissions")? {
        members(item, &["what", "count", "bytes"])?;
        let what = text(item, "what")?;
        if !CLASSES.contains(&what) && !["facts", "runs", "config_too_large"].contains(&what) {
            return Err("invalid omission");
        }
        wire::read::read_u32(&item["count"]).map_err(|_| "invalid omission count")?;
        wire::read::read_u64(&item["bytes"]).map_err(|_| "invalid omission bytes")?;
    }
    for item in array(value, "externals")? {
        members(item, &["kind", "value", "key"])?;
        if !["path", "program", "template"].contains(&text(item, "kind")?)
            || text(item, "key")?.len() > 256
        {
            return Err("invalid external");
        }
        let summary = &item["value"];
        members(summary, &["head", "len", "truncated", "sha256"])?;
        let head = &summary["head"];
        let bytes = match (head.get("utf8"), head.get("bytes_b64")) {
            (Some(Value::String(text)), None)
                if !text.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}') =>
            {
                text.as_bytes().to_vec()
            }
            (None, Some(Value::String(encoded))) => {
                let bytes = wire::decode_base64(encoded).map_err(|_| "invalid external bytes")?;
                if std::str::from_utf8(&bytes)
                    .is_ok_and(|s| !s.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}'))
                {
                    return Err("non-canonical external bytes");
                }
                bytes
            }
            _ => return Err("invalid external head"),
        };
        let len = wire::read::read_u64(&summary["len"]).map_err(|_| "invalid external length")?;
        let truncated = summary["truncated"]
            .as_bool()
            .ok_or("invalid external truncation")?;
        if bytes.len() > 512
            || len < bytes.len() as u64
            || truncated != (len > bytes.len() as u64)
            || !digest(&summary["sha256"])
            || (!truncated && summary["sha256"].as_str() != Some(super::hash(&bytes).as_str()))
            || serde_json::to_vec(summary)
                .map_err(|_| "invalid external")?
                .len()
                > 1173
        {
            return Err("invalid external summary");
        }
    }
    Ok(())
}

fn read(root: &Path, path: &Path) -> Result<Value, String> {
    let path = storage::checked_path(root, path, false).map_err(|e| e.to_string())?;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(&path).map_err(|e| e.to_string())?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || storage::is_link(&metadata) {
        return Err("manifest is not a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(payload::MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > payload::MANIFEST_BYTES {
        return Err("manifest_too_large".into());
    }
    wire::read::read_json(&bytes).map_err(|e| e.to_string())
}

pub(super) fn report(
    root: &Path,
    layout: &str,
    identity: &str,
    mode: &str,
) -> Result<Vec<String>, Error> {
    let parent = layout
        .split('/')
        .fold(root.to_owned(), |path, part| path.join(part));
    let mut existing = Vec::new();
    let mut findings = Vec::new();
    for path in list(&parent)? {
        let Some(sid) = path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| s.starts_with("p-") && snapshot_id(s))
        else {
            continue;
        };
        let metadata = fs::symlink_metadata(&path).map_err(|e| io(&path, e))?;
        if storage::is_link(&metadata) || !metadata.is_dir() {
            continue;
        }
        let manifest = path.join("manifest.json");
        match fs::symlink_metadata(&manifest) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                findings.push(format!("snapshot_unreadable: {}: {e}", manifest.display()));
                continue;
            }
            Ok(_) => {}
        }
        match read(root, &manifest)
            .and_then(|value| validate(&value, sid).map(|()| value).map_err(str::to_owned))
        {
            Ok(value) if value["identity"].as_str() == Some(identity) => {
                existing.push((
                    text(&value, "created_at").expect("validated").to_owned(),
                    sid.to_owned(),
                    path,
                ));
            }
            Ok(_) => {}
            Err(error) => {
                findings.push(format!("snapshot_invalid: {}: {error}", manifest.display()))
            }
        }
    }
    existing.sort_by(|a, b| (&b.0, &b.1).cmp(&(&a.0, &a.1)));
    findings.extend(existing.into_iter().map(|(_, sid, path)| {
        format!(
            "existing_snapshot: {sid}: {} (on_existing={mode})",
            path.display()
        )
    }));
    Ok(findings)
}
