//! Disposable response files: checked workspace paths, no lock and no sync.
use super::{checked_path, sys};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

fn check(root: &Path, path: &Path) -> io::Result<PathBuf> {
    checked_path(root, path, false).map_err(|error| io::Error::other(error.to_string()))
}

pub(crate) fn read(root: &Path, path: &Path) -> io::Result<File> {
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
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || sys::is_link(&metadata) {
        return Err(io::Error::other("cache entry is not a regular file"));
    }
    Ok(file)
}

fn directory(root: &Path) -> io::Result<PathBuf> {
    let mut directory = root.to_path_buf();
    for name in [".cpforge", "cache", "http"] {
        directory.push(name);
        check(root, &directory)?;
        match fs::create_dir(&directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let metadata = fs::symlink_metadata(&directory)?;
        if !metadata.is_dir() || sys::is_link(&metadata) {
            return Err(io::Error::other("invalid response cache directory"));
        }
    }
    Ok(directory)
}

pub(crate) fn replace(root: &Path, path: &Path, header: &[u8], body: &[u8]) -> io::Result<()> {
    let directory = directory(root)?;
    check(root, path)?;
    let (temp, file) = loop {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
        let temp = directory.join(format!(".cpf-tmp-{:032x}", u128::from_le_bytes(random)));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => break (temp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = write_temp(root, path, &temp, file, header, body);
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn write_temp(
    root: &Path,
    path: &Path,
    temp: &Path,
    mut file: File,
    header: &[u8],
    body: &[u8],
) -> io::Result<()> {
    // A fixed little-endian length frames the TOML header, then raw body.
    file.write_all(&(header.len() as u32).to_le_bytes())?;
    file.write_all(header)?;
    file.write_all(body)?;
    drop(file);
    check(root, path)?;
    sys::replace(temp, path)
}

pub(crate) fn remove(root: &Path, path: &Path) -> io::Result<()> {
    check(root, path)?;
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
