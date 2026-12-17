//! The object identities in staged journals decide roll back versus roll forward.
use super::*;

fn remove(guard: &WorkspaceGuard<'_>, path: &Path) -> Result<(), Error> {
    let report = storage::remove_tree(guard, path)?;
    if !report.errors.is_empty() || !report.skipped.is_empty() {
        return Err(Error::Workspace(format!(
            "restore removal incomplete: {report:?}"
        )));
    }
    Ok(())
}

fn object(guard: &WorkspaceGuard<'_>, path: &Path) -> Result<Option<String>, Error> {
    storage::source_object(guard.root(), path).map_err(|e| io(path, e))
}

fn journal_path(doc: &mut DocumentMut, path: &Path) {
    if let Some(text) = path.to_str() {
        doc["snapshot_path"] = toml_edit::value(text);
    } else {
        let mut native = toml_edit::InlineTable::new();
        native.insert(
            "bytes_b64",
            toml_edit::Value::from(wire::base64(&wire::native_bytes(path.as_os_str()))),
        );
        doc["snapshot_path"] = toml_edit::value(native);
    }
}

pub(super) fn publish(
    guard: &WorkspaceGuard<'_>,
    source: &Source,
    dir: &str,
    identity: &str,
    rewritten: &[u8],
    problem_done: bool,
    history: bool,
) -> Result<ExitCode, Error> {
    let parsed = ProblemIdentity::parse(identity).map_err(|e| Error::Workspace(e.to_string()))?;
    let tree = if source.tree() == "contest" {
        "contests"
    } else {
        "problems"
    };
    crate::workspace::layout::validate_local(guard.root(), &parsed).map_err(Error::Workspace)?;
    crate::workspace::layout::check_creation_key(guard.root(), tree, &parsed)?;
    let layout = crate::workspace::layout::Layout::read(guard.root())?;
    let target = if source.tree() == "contest" {
        crate::workspace::layout::contest_dir(guard.root(), layout, &parsed)
    } else {
        crate::workspace::layout::problem_dir(guard.root(), layout, &parsed)
    };
    crate::workspace::layout::check_group(guard.root(), &target)?;
    // Publication retires synced ancestors from the guard's tracking list, so
    // remember absent structural parents independently for pre-commit rollback.
    let mut structural_parents = vec![
        guard.root().join(".cpforge").join("archive"),
        guard.root().join(".cpforge").join("staging"),
        guard.root().join(if source.tree() == "contest" {
            "contests"
        } else {
            "problems"
        }),
    ];
    let mapped_parent = target.parent().expect("mapped parent").to_path_buf();
    if !structural_parents.contains(&mapped_parent) {
        structural_parents.push(mapped_parent);
    }
    let missing_parents: Vec<_> = structural_parents
        .into_iter()
        .filter(|p| {
            fs::symlink_metadata(p).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        })
        .collect();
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
    let stage = guard
        .root()
        .join(".cpforge")
        .join("staging")
        .join(txn.as_str());
    let fetch = guard.root().join(".cpforge").join("fetch").join(dir);
    let mut committed = false;
    let mut lease = None;
    let operation = (|| {
        lease = Some(job::JobLease::create_and_lock(&path).map_err(|e| io(&path, e))?);
        let mut doc = DocumentMut::new();
        doc["schema"] = toml_edit::value(1);
        for (key, value) in [
            ("kind", "restore"),
            ("txn", txn.as_str()),
            ("phase", "staging"),
            ("identity", identity),
            ("dir", dir),
            ("snapshot", source.sid.as_str()),
            ("manifest_sha256", source.manifest_hash.as_str()),
        ] {
            doc[key] = toml_edit::value(value);
        }
        doc["history"] = toml_edit::value(history);
        if source.tree() == "contest" {
            doc["tree"] = toml_edit::value("contest");
        }
        journal_path(&mut doc, &source.path);
        storage::publish_file_noclobber(
            guard,
            path.join("journal.toml"),
            doc.to_string().as_bytes(),
        )?;
        storage::sync_retirement(&parent).map_err(|e| io(&parent, e))?;
        storage::crash::point("restore.journal");
        if !problem_done {
            copy_tree(guard, source, source.tree(), &stage)?;
            if source.tree() == "contest" {
                let bytes = source::bytes(
                    guard.root(),
                    &stage.join("contest.toml"),
                    storage::RECORD_SIZE_LIMIT,
                )?;
                contest::validate_metadata(source, &bytes)?;
            } else {
                storage::atomic_replace(guard, stage.join("problem.toml"), rewritten, || Ok(()))?;
                validate_payload(guard, &stage, identity)?;
            }
            storage::sync_submission_tree(guard, &stage)?;
        }
        if history {
            copy_tree(guard, source, "fetch", &path.join("fetch"))?;
            storage::sync_submission_tree(guard, &path.join("fetch"))?;
            doc["history_object"] =
                toml_edit::value(object(guard, &path.join("fetch"))?.expect("staged history"));
        }
        doc["phase"] = toml_edit::value("staged");
        doc["problem_object"] = toml_edit::value(
            object(guard, if problem_done { &target } else { &stage })?.expect("staged problem"),
        );
        storage::atomic_replace(
            guard,
            path.join("journal.toml"),
            doc.to_string().as_bytes(),
            || Ok(()),
        )?;
        storage::crash::point("restore.staged");
        committed = problem_done;
        if !problem_done {
            guard.create_dir_all(target.parent().expect("problem parent"))?;
            storage::crash::barrier("restore.before_publish");
            crate::workspace::layout::check_creation_key(guard.root(), tree, &parsed)?;
            containment(guard, &target)?;
            let published = storage::publish_dir_noclobber(guard, &stage, &target)?;
            committed = true;
            if matches!(published.durability, storage::Durability::Uncertain(_)) {
                eprintln!("cpf: restore durability_uncertain");
            }
            storage::crash::point("restore.published");
        }
        if history {
            guard.create_dir_all(fetch.parent().expect("fetch parent"))?;
            storage::crash::barrier("restore.before_fetch_publish");
            containment(guard, &fetch)?;
            #[cfg(feature = "storage-test-hooks")]
            if std::env::var("CPF_STORAGE_RESTORE_FAULT").is_ok_and(|s| s == "history") {
                return Err(Error::Workspace(
                    "injected history publication failure".into(),
                ));
            }
            storage::publish_restore_history(guard, &path, &fetch)?;
            storage::crash::point("restore.fetch_published");
        }
        // Journal removal precedes transaction removal: initialization recovery
        // can safely finish a kill between these operations.
        fs::remove_file(path.join("journal.toml")).map_err(|e| io(&path, e))?;
        Ok::<_, Error>(())
    })();
    drop(lease);
    match operation {
        Ok(()) => {
            if let Err(e) = remove(guard, &path) {
                eprintln!("cpf: RecoveryIncomplete: {e}");
            }
            storage::crash::point("restore.finished");
            Ok(ExitCode::Success)
        }
        Err(error) if committed => {
            eprintln!("cpf: restore history pending: {error}");
            Ok(ExitCode::Partial)
        }
        Err(error) => {
            for owned in [&stage, &path] {
                if let Err(e) = remove(guard, owned) {
                    eprintln!("cpf: RecoveryIncomplete: {e}");
                }
            }
            // Return newly created, empty structural parents to their preflight
            // state. Never recursively remove a parent an outside creator used.
            for parent in missing_parents.into_iter().rev() {
                if guard.check_path(&parent).is_ok() {
                    let _ = fs::remove_dir(parent);
                }
            }
            Err(error)
        }
    }
}

fn text<'a>(doc: &'a DocumentMut, key: &str) -> Result<&'a str, Error> {
    doc.get(key)
        .and_then(Item::as_str)
        .ok_or_else(|| Error::Workspace(format!("restore journal: missing {key}")))
}

fn validate(doc: &DocumentMut, path: &Path) -> Result<(), Error> {
    if doc.iter().any(|(k, _)| {
        !matches!(
            k,
            "schema"
                | "kind"
                | "txn"
                | "phase"
                | "identity"
                | "dir"
                | "snapshot"
                | "snapshot_path"
                | "manifest_sha256"
                | "history"
                | "problem_object"
                | "history_object"
                | "tree"
        )
    }) {
        return Err(Error::Workspace("restore journal: unknown key".into()));
    }
    let txn = text(doc, "txn")?;
    job::JobId::parse(txn).map_err(|_| Error::Workspace("restore journal: invalid txn".into()))?;
    if path.file_name().and_then(|n| n.to_str()) != Some(txn) {
        return Err(Error::Workspace("restore journal: txn mismatch".into()));
    }
    let contest = match doc.get("tree").and_then(Item::as_str) {
        None if doc.get("tree").is_none() => false,
        Some("contest") => true,
        _ => return Err(Error::Workspace("restore journal: invalid tree".into())),
    };
    if contest && !text(doc, "identity")?.starts_with("local:") {
        crate::names::ContestIdentity::parse(text(doc, "identity")?)
            .map_err(|e| Error::Workspace(e.to_string()))?;
    }
    let identity = ProblemIdentity::parse(text(doc, "identity")?)
        .map_err(|e| Error::Workspace(e.to_string()))?;
    if identity.name().as_str() != text(doc, "dir")?
        || !manifest::snapshot_id(text(doc, "snapshot")?)
        || !text(doc, "snapshot")?.starts_with(if contest { "c-" } else { "p-" })
        || !storage::fetch::hash(text(doc, "manifest_sha256")?)
    {
        return Err(Error::Workspace("restore journal: invalid binding".into()));
    }
    let snapshot = doc
        .get("snapshot_path")
        .ok_or_else(|| Error::Workspace("restore journal: missing snapshot_path".into()))?;
    let valid_path = if let Some(s) = snapshot.as_str() {
        Path::new(s).is_absolute()
    } else if let Some(table) = snapshot.as_inline_table() {
        if table.len() != 1 {
            false
        } else {
            table.iter().next().is_some_and(|(k, v)| {
                matches!(k, "utf8" | "bytes_b64")
                    && v.as_str().is_some_and(|v| {
                        let native = if k == "utf8" {
                            obj([("utf8", s(v))])
                        } else {
                            obj([("bytes_b64", s(v))])
                        };
                        wire::decode_native(&encode(&native))
                            .is_ok_and(|p| Path::new(&p).is_absolute())
                    })
            })
        }
    } else {
        false
    };
    if !valid_path {
        return Err(Error::Workspace(
            "restore journal: invalid snapshot_path".into(),
        ));
    }
    let history = doc
        .get("history")
        .and_then(Item::as_bool)
        .ok_or_else(|| Error::Workspace("restore journal: missing history".into()))?;
    if contest && history {
        return Err(Error::Workspace("restore journal: contest history".into()));
    }
    match text(doc, "phase")? {
        "staging" if doc.get("problem_object").is_none() && doc.get("history_object").is_none() => {
        }
        "staged" if retire::object(text(doc, "problem_object")?) => {
            if history {
                if !retire::object(text(doc, "history_object")?) {
                    return Err(Error::Workspace(
                        "restore journal: invalid history object".into(),
                    ));
                }
            } else if doc.get("history_object").is_some() {
                return Err(Error::Workspace(
                    "restore journal: unexpected history object".into(),
                ));
            }
        }
        _ => {
            return Err(Error::Workspace(
                "restore journal: invalid phase or object".into(),
            ));
        }
    }
    Ok(())
}

/// Called by rule R after staging cleanup and lease probing. Returns false for
/// other transaction kinds, whose existing recovery implementation owns them.
pub(crate) fn recover(guard: &WorkspaceGuard<'_>, path: &Path) -> Result<bool, Error> {
    let journal = guard.check_path(path.join("journal.toml"))?;
    let doc = storage::read_tool_record(&journal, 1, |d| Ok::<_, String>(d.clone()));
    let Record::Valid(doc) = doc else {
        return Ok(false);
    };
    if doc.get("kind").and_then(Item::as_str) != Some("restore") {
        return Ok(false);
    }
    validate(&doc, path)?;
    if text(&doc, "phase")? == "staged" {
        let parsed = ProblemIdentity::parse(text(&doc, "identity")?)
            .map_err(|e| Error::Workspace(e.to_string()))?;
        let mut published = false;
        let mut inspection_error = None;
        let mut occupied = None;
        for layout in [
            crate::workspace::layout::Layout::Flat,
            crate::workspace::layout::Layout::Site,
        ] {
            let target = if doc.get("tree").and_then(Item::as_str) == Some("contest") {
                crate::workspace::layout::contest_dir(guard.root(), layout, &parsed)
            } else {
                crate::workspace::layout::problem_dir(guard.root(), layout, &parsed)
            };
            if let Ok(metadata) = fs::symlink_metadata(&target) {
                if metadata.is_dir() && !storage::is_link(&metadata) {
                    match object(guard, &target) {
                        Ok(object) => {
                            published |= object.as_deref() == Some(text(&doc, "problem_object")?)
                        }
                        Err(error) => inspection_error = Some(error),
                    }
                }
                occupied = Some(target);
            }
        }
        if !published && let Some(error) = inspection_error {
            return Err(error);
        }
        if published && doc["history"].as_bool() == Some(true) {
            let fetch = guard
                .root()
                .join(".cpforge")
                .join("fetch")
                .join(text(&doc, "dir")?);
            let expected = text(&doc, "history_object")?;
            // Check presence without opening an untrusted conflicting object.
            guard.check_path(fetch.parent().expect("fetch parent"))?;
            match fs::symlink_metadata(&fetch) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    if object(guard, &path.join("fetch"))?.as_deref() != Some(expected) {
                        return Err(Error::Workspace("restore history object missing".into()));
                    }
                    guard.create_dir_all(fetch.parent().expect("fetch parent"))?;
                    containment(guard, &fetch)?;
                    storage::publish_restore_history(guard, path, &fetch)?;
                }
                Ok(m)
                    if !storage::is_link(&m)
                        && m.is_dir()
                        && object(guard, &fetch)?.as_deref() == Some(expected) => {}
                Ok(_) => eprintln!("cpf: history_conflict: {}", fetch.display()),
                Err(e) => return Err(io(&fetch, e)),
            }
        } else if !published && let Some(target) = occupied {
            eprintln!("cpf: restore problem replaced: {}", target.display());
        }
    }
    fs::remove_file(&journal).map_err(|e| io(&journal, e))?;
    remove(guard, path)?;
    Ok(true)
}
