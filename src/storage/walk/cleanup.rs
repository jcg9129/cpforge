//! Cleanup observes all entry kinds without following links. Unrecordable
//! descendants are represented by their nearest recordable ancestor.
use super::inventory::{object, open_read};
use super::*;
use crate::storage::StorageDirectory;
use sha2::{Digest, Sha256};
use std::io::Read;

#[derive(Debug, Clone)]
pub(crate) struct CleanupEntry {
    pub path: String,
    pub kind: &'static str,
    pub object: String,
    pub size: u64,
    pub sha256: Option<String>,
    pub exec: bool,
    pub reason: Option<&'static str>,
}

fn inspect(parent: &File, name: &OsStr, path: &Path) -> io::Result<CleanupEntry> {
    inspect_open(parent, name, path, false).map(|(entry, _)| entry)
}

// Retain the exact hashed handle until deletion completes. In particular this
// prevents inode reuse between validation and the final name/identity check.
fn inspect_open(
    parent: &File,
    name: &OsStr,
    path: &Path,
    deleting: bool,
) -> io::Result<(CleanupEntry, Option<File>)> {
    let info = native::info(parent, name, path)?;
    let mut entry = CleanupEntry {
        path: String::new(),
        kind: match info.kind {
            Kind::File => "file",
            Kind::Directory => "dir",
            Kind::Link => "link",
            Kind::Other => "special",
        },
        object: object(info.identity),
        size: if info.kind == Kind::File {
            info.bytes
        } else {
            0
        },
        sha256: None,
        exec: false,
        reason: None,
    };
    if info.kind != Kind::File {
        return Ok((entry, None));
    }
    let mut held = None;
    let hashed = (|| {
        let mut file = open_checked(parent, name, path, deleting)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || sys::is_link(&metadata) || sys::identity(&file)? != info.identity
        {
            return Err(io::Error::other("cleanup file replaced"));
        }
        let mut digest = Sha256::new();
        let mut size = 0_u64;
        let mut buffer = [0; 64 * 1024];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            size = size
                .checked_add(count as u64)
                .ok_or_else(|| io::Error::other("size overflow"))?;
            digest.update(&buffer[..count]);
        }
        let current = native::info(parent, name, path)?;
        if current.identity != info.identity || current.bytes != size {
            return Err(io::Error::other("cleanup file changed"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            entry.exec = file.metadata()?.permissions().mode() & 0o100 != 0;
        }
        entry.size = size;
        entry.sha256 = Some(format!("{:x}", digest.finalize()));
        held = Some(file);
        Ok(())
    })();
    if hashed.is_err() {
        entry.reason = Some("unreadable");
    }
    Ok((entry, held))
}

#[cfg(unix)]
fn open_checked(parent: &File, name: &OsStr, path: &Path, _deleting: bool) -> io::Result<File> {
    open_read(parent, name, path)
}

#[cfg(windows)]
fn open_checked(parent: &File, name: &OsStr, path: &Path, deleting: bool) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_OPEN_REPARSE_POINT};
    if !deleting {
        return open_read(parent, name, path);
    }
    fs::OpenOptions::new()
        // GENERIC_READ plus DELETE, required by FileDispositionInfo.
        .access_mode(0x8000_0000 | DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

pub(crate) fn cleanup_inspect(path: &Path) -> io::Result<CleanupEntry> {
    let parent = StorageDirectory::open(
        path.parent()
            .ok_or_else(|| io::Error::other("missing parent"))?,
    )?;
    inspect(
        &parent.file,
        path.file_name()
            .ok_or_else(|| io::Error::other("missing name"))?,
        path,
    )
}

/// Root directories are included for later pruning; a collapsed root uses path
/// "". The budget includes directories and is shared across the three trees.
pub(crate) fn cleanup_inventory(path: &Path, limit: usize) -> io::Result<Vec<CleanupEntry>> {
    let mut root = cleanup_inspect(path)?;
    if root.kind != "dir" {
        return Ok(vec![root]);
    }
    let directory = StorageDirectory::open(path)?;
    let mounts = mount_points()?;
    if mounts.contains(path) {
        return Err(io::Error::other("cleanup root is a mount point"));
    }
    let mut entries = Vec::new();
    collect(&directory, "", &root.object, &mounts, limit, &mut entries)?;
    if entries.len() > limit {
        root.kind = "subtree";
        root.reason = Some("too_many_entries");
        return Ok(vec![root]);
    }
    entries.insert(0, root);
    Ok(entries)
}

fn collect(
    directory: &StorageDirectory,
    prefix: &str,
    root_object: &str,
    mounts: &HashSet<PathBuf>,
    limit: usize,
    entries: &mut Vec<CleanupEntry>,
) -> io::Result<()> {
    let mut names = native::names(&directory.file, directory.path())?;
    names.sort();
    let start = entries.len();
    for name in names {
        let relative = name.to_str().map(|name| {
            if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}/{name}")
            }
        });
        let recordable = relative.as_ref().is_some_and(|path| {
            path.len() <= 1024
                && path.split('/').count() <= 32
                && crate::names::PortableComponent::from_os_str(&name).is_ok()
        });
        if !recordable {
            entries.truncate(start);
            let mut subtree = cleanup_inspect(directory.path())?;
            subtree.path = prefix.into();
            subtree.kind = "subtree";
            subtree.reason = Some("unrecordable_name");
            entries.push(subtree);
            return Ok(());
        }
        let path = directory.path().join(&name);
        if mounts.contains(&path) {
            return Err(io::Error::other("cleanup crosses a mount point"));
        }
        let mut entry = inspect(&directory.file, &name, &path)?;
        if entry.object.split(':').nth(1) != root_object.split(':').nth(1) {
            return Err(io::Error::other("cleanup crosses a device boundary"));
        }
        entry.path = relative.expect("recordable path");
        if entry.kind == "dir" {
            let child = directory.child(&name)?;
            let index = entries.len();
            entries.push(entry.clone());
            collect(&child, &entry.path, root_object, mounts, limit, entries)?;
            // A collapsed child replaces its ordinary directory entry.
            if entries.get(index + 1).is_some_and(|e| e.path == entry.path) {
                entries.remove(index);
            }
        } else {
            entries.push(entry);
        }
        if entries.len() > limit {
            return Ok(());
        }
    }
    Ok(())
}

fn parents(path: &Path) -> io::Result<StorageDirectory> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("missing parent"))?;
    let root = parent
        .ancestors()
        .last()
        .ok_or_else(|| io::Error::other("missing root"))?;
    let mut directory = StorageDirectory::open(root)?;
    for component in parent
        .strip_prefix(root)
        .map_err(io::Error::other)?
        .components()
    {
        let std::path::Component::Normal(name) = component else {
            return Err(io::Error::other("invalid cleanup destination"));
        };
        directory = match directory.create_directory(name) {
            Ok(child) => child,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => directory.child(name)?,
            Err(e) => return Err(e),
        };
    }
    Ok(directory)
}

// The capability can name a directory beyond the native absolute-path limit.
fn sync_directory(directory: &StorageDirectory) -> io::Result<()> {
    #[cfg(unix)]
    {
        sys::sync_file(&directory.file)?;
        super::super::crash::fsync_trace("dir_sync", directory.path());
    }
    #[cfg(windows)]
    let _ = directory;
    Ok(())
}

/// Same-filesystem, exclusive rename, with both parents pinned and the source
/// identity checked on each Windows retry. No link-and-unlink fallback.
pub(crate) fn cleanup_move(source: &Path, target: &Path, expected: &str) -> io::Result<()> {
    move_item(source, target, expected, None)
}

pub(crate) fn cleanup_capture(
    source: &Path,
    target: &Path,
    expected: &str,
    index: usize,
) -> io::Result<()> {
    move_item(source, target, expected, Some(index))
}

fn move_item(
    source: &Path,
    target: &Path,
    expected: &str,
    delete_index: Option<usize>,
) -> io::Result<()> {
    let from = StorageDirectory::open(
        source
            .parent()
            .ok_or_else(|| io::Error::other("missing parent"))?,
    )?;
    let to = parents(target)?;
    let name = source
        .file_name()
        .ok_or_else(|| io::Error::other("missing name"))?;
    super::super::publish::publication_attempts(|| {
        from.check()?;
        to.check()?;
        if object(native::info(&from.file, name, source)?.identity) != expected {
            return Err(io::Error::other("cleanup source replaced"));
        }
        if let Some(index) = delete_index {
            super::super::crash::barrier(&format!("archive.before_delete_move#{index}"));
        }
        rename(&from, name, &to, target, false)
    })?;
    super::super::crash::fsync_trace("rename", target);
    // Sync all created destination ancestors, as well as the source parent.
    sync_directory(&from)?;
    #[cfg(unix)]
    {
        let mut directory = Some(to.path());
        while let Some(path) = directory {
            sync_directory(&StorageDirectory::open(path)?)?;
            directory = path.parent();
        }
    }
    Ok(())
}

pub(in crate::storage) fn rename(
    from: &StorageDirectory,
    name: &OsStr,
    #[cfg_attr(windows, allow(unused_variables))] to: &StorageDirectory,
    target: &Path,
    replace: bool,
) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let source = sys::c_path(Path::new(name))?;
        let target_name = sys::c_path(Path::new(
            target
                .file_name()
                .ok_or_else(|| io::Error::other("missing name"))?,
        ))?;
        if replace {
            // SAFETY: live parents and terminated single-component names.
            let result = unsafe {
                libc::renameat(
                    from.file.as_raw_fd(),
                    source.as_ptr(),
                    to.file.as_raw_fd(),
                    target_name.as_ptr(),
                )
            };
            return if result == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            };
        }
        #[cfg(target_os = "linux")]
        let result = unsafe {
            // SAFETY: live parent descriptors and terminated single-component names.
            libc::syscall(
                libc::SYS_renameat2,
                from.file.as_raw_fd(),
                source.as_ptr(),
                to.file.as_raw_fd(),
                target_name.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        #[cfg(target_os = "macos")]
        let result = unsafe {
            // SAFETY: live parent descriptors and terminated single-component names.
            libc::renameatx_np(
                from.file.as_raw_fd(),
                source.as_ptr(),
                to.file.as_raw_fd(),
                target_name.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let result = {
            let _ = (source, target_name, from, to);
            return Err(io::Error::from_raw_os_error(libc::ENOSYS));
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(windows)]
    {
        if replace {
            sys::replace(&from.path().join(name), target)
        } else {
            sys::rename_exclusive(&from.path().join(name), target)
        }
    }
}

/// Empty directories only; this never removes an unchecked user file.
pub(crate) fn cleanup_prune(path: &Path) -> io::Result<bool> {
    let parent = match StorageDirectory::open(
        path.parent()
            .ok_or_else(|| io::Error::other("missing parent"))?,
    ) {
        Ok(parent) => parent,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e),
    };
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("missing name"))?;
    let info = match native::info(&parent.file, name, path) {
        Ok(info) => info,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e),
    };
    if info.kind != Kind::Directory {
        return Ok(false);
    }
    let directory = parent.child(name)?;
    if !native::names(&directory.file, path)?.is_empty() {
        return Ok(false);
    }
    drop(directory);
    native::remove(&parent.file, name, path, Kind::Directory, false)?;
    sync_directory(&parent)?;
    Ok(true)
}

pub(crate) fn cleanup_unlink(path: &Path, expected: &CleanupEntry, index: usize) -> io::Result<()> {
    let parent = StorageDirectory::open(
        path.parent()
            .ok_or_else(|| io::Error::other("missing parent"))?,
    )?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("missing name"))?;
    let (actual, held) = inspect_open(&parent.file, name, path, true)?;
    if actual.object != expected.object
        || actual.kind != "file"
        || actual.sha256.is_none()
        || actual.sha256 != expected.sha256
        || actual.size != expected.size
        || actual.exec != expected.exec
    {
        return Err(io::Error::other("delete file changed"));
    }
    let held = held.ok_or_else(|| io::Error::other("delete file not verified"))?;
    let verified = sys::identity(&held)?;
    super::super::crash::indexed_point("archive.before_unlink", index);
    super::super::crash::barrier(&format!("archive.before_unlink#{index}"));
    // A name replaced after hashing must never unlink the new generation.
    // In-place writes after the final hash retain the documented delete caveat.
    if native::info(&parent.file, name, path)?.identity != verified {
        return Err(io::Error::other("delete file replaced after hash"));
    }
    #[cfg(unix)]
    native::remove(&parent.file, name, path, Kind::File, false)?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
        };
        let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: the live handle is the regular file just hashed, opened with
        // DELETE access; the input buffer has the native disposition layout.
        if unsafe {
            SetFileInformationByHandle(
                held.as_raw_handle(),
                FileDispositionInfo,
                (&disposition as *const FILE_DISPOSITION_INFO).cast(),
                std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    drop(held);
    sync_directory(&parent)
}

/// Measure through no-follow capabilities, including names beyond PATH_MAX.
/// Refuse boundaries just as the owned-tree walker does.
pub(crate) fn cleanup_measure(path: &Path) -> io::Result<(u64, u64)> {
    let root = StorageDirectory::open(path)?;
    let device = sys::identity(&root.file)?.0;
    let mounts = mount_points()?;
    let mut pending = vec![root];
    let mut count = 0;
    let mut bytes = 0_u64;
    while let Some(directory) = pending.pop() {
        if mounts.contains(directory.path()) {
            return Err(io::Error::other("quarantine subtree crosses a mount point"));
        }
        for name in native::names(&directory.file, directory.path())? {
            let path = directory.path().join(&name);
            let info = native::info(&directory.file, &name, &path)?;
            if info.device != device || mounts.contains(&path) {
                return Err(io::Error::other("quarantine subtree crosses a boundary"));
            }
            match info.kind {
                Kind::File => {
                    count += 1;
                    bytes = bytes
                        .checked_add(info.bytes)
                        .ok_or_else(|| io::Error::other("tree size overflow"))?;
                }
                Kind::Directory => pending.push(directory.child(&name)?),
                _ => {}
            }
        }
    }
    Ok((count, bytes))
}
