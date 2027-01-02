//! Explicit preservation of an unfinishable transaction. Closing intent is
//! independent of the journal; all content moves precede metadata teardown.
use super::*;
use storage::job::{self, JobOwner};
use toml_edit::{ArrayOfTables, DocumentMut, Table};

const TREES: [&str; 6] = ["retired", "fetch", "submit", "facts", "trash", "delete"];

#[derive(Debug)]
struct Captured {
    name: String,
    kind: &'static str,
    object: String,
}
#[derive(Debug)]
struct Intent {
    time: String,
    origin: Value,
    entries: Vec<Captured>,
}
fn invalid(message: &str) -> Error {
    Error::Workspace(format!("archive close: {message}"))
}
fn exists(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io(path, e)),
    }
}
fn inspect(path: &Path) -> Result<Option<CleanupEntry>, Error> {
    match storage::cleanup_inspect(path) {
        Ok(entry) => Ok(Some(entry)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(path, e)),
    }
}
fn directory_entries(path: &Path) -> Result<Vec<PathBuf>, Error> {
    if inspect(path)?.is_none_or(|entry| entry.kind != "dir") {
        return Ok(Vec::new());
    }
    // A closed top-level entry may itself be a link. Never enumerate through
    // it when locating earlier captures or checking metadata versions.
    let directory = storage::StorageDirectory::open(path).map_err(|e| io(path, e))?;
    list(directory.path())
}
fn owned(path: &Path, object: &str) -> Result<bool, Error> {
    Ok(inspect(path)?.is_some_and(|e| e.object == object))
}
fn trash_holds(path: &Path, item: &Item, object: &str) -> Result<bool, Error> {
    for bundle in directory_entries(path)? {
        // Close preserves arbitrary staging entries, including files and links.
        // Only real directories can contain an earlier trash generation.
        if inspect(&bundle)?.is_some_and(|entry| entry.kind == "dir")
            && owned(&child(&bundle.join(item.tree), &item.entry.path), object)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}
fn destination(workspace: &Path, txn: &str) -> PathBuf {
    workspace.join(".cpforge").join("quarantine").join(txn)
}

// Close may remove malformed old metadata, but never newer-schema records.
pub(in crate::archive) fn versions(path: &Path) -> Result<(), Error> {
    for record in directory_entries(path)? {
        let name = record.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if TREES.contains(&name) || name == "lease" {
            continue;
        }
        storage::checked_path(path, &record, false)?;
        if name == "redirect" {
            versions(&record)?;
        } else if name.ends_with(".json") || name == "trash-started" {
            if let Some(bytes) = replay::bytes(&record, 1_048_576 + RECORD_ITEMS * 1600)? {
                if wire::read::read_json(&bytes)
                    .is_ok_and(|v| v["schema"].as_u64().is_some_and(|n| n > 1))
                {
                    return Err(invalid("too_new record; kept"));
                }
            }
        } else if matches!(
            storage::read_tool_record(&record, 1, |_| Ok::<_, &'static str>(())),
            Record::TooNew { .. }
        ) {
            return Err(invalid("too_new record; kept"));
        }
    }
    Ok(())
}
fn origin(journal: Option<&retire::Journal>) -> Result<Value, Error> {
    Ok(obj([
        ("kind", s("archive")),
        ("identity", opt(journal.map(|j| &j.identity), s)),
        ("dir", opt(journal.map(|j| &j.dir), s)),
        ("snapshot", opt(journal.map(retire::Journal::snapshot), s)),
        (
            "snapshot_path",
            match journal {
                Some(journal) => native(&journal.snapshot_path()?),
                None => Null,
            },
        ),
    ]))
}
fn capture(path: &Path, journal: Option<&retire::Journal>) -> Result<Intent, Error> {
    let mut entries = Vec::new();
    for name in TREES {
        if let Some(entry) = inspect(&path.join(name))? {
            entries.push(Captured {
                name: name.into(),
                kind: entry.kind,
                object: entry.object,
            });
        }
    }
    Ok(Intent {
        time: crate::organisation::now()?,
        origin: origin(journal)?,
        entries,
    })
}
impl Intent {
    fn encode(&self) -> Vec<u8> {
        let mut doc = DocumentMut::new();
        doc["schema"] = toml_edit::value(1);
        doc["created_at"] = toml_edit::value(self.time.as_str());
        doc["origin"] =
            toml_edit::value(String::from_utf8(encode(&self.origin)).expect("JSON UTF-8"));
        let mut entries = ArrayOfTables::new();
        for entry in &self.entries {
            let mut table = Table::new();
            table["name"] = toml_edit::value(entry.name.as_str());
            table["kind"] = toml_edit::value(entry.kind);
            table["object"] = toml_edit::value(entry.object.as_str());
            entries.push(table);
        }
        doc["entry"] = toml_edit::Item::ArrayOfTables(entries);
        doc.to_string().into_bytes()
    }
}
fn read(path: &Path) -> Result<Intent, Error> {
    let record = storage::read_tool_record(path.join("closing"), 1, |doc| {
        if doc
            .iter()
            .any(|(k, _)| !matches!(k, "schema" | "created_at" | "origin" | "entry"))
        {
            return Err("unknown closing field");
        }
        let time = doc
            .get("created_at")
            .and_then(toml_edit::Item::as_str)
            .ok_or("closing time")?;
        if !crate::organisation::timestamp_valid(time) {
            return Err("closing time");
        }
        let origin = doc
            .get("origin")
            .and_then(toml_edit::Item::as_str)
            .ok_or("closing origin")?;
        let json = wire::read::read_json(origin.as_bytes()).map_err(|_| "closing origin")?;
        let origin = wire_value(&json);
        if json["kind"] != "archive" || !json.is_object() {
            return Err("closing origin");
        }
        for key in ["identity", "dir", "snapshot", "snapshot_path"] {
            if json.get(key).is_none() {
                return Err("closing origin");
            }
        }
        if !json["identity"].is_null() {
            let identity = json["identity"].as_str().ok_or("closing identity")?;
            let parsed =
                crate::names::ProblemIdentity::parse(identity).map_err(|_| "closing identity")?;
            if (if json["snapshot"]
                .as_str()
                .is_some_and(|s| s.starts_with("c-"))
            {
                json["dir"]
                    .as_str()
                    .is_none_or(|s| crate::names::Identifier::new(s).is_err())
            } else {
                json["dir"].as_str() != Some(parsed.name().as_str())
            }) || !json["snapshot"].as_str().is_some_and(manifest::snapshot_id)
            {
                return Err("closing origin binding");
            }
            let path = wire::decode_native(json["snapshot_path"].to_string().as_bytes())
                .map_err(|_| "closing snapshot path")?;
            if !Path::new(&path).is_absolute() {
                return Err("closing snapshot path");
            }
        } else if ["dir", "snapshot", "snapshot_path"]
            .iter()
            .any(|k| !json[*k].is_null())
        {
            return Err("closing origin binding");
        }
        let empty = ArrayOfTables::new();
        let tables = match doc.get("entry") {
            None => &empty,
            Some(item) => item.as_array_of_tables().ok_or("closing entries")?,
        };
        if tables.len() > 6 {
            return Err("closing entry bound");
        }
        let mut entries = Vec::new();
        let mut seen = BTreeSet::new();
        for table in tables {
            if table
                .iter()
                .any(|(k, _)| !matches!(k, "name" | "kind" | "object"))
            {
                return Err("closing entry key");
            }
            let get = |key| {
                table
                    .get(key)
                    .and_then(toml_edit::Item::as_str)
                    .ok_or("closing entry")
            };
            let name = get("name")?;
            if !TREES.contains(&name) || !seen.insert(name) {
                return Err("closing name");
            }
            let kind = match get("kind")? {
                "dir" => "dir",
                "file" => "file",
                "link" => "link",
                "special" => "special",
                _ => return Err("closing kind"),
            };
            let object = get("object")?;
            if !retire::object(object) {
                return Err("closing object");
            }
            entries.push(Captured {
                name: name.into(),
                kind,
                object: object.into(),
            });
        }
        Ok(Intent {
            time: time.into(),
            origin,
            entries,
        })
    });
    match record {
        Record::Valid(intent) => Ok(intent),
        other => Err(invalid(&format!("closing: {other:?}"))),
    }
}
fn wire_value(value: &serde_json::Value) -> Value {
    // Parsed origin is data only; move paths are always derived locally.
    Value::Verbatim(value.to_string().into_bytes())
}
fn value(item: &Item, entry: &CleanupEntry, reason: &str, outcome: &str) -> Value {
    let mut fields = vec![
        ("pass", s(&item.pass)),
        ("tree", s(item.tree)),
        ("path", s(&item.entry.path)),
        ("kind", s(entry.kind)),
        ("size", u(entry.size)),
        ("sha256", opt(entry.sha256.as_deref(), s)),
        ("reason", s(reason)),
        ("outcome", s(outcome)),
    ];
    if entry.kind == "subtree" && outcome == "unsettled" {
        fields.extend([("files", u(0)), ("bytes", u(0))]);
    }
    Value::Object(fields)
}
fn saved(item: &Item, path: &Path, reason: &str) -> Result<Option<Value>, Error> {
    let Some(mut actual) = inspect(path)?.filter(|e| e.object == item.entry.object) else {
        return Ok(None);
    };
    actual.kind = item.entry.kind;
    let mut result = value(item, &actual, reason, "quarantined");
    if actual.kind == "subtree" {
        let (files, bytes) = storage::cleanup_measure(path).map_err(|e| io(path, e))?;
        if let Value::Object(fields) = &mut result {
            fields.extend([("files", u(files)), ("bytes", u(bytes))]);
        }
    }
    Ok(Some(result))
}
fn moved_source(path: &Path, quarantine: &Path, item: &Item) -> PathBuf {
    let original = source(path, item);
    let name = if item.tree == "problem" {
        "retired"
    } else {
        item.tree
    };
    let closed = child(
        &quarantine.join("files").join("close").join(name),
        &item.entry.path,
    );
    if original.exists() { original } else { closed }
}

// Version checks run before any close moves. Bad older metadata cannot supply
// paths or outcomes, but must not prevent preservation and teardown forever.
// Report the record whose prior outcomes could not be reconstructed.
fn metadata<T>(path: &Path, result: Result<T, Error>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            eprintln!(
                "cpf: archive close: unsettled prior outcomes: {}: {error}",
                path.display()
            );
            None
        }
    }
}

fn prior_pass(
    path: &Path,
    pass: usize,
    planned: &replay::PlanIndex<'_>,
    intent: &mut Intent,
) -> Result<Option<Vec<Item>>, Error> {
    let limit = if pass == 1 { FIRST_LIMIT } else { SWEEP_LIMIT };
    let Some(record) = replay::json(path, "archive_cleanup", 1_048_576 + limit * 1600)? else {
        return Ok(None);
    };
    let time = replay::time(&record)?;
    let mut seen = BTreeSet::new();
    let mut items = Vec::new();
    for raw in replay::items(&record, limit)? {
        let item = replay::decode_item(raw, pass, planned)?;
        if !seen.insert((item.tree, item.entry.path.clone())) {
            return Err(invalid("duplicate prior item"));
        }
        items.push(item);
    }
    if time < intent.time.as_str() {
        intent.time = time.into();
    }
    Ok(Some(items))
}

fn prior_redirect(
    path: &Path,
    item: &Item,
    planned: &replay::PlanIndex<'_>,
) -> Result<(Item, &'static str, String), Error> {
    let doc = match storage::read_tool_record(path, 1, |d| Ok::<_, &'static str>(d.clone())) {
        Record::Valid(doc) => doc,
        other => return Err(invalid(&format!("redirect: {other:?}"))),
    };
    let get = |key| {
        doc.get(key)
            .and_then(toml_edit::Item::as_str)
            .ok_or_else(|| invalid("redirect field"))
    };
    let original =
        wire::read::read_json(get("item")?.as_bytes()).map_err(|_| invalid("redirect item"))?;
    let pass = item.pass.parse().map_err(|_| invalid("redirect pass"))?;
    if encode(&replay::decode_item(&original, pass, planned)?.value()) != encode(&item.value()) {
        return Err(invalid("redirect item binding"));
    }
    let object = get("object")?;
    if !retire::object(object) {
        return Err(invalid("redirect object"));
    }
    let reason = match get("reason")? {
        "new" => "new",
        "divergent" => "divergent",
        _ => return Err(invalid("redirect reason")),
    };
    let mut redirected = item.clone();
    redirected.pass = "redirect".into();
    redirected.entry.object = object.into();
    let size = get("size")?
        .parse::<u64>()
        .map_err(|_| invalid("redirect size"))?;
    if size.to_string() != get("size")? {
        return Err(invalid("redirect size"));
    }
    redirected.entry.size = size;
    redirected.entry.sha256 = match doc.get("sha256") {
        Some(value) => Some(
            value
                .as_str()
                .filter(|s| storage::fetch::hash(s))
                .ok_or_else(|| invalid("redirect hash"))?
                .into(),
        ),
        None => None,
    };
    let created = get("created_at")?;
    if !crate::organisation::timestamp_valid(created) {
        return Err(invalid("redirect time"));
    }
    Ok((redirected, reason, created.into()))
}

// Reconstruct individual prior outcomes from the durable item journals. Closed
// subtrees cover still-present pending items; missing generations retain their
// unsettled records. No capped human-report list is used for this record.
fn prior(path: &Path, quarantine: &Path, intent: &mut Intent) -> Result<Vec<Value>, Error> {
    let planned = if exists(&path.join("plan.json"))? {
        metadata(&path.join("plan.json"), replay::plan(path)).unwrap_or_default()
    } else {
        Vec::new()
    };
    let planned_indices = replay::plan_index(&planned);
    let trash_path = path.join("trash-result.json");
    let trash = metadata(
        &trash_path,
        replay::json(
            &trash_path,
            "archive_trash_result",
            1_048_576 + FIRST_LIMIT * 1600,
        ),
    )
    .flatten();
    let mut result = Vec::new();
    let mut index = 0;
    let mut indices_known = true;
    for pass in 1..=3 {
        let name = if pass == 1 {
            "cleanup.json".into()
        } else {
            format!("sweep-{pass}.json")
        };
        let record_path = path.join(name);
        let Some(items) = metadata(
            &record_path,
            prior_pass(&record_path, pass, &planned_indices, intent),
        ) else {
            // Redirect numbers count every earlier non-directory item. Once a
            // pass is malformed, later numbers cannot safely be bound to items.
            indices_known = false;
            continue;
        };
        for item in items.unwrap_or_default() {
            if item.entry.kind == "dir" {
                continue;
            }
            if !indices_known {
                result.push(value(&item, &item.entry, "unreadable", "unsettled"));
                continue;
            }
            index += 1;
            let target = child(
                &quarantine.join("files").join(&item.pass).join(item.tree),
                &item.entry.path,
            );
            let redirect = path.join("redirect").join(format!("{index}.toml"));
            if exists(&redirect)? {
                let Some((mut redirected, reason, created)) = metadata(
                    &redirect,
                    prior_redirect(&redirect, &item, &planned_indices),
                ) else {
                    result.push(value(&item, &item.entry, "unreadable", "unsettled"));
                    continue;
                };
                let object = redirected.entry.object.clone();
                let target = child(
                    &quarantine
                        .join("files")
                        .join("redirect")
                        .join(index.to_string())
                        .join(item.tree),
                    &item.entry.path,
                );
                if created < intent.time {
                    intent.time = created;
                }
                let actual = inspect(&target)?;
                if let Some(actual) = actual.filter(|e| e.object == object) {
                    redirected.entry.kind = if actual.kind == "dir" {
                        "subtree"
                    } else {
                        actual.kind
                    };
                    result.push(saved(&redirected, &target, reason)?.expect("owned redirect"));
                } else {
                    // A redirect interrupted before its move can be inside a
                    // closed staging subtree. That subtree already records its
                    // preservation; do not invent a vanished generation.
                    let closed = quarantine.join("files").join("close");
                    let staged = child(
                        &closed.join("delete").join(&item.pass).join(item.tree),
                        &item.entry.path,
                    );
                    let covered = owned(&staged, &object)?
                        || trash_holds(&closed.join("trash"), &item, &object)?;
                    if !covered {
                        result.push(value(
                            &redirected,
                            &redirected.entry,
                            "vanished",
                            "unsettled",
                        ));
                    }
                }
                if object != item.entry.object {
                    result.push(value(&item, &item.entry, "replaced", "unsettled"));
                }
                continue;
            }
            if let Some(saved) = saved(&item, &target, item.reason.unwrap_or("trash_fallback"))? {
                result.push(saved);
                continue;
            }
            let from = moved_source(path, quarantine, &item);
            if item.decision == "quarantine" {
                if !owned(&from, &item.entry.object)? {
                    result.push(value(&item, &item.entry, "vanished", "unsettled"));
                } else if exists(&target)? {
                    result.push(value(&item, &item.entry, "destination_taken", "unsettled"));
                }
            } else if item.decision == "trash" {
                let outcome =
                    trash
                        .as_ref()
                        .and_then(|r| r["items"].as_array())
                        .and_then(|items| {
                            items.iter().find(|v| {
                                v["tree"].as_str() == Some(item.tree)
                                    && v["path"].as_str() == Some(item.entry.path.as_str())
                            })
                        });
                if let Some(outcome) = outcome {
                    if outcome["outcome"] == "unsettled" {
                        let reason = metadata(&trash_path, replay::reason(outcome, "reason"))
                            .unwrap_or(Some("unreadable"))
                            .unwrap_or("absent_after_trash");
                        result.push(value(&item, &item.entry, reason, "unsettled"));
                    } else if outcome["outcome"] == "fallback" {
                        // A fallback still in a closed bundle is covered by the
                        // close subtree; otherwise its generation vanished.
                        let bundle = path.join("trash");
                        let closed = quarantine.join("files").join("close").join("trash");
                        let root = if bundle.exists() { bundle } else { closed };
                        let found = trash_holds(&root, &item, &item.entry.object)?;
                        if !found {
                            result.push(value(&item, &item.entry, "vanished", "unsettled"));
                        }
                    }
                } else if !owned(&from, &item.entry.object)? {
                    let root = quarantine.join("files").join("close").join("trash");
                    let found = trash_holds(&root, &item, &item.entry.object)?;
                    if !found {
                        result.push(value(&item, &item.entry, "vanished", "unsettled"));
                    }
                }
            }
        }
    }
    Ok(result)
}

fn finish(
    guard: &WorkspaceGuard<'_>,
    path: &Path,
    txn: &str,
    intent: &mut Intent,
    owner: &mut Option<JobOwner>,
) -> Result<bool, Error> {
    let quarantine = destination(guard.root(), txn);
    let mut items = prior(path, &quarantine, intent)?;
    for entry in &intent.entries {
        let target = quarantine.join("files").join("close").join(&entry.name);
        let actual = inspect(&target)?.filter(|e| e.object == entry.object);
        if actual.is_none() {
            eprintln!("cpf: archive {txn}: {}: vanished", entry.name);
        }
        let mut fields = vec![
            ("pass", s("close")),
            ("tree", s(&entry.name)),
            ("path", s("")),
            (
                "kind",
                s(if entry.kind == "dir" {
                    "subtree"
                } else {
                    entry.kind
                }),
            ),
            ("size", u(actual.as_ref().map_or(0, |e| e.size))),
            (
                "sha256",
                opt(actual.as_ref().and_then(|e| e.sha256.as_deref()), s),
            ),
            (
                "reason",
                s(if actual.is_some() {
                    "close"
                } else {
                    "vanished"
                }),
            ),
            (
                "outcome",
                s(if actual.is_some() {
                    "quarantined"
                } else {
                    "unsettled"
                }),
            ),
        ];
        if entry.kind == "dir" {
            let (files, bytes) = if actual.is_some() {
                storage::cleanup_measure(&target).map_err(|e| io(&target, e))?
            } else {
                (0, 0)
            };
            fields.extend([("files", u(files)), ("bytes", u(bytes))]);
        }
        items.push(Value::Object(fields));
    }
    guard.create_dir_all(&quarantine)?;
    let bytes = quarantine_record(txn, &intent.time, intent.origin.clone(), items)?;
    if !replay::publish_equal(guard, &quarantine.join("record.json"), &bytes)? {
        eprintln!("cpf: archive {txn}: record_mismatch");
        return Ok(false);
    }
    storage::crash::point("archive.record_published");
    replay::check_teardown(guard, path)?;
    publish(guard, &path.join("finishing"), b"schema = 1\n")?;
    storage::crash::point("archive.finishing");
    drop(owner.take());
    replay::teardown(guard, path)?;
    Ok(true)
}

pub(in crate::archive) fn continue_close(
    guard: &WorkspaceGuard<'_>,
    path: &Path,
    mut owner: Option<JobOwner>,
) -> Result<bool, Error> {
    versions(path)?;
    let mut intent = read(path)?;
    let txn = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| invalid("transaction name"))?;
    let quarantine = destination(guard.root(), txn);
    versions(&quarantine)?;
    for (index, entry) in intent.entries.iter().enumerate() {
        let target = quarantine.join("files").join("close").join(&entry.name);
        if owned(&target, &entry.object)? {
            continue;
        }
        let source = path.join(&entry.name);
        if owned(&source, &entry.object)? {
            storage::cleanup_move(&source, &target, &entry.object).map_err(|e| io(&source, e))?;
            storage::crash::indexed_point("archive.close_moved", index + 1);
        }
    }
    finish(guard, path, txn, &mut intent, &mut owner)
}

pub(in crate::archive) fn run(txn: &str, apply: bool) -> Result<ExitCode, Error> {
    job::JobId::parse(txn).map_err(|_| invalid("invalid transaction id"))?;
    let workspace = crate::workspace_commands::root()?;
    let path = workspace.join(".cpforge").join("archive").join(txn);
    if !exists(&path)? {
        return Err(invalid("transaction missing"));
    }
    let lock = storage::WorkspaceLock::new(&workspace)?;
    let guard = if apply {
        lock.acquire("archive close")?
    } else {
        lock.inspect("archive close plan")?
    };
    crate::workspace_commands::recovery_warnings(&guard);
    // Rule R may have completed an interrupted teardown on acquisition.
    if !exists(&path)? {
        return Ok(ExitCode::Success);
    }
    guard.check_path(&path)?;
    let owner = match job::probe(&path) {
        job::ProbeOutcome::Held => return Err(invalid("lease_held")),
        job::ProbeOutcome::Failed(e) => return Err(io(&path, e)),
        job::ProbeOutcome::Acquired(probe) => Some(probe.into_archive_owner()),
        job::ProbeOutcome::Absent => None,
    };
    versions(&path)?;
    versions(&destination(&workspace, txn))?;
    let closing = exists(&path.join("closing"))?;
    let intent = if closing {
        read(&path)?
    } else {
        let journal = match retire::read(&path.join("journal.toml")) {
            Record::Valid(journal) if journal.txn == txn => Some(journal),
            _ => None,
        };
        capture(&path, journal.as_ref())?
    };
    let mut plan = String::new();
    for entry in &intent.entries {
        use std::fmt::Write;
        writeln!(
            &mut plan,
            "close {txn}: quarantine {} ({})",
            entry.name, entry.kind
        )
        .expect("write plan string");
    }
    {
        use std::io::Write;
        let mut stdout = std::io::stdout().lock();
        stdout
            .write_all(plan.as_bytes())
            .and_then(|()| stdout.flush())
            .map_err(|e| invalid(&format!("cannot write plan: {e}")))?;
    }
    if !apply {
        return Ok(ExitCode::Success);
    }
    if !closing {
        publish(&guard, &path.join("closing"), &intent.encode())?;
        storage::crash::point("archive.closing");
    }
    match continue_close(&guard, &path, owner) {
        Ok(true) => Ok(ExitCode::Success),
        Ok(false) => Ok(ExitCode::Partial),
        Err(e) => {
            eprintln!("cpf: {e}");
            Ok(ExitCode::Partial)
        }
    }
}
