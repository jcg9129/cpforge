//! Snapshot manifest codec (archive §4.4). Unknown members are ignored, as
//! required by its reader profile; all known members are required and validated.
use super::{CLASSES, payload, storage, wire};
use crate::names::{Identifier, PortableComponent, ProblemIdentity, collision_key};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

pub const BYTE_LIMIT: usize = payload::MANIFEST_BYTES;

/// Read at most C + 1 bytes; oversized input is refused before JSON parsing.
pub fn decode(reader: impl Read, snapshot: &str) -> Result<Value, &'static str> {
    let mut bytes = Vec::new();
    reader
        .take(BYTE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "manifest_unreadable")?;
    if bytes.len() > BYTE_LIMIT {
        return Err("manifest_too_large");
    }
    let value = wire::read::read_json(&bytes).map_err(|_| "invalid manifest JSON")?;
    validate(&value, snapshot)?;
    Ok(value)
}

/// Encode the canonical writer profile, in contract member order, with no newline.
/// Unknown reader extensions are omitted from the writer's schema-1 output.
pub fn encode(value: &Value) -> Result<Vec<u8>, &'static str> {
    let sid = text(value, "snapshot")?;
    validate(value, sid)?;
    let encoded = wire::value::encode(&ordered(value, "manifest")?);
    if encoded.len() > BYTE_LIMIT {
        return Err("manifest_too_large");
    }
    Ok(encoded)
}

fn ordered(value: &Value, context: &str) -> Result<wire::value::Value, &'static str> {
    use wire::value::Value as W;
    Ok(match value {
        Value::Null => W::Null,
        Value::Bool(v) => W::Bool(*v),
        Value::Number(v) => W::Number(v.as_i64().ok_or("integer overflow")?),
        Value::String(v) => W::String(v.clone()),
        Value::Array(items) => W::Array(
            items
                .iter()
                .map(|v| ordered(v, context))
                .collect::<Result<_, _>>()?,
        ),
        Value::Object(_) => {
            let keys: &[&'static str] = match context {
                "manifest" => &[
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
                "layout" => &["template", "values", "path"],
                "values" => &["name", "value"],
                "contests" => &["dir", "identity", "label"],
                "entries" => &[
                    "tree",
                    "path",
                    "kind",
                    "class",
                    "size",
                    "sha256",
                    "source_sha256",
                    "exec",
                ],
                "omissions" => &["what", "count", "bytes"],
                "externals" => &["kind", "value", "key"],
                "value" => &["head", "len", "truncated", "sha256"],
                "head" if value.get("utf8").is_some() => &["utf8"],
                "head" => &["bytes_b64"],
                _ => return Err("invalid manifest object"),
            };
            W::Object(
                keys.iter()
                    .map(|key| {
                        let member = value.get(*key).ok_or("missing member")?;
                        Ok((*key, ordered(member, key)?))
                    })
                    .collect::<Result<_, &'static str>>()?,
            )
        }
    })
}

pub(super) fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, &'static str> {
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
pub(crate) fn snapshot_id(value: &str) -> bool {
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

fn validate(value: &Value, sid: &str) -> Result<(), &'static str> {
    if value
        .get("schema")
        .and_then(Value::as_u64)
        .is_some_and(|s| s > 1)
    {
        return Err("manifest_too_new");
    }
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
    let mut values = BTreeMap::new();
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
            || PortableComponent::new(text(item, "value")?).is_err()
        {
            return Err("invalid layout value");
        }
        values.insert(name, text(item, "value")?);
    }
    let template = text(layout, "template")?;
    let mut expanded = String::new();
    let mut rest = template;
    while let Some((literal, tail)) = rest.split_once('{') {
        if literal.contains('}') {
            return Err("invalid layout template");
        }
        expanded.push_str(literal);
        let (name, tail) = tail.split_once('}').ok_or("invalid layout template")?;
        expanded.push_str(values.get(name).ok_or("missing layout value")?);
        rest = tail;
    }
    if rest.contains('}') {
        return Err("invalid layout template");
    }
    expanded.push_str(rest);
    if expanded != path || template.split('/').count() > 8 {
        return Err("invalid layout expansion");
    }
    let entries = array(value, "entries")?;
    if entries.len() > payload::ENTRY_LIMIT {
        return Err("entry limit");
    }
    let mut paths = BTreeMap::new();
    let mut keys = BTreeSet::new();
    let mut total = 0_u64;
    let mut metadata = false;
    let mut previous = None;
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
        let order = match tree {
            "problem" => 0,
            "fetch" => 1,
            _ => 2,
        };
        if previous.is_some_and(|last| last >= (order, path)) {
            return Err("invalid entry order");
        }
        previous = Some((order, path));
        if value["platform"] == "windows" && entry["exec"] == true {
            return Err("invalid Windows executable bit");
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
    let mut previous_contest = None;
    for item in array(value, "contests")? {
        members(item, &["dir", "identity", "label"])?;
        let dir = text(item, "dir")?;
        Identifier::new(dir).map_err(|_| "invalid contest dir")?;
        if previous_contest.is_some_and(|previous| previous >= dir) {
            return Err("invalid contest order");
        }
        previous_contest = Some(dir);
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
            || wire::value::encode(&ordered(summary, "value")?).len() > 1173
        {
            return Err("invalid external summary");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
