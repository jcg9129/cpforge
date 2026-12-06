//! Submit executions share the ordinary engine; publication shares source copy.
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use super::clipboard::Clipboard;
use super::records::{File, Manifest, read_current, version_id};
use crate::config::SubmitPlan;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use crate::config::{Placeholder, StageCommand, Token};
use crate::error::Error;
use crate::jobs::ReadyExecutionJob;
use crate::jobs::engine::{
    CancelState, ExecutionReport, Stage, Submission, SubmissionPreparation as Preparation,
    SubmissionPublication as Publication, ToolVersion, WarningKind, WireWarning,
};
use crate::report::{JobVerdict, RunClass};
use crate::selection::Selected;
use crate::storage::{self, Record, WorkspaceGuard, WorkspaceLock, budget::JobBudget};

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod command;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) use command::run;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn run(
    _args: &crate::cli::SubmitArgs,
    _selected: &Selected,
    _target: &crate::config::TargetPlan,
    _submit: &SubmitPlan,
    _loaded: &crate::config::LoadedConfig,
    _clipboard: bool,
    _refusal: &mut crate::report::wire::Refusal,
) -> Result<crate::exit::ExitCode, Error> {
    Err(Error::Infrastructure(
        "unsupported execution platform".into(),
    ))
}

pub(super) fn check_current(selected: &Selected) -> Result<(), Error> {
    let path = selected
        .root
        .join(".cpforge")
        .join("submit")
        .join(selected.dir.file_name().expect("selected problem"))
        .join("current");
    storage::checked_path(&selected.root, &path, false)?;
    current(&path)
}

fn current(path: &Path) -> Result<(), Error> {
    match read_current(path) {
        Record::TooNew { .. } => Err(Error::Workspace("current needs a newer cpf".into())),
        Record::Unreadable(error) => Err(Error::Workspace(format!("{}: {error}", path.display()))),
        _ => Ok(()),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn uses(stage: &crate::config::StagePlan, placeholder: Placeholder) -> bool {
    let texts = match &stage.command {
        StageCommand::Argv(texts) => texts,
        StageCommand::Shell { args, .. } => args,
    };
    texts
        .iter()
        .flat_map(|text| &text.tokens)
        .any(|token| *token == Token::Placeholder(placeholder))
}

#[derive(Debug)]
pub(crate) struct State {
    pub report: Submission,
    pub warnings: Vec<WireWarning>,
    pub(super) manifest: Manifest,
    pub(super) plan: SubmitPlan,
    pub(super) out: PathBuf,
    pub(super) parent: PathBuf,
    pub(super) requested: bool,
    pub(super) probe_succeeded: bool,
    pub(super) infrastructure: bool,
}

impl State {
    pub fn blocks(&self, stage: Stage) -> bool {
        stage != Stage::SubmitProbe && self.plan.version.is_some() && !self.probe_succeeded
    }

    pub fn observe(&mut self, execution: &ExecutionReport, budget: &Arc<JobBudget>) {
        if execution.plan.stage == Stage::Submit && execution.run.is_some() {
            self.report.path = Some(self.out.clone());
        }
        if execution.result.class != Some(RunClass::ExitedZero) {
            return;
        }
        match execution.plan.stage {
            Stage::SubmitProbe => {
                let path = execution.run.as_ref().map(|run| {
                    self.out
                        .parent()
                        .expect("submit")
                        .parent()
                        .expect("job")
                        .join(run.as_str())
                        .join("out")
                        .join("stdout")
                });
                let bytes = path.and_then(|p| read_bounded(&p, 64 * 1024).ok());
                let Some(bytes) = bytes else {
                    self.infrastructure = true;
                    return;
                };
                let probe = self.plan.version.as_ref().expect("probe stage");
                self.probe_succeeded = probe.matches_version(&bytes);
                self.report.tool_version = Some(if self.probe_succeeded {
                    let line = probe.version_line(&bytes).expect("matched line").to_owned();
                    self.manifest
                        .stage
                        .as_mut()
                        .expect("stage manifest")
                        .version
                        .clone_from(&line);
                    ToolVersion::Pinned(line)
                } else {
                    ToolVersion::Mismatch(probe.version_line(&bytes).map(str::to_owned))
                });
            }
            Stage::Submit => {
                self.report.path = Some(self.out.clone());
                let Some(digest) = execution.spec.as_ref().and_then(|spec| spec.digest) else {
                    self.infrastructure = true;
                    return;
                };
                let tool = self.manifest.stage.as_mut().expect("stage manifest");
                {
                    use std::fmt::Write;
                    tool.spec_sha256.clear();
                    for byte in digest {
                        write!(&mut tool.spec_sha256, "{byte:02x}").expect("string write");
                    }
                }
                match select(&self.out, budget) {
                    Ok(files) => {
                        self.manifest.files = files;
                        if let Some(primary) = &tool.primary {
                            if !self.manifest.files.iter().any(|file| file.path == *primary) {
                                let missing = primary.clone();
                                self.invalid("submit_file_missing", Some(missing));
                                return;
                            }
                        } else if let [file] = self.manifest.files.as_slice() {
                            tool.primary = Some(file.path.clone());
                        }
                        if self.manifest.render_bounded().is_err() {
                            self.invalid("manifest_too_large", None);
                            return;
                        }
                        self.report.files.clone_from(&self.manifest.files);
                        self.report.primary = self.manifest.primary().map(str::to_owned);
                        self.report.preparation = Preparation::Selected;
                        storage::crash::point("submit.out_validated");
                    }
                    Err(SelectionError::Invalid(reason, path)) => self.invalid(reason, path),
                    Err(SelectionError::Io) => self.infrastructure = true,
                }
            }
            _ => {}
        }
    }

    fn invalid(&mut self, reason: &'static str, path: Option<String>) {
        self.report.preparation = Preparation::ArtifactInvalid { reason, path };
    }

    pub fn verdict(&self, ordinary: JobVerdict) -> JobVerdict {
        if ordinary == JobVerdict::InternalError {
            return ordinary;
        }
        if ordinary == JobVerdict::Infrastructure || self.infrastructure {
            return JobVerdict::Infrastructure;
        }
        if ordinary == JobVerdict::Cancelled {
            return ordinary;
        }
        if matches!(self.report.tool_version, Some(ToolVersion::Mismatch(_))) {
            return JobVerdict::SubmitVersionMismatch;
        }
        if !matches!(self.report.preparation, Preparation::Selected) {
            return JobVerdict::SubmitFailed;
        }
        JobVerdict::Succeeded
    }

    pub fn publish(
        &mut self,
        verdict: JobVerdict,
        cutoff: &mut dyn FnMut() -> bool,
        ready: &ReadyExecutionJob<'_>,
        cancel: &CancelState,
    ) {
        if verdict == JobVerdict::Succeeded {
            storage::crash::barrier("submit.before_publication");
            if let Err(error) = self.publish_inner(cutoff, ready, cancel) {
                self.report.publication = Publication::NotPublished {
                    reason: "io",
                    message: Some(error.to_string()),
                };
            }
        }
        if self.requested && !matches!(self.report.clipboard, Clipboard::Copied) {
            self.warnings.push(WireWarning {
                kind: WarningKind::Clipboard(self.report.clipboard.clone()),
                message: "clipboard copy did not succeed".into(),
            });
        }
    }

    fn publish_inner(
        &mut self,
        cutoff: &mut dyn FnMut() -> bool,
        ready: &ReadyExecutionJob<'_>,
        cancel: &CancelState,
    ) -> Result<(), Error> {
        let (id, time) = version_id()?;
        self.manifest.id = id;
        self.manifest.created_at = time;
        let staging = self.out.parent().expect("submit directory").join("version");
        let guard = WorkspaceGuard::leased(&ready.owner);
        guard.create_dir_all(&staging)?;
        let files = staging.join("files");
        fs::rename(&self.out, &files).map_err(|e| storage::StorageError::io(&self.out, e))?;
        self.report.path = Some(files);
        let bytes = self.manifest.render();
        let mut reservation = ready
            .budget
            .reserve(2 * bytes.len() as u64)
            .map_err(|e| Error::Workspace(e.to_string()))?;
        let path = staging.join("manifest.toml");
        let result = super::copy::write_exclusive(&path, &bytes);
        let actual = fs::symlink_metadata(&path).map_or(0, |m| m.len());
        reservation
            .commit(actual)
            .map_err(|e| Error::Internal(e.to_string()))?;
        result?;
        storage::sync_submission_tree(&guard, &staging)?;
        storage::crash::point("submit.version_staged");
        drop(guard);
        let lock = WorkspaceLock::new(&ready.workspace)?;
        let guard = match lock.acquire("submit-prep publication") {
            Ok(guard) => guard,
            Err(error) => {
                self.report.publication = Publication::NotPublished {
                    reason: if matches!(error.kind, storage::ErrorKind::Busy { .. }) {
                        "lock_busy"
                    } else {
                        "io"
                    },
                    message: Some(error.to_string()),
                };
                return Ok(());
            }
        };
        if cutoff() {
            self.report.publication = Publication::NotAttempted {
                reason: "cancelled",
            };
            return Ok(());
        }
        let current_path = guard.check_path(self.parent.join("current"))?;
        if let Err(error) = current(&current_path) {
            self.report.publication = Publication::NotPublished {
                reason: if matches!(read_current(&current_path), Record::TooNew { .. }) {
                    "current_too_new"
                } else {
                    "current_unreadable"
                },
                message: Some(error.to_string()),
            };
            return Ok(());
        }
        guard.create_dir_all(&self.parent)?;
        // The shared publisher owns the manifest, including collision retries.
        let manifest = std::mem::replace(
            &mut self.manifest,
            Manifest {
                id: String::new(),
                problem: String::new(),
                created_at: String::new(),
                language: String::new(),
                files: Vec::new(),
                stage: None,
            },
        );
        let mut outcome = match super::copy::publish_staged(
            &guard,
            &staging,
            &self.parent,
            manifest,
            Vec::new(),
            Some(&ready.budget),
        ) {
            Ok(outcome) => outcome,
            Err(failure) => {
                self.report.publication = Publication::NotPublished {
                    reason: failure.reason,
                    message: Some(failure.error.to_string()),
                };
                return Ok(());
            }
        };
        drop(guard);
        self.report.id = Some(outcome.manifest.id.clone());
        self.report.path = Some(outcome.path.clone());
        self.report.publication = Publication::Published {
            current: outcome.current,
        };
        for warning in outcome.warnings.drain(..) {
            self.warnings.push(WireWarning {
                kind: WarningKind::Durability {
                    artefact: "record",
                    detail: if warning.detail == "current_failed" {
                        "uncertain"
                    } else {
                        warning.detail
                    },
                },
                message: warning.message,
            });
        }
        if self.requested {
            self.report.clipboard = super::clipboard::copy(&outcome, &ready.workspace, cancel);
        }
        self.manifest = outcome.manifest;
        Ok(())
    }
}

fn read_bounded(path: &Path, cap: u64) -> std::io::Result<Vec<u8>> {
    let file = storage::stress_failures::open_regular(path)?;
    let mut bytes = Vec::new();
    file.take(cap + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(std::io::Error::other("file exceeds cap"));
    }
    Ok(bytes)
}

enum SelectionError {
    Invalid(&'static str, Option<String>),
    Io,
}

fn select(root: &Path, budget: &Arc<JobBudget>) -> Result<Vec<File>, SelectionError> {
    if !fs::symlink_metadata(root)
        .map_err(|_| SelectionError::Io)?
        .is_dir()
    {
        return Err(SelectionError::Invalid("not_regular", None));
    }
    let mut pending = vec![root.to_owned()];
    let mut paths = Vec::new();
    while let Some(directory) = pending.pop() {
        storage::checked_path(root, &directory, false).map_err(|_| SelectionError::Io)?;
        let entries = fs::read_dir(directory).map_err(|_| SelectionError::Io)?;
        for entry in entries {
            let entry = entry.map_err(|_| SelectionError::Io)?;
            let path = entry.path();
            let relative = path.strip_prefix(root).map_err(|_| SelectionError::Io)?;
            let name = relative
                .components()
                .map(|c| c.as_os_str().to_str())
                .collect::<Option<Vec<_>>>()
                .map(|c| c.join("/"));
            let kind = entry.file_type().map_err(|_| SelectionError::Io)?;
            if !kind.is_dir() && !kind.is_file() {
                return Err(SelectionError::Invalid("not_regular", name));
            }
            let Some(name) = name else {
                return Err(SelectionError::Invalid("name", None));
            };
            if name
                .split('/')
                .any(|c| crate::names::PortableComponent::new(c).is_err())
            {
                return Err(SelectionError::Invalid("name", Some(name)));
            }
            if kind.is_dir() {
                pending.push(path);
            } else {
                paths.push((name, path));
                if paths.len() > 256 {
                    return Err(SelectionError::Invalid("too_many", None));
                }
            }
        }
    }
    if paths.is_empty() {
        return Err(SelectionError::Invalid("empty", None));
    }
    paths.sort_by(|a, b| a.0.cmp(&b.0));
    let mut total = 0_u64;
    let mut files = Vec::new();
    for (name, path) in paths {
        storage::checked_path(root, &path, false).map_err(|_| SelectionError::Io)?;
        let mut file =
            storage::stress_failures::open_regular(&path).map_err(|_| SelectionError::Io)?;
        let bytes = file.metadata().map_err(|_| SelectionError::Io)?.len();
        total = total
            .checked_add(bytes)
            .ok_or(SelectionError::Invalid("too_large", Some(name.clone())))?;
        if total > 64 * 1024 * 1024 {
            return Err(SelectionError::Invalid("too_large", Some(name)));
        }
        let mut reservation = budget.reserve(bytes).map_err(|_| SelectionError::Io)?;
        reservation.commit(bytes).map_err(|_| SelectionError::Io)?;
        let mut hash = Sha256::new();
        let mut count = 0_u64;
        let mut buf = [0; 64 * 1024];
        loop {
            let n = file.read(&mut buf).map_err(|_| SelectionError::Io)?;
            if n == 0 {
                break;
            }
            count += n as u64;
            if count > bytes {
                return Err(SelectionError::Io);
            }
            hash.update(&buf[..n]);
        }
        if count != bytes {
            return Err(SelectionError::Io);
        }
        files.push(File {
            path: name,
            sha256: format!("{:x}", hash.finalize()),
            bytes,
        });
    }
    Ok(files)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn inputs_digest(files: &[File]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update((files.len() as u64).to_le_bytes());
    for file in files {
        for bytes in [file.path.as_bytes(), file.sha256.as_bytes()] {
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        }
        hash.update(file.bytes.to_le_bytes());
    }
    hash.finalize().into()
}
