//! Journaled retirement. Recovery never renames an active problem directory.
use super::*;
use storage::{WorkspaceGuard, job};
use toml_edit::{DocumentMut, Item};

const PLAN_LIMIT: usize = 1_048_576 + 20_000 * 1_600;

#[derive(Debug, Default)]
pub(super) struct Outcome {
    pub txn: Option<String>,
    pub reason: Option<&'static str>,
    pub selection_cleared: bool,
    pub cleanup_report: Option<Box<cleanup::Report>>,
}
impl Outcome {
    pub fn cleanup(&self) -> Value {
        if self.txn.is_none() {
            return Null;
        }
        self.cleanup_report.as_ref().map_or_else(
            || cleanup::Report::default().value(),
            |report| report.value(),
        )
    }
}

#[derive(Debug)]
pub(crate) struct Journal {
    pub(super) document: DocumentMut,
    pub kind: String,
    pub txn: String,
    pub phase: String,
    pub identity: String,
    pub dir: String,
    pub(super) source: String,
    sides: Vec<(String, String)>,
}

impl Journal {
    pub(super) fn source_tree(&self) -> &str {
        if self.kind == "problem" {
            "problems"
        } else {
            "contests"
        }
    }
    pub(super) fn cleanup(&self) -> &str {
        self.document["cleanup"]
            .as_str()
            .expect("validated cleanup")
    }
    pub(super) fn snapshot(&self) -> &str {
        self.document["snapshot"]
            .as_str()
            .expect("validated snapshot")
    }
    pub(super) fn snapshot_path(&self) -> Result<PathBuf, Error> {
        let item = &self.document["snapshot_path"];
        if let Some(path) = item.as_str() {
            return Ok(PathBuf::from(path));
        }
        let table = item.as_inline_table().expect("validated native path");
        let (key, value) = table.iter().next().expect("native member");
        let key = if key == "utf8" { "utf8" } else { "bytes_b64" };
        let bytes = encode(&obj([(key, s(value.as_str().expect("native string")))]));
        wire::decode_native(&bytes)
            .map(PathBuf::from)
            .map_err(|e| Error::Workspace(e.to_string()))
    }
    pub(super) fn manifest_hash(&self) -> &str {
        self.document["manifest_sha256"]
            .as_str()
            .expect("validated hash")
    }
}

fn text<'a>(doc: &'a DocumentMut, key: &str) -> Result<&'a str, &'static str> {
    doc.get(key)
        .and_then(Item::as_str)
        .ok_or("missing journal string")
}
pub(super) fn object(value: &str) -> bool {
    let parts: Vec<_> = value.split(':').collect();
    parts.len() == 3
        && matches!(parts[0], "unix" | "windows")
        && parts[1..]
            .iter()
            .all(|s| s.parse::<u64>().is_ok_and(|n| n.to_string() == *s))
}
pub(super) fn validate(doc: &DocumentMut) -> Result<Journal, &'static str> {
    if doc.iter().any(|(key, _)| {
        !matches!(
            key,
            "schema"
                | "kind"
                | "txn"
                | "phase"
                | "identity"
                | "dir"
                | "snapshot"
                | "snapshot_path"
                | "manifest_sha256"
                | "cleanup"
                | "source_object"
                | "side"
                | "clear_selection"
                | "member"
        )
    }) {
        return Err("unknown journal key");
    }
    let kind = text(doc, "kind")?;
    if !matches!(kind, "problem" | "contest" | "contest_run") {
        return Err("unsupported journal kind");
    }
    let txn = text(doc, "txn")?;
    job::JobId::parse(txn).map_err(|_| "invalid txn")?;
    let phase = text(doc, "phase")?;
    let valid_phase = if kind == "contest_run" {
        phase == "running"
    } else {
        matches!(phase, "retiring" | "retired")
    };
    if !valid_phase {
        return Err("invalid phase");
    }
    let identity = text(doc, "identity")?;
    let parsed = crate::names::ProblemIdentity::parse(identity).map_err(|_| "invalid identity")?;
    let dir = text(doc, "dir")?;
    if identity.len() > 256
        || crate::names::Identifier::new(dir).is_err()
        || (kind == "problem" && parsed.name().as_str() != dir)
    {
        return Err("identity not bound to dir");
    }
    if !manifest::snapshot_id(text(doc, "snapshot")?)
        || !text(doc, "snapshot")?.starts_with(if kind == "problem" { "p-" } else { "c-" })
    {
        return Err("invalid snapshot");
    }
    if !storage::fetch::hash(text(doc, "manifest_sha256")?) {
        return Err("invalid manifest hash");
    }
    if !matches!(text(doc, "cleanup")?, "trash" | "quarantine" | "delete") {
        return Err("invalid cleanup");
    }
    let path = doc.get("snapshot_path").ok_or("missing snapshot path")?;
    if let Some(path) = path.as_str() {
        if !Path::new(path).is_absolute() {
            return Err("snapshot path is not absolute");
        }
    } else {
        let path = path.as_inline_table().ok_or("invalid native path")?;
        if path.len() != 1 {
            return Err("invalid native path");
        }
        let (key, value) = path.iter().next().ok_or("invalid native path")?;
        let value = value.as_str().ok_or("invalid native path")?;
        let native = match key {
            "utf8" => obj([("utf8", s(value))]),
            "bytes_b64" => obj([("bytes_b64", s(value))]),
            _ => return Err("invalid native path"),
        };
        let native = wire::decode_native(&encode(&native)).map_err(|_| "invalid native path")?;
        if !Path::new(&native).is_absolute() {
            return Err("snapshot path is not absolute");
        }
    }
    let source = text(doc, "source_object")?;
    if !object(source) {
        return Err("invalid source object");
    }
    doc.get("clear_selection")
        .and_then(Item::as_bool)
        .ok_or("missing clear_selection")?;
    let mut sides: Vec<(String, String)> = Vec::new();
    if let Some(side) = doc.get("side") {
        for side in side.as_array_of_tables().ok_or("invalid sides")? {
            if side
                .iter()
                .any(|(key, _)| !matches!(key, "tree" | "object"))
            {
                return Err("unknown side key");
            }
            let tree = side
                .get("tree")
                .and_then(Item::as_str)
                .ok_or("missing side tree")?;
            let id = side
                .get("object")
                .and_then(Item::as_str)
                .ok_or("missing side object")?;
            if !matches!(tree, "fetch" | "submit" | "facts")
                || !object(id)
                || sides.iter().any(|(t, _)| t == tree)
            {
                return Err("invalid side");
            }
            sides.push((tree.to_owned(), id.to_owned()));
        }
    }
    sides.sort_by_key(|(tree, _)| match tree.as_str() {
        "fetch" => 0,
        "submit" => 1,
        _ => 2,
    });
    if kind != "problem" && (!sides.is_empty() || doc["clear_selection"].as_bool() != Some(false)) {
        return Err("contest has sides or selection");
    }
    if kind == "contest_run" {
        super::contest::retirement::validate_members(doc)?;
    } else if doc.contains_key("member") {
        return Err("unexpected members");
    }
    Ok(Journal {
        kind: kind.into(),
        document: doc.clone(),
        txn: txn.into(),
        phase: phase.into(),
        identity: identity.into(),
        dir: dir.into(),
        source: source.into(),
        sides,
    })
}

pub(crate) fn read(path: &Path) -> Record<Journal, &'static str> {
    storage::read_tool_record(path, 1, |document| {
        let journal = validate(document)?;
        let expected = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str());
        if expected != Some(journal.txn.as_str()) {
            return Err("journal txn differs from directory");
        }
        Ok(journal)
    })
}

fn identity_at(guard: &WorkspaceGuard<'_>, path: &Path) -> Result<Option<String>, Error> {
    storage::source_object(guard.root(), path).map_err(|e| io(path, e))
}

fn remove(guard: &WorkspaceGuard<'_>, path: &Path) -> Result<(), Error> {
    let report = storage::remove_tree(guard, path)?;
    if !report.errors.is_empty() || !report.skipped.is_empty() {
        return Err(Error::Workspace(format!(
            "retirement removal incomplete: {report:?}"
        )));
    }
    Ok(())
}

/// Rule R may reclaim a recordless transaction only while it contains the
/// records written before journal publication (or nothing after teardown).
/// Never infer ownership of a payload from the absence of its journal.
pub(super) fn recover_initialization(guard: &WorkspaceGuard<'_>, path: &Path) -> Result<(), Error> {
    guard.check_path(path)?;
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| job::JobId::parse(name).ok())
        .ok_or_else(|| Error::Workspace("unexpected archive entry".into()))?;
    for entry in list(path)? {
        guard.check_path(&entry)?;
        if !entry
            .file_name()
            .is_some_and(|name| name == "lease" || name == "plan.json")
            || !fs::symlink_metadata(&entry)
                .map_err(|e| io(&entry, e))?
                .is_file()
        {
            return Err(Error::Workspace(
                "archive_incomplete: unexpected initialization entry".into(),
            ));
        }
    }
    match job::probe(path) {
        job::ProbeOutcome::Acquired(probe) => drop(probe),
        job::ProbeOutcome::Absent => {}
        job::ProbeOutcome::Held => {
            return Err(Error::Workspace("archive_incomplete: lease_held".into()));
        }
        job::ProbeOutcome::Failed(e) => return Err(io(path, e)),
    }
    cleanup::close::versions(path)?;
    remove(guard, path)?;
    storage::sync_retirement(path.parent().expect("transaction parent")).map_err(|e| io(path, e))
}

fn journal_source(guard: &WorkspaceGuard<'_>, journal: &Journal) -> Result<PathBuf, Error> {
    let identity = crate::names::ProblemIdentity::parse(&journal.identity)
        .map_err(|e| Error::Workspace(e.to_string()))?;
    let layout = crate::workspace::layout::Layout::read(guard.root())?;
    Ok(if journal.source_tree() == "contests" {
        crate::workspace::layout::contest_dir(guard.root(), layout, &identity)
    } else {
        crate::workspace::layout::problem_dir(guard.root(), layout, &identity)
    })
}

fn jobs_free(guard: &WorkspaceGuard<'_>) -> Result<bool, Error> {
    for path in list(&guard.check_path(guard.root().join(".cpforge").join("runs"))?)? {
        let path = guard.check_path(path)?;
        if matches!(
            job::probe(path),
            job::ProbeOutcome::Held | job::ProbeOutcome::Failed(_)
        ) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn recheck(
    guard: &WorkspaceGuard<'_>,
    plan: &publish::SnapshotPlan,
    contest: Option<&str>,
) -> Result<Option<&'static str>, Error> {
    if !matches!(jobs_free(guard), Ok(true)) {
        return Ok(Some("lease_held"));
    }
    let dir = plan.documents.manifest["dir"]
        .as_str()
        .expect("planned dir");
    if plan.documents.manifest["kind"] == "contest" {
        let identity = crate::names::ProblemIdentity::parse(&plan.identity)
            .map_err(|e| Error::Workspace(e.to_string()))?;
        let source = crate::workspace::layout::contest(guard.root(), &identity)?;
        return Ok(
            (identity_at(guard, &source)? != plan.source_objects[0]).then_some("source_changed")
        );
    }
    let fetch = guard.check_path(
        guard
            .root()
            .join(".cpforge")
            .join("fetch")
            .join(dir)
            .join("journal.toml"),
    )?;
    match fs::symlink_metadata(fetch) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Ok(Some("fetch_incomplete")),
    }
    let source = crate::workspace::layout::problem(
        guard.root(),
        &crate::names::ProblemIdentity::parse(&plan.identity)
            .map_err(|e| Error::Workspace(e.to_string()))?,
    )?;
    if identity_at(guard, &source)? != plan.source_objects[0] {
        return Ok(Some("source_changed"));
    }
    if !matches!(storage::read_user_record(source.join("problem.toml"), 1, selection::problem_identity), Record::Valid(id) if id == plan.identity)
    {
        return Ok(Some("source_changed"));
    }
    for (index, tree) in [(1, "fetch"), (2, "submit"), (3, "facts")] {
        let path = guard.root().join(".cpforge").join(tree).join(dir);
        if identity_at(guard, &path)? != plan.source_objects[index] {
            return Ok(Some("source_changed"));
        }
    }
    let (contests, invalid) = crate::organisation_read::contests(guard.root())?;
    if invalid.iter().any(|invalid| {
        invalid
            .path
            .components()
            .nth(1)
            .and_then(|c| c.as_os_str().to_str())
            != contest
    }) || contests
        .iter()
        .any(|c| Some(c.name.as_str()) != contest && c.members().contains(&plan.identity.as_str()))
    {
        return Ok(Some("member_of_active_contest"));
    }
    Ok(None)
}

pub(super) fn apply(
    plan: &publish::SnapshotPlan,
    sid: &str,
    contest: Option<(&str, usize)>,
    expected_manifest: Option<&str>,
) -> Result<Outcome, Error> {
    let lock = storage::WorkspaceLock::new(&plan.workspace)?;
    let guard = lock.acquire("archive retirement")?;
    crate::workspace_commands::recovery_warnings(&guard);
    let reason = recheck(&guard, plan, contest.map(|(name, _)| name)).unwrap_or_else(|error| {
        eprintln!("cpf: retirement recheck: {error}");
        Some("retire_failed")
    });
    if let Some(reason) = reason {
        return Ok(Outcome {
            reason: Some(reason),
            ..Outcome::default()
        });
    }
    let parent = guard.create_dir_all(guard.root().join(".cpforge").join("archive"))?;
    let (txn, path) = loop {
        let txn = job::JobId::generate(std::time::SystemTime::now()).map_err(|e| io(&parent, e))?;
        let path = parent.join(txn.as_str());
        match fs::create_dir(&path) {
            Ok(()) => break (txn, path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io(&path, e)),
        }
    };
    let lease = job::JobLease::create_and_lock(&path).map_err(|e| io(&path, e))?;
    storage::crash::point("archive.txn_created");
    let prepared = (|| {
        let entries = plan
            .entries
            .iter()
            .map(|entry| {
                let mut value = entry.binding();
                if let Value::Object(fields) = &mut value {
                    fields.insert(6, ("object", s(&entry.data.object)));
                }
                value
            })
            .collect();
        let inventory = document(
            "archive_plan_inventory",
            transport::platform(),
            vec![("entries", Value::Array(entries))],
        )
        .map_err(|e| Error::Internal(e.to_string()))?;
        let bytes = encode(&inventory);
        if bytes.len() > PLAN_LIMIT {
            return Err(Error::Internal("archive inventory exceeds bound".into()));
        }
        storage::publish_file_noclobber(&guard, path.join("plan.json"), &bytes)?;
        storage::crash::point("archive.plan_published");
        let mut doc = DocumentMut::new();
        doc["schema"] = toml_edit::value(1);
        for (key, value) in [
            (
                "kind",
                plan.documents.manifest["kind"].as_str().expect("kind"),
            ),
            ("txn", txn.as_str()),
            ("phase", "retiring"),
            ("identity", plan.identity.as_str()),
            (
                "dir",
                plan.documents.manifest["dir"]
                    .as_str()
                    .expect("planned dir"),
            ),
            ("snapshot", sid),
            ("cleanup", plan.cleanup.as_str()),
            (
                "source_object",
                plan.source_objects[0].as_deref().expect("problem object"),
            ),
        ] {
            doc[key] = toml_edit::value(value);
        }
        let snapshot = plan
            .layout
            .split('/')
            .fold(plan.root.clone(), |p, c| p.join(c))
            .join(sid);
        let manifest_path = snapshot.join("manifest.json");
        storage::checked_path(&plan.root, &manifest_path, false)?;
        let manifest = cleanup::replay::bytes(&manifest_path, manifest::BYTE_LIMIT)?
            .ok_or_else(|| Error::Workspace("snapshot_unavailable: manifest missing".into()))?;
        let digest = hash(&manifest);
        if expected_manifest.is_some_and(|expected| expected != digest) {
            return Err(Error::Workspace(
                "snapshot_unavailable: manifest changed".into(),
            ));
        }
        doc["manifest_sha256"] = toml_edit::value(digest);
        if let Some(path) = snapshot.to_str() {
            doc["snapshot_path"] = toml_edit::value(path);
        } else {
            let mut native = toml_edit::InlineTable::new();
            native.insert(
                "bytes_b64",
                toml_edit::Value::from(wire::base64(&wire::native_bytes(snapshot.as_os_str()))),
            );
            doc["snapshot_path"] = toml_edit::value(native);
        }
        let is_problem = plan.documents.manifest["kind"] == "problem";
        let selected = if is_problem {
            let state = guard.check_path(guard.root().join(".cpforge").join("state.toml"))?;
            matches!(selection::read_state(state), Record::Valid(state) if state.current_problem.as_ref().is_some_and(|id| id.to_string() == plan.identity))
        } else {
            false
        };
        doc["clear_selection"] = toml_edit::value(selected);
        let mut sides = toml_edit::ArrayOfTables::new();
        for tree in ["fetch", "submit", "facts"]
            .into_iter()
            .filter(|_| is_problem)
        {
            let source = guard
                .root()
                .join(".cpforge")
                .join(tree)
                .join(doc["dir"].as_str().expect("dir"));
            if let Some(id) = identity_at(&guard, &source)? {
                let mut side = toml_edit::Table::new();
                side["tree"] = toml_edit::value(tree);
                side["object"] = toml_edit::value(id);
                sides.push(side);
            }
        }
        if !sides.is_empty() {
            doc["side"] = Item::ArrayOfTables(sides);
        }
        let journal = validate(&doc).map_err(|e| Error::Internal(e.into()))?;
        storage::publish_file_noclobber(
            &guard,
            path.join("journal.toml"),
            doc.to_string().as_bytes(),
        )?;
        storage::sync_retirement(&parent).map_err(|e| io(&parent, e))?;
        storage::crash::fsync_trace("journal_sync", &path.join("journal.toml"));
        storage::crash::point("archive.journal_published");
        Ok(journal)
    })();
    let journal = match prepared {
        Ok(journal) => journal,
        Err(error) => {
            drop(lease);
            if let Err(e) = remove(&guard, &path) {
                eprintln!("cpf: RecoveryIncomplete: {e}");
            }
            eprintln!("cpf: retire_failed: {error}");
            return Ok(Outcome {
                reason: Some("retire_failed"),
                ..Outcome::default()
            });
        }
    };
    let source = journal_source(&guard, &journal)?;
    if let Err(error) = fault("rename").and_then(|()| {
        storage::retire_directory(&guard, &source, &path.join("retired")).map_err(Error::from)
    }) {
        drop(lease);
        if let Err(e) = remove(&guard, &path) {
            eprintln!("cpf: RecoveryIncomplete: {e}");
        }
        eprintln!("cpf: retire_failed: {error}");
        return Ok(Outcome {
            reason: Some("retire_failed"),
            ..Outcome::default()
        });
    }
    let mut result = Outcome {
        txn: Some(txn.to_string()),
        ..Outcome::default()
    };
    let finish = (|| {
        if identity_at(&guard, &path.join("retired"))?.as_deref() != Some(journal.source.as_str()) {
            return Err(Error::Workspace("retired object mismatch".into()));
        }
        for directory in [source.parent().expect("source parent"), path.as_path()] {
            storage::sync_retirement(directory).map_err(|e| io(directory, e))?;
        }
        storage::crash::point("archive.retired");
        if let Some((_, index)) = contest {
            storage::crash::indexed_point("archive.member_retired", index);
        }
        if journal.kind == "contest" {
            storage::crash::point("archive.contest_retired");
        }
        forward(&guard, &path, journal, &mut result.selection_cleared)?;
        Ok::<_, Error>(())
    })();
    if let Err(error) = finish {
        eprintln!("cpf: retirement_incomplete: {error}");
        result.reason = Some("retirement_incomplete");
    }
    drop(guard);
    // Step 7 releases the workspace lock, retaining the same lease throughout
    // cleanup and every short record-publication lock acquisition.
    if result.reason.is_none() {
        result.cleanup_report = Some(Box::new(cleanup::apply(plan, &path, txn.as_str(), lease)));
    } else {
        drop(lease);
    }
    Ok(result)
}

fn fault(point: &str) -> Result<(), Error> {
    #[cfg(feature = "storage-test-hooks")]
    if std::env::var("CPF_STORAGE_RETIRE_FAULT").is_ok_and(|selected| selected == point) {
        return Err(Error::Workspace(format!(
            "injected retirement {point} failure"
        )));
    }
    #[cfg(not(feature = "storage-test-hooks"))]
    let _ = point;
    Ok(())
}

fn forward(
    guard: &WorkspaceGuard<'_>,
    path: &Path,
    mut journal: Journal,
    cleared: &mut bool,
) -> Result<(), Error> {
    for (index, (tree, expected)) in journal.sides.iter().enumerate() {
        let source = guard.root().join(".cpforge").join(tree).join(&journal.dir);
        let target = path.join(tree);
        if let Some(actual) = identity_at(guard, &target)? {
            if actual != *expected {
                return Err(Error::Workspace(format!("side object mismatch: {tree}")));
            }
            if identity_at(guard, &source)?.is_some() {
                eprintln!("cpf: side source kept: {}", source.display());
            }
            continue;
        }
        match identity_at(guard, &source)? {
            Some(actual) if actual == *expected => {
                fault("side")?;
                storage::retire_directory(guard, &source, &target)?;
                if identity_at(guard, &target)?.as_deref() != Some(expected.as_str()) {
                    return Err(Error::Workspace("side object mismatch".into()));
                }
                storage::crash::indexed_point("archive.side_retired", index + 1);
            }
            Some(_) => eprintln!("cpf: side source replaced; kept: {}", source.display()),
            None if tree == "facts" => {} // Already deleted by step 6.
            None => return Err(Error::Workspace(format!("side source missing: {tree}"))),
        }
    }
    if journal.kind == "problem" {
        crate::submit::link::retire(&path.join("retired"))
            .map_err(|error| io(&path.join("retired"), error))?;
        crate::active_link::remove_matching(
            guard,
            &crate::names::ProblemIdentity::parse(&journal.identity)
                .map_err(|e| Error::Workspace(e.to_string()))?,
        )
        .map_err(Error::Workspace)?;
        let state = guard.check_path(guard.root().join(".cpforge").join("state.toml"))?;
        match selection::read_state(&state) {
            Record::Valid(value) => {
                if value
                    .current_problem
                    .is_some_and(|id| id.to_string() == journal.identity)
                {
                    fault("selection")?;
                    storage::atomic_replace(guard, &state, b"schema = 1\n", || Ok(()))?;
                    *cleared = true;
                }
            }
            _ => eprintln!("cpf: selection_unknown: {}", state.display()),
        }
    }
    storage::crash::point("archive.selection_cleared");
    if journal.kind == "problem" {
        if let Err(error) = remove(guard, &path.join("facts")) {
            eprintln!("cpf: facts cleanup pending: {error}");
        }
    }
    storage::crash::point("archive.facts_removed");
    fault("journal")?;
    journal.document["phase"] = toml_edit::value("retired");
    storage::atomic_replace(
        guard,
        path.join("journal.toml"),
        journal.document.to_string().as_bytes(),
        || Ok(()),
    )?;
    storage::crash::point("archive.phase_retired");
    storage::crash::barrier("archive.phase_retired");
    Ok(())
}

fn recover_purges(guard: &WorkspaceGuard<'_>, warning: &mut storage::RecoveryIncomplete) {
    let parent = guard.root().join(".cpforge").join("quarantine");
    let result = (|| {
        guard.check_path(&parent)?;
        for path in list(&parent)? {
            let Some(id) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_prefix(".purge-"))
            else {
                continue;
            };
            if job::JobId::parse(id).is_err() {
                continue;
            }
            let result = (|| {
                guard.check_path(&path)?;
                let record = path.join("record.json");
                // The rename authorizes disposal even of a malformed, missing
                // or unreadable record. Only a newer schema protects a leftover.
                if let Ok(Some(bytes)) = cleanup::replay::bytes(&record, 1_048_576 + 56_390 * 1_600)
                {
                    if wire::read::read_json(&bytes)
                        .is_ok_and(|v| v["schema"].as_u64().is_some_and(|n| n > 1))
                    {
                        return Err(Error::Workspace("quarantine record too_new; kept".into()));
                    }
                }
                let report = storage::remove_tree(guard, &path)?;
                for (path, error) in report.errors {
                    warning.push(path, error);
                }
                for skipped in report.skipped {
                    warning.push(
                        skipped.path,
                        std::io::Error::other("purge recovery skipped mount boundary"),
                    );
                }
                Ok::<_, Error>(())
            })();
            if let Err(error) = result {
                warning.push(path, std::io::Error::other(error));
            }
        }
        Ok::<_, Error>(())
    })();
    if let Err(error) = result {
        warning.push(parent, std::io::Error::other(error));
    }
}

pub(crate) fn recover(guard: &WorkspaceGuard<'_>, warning: &mut storage::RecoveryIncomplete) {
    recover_purges(guard, warning);
    let parent = guard.root().join(".cpforge").join("archive");
    let result = (|| {
        guard.check_path(&parent)?;
        for path in list(&parent)? {
            let result = (|| {
                guard.check_path(&path)?;
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(|| Error::Workspace("unexpected archive entry".into()))?;
                job::JobId::parse(name)
                    .map_err(|_| Error::Workspace("unexpected archive entry".into()))?;
                // A live transaction is left entirely to its owner.
                match job::probe(&path) {
                    job::ProbeOutcome::Held => return Ok(()),
                    job::ProbeOutcome::Failed(e) => return Err(io(&path, e)),
                    job::ProbeOutcome::Acquired(probe) => drop(probe),
                    job::ProbeOutcome::Absent => {}
                }
                storage::recovery::scan_temps(guard, &path, warning);
                if path
                    .join("finishing")
                    .try_exists()
                    .map_err(|e| io(&path, e))?
                {
                    return cleanup::teardown(guard, &path);
                }
                if path
                    .join("closing")
                    .try_exists()
                    .map_err(|e| io(&path, e))?
                {
                    return Ok(());
                }
                if super::restore::recover(guard, &path)? {
                    return Ok(());
                }
                let journal = match read(&path.join("journal.toml")) {
                    Record::Missing => {
                        return recover_initialization(guard, &path);
                    }
                    Record::Valid(journal) if journal.txn == name => journal,
                    other => return Err(Error::Workspace(format!("archive journal: {other:?}"))),
                };
                if journal.phase == "retired" || journal.kind == "contest_run" {
                    return Ok(());
                }
                let retired = identity_at(guard, &path.join("retired"))?;
                if retired.as_deref() == Some(journal.source.as_str()) {
                    forward(guard, &path, journal, &mut false)?;
                } else if retired.is_none()
                    && [
                        crate::workspace::layout::Layout::Flat,
                        crate::workspace::layout::Layout::Site,
                    ]
                    .into_iter()
                    .any(|layout| {
                        let identity = crate::names::ProblemIdentity::parse(&journal.identity)
                            .expect("validated journal identity");
                        let source = if journal.source_tree() == "contests" {
                            crate::workspace::layout::contest_dir(guard.root(), layout, &identity)
                        } else {
                            crate::workspace::layout::problem_dir(guard.root(), layout, &identity)
                        };
                        identity_at(guard, &source)
                            .is_ok_and(|object| object.as_deref() == Some(journal.source.as_str()))
                    })
                {
                    cleanup::close::versions(&path)?;
                    remove(guard, &path)?;
                } else {
                    return Err(Error::Workspace("incomplete{source_missing}".into()));
                }
                Ok(())
            })();
            if let Err(error) = result {
                warning.push(path, std::io::Error::other(error));
            }
        }
        Ok::<_, Error>(())
    })();
    if let Err(error) = result {
        warning.push(parent, std::io::Error::other(error));
    }
}
