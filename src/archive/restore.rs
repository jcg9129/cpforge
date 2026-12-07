//! Verified problem restore. Snapshots are data and never execute configuration.
use super::*;
use crate::names::{Identifier, ProblemIdentity, Resolution};
use serde_json::Value as Json;
use std::io::{Read, Write};
use storage::{WorkspaceGuard, job};
use toml_edit::{DocumentMut, Item};
mod contest;
pub(super) mod source;
mod transaction;
use source::{Source, child};
pub(crate) use transaction::recover;

fn corrupt(path: &Path, detail: impl std::fmt::Display) -> Error {
    Error::Workspace(format!("snapshot_corrupt: {}: {detail}", path.display()))
}

fn size(entry: &Json) -> u64 {
    wire::read::read_u64(&entry["size"]).expect("validated size")
}

// Every read, including already-restored comparisons, uses a no-follow regular
// file handle and a one-byte growth probe. No unlisted payload is ever opened.
fn verified(root: &Path, path: &Path, entry: &Json, output: &mut impl Write) -> Result<(), Error> {
    let mut file = source::open(root, path).map_err(|e| corrupt(path, e))?;
    if file.metadata().map_err(|e| io(path, e))?.len() != size(entry) {
        return Err(corrupt(path, "size"));
    }
    let mut remaining = size(entry);
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 65_536];
    while remaining > 0 {
        let count = file
            .read(&mut buffer[..remaining.min(65_536) as usize])
            .map_err(|e| io(path, e))?;
        if count == 0 {
            return Err(corrupt(path, "truncated"));
        }
        digest.update(&buffer[..count]);
        output
            .write_all(&buffer[..count])
            .map_err(|e| io(path, e))?;
        remaining -= count as u64;
    }
    if file.read(&mut buffer[..1]).map_err(|e| io(path, e))? != 0
        || format!("{:x}", digest.finalize()) != entry["sha256"].as_str().expect("hash")
    {
        return Err(corrupt(path, "hash or size"));
    }
    Ok(())
}

fn metadata(source: &Source, into: Option<&str>) -> Result<Vec<u8>, Error> {
    let entry = source
        .entries("problem")
        .find(|e| e["path"] == "problem.toml")
        .expect("metadata entry");
    if size(entry) > storage::RECORD_SIZE_LIMIT as u64 {
        return Err(Error::Workspace(
            "payload_invalid: problem.toml: too_large".into(),
        ));
    }
    let mut bytes = Vec::new();
    verified(
        &source.root,
        &source.path.join("problem").join("problem.toml"),
        entry,
        &mut bytes,
    )?;
    let identity = selection::record_result(storage::classify_user_record(
        &bytes,
        1,
        selection::problem_identity,
    ))
    .map_err(|e| Error::Workspace(format!("payload_invalid: problem.toml: {e}")))?;
    if identity != source.manifest["identity"].as_str().expect("identity") {
        return Err(Error::Workspace(
            "payload_invalid: problem.toml: identity mismatch".into(),
        ));
    }
    if let Some(dir) = into {
        let text = std::str::from_utf8(&bytes).expect("classified UTF-8");
        let mut doc = text
            .parse::<DocumentMut>()
            .map_err(|e| Error::Workspace(e.to_string()))?;
        let origin = doc["problem"].get("origin").cloned();
        if origin.as_ref().is_some_and(|i| i.as_str().is_none()) {
            return Err(Error::Workspace(
                "payload_invalid: problem.toml: origin must be a string".into(),
            ));
        }
        let mut replacement = toml_edit::Value::from(format!("local:{dir}"));
        if let Some(old) = doc["problem"]["id"].as_value() {
            *replacement.decor_mut() = old.decor().clone();
        }
        doc["problem"]["id"] = Item::Value(replacement);
        if origin.is_none() {
            doc["problem"]["origin"] = toml_edit::value(identity);
        }
        bytes = storage::render_edited_toml(text, &doc).into_bytes();
        if bytes.len() > storage::RECORD_SIZE_LIMIT {
            return Err(Error::Workspace(
                "payload_invalid: rewritten problem.toml: too_large".into(),
            ));
        }
    }
    Ok(bytes)
}

fn validate_payload(guard: &WorkspaceGuard<'_>, stage: &Path, identity: &str) -> Result<(), Error> {
    let record = guard.check_path(stage.join("problem.toml"))?;
    let actual = selection::record_result(storage::read_user_record(
        record,
        1,
        selection::problem_identity,
    ))
    .map_err(|e| Error::Workspace(format!("payload_invalid: problem.toml: {e}")))?;
    if actual != identity {
        return Err(Error::Workspace(
            "payload_invalid: problem.toml: identity mismatch".into(),
        ));
    }
    let catalog = guard.check_path(stage.join("tests.toml"))?;
    match tests_store::read_catalog(&catalog) {
        Record::Missing | Record::Valid(_) => Ok(()),
        other => Err(Error::Workspace(format!(
            "payload_invalid: tests.toml: {other:?}"
        ))),
    }
}

fn copy_tree(
    guard: &WorkspaceGuard<'_>,
    source: &Source,
    tree: &'static str,
    target: &Path,
) -> Result<(), Error> {
    source::directory(&source.root, &source.path.join(tree))?;
    guard.create_dir_all(target)?;
    for entry in source.entries(tree) {
        let relative = entry["path"].as_str().expect("path");
        let from = child(&source.path.join(tree), relative);
        let to = child(target, relative);
        // These components have passed the pure validator. Open their parents
        // individually so the shared relative-path limit also works on APFS.
        let parent = storage::StorageDirectory::open(to.parent().expect("payload parent"))
            .map_err(|e| io(&to, e))?;
        let name = to.file_name().expect("payload name");
        if entry["kind"] == "dir" {
            source::directory(&source.root, &from).map_err(|e| corrupt(&from, e))?;
            parent.create_directory(name).map_err(|e| io(&to, e))?;
        } else {
            let mode = if entry["exec"] == true { 0o777 } else { 0o666 };
            let mut file = parent
                .create_file_mode(name, mode)
                .map_err(|e| io(&to, e))?;
            verified(&source.root, &from, entry, &mut file)?;
            file.sync_all().map_err(|e| io(&to, e))?;
        }
    }
    Ok(())
}

fn already_problem(
    guard: &WorkspaceGuard<'_>,
    source: &Source,
    dir: &str,
    identity: &ProblemIdentity,
    rewritten: &[u8],
) -> Result<bool, Error> {
    guard
        .check_path(guard.root().join("problems").join(dir).join("problem.toml"))
        .map_err(|e| Error::Workspace(format!("identity_conflict: {dir}: {e}")))?;
    let (resolution, detail, _) =
        selection::inspect_problem_for(guard.root(), identity.name(), Some(identity))?;
    if matches!(resolution, Resolution::Create) {
        return Ok(false);
    }
    if !matches!(resolution, Resolution::Exists) {
        return Err(Error::Workspace(format!(
            "identity_conflict: {dir}: {resolution:?}{detail}"
        )));
    }
    let target = guard.root().join("problems").join(dir);
    for entry in source.entries("problem") {
        let relative = entry["path"].as_str().expect("path");
        let path = child(&target, relative);
        let valid = if entry["kind"] == "dir" {
            source::directory(guard.root(), &path)
        } else if relative == "problem.toml" {
            source::bytes(guard.root(), &path, storage::RECORD_SIZE_LIMIT).and_then(|b| {
                if b == rewritten {
                    Ok(())
                } else {
                    Err(corrupt(&path, "metadata differs"))
                }
            })
        } else {
            verified(guard.root(), &path, entry, &mut std::io::sink())
        };
        valid
            .map_err(|e| Error::Workspace(format!("identity_conflict: {}: {e}", path.display())))?;
    }
    Ok(true)
}

fn already_history(
    guard: &WorkspaceGuard<'_>,
    source: &Source,
    dir: &str,
    identity: &str,
) -> Result<bool, Error> {
    let target = guard.check_path(guard.root().join(".cpforge").join("fetch").join(dir))?;
    match fs::symlink_metadata(&target) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(io(&target, e)),
        Ok(_) => source::directory(guard.root(), &target)?,
    }
    let check = || -> Result<(), Error> {
        for entry in source.entries("fetch").filter(|e| {
            e["path"]
                .as_str()
                .is_some_and(|p| history_transaction(p).is_some())
        }) {
            verified(
                guard.root(),
                &child(&target, entry["path"].as_str().expect("path")),
                entry,
                &mut std::io::sink(),
            )?;
        }
        for path in list(&target)? {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| corrupt(&path, "unexpected history entry"))?;
            if name == "status.toml" {
                // Any classification is allowed, but never a link or special file.
                drop(source::open(guard.root(), &path)?);
                continue;
            }
            let txn = history_transaction(name)
                .ok_or_else(|| corrupt(&path, "unexpected history entry"))?;
            if source.entries("fetch").any(|e| e["path"] == name) {
                continue;
            }
            let bytes = source::bytes(guard.root(), &path, storage::RECORD_SIZE_LIMIT)?;
            if !matches!(storage::fetch::classify_history(&bytes), Record::Valid(r) if r.identity == identity && r.txn == txn)
            {
                return Err(corrupt(&path, "later history identity"));
            }
        }
        Ok(())
    };
    check().map_err(|e| Error::Workspace(format!("fetch_records_present: {e}")))?;
    Ok(true)
}

fn preflight_transactions(guard: &WorkspaceGuard<'_>, dir: &str) -> Result<(), Error> {
    let parent = guard.check_path(guard.root().join(".cpforge").join("archive"))?;
    for path in list(&parent)? {
        guard.check_path(&path)?;
        match retire::read(&guard.check_path(path.join("journal.toml"))?) {
            Record::Valid(journal) if journal.dir != dir => {}
            other => {
                return Err(Error::Workspace(format!(
                    "archive_incomplete: {}: {other:?}",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}

// A fresh collision listing and component checks are adjacent to publication.
fn containment(guard: &WorkspaceGuard<'_>, target: &Path) -> Result<(), Error> {
    let parent = target.parent().expect("publication parent");
    let relative = parent
        .strip_prefix(guard.root())
        .map_err(|_| Error::Workspace("destination outside workspace".into()))?;
    let mut path = guard.root().to_owned();
    source::directory(guard.root(), &path)?;
    for component in relative.components() {
        path.push(component);
        source::directory(guard.root(), &path)?;
    }
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .expect("destination identifier");
    for entry in fs::read_dir(parent).map_err(|e| io(parent, e))? {
        let entry = entry.map_err(|e| io(parent, e))?;
        if crate::names::collides_with_native(name, &entry.file_name()) {
            return Err(Error::Workspace(format!(
                "Exists: {}",
                entry.path().display()
            )));
        }
    }
    guard.check_path(target)?;
    Ok(())
}

fn as_wire(value: &Json) -> Value {
    // All values have already passed the strict reader. This preserves unknown
    // extensions inside inert external summaries without changing their types.
    Value::Verbatim(serde_json::to_vec(value).expect("JSON value"))
}

fn report(
    source: &Source,
    dir: &str,
    identity: &str,
    metadata: &[u8],
    history: &str,
    findings: Vec<String>,
) -> Result<Value, Error> {
    let doc = std::str::from_utf8(metadata)
        .expect("metadata UTF-8")
        .parse::<DocumentMut>()
        .map_err(|e| Error::Workspace(e.to_string()))?;
    let externals = source.manifest["externals"]
        .as_array()
        .expect("externals")
        .iter()
        .map(|external| {
            let value = &external["value"];
            let exists = if external["kind"] == "program" || value["truncated"] == true {
                Null
            } else {
                let native =
                    wire::decode_native(&serde_json::to_vec(&value["head"]).expect("native JSON"));
                native.ok().map_or(Null, |path| {
                    b(fs::symlink_metadata(Path::new(&path)).is_ok())
                })
            };
            obj([
                ("kind", as_wire(&external["kind"])),
                (
                    "value",
                    obj([
                        ("head", as_wire(&value["head"])),
                        ("len", as_wire(&value["len"])),
                        ("truncated", as_wire(&value["truncated"])),
                        ("sha256", as_wire(&value["sha256"])),
                    ]),
                ),
                ("key", as_wire(&external["key"])),
                ("exists", exists),
            ])
        })
        .collect();
    document(
        "restore",
        transport::platform(),
        vec![
            (
                "snapshot",
                obj([
                    ("id", s(&source.sid)),
                    ("kind", s("problem")),
                    ("root", native(&source.root)),
                    ("path", s(&source.relative)),
                    ("complete", b(true)),
                ]),
            ),
            (
                "restored",
                Value::Array(vec![obj([
                    ("problem", s(identity)),
                    ("dir", s(dir)),
                    (
                        "origin",
                        opt(doc["problem"].get("origin").and_then(Item::as_str), s),
                    ),
                    ("history", s(history)),
                ])]),
            ),
            ("contest", Null),
            (
                "omissions",
                array(
                    source.manifest["omissions"].as_array().expect("omissions"),
                    |v| {
                        obj([
                            ("what", as_wire(&v["what"])),
                            ("count", as_wire(&v["count"])),
                            ("bytes", as_wire(&v["bytes"])),
                        ])
                    },
                ),
            ),
            ("externals", Value::Array(externals)),
            (
                "findings",
                array(
                    findings
                        .into_iter()
                        .map(|f| f.split(':').next().expect("finding").to_owned())
                        .collect::<BTreeSet<_>>(),
                    s,
                ),
            ),
        ],
    )
    .map_err(|e| Error::Internal(e.to_string()))
}

fn apply(source: Source, into: Option<String>) -> Result<(Value, ExitCode), Error> {
    if source.tree() == "contest" {
        return contest::apply(source);
    }
    let rewritten = metadata(&source, into.as_deref())?;
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let workspace = crate::workspace::find_root(&cwd)?;
    let lock = storage::WorkspaceLock::new(&workspace)?;
    let guard = lock.acquire("restore")?;
    crate::workspace_commands::recovery_warnings(&guard);
    apply_problem(&guard, &source, into.as_deref(), &rewritten)
}

fn apply_problem(
    guard: &WorkspaceGuard<'_>,
    source: &Source,
    into: Option<&str>,
    rewritten: &[u8],
) -> Result<(Value, ExitCode), Error> {
    let dir = into.unwrap_or_else(|| source.manifest["dir"].as_str().expect("dir"));
    let identity = if into.is_some() {
        format!("local:{dir}")
    } else {
        source.manifest["identity"]
            .as_str()
            .expect("identity")
            .to_owned()
    };
    let identity_parsed =
        ProblemIdentity::parse(&identity).map_err(|e| Error::Workspace(e.to_string()))?;
    preflight_transactions(guard, dir)?;
    let problem_done = already_problem(guard, source, dir, &identity_parsed, rewritten)?;
    let restore_history = into.is_none() && source.entries("fetch").next().is_some();
    // History conflicts are checked even when the snapshot has no history.
    let history_done = into.is_some() || already_history(guard, source, dir, &identity)?;
    for finding in &source.findings {
        eprintln!("cpf: {finding}");
    }
    let mut findings = source.findings.clone();
    if into.is_some() {
        findings.push("fetch_history_not_restored".into());
    }
    if source.entries("submit").next().is_some() {
        findings.push("submit_not_restored".into());
    }
    if problem_done && (history_done || !restore_history) {
        findings.push("already_restored".into());
        return Ok((
            report(
                source,
                dir,
                &identity,
                rewritten,
                if restore_history {
                    "restored"
                } else {
                    "not_restored"
                },
                findings,
            )?,
            ExitCode::Success,
        ));
    }
    let history_needed = restore_history && !history_done;
    let exit = transaction::publish(
        guard,
        source,
        dir,
        &identity,
        rewritten,
        problem_done,
        history_needed,
    )?;
    let history = if exit == ExitCode::Partial {
        "pending"
    } else if restore_history {
        "restored"
    } else {
        "not_restored"
    };
    Ok((
        report(source, dir, &identity, rewritten, history, findings)?,
        exit,
    ))
}

pub(crate) fn run(
    snapshot: String,
    into: Option<String>,
    partial: bool,
    roots: Vec<PathBuf>,
    json: bool,
    config: Option<PathBuf>,
) -> Result<ExitCode, Error> {
    let mut delivery = transport::Delivery::stdout();
    if json {
        delivery.preflight()?;
    }
    let result = (|| {
        if let Some(dir) = &into {
            Identifier::new(dir).map_err(|e| Error::Workspace(e.to_string()))?;
        }
        let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
        let workspace = crate::workspace::find_root(&cwd)?;
        let source = Source::resolve(
            &snapshot,
            &roots,
            config,
            &cwd,
            &workspace,
            into.is_some(),
            partial,
        )?;
        let (value, exit) = apply(source, into)?;
        if json {
            delivery.document(&encode(&value))?;
        } else {
            std::io::stdout()
                .lock()
                .write_all(&super::human(&value))
                .map_err(|e| Error::Workspace(e.to_string()))?;
        }
        Ok(exit)
    })();
    match result {
        Err(error) if json && !matches!(&error, Error::Delivery(_) | Error::Cli(_)) => {
            let exit = error.exit_code();
            let bytes = wire::encode_error(&wire::ErrorDocument {
                platform: transport::platform(),
                command: "restore".into(),
                class: error.class(),
                exit: i64::from(exit as u8),
                error: wire::DocumentError {
                    kind: error.class().token(),
                    message: error.to_string(),
                    path: None,
                },
                diagnostics: Vec::new(),
                diagnostics_dropped: 0,
            })
            .map_err(|e| Error::Internal(e.to_string()))?;
            delivery.document(&bytes)?;
            Ok(exit)
        }
        other => other,
    }
}
