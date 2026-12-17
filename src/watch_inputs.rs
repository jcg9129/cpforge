//! Watch declarations from the same plans, catalog selection and role inputs
//! that read-only status fingerprints. No untracked-file discovery.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::config::{self, DiscoveryOptions, TypedValue};
use crate::error::Error;
use crate::storage::{self, Record, facts};
use crate::tests_store::{Answer, TestStore};

#[derive(Debug)]
pub(crate) struct WatchSet {
    pub paths: BTreeSet<PathBuf>,
    pub exclude: Vec<PathBuf>,
    pub complete: bool,
}

pub(crate) fn load(
    root: &Path,
    cwd: &Path,
    problem: &crate::selection::Problem,
    profile: Option<String>,
    config_path: Option<PathBuf>,
) -> Result<WatchSet, Error> {
    load_with_reader(
        root,
        cwd,
        problem,
        profile,
        config_path,
        crate::report::wire::read::read_job_report,
    )
}

/// UI reads use the same derivation, with the UI's smaller report-read budget.
#[cfg(feature = "ui")]
pub(crate) fn load_ui(
    root: &Path,
    cwd: &Path,
    problem: &crate::selection::Problem,
    config_path: Option<PathBuf>,
) -> Result<WatchSet, Error> {
    let mut read_error = None;
    let result = load_with_reader(root, cwd, problem, None, config_path, |path| {
        let bytes = match storage::read_record_bytes(path) {
            storage::RecordBytes::Present(bytes) => bytes,
            other => {
                let error = match other {
                    storage::RecordBytes::Missing => "missing report.json".into(),
                    storage::RecordBytes::TooLarge => "watch selection report exceeds 1 MiB".into(),
                    storage::RecordBytes::Unreadable(error) => error.to_string(),
                    storage::RecordBytes::Present(_) => unreachable!(),
                };
                // A read failure cannot silently broaden the CLI's watch set.
                read_error = Some(error.clone());
                return Err(error);
            }
        };
        let value = crate::report::wire::read::read_json(&bytes).map_err(|e| e.to_string())?;
        crate::report::wire::read::validate_job_source(&value, bytes.len())
            .map_err(|e| e.0.to_owned())?;
        Ok(value)
    });
    if let Some(error) = read_error {
        return Err(Error::Workspace(error));
    }
    result
}

fn load_with_reader(
    root: &Path,
    cwd: &Path,
    problem: &crate::selection::Problem,
    profile: Option<String>,
    config_path: Option<PathBuf>,
    read_report: impl FnOnce(&Path) -> Result<serde_json::Value, String>,
) -> Result<WatchSet, Error> {
    let mut request = crate::workspace_files::request(root, cwd, &problem.dir, config_path);
    request.profile = profile;
    let options = DiscoveryOptions {
        config_override: request.config_path.clone(),
        workspace_root: request.workspace_root.clone(),
        problem_file: request.problem_file.clone(),
        current_dir: Some(cwd.into()),
    };
    let sources = config::discover(&request.environment, request.platform, &options)
        .map_err(|e| Error::Config(e.to_string()))?;
    let mut paths: BTreeSet<_> = sources.into_iter().map(|source| source.file).collect();
    let store = TestStore::new(problem.dir.clone());
    paths.insert(store.catalog_path());
    let loaded = config::load_config(&request);
    let mut exclude = vec![root.join(".cpforge")];
    if let Some(TypedValue::Path(path)) = loaded
        .merged()
        .at(&["http", "cache_dir"])
        .and_then(|node| node.typed.as_ref())
    {
        exclude.push(path.clone());
    }
    let mut complete = true;
    if let Ok(target) = loaded.target() {
        // CapturedSource::from_target also drives current_source_files in status.
        paths.extend(
            storage::inputs::CapturedSource::from_target(&target)
                .into_iter()
                .map(|file| {
                    file.problem_path
                        .components()
                        .iter()
                        .fold(problem.dir.clone(), |path, component| path.join(component))
                }),
        );
        if let Ok(catalog) = store.catalog() {
            for entry in crate::status::fingerprint_tests(&catalog) {
                paths.insert(problem.dir.join(crate::status::relative(&entry.input)?));
                if let Answer::Named(path) = &entry.answer {
                    paths.insert(problem.dir.join(crate::status::relative(path)?));
                }
            }
            if target.output_only.is_some() {
                paths.extend(
                    storage::outputs::mapping(&target, &catalog)?
                        .into_iter()
                        .map(|(_, path)| storage::outputs::relative(&problem.dir, &path)),
                );
            }
        } else {
            complete = false;
        }
    } else {
        complete = false;
    }
    if let Ok(Some(check)) = loaded.judging() {
        let path = facts::fact_path(
            problem.identity.name(),
            &crate::names::Identifier::new(facts::SOLUTION_TARGET).expect("target id"),
        );
        let fact = match storage::checked_path(root, &path, false).map(facts::read_fact) {
            Ok(Record::Valid(fact)) => Some(fact),
            _ => None,
        };
        let check = crate::status::fingerprint_check_with_reader(
            check,
            fact.as_ref(),
            root,
            &problem.identity.to_string(),
            read_report,
        )
        .unwrap_or_else(|_| check.clone());
        // The current judge fingerprint uses precisely these declarations and
        // RoleSpec::captured_paths, including support, assets and prebuilt roles.
        for (_, spec) in storage::inputs::roles::declarations(&check) {
            for path in spec.captured_paths() {
                paths.insert(storage::outputs::relative(&problem.dir, &path.value));
            }
        }
    }
    Ok(WatchSet {
        paths,
        exclude,
        complete,
    })
}

#[cfg(test)]
mod tests;
