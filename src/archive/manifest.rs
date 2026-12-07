//! Snapshot manifest codec (archive §4.4). Unknown members are ignored, as
//! required by its reader profile; all known members are required and validated.
use super::{CLASSES, payload, storage, wire};
use crate::names::{Identifier, PortableComponent};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

pub const BYTE_LIMIT: usize = payload::MANIFEST_BYTES;

mod contest;
mod restore;
pub use restore::{ManifestInvalid, ValidatedManifest, validate_restore_manifest};

/// Read at most C + 1 bytes; oversized input is refused before JSON parsing.
pub fn decode(reader: impl Read, snapshot: &str) -> Result<Value, &'static str> {
    decode_restore_manifest(reader, snapshot).map_err(|error| error.reason)
}

/// Decode with the bounded §4.4 reader before applying the pure restore checks.
/// Duplicate members and UTF-8 cannot be recovered from an already decoded value;
/// restore callers must use this reader rather than `serde_json::from_slice`.
pub fn decode_restore_manifest(
    reader: impl Read,
    snapshot: &str,
) -> Result<Value, ManifestInvalid> {
    let invalid = |reason| ManifestInvalid::new(reason, "manifest.json");
    let mut bytes = Vec::new();
    reader
        .take(BYTE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid("manifest_unreadable"))?;
    if bytes.len() > BYTE_LIMIT {
        return Err(invalid("manifest_too_large"));
    }
    std::str::from_utf8(&bytes).map_err(|_| invalid("invalid_utf8"))?;
    let value = wire::read::read_json_detailed(&bytes).map_err(|error| {
        let message = error.to_string();
        invalid(if message.contains("duplicate member") {
            "duplicate_member"
        } else if message.contains("fraction/exponent number") {
            "non_integer_number"
        } else {
            "invalid_json"
        })
    })?;
    validate_restore_manifest(&value, snapshot)?;
    Ok(value)
}

/// Summary reader profile: the same strict JSON decoder as manifests, with
/// schema-first classification and the independent 64 KiB bound (§4.5).
pub(crate) fn decode_summary(bytes: &[u8], snapshot: &str) -> Result<Value, &'static str> {
    if bytes.len() > payload::SUMMARY_BYTES {
        return Err("summary_too_large");
    }
    let value = wire::read::read_json_detailed(bytes).map_err(|_| "summary_malformed")?;
    let schema = value["schema"].as_u64().ok_or("summary_malformed")?;
    if schema > 1 {
        return Err("summary_too_new");
    }
    if schema != 1 || validate_summary(&value, snapshot).is_err() {
        return Err("summary_malformed");
    }
    Ok(value)
}

fn validate_summary(value: &Value, snapshot: &str) -> Result<(), &'static str> {
    members(
        value,
        &[
            "schema",
            "document",
            "platform",
            "snapshot",
            "kind",
            "identity",
            "dir",
            "title",
            "url",
            "tags",
            "status",
            "created_at",
            "updated_at",
            "solved_at",
            "archived_at",
            "contests",
            "layout_path",
        ],
    )?;
    let contest = snapshot.starts_with("c-");
    if !snapshot_id(snapshot)
        || text(value, "document")? != "archive_summary"
        || text(value, "snapshot")? != snapshot
        || text(value, "kind")? != if contest { "contest" } else { "problem" }
        || !matches!(text(value, "platform")?, "unix" | "windows")
    {
        return Err("invalid_summary_header");
    }
    let dir = Identifier::new(text(value, "dir")?).map_err(|_| "invalid_directory")?;
    if !contest {
        let identity = text(value, "identity")?;
        if identity.len() > 256 {
            return Err("identity_too_long");
        }
        let identity =
            crate::names::ProblemIdentity::parse(identity).map_err(|_| "invalid_identity")?;
        identity
            .check_binding(&dir)
            .map_err(|_| "identity_mismatch")?;
    } else if !value["identity"].is_null() && text(value, "identity")?.len() > 256 {
        return Err("invalid_identity");
    }
    for (name, limit) in [("title", 1024), ("url", 2048)] {
        if !value[name].is_null() && text(value, name)?.len() > limit {
            return Err("invalid_text");
        }
    }
    for name in ["title_truncated", "url_truncated"] {
        if value.get(name).is_some_and(|v| v.as_bool().is_none()) {
            return Err("invalid_truncation");
        }
    }
    let mut tags = toml_edit::Array::new();
    for tag in array(value, "tags")? {
        tags.push(tag.as_str().ok_or("invalid_tag")?);
    }
    crate::organisation::tags(Some(&toml_edit::value(tags))).map_err(|_| "invalid_tags")?;
    if !value["status"].is_null() {
        crate::cli::status_name(text(value, "status")?).map_err(|_| "invalid_status")?;
    }
    for name in ["created_at", "updated_at", "solved_at", "archived_at"] {
        if !value[name].is_null() && !timestamp(text(value, name)?) {
            return Err("invalid_timestamp");
        }
    }
    let layout = text(value, "layout_path")?;
    if layout.len() > payload::PATH_BYTES
        || layout.split('/').count() > payload::LAYOUT_COMPONENTS
        || layout
            .split('/')
            .any(|c| c.starts_with('.') || PortableComponent::new(c).is_err())
    {
        return Err("invalid_layout");
    }
    let contests = array(value, "contests")?;
    if contests.len() > 64 {
        return Err("too_many_contests");
    }
    let mut previous = None;
    for contest in contests {
        members(contest, &["dir", "identity", "label"])?;
        let dir = text(contest, "dir")?;
        Identifier::new(dir).map_err(|_| "invalid_contest")?;
        if previous.is_some_and(|p| p >= dir) {
            return Err("invalid_contest_order");
        }
        previous = Some(dir);
        if !contest["identity"].is_null() && text(contest, "identity")?.len() > 256 {
            return Err("invalid_contest_identity");
        }
        if !contest["label"].is_null() {
            let label = text(contest, "label")?;
            if label.is_empty()
                || label.len() > 16
                || !label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            {
                return Err("invalid_label");
            }
        }
    }
    if contest {
        if wire::read::read_u32(value.get("members").ok_or("missing_members")?)
            .map_err(|_| "invalid_members")?
            > 256
        {
            return Err("invalid_members");
        }
        if value.get("complete").and_then(Value::as_bool) != Some(false) {
            return Err("invalid_complete");
        }
    }
    Ok(())
}

/// Encode the canonical writer profile, in contract member order, with no newline.
/// Unknown reader extensions are omitted from the writer's schema-1 output.
pub fn encode(value: &Value) -> Result<Vec<u8>, &'static str> {
    let sid = text(value, "snapshot")?;
    validate_restore_manifest(value, sid).map_err(|error| error.reason)?;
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
        Value::Number(v) => W::Number(v.as_i64().ok_or("integer_overflow")?),
        Value::String(v) => W::String(v.clone()),
        Value::Array(items) => W::Array(
            items
                .iter()
                .map(|v| ordered(v, context))
                .collect::<Result<_, _>>()?,
        ),
        Value::Object(_) => {
            let keys: &[&'static str] = match context {
                "manifest" if value["kind"] == "contest" => &[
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
                    "members",
                ],
                "members" => &[
                    "label",
                    "identity",
                    "dir",
                    "snapshot",
                    "path",
                    "manifest_sha256",
                ],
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
                _ => return Err("invalid_manifest_object"),
            };
            W::Object(
                keys.iter()
                    .map(|key| {
                        let member = value.get(*key).ok_or("missing_member")?;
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
        .ok_or("invalid_string")
}
fn array<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], &'static str> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or("invalid_array")
}
fn members(value: &Value, names: &[&str]) -> Result<(), &'static str> {
    let object = value.as_object().ok_or("expected_object")?;
    if names.iter().any(|name| !object.contains_key(*name)) {
        return Err("missing_member");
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

fn validate_fields(value: &Value) -> Result<(), &'static str> {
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
        return Err("invalid_manifest_fields");
    }
    let layout = &value["layout"];
    members(layout, &["template", "values", "path"])?;
    if text(layout, "template")?.len() > payload::PATH_BYTES {
        return Err("invalid_layout");
    }
    let path = text(layout, "path")?;
    if path.len() > payload::PATH_BYTES
        || path.split('/').count() > payload::LAYOUT_COMPONENTS
        || path
            .split('/')
            .any(|c| c.starts_with('.') || PortableComponent::new(c).is_err())
        || array(layout, "values")?.len() > 5
    {
        return Err("invalid_layout");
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
            return Err("invalid_layout_value");
        }
        values.insert(name, text(item, "value")?);
    }
    let template = text(layout, "template")?;
    let mut expanded = String::new();
    let mut rest = template;
    while let Some((literal, tail)) = rest.split_once('{') {
        if literal.contains('}') {
            return Err("invalid_layout_template");
        }
        expanded.push_str(literal);
        let (name, tail) = tail.split_once('}').ok_or("invalid_layout_template")?;
        expanded.push_str(values.get(name).ok_or("missing_layout_value")?);
        rest = tail;
    }
    if rest.contains('}') {
        return Err("invalid_layout_template");
    }
    expanded.push_str(rest);
    if expanded != path || template.split('/').count() > payload::LAYOUT_COMPONENTS {
        return Err("invalid_layout_expansion");
    }
    if array(value, "contests")?.len() > 64
        || array(value, "omissions")?.len() > 16
        || array(value, "externals")?.len() > 256
    {
        return Err("invalid_list_bounds");
    }
    let mut previous_contest = None;
    for item in array(value, "contests")? {
        members(item, &["dir", "identity", "label"])?;
        let dir = text(item, "dir")?;
        Identifier::new(dir).map_err(|_| "invalid_contest_dir")?;
        if previous_contest.is_some_and(|previous| previous >= dir) {
            return Err("invalid_contest_order");
        }
        previous_contest = Some(dir);
        if !item["identity"].is_null() && text(item, "identity")?.len() > 256 {
            return Err("invalid_contest_identity");
        }
        if !item["label"].is_null()
            && (text(item, "label")?.is_empty()
                || text(item, "label")?.len() > 16
                || !text(item, "label")?
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        {
            return Err("invalid_contest_label");
        }
    }
    wire::read::read_u32(&value["contests_dropped"]).map_err(|_| "invalid_dropped_count")?;
    wire::read::read_u32(&value["externals_dropped"]).map_err(|_| "invalid_dropped_count")?;
    for item in array(value, "omissions")? {
        members(item, &["what", "count", "bytes"])?;
        let what = text(item, "what")?;
        if !CLASSES.contains(&what) && !["facts", "runs", "config_too_large"].contains(&what) {
            return Err("invalid_omission");
        }
        wire::read::read_u32(&item["count"]).map_err(|_| "invalid_omission_count")?;
        wire::read::read_u64(&item["bytes"]).map_err(|_| "invalid_omission_bytes")?;
    }
    for item in array(value, "externals")? {
        members(item, &["kind", "value", "key"])?;
        if !["path", "program", "template"].contains(&text(item, "kind")?)
            || text(item, "key")?.len() > 256
        {
            return Err("invalid_external");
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
                let bytes = wire::decode_base64(encoded).map_err(|_| "invalid_external_bytes")?;
                if std::str::from_utf8(&bytes)
                    .is_ok_and(|s| !s.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}'))
                {
                    return Err("non_canonical_external_bytes");
                }
                bytes
            }
            _ => return Err("invalid_external_head"),
        };
        let len = wire::read::read_u64(&summary["len"]).map_err(|_| "invalid_external_length")?;
        let truncated = summary["truncated"]
            .as_bool()
            .ok_or("invalid_external_truncation")?;
        if bytes.len() > 512
            || len < bytes.len() as u64
            || truncated != (len > bytes.len() as u64)
            || !digest(&summary["sha256"])
            || (!truncated && summary["sha256"].as_str() != Some(super::hash(&bytes).as_str()))
            || wire::value::encode(&ordered(summary, "value")?).len() > 1173
        {
            return Err("invalid_external_summary");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
