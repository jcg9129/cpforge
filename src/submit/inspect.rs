//! Read-only staleness and conservative submission maintenance.
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::records::{read_current, read_manifest, relative, valid_id};
use crate::config::TargetPlan;
use crate::storage::{self, Record, WorkspaceGuard};

#[derive(Debug, Default)]
pub(crate) struct Status {
    pub state: &'static str,
    pub id: Option<String>,
    pub mode: Option<String>,
    pub tested: Option<bool>,
}
impl Status {
    pub(crate) fn none() -> Self {
        Self {
            state: "none",
            ..Self::default()
        }
    }
}

pub(crate) fn status(
    root: &Path,
    problem: &Path,
    identity: &str,
    target: Option<&TargetPlan>,
    diagnostics: &mut Vec<String>,
) -> Status {
    let mut result = Status {
        state: "unknown",
        ..Status::default()
    };
    let check = || -> Result<Option<super::records::Stored>, String> {
        let parent = root
            .join(".cpforge")
            .join("submit")
            .join(problem.file_name().expect("problem name"));
        let path = storage::checked_path(root, &parent.join("current"), false)
            .map_err(|e| e.to_string())?;
        let id = match read_current(&path) {
            Record::Missing => return Ok(None),
            record => crate::selection::record_result(record)?,
        };
        let directory =
            storage::checked_path(root, &parent.join(id), false).map_err(|e| e.to_string())?;
        storage::checked_path(root, &directory.join("manifest.toml"), false)
            .map_err(|e| e.to_string())?;
        let manifest = crate::selection::record_result(read_manifest(&directory))
            .map_err(|e| format!("dangling current: {e}"))?;
        Ok(Some(manifest))
    };
    let manifest = match check() {
        Ok(None) => return Status::none(),
        Ok(Some(manifest)) => manifest,
        Err(error) => {
            diagnostics.push(format!("submission: {error}"));
            return result;
        }
    };
    result.id = Some(manifest.id);
    result.mode = Some(manifest.mode.clone());
    result.tested = Some(manifest.tested);
    if manifest.problem != identity {
        diagnostics.push("submission: problem identity mismatch".into());
        return result;
    }
    let Some(target) = target else {
        diagnostics.push("submission: configuration cannot be loaded".into());
        return result;
    };
    if let Some(pattern) = &target.output_only {
        let observed = (|| -> Result<Option<[u8; 32]>, String> {
            let store = crate::tests_store::TestStore::new(problem.to_owned());
            let catalog = store.catalog()?;
            let mapping = storage::outputs::mapping(target, &catalog).map_err(|e| e.to_string())?;
            storage::outputs::preflight(problem, &mapping, &catalog, target.run.stdout.bytes.value)
                .map_err(|e| e.to_string())?;
            let outputs = storage::outputs::capture(
                problem,
                &mapping,
                target.run.stdout.bytes.value,
                None,
                None,
            );
            Ok(storage::outputs::fingerprint(
                pattern,
                target.run.stdout.bytes.value,
                &outputs,
            ))
        })();
        match observed {
            Ok(Some(hash))
                if manifest.files_pattern.as_ref() == Some(pattern)
                    && manifest.mapping_hash.as_deref()
                        == Some(super::copy::digest_hex(&hash).as_str()) =>
            {
                result.state = "current"
            }
            Ok(_) => {
                result.state = "stale";
                diagnostics.push("submission: output files changed".into());
            }
            Err(error) => diagnostics.push(format!("submission: {error}")),
        }
        return result;
    }
    let paths: Vec<_> = if manifest.mode == "source_copy" {
        target.solution_files.iter().collect()
    } else {
        target.captured_files().collect()
    };
    let names: Vec<_> = paths
        .iter()
        .map(|p| p.value.components().join("/"))
        .collect();
    let solution_names: Vec<_> = target
        .solution_files
        .iter()
        .map(|p| p.value.components().join("/"))
        .collect();
    if manifest.mode == "stage" && solution_names != manifest.solutions {
        result.state = "stale";
        diagnostics.push("submission: solution_files changed".into());
        return result;
    }
    if names.len() != manifest.inputs.len()
        || names
            .iter()
            .zip(&manifest.inputs)
            .any(|(name, file)| *name != file.path)
    {
        result.state = "stale";
        diagnostics.push("submission: input file list changed".into());
        return result;
    }
    for file in &manifest.inputs {
        let path = relative(problem, &file.path);
        let hash = || -> Result<String, io::Error> {
            storage::checked_path(problem, &path, false).map_err(|error| match error {
                storage::StorageError {
                    kind: storage::ErrorKind::Io { source, .. },
                    ..
                } => source,
                error => io::Error::other(error),
            })?;
            let mut file = storage::stress_failures::open_regular(&path)?;
            let mut hash = Sha256::new();
            let mut buf = [0; 64 * 1024];
            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hash.update(&buf[..n]);
            }
            Ok(format!("{:x}", hash.finalize()))
        };
        match hash() {
            Ok(hash) if hash == file.sha256 => {}
            Ok(_) => {
                result.state = "stale";
                diagnostics.push(format!("submission: {} changed", file.path));
                return result;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                result.state = "stale";
                diagnostics.push(format!("submission: {} missing", file.path));
                return result;
            }
            Err(error) => {
                diagnostics.push(format!("submission: {}: {error}", file.path));
                return result;
            }
        }
    }
    result.state = "current";
    result
}

pub(crate) fn inspect(
    guard: &WorkspaceGuard<'_>,
    clean: Option<bool>,
) -> (String, Vec<PathBuf>, bool) {
    let mut output = String::new();
    let mut reclaim = Vec::new();
    let mut partial = false;
    #[cfg(feature = "storage-test-hooks")]
    let mut fault_used = false;
    let root = guard.root().join(".cpforge").join("submit");
    for parent in entries(guard, &root, &mut output) {
        if !fs::symlink_metadata(&parent).is_ok_and(|m| m.is_dir() && !storage::is_link(&m)) {
            note(&mut output, &parent, "unexpected entry; kept");
            continue;
        }
        let problem = guard
            .root()
            .join("problems")
            .join(parent.file_name().expect("submission parent"));
        let identity = crate::selection::record_result(storage::read_user_record(
            problem.join("problem.toml"),
            1,
            crate::selection::problem_identity,
        ));
        if clean.is_none() && identity.is_err() {
            note(&mut output, &parent, "orphan submission tree");
        }
        let current_path = parent.join("current");
        let current = match guard.check_path(&current_path) {
            Ok(_) => read_current(&current_path),
            Err(error) => Record::Unreadable(io::Error::other(error)),
        };
        let reference = match current {
            Record::Missing => Some(None),
            Record::Valid(id) => {
                let dir = parent.join(&id);
                let valid = guard.check_path(dir.join("manifest.toml")).is_ok()
                    && matches!(read_manifest(&dir), Record::Valid(_));
                if valid {
                    Some(Some(id))
                } else {
                    note(&mut output, &current_path, "dangling current; kept");
                    None
                }
            }
            record => {
                note(
                    &mut output,
                    &current_path,
                    &crate::selection::record_result(record).unwrap_err(),
                );
                None
            }
        };
        for path in entries(guard, &parent, &mut output) {
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name == "current" || storage::exact_temp_name(name) {
                continue;
            }
            if name.strip_prefix(".reclaim-").is_some_and(valid_id) {
                continue;
            }
            if !valid_id(name) {
                note(&mut output, &path, "unexpected entry; kept");
                continue;
            }
            if guard.check_path(path.join("manifest.toml")).is_err() {
                note(&mut output, &path, "unreadable manifest path; kept");
                continue;
            }
            let manifest = read_manifest(&path);
            if let Some(apply) = clean {
                if matches!(manifest, Record::TooNew { .. }) {
                    note(&mut output, &path, "needs a newer cpf; kept");
                    continue;
                }
                if reference
                    .as_ref()
                    .is_none_or(|id| id.as_deref() == Some(name))
                {
                    continue;
                }
                if apply {
                    let target = parent.join(format!(".reclaim-{name}"));
                    #[cfg(feature = "storage-test-hooks")]
                    let fault = std::env::var("CPF_STORAGE_SUBMIT_FAULT").as_deref() == Ok("clean")
                        && !fault_used;
                    #[cfg(feature = "storage-test-hooks")]
                    {
                        fault_used |= fault;
                    }
                    #[cfg(not(feature = "storage-test-hooks"))]
                    let fault = false;
                    let renamed = if fault {
                        Err(storage::StorageError::io(
                            &path,
                            io::Error::other("injected rename failure"),
                        ))
                    } else {
                        storage::prune::rename(guard, &path, &target)
                    };
                    match renamed {
                        Ok(()) => {
                            storage::crash::point("submit_clean.renamed");
                            reclaim.push(target);
                        }
                        Err(error) => {
                            partial = true;
                            note(&mut output, &path, &format!("not removed: {error}"));
                        }
                    }
                } else {
                    note(&mut output, &path, "would remove");
                }
            } else {
                match manifest {
                    Record::Valid(manifest) => {
                        if identity.as_ref().is_ok_and(|id| *id != manifest.problem) {
                            note(&mut output, &path, "manifest problem identity mismatch");
                        }
                        for file in manifest.files {
                            let file_path = relative(&path.join("files"), &file.path);
                            let healthy = guard.check_path(&file_path).is_ok()
                                && fs::symlink_metadata(&file_path).is_ok_and(|m| {
                                    !storage::is_link(&m) && m.is_file() && m.len() == file.bytes
                                });
                            if !healthy {
                                note(
                                    &mut output,
                                    &file_path,
                                    "missing file, not regular, or size mismatch",
                                );
                            }
                        }
                    }
                    other => note(
                        &mut output,
                        &path,
                        &crate::selection::record_result(other).unwrap_err(),
                    ),
                }
            }
        }
    }
    (output, reclaim, partial)
}

fn entries(guard: &WorkspaceGuard<'_>, path: &Path, output: &mut String) -> Vec<PathBuf> {
    if let Err(error) = guard.check_path(path) {
        note(output, path, &error.to_string());
        return Vec::new();
    }
    match fs::read_dir(path) {
        Ok(entries) => {
            let mut paths = Vec::new();
            for entry in entries {
                match entry {
                    Ok(entry) => paths.push(entry.path()),
                    Err(e) => note(output, path, &e.to_string()),
                }
            }
            paths.sort();
            paths
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => {
            note(output, path, &error.to_string());
            Vec::new()
        }
    }
}
fn note(output: &mut String, path: &Path, message: &str) {
    let _ = writeln!(output, "{}: {message}", path.display());
}
