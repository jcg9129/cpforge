//! The optional workspace editing link. Real problem paths remain authoritative.
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::storage::{self, Record, WorkspaceGuard};

pub(crate) fn valid(text: &str) -> bool {
    if text.is_empty() || text.contains(['\\', '\0']) {
        return false;
    }
    let bytes = text.as_bytes();
    if bytes.get(1) == Some(&b':') && bytes[0].is_ascii_alphabetic() {
        return false; // drive prefix
    }
    if text.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return false;
    }
    // cpf walks these trees and refuses links in them.
    let first = text.split('/').next().unwrap_or_default();
    ![".cpforge", "problems", "contests"]
        .iter()
        .any(|reserved| first.eq_ignore_ascii_case(reserved))
}

/// Read only the workspace key: unrelated target or hook errors must not stop
/// housekeeping after a selection or retirement has committed.
pub(crate) fn configured(root: &Path) -> Option<PathBuf> {
    let path = storage::checked_path(root, Path::new("cpforge.toml"), false).ok()?;
    match storage::read_user_record(path, 1, |doc| {
        Ok::<_, String>(
            doc.get("workspace")
                .and_then(|w| w.get("active"))
                .and_then(toml_edit::Item::as_str)
                .filter(|s| valid(s))
                .map(|s| s.split('/').collect::<PathBuf>()),
        )
    }) {
        Record::Valid(path) => path,
        _ => None,
    }
}

fn entry(root: &Path, relative: &Path) -> Result<PathBuf, String> {
    // Check ancestors without following the final entry, which may be a link.
    let parent = relative.parent().unwrap_or(Path::new(""));
    let parent = storage::checked_path(root, parent, false).map_err(|e| e.to_string())?;
    Ok(parent.join(relative.file_name().expect("validated active path")))
}

fn label(path: &Path) -> String {
    path.components()
        .map(|part| {
            part.as_os_str()
                .to_string_lossy()
                .escape_debug()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn unlink(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => storage::sync_retirement(path.parent().expect("active parent"))
            .map_err(|e| e.to_string()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn replaceable(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(m) if storage::is_link(&m) => Ok(()),
        Ok(_) => Err(format!(
            "{} is not a link cpf manages; kept",
            path.display()
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

#[cfg(unix)]
fn point(
    guard: &WorkspaceGuard<'_>,
    relative: &Path,
    identity: &crate::names::ProblemIdentity,
) -> Result<(), String> {
    let path = entry(guard.root(), relative)?;
    replaceable(&path)?;
    let parent = path.parent().expect("active parent");
    let mut ancestor = guard.root().to_path_buf();
    for component in relative.parent().expect("active parent").components() {
        ancestor.push(component);
        guard.check_path(&ancestor).map_err(|e| e.to_string())?;
        match fs::create_dir(&ancestor) {
            Ok(()) => {
                storage::sync_retirement(ancestor.parent().expect("workspace ancestor"))
                    .map_err(|e| e.to_string())?;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if !fs::symlink_metadata(&ancestor)
                    .is_ok_and(|m| m.is_dir() && !storage::is_link(&m))
                {
                    return Err(format!("{} is not a real directory", ancestor.display()));
                }
            }
            Err(e) => return Err(format!("{}: {e}", ancestor.display())),
        }
    }
    let mut target = PathBuf::new();
    for _ in relative.parent().expect("active parent").components() {
        target.push("..");
    }
    let directory =
        crate::workspace::layout::problem(guard.root(), identity).map_err(|e| e.to_string())?;
    target.push(
        directory
            .strip_prefix(guard.root())
            .expect("mapped problem"),
    );
    let temporary = loop {
        let id = storage::job::JobId::generate(std::time::SystemTime::now())
            .map_err(|e| e.to_string())?;
        let temporary = parent.join(format!(".cpf-active-{}", id.as_str()));
        match std::os::unix::fs::symlink(&target, &temporary) {
            Ok(()) => break temporary,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    };
    let result = install(&temporary, &path).and_then(|()| {
        storage::sync_retirement(parent).map_err(|e| format!("{}: {e}", parent.display()))
    });
    if result.is_err() {
        // Only ever remove our own link; a swapped-back user entry stays.
        if fs::symlink_metadata(&temporary).is_ok_and(|m| storage::is_link(&m)) {
            let _ = fs::remove_file(&temporary);
        }
    }
    result
}

/// Put the new link at `path` without ever replacing a real file or
/// directory, even one created concurrently: a missing destination uses a
/// no-clobber rename, and an existing link is exchanged atomically and the
/// displaced entry verified before removal (swapped back if it is not a link).
#[cfg(unix)]
pub(crate) fn install(temporary: &Path, path: &Path) -> Result<(), String> {
    for _ in 0..3 {
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                match storage::rename_noclobber(temporary, path) {
                    Ok(()) => return Ok(()),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(format!("{}: {e}", path.display())),
                }
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
            Ok(m) if !storage::is_link(&m) => {
                return Err(format!(
                    "{} is not a link cpf manages; kept",
                    path.display()
                ));
            }
            Ok(_) => {
                storage::exchange(temporary, path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                // `temporary` now names the displaced entry.
                if fs::symlink_metadata(temporary).is_ok_and(|m| storage::is_link(&m)) {
                    return fs::remove_file(temporary)
                        .map_err(|e| format!("{}: {e}", temporary.display()));
                }
                let _ = storage::exchange(temporary, path);
                return Err(format!(
                    "{} is not a link cpf manages; kept",
                    path.display()
                ));
            }
        }
    }
    Err(format!("{} kept changing; not replaced", path.display()))
}

#[cfg(not(unix))]
fn point(
    _guard: &WorkspaceGuard<'_>,
    _relative: &Path,
    _identity: &crate::names::ProblemIdentity,
) -> Result<(), String> {
    Err("active link is not supported on Windows yet".into())
}

/// Capture only a live link before migration; missing/dangling links stay so.
pub(crate) fn targets(root: &Path, directory: &Path) -> bool {
    configured(root)
        .and_then(|relative| entry(root, &relative).ok())
        .is_some_and(|path| {
            fs::symlink_metadata(&path).is_ok_and(|m| storage::is_link(&m))
                && resolved(&path).is_some_and(|target| target == directory)
        })
}

pub(crate) fn migrate(
    guard: &WorkspaceGuard<'_>,
    identity: &crate::names::ProblemIdentity,
    old_layout: crate::workspace::layout::Layout,
) -> Result<(), String> {
    let Some(relative) = configured(guard.root()) else {
        return Ok(());
    };
    let path = entry(guard.root(), &relative)?;
    let old = crate::workspace::layout::problem_dir(guard.root(), old_layout, identity);
    let new =
        crate::workspace::layout::problem(guard.root(), identity).map_err(|e| e.to_string())?;
    // A recorded link may now dangle because its directory was moved. Its
    // normalized target must still match the recorded old or new location.
    if fs::symlink_metadata(&path).is_ok_and(|m| storage::is_link(&m))
        && target(&path).is_ok_and(|target| target == old || target == new)
    {
        point(guard, &relative, identity)?;
    }
    Ok(())
}

pub(crate) fn switch(guard: &WorkspaceGuard<'_>, identity: &crate::names::ProblemIdentity) {
    if let Some(relative) = configured(guard.root()) {
        if let Err(error) = point(guard, &relative, identity) {
            let level = if cfg!(windows) { "note" } else { "warning" };
            crate::stderrln!("cpf: {level}: active link {}: {error}", label(&relative));
        }
    }
}

fn target(path: &Path) -> Result<PathBuf, String> {
    let link = fs::read_link(path).map_err(|e| e.to_string())?;
    let joined = path.parent().expect("active parent").join(link);
    if let Ok(real) = fs::canonicalize(&joined) {
        return Ok(storage::paths::plain(&real));
    }
    // Resolve surviving intermediate links even after the final directory has
    // been retired. Canonicalize alone cannot classify a dangling link chain.
    let mut links = 0;
    unresolved_target(&joined, &mut links)
}

/// Follow the link through the filesystem; `None` when it cannot be resolved.
fn resolved(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path)
        .ok()
        .map(|real| storage::paths::plain(&real))
}

fn unresolved_target(path: &Path, links: &mut usize) -> Result<PathBuf, String> {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                result.pop();
            }
            Component::CurDir => {}
            _ => {
                result.push(component);
                match fs::symlink_metadata(&result) {
                    Ok(metadata) if storage::is_link(&metadata) => {
                        *links += 1;
                        if *links > 40 {
                            return Err("too many links in active target".into());
                        }
                        let link = fs::read_link(&result).map_err(|e| e.to_string())?;
                        let joined = result.parent().unwrap_or(Path::new("")).join(link);
                        result = unresolved_target(&joined, links)?;
                    }
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
        }
    }
    Ok(result)
}

/// Retirement recovery identifies its source by object identity in either
/// layout; link cleanup must likewise work without the layout record.
pub(crate) fn remove_matching(
    guard: &WorkspaceGuard<'_>,
    identity: &crate::names::ProblemIdentity,
) -> Result<(), String> {
    let Some(relative) = configured(guard.root()) else {
        return Ok(());
    };
    let path = entry(guard.root(), &relative)?;
    if fs::symlink_metadata(&path).is_ok_and(|m| storage::is_link(&m))
        && target(&path).is_ok_and(|target| {
            [
                crate::workspace::layout::Layout::Flat,
                crate::workspace::layout::Layout::Site,
            ]
            .into_iter()
            .any(|layout| {
                crate::workspace::layout::problem_dir(guard.root(), layout, identity) == target
            })
        })
    {
        unlink(&path)?;
    }
    Ok(())
}

fn state(root: &Path, relative: &Path) -> String {
    let path = match entry(root, relative) {
        Ok(path) => path,
        Err(e) => return format!("unreadable: {e}"),
    };
    match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => "missing".into(),
        Err(e) => format!("unreadable: {e}"),
        Ok(m) if !storage::is_link(&m) => "not a link".into(),
        // Health uses the live resolution only: a link that cannot be
        // followed is dangling even if a normalized spelling would exist.
        Ok(_) => match resolved(&path) {
            None => "dangling".into(),
            Some(target) => match target.strip_prefix(root.join("problems")) {
                Ok(name)
                    if crate::workspace::layout::Layout::read(root)
                        .ok()
                        .is_some_and(|layout| {
                            crate::workspace::layout::problem_at(layout, name).is_some()
                        }) =>
                {
                    format!("ok -> problems/{}", name.display())
                }
                _ => "outside problems/".into(),
            },
        },
    }
}

pub(crate) fn doctor(root: &Path) -> String {
    match configured(root) {
        Some(relative) => format!(
            "active link: {}: {}\n",
            label(&relative),
            state(root, &relative).escape_debug()
        ),
        None => "active link: off\n".into(),
    }
}

pub(crate) fn fsck(guard: &WorkspaceGuard<'_>, apply: bool) -> String {
    let Some(relative) = configured(guard.root()) else {
        return String::new();
    };
    let root = guard.root();
    let saved = guard
        .check_path(root.join(".cpforge").join("state.toml"))
        .ok()
        .and_then(|path| match crate::selection::read_state(path) {
            Record::Valid(state) => state.current_problem,
            _ => None,
        })
        .and_then(|id| crate::selection::lookup(root, &id.to_string()).ok());
    let path = match entry(root, &relative) {
        Ok(path) => path,
        Err(e) => return format!("active link {}: {e}; kept\n", label(&relative)),
    };
    let current = state(root, &relative);
    let matches = saved
        .as_ref()
        .is_some_and(|p| resolved(&path).is_some_and(|t| t == p.dir));
    if matches || (saved.is_none() && current == "missing") {
        return format!("active link {}: {current}\n", label(&relative));
    }
    let mut output = format!(
        "active link {}: {current}; differs from saved selection\n",
        label(&relative)
    );
    if apply {
        let result = replaceable(&path).and_then(|()| match saved {
            Some(problem) => point(guard, &relative, &problem.identity),
            None => unlink(&path),
        });
        match result {
            Ok(()) => output.push_str("active link: repaired\n"),
            Err(e) => output.push_str(&format!("active link: warning: {e}\n")),
        }
    }
    output
}

/// Organisation scans must neither traverse nor classify the editing link.
pub(crate) fn scan_path(root: &Path) -> Option<PathBuf> {
    let relative = configured(root)?;
    let path = entry(root, &relative).ok()?;
    fs::symlink_metadata(&path)
        .ok()
        .filter(storage::is_link)
        .map(|_| path)
}
