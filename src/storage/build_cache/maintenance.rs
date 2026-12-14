//! Nonblocking retention and repair, sharing the builder's key pins.
use super::{codec, store, *};
use crate::storage::{StorageDirectory as Directory, walk};
use crate::supervisor::CancelToken;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryState {
    Supported,
    Corrupt,
    Newer,
}

#[derive(Debug)]
pub struct EntryInfo {
    pub key: String,
    pub bytes: u64,
    pub last_used_at: String,
    pub state: EntryState,
}

#[derive(Debug, Default)]
pub struct CacheInventory {
    pub bytes: u64,
    pub entries: Vec<EntryInfo>,
    /// Disposable paths grouped by the lock that protects them.
    pub leftovers: BTreeMap<String, Vec<PathBuf>>,
    /// An unreadable or unrecognized key is kept without preventing work on
    /// other keys. Size/count are unavailable when this list is nonempty.
    pub errors: Vec<(PathBuf, StoreError)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maintenance {
    Evict,
    Clear,
    Inspect,
    Repair,
}

#[derive(Debug, Default)]
pub struct MaintenanceReport {
    pub removed: u64,
    pub bytes: u64,
    pub busy: u64,
    pub errors: u64,
    pub newer: u64,
    pub cancelled: bool,
    /// Bounded diagnostics; counts remain complete.
    pub findings: Vec<String>,
}

impl MaintenanceReport {
    fn note(&mut self, path: &Path, reason: impl std::fmt::Display) {
        if self.findings.len() < 64 {
            self.findings.push(
                format!("{}: {reason}", path.display())
                    .chars()
                    .take(1024)
                    .collect(),
            );
        }
    }
    fn error(&mut self, path: &Path, error: impl std::fmt::Display) {
        self.errors += 1;
        self.note(path, error);
    }
}

impl Store {
    /// Read-only: a missing cache is empty; inaccessible measurements fail.
    /// No locks, directories, usage records or entries are created here.
    pub fn inventory(&self) -> Result<CacheInventory, StoreError> {
        let directory = match Directory::open(&self.root) {
            Ok(directory) => directory,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(CacheInventory::default());
            }
            Err(error) => return Err(error.into()),
        };
        let mut result = CacheInventory::default();
        for name in directory.names()? {
            let path = directory.path().join(&name);
            let Some(name) = name.to_str() else {
                result
                    .errors
                    .push((path, io::Error::other("unrecognized cache name").into()));
                continue;
            };
            if name == ".locks" {
                continue;
            }
            if codec::hex(name) {
                match inventory_key(&directory, name) {
                    Ok((entry, leftovers)) => {
                        if let Some(entry) = entry {
                            result.bytes = result
                                .bytes
                                .checked_add(entry.bytes)
                                .ok_or(Invalid::Malformed)?;
                            result.entries.push(entry);
                        }
                        if !leftovers.is_empty() {
                            result
                                .leftovers
                                .entry(name.into())
                                .or_default()
                                .extend(leftovers);
                        }
                    }
                    Err(error) => result.errors.push((path, error)),
                }
            } else if let Some(key) = leftover_key(name) {
                result.leftovers.entry(key.into()).or_default().push(path);
            } else {
                result.errors.push((
                    path,
                    io::Error::other("unrecognized cache content kept").into(),
                ));
            }
        }
        result.entries.sort_by(|a, b| {
            (&a.last_used_at, a.key.as_bytes()).cmp(&(&b.last_used_at, b.key.as_bytes()))
        });
        Ok(result)
    }

    /// Never waits for a builder or reader. Re-read each candidate under its
    /// key lock; a concurrent successful use moves it out of this pass.
    pub fn maintain(&self, mode: Maintenance, cancel: &CancelToken) -> MaintenanceReport {
        let mut report = MaintenanceReport::default();
        if cancel.is_cancelled() {
            report.cancelled = true;
            return report;
        }
        let inventory = match self.inventory() {
            Ok(inventory) => inventory,
            Err(error) => {
                report.error(&self.root, error);
                return report;
            }
        };
        for (path, error) in &inventory.errors {
            report.error(path, error);
        }
        let mut total = inventory.bytes;
        let mut groups = inventory.leftovers;
        // Keep entry candidates in LRU order; leftover-only keys follow them.
        let mut candidates: Vec<_> = inventory
            .entries
            .into_iter()
            .map(|entry| {
                let leftovers = groups.remove(&entry.key).unwrap_or_default();
                (entry.key.clone(), Some(entry), leftovers)
            })
            .collect();
        candidates.extend(groups.into_iter().map(|(key, paths)| (key, None, paths)));
        for (key, snapshot, leftovers) in candidates {
            if cancel.is_cancelled() {
                report.cancelled = true;
                break;
            }
            let path = self.root.join(&key);
            let _pin = match self.acquire_inner(&key, Duration::ZERO, cancel, false) {
                Ok(pin) => pin,
                Err(StoreError::CacheBusy) => {
                    report.busy += 1;
                    report.note(&path, "busy");
                    continue;
                }
                Err(StoreError::Cancelled) => {
                    report.cancelled = true;
                    break;
                }
                Err(error) => {
                    report.error(&path, error);
                    continue;
                }
            };
            for leftover in leftovers {
                report.note(&leftover, "crash leftover");
                match contains_newer(&leftover, &key) {
                    Ok(true) => {
                        report.newer += 1;
                        report.note(&leftover, "newer manifest kept");
                        if mode == Maintenance::Clear {
                            report.errors += 1;
                        }
                    }
                    Ok(false) if mode != Maintenance::Inspect => {
                        if let Err(error) = self.reclaim(&leftover, &key) {
                            report.error(&leftover, error);
                        }
                    }
                    Ok(false) => {}
                    Err(error) => report.error(&leftover, error),
                }
            }
            let Some(snapshot) = snapshot else { continue };
            let current = match entry_info(&path, &key) {
                Ok(entry) => entry,
                Err(StoreError::Io(error)) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => {
                    report.error(&path, error);
                    continue;
                }
            };
            if current.state == EntryState::Newer {
                report.newer += 1;
                report.note(&path, "newer manifest kept");
                if mode == Maintenance::Clear {
                    report.errors += 1;
                }
                continue;
            }
            let mut corrupt = current.state == EntryState::Corrupt;
            if matches!(mode, Maintenance::Inspect | Maintenance::Repair) && !corrupt {
                let verified = (|| -> Result<(), StoreError> {
                    let bytes = store::read_bounded(
                        &path.join("entry").join("manifest.json"),
                        MANIFEST_LIMIT as u64,
                    )?;
                    let manifest = Manifest::decode(&bytes, &key)?;
                    store::verify_entry(&path.join("entry"), &manifest, cancel)?;
                    Ok(())
                })();
                if let Err(error) = verified {
                    if cancel.is_cancelled() {
                        report.cancelled = true;
                        break;
                    }
                    if matches!(&error, StoreError::Io(error) if error.kind() == io::ErrorKind::PermissionDenied)
                    {
                        report.error(&path, error);
                        continue;
                    }
                    corrupt = true;
                }
            }
            if corrupt {
                report.note(&path, "corrupt build cache entry");
            }
            let remove = match mode {
                Maintenance::Clear => true,
                Maintenance::Evict => {
                    total > self.cache_bytes && snapshot.last_used_at == current.last_used_at
                }
                Maintenance::Repair => corrupt,
                Maintenance::Inspect => false,
            };
            if remove {
                match self.reclaim(&path, &key) {
                    Ok(()) => {
                        report.removed += 1;
                        report.bytes = report.bytes.saturating_add(current.bytes);
                        total = total.saturating_sub(snapshot.bytes);
                    }
                    Err(error) => report.error(&path, error),
                }
            }
        }
        report
    }

    fn reclaim(&self, path: &Path, key: &str) -> Result<(), StoreError> {
        let parent = Directory::open(path.parent().ok_or(Invalid::Malformed)?)?;
        let root = Directory::open(&self.root)?;
        let name = format!(".reclaim-{key}-{}", store::nonce()?);
        parent.rename_to(
            path.file_name().ok_or(Invalid::Malformed)?,
            &root,
            OsStr::new(&name),
            false,
        )?;
        drop(parent);
        drop(root);
        store::remove_tree_if_present(&self.root.join(name))?;
        Ok(())
    }
}

fn leftover_key(name: &str) -> Option<&str> {
    let tail = name
        .strip_prefix(".staging-")
        .or_else(|| name.strip_prefix(".reclaim-"))?;
    let (key, nonce) = tail.split_once('-')?;
    (codec::hex(key) && !nonce.is_empty() && nonce.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(key)
}

fn contains_newer(path: &Path, key: &str) -> Result<bool, StoreError> {
    // Reclaims may contain a key directory, an entry, or scratch. Staging
    // contains entry/. Inspect both governed manifest locations only.
    for manifest in [
        path.join("manifest.json"),
        path.join("entry").join("manifest.json"),
    ] {
        match store::read_bounded(&manifest, MANIFEST_LIMIT as u64) {
            Ok(bytes) if Manifest::decode(&bytes, key) == Err(Invalid::Newer) => return Ok(true),
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::NotADirectory
                        | io::ErrorKind::InvalidData
                ) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(false)
}

fn inventory_key(
    directory: &Directory,
    key: &str,
) -> Result<(Option<EntryInfo>, Vec<PathBuf>), StoreError> {
    if !walk::child_is_directory(directory, OsStr::new(key))? {
        return Ok((
            Some(entry_info(&directory.path().join(key), key)?),
            Vec::new(),
        ));
    }
    let key_directory = directory.child(OsStr::new(key))?;
    let mut entry = None;
    let mut leftovers = Vec::new();
    for child in key_directory.names()? {
        if child == "entry" {
            entry = Some(entry_info(key_directory.path(), key)?);
        } else if child == "build"
            || child
                .to_str()
                .is_some_and(|name| name.starts_with(".usage-"))
        {
            leftovers.push(key_directory.path().join(child));
        } else if child != "usage.json" {
            return Err(io::Error::other("unrecognized cache key content kept").into());
        }
    }
    Ok((entry, leftovers))
}

fn entry_info(directory: &Path, key: &str) -> Result<EntryInfo, StoreError> {
    let entry = directory.join("entry");
    let root = Directory::open(directory.parent().ok_or(Invalid::Malformed)?)?;
    if !walk::child_is_directory(&root, OsStr::new(key))? {
        return Ok(EntryInfo {
            key: key.into(),
            bytes: measure_child(&root, key)?,
            last_used_at: String::new(),
            state: EntryState::Corrupt,
        });
    }
    let parent = root.child(OsStr::new(key))?;
    let mut bytes = measure_child(&parent, "entry")?;
    let manifest = match store::read_bounded(&entry.join("manifest.json"), MANIFEST_LIMIT as u64) {
        Ok(bytes) => Manifest::decode(&bytes, key),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Err(error.into()),
        Err(_) => Err(Invalid::Malformed),
    };
    let (state, fallback) = match manifest {
        Ok(manifest) => (EntryState::Supported, manifest.created_at),
        Err(Invalid::Newer) => (EntryState::Newer, String::new()),
        Err(_) => (EntryState::Corrupt, String::new()),
    };
    match measure_child(&parent, "usage.json") {
        Ok(usage_bytes) => bytes = bytes.checked_add(usage_bytes).ok_or(Invalid::Malformed)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let last_used_at = match store::read_bounded(&directory.join("usage.json"), 1024) {
        Ok(usage) => {
            Usage::decode(&usage, key).map_or_else(|_| fallback.clone(), |usage| usage.last_used_at)
        }
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Err(error.into()),
        Err(_) => fallback,
    };
    Ok(EntryInfo {
        key: key.into(),
        bytes,
        last_used_at,
        state,
    })
}

fn measure_child(parent: &Directory, name: &str) -> io::Result<u64> {
    let report = walk::measure_child_tree(parent, OsStr::new(name))?;
    if let Some((_, error)) = report.errors.into_iter().next() {
        return Err(error);
    }
    if !report.skipped.is_empty() {
        return Err(io::Error::other("cache measurement crosses a boundary"));
    }
    Ok(report.bytes)
}
