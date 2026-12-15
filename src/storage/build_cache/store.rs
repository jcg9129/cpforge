use super::{codec, *};
use crate::{
    storage::{StorageDirectory as Directory, sys},
    supervisor::CancelToken,
};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    Invalid(Invalid),
    CacheBusy,
    Cancelled,
    /// A job destination failure must be infrastructure, never a corrupt miss.
    Destination(io::Error),
}
impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<Invalid> for StoreError {
    fn from(e: Invalid) -> Self {
        Self::Invalid(e)
    }
}
impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for StoreError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissReason {
    Absent,
    Corrupt,
    Newer,
    BuildBytes,
    Io,
}
#[derive(Debug)]
pub enum Lookup {
    Hit(Box<VerifiedCopy>),
    Miss(MissReason),
}
#[derive(Debug)]
pub struct VerifiedCopy {
    pub directory: PathBuf,
    pub manifest: Box<Manifest>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Publication {
    Published,
    Existing,
    Newer,
    Uncacheable(UncacheableReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UncacheableReason {
    CacheBytes,
}

/// Locating the store canonicalizes the existing workspace root, allowing
/// aliases used to reach it, without creating the cache. Paths below that root
/// are fixed; callers cannot redirect publication through configured paths.
#[derive(Clone, Debug)]
pub struct Store {
    pub(super) root: PathBuf,
    pub(super) cache_bytes: u64,
}
impl Store {
    /// `cache_bytes` is the effective workspace retained-entry cap.
    pub fn new(workspace: &Path, cache_bytes: u64) -> Result<Self, StoreError> {
        if !workspace.is_absolute() || cache_bytes == 0 {
            return Err(Invalid::Malformed.into());
        }
        let workspace = super::super::paths::plain(&fs::canonicalize(workspace)?);
        if !fs::metadata(&workspace)?.is_dir() {
            return Err(Invalid::Malformed.into());
        }
        Ok(Self {
            root: workspace.join(".cpforge").join("cache").join("builds"),
            cache_bytes,
        })
    }
    /// Absolute builds directory, for diagnostics and maintenance.
    pub fn root(&self) -> &Path {
        &self.root
    }
    /// Absolute cache root to put in `ResolvedRecipeInputs`, as located.
    pub fn cache_root(&self) -> &Path {
        self.root.parent().expect("builds has a cache parent")
    }
    /// One OS lock per key, never unlinked. All waits use real elapsed time;
    /// cancellation is polled at most every 10 ms. `wait` is capped at 5 s.
    /// Do not hold the workspace lock while acquiring or holding this guard.
    pub fn acquire(
        &self,
        key: &str,
        wait: Duration,
        cancel: &CancelToken,
    ) -> Result<KeyGuard, StoreError> {
        self.acquire_inner(key, wait, cancel, true)
    }

    pub(super) fn acquire_inner(
        &self,
        key: &str,
        wait: Duration,
        cancel: &CancelToken,
        create_key: bool,
    ) -> Result<KeyGuard, StoreError> {
        if cancel.is_cancelled() {
            return Err(StoreError::Cancelled);
        }
        if !codec::hex(key) {
            return Err(Invalid::Malformed.into());
        }
        let locks = checked_directory(&self.root.join(".locks"), true)?;
        let name = format!("{key}.lock");
        let path = locks.path().join(&name);
        let file = match locks.create_file(OsStr::new(&name)) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                locks.open_file(OsStr::new(&name))?
            }
            Err(e) => return Err(e.into()),
        };
        wait_for_lock(wait, cancel, || sys::try_lock(&file))?;
        if !sys::same_file(&file, &path)? {
            sys::unlock(&file);
            return Err(Invalid::Malformed.into());
        }
        let guard = KeyGuard {
            root: self.root.clone(),
            cache_bytes: self.cache_bytes,
            key: key.into(),
            file,
            cancel: cancel.clone(),
        };
        if create_key {
            checked_directory(&self.root.join(key), true)?;
        }
        Ok(guard)
    }
}
// Keep one immediate attempt, even with a zero budget. Every retry checks
// real elapsed time before asking the OS; a late wake cannot acquire the key.
pub(super) fn wait_for_lock(
    wait: Duration,
    cancel: &CancelToken,
    mut attempt: impl FnMut() -> io::Result<bool>,
) -> Result<(), StoreError> {
    let start = Instant::now();
    let bound = wait.min(Duration::from_secs(5));
    let mut first_attempt = true;
    loop {
        if !first_attempt && start.elapsed() >= bound {
            return Err(StoreError::CacheBusy);
        }
        first_attempt = false;
        if cancel.is_cancelled() {
            return Err(StoreError::Cancelled);
        }
        if attempt()? {
            return Ok(());
        }
        let Some(remaining) = bound.checked_sub(start.elapsed()).filter(|d| !d.is_zero()) else {
            return Err(StoreError::CacheBusy);
        };
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

/// The exclusive guard is also the copy/build pin. Keep it until current
/// generated-program validation and reservation checks pass. Dropping it (or
/// calling `unpin`) releases the OS lock, including after a failed operation.
#[derive(Debug)]
pub struct KeyGuard {
    root: PathBuf,
    cache_bytes: u64,
    key: String,
    file: File,
    cancel: CancelToken,
}
impl Drop for KeyGuard {
    fn drop(&mut self) {
        sys::unlock(&self.file);
    }
}
impl KeyGuard {
    pub fn unpin(self) {
        drop(self);
    }
    fn directory(&self) -> PathBuf {
        self.root.join(&self.key)
    }
    fn entry(&self) -> PathBuf {
        self.directory().join("entry")
    }
    fn validate_recipe(&self, recipe: &Recipe) -> Result<(), StoreError> {
        if self.cancel.is_cancelled() {
            return Err(StoreError::Cancelled);
        }
        if recipe.key()? != self.key
            || recipe.os != std::env::consts::OS
            || recipe.arch != std::env::consts::ARCH
            || Path::new(&recipe.cache_root.0) != self.root.parent().ok_or(Invalid::Malformed)?
        {
            return Err(Invalid::Malformed.into());
        }
        Ok(())
    }
    /// Pinning is acquisition of the same exclusive guard; there is no second
    /// lock inode or independently releasable reader count.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Clear stale scratch under the lock before exposing stable build paths.
    /// The borrowed work tree removes scratch before its key pin can release.
    pub fn fresh_work_tree(&self) -> Result<WorkTree<'_>, StoreError> {
        if self.cancel.is_cancelled() {
            return Err(StoreError::Cancelled);
        }
        let root = self.directory().join("build");
        remove_tree_if_present(&root)?;
        checked_directory(&root, true)?;
        let tree = WorkTree {
            _guard: self,
            root,
            active: true,
        };
        let directory = Directory::open(&tree.root)?;
        for name in ["inputs", "cwd", "output"] {
            directory.create_directory(OsStr::new(name))?;
        }
        Ok(tree)
    }

    /// Copy into an exclusive, fresh job directory, then verify the entire
    /// copied artifact again. Cache-source failures evict and miss; destination
    /// failures propagate distinctly, so callers cannot retry them as misses.
    pub fn lookup(
        &self,
        recipe: &Recipe,
        destination: &Path,
        build_bytes: u64,
        reserve_copy: impl FnOnce(u64) -> Result<(), StoreError>,
    ) -> Result<Lookup, StoreError> {
        crate::storage::crash::point("build_cache.before_lookup");
        self.validate_recipe(recipe)?;
        let entry = self.entry();
        let bytes = match read_bounded(&entry.join("manifest.json"), MANIFEST_LIMIT as u64) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if fs::symlink_metadata(&entry).is_ok() {
                    return self.reject(MissReason::Corrupt);
                }
                return Ok(Lookup::Miss(MissReason::Absent));
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                return Ok(Lookup::Miss(MissReason::Io));
            }
            Err(_) => return self.reject(MissReason::Corrupt),
        };
        let manifest = match Manifest::decode(&bytes, &self.key) {
            Ok(manifest) => manifest,
            Err(Invalid::Newer) => return Ok(Lookup::Miss(MissReason::Newer)),
            Err(_) => return self.reject(MissReason::Corrupt),
        };
        if manifest.recipe != *recipe {
            return self.reject(MissReason::Corrupt);
        }
        if manifest.artifact.bytes() > build_bytes {
            return self.reject(MissReason::BuildBytes);
        }
        if verify_entry(&entry, &manifest, &self.cancel).is_err() {
            if self.cancel.is_cancelled() {
                return Err(StoreError::Cancelled);
            }
            return self.reject(MissReason::Corrupt);
        }
        reserve_copy(manifest.artifact.bytes())?;
        let parent = Directory::open(destination.parent().ok_or(Invalid::Malformed)?)
            .map_err(StoreError::Destination)?;
        let destination_directory = parent
            .create_directory(destination.file_name().ok_or(Invalid::Malformed)?)
            .map_err(StoreError::Destination)?;
        let result = copy_artifact(
            &entry.join("artifact"),
            destination,
            &manifest,
            &self.cancel,
        );
        if let Err(error) = result {
            drop(destination_directory);
            let _ = remove_tree_if_present(destination);
            return match error {
                StoreError::Destination(_) | StoreError::Cancelled => Err(error),
                _ => self.reject(MissReason::Corrupt),
            };
        }
        if let Err(error) = verify_artifact(destination, &manifest, &self.cancel) {
            drop(destination_directory);
            let _ = remove_tree_if_present(destination);
            return Err(if self.cancel.is_cancelled() {
                StoreError::Cancelled
            } else {
                StoreError::Destination(error)
            });
        }
        destination_directory
            .verify_path()
            .map_err(StoreError::Destination)?;
        Ok(Lookup::Hit(Box::new(VerifiedCopy {
            directory: destination.to_path_buf(),
            manifest: Box::new(manifest),
        })))
    }
    fn reject(&self, reason: MissReason) -> Result<Lookup, StoreError> {
        // A failed deletion cannot leave a repeatedly consumed entry at `entry`.
        if remove_tree_if_present(&self.entry()).is_err() {
            let quarantine = self
                .root
                .join(format!(".reclaim-{}-{}", self.key, nonce()?));
            let moved = (|| -> io::Result<()> {
                let from = Directory::open(&self.directory())?;
                let to = Directory::open(&self.root)?;
                from.rename_to(
                    OsStr::new("entry"),
                    &to,
                    quarantine.file_name().ok_or_else(invalid_io)?,
                    false,
                )
            })();
            if moved.is_err() {
                return Ok(Lookup::Miss(MissReason::Io));
            }
        }
        Ok(Lookup::Miss(reason))
    }
    /// Prepare a complete immutable entry beside the destination, sync its
    /// content and manifest (written last), then publish without replacement.
    /// The source is a validated job artifact root, not compiler scratch.
    pub fn publish(
        &self,
        manifest: &Manifest,
        source: &Path,
        budget: &std::sync::Arc<crate::storage::budget::JobBudget>,
    ) -> Result<Publication, StoreError> {
        let bytes = manifest.encode()?;
        self.validate_recipe(&manifest.recipe)?;
        // Reserve the eventual fixed-size usage record as well as the complete
        // manifest and logical artefact bytes. No staging exists on refusal.
        let usage_bytes = Usage::new(self.key.clone(), manifest.created_at.clone())?
            .encode()?
            .len() as u64;
        if !entry_fits(
            bytes.len() as u64,
            usage_bytes,
            manifest.artifact.bytes(),
            self.cache_bytes,
        ) {
            return Ok(Publication::Uncacheable(UncacheableReason::CacheBytes));
        }
        verify_artifact(source, manifest, &self.cancel).map_err(|e| {
            if self.cancel.is_cancelled() {
                StoreError::Cancelled
            } else {
                StoreError::Io(e)
            }
        })?;
        if fs::symlink_metadata(self.entry()).is_ok() {
            return self.winner(manifest);
        }
        let charge = budget
            .reserve(
                manifest
                    .artifact
                    .bytes()
                    .checked_add(bytes.len() as u64)
                    .ok_or(Invalid::Malformed)?,
            )
            .map_err(|error| StoreError::Io(io::Error::other(error)))?;
        let staging_path = self
            .root
            .join(format!(".staging-{}-{}", self.key, nonce()?));
        let builds = Directory::open(&self.root)?;
        builds.create_directory(staging_path.file_name().ok_or(Invalid::Malformed)?)?;
        let mut staging = Staging {
            path: staging_path,
            charge: Some(charge),
        };
        let staging_directory = Directory::open(&staging.path)?;
        let entry_directory = staging_directory.create_directory(OsStr::new("entry"))?;
        let artifact_directory = entry_directory.create_directory(OsStr::new("artifact"))?;
        let artifact = artifact_directory.path();
        copy_artifact(source, artifact, manifest, &self.cancel).map_err(|error| match error {
            StoreError::Destination(error) => StoreError::Io(error),
            other => other,
        })?;
        verify_artifact(artifact, manifest, &self.cancel).map_err(|e| {
            if self.cancel.is_cancelled() {
                StoreError::Cancelled
            } else {
                StoreError::Io(e)
            }
        })?;
        let mut file = entry_directory.create_file(OsStr::new("manifest.json"))?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        entry_directory.sync()?;
        if self.cancel.is_cancelled() {
            return Err(StoreError::Cancelled);
        }
        let target = Directory::open(&self.directory())?;
        // Windows pins deny rename of open directories. Release child handles
        // before moving their name, retaining both parents throughout.
        drop(artifact_directory);
        drop(entry_directory);
        crate::storage::crash::point("build_cache.before_publish");
        match staging_directory.rename_to(OsStr::new("entry"), &target, OsStr::new("entry"), false)
        {
            Ok(()) => {
                crate::storage::crash::point("build_cache.after_publish");
                // The entry now belongs to the cache, even if syncing its parent fails.
                drop(staging.charge.take());
                target.sync()?;
                drop(staging_directory);
                drop(staging);
                Ok(Publication::Published)
            }
            Err(e)
                if e.kind() == io::ErrorKind::AlreadyExists || sys::exclusive_access_denied(&e) =>
            {
                self.winner(manifest)
            }
            Err(e) => Err(e.into()),
        }
    }
    /// Best-effort use-time update, atomically separate from the entry. A
    /// caller reports failure as a warning; it does not invalidate a hit.
    pub fn mark_used(&self, time: String) -> Result<(), StoreError> {
        let bytes = Usage::new(self.key.clone(), time)?.encode()?;
        let parent = Directory::open(&self.directory())?;
        let name = format!(".usage-{}", nonce()?);
        let result = (|| -> io::Result<()> {
            let mut file = parent.create_file(OsStr::new(&name))?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            parent.rename_to(OsStr::new(&name), &parent, OsStr::new("usage.json"), true)?;
            parent.sync()
        })();
        if result.is_err() {
            let _ = remove_tree_if_present(&parent.path().join(name));
        }
        result.map_err(StoreError::Io)
    }

    fn winner(&self, expected: &Manifest) -> Result<Publication, StoreError> {
        let bytes = match read_bounded(&self.entry().join("manifest.json"), MANIFEST_LIMIT as u64) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                return Err(StoreError::Io(error));
            }
            Err(_) => {
                let _ = self.reject(MissReason::Corrupt)?;
                return Err(Invalid::Malformed.into());
            }
        };
        match Manifest::decode(&bytes, &self.key) {
            Ok(winner) if winner.recipe == expected.recipe => {
                if verify_entry(&self.entry(), &winner, &self.cancel).is_err() {
                    if self.cancel.is_cancelled() {
                        return Err(StoreError::Cancelled);
                    }
                    let _ = self.reject(MissReason::Corrupt)?;
                    return Err(Invalid::Malformed.into());
                }
                Ok(Publication::Existing)
            }
            Err(Invalid::Newer) => Ok(Publication::Newer),
            _ => {
                let _ = self.reject(MissReason::Corrupt)?;
                Err(Invalid::Malformed.into())
            }
        }
    }
}
#[derive(Debug)]
pub struct WorkTree<'a> {
    _guard: &'a KeyGuard,
    root: PathBuf,
    active: bool,
}
impl WorkTree<'_> {
    /// Confirm scratch removal before releasing its temporary byte charge.
    /// A failed cleanup is an I/O warning; callers retain the charge until
    /// removal is confirmed. Drop still makes a final cleanup attempt.
    pub fn finish(mut self) -> Result<(), StoreError> {
        remove_tree_if_present(&self.root)?;
        self.active = false;
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn inputs(&self) -> PathBuf {
        self.root.join("inputs")
    }
    pub fn cwd(&self) -> PathBuf {
        self.root.join("cwd")
    }
    pub fn output(&self) -> PathBuf {
        self.root.join("output")
    }
}
impl Drop for WorkTree<'_> {
    fn drop(&mut self) {
        if self.active {
            let _ = remove_tree_if_present(&self.root);
        }
    }
}
struct Staging {
    path: PathBuf,
    charge: Option<crate::storage::budget::Reservation>,
}
impl Drop for Staging {
    fn drop(&mut self) {
        if remove_tree_if_present(&self.path).is_err() {
            if let Some(charge) = &mut self.charge {
                let bytes = charge.bytes();
                let _ = charge.commit(bytes);
            }
        }
    }
}
pub(super) fn nonce() -> io::Result<String> {
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(format!("{:016x}", u64::from_le_bytes(bytes)))
}
fn check_cancel(cancel: &CancelToken) -> io::Result<()> {
    if cancel.is_cancelled() {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "build cache operation cancelled",
        ))
    } else {
        Ok(())
    }
}
fn invalid_io() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "unsafe or corrupt build cache entry",
    )
}
fn checked_directory(path: &Path, create: bool) -> io::Result<Directory> {
    if create {
        Directory::create_all(path)
    } else {
        Directory::open(path)
    }
}
fn open_file(path: &Path) -> io::Result<File> {
    let parent = Directory::open(path.parent().ok_or_else(invalid_io)?)?;
    parent.open_file(path.file_name().ok_or_else(invalid_io)?)
}
fn open_node(path: &Path) -> io::Result<File> {
    let parent = Directory::open(path.parent().ok_or_else(invalid_io)?)?;
    parent.open_read_handle(path.file_name().ok_or_else(invalid_io)?)
}
pub(super) fn entry_fits(manifest: u64, usage: u64, artifact: u64, cap: u64) -> bool {
    manifest
        .checked_add(usage)
        .and_then(|n| n.checked_add(artifact))
        .is_some_and(|n| n <= cap)
}

pub(super) fn read_bounded(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = open_file(path)?;
    if file.metadata()?.len() > limit {
        return Err(invalid_io());
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid_io());
    }
    Ok(bytes)
}
pub(super) fn remove_tree_if_present(path: &Path) -> io::Result<()> {
    let parent = Directory::open(path.parent().ok_or_else(invalid_io)?)?;
    // Reuse the storage walker through the opened parent: no reopening a
    // mutable ancestor by path, including while removing corrupt links.
    let report =
        crate::storage::walk::remove_child_tree(&parent, path.file_name().ok_or_else(invalid_io)?)?;
    if let Some((_, error)) = report.errors.into_iter().next() {
        return Err(error);
    }
    if !report.skipped.is_empty() {
        return Err(invalid_io());
    }
    Ok(())
}

fn file_mode(meta: &fs::Metadata, executable: bool) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = executable;
        meta.permissions().mode() & 0o777
    }
    #[cfg(windows)]
    {
        (if meta.permissions().readonly() {
            0o444
        } else {
            0o644
        }) | if executable { 0o111 } else { 0 }
    }
}
fn directory_mode(meta: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        file_mode(meta, false)
    }
    #[cfg(windows)]
    {
        if meta.permissions().readonly() {
            0o555
        } else {
            0o755
        }
    }
}
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    let directory = Directory::open(path)?;
    let mut permissions = directory.file.metadata()?.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(mode);
    }
    #[cfg(windows)]
    {
        permissions.set_readonly(mode & 0o200 == 0);
    }
    directory.set_permissions(permissions)
}
fn check_file(
    path: &Path,
    bytes: u64,
    digest: &str,
    mode: u32,
    cancel: &CancelToken,
) -> io::Result<()> {
    let mut file = open_file(path)?;
    let meta = file.metadata()?;
    if meta.len() != bytes || file_mode(&meta, mode & 0o111 != 0) != mode {
        return Err(invalid_io());
    }
    let mut hash = Sha256::new();
    let mut total = 0_u64;
    let mut buffer = [0; 64 * 1024];
    loop {
        check_cancel(cancel)?;
        let remaining = bytes
            .saturating_sub(total)
            .saturating_add(1)
            .min(buffer.len() as u64) as usize;
        let n = file.read(&mut buffer[..remaining])?;
        if n == 0 {
            break;
        }
        total = total.checked_add(n as u64).ok_or_else(invalid_io)?;
        if total > bytes {
            return Err(invalid_io());
        }
        hash.update(&buffer[..n]);
    }
    if total != bytes || format!("{:x}", hash.finalize()) != digest {
        return Err(invalid_io());
    }
    Ok(())
}
fn file_rows(manifest: &Manifest) -> Vec<TreeEntry> {
    match (&manifest.declaration, &manifest.artifact) {
        (
            Declaration::File { name },
            Artifact::File {
                mode,
                bytes,
                sha256,
            },
        ) => vec![TreeEntry::File {
            path: name.clone(),
            mode: *mode,
            bytes: *bytes,
            sha256: sha256.clone(),
        }],
        _ => manifest.tree.clone(),
    }
}
fn expected_paths(manifest: &Manifest) -> std::collections::BTreeSet<PathBuf> {
    manifest
        .tree
        .iter()
        .map(|row| PathBuf::from(&row.path().0))
        .collect()
}
fn verify_artifact(root: &Path, manifest: &Manifest, cancel: &CancelToken) -> io::Result<()> {
    checked_directory(root, false)?;
    if let (
        Declaration::File { name },
        Artifact::File {
            mode,
            bytes,
            sha256,
        },
    ) = (&manifest.declaration, &manifest.artifact)
    {
        let mut current = root.to_path_buf();
        let mut components = Path::new(&name.0).components().peekable();
        while let Some(component) = components.next() {
            let directory = Directory::open(&current)?;
            let children = directory.names()?;
            if children.len() != 1 || children[0] != component.as_os_str() {
                return Err(invalid_io());
            }
            current.push(component);
            if components.peek().is_some() {
                checked_directory(&current, false)?;
            }
        }
        return check_file(&current, *bytes, sha256, *mode, cancel);
    }
    let expected = expected_paths(manifest);
    let mut actual = std::collections::BTreeSet::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        check_cancel(cancel)?;
        if !expected.contains(&relative) || !actual.insert(relative.clone()) {
            return Err(invalid_io());
        }
        let path = root.join(&relative);
        let meta = open_node(&path)?.metadata()?;
        if sys::is_link(&meta) || (!meta.is_dir() && !meta.is_file()) {
            return Err(invalid_io());
        }
        if meta.is_dir() {
            let directory = Directory::open(&path)?;
            for name in directory.names()? {
                let child = relative.join(name);
                if !expected.contains(&child) {
                    return Err(invalid_io());
                }
                pending.push(child);
            }
        }
    }
    if actual != expected {
        return Err(invalid_io());
    }
    for row in file_rows(manifest) {
        let path = codec::join_relative(root, row.path()).map_err(|_| invalid_io())?;
        match row {
            TreeEntry::Directory { mode, .. } => {
                let meta = Directory::open(&path)?.file.metadata()?;
                if !meta.is_dir() || directory_mode(&meta) != mode {
                    return Err(invalid_io());
                }
            }
            TreeEntry::File {
                bytes,
                sha256,
                mode,
                ..
            } => check_file(&path, bytes, &sha256, mode, cancel)?,
        }
    }
    Ok(())
}
pub(super) fn verify_entry(
    entry: &Path,
    manifest: &Manifest,
    cancel: &CancelToken,
) -> io::Result<()> {
    checked_directory(entry, false)?;
    let mut names = std::collections::BTreeSet::new();
    let directory = Directory::open(entry)?;
    for name in directory.names()? {
        names.insert(name);
        if names.len() > 2 {
            return Err(invalid_io());
        }
    }
    if names
        != [
            std::ffi::OsString::from("manifest.json"),
            std::ffi::OsString::from("artifact"),
        ]
        .into_iter()
        .collect()
    {
        return Err(invalid_io());
    }
    verify_artifact(&entry.join("artifact"), manifest, cancel)
}
fn copy_artifact(
    source: &Path,
    destination: &Path,
    manifest: &Manifest,
    cancel: &CancelToken,
) -> Result<(), StoreError> {
    for row in file_rows(manifest) {
        if cancel.is_cancelled() {
            return Err(StoreError::Cancelled);
        }
        let src = codec::join_relative(source, row.path())?;
        let dst = codec::join_relative(destination, row.path())?;
        match row {
            TreeEntry::Directory { .. } => {
                if !row.path().0.is_empty() {
                    checked_directory(&dst, true).map_err(StoreError::Destination)?;
                }
            }
            TreeEntry::File {
                bytes,
                mode,
                sha256,
                ..
            } => {
                let parent = checked_directory(dst.parent().ok_or(Invalid::Malformed)?, true)
                    .map_err(StoreError::Destination)?;
                let input = open_file(&src)?;
                let metadata = input.metadata()?;
                if metadata.len() != bytes || file_mode(&metadata, mode & 0o111 != 0) != mode {
                    return Err(Invalid::Malformed.into());
                }
                let mut input = input.take(bytes.saturating_add(1));
                let mut hash = Sha256::new();
                let mut output = parent
                    .create_file(dst.file_name().ok_or(Invalid::Malformed)?)
                    .map_err(StoreError::Destination)?;
                let mut total = 0_u64;
                let mut buffer = [0; 64 * 1024];
                loop {
                    if cancel.is_cancelled() {
                        return Err(StoreError::Cancelled);
                    }
                    let n = input.read(&mut buffer)?;
                    if n == 0 {
                        break;
                    }
                    total = total.checked_add(n as u64).ok_or(Invalid::Malformed)?;
                    if total > bytes {
                        return Err(Invalid::Malformed.into());
                    }
                    hash.update(&buffer[..n]);
                    output
                        .write_all(&buffer[..n])
                        .map_err(StoreError::Destination)?;
                }
                if total != bytes || format!("{:x}", hash.finalize()) != sha256 {
                    return Err(Invalid::Malformed.into());
                }
                let mut permissions = output
                    .metadata()
                    .map_err(StoreError::Destination)?
                    .permissions();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    permissions.set_mode(mode);
                }
                #[cfg(windows)]
                {
                    permissions.set_readonly(mode & 0o200 == 0);
                }
                output
                    .set_permissions(permissions)
                    .map_err(StoreError::Destination)?;
                output.sync_all().map_err(StoreError::Destination)?;
            }
        }
    }
    // Set directory modes last, after creating children (read-only trees).
    for row in file_rows(manifest).iter().rev() {
        let path = codec::join_relative(destination, row.path())?;
        if matches!(row, TreeEntry::Directory { .. }) {
            set_mode(&path, row.mode()).map_err(StoreError::Destination)?;
            Directory::open(&path)
                .and_then(|d| d.sync())
                .map_err(StoreError::Destination)?;
        }
    }
    Directory::open(destination)
        .and_then(|d| d.sync())
        .map_err(StoreError::Destination)?;
    Ok(())
}

fn hash_open_file(file: &mut File, bound: u64, cancel: &CancelToken) -> io::Result<(u64, String)> {
    let mut hash = Sha256::new();
    let mut total = 0_u64;
    let mut buffer = [0; 64 * 1024];
    loop {
        check_cancel(cancel)?;
        let n = file.read(
            &mut buffer[..bound.saturating_sub(total).saturating_add(1).min(64 * 1024) as usize],
        )?;
        if n == 0 {
            break;
        }
        total = total.checked_add(n as u64).ok_or_else(invalid_io)?;
        if total > bound {
            return Err(invalid_io());
        }
        hash.update(&buffer[..n]);
    }
    Ok((total, format!("{:x}", hash.finalize())))
}
/// Hash frozen captured content and obtain its permission mode from the same
/// opened handle. The file is rewound first and left at EOF. No live path is
/// restatted; callers keep their existing capture/reservation ownership.
pub fn captured_input(
    path: Native,
    file: &mut File,
    executable: bool,
    bound: u64,
    cancel: &CancelToken,
) -> Result<Input, StoreError> {
    codec::relative(&path, false)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || sys::is_link(&metadata) || metadata.len() > bound {
        return Err(Invalid::Malformed.into());
    }
    let mode = file_mode(&metadata, executable);
    file.seek(SeekFrom::Start(0))?;
    let (bytes, sha256) = hash_open_file(file, metadata.len(), cancel).map_err(|e| {
        if cancel.is_cancelled() {
            StoreError::Cancelled
        } else {
            StoreError::Io(e)
        }
    })?;
    if bytes != metadata.len() {
        return Err(Invalid::Malformed.into());
    }
    Ok(Input {
        path,
        mode,
        bytes,
        sha256,
    })
}
fn native_relative(path: &Path) -> Native {
    let mut value = std::ffi::OsString::new();
    for component in path.components() {
        if !value.is_empty() {
            value.push("/");
        }
        value.push(component.as_os_str());
    }
    Native(value)
}
/// Describe a complete successful job artifact. Links/special files, collision
/// aliases, oversized trees and current byte-limit breaches return an error;
/// callers may retain an otherwise successful fresh build without caching it.
/// Windows executable modes come from the caller's explicit executable paths.
pub fn describe_artifact(
    root: &Path,
    declaration: &Declaration,
    executable_paths: &[Native],
    bound: u64,
    cancel: &CancelToken,
) -> Result<(Artifact, Vec<TreeEntry>), StoreError> {
    codec::declaration(declaration)?;
    checked_directory(root, false)?;
    let describe_file = |relative: &Native, remaining: u64| -> Result<TreeEntry, StoreError> {
        let path = codec::join_relative(root, relative)?;
        let mut file = open_file(&path)?;
        let input = captured_input(
            relative.clone(),
            &mut file,
            executable_paths.contains(relative),
            remaining,
            cancel,
        )?;
        Ok(TreeEntry::File {
            path: input.path,
            mode: input.mode,
            bytes: input.bytes,
            sha256: input.sha256,
        })
    };
    if let Declaration::File { name } = declaration {
        let TreeEntry::File {
            mode,
            bytes,
            sha256,
            ..
        } = describe_file(name, bound)?
        else {
            unreachable!();
        };
        return Ok((
            Artifact::File {
                mode,
                bytes,
                sha256,
            },
            Vec::new(),
        ));
    }
    let mut rows = Vec::new();
    let mut pending = vec![PathBuf::new()];
    let mut total = 0_u64;
    let mut collisions = std::collections::BTreeSet::new();
    while let Some(relative) = pending.pop() {
        if cancel.is_cancelled() {
            return Err(StoreError::Cancelled);
        }
        let path = root.join(&relative);
        let native = native_relative(&relative);
        codec::relative(&native, true)?;
        if !collisions.insert(codec::collision(&native)) {
            return Err(Invalid::Malformed.into());
        }
        // Unix refuses opening a no-follow link before a handle can expose
        // its type. Classify it as unmanifestable, rather than digest I/O.
        if sys::is_link(&fs::symlink_metadata(&path)?) {
            return Err(Invalid::Malformed.into());
        }
        let metadata = open_node(&path)?.metadata()?;
        if sys::is_link(&metadata) {
            return Err(Invalid::Malformed.into());
        }
        if metadata.is_dir() {
            rows.push(TreeEntry::Directory {
                path: native,
                mode: directory_mode(&metadata),
            });
            let directory = Directory::open(&path)?;
            for name in directory.names()? {
                pending.push(relative.join(name));
                if rows.len() + pending.len() > TREE_LIMIT {
                    return Err(Invalid::TooLarge.into());
                }
            }
        } else if metadata.is_file() {
            let row = describe_file(&native, bound.checked_sub(total).ok_or(Invalid::TooLarge)?)?;
            if let TreeEntry::File { bytes, .. } = row {
                total = total.checked_add(bytes).ok_or(Invalid::TooLarge)?;
            }
            rows.push(row);
        } else {
            return Err(Invalid::Malformed.into());
        }
        if rows.len() > TREE_LIMIT {
            return Err(Invalid::TooLarge.into());
        }
    }
    let Declaration::Dir { required } = declaration else {
        unreachable!();
    };
    for path in required {
        if !rows
            .iter()
            .any(|row| matches!(row, TreeEntry::File { path: file, .. } if file == path))
        {
            return Err(Invalid::Malformed.into());
        }
    }
    rows.sort_by_key(|row| super::key::native_bytes(&row.path().0));
    Ok((
        Artifact::Tree {
            bytes: total,
            sha256: tree_digest(&rows)?,
        },
        rows,
    ))
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use crate::storage::budget::{BudgetUsage, JobBudget};
    use std::sync::Arc;

    #[test]
    fn staging_releases_only_after_removal_and_retains_failed_cleanup() {
        let root = std::env::current_dir()
            .unwrap()
            .join(format!(".publication-budget-{}", nonce().unwrap()));
        fs::create_dir(&root).unwrap();
        let parent = root.join("parent");
        let moved = root.join("moved");
        fs::create_dir(&parent).unwrap();
        let budget = Arc::new(JobBudget::new(5));
        for removal_fails in [false, true] {
            let path = parent.join("staging");
            fs::create_dir(&path).unwrap();
            let staging = Staging {
                path: path.clone(),
                charge: Some(budget.reserve(5).unwrap()),
            };
            fs::write(path.join("artifact"), b"hello").unwrap();
            assert_eq!(budget.usage().reserved, 5);
            if removal_fails {
                // An ancestor replacement prevents confirmed staging cleanup,
                // on Windows as well as Unix, without permissions/root quirks.
                fs::rename(&parent, &moved).unwrap();
                fs::write(&parent, b"blocked").unwrap();
            }
            drop(staging);
            if removal_fails {
                assert_eq!(
                    budget.usage(),
                    BudgetUsage {
                        retained: 5,
                        reserved: 0
                    }
                );
                assert_eq!(
                    fs::read(moved.join("staging").join("artifact")).unwrap(),
                    b"hello"
                );
                fs::remove_file(&parent).unwrap();
                fs::rename(&moved, &parent).unwrap();
                remove_tree_if_present(&path).unwrap();
                budget.release_retained(5).unwrap();
            } else {
                assert!(!path.exists());
            }
            assert_eq!(budget.usage(), BudgetUsage::default());
        }
        remove_tree_if_present(&root).unwrap();
    }
}
