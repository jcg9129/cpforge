//! Read-only inventory using the storage walker's no-follow handles and mount list.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;

#[derive(Debug)]
pub(crate) struct InventoryEntry {
    pub path: String,
    pub directory: bool,
    pub size: u64,
    pub sha256: Option<String>,
    pub exec: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Inventory {
    pub source_object: String,
    pub entries: Vec<InventoryEntry>,
    pub refusals: Vec<String>,
}

fn object(identity: sys::Identity) -> String {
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
    if mounts.contains(&path) {
        result
            .refusals
            .push(format!("mount_in_payload: {}", path.display()));
        return Ok(result);
    }
    let names = native::names(&directory, &path)?.into_iter();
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
        if info.device != identity.0 || mounts.contains(&path) {
            result
                .refusals
                .push(format!("mount_in_payload: {}", path.display()));
            continue;
        }
        let mut entry = InventoryEntry {
            path: relative.clone(),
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
fn open_read(parent: &File, name: &OsStr, path: &Path) -> io::Result<File> {
    native::open_file(parent, name, path)
}
#[cfg(windows)]
fn open_read(_parent: &File, _name: &OsStr, path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}
