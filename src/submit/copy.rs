//! Locked source-copy transaction. No jobs or subprocesses are created here.
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

use super::records::{File, Manifest, read_current, relative, version_id};
use crate::config::TargetPlan;
use crate::error::Error;
use crate::exit::ExitCode;
use crate::selection::Selected;
use crate::storage::{self, Record, WorkspaceGuard, WorkspaceLock};

#[derive(Debug)]
pub(crate) struct Outcome {
    pub manifest: Manifest,
    pub path: std::path::PathBuf,
    pub current: bool,
    pub clipboard: super::clipboard::Clipboard,
    pub warnings: Vec<Warning>,
}

#[derive(Debug)]
pub(crate) struct Warning {
    pub kind: &'static str,
    pub detail: &'static str,
    pub message: String,
    pub paths: u32,
    pub first: Option<std::path::PathBuf>,
}

impl Outcome {
    pub fn exit(&self) -> ExitCode {
        if self.current {
            ExitCode::Success
        } else {
            ExitCode::Partial
        }
    }
}

pub(crate) fn run(selected: &Selected, target: &TargetPlan, link: bool) -> Result<Outcome, Error> {
    let lock = WorkspaceLock::new(&selected.root)?;
    let guard = lock.acquire("submit-prep")?;
    let name = selected.identity.name().as_str();
    let parent = guard.check_path(Path::new(".cpforge").join("submit").join(name))?;
    let current = parent.join("current");
    guard.check_path(&current)?;
    match read_current(&current) {
        Record::TooNew { .. } => return Err(Error::Workspace("current needs a newer cpf".into())),
        Record::Unreadable(error) => {
            return Err(Error::Workspace(format!("{}: {error}", current.display())));
        }
        _ => {}
    }
    let mut warnings = Vec::new();
    if let Some(recovery) = guard.recovery_warning() {
        warnings.push(Warning {
            kind: "recovery",
            detail: "",
            message: "leftover recovery incomplete".into(),
            paths: recovery.paths.len().min(u32::MAX as usize) as u32,
            first: recovery.paths.first().cloned(),
        });
    }
    let (id, created_at) = version_id()?;
    let staging_parent = guard.create_dir_all(Path::new(".cpforge").join("staging"))?;
    let staging = guard.check_path(staging_parent.join(format!("submit-{id}")))?;
    fs::create_dir(&staging).map_err(|e| storage::StorageError::io(&staging, e))?;
    guard.create_dir_all(staging.join("files"))?;
    storage::crash::point("submit.staging_created");
    let (files, outputs) = if target.output_only.is_some() {
        let outputs_dir = staging.join("outputs");
        let outputs = match storage::outputs::submission(&selected.dir, target, &outputs_dir, None)
        {
            Ok(outputs) => outputs,
            Err(error) => {
                discard(&guard, &staging);
                return Err(error);
            }
        };
        let result = (|| -> Result<Vec<super::records::File>, Error> {
            let mut files = Vec::new();
            for output in &outputs {
                let crate::report::SubmittedOutput::Captured { bytes, sha256, .. } = &output.state
                else {
                    unreachable!("complete submission capture")
                };
                let destination = relative(&staging.join("files"), &output.path);
                guard.create_dir_all(destination.parent().expect("file parent"))?;
                fs::rename(
                    outputs_dir.join(format!("{}.out", output.test)),
                    &destination,
                )
                .map_err(|e| Error::Infrastructure(e.to_string()))?;
                files.push(super::records::File {
                    path: output.path.clone(),
                    bytes: *bytes,
                    sha256: digest_hex(sha256),
                });
            }
            fs::remove_dir(outputs_dir).map_err(|e| Error::Infrastructure(e.to_string()))?;
            Ok(files)
        })();
        match result {
            Ok(files) => (files, outputs),
            Err(error) => {
                discard(&guard, &staging);
                return Err(error);
            }
        }
    } else {
        match copy_files(&guard, &staging.join("files"), selected, target) {
            Ok(files) => (files, Vec::new()),
            Err(error) => {
                discard(&guard, &staging);
                return Err(error);
            }
        }
    };
    let manifest = Manifest {
        files_pattern: target.output_only.clone(),
        mapping: outputs,
        mapping_cap: target.run.stdout.bytes.value,
        id,
        problem: selected.identity.to_string(),
        created_at,
        language: target.language.value.clone(),
        files,
        stage: None,
    };
    let bytes = match manifest.render_bounded() {
        Ok(bytes) => bytes,
        Err(message) => {
            discard(&guard, &staging);
            return Err(Error::Config(message.into()));
        }
    };
    let manifest_path = staging.join("manifest.toml");
    if let Err(error) = write_exclusive(&manifest_path, &bytes) {
        discard(&guard, &staging);
        return Err(error);
    }
    // publish_dir_noclobber repeats this sync immediately before the rename.
    storage::sync_submission_tree(&guard, &staging)?;
    storage::crash::point("submit.staged");
    guard.create_dir_all(&parent)?;
    let mut outcome = publish_staged(&guard, &staging, &parent, manifest, warnings, None)
        .map_err(|failure| failure.error)?;
    if link {
        super::link::update(&guard, &selected.dir, &mut outcome);
    }
    Ok(outcome)
}

#[derive(Debug)]
pub(super) struct PublicationError {
    pub error: Error,
    pub reason: &'static str,
}
impl From<Error> for PublicationError {
    fn from(error: Error) -> Self {
        Self {
            error,
            reason: "io",
        }
    }
}
impl From<storage::StorageError> for PublicationError {
    fn from(error: storage::StorageError) -> Self {
        let reason = if matches!(error.kind, storage::ErrorKind::Exists { .. }) {
            "exists"
        } else {
            "io"
        };
        Self {
            error: error.into(),
            reason,
        }
    }
}

/// Shared no-clobber version publication and atomic current replacement.
pub(super) fn publish_staged(
    guard: &WorkspaceGuard<'_>,
    staging: &Path,
    parent: &Path,
    mut manifest: Manifest,
    mut warnings: Vec<Warning>,
    budget: Option<&std::sync::Arc<storage::budget::JobBudget>>,
) -> Result<Outcome, PublicationError> {
    let current = parent.join("current");
    let manifest_path = staging.join("manifest.toml");
    for attempt in 0..3 {
        let destination = parent.join(&manifest.id);
        let result = publish_version(guard, staging, &destination, attempt);
        match result {
            Ok(published) => {
                publication_warnings(&mut warnings, &published);
                storage::crash::point("submit.version_published");
                let bytes = format!("schema = 1\nversion = {:?}\n", manifest.id);
                let published = replace_current(guard, &current, bytes.as_bytes());
                let current = match published {
                    Ok(published) => {
                        publication_warnings(&mut warnings, &published);
                        true
                    }
                    Err(error) => {
                        warnings.push(Warning {
                            kind: "durability",
                            detail: "current_failed",
                            message: error.to_string(),
                            paths: 0,
                            first: None,
                        });
                        false
                    }
                };
                if current {
                    storage::crash::point("submit.current_replaced");
                }
                let files = destination.join("files");
                let path = match manifest.primary() {
                    Some(primary) => relative(&files, primary),
                    None => files,
                };
                return Ok(Outcome {
                    manifest,
                    path,
                    current,
                    clipboard: super::clipboard::Clipboard::NotRequested,
                    warnings,
                });
            }
            Err(error)
                if matches!(error.kind, storage::ErrorKind::Exists { .. }) && attempt < 2 =>
            {
                manifest.id = version_id()?.0;
                let bytes = manifest.render();
                let mut reservation = budget
                    .map(|budget| budget.reserve(2 * bytes.len() as u64))
                    .transpose()
                    .map_err(|e| Error::Workspace(e.to_string()))?;
                let published = storage::atomic_replace(guard, &manifest_path, &bytes, || Ok(()));
                if let Some(reservation) = &mut reservation {
                    crate::jobs::persist::account(reservation, bytes.len() as u64, &published);
                    if published.is_ok() {
                        budget
                            .expect("reservation budget")
                            .release_retained(bytes.len() as u64)
                            .map_err(|e| Error::Internal(e.to_string()))?;
                    }
                }
                let published = published?;
                publication_warnings(&mut warnings, &published);
            }
            Err(error) => return Err(error.into()),
        }
    }
    unreachable!("three publication attempts return an outcome")
}

fn discard(guard: &WorkspaceGuard<'_>, path: &Path) {
    match storage::remove_tree(guard, path) {
        Ok(report) => {
            for (path, error) in report.errors {
                crate::stderrln!(
                    "cpf: warning: staging cleanup at {}: {error}",
                    path.display()
                );
            }
            for skipped in report.skipped {
                crate::stderrln!(
                    "cpf: warning: staging cleanup skipped {}: {:?}",
                    skipped.path.display(),
                    skipped.reason
                );
            }
        }
        Err(error) => crate::stderrln!("cpf: warning: staging cleanup: {error}"),
    }
}

pub(super) fn write_exclusive(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| storage::StorageError::io(path, e))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|e| storage::StorageError::io(path, e))?;
    storage::crash::fsync_trace("file_sync", path);
    Ok(())
}

fn copy_files(
    guard: &WorkspaceGuard<'_>,
    destination: &Path,
    selected: &Selected,
    target: &TargetPlan,
) -> Result<Vec<File>, Error> {
    if target.solution_files.len() > 256 {
        return Err(Error::Config("submission too large".into()));
    }
    let mut files = Vec::with_capacity(target.solution_files.len());
    let mut total = 0_u64;
    for declaration in &target.solution_files {
        storage::crash::point("submit.copy");
        storage::crash::barrier("submit.copy");
        let path = declaration
            .value
            .components()
            .iter()
            .fold(selected.dir.clone(), |p, c| p.join(c));
        storage::checked_path(&selected.root, &path, false)?;
        let mut input = storage::stress_failures::open_regular(&path)
            .map_err(|e| storage::StorageError::io(&path, e))?;
        let name = declaration.value.components().join("/");
        let output = guard.check_path(relative(destination, &name))?;
        guard.create_dir_all(output.parent().expect("file parent"))?;
        let mut output_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&output)
            .map_err(|e| storage::StorageError::io(&output, e))?;
        let mut hash = Sha256::new();
        let mut bytes = 0_u64;
        let mut buf = [0; 64 * 1024];
        loop {
            let count = input
                .read(&mut buf)
                .map_err(|e| storage::StorageError::io(&path, e))?;
            if count == 0 {
                break;
            }
            total += count as u64;
            if total > 64 * 1024 * 1024 {
                return Err(Error::Config("submission too large".into()));
            }
            output_file
                .write_all(&buf[..count])
                .map_err(|e| storage::StorageError::io(&output, e))?;
            hash.update(&buf[..count]);
            bytes += count as u64;
        }
        output_file
            .sync_all()
            .map_err(|e| storage::StorageError::io(&output, e))?;
        storage::crash::fsync_trace("file_sync", &output);
        files.push(File {
            path: name,
            sha256: format!("{:x}", hash.finalize()),
            bytes,
        });
    }
    Ok(files)
}

pub(super) fn publication_warnings(warnings: &mut Vec<Warning>, published: &storage::Published) {
    let mut warn = |detail, message| {
        warnings.push(Warning {
            kind: "durability",
            detail,
            message,
            paths: 0,
            first: None,
        })
    };
    if let storage::Durability::Uncertain(error) = &published.durability {
        warn("uncertain", error.to_string());
    }
    if let storage::Cleanup::Pending(path) = &published.cleanup {
        warn("cleanup_pending", path.display().to_string());
    }
}

fn publish_version(
    guard: &WorkspaceGuard<'_>,
    source: &Path,
    target: &Path,
    attempt: usize,
) -> Result<storage::Published, storage::StorageError> {
    #[cfg(feature = "storage-test-hooks")]
    if std::env::var("CPF_STORAGE_SUBMIT_EXISTS")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .is_some_and(|n| attempt < n)
    {
        return Err(storage::StorageError::new(storage::ErrorKind::Exists {
            path: target.into(),
        }));
    }
    let _ = attempt;
    let published = storage::publish_dir_noclobber(guard, source, target)?;
    #[cfg(feature = "storage-test-hooks")]
    let published = if std::env::var("CPF_STORAGE_SUBMIT_FAULT").as_deref() == Ok("uncertain") {
        storage::Published {
            durability: storage::Durability::Uncertain(std::io::Error::other(
                "injected sync failure",
            )),
            ..published
        }
    } else {
        published
    };
    Ok(published)
}

fn replace_current(
    guard: &WorkspaceGuard<'_>,
    path: &Path,
    bytes: &[u8],
) -> Result<storage::Published, storage::StorageError> {
    #[cfg(feature = "storage-test-hooks")]
    if std::env::var("CPF_STORAGE_SUBMIT_FAULT").as_deref() == Ok("current") {
        return Err(storage::StorageError::io(
            path,
            std::io::Error::other("injected current failure"),
        ));
    }
    storage::atomic_replace(guard, path, bytes, || {
        storage::crash::point("submit.current_validated");
        Ok(())
    })
}

pub(super) fn digest_hex(hash: &[u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(64);
    for byte in hash {
        let _ = write!(text, "{byte:02x}");
    }
    text
}
