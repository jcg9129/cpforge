//! Directory capabilities for the external scratch lifecycle. Unix operations
//! use only opened parents; Windows pins ancestors and checks handle identity.
use std::ffi::{OsStr, OsString};
#[cfg(windows)]
use std::fs;
use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::storage::sys;
#[cfg(unix)]
use crate::storage::walk::native;

#[derive(Debug)]
pub(crate) struct Directory {
    pub(in crate::storage) file: File,
    pub(super) path: PathBuf,
    #[cfg(windows)]
    ancestors: Vec<File>,
}

impl Directory {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        Self::open_path(path, false)
    }

    pub(in crate::storage) fn create_all(path: &Path) -> io::Result<Self> {
        Self::open_path(path, true)
    }

    fn open_path(path: &Path, create: bool) -> io::Result<Self> {
        let root = path
            .ancestors()
            .last()
            .filter(|p| p.is_absolute())
            .ok_or_else(|| io::Error::other("relative external directory"))?;
        let mut directory = Self {
            #[cfg(unix)]
            file: sys::open_dir(root)?,
            #[cfg(windows)]
            file: sys::open_pinned_dir(root)?,
            path: root.into(),
            #[cfg(windows)]
            ancestors: Vec::new(),
        };
        directory.check()?;
        for component in path
            .strip_prefix(root)
            .map_err(io::Error::other)?
            .components()
        {
            let Component::Normal(name) = component else {
                return Err(io::Error::other("invalid external directory component"));
            };
            directory = match directory.child(name) {
                Ok(child) => child,
                Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
                    match directory.create_directory(name) {
                        Ok(child) => child,
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                            directory.child(name)?
                        }
                        Err(e) => return Err(e),
                    }
                }
                Err(e) => return Err(e),
            };
        }
        Ok(directory)
    }

    pub(crate) fn child(&self, name: &OsStr) -> io::Result<Self> {
        single_component(name)?;
        self.check()?;
        let path = self.path.join(name);
        #[cfg(unix)]
        let file = native::open_directory(&self.file, name, &path)?;
        #[cfg(windows)]
        let file = sys::open_pinned_dir(&path)?;
        let metadata = file.metadata()?;
        if !metadata.is_dir() || sys::is_link(&metadata) {
            return Err(io::Error::other("external path is a link or non-directory"));
        }
        #[cfg(windows)]
        let ancestors = {
            let mut ancestors = self
                .ancestors
                .iter()
                .map(File::try_clone)
                .collect::<io::Result<Vec<_>>>()?;
            ancestors.push(self.file.try_clone()?);
            ancestors
        };
        let directory = Self {
            file,
            path,
            #[cfg(windows)]
            ancestors,
        };
        directory.check()?;
        Ok(directory)
    }

    pub(crate) fn check(&self) -> io::Result<()> {
        let metadata = self.file.metadata()?;
        if !metadata.is_dir() || sys::is_link(&metadata) {
            return Err(io::Error::other("external directory is not a directory"));
        }
        #[cfg(windows)]
        if !sys::same_file(&self.file, &self.path)? {
            return Err(io::Error::other("external directory changed"));
        }
        Ok(())
    }

    pub(crate) fn verify_path(&self) -> io::Result<()> {
        let current = Self::open(&self.path)?;
        if sys::identity(&current.file)? != sys::identity(&self.file)? {
            return Err(io::Error::other("external directory changed during setup"));
        }
        Ok(())
    }

    pub(in crate::storage) fn names(&self) -> io::Result<Vec<OsString>> {
        self.check()?;
        crate::storage::walk::native::names(&self.file, &self.path)
    }

    pub(in crate::storage) fn sync(&self) -> io::Result<()> {
        self.check()?;
        #[cfg(unix)]
        self.file.sync_all()?;
        Ok(())
    }

    pub(in crate::storage) fn set_permissions(
        &self,
        permissions: std::fs::Permissions,
    ) -> io::Result<()> {
        self.check()?;
        #[cfg(unix)]
        {
            self.file.set_permissions(permissions)
        }
        #[cfg(windows)]
        {
            fs::set_permissions(&self.path, permissions)
        }
    }

    pub(in crate::storage) fn rename_to(
        &self,
        name: &OsStr,
        to: &Self,
        target: &OsStr,
        replace: bool,
    ) -> io::Result<()> {
        single_component(name)?;
        single_component(target)?;
        self.check()?;
        to.check()?;
        crate::storage::walk::directory_rename(self, name, to, &to.path.join(target), replace)
    }

    pub(crate) fn create_directory(&self, name: &OsStr) -> io::Result<Self> {
        single_component(name)?;
        self.check()?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let name = sys::c_path(Path::new(name))?;
            // SAFETY: the parent descriptor is live and name is terminated.
            if unsafe { libc::mkdirat(self.file.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        #[cfg(windows)]
        fs::create_dir(self.path.join(name))?;
        self.child(name)
    }

    pub(crate) fn create_file(&self, name: &OsStr) -> io::Result<File> {
        self.create_file_mode(name, 0o600)
    }

    /// Creation mode is filtered by umask on Unix; Windows inherits its ACL.
    pub(crate) fn create_file_mode(&self, name: &OsStr, mode: u32) -> io::Result<File> {
        single_component(name)?;
        self.check()?;
        #[cfg(unix)]
        {
            use std::os::fd::{AsRawFd, FromRawFd};
            let name = sys::c_path(Path::new(name))?;
            // SAFETY: the parent is live, name is terminated, and mode is supplied for O_CREAT.
            let fd = unsafe {
                libc::openat(
                    self.file.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    mode,
                )
            };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: openat returned a new owned descriptor.
            Ok(unsafe { File::from_raw_fd(fd) })
        }
        #[cfg(windows)]
        {
            let _ = mode;
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(self.path.join(name))
        }
    }

    /// Open without following the leaf. Callers must check the handle's type
    /// before reading; Unix special files are opened non-blocking.
    pub(crate) fn open_read_handle(&self, name: &OsStr) -> io::Result<File> {
        single_component(name)?;
        self.check()?;
        #[cfg(unix)]
        {
            native::open_file(&self.file, name, &self.path.join(name))
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            };
            fs::OpenOptions::new()
                .read(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
                .open(self.path.join(name))
        }
    }

    pub(crate) fn open_file(&self, name: &OsStr) -> io::Result<File> {
        let file = self.open_read_handle(name)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || sys::is_link(&metadata) {
            return Err(io::Error::other("external marker is not a regular file"));
        }
        Ok(file)
    }

    /// Create each parent through its predecessor, refusing preexisting links.
    pub(crate) fn create_relative(&self, relative: &str) -> io::Result<File> {
        let mut components = Path::new(relative).components().peekable();
        let mut parent = None;
        while let Some(component) = components.next() {
            let Component::Normal(name) = component else {
                return Err(io::Error::other("invalid external file path"));
            };
            let directory = parent.as_ref().unwrap_or(self);
            if components.peek().is_none() {
                return directory.create_file(name);
            }
            parent = Some(match directory.create_directory(name) {
                Ok(child) => child,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    directory.child(name)?
                }
                Err(error) => return Err(error),
            });
        }
        Err(io::Error::other("empty external file path"))
    }
}

// Reject native prefix syntax before joining even a single component. Portable
// user-name policy belongs to callers; owned native trees can contain raw names.
pub(in crate::storage) fn single_component(name: &OsStr) -> io::Result<()> {
    if cfg!(windows) && name.as_encoded_bytes().contains(&b':') {
        return Err(io::Error::other("invalid directory capability component"));
    }
    let mut components = Path::new(name).components();
    if matches!(components.next(), Some(Component::Normal(part)) if part == name)
        && components.next().is_none()
    {
        Ok(())
    } else {
        Err(io::Error::other("invalid directory capability component"))
    }
}
