//! A contest run binds retirement to the completed snapshot and recorded objects.
use super::*;
use std::sync::Arc;
use storage::job::{self, JobLease};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table};

pub(in crate::archive) fn validate_members(doc: &DocumentMut) -> Result<(), &'static str> {
    let tables = match doc.get("member") {
        Some(item) => Some(item.as_array_of_tables().ok_or("invalid run members")?),
        None => None,
    };
    let mut seen = BTreeSet::new();
    if tables.is_some_and(|tables| tables.len() > 256) {
        return Err("contest member limit");
    }
    for member in tables.into_iter().flatten() {
        if member.iter().any(|(key, _)| {
            !matches!(
                key,
                "dir" | "identity" | "object" | "snapshot" | "manifest_sha256"
            )
        }) {
            return Err("unknown run member key");
        }
        let text = |key| {
            member
                .get(key)
                .and_then(Item::as_str)
                .ok_or("missing run member field")
        };
        let dir = text("dir")?;
        let identity = text("identity")?;
        let parsed = crate::names::ProblemIdentity::parse(identity)
            .map_err(|_| "invalid member identity")?;
        if identity.len() > 256
            || parsed.name().as_str() != dir
            || !seen.insert(crate::names::collision_key(dir))
            || !retire::object(text("object")?)
            || !text("snapshot")?.starts_with("p-")
            || !manifest::snapshot_id(text("snapshot")?)
            || !storage::fetch::hash(text("manifest_sha256")?)
        {
            return Err("invalid run member binding");
        }
    }
    Ok(())
}

fn snapshot(root: &Path, path: &Path, sid: &str, digest: &str) -> Result<Json, Error> {
    let raw = bytes(root, &path.join("manifest.json"), manifest::BYTE_LIMIT)?;
    if hash(&raw) != digest {
        return Err(Error::Workspace(
            "snapshot_unavailable: manifest hash".into(),
        ));
    }
    manifest::decode(raw.as_slice(), sid).map_err(|e| Error::Workspace(e.into()))
}

fn object_at(guard: &WorkspaceGuard<'_>, path: &Path) -> Result<Option<String>, Error> {
    let path = storage::checked_path(guard.root(), path, true)?;
    match storage::cleanup_inspect(&path) {
        Ok(entry) => Ok(Some(entry.object)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(&path, e)),
    }
}

// On a resumed run only the retained snapshot is authority for destructive
// cleanup. Unrecorded content is new and goes to quarantine. Live runs retain
// their full original inventories, including discarded and omitted files.
fn recovery_plan(
    guard: &WorkspaceGuard<'_>,
    root: &Path,
    manifest: Json,
    cleanup: &str,
) -> Result<publish::SnapshotPlan, Error> {
    let contest = manifest["kind"] == "contest";
    let dir = field(&manifest, "dir")?;
    let tree = if contest { "contest" } else { "problem" };
    let identity = crate::names::ProblemIdentity::parse(field(&manifest, "identity")?)
        .map_err(|e| Error::Workspace(e.to_string()))?;
    let source = if contest {
        crate::workspace::layout::contest(guard.root(), &identity)?
    } else {
        crate::workspace::layout::problem(guard.root(), &identity)?
    };
    let mut objects = vec![Some(field(&manifest, "source_object")?.to_owned())];
    for side in ["fetch", "submit", "facts"] {
        objects.push(if contest {
            None
        } else {
            let path = guard.root().join(".cpforge").join(side).join(dir);
            storage::source_object(guard.root(), &path).map_err(|e| io(&path, e))?
        });
    }
    let mut entries = Vec::new();
    for entry in manifest["entries"].as_array().expect("validated entries") {
        let entry_tree = match field(entry, "tree")? {
            "contest" => "contest",
            "problem" => "problem",
            "fetch" => "fetch",
            "submit" => "submit",
            _ => return Err(Error::Workspace("invalid tree".into())),
        };
        let base = if entry_tree == tree {
            source.clone()
        } else {
            guard.root().join(".cpforge").join(entry_tree).join(dir)
        };
        let path = publish::child(&base, field(entry, "path")?);
        let actual = storage::checked_path(guard.root(), &path, true)
            .ok()
            .and_then(|path| storage::cleanup_inspect(&path).ok());
        let source_metadata = entry_tree == "problem" && entry["path"] == "problem.toml";
        let digest = if source_metadata {
            "source_sha256"
        } else {
            "sha256"
        };
        let size = entry["size"].as_str().expect("size").parse().expect("size");
        entries.push(Entry {
            tree: entry_tree,
            data: storage::InventoryEntry {
                path: field(entry, "path")?.into(),
                object: actual.as_ref().map_or_else(
                    || objects[0].clone().expect("source object"),
                    |e| e.object.clone(),
                ),
                directory: entry["kind"] == "dir",
                size: if source_metadata {
                    actual.as_ref().map_or(size, |e| e.size)
                } else {
                    size
                },
                sha256: entry[digest].as_str().map(str::to_owned),
                exec: entry["exec"].as_bool().expect("exec"),
            },
            class: None,
            decision: "keep",
        });
    }
    Ok(publish::SnapshotPlan {
        workspace: guard.root().to_owned(),
        source_objects: objects,
        cleanup: cleanup.into(),
        root: root.to_owned(),
        layout: field(&manifest["layout"], "path")?.into(),
        entries,
        readers: BTreeMap::new(),
        config: Vec::new(),
        identity: field(&manifest, "identity")?.into(),
        plan: field(&manifest, "plan")?.into(),
        decision: "retire",
        on_existing: "error".into(),
        documents: payload::Prepared {
            summary: Null,
            manifest,
            summary_len: 0,
            manifest_len: 0,
        },
    })
}

pub(in crate::archive) fn start(
    path: &Path,
    manifest: &Json,
    mut plans: BTreeMap<String, publish::SnapshotPlan>,
    outcomes: Vec<Value>,
    reused_contest: bool,
) -> Result<(Value, ExitCode), Error> {
    let dir = field(manifest, "dir")?;
    let contest = plans
        .remove(&format!("contest:{dir}"))
        .expect("contest plan");
    let lock = storage::WorkspaceLock::new(&contest.workspace)?;
    let guard = lock.acquire("contest run")?;
    let parent = guard.create_dir_all(guard.root().join(".cpforge").join("archive"))?;
    for existing in list(&parent)? {
        guard.check_path(&existing)?;
        let journal = match retire::read(&guard.check_path(existing.join("journal.toml"))?) {
            Record::Valid(journal) => journal,
            Record::Missing => {
                retire::recover_initialization(&guard, &existing)?;
                continue;
            }
            other => return Err(Error::Workspace(format!("archive_incomplete: {other:?}"))),
        };
        if journal.kind == "contest_run" && journal.dir == dir {
            let owner = acquire(&guard, &existing)?;
            drop(guard);
            return continue_run(&existing, &journal, owner, BTreeMap::new(), Vec::new());
        }
    }
    let (txn, run) = loop {
        let txn = job::JobId::generate(std::time::SystemTime::now()).map_err(|e| io(&parent, e))?;
        let run = parent.join(txn.as_str());
        match fs::create_dir(&run) {
            Ok(()) => break (txn, run),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io(&run, e)),
        }
    };
    storage::crash::point("archive.contest_run_created");
    let owner = JobLease::create_and_lock(&run).map_err(|e| io(&run, e))?;
    storage::crash::point("archive.contest_run_leased");
    let mut doc = DocumentMut::new();
    doc["schema"] = toml_edit::value(1);
    for (key, text) in [
        ("kind", "contest_run"),
        ("phase", "running"),
        ("txn", txn.as_str()),
        ("identity", field(manifest, "identity")?),
        ("dir", dir),
        ("source_object", field(manifest, "source_object")?),
        ("snapshot", field(manifest, "snapshot")?),
        ("cleanup", contest.cleanup.as_str()),
    ] {
        doc[key] = toml_edit::value(text);
    }
    let raw = bytes(
        &contest.root,
        &path.join("manifest.json"),
        manifest::BYTE_LIMIT,
    )?;
    let encoded = manifest::encode(manifest).map_err(|e| Error::Workspace(e.into()))?;
    if raw != encoded {
        return Err(Error::Workspace(
            "snapshot_unavailable: contest manifest changed".into(),
        ));
    }
    doc["manifest_sha256"] = toml_edit::value(hash(&raw));
    if let Some(path) = path.to_str() {
        doc["snapshot_path"] = toml_edit::value(path);
    } else {
        let mut native = toml_edit::InlineTable::new();
        native.insert(
            "bytes_b64",
            toml_edit::Value::from(wire::base64(&wire::native_bytes(path.as_os_str()))),
        );
        doc["snapshot_path"] = toml_edit::value(native);
    }
    doc["clear_selection"] = toml_edit::value(false);
    let mut members = ArrayOfTables::new();
    for member in manifest["members"].as_array().expect("members") {
        let marked = marker(&contest.root, path, member)?
            .ok_or_else(|| Error::Workspace("member marker missing".into()))?;
        let mut table = Table::new();
        for key in ["dir", "identity", "snapshot", "manifest_sha256"] {
            table[key] = toml_edit::value(field(member, key)?);
        }
        table["object"] = toml_edit::value(field(&marked, "source_object")?);
        members.push(table);
    }
    if !members.is_empty() {
        doc["member"] = Item::ArrayOfTables(members);
    }
    let journal = retire::validate(&doc).map_err(|e| Error::Internal(e.into()))?;
    let published = storage::publish_file_noclobber(
        &guard,
        run.join("journal.toml"),
        doc.to_string().as_bytes(),
    )?;
    storage::sync_retirement(&parent).map_err(|e| io(&parent, e))?;
    if !matches!(published.durability, storage::Durability::Ok) {
        return Err(Error::Workspace("contest run durability uncertain".into()));
    }
    storage::crash::point("archive.contest_run");
    drop(guard);
    if !reused_contest {
        plans.insert(format!("contest:{dir}"), contest);
    }
    continue_run(&run, &journal, owner, plans, outcomes)
}

pub(in crate::archive) fn continue_run(
    path: &Path,
    journal: &retire::Journal,
    owner: Arc<JobLease>,
    mut plans: BTreeMap<String, publish::SnapshotPlan>,
    previous: Vec<Value>,
) -> Result<(Value, ExitCode), Error> {
    let workspace = path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .expect("transaction path");
    let snapshot_path = journal.snapshot_path()?;
    let root = snapshot_path
        .ancestors()
        .skip(1)
        .find(|p| p.join(".cpforge-archive").is_dir())
        .ok_or_else(|| Error::Workspace("snapshot_unavailable: archive root".into()))?;
    if !storage::validate_archive_marker(root, false)? {
        return Err(Error::Workspace(
            "snapshot_unavailable: archive root marker".into(),
        ));
    }
    let manifest = snapshot(
        root,
        &snapshot_path,
        journal.snapshot(),
        journal.manifest_hash(),
    )?;
    if manifest["kind"] != "contest"
        || manifest["dir"] != journal.dir
        || manifest["identity"] != journal.identity
        || manifest["source_object"] != journal.source
    {
        return Err(Error::Workspace("contest run snapshot binding".into()));
    }
    let members: Vec<_> = journal
        .document
        .get("member")
        .and_then(Item::as_array_of_tables)
        .into_iter()
        .flatten()
        .collect();
    let references = manifest["members"].as_array().expect("members");
    if members.len() != references.len()
        || members.iter().zip(references).any(|(m, r)| {
            ["identity", "dir", "snapshot", "manifest_sha256"]
                .iter()
                .any(|key| m[*key].as_str() != r[*key].as_str())
        })
    {
        return Err(Error::Workspace("contest run member binding".into()));
    }
    // Validate every frozen member manifest before allowing the first rename.
    // Keep only one decoded manifest in memory, even for a 256-member run.
    for (member, reference) in members.iter().zip(references) {
        let member_path = publish::child(root, field(reference, "path")?);
        let manifest = snapshot(
            root,
            &member_path,
            field(reference, "snapshot")?,
            field(reference, "manifest_sha256")?,
        )?;
        if manifest["source_object"].as_str() != member["object"].as_str()
            || manifest["identity"] != reference["identity"]
            || manifest["dir"] != reference["dir"]
        {
            return Err(Error::Workspace("contest run member object binding".into()));
        }
    }
    let lock = storage::WorkspaceLock::new(workspace)?;
    let mut outcomes = Vec::new();
    let mut ready = true;
    let mut complete = true;
    for (index, (member, reference)) in members.iter().zip(references).enumerate() {
        storage::crash::barrier(&format!("archive.before_member_retire#{}", index + 1));
        let dir = member["dir"].as_str().expect("dir");
        let guard = lock.acquire("contest member retirement binding")?;
        let identity = crate::names::ProblemIdentity::parse(
            member["identity"]
                .as_str()
                .ok_or_else(|| Error::Workspace("contest member without identity".into()))?,
        )
        .map_err(|e| Error::Workspace(e.to_string()))?;
        let source = crate::workspace::layout::problem(guard.root(), &identity)?;
        let actual = object_at(&guard, &source)?;
        let reason = match actual.as_deref() {
            None => Some("member_absent"),
            Some(actual) if Some(actual) != member["object"].as_str() => Some("member_replaced"),
            _ => None,
        };
        let mut result = retire::Outcome::default();
        let retirement = if let Some(reason) = reason {
            result.reason = Some(reason);
            if reason == "member_replaced" {
                ready = false;
                complete = false;
            }
            eprintln!("cpf: {dir}: {reason}");
            "snapshot_only"
        } else {
            let member_path = publish::child(root, field(reference, "path")?);
            let manifest = snapshot(
                root,
                &member_path,
                field(reference, "snapshot")?,
                field(reference, "manifest_sha256")?,
            )?;
            // Only fresh publications supply live inventories. Reused member
            // snapshots always take the manifest-based recovery path.
            let plan = if let Some(mut plan) = plans.remove(dir) {
                plan.layout = field(&manifest["layout"], "path")?.into();
                plan.documents.manifest = manifest;
                plan
            } else {
                recovery_plan(&guard, root, manifest, journal.cleanup())?
            };
            drop(guard);
            result = retire::apply(
                &plan,
                member["snapshot"].as_str().expect("snapshot"),
                Some((&journal.dir, index + 1)),
                member["manifest_sha256"].as_str(),
            )
            .unwrap_or_else(|error| {
                eprintln!("cpf: retire_failed: {error}");
                retire::Outcome {
                    reason: Some("retire_failed"),
                    ..retire::Outcome::default()
                }
            });
            if result
                .reason
                .is_some_and(|r| r != "member_of_active_contest")
            {
                ready = false;
            }
            let cleaned = result.cleanup_report.as_ref().is_some_and(|r| r.complete);
            // A shared member stays `snapshot_only{member_of_active_contest}`:
            // the archive is partial (exit 9) by contract (AR-9.02).
            complete &= result.reason.is_none() && cleaned;
            if result.txn.is_some() {
                "retired"
            } else {
                "snapshot_only"
            }
        };
        outcomes.push(obj([
            ("problem", s(member["identity"].as_str().expect("identity"))),
            (
                "snapshot",
                obj([
                    ("id", value(&references[index]["snapshot"])),
                    ("kind", s("problem")),
                    ("root", native_path(root)),
                    ("path", value(&references[index]["path"])),
                    ("complete", b(true)),
                ]),
            ),
            (
                "reused",
                previous.get(index).map_or(b(true), |v| {
                    let Value::Object(fields) = v else {
                        return b(true);
                    };
                    fields
                        .iter()
                        .find(|(key, _)| *key == "reused")
                        .map_or(b(true), |(_, v)| v.clone())
                }),
            ),
            ("retirement", s(retirement)),
            ("reason", opt(result.reason, s)),
            ("txn", opt(result.txn.as_deref(), s)),
            ("selection_cleared", b(result.selection_cleared)),
            ("cleanup", result.cleanup()),
        ]));
    }
    let mut retired = false;
    if ready {
        storage::crash::barrier("archive.before_contest_retire");
        let guard = lock.acquire("contest retirement binding")?;
        let identity = crate::names::ProblemIdentity::parse(&journal.identity)
            .map_err(|e| Error::Workspace(e.to_string()))?;
        let source = crate::workspace::layout::contest(guard.root(), &identity)?;
        let actual = object_at(&guard, &source)?;
        if actual.is_none() {
            retired = true;
        } else if actual.as_deref() == Some(journal.source.as_str()) {
            // A reused intent owns the contest payload too, independently of
            // the current inventory used to plan the remaining members.
            let plan = if let Some(mut plan) = plans.remove(&format!("contest:{}", journal.dir)) {
                plan.layout = field(&manifest["layout"], "path")?.into();
                plan.documents.manifest = manifest.clone();
                plan
            } else {
                recovery_plan(&guard, root, manifest.clone(), journal.cleanup())?
            };
            drop(guard);
            let result = retire::apply(
                &plan,
                journal.snapshot(),
                None,
                Some(journal.manifest_hash()),
            )?;
            retired = result.txn.is_some();
            complete &= result.reason.is_none()
                && result.cleanup_report.as_ref().is_some_and(|r| r.complete);
            if let Some(reason) = result.reason {
                eprintln!("cpf: contest {}: {reason}", journal.dir);
            }
        } else {
            eprintln!("cpf: contest_replaced: {}", journal.dir);
            complete = false;
        }
    }
    complete &= retired;
    if retired {
        let guard = lock.acquire("contest run finished")?;
        // No user content is held here. Check for unexpected entries before
        // dropping the lease, then remove the journal last.
        cleanup::close::versions(path)?;
        cleanup::replay::check_teardown(&guard, path)?;
        drop(owner);
        fs::remove_file(path.join("lease")).map_err(|e| io(path, e))?;
        storage::crash::point("archive.contest_run_lease_removed");
        fs::remove_file(path.join("journal.toml")).map_err(|e| io(path, e))?;
        storage::crash::point("archive.contest_run_journal_removed");
        fs::remove_dir(path).map_err(|e| io(path, e))?;
        storage::sync_retirement(path.parent().expect("run parent")).map_err(|e| io(path, e))?;
    }
    Ok((
        snapshot_outcome(
            &manifest,
            root,
            outcomes,
            retired,
            field(&manifest, "plan")?,
        )?,
        if complete {
            ExitCode::Success
        } else {
            ExitCode::Partial
        },
    ))
}

/// Runs hold only cpf records. An absent lease can be the interruption between
/// removing the lease and removing the journal last; re-establish ownership
/// under the workspace lock before releasing that lock for any resumed work.
pub(in crate::archive) fn acquire(
    guard: &WorkspaceGuard<'_>,
    path: &Path,
) -> Result<Arc<JobLease>, Error> {
    match job::probe(path) {
        job::ProbeOutcome::Acquired(probe) => Ok(probe.into_archive_owner()),
        job::ProbeOutcome::Absent => {
            cleanup::replay::check_teardown(guard, path)?;
            JobLease::create_and_lock(path).map_err(|e| io(path, e))
        }
        job::ProbeOutcome::Held => Err(Error::Workspace("contest run lease_held".into())),
        job::ProbeOutcome::Failed(e) => Err(io(path, e)),
    }
}

/// Find an open run before resolving any active member or applying on_existing.
pub(in crate::archive) fn resume_target(name: &str) -> Result<Option<(Value, ExitCode)>, Error> {
    Identifier::new(name).map_err(|e| Error::Workspace(format!("invalid contest: {e}")))?;
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let workspace = crate::workspace::find_root(&cwd)?;
    let lock = storage::WorkspaceLock::new(&workspace)?;
    let guard = lock.acquire("contest run lookup")?;
    crate::workspace_commands::recovery_warnings(&guard);
    let parent = guard.check_path(workspace.join(".cpforge").join("archive"))?;
    let mut selected = None;
    for path in list(&parent)? {
        guard.check_path(&path)?;
        let journal = match retire::read(&guard.check_path(path.join("journal.toml"))?) {
            Record::Valid(journal) => journal,
            Record::Missing => {
                retire::recover_initialization(&guard, &path)?;
                continue;
            }
            other => {
                return Err(Error::Workspace(format!(
                    "archive_incomplete: {}: {other:?}",
                    path.display()
                )));
            }
        };
        if journal.kind != "contest_run" || journal.dir != name {
            continue;
        }
        if selected.is_some() {
            return Err(Error::Workspace(
                "multiple contest runs; use --resume <txn>".into(),
            ));
        }
        let owner = acquire(&guard, &path)?;
        selected = Some((path, journal, owner));
    }
    drop(guard);
    selected
        .map(|(path, journal, owner)| {
            match continue_run(&path, &journal, owner, BTreeMap::new(), Vec::new()) {
                Ok(result) => Ok(result),
                Err(error) => {
                    eprintln!(
                        "cpf: contest run {}: retirement_incomplete: {error}",
                        journal.txn
                    );
                    let outcome = obj([
                        ("problem", s(&journal.identity)),
                        ("snapshot", Null),
                        ("reused", b(true)),
                        ("retirement", s("snapshot_only")),
                        ("reason", s("retirement_incomplete")),
                        ("txn", s(&journal.txn)),
                        ("selection_cleared", b(false)),
                        ("cleanup", Null),
                    ]);
                    Ok((recover::document(vec![outcome])?, ExitCode::Partial))
                }
            }
        })
        .transpose()
}
