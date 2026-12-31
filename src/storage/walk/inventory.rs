//! Read-only inventory using the storage walker's no-follow handles and mount list.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;

#[derive(Debug)]
pub(crate) struct InventoryEntry {
    pub path: String,
    pub object: String,
    pub directory: bool,
    pub size: u64,
    pub sha256: Option<String>,
    pub exec: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Inventory {
    pub source_object: String,
    pub reader: Option<InventoryReader>,
    pub entries: Vec<InventoryEntry>,
    pub refusals: Vec<String>,
}

/// Keeps the inventoried source directory open for later metadata reads.
#[derive(Debug)]
pub(crate) struct InventoryReader {
    directory: File,
    path: PathBuf,
}

impl InventoryReader {
    pub(crate) fn source_object(&self) -> io::Result<String> {
        Ok(object(sys::identity(&self.directory)?))
    }

    /// Open a planned payload through no-follow handles, one component at a time.
    pub(crate) fn open(&self, entry: &InventoryEntry) -> io::Result<File> {
        if entry.directory {
            return Err(io::Error::other("source_changed: expected file"));
        }
        let mut parent = self.directory.try_clone()?;
        let mut path = self.path.clone();
        let mut parts = entry.path.split('/').peekable();
        while let Some(part) = parts.next() {
            path.push(part);
            let name = OsStr::new(part);
            let info = native::info(&parent, name, &path)?;
            if parts.peek().is_some() {
                if info.kind != Kind::Directory {
                    return Err(io::Error::other("source_changed: expected directory"));
                }
                parent = native::open_directory(&parent, name, &path)?;
                if sys::identity(&parent)? != info.identity {
                    return Err(io::Error::other("source_changed: directory replaced"));
                }
            } else {
                if info.kind != Kind::File || info.bytes != entry.size {
                    return Err(io::Error::other("source_changed: file kind or size"));
                }
                let file = open_read(&parent, name, &path)?;
                if !file.metadata()?.is_file()
                    || file.metadata()?.len() != entry.size
                    || sys::identity(&file)? != info.identity
                    || super::super::is_link(&file.metadata()?)
                {
                    return Err(io::Error::other("source_changed: file replaced"));
                }
                return Ok(file);
            }
        }
        Err(io::Error::other("source_changed: empty path"))
    }

    /// Only a top-level, inventoried regular file can be reopened here.
    pub(crate) fn read(&self, entry: &InventoryEntry, maximum: usize) -> io::Result<Vec<u8>> {
        if entry.directory || entry.path.contains('/') {
            return Err(io::Error::other("source_changed: invalid record entry"));
        }
        let name = OsStr::new(&entry.path);
        let path = self.path.join(name);
        let info = native::info(&self.directory, name, &path)?;
        if info.kind != Kind::File || object(info.identity) != entry.object {
            return Err(io::Error::other("source_changed: record replaced"));
        }
        let file = open_read(&self.directory, name, &path)?;
        if !file.metadata()?.is_file() || object(sys::identity(&file)?) != entry.object {
            return Err(io::Error::other("source_changed: record replaced"));
        }
        let mut bytes = Vec::new();
        file.take(maximum as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > maximum {
            return Err(io::Error::other("record exceeds size limit"));
        }
        if bytes.len() as u64 != entry.size
            || entry.sha256.as_deref() != Some(format!("{:x}", Sha256::digest(&bytes)).as_str())
        {
            return Err(io::Error::other("source_changed: record contents changed"));
        }
        Ok(bytes)
    }
}

/// Fingerprint the exact bytes used for classification under the lock. Large
/// histories still get a hash, but are not retained or parsed as small records.
pub(crate) fn inventory_record(
    root: &Path,
    path: &Path,
) -> io::Result<Option<(String, super::super::RecordBytes)>> {
    use super::super::{RECORD_SIZE_LIMIT, RecordBytes};
    let path = super::super::checked_path(root, path, false).map_err(io::Error::other)?;
    let parent = sys::open_dir(
        path.parent()
            .ok_or_else(|| io::Error::other("missing parent"))?,
    );
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("missing name"))?;
    let (parent, info) = match parent
        .and_then(|parent| native::info(&parent, name, &path).map(|info| (parent, info)))
    {
        Ok(value) => value,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    if info.kind != Kind::File {
        return Err(io::Error::other("record is not a regular file"));
    }
    let mut file = open_read(&parent, name, &path)?;
    if !file.metadata()?.is_file() || sys::identity(&file)? != info.identity {
        return Err(io::Error::other("source_changed: record replaced"));
    }
    let mut hash = Sha256::new();
    let mut bytes = Vec::new();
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
        hash.update(&buffer[..count]);
        if size <= RECORD_SIZE_LIMIT as u64 {
            bytes.extend_from_slice(&buffer[..count]);
        }
    }
    if size != info.bytes {
        return Err(io::Error::other("source_changed: record contents changed"));
    }
    let record = if size > RECORD_SIZE_LIMIT as u64 {
        RecordBytes::TooLarge
    } else {
        RecordBytes::Present(bytes)
    };
    Ok(Some((format!("{:x}", hash.finalize()), record)))
}

pub(super) fn object(identity: sys::Identity) -> String {
    format!(
        "{}:{}:{}",
        if cfg!(windows) { "windows" } else { "unix" },
        identity.0,
        identity.1
    )
}

/// Source identities are frozen under the workspace lock before the bulk walk.
pub(crate) fn source_object(root: &Path, path: &Path) -> io::Result<Option<String>> {
    let path = super::super::checked_path(root, path, false).map_err(io::Error::other)?;
    match sys::open_dir(&path) {
        Ok(file) => Ok(Some(object(sys::identity(&file)?))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The caller supplies the remaining global entry budget across all three trees.
pub(crate) fn inventory(root: &Path, path: &Path, remaining: &mut usize) -> io::Result<Inventory> {
    inventory_impl(root, path, remaining, true)
}

/// The post-copy check compares names, kinds and sizes, including discarded files.
/// It deliberately does not re-read already copied content.
pub(crate) fn inventory_shape(
    root: &Path,
    path: &Path,
    remaining: &mut usize,
) -> io::Result<Inventory> {
    inventory_impl(root, path, remaining, false)
}

fn inventory_impl(
    root: &Path,
    path: &Path,
    remaining: &mut usize,
    hashes: bool,
) -> io::Result<Inventory> {
    let path = super::super::checked_path(root, path, false).map_err(io::Error::other)?;
    let mut result = Inventory::default();
    let parent = sys::open_dir(
        path.parent()
            .ok_or_else(|| io::Error::other("missing parent"))?,
    )?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("missing name"))?;
    let info = native::info(&parent, name, &path)?;
    let mounts = mount_points()?;
    if info.kind != Kind::Directory {
        result
            .refusals
            .push(format!("link_in_payload: {}", path.display()));
        return Ok(result);
    }
    let directory = native::open_directory(&parent, name, &path)?;
    let identity = sys::identity(&directory)?;
    if identity != info.identity {
        return Err(io::Error::other("source changed during inventory"));
    }
    result.source_object = object(identity);
    result.reader = Some(InventoryReader {
        directory: directory.try_clone()?,
        path: path.clone(),
    });
    if mounts.contains(&path) {
        result
            .refusals
            .push(format!("mount_in_payload: {}", path.display()));
        return Ok(result);
    }
    let names = native::names(&directory, &path)?.into_iter();
    let managed_submission_links = path
        .strip_prefix(root.join("problems"))
        .ok()
        .zip(crate::workspace::layout::Layout::read(root).ok())
        .is_some_and(|(relative, layout)| {
            crate::workspace::layout::problem_at(layout, relative).is_some()
        });
    let mut pending = vec![(
        directory,
        path,
        String::new(),
        names,
        HashMap::<String, PathBuf>::new(),
    )];
    while let Some((directory, absolute, prefix, names, keys)) = pending.last_mut() {
        let Some(name) = names.next() else {
            pending.pop();
            continue;
        };
        if *remaining == 0 {
            result.refusals.push("inventory_too_large".into());
            return Ok(result);
        }
        *remaining -= 1;
        let path = absolute.join(&name);
        let component = match crate::names::PortableComponent::from_os_str(&name) {
            Ok(component) => component,
            Err(error) => {
                result
                    .refusals
                    .push(format!("unportable_name: {}: {error}", path.display()));
                continue;
            }
        };
        let name = component.as_str();
        let key = crate::names::collision_key(name);
        if let Some(first) = keys.get(&key) {
            result
                .refusals
                .push(format!("name_collision: {}", first.display()));
            result
                .refusals
                .push(format!("name_collision: {}", path.display()));
        } else {
            keys.insert(key, path.clone());
        }
        let relative = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        if relative.len() > 1024 || relative.split('/').count() > 32 {
            result
                .refusals
                .push(format!("path_too_long: {}", path.display()));
            continue;
        }
        let info = native::info(directory, OsStr::new(name), &path)?;
        if prefix.is_empty()
            && info.kind == Kind::Link
            && crate::submit::link::managed(&path)
            && managed_submission_links
        {
            continue;
        }
        if info.device != identity.0 || mounts.contains(&path) {
            result
                .refusals
                .push(format!("mount_in_payload: {}", path.display()));
            continue;
        }
        let mut entry = InventoryEntry {
            path: relative.clone(),
            object: object(info.identity),
            directory: info.kind == Kind::Directory,
            size: 0,
            sha256: None,
            exec: false,
        };
        match info.kind {
            Kind::Directory => {
                let child = native::open_directory(directory, OsStr::new(name), &path)?;
                if sys::identity(&child)? != info.identity {
                    return Err(io::Error::other("source changed during inventory"));
                }
                let children = native::names(&child, &path)?.into_iter();
                pending.push((child, path, relative, children, HashMap::new()));
            }
            Kind::File if !hashes => entry.size = info.bytes,
            Kind::File => {
                let mut file = open_read(directory, OsStr::new(name), &path)?;
                if sys::identity(&file)? != info.identity || !file.metadata()?.is_file() {
                    return Err(io::Error::other("source changed during inventory"));
                }
                let mut hash = Sha256::new();
                let mut buffer = [0; 64 * 1024];
                loop {
                    let n = file.read(&mut buffer)?;
                    if n == 0 {
                        break;
                    }
                    entry.size = entry
                        .size
                        .checked_add(n as u64)
                        .ok_or_else(|| io::Error::other("size overflow"))?;
                    hash.update(&buffer[..n]);
                }
                if entry.size != info.bytes {
                    return Err(io::Error::other("source changed during inventory"));
                }
                entry.sha256 = Some(format!("{:x}", hash.finalize()));
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    entry.exec = file.metadata()?.permissions().mode() & 0o100 != 0;
                }
            }
            Kind::Link => {
                result
                    .refusals
                    .push(format!("link_in_payload: {}", path.display()));
                continue;
            }
            Kind::Other => {
                result
                    .refusals
                    .push(format!("special_file: {}", path.display()));
                continue;
            }
        }
        result.entries.push(entry);
    }
    result
        .entries
        .sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    Ok(result)
}

#[cfg(unix)]
pub(super) fn open_read(parent: &File, name: &OsStr, path: &Path) -> io::Result<File> {
    native::open_file(parent, name, path)
}
#[cfg(windows)]
pub(super) fn open_read(_parent: &File, _name: &OsStr, path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}
