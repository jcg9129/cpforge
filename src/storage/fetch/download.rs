//! Leased, unsynced adapter scratch. Recovery never takes over an owner lease.
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use crate::storage::job::{self, JobId, JobLease, JobOwner, ProbeOutcome};
use crate::storage::{self, RecoveryIncomplete, StorageDirectory, StorageError, WorkspaceGuard};

#[derive(Debug)]
#[allow(dead_code)] // Adapter scratch seam; the transaction retains this sole owner.
pub(crate) struct DownloadArea {
    root: PathBuf,
    id: JobId,
    owner: JobOwner,
    directory: StorageDirectory,
    next: u8,
}

#[allow(dead_code)] // Exercised directly until the problem transaction consumes the seam.
impl DownloadArea {
    pub(crate) fn create(guard: &WorkspaceGuard<'_>) -> Result<Self, StorageError> {
        let parent = guard.create_dir_all(guard.root().join(".cpforge").join("downloads"))?;
        loop {
            let id =
                JobId::generate(SystemTime::now()).map_err(|e| StorageError::io(&parent, e))?;
            let path = guard.check_path(parent.join(id.as_str()))?;
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(StorageError::io(&path, e)),
            }
            storage::crash::point("fetch.area_created");
            storage::crash::barrier("fetch.area_created");
            let owner = JobLease::create_and_lock(&path).map_err(|e| StorageError::io(&path, e))?;
            let directory =
                StorageDirectory::open(&path).map_err(|e| StorageError::io(&path, e))?;
            storage::crash::point("fetch.prepared");
            storage::crash::barrier("fetch.prepared");
            return Ok(Self {
                root: guard.root().into(),
                id,
                owner,
                directory,
                next: 1,
            });
        }
    }

    pub(crate) fn id(&self) -> &JobId {
        &self.id
    }
    pub(crate) fn path(&self) -> &Path {
        self.directory.path()
    }

    /// Both sides always exist, including empty answers. No file or directory
    /// is flushed: only the locked owner may write canonical adapter bytes.
    pub(crate) fn write_pair(
        &mut self,
        input: &mut impl Read,
        answer: &mut impl Read,
    ) -> io::Result<[String; 2]> {
        if self.next > 64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "too many samples",
            ));
        }
        let input = self.write_side("in", input)?;
        let answer = self.write_side("ans", answer)?;
        self.next += 1;
        Ok([input, answer])
    }

    fn write_side(&self, extension: &str, reader: &mut impl Read) -> io::Result<String> {
        let name = format!("{}.{extension}", self.next);
        let mut file = self.directory.create_file(OsStr::new(&name))?;
        let mut hash = Sha256::new();
        let mut buffer = [0; 16 * 1024];
        loop {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            file.write_all(&buffer[..count])?;
            hash.update(&buffer[..count]);
        }
        Ok(format!("{:x}", hash.finalize()))
    }

    pub(crate) fn write_asset(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.directory
            .create_file(OsStr::new(name))?
            .write_all(bytes)
    }

    /// Close every handle (including pinned Windows directories) before rename.
    /// The returned token is deleted after the caller releases its workspace lock.
    pub(crate) fn release(self, guard: &WorkspaceGuard<'_>) -> Result<ReleasedArea, StorageError> {
        if guard.root() != self.root {
            return Err(StorageError::io(
                self.path(),
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "download belongs to another workspace",
                ),
            ));
        }
        let source = guard.check_path(self.path())?;
        let target = guard.check_path(
            source
                .parent()
                .expect("download parent")
                .join(self.id.reclaim_name()),
        )?;
        let root = self.root;
        drop(self.directory);
        drop(self.owner);
        rename(&source, &target).map_err(|e| StorageError::io(&source, e))?;
        storage::crash::point("fetch.area_renamed");
        storage::crash::barrier("fetch.area_renamed");
        Ok(ReleasedArea { root, path: target })
    }
}

#[derive(Debug)]
pub(crate) struct ReleasedArea {
    root: PathBuf,
    path: PathBuf,
}

impl ReleasedArea {
    #[allow(dead_code)] // Explicit post-lock cleanup, never a syncing destructor.
    pub(crate) fn remove(self) -> Result<storage::WalkReport, StorageError> {
        storage::remove_owned_tree(&self.root, &self.path)
    }
}

fn rename(source: &Path, target: &Path) -> io::Result<()> {
    // Never overwrite another leftover, even on Unix. Only the locked recovery
    // and this area's sole owner can rename entries in this reserved tree.
    match fs::symlink_metadata(target) {
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "reclaim name exists",
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::rename(source, target),
        Err(e) => Err(e),
    }
}

pub(crate) fn recover(guard: &WorkspaceGuard<'_>, warning: &mut RecoveryIncomplete) {
    let parent = guard.root().join(".cpforge").join("downloads");
    for path in storage::recovery::entries(guard, &parent, warning) {
        let name = path.file_name().and_then(OsStr::to_str).unwrap_or("");
        if JobId::parse_reclaim_name(name).is_ok() {
            remove(guard, &path, warning);
            continue;
        }
        let Ok(id) = JobId::parse(name) else {
            continue;
        }; // fsck reports unknown entries.
        if let Err(e) = guard.check_path(&path) {
            warning.push(path, io::Error::other(e));
            continue;
        }
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && !storage::is_link(&m)) {
            warning.push(path, io::Error::other("download area is not a directory"));
            continue;
        }
        match job::probe(&path) {
            ProbeOutcome::Held => continue,
            ProbeOutcome::Failed(error) => {
                warning.push(path, error);
                continue;
            }
            ProbeOutcome::Acquired(probe) => drop(probe),
            ProbeOutcome::Absent => {}
        }
        let target = parent.join(id.reclaim_name());
        match rename(&path, &target) {
            Ok(()) => remove(guard, &target, warning),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => warning.push(path, e),
        }
    }
}

fn remove(guard: &WorkspaceGuard<'_>, path: &Path, warning: &mut RecoveryIncomplete) {
    match storage::remove_tree(guard, path) {
        Ok(report) => {
            for (path, error) in report.errors {
                warning.push(path, error);
            }
            for skipped in report.skipped {
                warning.push(
                    skipped.path,
                    io::Error::other("recovery skipped mount boundary"),
                );
            }
        }
        Err(e) => warning.push(path.into(), io::Error::other(e)),
    }
}
