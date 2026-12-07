//! Archive capabilities reuse the storage lock, no-follow walker and publications.
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use super::submit_external::directory::Directory;
use super::{
    ErrorKind, LockOptions, Published, Record, RecoveryIncomplete, StorageError, WorkspaceGuard,
    WorkspaceLock, checked_path, publish, read_tool_record,
};

const MARKER: &str = ".cpforge-archive";

/// Canonicalize an existing directory without writing. Links used to reach the
/// root are permitted; overlap in either direction is checked after resolution.
pub fn resolve_archive_root(workspace: &Path, root: &Path) -> Result<PathBuf, StorageError> {
    if !root.is_absolute() {
        return Err(StorageError::new(ErrorKind::InvalidPath {
            path: root.into(),
        }));
    }
    let root = fs::canonicalize(root).map_err(|e| StorageError::io(root, e))?;
    let root = super::paths::plain(&root);
    if !fs::symlink_metadata(&root)
        .map_err(|e| StorageError::io(&root, e))?
        .is_dir()
    {
        return Err(StorageError::new(ErrorKind::InvalidPath { path: root }));
    }
    let workspace = fs::canonicalize(workspace).map_err(|e| StorageError::io(workspace, e))?;
    let workspace = super::paths::plain(&workspace);
    if root.starts_with(&workspace) || workspace.starts_with(&root) {
        return Err(StorageError::new(ErrorKind::RootOverlap { path: root }));
    }
    Ok(root)
}

/// Readers accept a missing marker directory, but never an existing invalid record.
/// Initializers may finish a first-use bootstrap whose root.toml is absent.
pub(crate) fn validate_marker(root: &Path, initializing: bool) -> Result<bool, StorageError> {
    let marker = checked_path(root, &root.join(MARKER), false)?;
    match fs::symlink_metadata(&marker) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(StorageError::io(&marker, e)),
        Ok(m) if !m.is_dir() => {
            return Err(StorageError::new(ErrorKind::InvalidPath { path: marker }));
        }
        Ok(_) => {}
    }
    let path = checked_path(root, &marker.join("root.toml"), false)?;
    let record = read_tool_record(&path, 1, |doc| {
        if doc.iter().any(|(key, _)| key != "schema") {
            return Err("unknown root field");
        }
        Ok(())
    });
    let reason = match record {
        Record::Valid(()) => return Ok(true),
        Record::Missing if initializing => return Ok(false),
        Record::TooNew { .. } => "archive root.toml too_new",
        _ => "invalid archive root.toml",
    };
    Err(StorageError::new(ErrorKind::InvalidArchiveMarker {
        path,
        reason,
    }))
}

/// Shared process-local and OS lock backend, keyed by the canonical archive root.
#[derive(Clone, Debug)]
pub struct ArchiveRootLock {
    lock: WorkspaceLock,
}

impl ArchiveRootLock {
    /// Performs every overlap/link check before the lock can bootstrap its marker.
    pub fn new(workspace: &Path, root: &Path) -> Result<Self, StorageError> {
        let root = resolve_archive_root(workspace, root)?;
        validate_marker(&root, true)?;
        Ok(Self {
            lock: WorkspaceLock::archive(&root)?,
        })
    }

    pub fn acquire(&self, op: impl Into<String>) -> Result<ArchiveRootGuard<'_>, StorageError> {
        self.acquire_with_options(op, LockOptions::default())
    }

    pub fn acquire_with_options(
        &self,
        op: impl Into<String>,
        options: LockOptions,
    ) -> Result<ArchiveRootGuard<'_>, StorageError> {
        let guard = ArchiveRootGuard {
            inner: self.lock.acquire_with_options(op, options)?,
        };
        // Recovery has run under the lock, before staging or marker publication.
        let valid = validate_marker(guard.root(), true)?;
        let marker = guard.inner.check_path(guard.root().join(MARKER))?;
        let marker = Directory::open(&marker).map_err(|e| StorageError::io(&marker, e))?;
        guard.create_child(&marker, OsStr::new("staging"), true)?;
        check_device(guard.root(), &guard.staging())?;
        if !valid {
            let target = guard.root().join(MARKER).join("root.toml");
            guard.publish_file(&target, &mut &b"schema = 1\n"[..])?;
        }
        validate_marker(guard.root(), false)?;
        Ok(guard)
    }
}

/// Non-reentrant and confined to the acquiring thread. No workspace capability
/// escapes this wrapper, and workspace acquisitions assert the lock order.
#[derive(Debug)]
pub struct ArchiveRootGuard<'a> {
    inner: WorkspaceGuard<'a>,
}

impl ArchiveRootGuard<'_> {
    pub fn root(&self) -> &Path {
        self.inner.root()
    }
    pub fn staging(&self) -> PathBuf {
        self.root().join(MARKER).join("staging")
    }
    pub fn recovery_warning(&self) -> Option<&RecoveryIncomplete> {
        self.inner.recovery_warning()
    }

    /// Inspect a layout without creating it. Existing directories must have the
    /// exact portable spelling and stay on the root's filesystem.
    pub fn check_layout(&self, layout: &str) -> Result<PathBuf, StorageError> {
        check_layout(self.root(), layout)
    }

    /// Create each missing layout component under this root lock. An independent
    /// creator's real directory is accepted, after the same checks as our own.
    pub fn create_layout(&self, layout: &str) -> Result<PathBuf, StorageError> {
        self.check_layout(layout)?;
        let mut parent =
            Directory::open(self.root()).map_err(|e| StorageError::io(self.root(), e))?;
        for component in layout.split('/') {
            super::crash::barrier("archive.before_layout_create");
            let child = self.create_child(&parent, OsStr::new(component), true);
            // Preserve the layout diagnostic even if a concurrent creator made
            // a link or non-directory while the parent handle was pinned.
            self.check_layout(layout)?;
            parent = child?;
        }
        Ok(parent.path().to_path_buf())
    }

    pub fn stage(&self, sid: &str) -> Result<PathBuf, StorageError> {
        if !crate::archive::snapshots::snapshot_id(sid) {
            return Err(StorageError::new(ErrorKind::InvalidPath {
                path: PathBuf::from(sid),
            }));
        }
        let path = self.inner.check_path(self.staging().join(sid))?;
        let staging = self.staging();
        let parent = Directory::open(&staging).map_err(|e| StorageError::io(&staging, e))?;
        super::crash::barrier("archive.before_stage_create");
        self.create_child(&parent, OsStr::new(sid), false)?;
        super::crash::point("archive.root_staged");
        Ok(path)
    }

    /// Create through an opened, no-follow parent. Unix uses mkdirat; Windows
    /// keeps the parent and its ancestors pinned against rename or replacement.
    fn create_child(
        &self,
        parent: &Directory,
        name: &OsStr,
        allow_existing: bool,
    ) -> Result<Directory, StorageError> {
        let path = parent.path().join(name);
        let child = match parent.create_directory(name) {
            Ok(child) => {
                self.inner.created.borrow_mut().push(path.clone());
                child
            }
            Err(error) if allow_existing && error.kind() == io::ErrorKind::AlreadyExists => {
                parent.child(name).map_err(|e| StorageError::io(&path, e))?
            }
            Err(error) => return Err(StorageError::io(&path, error)),
        };
        // Do not return a path whose spelling was replaced during creation.
        self.inner.check_path(&path)?;
        child
            .verify_path()
            .map_err(|e| StorageError::io(&path, e))?;
        Ok(child)
    }

    /// Abort an unpublished snapshot with the same no-follow walker as recovery.
    pub fn discard_stage(&self, sid: &str) -> Result<super::WalkReport, StorageError> {
        if !crate::archive::snapshots::snapshot_id(sid) {
            return Err(StorageError::new(ErrorKind::InvalidPath {
                path: sid.into(),
            }));
        }
        super::remove_tree(&self.inner, self.staging().join(sid))
    }

    /// All temporary files remain in root staging, including on a killed writer.
    /// The target's parent must already exist. Uses exclusive rename on every OS.
    pub fn publish_file(
        &self,
        target: &Path,
        reader: &mut impl Read,
    ) -> Result<Published, StorageError> {
        let target = self.inner.check_path(target)?;
        check_device(self.root(), target.parent().expect("checked target parent"))?;
        publish::publish_reader_in(&self.inner, &target, reader, false, Some(&self.staging()))
    }

    /// Flush files and directories bottom-up before the manifest-written boundary.
    pub(crate) fn sync_stage(&self, sid: &str) -> Result<(), StorageError> {
        let path = self.inner.check_path(self.staging().join(sid))?;
        super::walk::sync_tree(&self.inner, &path)
    }

    /// A reused publication may have survived an uncertain directory sync. Flush
    /// its contents and every publication ancestor before allowing retirement.
    pub(crate) fn sync_reused(&self, path: &Path) -> Result<(), StorageError> {
        let path = self.inner.check_path(path)?;
        super::walk::sync_tree(&self.inner, &path)?;
        let mut parent = path.parent();
        while let Some(directory) = parent {
            publish::sync_retirement(directory)
                .map_err(|error| StorageError::io(directory, error))?;
            if directory == self.root() {
                break;
            }
            parent = directory.parent();
        }
        publish::sync_retirement(&self.staging())
            .map_err(|error| StorageError::io(self.staging(), error))?;
        publish::sync_retirement(&self.root().join(MARKER))
            .map_err(|error| StorageError::io(self.root().join(MARKER), error))?;
        #[cfg(feature = "storage-test-hooks")]
        if self.inner.test_hooks.post_commit_sync_failure {
            return Err(StorageError::io(
                path,
                io::Error::other("injected reused publication sync failure"),
            ));
        }
        Ok(())
    }

    /// Sync a staged snapshot and publish it exclusively at a checked layout.
    /// A failed publication retains staging for the next root recovery.
    pub fn publish_directory(&self, sid: &str, layout: &str) -> Result<Published, StorageError> {
        if !crate::archive::snapshots::snapshot_id(sid) {
            return Err(StorageError::new(ErrorKind::InvalidPath {
                path: PathBuf::from(sid),
            }));
        }
        let parent = self.create_layout(layout)?;
        publish::publish_directory(
            &self.inner,
            &self.staging(),
            &self.staging().join(sid),
            &parent.join(sid),
        )
    }
}

/// Shared by the read-only plan and the root capability.
pub(crate) fn check_layout(root: &Path, layout: &str) -> Result<PathBuf, StorageError> {
    if layout.split('/').count() > 8 || layout.len() > 1024 {
        return Err(StorageError::new(ErrorKind::InvalidPath {
            path: layout.into(),
        }));
    }
    let mut parent = root.to_path_buf();
    for component in layout.split('/') {
        crate::names::PortableComponent::new(component)
            .map_err(|e| StorageError::new(ErrorKind::InvalidName(e)))?;
        if component.starts_with('.') {
            return Err(StorageError::new(ErrorKind::InvalidPath {
                path: layout.into(),
            }));
        }
        match fs::read_dir(&parent) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry.map_err(|e| StorageError::io(&parent, e))?;
                    if crate::names::collides_with_native(component, &entry.file_name())
                        && entry.file_name() != component
                    {
                        return Err(StorageError::io(
                            entry.path(),
                            io::Error::other("layout_collision"),
                        ));
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(StorageError::io(&parent, e)),
        }
        parent.push(component);
        checked_path(root, &parent, false).map_err(|e| {
            if matches!(e.kind, ErrorKind::LinkInPath { .. }) {
                StorageError::io(&parent, io::Error::other("link_in_destination"))
            } else {
                e
            }
        })?;
        match fs::symlink_metadata(&parent) {
            Ok(m) if !m.is_dir() => {
                return Err(StorageError::io(
                    &parent,
                    io::Error::other("link_in_destination"),
                ));
            }
            Ok(_) => check_device(root, &parent)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(StorageError::io(&parent, e)),
        }
    }
    Ok(parent)
}

fn check_device(root: &Path, path: &Path) -> Result<(), StorageError> {
    let root_object = super::source_object(root, root).map_err(|e| StorageError::io(root, e))?;
    let object = super::source_object(root, path).map_err(|e| StorageError::io(path, e))?;
    let root_object =
        root_object.ok_or_else(|| StorageError::io(root, io::ErrorKind::NotFound.into()))?;
    let object = object.ok_or_else(|| StorageError::io(path, io::ErrorKind::NotFound.into()))?;
    let mounts = super::walk::mount_points().map_err(|e| StorageError::io(path, e))?;
    if root_object.split(':').nth(1) != object.split(':').nth(1)
        || path
            .ancestors()
            .take_while(|p| *p != root)
            .any(|p| mounts.contains(p))
    {
        return Err(StorageError::new(ErrorKind::CrossFilesystem {
            source: root.into(),
            target: path.into(),
        }));
    }
    Ok(())
}
