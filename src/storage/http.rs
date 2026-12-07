//! Filesystem boundary for the host permit; no workspace lock or recovery.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use super::{checked_path, sys};

pub(crate) fn directory(base: &Path) -> io::Result<PathBuf> {
    if !base.is_absolute() {
        return Err(io::Error::other("cache base must be absolute"));
    }
    // Resolve the existing ancestor once, as for a workspace root. Every new
    // component and the structural http directory are then checked at use.
    let mut ancestor = base;
    let mut missing = Vec::new();
    while !ancestor.try_exists()? {
        missing.push(
            ancestor
                .file_name()
                .ok_or_else(|| io::Error::other("cache base"))?,
        );
        ancestor = ancestor
            .parent()
            .ok_or_else(|| io::Error::other("cache base"))?;
    }
    let mut root = fs::canonicalize(ancestor)?;
    for name in missing
        .into_iter()
        .rev()
        .chain(std::iter::once(std::ffi::OsStr::new("http")))
    {
        root.push(name);
        match fs::create_dir(&root) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let metadata = fs::symlink_metadata(&root)?;
        if !metadata.is_dir() || sys::is_link(&metadata) {
            return Err(io::Error::other("invalid permit directory"));
        }
    }
    Ok(root)
}

pub(crate) fn refused_filesystem(path: &Path) -> io::Result<bool> {
    #[cfg(target_os = "linux")]
    {
        let path = sys::c_path(path)?;
        let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: path is terminated, and stat points to writable storage.
        if unsafe { libc::statfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: successful statfs initialized the structure.
        Ok(refused_linux(unsafe { stat.assume_init() }.f_type as u64))
    }
    #[cfg(target_os = "macos")]
    {
        let path = sys::c_path(path)?;
        let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: path is terminated, and stat points to writable storage.
        if unsafe { libc::statfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: successful statfs initializes the terminated filesystem name.
        let stat = unsafe { stat.assume_init() };
        let name = unsafe { std::ffi::CStr::from_ptr(stat.f_fstypename.as_ptr()) };
        Ok(refused_macos(name.to_bytes()))
    }
    #[cfg(windows)]
    {
        use std::{os::windows::ffi::OsStrExt, path::Prefix};
        if path.components().any(|part| {
            matches!(part, std::path::Component::Prefix(prefix)
            if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)))
        }) {
            return Ok(refused_windows(false, true));
        }
        let root = path
            .ancestors()
            .last()
            .ok_or_else(|| io::Error::other("drive root"))?;
        let mut wide: Vec<u16> = root.as_os_str().encode_wide().collect();
        if wide.last() != Some(&92) {
            wide.push(92);
        }
        wide.push(0);
        // SAFETY: wide is a live, terminated drive root.
        Ok(refused_windows(
            unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(wide.as_ptr()) } == 4,
            false,
        ))
    }
}

#[cfg(any(target_os = "linux", feature = "http-test-hooks", test))]
pub(crate) fn refused_linux(kind: u64) -> bool {
    matches!(
        kind,
        0x6969 | 0x517b | 0xff534d42 | 0xfe534d42 | 0x5346414f | 0x00c36400 | 0x01021997
    )
}

#[cfg(any(target_os = "macos", feature = "http-test-hooks"))]
pub(crate) fn refused_macos(name: &[u8]) -> bool {
    matches!(name, b"nfs" | b"smbfs" | b"afpfs" | b"webdav")
}
#[cfg(any(windows, feature = "http-test-hooks"))]
pub(crate) fn refused_windows(remote: bool, unc: bool) -> bool {
    remote || unc
}

pub(crate) fn open_lock(path: &Path) -> io::Result<File> {
    match sys::open_lease(path, true) {
        Ok(file) => Ok(file),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => sys::open_lease(path, false),
        Err(error) => Err(error),
    }
}

pub(crate) fn try_lock(file: &File, path: &Path) -> io::Result<bool> {
    if !sys::try_lock(file)? {
        return Ok(false);
    }
    match sys::same_file(file, path) {
        Ok(true) => Ok(true),
        result => {
            sys::unlock(file);
            result.and_then(|_| Err(io::Error::other("permit lock identity changed")))
        }
    }
}

pub(crate) fn unlock(file: &File) {
    sys::unlock(file);
}

fn check(root: &Path, path: &Path) -> io::Result<()> {
    checked_path(root, path, false)
        .map(|_| ())
        .map_err(|error| io::Error::other(error.to_string()))
}

pub(crate) fn read(root: &Path, path: &Path) -> io::Result<Option<Vec<u8>>> {
    check(root, path)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || sys::is_link(&metadata) {
        return Err(io::Error::other("permit state is not a regular file"));
    }
    // A hand-edited malformed record cannot force an unbounded allocation.
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

/// Rename is the commit point. Directory-sync failure is returned as a warning.
/// The caller renders immediately before writing, using one wall-clock read.
pub(crate) fn replace(
    root: &Path,
    path: &Path,
    render: impl FnOnce() -> Vec<u8>,
) -> io::Result<bool> {
    check(root, path)?;
    let (temp, file) = loop {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
        let mut name = String::from(".cpf-tmp-");
        use std::fmt::Write as _;
        for byte in random {
            write!(name, "{byte:02x}").expect("String formatting");
        }
        let temp = root.join(name);
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => break (temp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = write_temp(file, root, path, &temp, render);
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn write_temp(
    mut file: File,
    root: &Path,
    path: &Path,
    temp: &Path,
    render: impl FnOnce() -> Vec<u8>,
) -> io::Result<bool> {
    #[cfg(unix)]
    let permissions = match fs::symlink_metadata(path) {
        Ok(metadata) => Some(metadata.permissions()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    #[cfg(unix)]
    if let Some(mode) = &permissions {
        file.set_permissions(mode.clone())?;
    }
    file.write_all(&render())?;
    #[cfg(unix)]
    if let Some(mode) = permissions {
        file.set_permissions(mode)?;
    }
    sys::sync_file(&file)?;
    drop(file);
    check(root, path)?;
    sys::replace(temp, path)?;
    Ok(sys::sync_dir(root).is_err())
}
