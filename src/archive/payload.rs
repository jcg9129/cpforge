//! Payload limits and the exact documents that determine the planned encoded sizes.
use super::*;
const TIME: &str = "2000-01-01T00:00:00.000Z";
pub(super) const ENTRY_LIMIT: usize = 10_000;
pub(super) const FILE_BYTES: u64 = 268_435_456;
pub(super) const TOTAL_BYTES: u64 = 1_073_741_824;
pub(super) const PATH_BYTES: usize = 1024;
pub(super) const PATH_COMPONENTS: usize = 32;
pub(super) const LAYOUT_COMPONENTS: usize = 8;
pub(super) const MANIFEST_BYTES: usize = 16_408_576;
pub(super) const SUMMARY_BYTES: usize = 65_536;
const SID: &str = "p-20000101T000000000Z-0000000000000000";

#[derive(Debug)]
pub(super) struct Bounds {
    pub(super) entries: usize,
    pub(super) file: u64,
    pub(super) total: u64,
    pub(super) manifest: usize,
    pub(super) summary: usize,
}
impl Bounds {
    pub(super) fn shared() -> Self {
        let bounds = Self {
            entries: ENTRY_LIMIT,
            file: FILE_BYTES,
            total: TOTAL_BYTES,
            manifest: MANIFEST_BYTES,
            summary: SUMMARY_BYTES,
        };
        #[cfg(feature = "storage-test-hooks")]
        {
            fn lower(name: &str, max: u64) -> u64 {
                std::env::var(name)
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .filter(|n| *n > 0 && *n <= max)
                    .unwrap_or(max)
            }
            Self {
                entries: lower("CPF_STORAGE_ARCHIVE_ENTRIES", bounds.entries as u64) as usize,
                file: lower("CPF_STORAGE_ARCHIVE_FILE_BYTES", bounds.file),
                total: lower("CPF_STORAGE_ARCHIVE_TOTAL_BYTES", bounds.total),
                manifest: bounds.manifest,
                summary: bounds.summary,
            }
        }
        #[cfg(not(feature = "storage-test-hooks"))]
        bounds
    }
}
pub(super) fn limit(name: &str, value: u64, maximum: u64) -> Result<(), Error> {
    if value > maximum {
        return Err(Error::Workspace(format!(
            "snapshot_too_large: {name}={value} (limit {maximum})"
        )));
    }
    Ok(())
}

pub(super) fn externals(loaded: &config::LoadedConfig, problem: &Path) -> (Vec<Value>, u32) {
    fn walk(
        node: &config::EffectiveNode,
        key: &str,
        problem: &Path,
        out: &mut Vec<Value>,
        dropped: &mut u32,
    ) {
        let value = match &node.typed {
            Some(config::TypedValue::Path(path)) => Some(path.as_os_str()),
            Some(config::TypedValue::Text(text)) => Some(text.unexpanded.as_os_str()),
            _ => None,
        };
        if let Some(value) = value {
            let path = Path::new(value);
            let program = key.ends_with("argv.0") || key.ends_with("interpreter.0");
            if program || path.is_absolute() && !path.starts_with(problem) {
                if out.len() >= 256 || key.len() > 256 {
                    *dropped = dropped.saturating_add(1);
                    return;
                }
                out.push(obj([
                    (
                        "kind",
                        s(if program {
                            "program"
                        } else if key.ends_with(".template.path") {
                            "template"
                        } else {
                            "path"
                        }),
                    ),
                    (
                        "value",
                        Value::Verbatim(wire::encode_native_summary(value, 512)),
                    ),
                    ("key", s(key)),
                ]));
            }
        }
        if let Some(table) = node.table() {
            for (name, child) in table {
                walk(
                    child,
                    &format!(
                        "{key}{dot}{name}",
                        dot = if key.is_empty() { "" } else { "." }
                    ),
                    problem,
                    out,
                    dropped,
                );
            }
        }
        if let Some(array) = node.array() {
            for (index, child) in array.iter().enumerate() {
                walk(child, &format!("{key}.{index}"), problem, out, dropped);
            }
        }
    }
    let mut result = Vec::new();
    let mut dropped = 0;
    walk(
        &loaded.merged().root,
        "",
        problem,
        &mut result,
        &mut dropped,
    );
    (result, dropped)
}

/// Exact planned documents, retained for the snapshot writer.
pub(super) struct Prepared {
    pub summary: Value,
    pub manifest: serde_json::Value,
    pub summary_len: usize,
    pub manifest_len: usize,
}

pub(super) fn archived_problem(bytes: &[u8], time: &str) -> Result<Vec<u8>, Error> {
    let text = std::str::from_utf8(bytes).map_err(|e| Error::Workspace(e.to_string()))?;
    let mut problem: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| Error::Workspace(e.to_string()))?;
    let mut value = toml_edit::Value::from(time);
    if let Some(old) = problem["problem"]
        .get("archived_at")
        .and_then(toml_edit::Item::as_value)
    {
        *value.decor_mut() = old.decor().clone();
    }
    problem["problem"]["archived_at"] = toml_edit::Item::Value(value);
    let staged = storage::render_edited_toml(text, &problem).into_bytes();
    if staged.len() > storage::RECORD_SIZE_LIMIT {
        return Err(Error::Workspace("record_too_large: problem.toml".into()));
    }
    Ok(staged)
}

// All inputs belong to one planned snapshot; keeping them explicit avoids a second plan copy.
#[allow(clippy::too_many_arguments)]
pub(super) fn check(
    entries: &[Entry],
    reader: &storage::InventoryReader,
    selected: &selection::Selected,
    settings: &Settings,
    layout: &str,
    references: &[String],
    contest_details: &[Value],
    config: &[u8],
    externals: &[Value],
    omissions: &[Value],
    plan: &str,
    source_object: &str,
    externals_dropped: u32,
) -> Result<Prepared, Error> {
    let bounds = Bounds::shared();
    storage::crash::barrier("archive.plan_before_payload");
    let source = entries
        .iter()
        .find(|e| e.tree == "problem" && e.data.path == "problem.toml")
        .ok_or_else(|| Error::Workspace("source_changed: problem.toml".into()))?;
    let bytes = reader
        .read(&source.data, storage::RECORD_SIZE_LIMIT)
        .map_err(|e| Error::Workspace(format!("source_changed: problem.toml: {e}")))?;
    let staged = archived_problem(&bytes, TIME)?;
    let problem: toml_edit::DocumentMut = std::str::from_utf8(&staged)
        .expect("rendered TOML")
        .parse()
        .expect("rendered TOML");
    let mut total = 0;
    let mut payload = Vec::new();
    for entry in entries.iter().filter(|e| e.decision == "keep") {
        let edited = entry.tree == "problem" && entry.data.path == "problem.toml";
        let size = if edited {
            staged.len() as u64
        } else {
            entry.data.size
        };
        limit("file_bytes", size, bounds.file)?;
        total += size;
        payload.push(obj([
            ("tree", s(entry.tree)),
            ("path", s(&entry.data.path)),
            ("kind", s(if entry.data.directory { "dir" } else { "file" })),
            ("class", opt(entry.class, s)),
            ("size", u(size)),
            (
                "sha256",
                if edited {
                    s(hash(&staged))
                } else {
                    opt(entry.data.sha256.as_deref(), s)
                },
            ),
            (
                "source_sha256",
                if edited {
                    opt(entry.data.sha256.as_deref(), s)
                } else {
                    Null
                },
            ),
            ("exec", b(entry.data.exec)),
        ]));
    }
    limit("entries", payload.len() as u64, bounds.entries as u64)?;
    limit("total_bytes", total, bounds.total)?;
    let fields = problem.get("problem");
    let text = |key| {
        fields
            .and_then(|p| p.get(key))
            .and_then(toml_edit::Item::as_str)
    };
    let truncate = |key, max| {
        text(key)
            .map(|v| {
                let mut end = v.len().min(max);
                while !v.is_char_boundary(end) {
                    end -= 1;
                }
                s(&v[..end])
            })
            .unwrap_or(Null)
    };
    let contests = contest_details.to_vec();
    let identity = selected.identity.to_string();
    let summary = document(
        "archive_summary",
        transport::platform(),
        vec![
            ("snapshot", s(SID)),
            ("kind", s("problem")),
            ("identity", s(&identity)),
            ("dir", s(selected.identity.name().as_str())),
            ("title", truncate("title", 1024)),
            ("url", truncate("url", 2048)),
            (
                "tags",
                array(
                    crate::organisation::tags(fields.and_then(|p| p.get("tags")))
                        .unwrap_or_default(),
                    s,
                ),
            ),
            (
                "status",
                opt(
                    fields
                        .and_then(|fields| fields.get("status"))
                        .and_then(toml_edit::Item::as_str)
                        .filter(|status| crate::cli::status_name(status).is_ok()),
                    s,
                ),
            ),
            (
                "created_at",
                opt(crate::organisation_read::timestamp(fields, "created_at"), s),
            ),
            (
                "updated_at",
                opt(crate::organisation_read::timestamp(fields, "updated_at"), s),
            ),
            (
                "solved_at",
                opt(crate::organisation_read::timestamp(fields, "solved_at"), s),
            ),
            ("archived_at", s(TIME)),
            ("contests", Value::Array(contests.clone())),
            ("layout_path", s(layout)),
            (
                "title_truncated",
                b(text("title").is_some_and(|s| s.len() > 1024)),
            ),
            (
                "url_truncated",
                b(text("url").is_some_and(|s| s.len() > 2048)),
            ),
        ],
    )
    .map_err(|e| Error::Internal(e.to_string()))?;
    let summary_bytes = encode_summary(&summary)?;
    limit(
        "summary_bytes",
        summary_bytes.len() as u64,
        bounds.summary as u64,
    )?;
    let mut values = Vec::new();
    for (name, value) in [
        ("site", identity.split_once(':').expect("identity").0),
        ("problem_id", identity.split_once(':').expect("identity").1),
    ]
    .into_iter()
    .chain(
        settings
            .values
            .iter()
            .map(|(key, value)| (*key, value.as_str())),
    ) {
        if settings.layout.contains(&format!("{{{name}}}")) {
            values.push(obj([("name", s(name)), ("value", s(value))]));
        }
    }
    let manifest = document(
        "archive_manifest",
        transport::platform(),
        vec![
            ("snapshot", s(SID)),
            ("kind", s("problem")),
            ("created_at", s(TIME)),
            ("cpf_version", s(env!("CARGO_PKG_VERSION"))),
            ("identity", s(identity)),
            ("dir", s(selected.identity.name().as_str())),
            (
                "layout",
                obj([
                    ("template", s(&settings.layout)),
                    ("values", Value::Array(values)),
                    ("path", s(layout)),
                ]),
            ),
            ("plan", s(plan)),
            ("profile", opt(settings.profile.as_deref(), s)),
            ("cleanup", s(&settings.cleanup)),
            ("contests", Value::Array(contests)),
            (
                "contests_dropped",
                n(references.len().saturating_sub(64) as u32),
            ),
            ("source_object", s(source_object)),
            ("entries", Value::Array(payload)),
            ("omissions", Value::Array(omissions.to_vec())),
            ("externals", Value::Array(externals.to_vec())),
            ("externals_dropped", n(externals_dropped)),
            ("summary_sha256", s(hash(&summary_bytes))),
            (
                "config_sha256",
                if config.len() <= 1_048_576 {
                    s(hash(config))
                } else {
                    Null
                },
            ),
        ],
    )
    .map_err(|e| Error::Internal(e.to_string()))?;
    let value =
        wire::read::read_json(&encode(&manifest)).map_err(|e| Error::Internal(e.to_string()))?;
    let encoded = manifest::encode(&value).map_err(|e| Error::Internal(e.into()))?;
    limit(
        "manifest_bytes",
        encoded.len() as u64,
        bounds.manifest as u64,
    )?;
    Ok(Prepared {
        summary,
        manifest: value,
        summary_len: summary_bytes.len(),
        manifest_len: encoded.len(),
    })
}

/// The plan and the snapshot writer use the same bounded summary encoding.
pub(super) fn encode_summary(value: &Value) -> Result<Vec<u8>, Error> {
    let bytes = encode(value);
    limit("summary_bytes", bytes.len() as u64, SUMMARY_BYTES as u64)?;
    Ok(bytes)
}
