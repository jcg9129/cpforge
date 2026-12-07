//! Read-only discovery at the expanded layout, without a root lock or marker creation.
use super::{Error, io, list, manifest, storage};
use serde_json::Value;
use std::fs;
use std::path::Path;

pub(crate) use super::manifest::snapshot_id;
use super::manifest::text;

pub(super) fn read(root: &Path, path: &Path) -> Result<Value, String> {
    let path = storage::checked_path(root, path, false).map_err(|e| e.to_string())?;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(&path).map_err(|e| e.to_string())?;
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || storage::is_link(&metadata) {
        return Err("manifest is not a regular file".into());
    }
    let sid = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .ok_or_else(|| "invalid snapshot directory".to_owned())?;
    manifest::decode(file, sid).map_err(str::to_owned)
}

pub(super) fn discover(
    root: &Path,
    layout: &str,
    identity: &str,
) -> Result<(Vec<Existing>, Vec<String>), Error> {
    let parent = layout
        .split('/')
        .fold(root.to_owned(), |path, part| path.join(part));
    let mut existing = Vec::new();
    let mut findings = Vec::new();
    for path in list(&parent)? {
        let Some(sid) = path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| s.starts_with("p-") && snapshot_id(s))
        else {
            continue;
        };
        let metadata = fs::symlink_metadata(&path).map_err(|e| io(&path, e))?;
        if storage::is_link(&metadata) || !metadata.is_dir() {
            continue;
        }
        let manifest = path.join("manifest.json");
        match fs::symlink_metadata(&manifest) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                findings.push(format!("snapshot_unreadable: {}: {e}", manifest.display()));
                continue;
            }
            Ok(_) => {}
        }
        match read(root, &manifest) {
            Ok(value) if value["identity"].as_str() == Some(identity) => {
                existing.push(Existing {
                    created_at: text(&value, "created_at").expect("validated").to_owned(),
                    sid: sid.to_owned(),
                    path,
                    manifest: value,
                });
            }
            Ok(_) => {}
            Err(error) => {
                findings.push(format!("snapshot_invalid: {}: {error}", manifest.display()))
            }
        }
    }
    existing.sort_by(|a, b| (&b.created_at, &b.sid).cmp(&(&a.created_at, &a.sid)));
    Ok((existing, findings))
}

pub(super) struct Existing {
    pub sid: String,
    pub path: std::path::PathBuf,
    pub manifest: Value,
    pub(super) created_at: String,
}

pub(super) fn report(
    root: &Path,
    layout: &str,
    identity: &str,
    mode: &str,
) -> Result<Vec<String>, Error> {
    let (existing, mut findings) = discover(root, layout, identity)?;
    findings.extend(existing.into_iter().map(|entry| {
        format!(
            "existing_snapshot: {}: {} (on_existing={mode})",
            entry.sid,
            entry.path.display()
        )
    }));
    Ok(findings)
}
