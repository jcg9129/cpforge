//! Bounded record readers and replay. Paths are derived from validated items,
//! never accepted from a record as authority for a move or unlink.
use super::*;
use std::io::Read;
type Json = serde_json::Value;
pub(super) type PlanIndex<'a> = BTreeMap<(&'a str, &'a str), &'a Entry>;
pub(super) fn plan_index(entries: &[Entry]) -> PlanIndex<'_> {
    entries
        .iter()
        .map(|e| ((e.tree, e.data.path.as_str()), e))
        .collect()
}

fn invalid(message: &str) -> Error {
    Error::Workspace(format!("archive cleanup: {message}"))
}
fn text<'a>(value: &'a Json, key: &str) -> Result<&'a str, Error> {
    value
        .get(key)
        .and_then(Json::as_str)
        .ok_or_else(|| invalid(key))
}
fn number(value: &Json, key: &str) -> Result<u64, Error> {
    let string = text(value, key)?;
    string
        .parse::<u64>()
        .ok()
        .filter(|n| n.to_string() == string)
        .ok_or_else(|| invalid(key))
}
fn token(value: &str, choices: &[&'static str]) -> Result<&'static str, Error> {
    choices
        .iter()
        .copied()
        .find(|choice| *choice == value)
        .ok_or_else(|| invalid("invalid token"))
}
pub(in crate::archive) fn reason(value: &Json, key: &str) -> Result<Option<&'static str>, Error> {
    match value.get(key) {
        Some(Json::Null) => Ok(None),
        Some(Json::String(value)) => token(
            value,
            &[
                "cleanup_mode",
                "delete_discarded",
                "divergent",
                "new",
                "type_changed",
                "unreadable",
                "unrecordable_name",
                "too_many_entries",
                "trash_unavailable",
                "trash_fallback",
                "close",
                "vanished",
                "destination_taken",
                "absent_after_trash",
                "replaced",
                "unexpected_in_staging",
                "trash_unverified",
                "trash_error_after_move",
                "cross_filesystem",
                "home_trash_unusable",
                "unsupported_platform",
                "non_utf8_path",
                "unsafe_parent",
            ],
        )
        .map(Some),
        _ => Err(invalid(key)),
    }
}
fn relative(path: &str, root: bool) -> bool {
    (root && path.is_empty())
        || (!path.is_empty()
            && path.len() <= 1024
            && path.split('/').count() <= 32
            && path
                .split('/')
                .all(|c| crate::names::PortableComponent::new(c).is_ok()))
}
fn digest(value: &Json) -> Result<Option<String>, Error> {
    match value.get("sha256") {
        Some(Json::Null) => Ok(None),
        Some(Json::String(s)) if storage::fetch::hash(s) => Ok(Some(s.clone())),
        _ => Err(invalid("sha256")),
    }
}
pub(in crate::archive) fn bytes(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, Error> {
    let read = (|| {
        let directory = storage::StorageDirectory::open(
            path.parent()
                .ok_or_else(|| std::io::Error::other("missing parent"))?,
        )?;
        let file = directory.open_file(
            path.file_name()
                .ok_or_else(|| std::io::Error::other("missing name"))?,
        )?;
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    })();
    match read {
        Ok(bytes) if bytes.len() <= limit => Ok(Some(bytes)),
        Ok(_) => Err(invalid("record too large")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(path, e)),
    }
}
pub(in crate::archive) fn json(
    path: &Path,
    kind: &str,
    limit: usize,
) -> Result<Option<Json>, Error> {
    let Some(bytes) = bytes(path, limit)? else {
        return Ok(None);
    };
    let value = wire::read::read_json(&bytes).map_err(|e| invalid(&e.to_string()))?;
    if value["schema"].as_u64() != Some(1) {
        return Err(invalid("record schema unsupported"));
    }
    if text(&value, "document")? != kind || !matches!(text(&value, "platform")?, "unix" | "windows")
    {
        return Err(invalid("record envelope"));
    }
    Ok(Some(value))
}
pub(super) fn items(value: &Json, limit: usize) -> Result<&[Json], Error> {
    let items = value["items"].as_array().ok_or_else(|| invalid("items"))?;
    if items.len() > limit || items.iter().any(|i| i.to_string().len() > 1600) {
        return Err(invalid("item bound"));
    }
    Ok(items)
}
pub(super) fn time(value: &Json) -> Result<&str, Error> {
    let time = text(value, "created_at")?;
    if !matches!(time.len(), 20 | 24) || !crate::organisation::timestamp_valid(time) {
        return Err(invalid("created_at"));
    }
    Ok(time)
}
fn entry(value: &Json) -> Result<CleanupEntry, Error> {
    let path = text(value, "path")?;
    let kind = token(
        text(value, "kind")?,
        &["file", "dir", "link", "special", "subtree"],
    )?;
    let object = text(value, "object")?;
    if !relative(path, kind == "subtree") || !retire::object(object) {
        return Err(invalid("item path or object"));
    }
    Ok(CleanupEntry {
        path: path.into(),
        kind,
        object: object.into(),
        size: number(value, "size")?,
        sha256: digest(value)?,
        exec: false,
        reason: None,
    })
}
pub(super) fn decode_item(
    value: &Json,
    pass: usize,
    planned: &PlanIndex<'_>,
) -> Result<Item, Error> {
    if text(value, "pass")? != pass.to_string() {
        return Err(invalid("item pass"));
    }
    let tree = token(
        text(value, "tree")?,
        &["problem", "contest", "fetch", "submit"],
    )?;
    let mut entry = entry(value)?;
    let decision = token(text(value, "decision")?, &["quarantine", "trash", "delete"])?;
    if (pass > 1 && decision == "trash")
        || (entry.kind != "file" && entry.kind != "dir" && decision != "quarantine")
    {
        return Err(invalid("item decision"));
    }
    let wanted = planned.get(&(tree, entry.path.as_str())).copied();
    if let Some(wanted) = wanted {
        entry.exec = wanted.data.exec;
    }
    if matches!(decision, "delete" | "trash")
        && entry.kind == "file"
        && (wanted.is_none() || entry.sha256.is_none())
    {
        return Err(invalid("destructive item without revalidated plan entry"));
    }
    let item_reason = reason(value, "reason")?;
    if decision == "quarantine" && item_reason.is_none() {
        return Err(invalid("quarantine reason"));
    }
    let cause = reason(value, "cause")?;
    if decision == "trash" && entry.kind != "file" {
        return Err(invalid("non-file trash item"));
    }
    if matches!(decision, "delete" | "trash") && entry.kind == "file" {
        let wanted = &wanted
            .ok_or_else(|| invalid("missing destructive plan entry"))?
            .data;
        if wanted.directory || wanted.size != entry.size || wanted.sha256 != entry.sha256 {
            return Err(invalid("destructive item differs from plan"));
        }
    }
    Ok(Item {
        pass: pass.to_string(),
        tree,
        entry,
        decision,
        reason: item_reason,
        cause,
    })
}
pub(super) fn plan(path: &Path) -> Result<Vec<Entry>, Error> {
    let value = json(
        &path.join("plan.json"),
        "archive_plan_inventory",
        1_048_576 + FIRST_LIMIT * 1600,
    )?
    .ok_or_else(|| invalid("missing plan"))?;
    let values = value["entries"]
        .as_array()
        .ok_or_else(|| invalid("plan entries"))?;
    if values.len() > FIRST_LIMIT {
        return Err(invalid("plan bound"));
    }
    let mut entries = Vec::new();
    let mut seen = BTreeSet::new();
    for value in values {
        let data = entry(value)?;
        let tree = token(
            text(value, "tree")?,
            &["problem", "contest", "fetch", "submit"],
        )?;
        if !matches!(data.kind, "file" | "dir") || !seen.insert((tree, data.path.clone())) {
            return Err(invalid("plan entry"));
        }
        let exec = value["exec"]
            .as_bool()
            .ok_or_else(|| invalid("plan exec"))?;
        entries.push(Entry {
            tree,
            data: storage::InventoryEntry {
                path: data.path,
                object: data.object,
                directory: data.kind == "dir",
                size: data.size,
                sha256: data.sha256,
                exec,
            },
            class: None,
            decision: "keep",
        });
    }
    Ok(entries)
}
fn inspect(path: &Path) -> Result<Option<CleanupEntry>, Error> {
    match storage::cleanup_inspect(path) {
        Ok(entry) => Ok(Some(entry)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(path, e)),
    }
}
fn owns(path: &Path, object: &str) -> Result<bool, Error> {
    Ok(inspect(path)?.is_some_and(|e| e.object == object))
}
pub(super) fn publish_equal(
    guard: &WorkspaceGuard<'_>,
    path: &Path,
    expected: &[u8],
) -> Result<bool, Error> {
    if let Some(actual) = bytes(path, 1_048_576 + RECORD_ITEMS * 1_600)? {
        return Ok(actual == expected);
    }
    publish(guard, path, expected)?;
    Ok(true)
}

impl Cleanup<'_> {
    fn quarantine_target(&self, item: &Item, pass: &str) -> PathBuf {
        child(
            &child(&self.quarantine.join("files"), pass).join(item.tree),
            &item.entry.path,
        )
    }
    fn settle_quarantine(&mut self, item: &Item, from: &Path, pass: &str) -> Result<(), Error> {
        let target = self.quarantine_target(item, pass);
        if owns(&target, &item.entry.object)? {
            self.remember(item, target, pass)
        } else if owns(from, &item.entry.object)? {
            if self.dry {
                self.report.pending(item.label(), "pending");
                Ok(())
            } else {
                self.quarantine(item, from, pass)
            }
        } else {
            self.report.pending(item.label(), "vanished");
            Ok(())
        }
    }
    pub(super) fn redirects(&mut self, item: &Item, staging: &Path) -> Result<bool, Error> {
        let path = self
            .path
            .join("redirect")
            .join(format!("{}.toml", self.index));
        let doc = match storage::read_tool_record(&path, 1, |d| {
            if d.iter().any(|(key, _)| {
                !matches!(
                    key,
                    "schema"
                        | "item"
                        | "object"
                        | "size"
                        | "sha256"
                        | "reason"
                        | "destination"
                        | "created_at"
                )
            }) {
                return Err("unknown redirect key");
            }
            Ok(d.clone())
        }) {
            Record::Missing => return Ok(false),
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
        let original = decode_item(
            &original,
            item.pass.parse().map_err(|_| invalid("pass"))?,
            &self.planned_indices,
        )?;
        if encode(&original.value()) != encode(&item.value()) {
            return Err(invalid("redirect item mismatch"));
        }
        let object = get("object")?;
        if !retire::object(object) {
            return Err(invalid("redirect object"));
        }
        let size = get("size")?
            .parse::<u64>()
            .map_err(|_| invalid("redirect size"))?;
        if size.to_string() != get("size")? {
            return Err(invalid("redirect size"));
        }
        let digest = doc.get("sha256").and_then(toml_edit::Item::as_str);
        if (doc.get("sha256").is_some() && digest.is_none())
            || digest.is_some_and(|s| !storage::fetch::hash(s))
        {
            return Err(invalid("redirect hash"));
        }
        let reason = token(get("reason")?, &["new", "divergent"])?;
        let created = get("created_at")?;
        if !crate::organisation::timestamp_valid(created) {
            return Err(invalid("redirect time"));
        }
        let pass = format!("redirect/{}", self.index);
        let target = self.quarantine_target(item, &pass);
        let recorded = wire::decode_native(get("destination")?.as_bytes())
            .map_err(|_| invalid("redirect destination"))?;
        if Path::new(&recorded) != target {
            return Err(invalid("redirect destination mismatch"));
        }
        let actual = if owns(&target, object)? {
            inspect(&target)?
        } else {
            inspect(staging)?
        };
        let Some(mut actual) = actual.filter(|e| e.object == object) else {
            self.report.pending(item.label(), "vanished");
            return Ok(true);
        };
        if actual.kind == "dir" {
            actual.kind = "subtree";
        }
        actual.path = item.entry.path.clone();
        let redirected = Item {
            pass: "redirect".into(),
            tree: item.tree,
            entry: actual,
            decision: "quarantine",
            reason: Some(reason),
            cause: None,
        };
        self.settle_quarantine(&redirected, staging, &pass)?;
        if object != item.entry.object {
            self.report.pending(item.label(), "replaced");
        }
        Ok(true)
    }
    fn settle(&mut self, item: &Item) -> Result<(), Error> {
        let from = source(self.path, item);
        match item.decision {
            "quarantine" => self.settle_quarantine(item, &from, &item.pass),
            "delete" => {
                let staging = child(
                    &self.path.join("delete").join(&item.pass).join(item.tree),
                    &item.entry.path,
                );
                if self.redirects(item, &staging)? {
                    return Ok(());
                }
                if inspect(&staging)?.is_some() {
                    if self.dry {
                        self.report.pending(item.label(), "pending");
                        Ok(())
                    } else {
                        self.delete_staged(item, &staging)
                    }
                } else if owns(&from, &item.entry.object)? {
                    if self.dry {
                        self.report.pending(item.label(), "pending");
                        Ok(())
                    } else {
                        self.delete(item, &from)
                    }
                } else {
                    self.report.deleted += 1;
                    Ok(())
                }
            }
            "trash" => {
                let target = child(&self.bundle.join(item.tree), &item.entry.path);
                if inspect(&target)?.is_some() {
                    if self.dry {
                        self.report.pending(item.label(), "pending");
                    }
                    self.trash_items.push(item.clone());
                } else if owns(&from, &item.entry.object)? {
                    if self.dry {
                        self.report.pending(item.label(), "pending");
                    } else {
                        storage::cleanup_capture(&from, &target, &item.entry.object, self.index)
                            .map_err(|e| io(&target, e))?;
                        self.trash_items.push(item.clone());
                    }
                } else {
                    self.report.pending(item.label(), "vanished");
                }
                Ok(())
            }
            _ => unreachable!("validated decision"),
        }
    }
    pub(super) fn replay_passes(&mut self, manifest: &Json) -> Result<(), Error> {
        for pass in 1..=3 {
            let path = self.path.join(if pass == 1 {
                "cleanup.json".into()
            } else {
                format!("sweep-{pass}.json")
            });
            let limit = if pass == 1 { FIRST_LIMIT } else { SWEEP_LIMIT };
            let items = if let Some(value) =
                json(&path, "archive_cleanup", 1_048_576 + limit * 1600)?
            {
                let created = time(&value)?;
                if pass == 1 {
                    self.time = created.into();
                }
                let mut seen = BTreeSet::new();
                let mut result = Vec::new();
                for value in items(&value, limit)? {
                    let item = decode_item(value, pass, &self.planned_indices)?;
                    if !seen.insert((item.tree, item.entry.path.clone())) {
                        return Err(invalid("duplicate item"));
                    }
                    result.push(item);
                }
                for item in result.iter().filter(|i| i.entry.kind == "subtree") {
                    let prefix = if item.entry.path.is_empty() {
                        String::new()
                    } else {
                        format!("{}/", item.entry.path)
                    };
                    if seen.iter().any(|(tree, path)| {
                        *tree == item.tree && *path != item.entry.path && path.starts_with(&prefix)
                    }) {
                        return Err(invalid("overlapping subtree items"));
                    }
                }
                result
            } else {
                if self.dry && pass > 1 {
                    break;
                }
                let mut items = inventory(self.path, pass, self.entries, self.mode, manifest)?;
                items.retain(|i| {
                    !self.pending_objects.contains(&(
                        i.tree.into(),
                        i.entry.path.clone(),
                        i.entry.object.clone(),
                    ))
                });
                if !self.dry && pass == 1 && items.iter().any(|i| i.decision == "trash") {
                    if let Err(cause) = storage::trash::available(&self.bundle) {
                        for item in items.iter_mut().filter(|i| i.decision == "trash") {
                            item.decision = "quarantine";
                            item.reason = Some("trash_unavailable");
                            item.cause = Some(cause);
                        }
                    }
                }
                if !self.dry {
                    pass_record(self.workspace, &path, &self.time, &items)?;
                }
                if !self.dry && pass == 1 {
                    storage::crash::point("archive.cleanup_planned");
                    storage::crash::barrier("archive.cleanup_planned");
                } else if !self.dry {
                    storage::crash::indexed_point("archive.sweep_planned", pass);
                    storage::crash::barrier(&format!("archive.sweep_planned#{pass}"));
                }
                items
            };
            for (offset, item) in items.iter().filter(|i| i.entry.kind != "dir").enumerate() {
                self.item_indices.insert(
                    (item.pass.clone(), item.tree, item.entry.path.clone()),
                    self.index + offset + 1,
                );
            }
            // A marked call must be reconciled before any other moves. A result
            // is durable authority and must never trigger another trash call.
            let trash_settled = pass == 1 && self.replay_trash(&items, manifest)?;
            for item in items.iter().filter(|i| i.entry.kind != "dir") {
                self.index += 1;
                if item.decision == "delete" {
                    self.staging_paths.insert(
                        child(
                            &self.path.join("delete").join(&item.pass).join(item.tree),
                            &item.entry.path,
                        ),
                        item.entry.object.clone(),
                    );
                    self.redirects.insert(
                        self.path
                            .join("redirect")
                            .join(format!("{}.toml", self.index)),
                    );
                } else if item.decision == "trash" {
                    self.redirects.insert(
                        self.path
                            .join("redirect")
                            .join(format!("{}.toml", self.index)),
                    );
                    self.staging_paths.insert(
                        child(&self.bundle.join(item.tree), &item.entry.path),
                        item.entry.object.clone(),
                    );
                }
                if trash_settled && item.decision == "trash" {
                    continue;
                }
                if !self.dry {
                    storage::crash::barrier(&format!("archive.before_item_move#{}", self.index));
                }
                let unsettled = self.report.unsettled.len() + self.report.dropped;
                if let Err(error) = self.settle(item) {
                    eprintln!("cpf: cleanup {}: {error}", item.label());
                    let label = item.label();
                    if !self.report.reported_paths.contains(&label) {
                        self.report.pending(label, "pending");
                    }
                }
                if self.report.unsettled.len() + self.report.dropped > unsettled {
                    self.pending_objects.insert((
                        item.tree.into(),
                        item.entry.path.clone(),
                        item.entry.object.clone(),
                    ));
                }
                if !self.dry {
                    storage::crash::indexed_point("archive.item_moved", self.index);
                    storage::crash::barrier(&format!("archive.item_moved#{}", self.index));
                }
            }
            if self.dry {
                continue;
            }
            if pass == 1 {
                self.settle_trash(manifest)?;
            }
            if pass > 1 {
                let mut empty = true;
                for tree in ["retired", "fetch", "submit"] {
                    empty &= prune(&self.path.join(tree))?;
                }
                if empty
                    && (pass == 3
                        || !self
                            .path
                            .join("sweep-3.json")
                            .try_exists()
                            .map_err(|e| io(self.path, e))?)
                {
                    break;
                }
                if pass == 3 && self.report.unsettled.is_empty() {
                    self.report.pending(String::new(), "pending");
                }
            }
        }
        Ok(())
    }
}

const RECORDS: [&str; 11] = [
    "lease",
    "plan.json",
    "cleanup.json",
    "sweep-2.json",
    "sweep-3.json",
    "trash-started",
    "trash-result.json",
    "closing",
    "journal.toml",
    "finishing",
    "redirect",
];
pub(in crate::archive) fn check_teardown(
    guard: &WorkspaceGuard<'_>,
    path: &Path,
) -> Result<(), Error> {
    guard.check_path(path)?;
    for entry in list(path)? {
        if !RECORDS
            .iter()
            .any(|n| entry.file_name().is_some_and(|f| f == *n))
        {
            return Err(invalid("unexpected transaction entry"));
        }
        if entry.file_name().is_some_and(|n| n == "redirect") {
            guard.check_path(&entry)?;
            for redirect in list(&entry)? {
                if redirect.extension().is_none_or(|e| e != "toml") {
                    return Err(invalid("unexpected redirect entry"));
                }
                let name = redirect
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .ok_or_else(|| invalid("redirect index"))?;
                if name.parse::<usize>().is_err() {
                    return Err(invalid("redirect index"));
                }
                guard.check_path(&redirect)?;
                if !fs::symlink_metadata(&redirect)
                    .map_err(|e| io(&redirect, e))?
                    .is_file()
                {
                    return Err(invalid("redirect kind"));
                }
            }
        } else if !fs::symlink_metadata(&entry)
            .map_err(|e| io(&entry, e))?
            .is_file()
        {
            return Err(invalid("record kind"));
        }
    }
    Ok(())
}
pub(in crate::archive) fn teardown(guard: &WorkspaceGuard<'_>, path: &Path) -> Result<(), Error> {
    // Even an old finishing intent cannot authorize removing newer metadata.
    close::versions(path)?;
    match storage::read_tool_record(path.join("finishing"), 1, |doc| {
        if doc.len() == 1 {
            Ok(())
        } else {
            Err("invalid finishing marker")
        }
    }) {
        Record::Valid(()) => {}
        other => return Err(invalid(&format!("finishing: {other:?}"))),
    }
    check_teardown(guard, path)?;
    let redirects = path.join("redirect");
    let mut removed = 0;
    for entry in list(&redirects)? {
        fs::remove_file(&entry).map_err(|e| io(&entry, e))?;
        removed += 1;
        storage::crash::indexed_point("archive.teardown", removed);
    }
    if redirects.try_exists().map_err(|e| io(&redirects, e))? {
        fs::remove_dir(&redirects).map_err(|e| io(&redirects, e))?;
    }
    for name in RECORDS.iter().filter(|n| **n != "redirect") {
        let entry = path.join(name);
        match fs::remove_file(&entry) {
            Ok(()) => {
                removed += 1;
                storage::crash::indexed_point("archive.teardown", removed);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io(&entry, e)),
        }
    }
    fs::remove_dir(path).map_err(|e| io(path, e))?;
    storage::sync_retirement(path.parent().expect("transaction parent")).map_err(|e| io(path, e))
}

pub(in crate::archive) fn recover(
    workspace: &Path,
    path: &Path,
    journal: &retire::Journal,
    lease: Arc<JobLease>,
) -> Report {
    let entries = match plan(path) {
        Ok(entries) => entries,
        Err(error) => {
            eprintln!("cpf: {error}");
            let mut report = Report::default();
            report.pending(String::new(), "invalid_record");
            return report;
        }
    };
    let mut cleanup = Cleanup {
        workspace,
        entries: &entries,
        planned_indices: plan_index(&entries),
        mode: journal.cleanup(),
        path,
        txn: &journal.txn,
        time: String::new(),
        quarantine: workspace
            .join(".cpforge")
            .join("quarantine")
            .join(&journal.txn),
        report: Report::default(),
        dry: false,
        saved: Vec::new(),
        index: 0,
        item_indices: BTreeMap::new(),
        pending_objects: BTreeSet::new(),
        bundle: PathBuf::new(),
        trash_items: Vec::new(),
        staging_paths: BTreeMap::new(),
        redirects: BTreeSet::new(),
    };
    let mut lease = Some(lease);
    if let Err(error) = cleanup.run(&mut lease) {
        eprintln!("cpf: cleanup incomplete: {error}");
        cleanup.report.pending(String::new(), "invalid_record");
    }
    cleanup.report
}

impl Cleanup<'_> {
    pub(super) fn trash_outcomes(
        &mut self,
        items: Vec<Item>,
        outcomes: Vec<(&str, Option<&'static str>)>,
    ) -> Result<(), Error> {
        let previous_index = self.index;
        for (mut item, (outcome, reason)) in items.into_iter().zip(outcomes) {
            self.index =
                self.item_indices[&(item.pass.clone(), item.tree, item.entry.path.clone())];
            let from = child(&self.bundle.join(item.tree), &item.entry.path);
            if self.redirects(&item, &from)? {
                continue;
            }
            match outcome {
                "trash" => self.report.trashed += 1,
                "snapshot_only" => self.report.snapshot_only += 1,
                "fallback" => {
                    item.reason = Some("trash_fallback");
                    let from = child(&self.bundle.join(item.tree), &item.entry.path);
                    if let Err(error) = self.settle_quarantine(&item, &from, "1") {
                        eprintln!("cpf: trash fallback {}: {error}", item.label());
                        if !self.report.reported_paths.contains(&item.label()) {
                            self.report.pending(item.label(), "pending");
                        }
                    }
                    if !self.dry {
                        storage::crash::indexed_point("archive.trash_fallback", self.index);
                        storage::crash::barrier("archive.trash_fallback");
                    }
                }
                _ => self
                    .report
                    .pending(item.label(), reason.unwrap_or("pending")),
            }
        }
        self.index = previous_index;
        Ok(())
    }
    fn replay_trash(&mut self, pass: &[Item], manifest: &Json) -> Result<bool, Error> {
        let result = json(
            &self.path.join("trash-result.json"),
            "archive_trash_result",
            1_048_576 + FIRST_LIMIT * 1600,
        )?;
        let started = json(
            &self.path.join("trash-started"),
            "archive_trash_started",
            1_048_576,
        )?;
        if result.is_none() && started.is_none() {
            return Ok(false);
        }
        let marker = started
            .as_ref()
            .ok_or_else(|| invalid("trash result without marker"))?;
        time(marker)?;
        let decode_bundle = |value: &Json| -> Result<(), Error> {
            let path = wire::decode_native(value["bundle"].to_string().as_bytes())
                .map_err(|_| invalid("trash bundle"))?;
            if Path::new(&path) != self.bundle {
                return Err(invalid("trash bundle mismatch"));
            }
            Ok(())
        };
        decode_bundle(marker)?;
        let object = text(marker, "object")?;
        if !retire::object(object) {
            return Err(invalid("trash bundle object"));
        }
        let trash: Vec<_> = pass
            .iter()
            .filter(|i| i.decision == "trash")
            .cloned()
            .collect();
        // A marker describes exactly the successfully bundled objects. An item
        // still at its source was never passed to the backend.
        let mut bundled = Vec::new();
        for item in trash {
            if owns(&source(self.path, &item), &item.entry.object)? {
                self.report.pending(item.label(), "pending");
                self.pending_objects.insert((
                    item.tree.into(),
                    item.entry.path.clone(),
                    item.entry.object.clone(),
                ));
            } else {
                bundled.push(item);
            }
        }
        if number(marker, "items")? != bundled.len() as u64 {
            return Err(invalid("trash marker item count"));
        }
        if let Some(result) = result {
            decode_bundle(&result)?;
            time(&result)?;
            reason(&result, "cause")?;
            let mut seen = BTreeSet::new();
            let mut ordered = Vec::new();
            let mut outcomes = Vec::new();
            for value in items(&result, FIRST_LIMIT)? {
                let actual = entry(value)?;
                let tree = text(value, "tree")?;
                let item = bundled
                    .iter()
                    .find(|i| i.tree == tree && i.entry.path == actual.path)
                    .ok_or_else(|| invalid("unknown trash result item"))?;
                if text(value, "pass")? != "1"
                    || actual.object != item.entry.object
                    || actual.kind != item.entry.kind
                    || actual.size != item.entry.size
                    || actual.sha256 != item.entry.sha256
                    || !seen.insert((item.tree, item.entry.path.clone()))
                {
                    return Err(invalid("trash result item mismatch"));
                }
                let outcome = token(
                    text(value, "outcome")?,
                    &["trash", "fallback", "snapshot_only", "unsettled"],
                )?;
                let reason = reason(value, "reason")?;
                if outcome == "snapshot_only"
                    && !manifest["entries"]
                        .as_array()
                        .expect("manifest entries")
                        .iter()
                        .any(|e| {
                            e["tree"] == item.tree
                                && e["path"].as_str() == Some(item.entry.path.as_str())
                        })
                {
                    return Err(invalid("discarded snapshot-only item"));
                }
                ordered.push(item.clone());
                outcomes.push((outcome, reason));
            }
            if ordered.len() != bundled.len() {
                return Err(invalid("trash result item count"));
            }
            self.trash_outcomes(ordered, outcomes)?;
        } else if self.dry {
            for item in bundled {
                self.report.pending(item.label(), "pending");
            }
        } else {
            self.trash_items = bundled;
            self.reconcile_trash(manifest, Some(object.into()))?;
        }
        if !self.dry {
            prune(&self.path.join("trash"))?;
        }
        Ok(true)
    }
}

pub(in crate::archive) fn inspect_report(
    workspace: &Path,
    path: &Path,
    journal: &retire::Journal,
) -> Report {
    let entries = match plan(path) {
        Ok(entries) => entries,
        Err(_) => {
            let mut report = Report::default();
            report.pending(String::new(), "invalid_record");
            return report;
        }
    };
    let mut cleanup = Cleanup {
        workspace,
        entries: &entries,
        planned_indices: plan_index(&entries),
        mode: journal.cleanup(),
        path,
        txn: &journal.txn,
        time: String::new(),
        quarantine: workspace
            .join(".cpforge")
            .join("quarantine")
            .join(&journal.txn),
        report: Report::default(),
        dry: true,
        saved: Vec::new(),
        index: 0,
        item_indices: BTreeMap::new(),
        pending_objects: BTreeSet::new(),
        bundle: PathBuf::new(),
        trash_items: Vec::new(),
        staging_paths: BTreeMap::new(),
        redirects: BTreeSet::new(),
    };
    if journal.phase != "retired" {
        cleanup.report.pending(String::new(), "source_missing");
        return cleanup.report;
    }
    if let Err(error) = cleanup.run(&mut None) {
        eprintln!("cpf: archive inspection: {error}");
        cleanup.report.pending(String::new(), "invalid_record");
    }
    cleanup.report
}

impl Cleanup<'_> {
    pub(super) fn staging_findings(&mut self) -> Result<(), Error> {
        for name in ["delete", "trash"] {
            let root = self.path.join(name);
            if !self.dry && prune(&root)? {
                continue;
            }
            let entries = match storage::cleanup_inventory(&root, FIRST_LIMIT) {
                Ok(entries) => entries,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(io(&root, e)),
            };
            for entry in entries.into_iter().filter(|e| e.kind != "dir") {
                if self.staging_paths.get(&child(&root, &entry.path)) == Some(&entry.object) {
                    let label = entry
                        .path
                        .split_once('/')
                        .map_or(entry.path.as_str(), |(_, path)| path);
                    if !self.report.reported_paths.contains(label) {
                        self.report.pending(label.into(), "pending");
                    }
                } else {
                    self.report
                        .pending(format!("{name}/{}", entry.path), "unexpected_in_staging");
                }
            }
        }
        for path in list(&self.path.join("redirect"))? {
            if !self.redirects.contains(&path) {
                self.report.pending(
                    format!(
                        "redirect/{}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    ),
                    "unexpected_in_staging",
                );
            }
        }
        Ok(())
    }
}
