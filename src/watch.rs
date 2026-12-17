//! Bounded metadata polling, independent of jobs and presentation.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub const POLL_INTERVAL: Duration = Duration::from_millis(250);
pub const DEBOUNCE: Duration = Duration::from_millis(200);
/// Maximum distinct paths queued per scan, including roots and missing or
/// excluded paths. Overlapping roots and shared descendants count only once.
pub const MAX_ENTRIES: usize = 20_000;
pub const MAX_CHANGED_PATHS: usize = 64;

/// Sorted, bounded display paths, with the full number of changed paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub paths: Vec<PathBuf>,
    pub total: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    identity: Option<(u64, u64)>,
    kind: u8,
}
type Snapshot = BTreeMap<PathBuf, Stamp>;

trait Source {
    fn now(&self) -> Instant;
    fn metadata(&self, path: &Path) -> io::Result<Option<Stamp>>;
    fn entries(
        &self,
        path: &Path,
        visit: &mut dyn FnMut(PathBuf) -> io::Result<()>,
    ) -> io::Result<()>;
}

#[derive(Debug)]
struct Filesystem;
impl Source for Filesystem {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn metadata(&self, path: &Path) -> io::Result<Option<Stamp>> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(e) if missing(&e) => return Ok(None),
            Err(e) => return Err(e),
        };
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            Some((metadata.dev(), metadata.ino()))
        };
        #[cfg(windows)]
        let identity = match windows_identity(path) {
            Ok(identity) => Some(identity),
            Err(error) if missing(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        #[cfg(windows)]
        let link = {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes()
                & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
                != 0
        };
        #[cfg(not(windows))]
        let link = metadata.is_symlink();
        let kind = if link {
            3
        } else if metadata.is_dir() {
            1
        } else if metadata.is_file() {
            2
        } else {
            4
        };
        // Directory mtimes/lengths include excluded editor saves and output.
        // Their children carry the meaningful changes instead.
        Ok(Some(Stamp {
            len: if kind == 1 { 0 } else { metadata.len() },
            modified: if kind == 1 {
                None
            } else {
                metadata.modified().ok()
            },
            identity,
            kind,
        }))
    }
    fn entries(
        &self,
        path: &Path,
        visit: &mut dyn FnMut(PathBuf) -> io::Result<()>,
    ) -> io::Result<()> {
        let entries = match fs::read_dir(path) {
            Ok(entries) => entries,
            Err(e) if missing(&e) => return Ok(()),
            Err(e) => return Err(e),
        };
        for entry in entries {
            visit(entry?.path())?;
        }
        Ok(())
    }
}
#[cfg(windows)]
fn windows_identity(path: &Path) -> io::Result<(u64, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        GetFileInformationByHandle,
    };
    // Inspect directory and reparse-point identities without following links.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the owned file handle is live and info is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        u64::from(info.dwVolumeSerialNumber),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

fn missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}
fn too_large() -> io::Error {
    io::Error::other("watch set is too large (more than 20 000 entries)")
}

fn bounded_paths(paths: impl IntoIterator<Item = PathBuf>) -> io::Result<BTreeSet<PathBuf>> {
    let mut result = BTreeSet::new();
    for path in paths {
        if result.len() == MAX_ENTRIES && !result.contains(&path) {
            return Err(too_large());
        }
        result.insert(path);
    }
    Ok(result)
}

/// Watches files (including absent files) and recursive directories. Symlinks
/// are observed as entries and never traversed. I/O failures are returned to
/// the client; no incomplete scan is ever accepted as a deletion snapshot.
#[derive(Debug)]
pub struct Watcher {
    inner: Poller<Filesystem>,
}
impl Watcher {
    pub fn new(
        paths: impl IntoIterator<Item = PathBuf>,
        exclude: impl IntoIterator<Item = PathBuf>,
    ) -> io::Result<Self> {
        Ok(Self {
            inner: Poller::new(
                bounded_paths(paths)?,
                exclude.into_iter().collect(),
                Filesystem,
            )?,
        })
    }
    /// Currently observed non-directory inputs (recursive roots are expanded).
    #[cfg(feature = "ui")]
    pub(crate) fn file_count(&self) -> usize {
        self.inner
            .committed
            .values()
            .filter(|stamp| stamp.kind != 1)
            .count()
    }
    pub fn poll(&mut self) -> io::Result<Option<Change>> {
        self.inner.poll()
    }
    /// Acknowledge all current edits when consuming a pending rerun.
    pub(crate) fn acknowledge(&mut self) -> io::Result<()> {
        self.inner.acknowledge()
    }
    /// Retain evidence for existing inputs while baselining newly declared ones.
    pub fn set_paths(
        &mut self,
        paths: impl IntoIterator<Item = PathBuf>,
        exclude: impl IntoIterator<Item = PathBuf>,
    ) -> io::Result<()> {
        self.inner
            .set_paths(bounded_paths(paths)?, exclude.into_iter().collect())
    }
}

#[derive(Debug)]
struct Poller<S> {
    paths: BTreeSet<PathBuf>,
    exclude: Vec<PathBuf>,
    source: S,
    committed: Snapshot,
    candidate: Option<(Snapshot, Instant)>,
}
impl<S: Source> Poller<S> {
    fn new(paths: BTreeSet<PathBuf>, exclude: Vec<PathBuf>, source: S) -> io::Result<Self> {
        let mut watcher = Self {
            paths,
            exclude,
            source,
            committed: Snapshot::new(),
            candidate: None,
        };
        watcher.committed = watcher.scan()?;
        Ok(watcher)
    }
    fn excluded(&self, path: &Path) -> bool {
        path.components().any(|part| {
            part.as_os_str()
                .as_encoded_bytes()
                .eq_ignore_ascii_case(b".cpforge")
        }) || self
            .exclude
            .iter()
            .any(|excluded| path.starts_with(excluded))
            || path.file_name().is_some_and(|name| {
                let name = name.to_string_lossy();
                name.ends_with('~')
                    || name == "4913"
                    || name.starts_with(".#")
                    || (name.starts_with('#') && name.ends_with('#'))
                    || (name.starts_with('.') && (name.ends_with(".swp") || name.ends_with(".swx")))
            })
    }
    fn scan(&self) -> io::Result<Snapshot> {
        let mut snapshot = Snapshot::new();
        let mut queued = BTreeSet::new();
        let mut stack = Vec::new();
        for path in &self.paths {
            if queued.len() == MAX_ENTRIES {
                return Err(too_large());
            }
            queued.insert(path.clone());
            stack.push(path.clone());
        }
        while let Some(path) = stack.pop() {
            if self.excluded(&path) {
                continue;
            }
            let Some(stamp) = self.source.metadata(&path)? else {
                continue;
            };
            if stamp.kind == 1 {
                self.source.entries(&path, &mut |child| {
                    if !queued.contains(&child) {
                        if queued.len() == MAX_ENTRIES {
                            return Err(too_large());
                        }
                        queued.insert(child.clone());
                        stack.push(child);
                    }
                    Ok(())
                })?;
            }
            snapshot.insert(path, stamp);
        }
        Ok(snapshot)
    }
    fn poll(&mut self) -> io::Result<Option<Change>> {
        let snapshot = self.scan()?;
        let now = self.source.now();
        if snapshot == self.committed {
            self.candidate = None;
            return Ok(None);
        }
        match &self.candidate {
            Some((previous, since)) if *previous == snapshot => {
                if now.saturating_duration_since(*since) < DEBOUNCE {
                    return Ok(None);
                }
            }
            _ => {
                self.candidate = Some((snapshot, now));
                return Ok(None);
            }
        }
        let changed: BTreeSet<_> = self
            .committed
            .keys()
            .chain(snapshot.keys())
            .filter(|path| self.committed.get(*path) != snapshot.get(*path))
            .cloned()
            .collect();
        let change = Change {
            total: changed.len(),
            paths: changed.into_iter().take(MAX_CHANGED_PATHS).collect(),
        };
        self.committed = snapshot;
        self.candidate = None;
        Ok(Some(change))
    }
    fn acknowledge(&mut self) -> io::Result<()> {
        self.committed = self.scan()?;
        self.candidate = None;
        Ok(())
    }
    fn set_paths(&mut self, paths: BTreeSet<PathBuf>, exclude: Vec<PathBuf>) -> io::Result<()> {
        let old_paths = std::mem::replace(&mut self.paths, paths);
        let old_exclude = std::mem::replace(&mut self.exclude, exclude);
        let snapshot = match self.scan() {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.paths = old_paths;
                self.exclude = old_exclude;
                return Err(error);
            }
        };
        let retained = |path: &Path| {
            self.paths.iter().any(|root| path.starts_with(root)) && !self.excluded(path)
        };
        let added = |path: &Path| !old_paths.iter().any(|root| path.starts_with(root));
        let mut committed = self.committed.clone();
        committed.retain(|path, _| retained(path));
        for (path, stamp) in &snapshot {
            if added(path) {
                committed.insert(path.clone(), stamp.clone());
            }
        }
        if let Some((candidate, _)) = &mut self.candidate {
            candidate.retain(|path, _| self.paths.iter().any(|root| path.starts_with(root)));
            for (path, stamp) in snapshot {
                if added(&path) {
                    candidate.insert(path, stamp);
                }
            }
        }
        self.committed = committed;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
