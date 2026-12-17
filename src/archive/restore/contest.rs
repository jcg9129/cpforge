//! Contest admission is read-only for every member before the first publication.
use super::*;

pub(super) fn resolve(
    mut root: PathBuf,
    path: PathBuf,
    mut relative: String,
    sid: String,
    findings: Vec<String>,
    partial: bool,
) -> Result<Source, Error> {
    // A direct contest path still resolves member paths from its archive root.
    // A standalone bundle may instead put those paths below the snapshot parent.
    for ancestor in path.ancestors().skip(1) {
        if storage::validate_archive_marker(ancestor, false)? {
            root = ancestor.to_owned();
            relative = path
                .strip_prefix(&root)
                .expect("snapshot below root")
                .components()
                .map(|c| {
                    c.as_os_str()
                        .to_str()
                        .ok_or_else(|| Error::Workspace("unportable snapshot path".into()))
                })
                .collect::<Result<Vec<_>, _>>()?
                .join("/");
            break;
        }
    }
    let manifest_path = path.join("manifest.json");
    let complete = match fs::symlink_metadata(&manifest_path) {
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(io(&manifest_path, e)),
    };
    let (manifest, manifest_hash) = if complete {
        let raw = source::bytes(&root, &manifest_path, manifest::BYTE_LIMIT)?;
        let manifest = manifest::decode_restore_manifest(raw.as_slice(), &sid)
            .map_err(|e| Error::Workspace(format!("manifest_invalid: {e}")))?;
        (manifest, hash(&raw))
    } else {
        if !partial {
            return Err(Error::Workspace(
                "incomplete: contest snapshot requires --partial".into(),
            ));
        }
        let raw = source::bytes(&root, &path.join("intent.json"), manifest::BYTE_LIMIT)?;
        let wanted = wire::read::read_json(&raw)
            .map_err(|e| Error::Workspace(format!("contest_intent_invalid: {e}")))?;
        let intent = super::super::contest::matching_intent(&root, &path, &wanted)?
            .ok_or_else(|| Error::Workspace("contest_intent_invalid".into()))?;
        (intent["manifest"].clone(), hash(&raw))
    };
    let mut source = Source {
        root,
        path,
        relative,
        sid,
        manifest,
        manifest_hash,
        findings,
        complete,
    };
    source.inspect()?;
    Ok(source)
}

fn members(source: &Source) -> Result<(Vec<Source>, Vec<String>), Error> {
    let mut members = Vec::new();
    let mut dangling = Vec::new();
    for planned in source.manifest["members"].as_array().expect("members") {
        let reference = if source.complete {
            planned.clone()
        } else if let Some(marker) =
            super::super::contest::marker(&source.root, &source.path, planned)?
        {
            marker
        } else {
            dangling.push(planned["identity"].as_str().expect("identity").to_owned());
            continue;
        };
        // Full references passed the manifest validator; markers passed the
        // same portable path and snapshot binding checks in the marker reader.
        let relative = reference["path"].as_str().expect("member path");
        let path = child(&source.root, relative);
        let sid = reference["snapshot"].as_str().expect("member snapshot");
        source::directory(&source.root, &path)?;
        let raw = source::bytes(
            &source.root,
            &path.join("manifest.json"),
            manifest::BYTE_LIMIT,
        )?;
        if hash(&raw) != reference["manifest_sha256"].as_str().expect("hash") {
            return Err(corrupt(&path, "member manifest hash"));
        }
        let manifest = manifest::decode_restore_manifest(raw.as_slice(), sid)
            .map_err(|e| Error::Workspace(format!("manifest_invalid: {e}")))?;
        if manifest["identity"] != planned["identity"] || manifest["dir"] != planned["dir"] {
            return Err(corrupt(&path, "member identity or directory"));
        }
        let mut member = Source {
            root: source.root.clone(),
            path,
            relative: relative.to_owned(),
            sid: sid.to_owned(),
            manifest,
            manifest_hash: hash(&raw),
            findings: Vec::new(),
            complete: true,
        };
        member.inspect()?;
        members.push(member);
    }
    Ok((members, dangling))
}

pub(super) fn validate_metadata(source: &Source, bytes: &[u8]) -> Result<(), Error> {
    let invalid = |detail| Error::Workspace(format!("payload_invalid: contest.toml: {detail}"));
    let doc = selection::record_result(storage::classify_user_record(bytes, 1, |doc| {
        crate::add::contest_members(doc)?;
        Ok::<_, String>(doc.clone())
    }))
    .map_err(|e| invalid(e.to_string()))?;
    let dir = source.manifest["dir"].as_str().expect("dir");
    let name = Identifier::new(dir).map_err(|e| invalid(e.to_string()))?;
    if let Some(id) = doc
        .get("contest")
        .and_then(|c| c.get("id"))
        .and_then(Item::as_str)
    {
        let identity =
            crate::names::ContestIdentity::parse(id).map_err(|e| invalid(e.to_string()))?;
        if identity.directory() != &name {
            return Err(invalid("IdentityMismatch: contest key".into()));
        }
    }
    if doc
        .get("contest")
        .is_some_and(|c| c.get("id").and_then(Item::as_str) != source.manifest["identity"].as_str())
    {
        return Err(invalid("identity mismatch".into()));
    }
    let records: Vec<_> = doc
        .get("problem")
        .and_then(Item::as_array_of_tables)
        .into_iter()
        .flatten()
        .collect();
    let planned = source.manifest["members"].as_array().expect("members");
    if records.len() != planned.len()
        || records.iter().zip(planned).any(|(record, member)| {
            record.get("id").and_then(Item::as_str) != member["identity"].as_str()
                || record.get("label").and_then(Item::as_str) != member["label"].as_str()
        })
    {
        return Err(invalid("members differ from snapshot".into()));
    }
    Ok(())
}

fn metadata(source: &Source) -> Result<Vec<u8>, Error> {
    let entry = source
        .entries("contest")
        .find(|e| e["path"] == "contest.toml")
        .expect("contest metadata entry");
    if size(entry) > storage::RECORD_SIZE_LIMIT as u64 {
        return Err(Error::Workspace(
            "payload_invalid: contest.toml: too_large".into(),
        ));
    }
    let mut bytes = Vec::new();
    verified(
        &source.root,
        &source.path.join("contest").join("contest.toml"),
        entry,
        &mut bytes,
    )?;
    validate_metadata(source, &bytes)?;
    Ok(bytes)
}

fn verify_payload(source: &Source) -> Result<(), Error> {
    for entry in source.manifest["entries"].as_array().expect("entries") {
        let path = child(
            &source.path.join(entry["tree"].as_str().expect("tree")),
            entry["path"].as_str().expect("path"),
        );
        if entry["kind"] == "dir" {
            source::directory(&source.root, &path)?;
        } else {
            verified(&source.root, &path, entry, &mut std::io::sink())?;
        }
    }
    if source.tree() == "problem" {
        super::metadata(source, None)?;
        if let Some(entry) = source
            .entries("problem")
            .find(|e| e["path"] == "tests.toml")
        {
            if size(entry) > storage::RECORD_SIZE_LIMIT as u64 {
                return Err(Error::Workspace(
                    "payload_invalid: tests.toml: too_large".into(),
                ));
            }
            let path = source.path.join("problem").join("tests.toml");
            let bytes = source::bytes(&source.root, &path, storage::RECORD_SIZE_LIMIT)?;
            if !matches!(
                tests_store::classify_catalog(&bytes, &path),
                Record::Valid(_)
            ) {
                return Err(Error::Workspace("payload_invalid: tests.toml".into()));
            }
        }
    }
    Ok(())
}

fn already_contest(guard: &WorkspaceGuard<'_>, source: &Source) -> Result<bool, Error> {
    let identity = ProblemIdentity::parse(source.manifest["identity"].as_str().expect("identity"))
        .map_err(|e| Error::Workspace(e.to_string()))?;
    crate::workspace::layout::validate_local(guard.root(), &identity).map_err(Error::Workspace)?;
    crate::workspace::layout::check_creation_key(guard.root(), "contests", &identity)?;
    let target = guard.check_path(crate::workspace::layout::contest(guard.root(), &identity)?)?;
    let component = target
        .file_name()
        .and_then(|n| n.to_str())
        .expect("mapped contest name");
    let parent = target.parent().expect("contest parent");
    let mut exists = false;
    for path in list(parent)? {
        let name = path.file_name().expect("entry name");
        if crate::names::collides_with_native(component, name) {
            if name != std::ffi::OsStr::new(component) {
                return Err(Error::Workspace(format!(
                    "identity_conflict: {}",
                    path.display()
                )));
            }
            exists = true;
        }
    }
    if !exists {
        return Ok(false);
    }
    source::directory(guard.root(), &target)?;
    for entry in source.entries("contest") {
        let path = child(&target, entry["path"].as_str().expect("path"));
        let result = if entry["kind"] == "dir" {
            source::directory(guard.root(), &path)
        } else {
            verified(guard.root(), &path, entry, &mut std::io::sink())
        };
        result
            .map_err(|e| Error::Workspace(format!("identity_conflict: {}: {e}", path.display())))?;
    }
    Ok(true)
}

pub(super) fn apply(source: Source) -> Result<(Value, ExitCode), Error> {
    let (members, dangling) = members(&source)?;
    let metadata = metadata(&source)?;
    verify_payload(&source)?;
    // Validate all member bytes and metadata before publishing even the first
    // member; a correctly hashed but invalid late member must not leave a prefix.
    for member in &members {
        verify_payload(member)?;
    }
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let workspace = crate::workspace::find_root(&cwd)?;
    let lock = storage::WorkspaceLock::new(&workspace)?;
    let guard = lock.acquire("contest restore")?;
    crate::workspace_commands::recovery_warnings(&guard);
    let mut conflicts = Vec::new();
    let mut member_metadata = Vec::new();
    for member in &members {
        let dir = member.manifest["dir"].as_str().expect("dir");
        let identity = member.manifest["identity"].as_str().expect("identity");
        if let Err(e) = preflight_transactions(&guard, dir) {
            conflicts.push(e.to_string());
        }
        let parsed =
            ProblemIdentity::parse(identity).map_err(|e| Error::Workspace(e.to_string()))?;
        let rewritten = super::metadata(member, None)?;
        for result in [
            already_problem(&guard, member, dir, &parsed, &rewritten),
            already_history(&guard, member, dir, identity),
        ] {
            if let Err(e) = result {
                conflicts.push(e.to_string());
            }
        }
        member_metadata.push(rewritten);
    }
    let dir = source.manifest["dir"].as_str().expect("dir");
    if let Err(e) = preflight_transactions(&guard, dir) {
        conflicts.push(e.to_string());
    }
    let mut done = match already_contest(&guard, &source) {
        Ok(done) => done,
        Err(e) => {
            conflicts.push(e.to_string());
            false
        }
    };
    if !conflicts.is_empty() {
        return Err(Error::Workspace(conflicts.join("\n")));
    }
    let mut restored = Vec::new();
    let mut omissions = Vec::new();
    let mut externals = Vec::new();
    let mut findings: BTreeSet<String> = source
        .findings
        .iter()
        .map(|f| f.split(':').next().expect("finding").to_owned())
        .collect();
    let mut exit = ExitCode::Success;
    for (member, rewritten) in members.iter().zip(&member_metadata) {
        let (report, member_exit) = apply_problem(&guard, member, None, rewritten)?;
        if member_exit != ExitCode::Success {
            exit = member_exit;
        }
        let Value::Object(fields) = report else {
            unreachable!("restore report")
        };
        for (key, value) in fields {
            if let Value::Array(values) = value {
                match key {
                    "restored" => restored.extend(values),
                    "omissions" => omissions.extend(values),
                    "externals" => externals.extend(values),
                    "findings" => {
                        for value in values {
                            if let Value::String(value) = value {
                                findings.insert(value);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if member_exit != ExitCode::Success {
            break;
        }
    }
    if !done && exit == ExitCode::Success {
        let contest_exit = transaction::publish(
            &guard,
            &source,
            dir,
            source.manifest["identity"].as_str().expect("identity"),
            &metadata,
            false,
            false,
        )?;
        if contest_exit != ExitCode::Success {
            exit = contest_exit;
        } else {
            done = true;
        }
    }
    if !source.complete {
        findings.insert("incomplete".into());
    }
    if !dangling.is_empty() {
        findings.insert("dangling_references".into());
        for identity in dangling {
            eprintln!("cpf: dangling_reference: {identity}");
        }
    }
    for finding in &source.findings {
        eprintln!("cpf: {finding}");
    }
    let report = crate::archive::documents::restore(
        transport::platform(),
        obj([
            ("id", s(&source.sid)),
            ("kind", s("contest")),
            ("root", native(&source.root)),
            ("path", s(&source.relative)),
            ("complete", b(source.complete)),
        ]),
        Value::Array(restored),
        opt(done.then_some(dir), s),
        Value::Array(omissions),
        Value::Array(externals),
        array(findings, s),
    )
    .map_err(|e| Error::Internal(e.to_string()))?;
    Ok((report, exit))
}
