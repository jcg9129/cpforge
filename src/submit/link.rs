//! Optional convenience links; the immutable version and current record remain authoritative.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::storage::{self, WorkspaceGuard};

fn managed_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name == "submit"
                || name
                    .strip_prefix("submit.")
                    .is_some_and(|ext| !ext.is_empty())
        })
}

/// Regular files with these names remain user files, including on conflict.
pub(crate) fn managed(path: &Path) -> bool {
    managed_name(path)
        && fs::symlink_metadata(path).is_ok_and(|metadata| storage::is_link(&metadata))
}

fn name(primary: Option<&str>) -> PathBuf {
    let mut name = PathBuf::from("submit");
    if let Some(ext) = primary.and_then(|primary| Path::new(primary).extension()) {
        name.set_extension(ext);
    }
    name
}

pub(super) fn update(
    guard: &WorkspaceGuard<'_>,
    problem: &Path,
    outcome: &mut super::copy::Outcome,
) {
    if !outcome.current {
        return;
    }
    if let Err(error) = point(guard, problem, &outcome.path, outcome.manifest.primary()) {
        outcome.warnings.push(super::copy::Warning {
            kind: "submit_link",
            detail: "",
            message: format!("submission link: {error}"),
            paths: 0,
            first: None,
        });
    }
}

#[cfg(unix)]
fn point(
    guard: &WorkspaceGuard<'_>,
    problem: &Path,
    target: &Path,
    primary: Option<&str>,
) -> Result<(), String> {
    let problem = guard
        .check_path(problem)
        .map_err(|error| error.to_string())?;
    let relative = problem
        .strip_prefix(guard.root())
        .map_err(|error| error.to_string())?;
    let path = problem.join(name(primary));
    let mut link = PathBuf::new();
    for _ in relative.components() {
        link.push("..");
    }
    link.push(
        target
            .strip_prefix(guard.root())
            .map_err(|error| error.to_string())?,
    );
    let temporary = loop {
        let id = storage::job::JobId::generate(std::time::SystemTime::now())
            .map_err(|error| error.to_string())?;
        let temporary = problem.join(format!(".cpf-submit-{}", id.as_str()));
        match std::os::unix::fs::symlink(&link, &temporary) {
            Ok(()) => break temporary,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    };
    let result = crate::active_link::install(&temporary, &path);
    if result.is_err() {
        if fs::symlink_metadata(&temporary).is_ok_and(|metadata| storage::is_link(&metadata)) {
            let _ = fs::remove_file(&temporary);
        }
        return result;
    }
    // Remove former extension links only after the new link is installed.
    // If installation fails, clean protects the old link's referenced version.
    for entry in fs::read_dir(&problem).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.path() != path && managed(&entry.path()) {
            remove_former(&problem, &entry.path())?;
        }
    }
    storage::sync_retirement(&problem).map_err(|error| error.to_string())
}

/// Moves a former link aside before deleting it, so an entry replaced by a
/// regular file after the check is restored instead of deleted.
#[cfg(unix)]
fn remove_former(problem: &Path, former: &Path) -> Result<(), String> {
    let aside = loop {
        let id = storage::job::JobId::generate(std::time::SystemTime::now())
            .map_err(|error| error.to_string())?;
        let aside = problem.join(format!(".cpf-submit-old-{}", id.as_str()));
        match storage::rename_noclobber(former, &aside) {
            Ok(()) => break aside,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("{}: {error}", former.display())),
        }
    };
    if fs::symlink_metadata(&aside).is_ok_and(|metadata| storage::is_link(&metadata)) {
        return fs::remove_file(&aside).map_err(|error| format!("{}: {error}", aside.display()));
    }
    storage::rename_noclobber(&aside, former).map_err(|error| {
        format!(
            "{} is not a link cpf manages; kept as {}: {error}",
            former.display(),
            aside.display()
        )
    })
}

#[cfg(not(unix))]
fn point(
    _guard: &WorkspaceGuard<'_>,
    _problem: &Path,
    _target: &Path,
    _primary: Option<&str>,
) -> Result<(), String> {
    Err("links are not supported on Windows".into())
}

/// Links are omitted from archive payloads and removed from the retired directory.
/// Restore consequently restores user sources without a dangling convenience link.
pub(crate) fn retire(problem: &Path) -> io::Result<()> {
    for entry in fs::read_dir(problem)? {
        let entry = entry?;
        if managed(&entry.path()) {
            fs::remove_file(entry.path())?;
        }
    }
    storage::sync_retirement(problem)
}

pub(crate) fn referenced(problem: &Path, versions: &Path) -> io::Result<Vec<String>> {
    let mut referenced = Vec::new();
    for entry in fs::read_dir(problem)? {
        let entry = entry?;
        let path = entry.path();
        if !managed_name(&path) || !storage::is_link(&fs::symlink_metadata(&path)?) {
            continue;
        }
        // If a link cannot be resolved, cleanup cannot prove any version is
        // unreferenced. Its caller conservatively keeps this problem's versions.
        let target = storage::paths::plain(&fs::canonicalize(&path)?);
        if let Some(version) = target
            .strip_prefix(versions)
            .ok()
            .and_then(|relative| relative.components().next())
            .and_then(|component| component.as_os_str().to_str())
            .filter(|version| super::valid_id(version))
        {
            referenced.push(version.to_owned());
        }
    }
    Ok(referenced)
}

pub(crate) fn fsck(
    guard: &WorkspaceGuard<'_>,
    apply: bool,
    config_path: Option<PathBuf>,
) -> String {
    use std::fmt::Write;
    let mut output = String::new();
    let Ok((problems, _)) = crate::organisation_read::problems(guard.root()) else {
        return output;
    };
    for problem in problems {
        let problem = problem.selected;
        let loaded = crate::config::load_config(&crate::workspace_files::request(
            guard.root(),
            guard.root(),
            &problem.dir,
            config_path.clone(),
        ));
        if !loaded
            .submit_settings()
            .is_ok_and(|settings| settings.link.value)
        {
            continue;
        }
        let selected = crate::selection::Selected {
            root: guard.root().to_owned(),
            dir: problem.dir.clone(),
            identity: problem.identity,
            source: crate::selection::Source::Flag,
        };
        let target = match super::inspect::current_path(&selected) {
            Ok(target) => target,
            Err(error) => {
                // No submission yet is normal, but existing unusable references
                // are already diagnosed by submission inspection.
                let current = guard
                    .root()
                    .join(".cpforge/submit")
                    .join(selected.identity.name().as_str())
                    .join("current");
                if current.exists() {
                    let _ = writeln!(output, "submission link: {error}; kept");
                }
                continue;
            }
        };
        let version = guard
            .root()
            .join(".cpforge/submit")
            .join(selected.identity.name().as_str());
        let id = match super::records::read_current(&version.join("current")) {
            storage::Record::Valid(id) => id,
            _ => continue,
        };
        let manifest = match super::records::read_manifest(&version.join(id)) {
            storage::Record::Valid(manifest) => manifest,
            _ => continue,
        };
        let path = problem.dir.join(name(manifest.primary.as_deref()));
        let expected = fs::canonicalize(&target).ok();
        let healthy = managed(&path)
            && fs::read_link(&path).is_ok_and(|link| link.is_relative())
            && fs::canonicalize(&path)
                .ok()
                .zip(expected)
                .is_some_and(|(a, b)| a == b);
        let label = path.strip_prefix(guard.root()).unwrap_or(&path).display();
        if healthy {
            let _ = writeln!(output, "{label}: submission link valid");
        } else if apply {
            match point(guard, &problem.dir, &target, manifest.primary.as_deref()) {
                Ok(()) => {
                    let _ = writeln!(output, "{label}: submission link repaired");
                }
                Err(error) => {
                    let _ = writeln!(output, "{label}: submission link: {error}; kept");
                }
            }
        } else {
            let _ = writeln!(
                output,
                "{label}: submission link missing or incorrect; use cpf fsck --apply"
            );
        }
    }
    output
}
