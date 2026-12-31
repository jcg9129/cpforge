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

pub(crate) mod artifact;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod command;
mod external;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) use command::run;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[allow(clippy::too_many_arguments)] // Same entry point on unsupported execution platforms.
pub(super) fn run(
    _args: &crate::cli::SubmitArgs,
    _selected: &Selected,
    _target: &crate::config::TargetPlan,
    _submit: &SubmitPlan,
    _loaded: &crate::config::LoadedConfig,
    _stages: super::StagePreflight,
    _artifact: Option<artifact::Plan>,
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
        .join(selected.identity.name().as_str())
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
    pub(super) link: Option<PathBuf>,
    pub(super) probe_succeeded: bool,
    pub(super) infrastructure: bool,
    pub(super) cancelled: bool,
    pub(super) artifact: Option<artifact::Plan>,
    pub(super) sources: Vec<String>,
}

impl State {
    pub fn blocks(&self, stage: Stage) -> bool {
        if stage == Stage::SubmitProbe {
            return false;
        }
        if self.plan.version.is_some() && !self.probe_succeeded {
            return true;
        }
        stage != Stage::Submit && !matches!(self.report.preparation, Preparation::Selected)
    }

    pub fn observe(&mut self, execution: &ExecutionReport, budget: &Arc<JobBudget>) {
        if execution.plan.stage == Stage::Submit && execution.run.is_some() {
            self.report.path = self.out.is_dir().then(|| self.out.clone());
        }
        if matches!(
            execution.result.class,
            Some(RunClass::Infrastructure { .. })
        ) {
            self.infrastructure = true;
        }
        if execution.result.class == Some(RunClass::Cancelled) {
            self.cancelled = true;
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
                match select(&self.out, Some(budget), self.report.files_pattern.is_some()) {
                    Ok(files) => {
                        self.manifest.files = files;
                        if let Some(primary) = &tool.primary {
                            if !self.manifest.files.iter().any(|file| file.path == *primary) {
                                let missing = primary.clone();
                                self.invalid("submit_file_missing", Some(missing.into()));
                                return;
                            }
                        } else if let [file] = self.manifest.files.as_slice() {
                            tool.primary = Some(file.path.clone());
                        }
                        if self.artifact.is_some() {
                            let provided: Vec<_> = tool
                                .inputs
                                .iter()
                                .filter(|f| !tool.solutions.iter().any(|s| equivalent(s, &f.path)))
                                .map(|f| f.path.clone())
                                .collect();
                            if let Some(file) = self
                                .manifest
                                .files
                                .iter()
                                .find(|f| provided.iter().any(|p| equivalent(p, &f.path)))
                            {
                                let path = file.path.clone();
                                self.invalid("provided_collision", Some(path.into()));
                                return;
                            }
                            if let Some(source) = self.sources.iter().find(|s| {
                                !provided.iter().any(|p| equivalent(p, s))
                                    && !self.manifest.files.iter().any(|f| equivalent(&f.path, s))
                            }) {
                                let path = source.clone();
                                self.invalid("source_missing", Some(path.into()));
                                return;
                            }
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

    fn invalid(&mut self, reason: &'static str, path: Option<PathBuf>) {
        self.report.preparation = Preparation::ArtifactInvalid { reason, path };
    }

    pub fn verdict(&self, ordinary: JobVerdict) -> JobVerdict {
        if ordinary == JobVerdict::InternalError {
            return ordinary;
        }
        if ordinary == JobVerdict::Infrastructure || self.infrastructure {
            return JobVerdict::Infrastructure;
        }
        if ordinary == JobVerdict::Cancelled || self.cancelled {
            return JobVerdict::Cancelled;
        }
        if matches!(self.report.tool_version, Some(ToolVersion::Mismatch(_))) {
            return JobVerdict::SubmitVersionMismatch;
        }
        if !matches!(self.report.preparation, Preparation::Selected) {
            return JobVerdict::SubmitFailed;
        }
        if self.artifact.is_some() {
            ordinary
        } else {
            JobVerdict::Succeeded
        }
    }

    /// Lazily create D only after successful selection and before its first run.
    /// Preserve setup errors for the first artifact-test execution.
    pub fn prepare_external(&mut self, ready: &ReadyExecutionJob<'_>) -> Option<i32> {
        let artifact = self.artifact.as_mut()?;
        let tool = self.manifest.stage.as_ref().expect("stage manifest");
        let mut copies = Vec::new();
        for file in &tool.inputs {
            if !tool.solutions.iter().any(|s| equivalent(s, &file.path)) {
                copies.push((
                    super::records::relative(&ready.dir.join("inputs").join("src"), &file.path),
                    file,
                ));
            }
        }
        for file in &self.manifest.files {
            copies.push((super::records::relative(&self.out, &file.path), file));
        }
        let files: Vec<_> = copies
            .iter()
            .map(|(path, file)| (path.as_path(), *file))
            .collect();
        match artifact
            .external
            .prepare(&ready.dir, ready.id.as_str(), &files, &ready.budget)
        {
            Err(error) => {
                self.infrastructure = true;
                Some(error.raw_os_error().unwrap_or(0))
            }
            Ok(()) => None,
        }
    }

    pub fn remove_external(&mut self, ready: &ReadyExecutionJob<'_>) {
        let Some(artifact) = self.artifact.as_mut() else {
            return;
        };
        let removed = artifact
            .external
            .remove(&ready.dir, ready.id.as_str(), &ready.budget);
        if artifact.external.created {
            self.report.external_dir = Some((
                artifact.external.path.clone(),
                if removed.is_ok() {
                    "removed"
                } else {
                    "leftover"
                },
            ));
        }
        if let Err(error) = removed {
            self.warnings.push(WireWarning {
                kind: WarningKind::SubmitTestDir,
                message: format!("external test directory left over: {error}"),
            });
        }
    }

    pub fn test_evidence(
        &mut self,
        verdict: JobVerdict,
        tests: usize,
        score: Option<&crate::report::AggregateScore>,
    ) {
        let full = matches!(
            score,
            Some(crate::report::AggregateScore::Points { full: true, .. })
        );
        let eligible = verdict == JobVerdict::Passed || verdict == JobVerdict::Scored && full;
        self.report.tested = self.artifact.is_some() && eligible;
        if self.report.tested {
            self.manifest.stage.as_mut().expect("stage manifest").test =
                Some(super::records::ArtifactTest {
                    verdict: verdict.wire_token(),
                    tests: tests as u32,
                    score: match score {
                        Some(crate::report::AggregateScore::Points { value, .. }) => {
                            Some(value.to_string())
                        }
                        _ => None,
                    },
                });
        }
    }

    pub async fn publish(
        &mut self,
        verdict: JobVerdict,
        cutoff: &mut dyn FnMut() -> bool,
        ready: &ReadyExecutionJob<'_>,
        cancel: &CancelState,
    ) {
        if verdict == JobVerdict::Succeeded || self.report.tested {
            storage::crash::barrier("submit.before_publication");
            if let Err(error) = self.publish_inner(cutoff, ready, cancel).await {
                self.report.publication = Publication::NotPublished {
                    reason: "io",
                    message: Some(error.to_string()),
                };
            }
        }
        self.report.path = self.report.path.take().filter(|path| path.exists());
        if self.requested && !matches!(self.report.clipboard, Clipboard::Copied) {
            self.warnings.push(WireWarning {
                kind: WarningKind::Clipboard(self.report.clipboard.clone()),
                message: self.report.clipboard.warning(),
            });
        }
    }

    async fn publish_inner(
        &mut self,
        cutoff: &mut dyn FnMut() -> bool,
        ready: &ReadyExecutionJob<'_>,
        cancel: &CancelState,
    ) -> Result<(), Error> {
        // The test consumed a copy. The source tree can have been changed by
        // the artifact itself; publish only the complete selected byte set.
        let unchanged =
            select(&self.out, None, self.report.files_pattern.is_some()).is_ok_and(|files| {
                files.len() == self.manifest.files.len()
                    && files
                        .iter()
                        .zip(&self.manifest.files)
                        .all(|(actual, expected)| {
                            actual.path == expected.path
                                && actual.bytes == expected.bytes
                                && actual.sha256 == expected.sha256
                        })
            });
        if !unchanged {
            self.report.publication = Publication::NotPublished {
                reason: "io",
                message: Some("submission output changed after selection".into()),
            };
            return Ok(());
        }
        let (id, time) = version_id()?;
        self.manifest.id = id;
        self.manifest.created_at = time;
        let staging = self.out.parent().expect("submit directory").join("version");
        let guard = WorkspaceGuard::leased(&ready.owner);
        guard.create_dir_all(&staging)?;
        let files = guard.check_path(staging.join("files"))?;
        guard.check_path(&self.out)?;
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
                files_pattern: None,
                mapping: Vec::new(),
                mapping_cap: 64 * 1024 * 1024,
                id: String::new(),
                problem: String::new(),
                created_at: String::new(),
                language: String::new(),
                files: Vec::new(),
                stage: None,
            },
        );
        // Storage §4.3 confines workspace directory publication to root
        // staging. Keep the completed version in the leased job until this
        // locked handoff; a failed publish returns it there for inspection.
        let staging_parent = guard.create_dir_all(Path::new(".cpforge").join("staging"))?;
        let source = guard.check_path(staging_parent.join(format!("submit-{}", manifest.id)))?;
        guard.check_path(&staging)?;
        // Exclusively reserve the destination, then replace only this empty
        // directory on the supported execution platforms (Linux and macOS).
        fs::create_dir(&source).map_err(|e| storage::StorageError::io(&source, e))?;
        if let Err(error) = fs::rename(&staging, &source) {
            let _ = fs::remove_dir(&source);
            return Err(storage::StorageError::io(&staging, error).into());
        }
        self.report.path = Some(source.join("files"));
        storage::crash::barrier("submit.publication_staged");
        storage::crash::point("submit.publication_staged");
        let published = super::copy::publish_staged(
            &guard,
            &source,
            &self.parent,
            manifest,
            Vec::new(),
            Some(&ready.budget),
        );
        if published.is_err()
            && guard.check_path(&source).is_ok()
            && guard.check_path(&staging).is_ok()
            && fs::rename(&source, &staging).is_ok()
        {
            self.report.path = Some(staging.join("files"));
        }
        // On a failed rollback the source stays in root staging, and the
        // report retains its existing path for inspection and recovery.
        let mut outcome = match published {
            Ok(outcome) => outcome,
            Err(failure) => {
                self.report.publication = Publication::NotPublished {
                    reason: failure.reason,
                    message: Some(failure.error.to_string()),
                };
                return Ok(());
            }
        };
        if let Some(problem) = &self.link {
            super::link::update(&guard, problem, &mut outcome);
        }
        drop(guard);
        self.report.id = Some(outcome.manifest.id.clone());
        self.report.path = Some(outcome.path.clone());
        self.report.publication = Publication::Published {
            current: outcome.current,
        };
        for warning in outcome.warnings.drain(..) {
            self.warnings.push(WireWarning {
                kind: if warning.kind == "submit_link" {
                    WarningKind::SubmitLink
                } else {
                    WarningKind::Durability {
                        artefact: "record",
                        detail: if warning.detail == "current_failed" {
                            "uncertain"
                        } else {
                            warning.detail
                        },
                    }
                },
                message: warning.message,
            });
        }
        if self.requested {
            storage::crash::clipboard_trace("clipboard.ready");
            storage::crash::stderr_barrier("submit.clipboard");
            self.report.clipboard =
                super::clipboard::copy(&outcome, &ready.workspace, cancel).await;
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
    Invalid(&'static str, Option<PathBuf>),
    Io,
}

fn select(
    root: &Path,
    budget: Option<&Arc<JobBudget>>,
    files_target: bool,
) -> Result<Vec<File>, SelectionError> {
    let metadata = fs::symlink_metadata(root).map_err(|_| SelectionError::Io)?;
    if !metadata.is_dir() || storage::is_link(&metadata) {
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
            let kind = entry.file_type().map_err(|_| SelectionError::Io)?;
            if !kind.is_dir() && !kind.is_file() {
                return Err(SelectionError::Invalid(
                    "not_regular",
                    Some(relative.into()),
                ));
            }
            let Some(name) = relative.to_str() else {
                return Err(SelectionError::Invalid("name", Some(relative.into())));
            };
            if relative
                .components()
                .any(|c| crate::names::PortableComponent::from_os_str(c.as_os_str()).is_err())
            {
                return Err(SelectionError::Invalid("name", Some(relative.into())));
            }
            let name = Path::new(name)
                .components()
                .map(|c| c.as_os_str().to_str().expect("UTF-8 relative path"))
                .collect::<Vec<_>>()
                .join("/");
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
        total = total.checked_add(bytes).ok_or(SelectionError::Invalid(
            "too_large",
            Some(name.clone().into()),
        ))?;
        if (files_target && bytes > 64 * 1024 * 1024)
            || total
                > if files_target {
                    256 * 1024 * 1024
                } else {
                    64 * 1024 * 1024
                }
        {
            return Err(SelectionError::Invalid("too_large", Some(name.into())));
        }
        if let Some(budget) = budget {
            let mut reservation = budget.reserve(bytes).map_err(|_| SelectionError::Io)?;
            reservation.commit(bytes).map_err(|_| SelectionError::Io)?;
        }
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

fn equivalent(a: &str, b: &str) -> bool {
    if cfg!(target_os = "linux") {
        a == b
    } else {
        a.eq_ignore_ascii_case(b)
    }
}
