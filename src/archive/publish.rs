//! Root-only snapshot phase. No workspace capability is acquired during copying.
use super::*;
use std::io::{Read, Write};

pub(super) struct SnapshotPlan {
    pub workspace: PathBuf,
    pub source_objects: Vec<Option<String>>,
    pub cleanup: String,
    pub root: PathBuf,
    pub layout: String,
    pub entries: Vec<Entry>,
    pub readers: BTreeMap<&'static str, storage::InventoryReader>,
    pub documents: payload::Prepared,
    pub config: Vec<u8>,
    pub identity: String,
    pub plan: String,
    pub decision: &'static str,
    pub on_existing: String,
}

pub(super) fn warnings(value: &Value) -> Vec<&str> {
    let Value::Object(fields) = value else {
        return Vec::new();
    };
    let Some((_, Value::Array(values))) = fields.iter().find(|(key, _)| *key == "warnings") else {
        return Vec::new();
    };
    values
        .iter()
        .filter_map(|v| match v {
            Value::String(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn file_error(path: &Path, error: std::io::Error) -> Error {
    #[cfg(unix)]
    let full =
        matches!(error.raw_os_error(), Some(code) if code == libc::ENOSPC || code == libc::EDQUOT);
    #[cfg(windows)]
    let full = matches!(error.raw_os_error(), Some(112 | 39));
    let class = if full {
        "disk_full"
    } else if error.kind() == std::io::ErrorKind::PermissionDenied {
        "permission"
    } else {
        "io"
    };
    Error::Workspace(format!("{class}: {}: {error}", path.display()))
}

pub(super) fn storage_error(error: storage::StorageError) -> Error {
    match error.kind {
        storage::ErrorKind::Io { path, source } => file_error(&path, source),
        _ => error.into(),
    }
}

fn changed(path: &str) -> Error {
    Error::Workspace(format!("source_changed: {path}"))
}

fn source_error(path: &Path, relative: &str, error: std::io::Error) -> Error {
    #[cfg(unix)]
    let link = error.raw_os_error() == Some(libc::ELOOP);
    #[cfg(windows)]
    let link = false;
    if link
        || matches!(
            error.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
        )
        || error.to_string().starts_with("source_changed")
        || error.to_string().starts_with("source changed")
    {
        changed(relative)
    } else {
        file_error(path, error)
    }
}

pub(super) fn child(base: &Path, relative: &str) -> PathBuf {
    relative
        .split('/')
        .fold(base.to_path_buf(), |p, c| p.join(c))
}

pub(super) fn set(value: &mut Value, key: &str, replacement: Value) {
    let Value::Object(fields) = value else {
        unreachable!("planned object")
    };
    fields
        .iter_mut()
        .find(|(name, _)| *name == key)
        .expect("planned member")
        .1 = replacement;
}

pub(super) fn sid(time: &str) -> Result<String, Error> {
    let stamp: String = time.chars().filter(char::is_ascii_alphanumeric).collect();
    let mut bits = [0; 8];
    getrandom::fill(&mut bits).map_err(|e| Error::Workspace(format!("snapshot random: {e}")))?;
    Ok(format!("p-{stamp}-{:016x}", u64::from_le_bytes(bits)))
}

pub(super) fn options() -> storage::LockOptions {
    #[cfg(feature = "storage-test-hooks")]
    {
        let fault = std::env::var("CPF_STORAGE_ARCHIVE_FAULT").unwrap_or_default();
        storage::LockOptions {
            test_hooks: storage::TestHooks {
                fail_publish_disk_full: fault == "publish",
                post_commit_sync_failure: fault == "uncertain",
                ..storage::TestHooks::default()
            },
            ..storage::LockOptions::default()
        }
    }
    #[cfg(not(feature = "storage-test-hooks"))]
    storage::LockOptions::default()
}

fn write_fault() -> std::io::Result<()> {
    #[cfg(feature = "storage-test-hooks")]
    if std::env::var("CPF_STORAGE_ARCHIVE_FAULT").is_ok_and(|s| s == "write") {
        #[cfg(unix)]
        let code = libc::ENOSPC;
        #[cfg(windows)]
        let code = windows_sys::Win32::Foundation::ERROR_DISK_FULL as i32;
        return Err(std::io::Error::from_raw_os_error(code));
    }
    Ok(())
}

fn finish_file(file: &fs::File, path: &Path) -> Result<(), Error> {
    file.sync_all().map_err(|e| file_error(path, e))?;
    storage::crash::fsync_trace("file_sync", path);
    Ok(())
}

pub(super) fn write_file(
    stage: &storage::StorageDirectory,
    relative: &str,
    bytes: &[u8],
) -> Result<fs::File, Error> {
    let path = child(stage.path(), relative);
    let mut file = stage
        .create_relative(relative)
        .map_err(|e| file_error(&path, e))?;
    file.write_all(bytes)
        .and_then(|()| write_fault())
        .map_err(|e| file_error(&path, e))?;
    finish_file(&file, &path)?;
    Ok(file)
}

impl SnapshotPlan {
    fn source(&self, tree: &str) -> Result<PathBuf, Error> {
        let dir = self.documents.manifest["dir"]
            .as_str()
            .expect("planned dir");
        if tree == "contest" {
            let identity = crate::names::ProblemIdentity::parse(&self.identity)
                .map_err(|e| Error::Workspace(e.to_string()))?;
            Ok(crate::workspace::layout::contest(
                &self.workspace,
                &identity,
            )?)
        } else if tree == "problem" {
            let identity = crate::names::ProblemIdentity::parse(&self.identity)
                .map_err(|e| Error::Workspace(e.to_string()))?;
            Ok(crate::workspace::layout::problem(
                &self.workspace,
                &identity,
            )?)
        } else {
            Ok(self.workspace.join(".cpforge").join(tree).join(dir))
        }
    }

    pub(super) fn recheck(&self) -> Result<(), Error> {
        let mut remaining = 20_000;
        let trees: &[&str] = if self.documents.manifest["kind"] == "contest" {
            &["contest"]
        } else {
            &["problem", "fetch", "submit"]
        };
        for &tree in trees {
            let path = self.source(tree)?;
            let expected: Vec<_> = self.entries.iter().filter(|e| e.tree == tree).collect();
            let object = storage::source_object(&self.workspace, &path)
                .map_err(|e| source_error(&path, tree, e))?;
            let expected_object = if matches!(tree, "problem" | "contest") {
                self.documents.manifest["source_object"]
                    .as_str()
                    .map(str::to_owned)
            } else {
                // A reader exists even for a present, empty side tree.
                self.readers
                    .get(tree)
                    .map(|r| r.source_object())
                    .transpose()
                    .map_err(|_| changed(tree))?
            };
            if object != expected_object {
                return Err(changed(tree));
            }
            if object.is_none() {
                continue;
            }
            let current = storage::inventory_shape(&self.workspace, &path, &mut remaining)
                .map_err(|e| source_error(&path, tree, e))?;
            if !current.refusals.is_empty()
                || current.entries.len() != expected.len()
                || current.entries.iter().zip(expected).any(|(a, b)| {
                    a.path != b.data.path
                        || a.directory != b.data.directory
                        || a.size != b.data.size
                })
            {
                return Err(changed(tree));
            }
        }
        Ok(())
    }

    pub(super) fn copy(&self, stage: &Path, time: &str) -> Result<Vec<u8>, Error> {
        let mut problem = None;
        let directory = storage::StorageDirectory::open(stage).map_err(|e| file_error(stage, e))?;
        for tree in self.readers.keys().filter(|tree| {
            self.entries
                .iter()
                .any(|e| e.tree == **tree && e.decision == "keep")
        }) {
            directory
                .create_directory(std::ffi::OsStr::new(tree))
                .map_err(|e| file_error(&stage.join(tree), e))?;
        }
        let mut copied = 0;
        for entry in self.entries.iter().filter(|e| e.decision == "keep") {
            let path = child(&stage.join(entry.tree), &entry.data.path);
            let relative = format!("{}/{}", entry.tree, entry.data.path);
            if entry.data.directory {
                let mut parent = directory
                    .child(std::ffi::OsStr::new(entry.tree))
                    .map_err(|e| file_error(&path, e))?;
                let mut parts = entry.data.path.split('/').peekable();
                while let Some(part) = parts.next() {
                    let name = std::ffi::OsStr::new(part);
                    parent = if parts.peek().is_some() {
                        parent.child(name)
                    } else {
                        parent.create_directory(name)
                    }
                    .map_err(|e| file_error(&path, e))?;
                }
                continue;
            }
            let source_path = child(&self.source(entry.tree)?, &entry.data.path);
            let mut source = self.readers[entry.tree]
                .open(&entry.data)
                .map_err(|e| source_error(&source_path, &entry.data.path, e))?
                .take(entry.data.size + 1);
            let edited = entry.tree == "problem" && entry.data.path == "problem.toml";
            let mut record = Vec::new();
            let mut output = if edited {
                None
            } else {
                Some(
                    directory
                        .create_relative(&relative)
                        .map_err(|e| file_error(&path, e))?,
                )
            };
            let mut digest = Sha256::new();
            let mut size = 0_u64;
            let mut buffer = [0; 64 * 1024];
            loop {
                let count = source
                    .read(&mut buffer)
                    .map_err(|e| source_error(&source_path, &entry.data.path, e))?;
                if count == 0 {
                    break;
                }
                size += count as u64;
                if size > entry.data.size {
                    return Err(changed(&entry.data.path));
                }
                digest.update(&buffer[..count]);
                if let Some(file) = &mut output {
                    file.write_all(&buffer[..count])
                        .and_then(|()| write_fault())
                        .map_err(|e| file_error(&path, e))?;
                } else {
                    record.extend_from_slice(&buffer[..count]);
                }
            }
            if size != entry.data.size
                || entry.data.sha256.as_deref() != Some(format!("{:x}", digest.finalize()).as_str())
            {
                return Err(changed(&entry.data.path));
            }
            if edited {
                let staged = payload::archived_problem(&record, time)?;
                let planned = self.documents.manifest["entries"]
                    .as_array()
                    .expect("planned entries")
                    .iter()
                    .find(|e| e["tree"] == "problem" && e["path"] == "problem.toml")
                    .expect("metadata");
                if staged.len().to_string() != planned["size"].as_str().expect("size") {
                    return Err(changed("problem.toml"));
                }
                output = Some(write_file(&directory, &relative, &staged)?);
                problem = Some(staged);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = output
                    .as_ref()
                    .expect("staged file")
                    .metadata()
                    .map_err(|e| file_error(&path, e))?
                    .permissions();
                let mode = permissions.mode();
                permissions.set_mode(if entry.data.exec {
                    mode | 0o100
                } else {
                    mode & !0o100
                });
                output
                    .as_ref()
                    .expect("staged file")
                    .set_permissions(permissions)
                    .map_err(|e| file_error(&path, e))?;
            }
            if let Some(file) = output {
                finish_file(&file, &path)?;
            }
            copied += 1;
            storage::crash::indexed_point("archive.copied", copied);
            storage::crash::barrier(&format!("archive.copied#{copied}"));
        }
        if self.documents.manifest["kind"] == "contest" {
            Ok(Vec::new())
        } else {
            problem.ok_or_else(|| changed("problem.toml"))
        }
    }

    fn documents(
        &self,
        guard: &ArchiveRootGuard<'_>,
        stage: &Path,
        sid: &str,
        time: &str,
        problem: &[u8],
    ) -> Result<(), Error> {
        let directory = storage::StorageDirectory::open(stage).map_err(|e| file_error(stage, e))?;
        let mut summary = self.documents.summary.clone();
        set(&mut summary, "snapshot", s(sid));
        set(&mut summary, "archived_at", s(time));
        let summary = payload::encode_summary(&summary)?;
        if summary.len() != self.documents.summary_len {
            return Err(changed("summary.json"));
        }
        write_file(&directory, "summary.json", &summary)?;
        if self.config.len() <= 1_048_576 {
            write_file(&directory, "config.json", &self.config)?;
        }
        let mut manifest = self.documents.manifest.clone();
        manifest["snapshot"] = sid.into();
        manifest["created_at"] = time.into();
        manifest["summary_sha256"] = hash(&summary).into();
        let record = manifest["entries"]
            .as_array_mut()
            .expect("planned entries")
            .iter_mut()
            .find(|e| e["tree"] == "problem" && e["path"] == "problem.toml")
            .expect("metadata");
        record["sha256"] = hash(problem).into();
        let bytes = manifest::encode(&manifest).map_err(|e| Error::Internal(e.into()))?;
        if bytes.len() != self.documents.manifest_len {
            return Err(changed("manifest.json"));
        }
        storage::crash::fsync_trace("manifest_write", &stage.join("manifest.json"));
        write_file(&directory, "manifest.json", &bytes)?;
        guard.sync_stage(sid).map_err(storage_error)?;
        storage::crash::point("archive.manifest_written");
        Ok(())
    }
}

pub(super) fn apply(plan: &mut SnapshotPlan) -> Result<(Value, ExitCode), Error> {
    let time = crate::organisation::now()?;
    let lock = ArchiveRootLock::new(&plan.workspace, &plan.root).map_err(storage_error)?;
    let guard = lock
        .acquire_with_options("archive snapshot", options())
        .map_err(storage_error)?;
    if let Some(warning) = guard.recovery_warning() {
        for (path, error) in warning.paths.iter().zip(&warning.errors) {
            eprintln!(
                "cpf: warning: archive recovery is incomplete at {}: {error}",
                crate::human::path(path)
            );
        }
    }
    guard.check_layout(&plan.layout).map_err(storage_error)?;
    let (existing, findings) = snapshots::discover(&plan.root, &plan.layout, &plan.identity)?;
    for finding in findings {
        eprintln!("cpf: {}", crate::human::finding(&finding));
    }
    if let Some(newest) = existing.first() {
        if plan.on_existing == "reuse-identical" && equivalent(plan, newest) {
            let sid = newest.sid.clone();
            // Revalidate under the root lock and establish durability anew; the
            // original publisher may have reported an uncertain directory sync.
            let uncertain = if plan.decision == "retire" {
                !equivalent(plan, newest)
                    || guard.sync_reused(&newest.path).is_err()
                    || !equivalent(plan, newest)
            } else {
                false
            };
            drop(guard);
            plan.readers.clear();
            return outcome(plan, &sid, true, uncertain);
        }
        if plan.on_existing != "new" {
            return Err(Error::Workspace(format!(
                "snapshot_exists: {}",
                existing
                    .iter()
                    .map(|e| e.sid.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
    }
    loop {
        let sid = sid(&time)?;
        // A name collision chooses fresh random bits; no existing entry is replaced.
        let stage = match guard.stage(&sid) {
            Ok(stage) => stage,
            Err(e) if matches!(&e.kind, storage::ErrorKind::Io { source, .. } if source.kind() == std::io::ErrorKind::AlreadyExists) =>
            {
                continue;
            }
            Err(e) => return Err(storage_error(e)),
        };
        let result = (|| {
            let problem = plan.copy(&stage, &time)?;
            plan.recheck()?;
            plan.documents(&guard, &stage, &sid, &time, &problem)?;
            match guard.publish_directory(&sid, &plan.layout) {
                Ok(published) => Ok(Some(published)),
                Err(e) if matches!(e.kind, storage::ErrorKind::Exists { .. }) => Ok(None),
                Err(e) => Err(storage_error(e)),
            }
        })();
        match result {
            Ok(Some(published)) => {
                storage::crash::point("archive.published");
                storage::crash::barrier("archive.published");
                let uncertain = matches!(published.durability, storage::Durability::Uncertain(_));
                if uncertain {
                    eprintln!(
                        "cpf: durability_uncertain: snapshot committed; workspace remains active"
                    );
                }
                drop(guard);
                plan.readers.clear();
                return outcome(plan, &sid, false, uncertain);
            }
            Ok(None) => discard(&guard, &sid),
            Err(error) => {
                discard(&guard, &sid);
                return Err(error);
            }
        }
    }
}

pub(super) fn discard(guard: &ArchiveRootGuard<'_>, sid: &str) {
    match guard.discard_stage(sid) {
        Err(error) => eprintln!("cpf: warning: snapshot staging cleanup is incomplete: {error}"),
        Ok(report) if !report.errors.is_empty() || !report.skipped.is_empty() => {
            for (path, error) in report.errors {
                eprintln!(
                    "cpf: warning: snapshot staging cleanup is incomplete at {}: {error}",
                    crate::human::path(&path)
                );
            }
            for skipped in report.skipped {
                eprintln!(
                    "cpf: warning: snapshot staging cleanup skipped {}: {}",
                    crate::human::path(&skipped.path),
                    crate::human::skip_reason(skipped.reason)
                );
            }
        }
        Ok(_) => {}
    }
}

fn outcome(
    plan: &SnapshotPlan,
    sid: &str,
    reused: bool,
    uncertain: bool,
) -> Result<(Value, ExitCode), Error> {
    let result = if !uncertain && plan.decision == "retire" {
        retire::apply(plan, sid, None, None).unwrap_or_else(|error| {
            eprintln!("cpf: retire_failed: {error}");
            retire::Outcome {
                reason: Some("retire_failed"),
                ..retire::Outcome::default()
            }
        })
    } else {
        retire::Outcome::default()
    };
    let retirement = if result.txn.is_some() {
        "retired"
    } else if result.reason.is_some() || uncertain || plan.decision == "snapshot_only" {
        "snapshot_only"
    } else {
        "exported"
    };
    let reason = if let Some(reason) = result.reason {
        s(reason)
    } else if uncertain {
        s("snapshot_durability_uncertain")
    } else if plan.decision == "snapshot_only" {
        s("member_of_active_contest")
    } else {
        Null
    };
    let value = crate::archive::documents::archive(
        transport::platform(),
        s(&plan.plan),
        Value::Array(vec![obj([
            ("problem", s(&plan.identity)),
            (
                "snapshot",
                obj([
                    ("id", s(sid)),
                    ("kind", s("problem")),
                    ("root", native(&plan.root)),
                    ("path", s(format!("{}/{sid}", plan.layout))),
                    ("complete", b(true)),
                ]),
            ),
            ("reused", b(reused)),
            ("retirement", s(retirement)),
            ("reason", reason),
            ("txn", opt(result.txn.as_deref(), s)),
            ("selection_cleared", b(result.selection_cleared)),
            ("cleanup", result.cleanup()),
        ])]),
        Null,
        Value::Array(Vec::new()),
    )
    .map_err(|e| Error::Internal(e.to_string()))?;
    Ok((
        value,
        if retirement == "exported"
            || result
                .cleanup_report
                .as_ref()
                .is_some_and(|report| report.complete)
        {
            ExitCode::Success
        } else {
            ExitCode::Partial
        },
    ))
}

pub(super) fn equivalent(plan: &SnapshotPlan, existing: &snapshots::Existing) -> bool {
    fn check(plan: &SnapshotPlan, existing: &snapshots::Existing) -> Option<()> {
        let manifest = &existing.manifest;
        if snapshots::read(&plan.root, &existing.path.join("manifest.json"))
            .ok()
            .as_ref()
            != Some(manifest)
        {
            return None;
        }
        let planned = &plan.documents.manifest;
        for key in ["identity", "dir", "kind", "omissions", "config_sha256"] {
            if manifest[key] != planned[key] {
                return None;
            }
        }
        for (name, key) in [
            ("summary.json", "summary_sha256"),
            ("config.json", "config_sha256"),
        ] {
            if manifest[key].is_null() {
                continue;
            }
            let (digest, _) =
                storage::inventory_record(&plan.root, &existing.path.join(name)).ok()??;
            if Some(digest.as_str()) != manifest[key].as_str() {
                return None;
            }
        }
        let entries = manifest["entries"].as_array()?;
        let wanted = planned["entries"].as_array()?;
        if entries.len() != wanted.len() {
            return None;
        }
        for (a, b) in entries.iter().zip(wanted) {
            for key in ["tree", "path", "kind", "size", "exec"] {
                if a[key] != b[key] {
                    return None;
                }
            }
            let key = if a["tree"] == "problem" && a["path"] == "problem.toml" {
                "source_sha256"
            } else {
                "sha256"
            };
            if a[key] != b[key] {
                return None;
            }
        }
        let metadata_path = existing.path.join("problem").join("problem.toml");
        let (_, storage::RecordBytes::Present(bytes)) =
            storage::inventory_record(&plan.root, &metadata_path).ok()??
        else {
            return None;
        };
        match storage::classify_user_record(&bytes, 1, selection::problem_identity) {
            Record::Valid(identity) if identity == plan.identity => {}
            _ => return None,
        }
        let catalog_path = existing.path.join("problem").join("tests.toml");
        if let Some((_, bytes)) = storage::inventory_record(&plan.root, &catalog_path).ok()? {
            let storage::RecordBytes::Present(bytes) = bytes else {
                return None;
            };
            if !matches!(
                tests_store::classify_catalog(&bytes, &catalog_path),
                Record::Valid(_)
            ) {
                return None;
            }
        }
        // Rehash bytes via the same no-follow walker, including every kept tree.
        let mut remaining = 20_000;
        for tree in ["problem", "fetch", "submit"] {
            let wanted: Vec<_> = entries.iter().filter(|e| e["tree"] == tree).collect();
            if wanted.is_empty() {
                continue;
            }
            let actual =
                storage::inventory(&plan.root, &existing.path.join(tree), &mut remaining).ok()?;
            if !actual.refusals.is_empty() || actual.entries.len() != wanted.len() {
                return None;
            }
            for (a, b) in actual.entries.iter().zip(wanted) {
                if Some(a.path.as_str()) != b["path"].as_str()
                    || a.directory != (b["kind"] == "dir")
                    || Some(a.size.to_string().as_str()) != b["size"].as_str()
                    || a.exec != b["exec"].as_bool()?
                    || a.sha256.as_deref() != b["sha256"].as_str()
                {
                    return None;
                }
            }
        }
        Some(())
    }
    check(plan, existing).is_some()
}
