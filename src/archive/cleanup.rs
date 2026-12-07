//! Live cleanup under the retirement lease. Records are published under short
//! workspace locks; file moves never hold that lock. Replay belongs to recovery.
use super::*;
use std::sync::Arc;
use storage::{CleanupEntry, WorkspaceGuard, job::JobLease};
mod trash;

const FIRST_LIMIT: usize = 20_000;
const SWEEP_LIMIT: usize = 4_096;
const RECORD_ITEMS: usize = 56_390;

fn quarantine_record(
    txn: &str,
    time: &str,
    origin: Value,
    items: Vec<Value>,
) -> Result<Vec<u8>, Error> {
    if items.len() > RECORD_ITEMS || items.iter().any(|item| encode(item).len() > 1_600) {
        return Err(Error::Workspace(
            "quarantine record item bound exceeded".into(),
        ));
    }
    let value = document(
        "quarantine_record",
        transport::platform(),
        vec![
            ("id", s(txn)),
            ("created_at", s(time)),
            ("origin", origin),
            ("items", Value::Array(items)),
        ],
    )
    .map_err(|e| Error::Internal(e.to_string()))?;
    let bytes = encode(&value);
    if bytes.len() > 1_048_576 + RECORD_ITEMS * 1_600 {
        return Err(Error::Workspace("quarantine record exceeds bound".into()));
    }
    Ok(bytes)
}

#[derive(Debug, Default)]
pub(super) struct Report {
    pub complete: bool,
    pub quarantined: usize,
    pub deleted: usize,
    trashed: usize,
    snapshot_only: usize,
    quarantine: Option<String>,
    unsettled: Vec<(String, &'static str)>,
    dropped: usize,
}
impl Report {
    fn pending(&mut self, path: String, reason: &'static str) {
        if self.unsettled.len() < 64 {
            self.unsettled.push((path, reason));
        } else {
            self.dropped += 1;
        }
    }
    pub fn value(&self) -> Value {
        obj([
            (
                "state",
                s(if self.complete {
                    "complete"
                } else {
                    "incomplete"
                }),
            ),
            ("trashed", n(self.trashed as u32)),
            ("quarantined", n(self.quarantined as u32)),
            ("deleted", n(self.deleted as u32)),
            ("snapshot_only", n(self.snapshot_only as u32)),
            ("quarantine", opt(self.quarantine.as_deref(), s)),
            (
                "unsettled",
                Value::Array(
                    self.unsettled
                        .iter()
                        .map(|(path, reason)| obj([("path", s(path)), ("reason", s(*reason))]))
                        .collect(),
                ),
            ),
            ("unsettled_dropped", n(self.dropped as u32)),
        ])
    }
}

#[derive(Debug, Clone)]
struct Item {
    pass: String,
    tree: &'static str,
    entry: CleanupEntry,
    decision: &'static str,
    reason: Option<&'static str>,
    cause: Option<&'static str>,
}
impl Item {
    fn value(&self) -> Value {
        obj([
            ("pass", s(&self.pass)),
            ("tree", s(self.tree)),
            ("path", s(&self.entry.path)),
            ("kind", s(self.entry.kind)),
            ("object", s(&self.entry.object)),
            ("size", u(self.entry.size)),
            ("sha256", opt(self.entry.sha256.as_deref(), s)),
            ("decision", s(self.decision)),
            ("reason", opt(self.reason, s)),
            ("cause", opt(self.cause, s)),
        ])
    }
    fn label(&self) -> String {
        if self.entry.path.is_empty() {
            self.tree.into()
        } else {
            format!("{}/{}", self.tree, self.entry.path)
        }
    }
}

fn child(base: &Path, path: &str) -> PathBuf {
    if path.is_empty() {
        base.into()
    } else {
        path.split('/').fold(base.into(), |p, c| p.join(c))
    }
}
fn source(path: &Path, item: &Item) -> PathBuf {
    child(
        &path.join(if item.tree == "problem" {
            "retired"
        } else {
            item.tree
        }),
        &item.entry.path,
    )
}
fn same(entry: &CleanupEntry, size: u64, exec: bool, digest: Option<&str>) -> bool {
    entry.size == size
        && entry.exec == exec
        && entry.sha256.as_deref() == digest
        && digest.is_some()
}
fn decision(
    entry: &CleanupEntry,
    tree: &str,
    plan: &publish::SnapshotPlan,
    manifest: &serde_json::Value,
) -> (&'static str, Option<&'static str>) {
    if let Some(reason) = entry.reason {
        return ("quarantine", Some(reason));
    }
    if entry.kind == "dir" {
        return ("delete", None);
    }
    if entry.kind != "file" {
        return ("quarantine", Some("type_changed"));
    }
    let wanted = plan
        .entries
        .iter()
        .find(|e| e.tree == tree && e.data.path == entry.path);
    let Some(wanted) = wanted else {
        return ("quarantine", Some("new"));
    };
    if wanted.data.directory {
        return ("quarantine", Some("type_changed"));
    }
    let kept = manifest["entries"]
        .as_array()
        .expect("validated entries")
        .iter()
        .find(|e| e["tree"] == tree && e["path"].as_str() == Some(entry.path.as_str()));
    let matches = if let Some(kept) = kept {
        let key = if tree == "problem" && entry.path == "problem.toml" {
            "source_sha256"
        } else {
            "sha256"
        };
        kept["kind"] == "file"
            && same(
                entry,
                kept["size"]
                    .as_str()
                    .and_then(|s| s.parse().ok())
                    .expect("validated size"),
                kept["exec"].as_bool().expect("validated exec"),
                kept[key].as_str(),
            )
    } else {
        same(
            entry,
            wanted.data.size,
            wanted.data.exec,
            wanted.data.sha256.as_deref(),
        )
    };
    if !matches {
        return ("quarantine", Some("divergent"));
    }
    if tree != "problem" {
        return ("delete", None);
    }
    match plan.cleanup.as_str() {
        "quarantine" => ("quarantine", Some("cleanup_mode")),
        "delete" if kept.is_none() => ("quarantine", Some("delete_discarded")),
        "delete" => ("delete", None),
        _ => ("trash", None),
    }
}

fn inventory(
    path: &Path,
    pass: usize,
    plan: &publish::SnapshotPlan,
    manifest: &serde_json::Value,
) -> Result<Vec<Item>, Error> {
    let limit = if pass == 1 { FIRST_LIMIT } else { SWEEP_LIMIT };
    let mut items = Vec::new();
    for tree in ["problem", "fetch", "submit"] {
        let root = path.join(if tree == "problem" { "retired" } else { tree });
        let entries = match storage::cleanup_inventory(&root, limit) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(io(&root, e)),
        };
        let mut covered = Vec::<String>::new();
        for mut entry in entries {
            if covered.iter().any(|prefix| entry.path.starts_with(prefix)) {
                continue;
            }
            if entry.kind == "dir"
                && plan.entries.iter().any(|wanted| {
                    wanted.tree == tree && wanted.data.path == entry.path && !wanted.data.directory
                })
            {
                covered.push(format!("{}/", entry.path));
                entry.kind = "subtree";
                entry.reason = Some("type_changed");
            }
            if entry.kind == "dir" && entry.path.is_empty() {
                continue;
            }
            let (decision, reason) = if entry.kind == "dir" {
                ("delete", None)
            } else if pass > 1 {
                ("quarantine", Some(entry.reason.unwrap_or("new")))
            } else {
                decision(&entry, tree, plan, manifest)
            };
            items.push(Item {
                pass: pass.to_string(),
                tree,
                entry,
                decision,
                reason,
                cause: None,
            });
        }
    }
    if items.len() > limit || items.iter().any(|i| i.reason == Some("too_many_entries")) {
        // Restart as one subtree per present tree, including trees already read.
        items.clear();
        for tree in ["problem", "fetch", "submit"] {
            let root = path.join(if tree == "problem" { "retired" } else { tree });
            match storage::cleanup_inspect(&root) {
                Ok(mut entry) => {
                    entry.kind = "subtree";
                    entry.reason = Some("too_many_entries");
                    items.push(Item {
                        pass: pass.to_string(),
                        tree,
                        entry,
                        decision: "quarantine",
                        reason: Some("too_many_entries"),
                        cause: None,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(io(&root, e)),
            }
        }
    }
    // Collapse the ordinary root entry if its subtree is the item.
    for tree in ["problem", "fetch", "submit"] {
        if items
            .iter()
            .any(|i| i.tree == tree && i.entry.path.is_empty() && i.entry.kind == "subtree")
        {
            items.retain(|i| i.tree != tree || i.entry.kind == "subtree");
        }
    }
    Ok(items)
}

fn publish(guard: &WorkspaceGuard<'_>, path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let result = storage::publish_file_noclobber(guard, path, bytes)?;
    if !matches!(result.durability, storage::Durability::Ok) {
        return Err(Error::Workspace(
            "cleanup record durability uncertain".into(),
        ));
    }
    Ok(())
}
fn record(workspace: &Path, path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let lock = storage::WorkspaceLock::new(workspace)?;
    let guard = lock.acquire("archive cleanup record")?;
    if let Some(parent) = path.parent() {
        guard.create_dir_all(parent)?;
    }
    publish(&guard, path, bytes)
}
fn pass_record(workspace: &Path, path: &Path, time: &str, items: &[Item]) -> Result<(), Error> {
    let value = document(
        "archive_cleanup",
        transport::platform(),
        vec![
            ("created_at", s(time)),
            (
                "items",
                Value::Array(items.iter().map(Item::value).collect()),
            ),
        ],
    )
    .map_err(|e| Error::Internal(e.to_string()))?;
    let bytes = encode(&value);
    let limit = if path.file_name().is_some_and(|n| n == "cleanup.json") {
        FIRST_LIMIT
    } else {
        SWEEP_LIMIT
    };
    if bytes.len() > 1_048_576 + limit * 1_600
        || items.iter().any(|i| encode(&i.value()).len() > 1_600)
    {
        return Err(Error::Workspace("cleanup record exceeds bound".into()));
    }
    record(workspace, path, &bytes)
}

struct Cleanup<'a> {
    plan: &'a publish::SnapshotPlan,
    path: &'a Path,
    txn: &'a str,
    time: String,
    quarantine: PathBuf,
    report: Report,
    saved: Vec<(Value, PathBuf, String)>,
    index: usize,
    pending_objects: BTreeSet<(String, String, String)>,
    bundle: PathBuf,
    trash_items: Vec<Item>,
}
impl Cleanup<'_> {
    fn quarantine(&mut self, item: &Item, from: &Path, pass: &str) -> Result<(), Error> {
        let target = child(
            &child(&self.quarantine.join("files"), pass).join(item.tree),
            &item.entry.path,
        );
        match storage::cleanup_move(from, &target, &item.entry.object) {
            Ok(()) => {}
            Err(e) => {
                self.report.pending(
                    item.label(),
                    if e.kind() == std::io::ErrorKind::AlreadyExists {
                        "destination_taken"
                    } else {
                        "pending"
                    },
                );
                return Err(io(&target, e));
            }
        }
        self.report.quarantined += 1;
        self.report.quarantine = Some(self.txn.into());
        let mut fields = vec![
            (
                "pass",
                s(if pass.starts_with("redirect/") {
                    "redirect"
                } else {
                    pass
                }),
            ),
            ("tree", s(item.tree)),
            ("path", s(&item.entry.path)),
            ("kind", s(item.entry.kind)),
            ("size", u(item.entry.size)),
            ("sha256", opt(item.entry.sha256.as_deref(), s)),
            ("reason", s(item.reason.unwrap_or("new"))),
            ("outcome", s("quarantined")),
        ];
        if item.entry.kind == "subtree" {
            let measured = storage::measure_owned_tree(&self.plan.workspace, &target)?;
            if !measured.errors.is_empty() || !measured.skipped.is_empty() {
                return Err(Error::Workspace(
                    "quarantine subtree measurement incomplete".into(),
                ));
            }
            fields.push((
                "files",
                u(storage::cleanup_count(&target).map_err(|e| io(&target, e))?),
            ));
            fields.push(("bytes", u(measured.bytes)));
        }
        self.saved
            .push((Value::Object(fields), target, item.entry.object.clone()));
        Ok(())
    }

    fn delete(&mut self, item: &Item, from: &Path) -> Result<(), Error> {
        let staging = child(
            &self.path.join("delete").join(&item.pass).join(item.tree),
            &item.entry.path,
        );
        storage::cleanup_capture(from, &staging, &item.entry.object, self.index)
            .map_err(|e| io(from, e))?;
        storage::crash::point("archive.delete_moved");
        storage::crash::barrier(&format!("archive.delete_moved#{}", self.index));
        let actual = storage::cleanup_inspect(&staging).map_err(|e| io(&staging, e))?;
        if actual.object == item.entry.object
            && actual.kind == "file"
            && same(
                &actual,
                item.entry.size,
                item.entry.exec,
                item.entry.sha256.as_deref(),
            )
        {
            storage::cleanup_unlink(&staging, &item.entry, self.index)
                .map_err(|e| io(&staging, e))?;
            self.report.deleted += 1;
        } else {
            let replaced = actual.object != item.entry.object;
            let reason = if replaced { "new" } else { "divergent" };
            let pass = format!("redirect/{}", self.index);
            let mut actual = actual;
            if actual.kind == "dir" {
                actual.kind = "subtree";
            }
            let redirected = Item {
                pass: "redirect".into(),
                tree: item.tree,
                entry: CleanupEntry {
                    path: item.entry.path.clone(),
                    ..actual
                },
                decision: "quarantine",
                reason: Some(reason),
                cause: None,
            };
            let target = child(
                &self
                    .quarantine
                    .join("files")
                    .join("redirect")
                    .join(self.index.to_string())
                    .join(item.tree),
                &item.entry.path,
            );
            let mut doc = toml_edit::DocumentMut::new();
            doc["schema"] = toml_edit::value(1);
            doc["item"] =
                toml_edit::value(String::from_utf8(encode(&item.value())).expect("JSON UTF-8"));
            doc["object"] = toml_edit::value(redirected.entry.object.as_str());
            doc["size"] = toml_edit::value(redirected.entry.size.to_string());
            if let Some(digest) = &redirected.entry.sha256 {
                doc["sha256"] = toml_edit::value(digest.as_str());
            }
            doc["reason"] = toml_edit::value(reason);
            // Preserve a native path even in a workspace with non-UTF-8 parents.
            doc["destination"] = toml_edit::value(
                String::from_utf8(wire::encode_native(target.as_os_str())).expect("JSON UTF-8"),
            );
            doc["created_at"] = toml_edit::value(self.time.as_str());
            record(
                &self.plan.workspace,
                &self
                    .path
                    .join("redirect")
                    .join(format!("{}.toml", self.index)),
                doc.to_string().as_bytes(),
            )?;
            storage::crash::point("archive.redirect_recorded");
            self.quarantine(&redirected, &staging, &pass)?;
            storage::crash::point("archive.redirected");
            if replaced {
                self.report.pending(item.label(), "replaced");
            }
        }
        let mut parent = staging.parent();
        while let Some(directory) = parent {
            if !directory.starts_with(self.path.join("delete")) {
                break;
            }
            if !storage::cleanup_prune(directory).map_err(|e| io(directory, e))? {
                break;
            }
            parent = directory.parent();
        }
        storage::crash::point("archive.delete_pruned");
        Ok(())
    }

    fn moves(&mut self, items: &[Item]) {
        for item in items.iter().filter(|i| i.entry.kind != "dir") {
            self.index += 1;
            let from = source(self.path, item);
            // Only the planned generation can be moved. A replacement remains
            // for a later sweep; an absent quarantine item is unsettled.
            let actual = storage::cleanup_inspect(&from);
            match actual {
                Ok(actual) if actual.object == item.entry.object => {}
                Ok(_) => {
                    self.report.pending(item.label(), "replaced");
                    continue;
                }
                Err(e) => {
                    self.report.pending(
                        item.label(),
                        if e.kind() == std::io::ErrorKind::NotFound {
                            "vanished"
                        } else {
                            "pending"
                        },
                    );
                    continue;
                }
            }
            storage::crash::barrier(&format!("archive.before_item_move#{}", self.index));
            let result = match item.decision {
                "quarantine" => self.quarantine(item, &from, &item.pass),
                "delete" => self.delete(item, &from),
                "trash" => {
                    let target = child(&self.bundle.join(item.tree), &item.entry.path);
                    storage::cleanup_move(&from, &target, &item.entry.object)
                        .map_err(|e| io(&target, e))
                        .map(|()| self.trash_items.push(item.clone()))
                }
                _ => unreachable!("cleanup decision"),
            };
            if let Err(e) = result {
                eprintln!("cpf: cleanup item {}: {e}", item.label());
                self.pending_objects.insert((
                    item.tree.into(),
                    item.entry.path.clone(),
                    item.entry.object.clone(),
                ));
                let label = item.label();
                if !self.report.unsettled.iter().any(|(path, _)| *path == label) {
                    self.report.pending(label, "pending");
                }
            }
            storage::crash::point("archive.item_moved");
            storage::crash::barrier(&format!("archive.item_moved#{}", self.index));
        }
    }
}

fn prune(path: &Path) -> Result<bool, Error> {
    let entries = match storage::cleanup_inventory(path, FIRST_LIMIT) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(io(path, e)),
    };
    if entries.iter().any(|e| e.kind != "dir") {
        return Ok(false);
    }
    for entry in entries.iter().rev() {
        let path = child(path, &entry.path);
        if !storage::cleanup_prune(&path).map_err(|e| io(&path, e))? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn apply(
    plan: &publish::SnapshotPlan,
    path: &Path,
    txn: &str,
    lease: Arc<JobLease>,
) -> Report {
    let mut cleanup = Cleanup {
        plan,
        path,
        txn,
        time: String::new(),
        quarantine: plan.workspace.join(".cpforge").join("quarantine").join(txn),
        report: Report::default(),
        saved: Vec::new(),
        index: 0,
        pending_objects: BTreeSet::new(),
        bundle: PathBuf::new(),
        trash_items: Vec::new(),
    };
    let mut lease = Some(lease);
    if let Err(e) = cleanup.run(&mut lease) {
        eprintln!("cpf: cleanup incomplete: {e}");
        if cleanup.report.unsettled.is_empty() {
            cleanup.report.pending(String::new(), "pending");
        }
    }
    cleanup.report
}

impl Cleanup<'_> {
    fn run(&mut self, lease: &mut Option<Arc<JobLease>>) -> Result<(), Error> {
        self.time = crate::organisation::now()?;
        let journal = match retire::read(&self.path.join("journal.toml")) {
            Record::Valid(journal) if journal.phase == "retired" => journal,
            _ => return Err(Error::Workspace("cleanup journal unavailable".into())),
        };
        {
            let lock = storage::WorkspaceLock::new(&self.plan.workspace)?;
            let guard = lock.acquire("archive cleanup facts")?;
            let report = storage::remove_tree(&guard, self.path.join("facts"))?;
            if !report.errors.is_empty() || !report.skipped.is_empty() {
                return Err(Error::Workspace("facts removal incomplete".into()));
            }
        }
        let snapshot = child(&self.plan.root, &self.plan.layout).join(journal.snapshot());
        let manifest = (|| {
            use std::io::Read;
            let parent = storage::StorageDirectory::open(&snapshot).ok()?;
            let file = parent
                .open_file(std::ffi::OsStr::new("manifest.json"))
                .ok()?;
            let mut bytes = Vec::new();
            file.take(manifest::BYTE_LIMIT as u64 + 1)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.len() > manifest::BYTE_LIMIT {
                return None;
            }
            if hash(&bytes) != journal.manifest_hash() {
                return None;
            }
            manifest::decode(bytes.as_slice(), journal.snapshot()).ok()
        })();
        let Some(manifest) = manifest else {
            self.report.pending(String::new(), "snapshot_unavailable");
            return Ok(());
        };
        self.bundle =
            self.path
                .join("trash")
                .join(format!("{}.{}", journal.dir, journal.snapshot()));
        let mut items = inventory(self.path, 1, self.plan, &manifest)?;
        if items.iter().any(|i| i.decision == "trash") {
            if let Err(cause) = storage::trash::available(&self.bundle) {
                for item in items.iter_mut().filter(|i| i.decision == "trash") {
                    item.decision = "quarantine";
                    item.reason = Some("trash_unavailable");
                    item.cause = Some(cause);
                }
                eprintln!("cpf: trash_unavailable{{{cause}}}; using quarantine");
            }
        }
        pass_record(
            &self.plan.workspace,
            &self.path.join("cleanup.json"),
            &self.time,
            &items,
        )?;
        storage::crash::point("archive.cleanup_planned");
        storage::crash::barrier("archive.cleanup_planned");
        self.moves(&items);
        self.settle_trash(&manifest)?;
        // Pending items belong to their original pass. Do not relabel them as
        // new generations or finish a transaction until they can be settled.
        for pass in 2..=3 {
            let mut items = inventory(self.path, pass, self.plan, &manifest)?;
            items.retain(|item| {
                !self.pending_objects.contains(&(
                    item.tree.into(),
                    item.entry.path.clone(),
                    item.entry.object.clone(),
                ))
            });
            let record_path = self.path.join(format!("sweep-{pass}.json"));
            pass_record(&self.plan.workspace, &record_path, &self.time, &items)?;
            storage::crash::indexed_point("archive.sweep_planned", pass);
            storage::crash::barrier(&format!("archive.sweep_planned#{pass}"));
            self.moves(&items);
            let mut empty = true;
            for tree in ["retired", "fetch", "submit"] {
                empty &= prune(&self.path.join(tree))?;
            }
            if empty {
                break;
            }
            if pass == 3 && self.report.unsettled.is_empty() {
                self.report.pending(String::new(), "pending");
            }
        }
        storage::crash::point("archive.swept");
        if !self.report.unsettled.is_empty() {
            return Ok(());
        }
        for name in ["delete", "trash"] {
            if !prune(&self.path.join(name))? {
                let root = self.path.join(name);
                for entry in storage::cleanup_inventory(&root, FIRST_LIMIT)
                    .map_err(|e| io(&root, e))?
                    .into_iter()
                    .filter(|entry| entry.kind != "dir")
                {
                    self.report
                        .pending(format!("{name}/{}", entry.path), "unexpected_in_staging");
                }
                return Ok(());
            }
        }
        self.finish(lease)
    }

    fn finish(&mut self, lease: &mut Option<Arc<JobLease>>) -> Result<(), Error> {
        let lock = storage::WorkspaceLock::new(&self.plan.workspace)?;
        let guard = lock.acquire("archive cleanup finish")?;
        if self.report.quarantine.is_some() {
            let journal = match retire::read(&self.path.join("journal.toml")) {
                Record::Valid(journal) => journal,
                _ => return Err(Error::Workspace("cleanup journal unavailable".into())),
            };
            let snapshot = child(&self.plan.root, &self.plan.layout).join(journal.snapshot());
            let mut saved = Vec::new();
            for (value, path, object) in &self.saved {
                let actual = storage::cleanup_inspect(path).map_err(|e| io(path, e))?;
                if actual.object != *object {
                    return Err(Error::Workspace("quarantine destination replaced".into()));
                }
                let Value::Object(mut fields) = value.clone() else {
                    unreachable!("quarantine item")
                };
                for (key, value) in &mut fields {
                    match *key {
                        "size" => *value = u(actual.size),
                        "sha256" => *value = opt(actual.sha256.as_deref(), s),
                        "files" => {
                            *value = u(storage::cleanup_count(path).map_err(|e| io(path, e))?)
                        }
                        "bytes" => {
                            let measured = storage::measure_owned_tree(&self.plan.workspace, path)?;
                            if !measured.errors.is_empty() || !measured.skipped.is_empty() {
                                return Err(Error::Workspace(
                                    "quarantine subtree measurement incomplete".into(),
                                ));
                            }
                            *value = u(measured.bytes);
                        }
                        _ => {}
                    }
                }
                saved.push(Value::Object(fields));
            }
            let bytes = quarantine_record(
                self.txn,
                &self.time,
                obj([
                    ("kind", s("archive")),
                    ("identity", s(&journal.identity)),
                    ("dir", s(&journal.dir)),
                    ("snapshot", s(journal.snapshot())),
                    ("snapshot_path", native(&snapshot)),
                ]),
                saved,
            )?;
            publish(&guard, &self.quarantine.join("record.json"), &bytes)?;
            storage::crash::point("archive.record_published");
        }
        let records = [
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
        ];
        let redirect = self.path.join("redirect");
        guard.check_path(&redirect)?;
        let redirects = list(&redirect)?;
        for entry in &redirects {
            if entry.extension().is_none_or(|e| e != "toml")
                || !fs::symlink_metadata(entry)
                    .map_err(|e| io(entry, e))?
                    .is_file()
            {
                return Err(Error::Workspace("unexpected redirect entry".into()));
            }
        }
        for entry in list(self.path)? {
            if entry.file_name().is_some_and(|n| n == "redirect")
                || records
                    .iter()
                    .any(|name| entry.file_name().is_some_and(|n| n == *name))
            {
                continue;
            }
            return Err(Error::Workspace(format!(
                "unexpected transaction entry: {}",
                entry.display()
            )));
        }
        publish(&guard, &self.path.join("finishing"), b"schema = 1\n")?;
        storage::crash::point("archive.finishing");
        drop(lease.take());
        for entry in redirects {
            fs::remove_file(&entry).map_err(|e| io(&entry, e))?;
        }
        if redirect.exists() {
            fs::remove_dir(&redirect).map_err(|e| io(&redirect, e))?;
        }
        for name in records {
            let path = self.path.join(name);
            match fs::remove_file(&path) {
                Ok(()) => storage::crash::point("archive.teardown"),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(io(&path, e)),
            }
        }
        fs::remove_dir(self.path).map_err(|e| io(self.path, e))?;
        storage::sync_retirement(self.path.parent().expect("transaction parent"))
            .map_err(|e| io(self.path, e))?;
        self.report.complete = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarantine_record_bounds_cover_passes_redirects_and_vanished_items() {
        // AR-5.11's live record inputs. Close/replay additions are recovery cells.
        let prefix = [
            "a".repeat(250),
            "b".repeat(250),
            "c".repeat(250),
            "d".repeat(250),
        ]
        .join("/");
        let path = |index: usize| format!("{prefix}/{index:020}");
        let item = |pass: &str, path: String, reason: &str, outcome: &str| {
            assert_eq!(path.len(), 1024);
            obj([
                ("pass", s(pass)),
                // Omitted submit versions can supply this many delete items
                // without exceeding the snapshot's 10,000-entry payload bound.
                ("tree", s("submit")),
                ("path", s(path)),
                ("kind", s("file")),
                ("size", u(268_435_456)),
                ("sha256", s("a".repeat(64))),
                ("reason", s(reason)),
                ("outcome", s(outcome)),
            ])
        };
        let mut items = Vec::new();
        for index in 0..19_994 {
            items.push(item("1", path(index), "replaced", "unsettled"));
            items.push(item("redirect", path(index), "new", "quarantined"));
        }
        for pass in ["2", "3"] {
            for index in 0..4_096 {
                items.push(item(
                    pass,
                    path(index),
                    if index % 2 == 0 { "vanished" } else { "new" },
                    if index % 2 == 0 {
                        "unsettled"
                    } else {
                        "quarantined"
                    },
                ));
            }
        }
        let count = items.len();
        let sid = "p-20261123T101500000Z-0123456789abcdef";
        let snapshot = std::env::current_dir().unwrap().join("snapshots").join(sid);
        let bytes = quarantine_record(
            "20261123101500123-0123456789abcdef",
            "2026-11-23T10:15:00.000Z",
            obj([
                ("kind", s("archive")),
                ("identity", s("local:p")),
                ("dir", s("p")),
                ("snapshot", s(sid)),
                ("snapshot_path", native(&snapshot)),
            ]),
            items,
        )
        .unwrap();
        assert!(bytes.len() <= 1_048_576 + RECORD_ITEMS * 1_600);
        let record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let items = record["items"].as_array().unwrap();
        assert_eq!(items.len(), count);
        assert_eq!(count, 48_180);
        let mut unique = BTreeSet::new();
        for item in items {
            assert!(serde_json::to_vec(item).unwrap().len() <= 1_600);
            assert!(unique.insert((
                item["pass"].as_str().unwrap(),
                item["path"].as_str().unwrap()
            )));
        }
    }
}
