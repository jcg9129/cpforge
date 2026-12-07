//! The archive's single-bundle backend. Only this module calls trash 5.2.9.
//! Mount inspection elsewhere uses /proc/self/mountinfo, never libc's shared
//! getmntent/getmntinfo buffers. Calls here are synchronous on the CLI thread.
use super::StorageDirectory;
use std::path::{Path, PathBuf};

/// Check a real ancestor of the bundle, before planning and again before calling.
pub(crate) fn available(path: &Path) -> Result<(), &'static str> {
    #[cfg(any(target_os = "macos", windows))]
    if path.to_str().is_none() {
        return Err("non_utf8_path");
    }
    let directory = existing_directory(path).map_err(|_| "unsafe_parent")?;
    #[cfg(feature = "storage-test-hooks")]
    if std::env::var_os("CPF_STORAGE_TRASH_BACKEND").is_some() {
        let target = test_directory().map_err(|_| "home_trash_unusable")?;
        StorageDirectory::open(&target).map_err(|_| "home_trash_unusable")?;
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        linux_available(directory.path())
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        let _ = directory;
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = directory;
        Err("unsupported_platform")
    }
}

fn existing_directory(path: &Path) -> std::io::Result<StorageDirectory> {
    for parent in path.ancestors() {
        match StorageDirectory::open(parent) {
            Ok(directory) => return Ok(directory),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("missing bundle ancestor"))
}

#[cfg(target_os = "linux")]
fn linux_available(path: &Path) -> Result<(), &'static str> {
    use std::ffi::OsStr;
    use std::io::Write;
    let data_home = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty());
    let home = std::env::var_os("HOME").filter(|v| !v.is_empty());
    // Exactly the 5.2.9 home_trash precedence, including empty variables.
    let trash = if let Some(data) = data_home {
        PathBuf::from(data).join("Trash")
    } else if let Some(home) = home {
        PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("Trash")
    } else {
        return Err("home_trash_unusable");
    };
    let unusable = |_| "home_trash_unusable";
    let trash = if trash.is_absolute() {
        trash
    } else {
        std::env::current_dir().map_err(unusable)?.join(trash)
    };
    let directory = create_directories(&trash).map_err(unusable)?;
    let canonical = std::fs::canonicalize(path).map_err(unusable)?;
    let trash_path = std::fs::canonicalize(directory.path()).map_err(unusable)?;
    let mounts = super::walk::mount_points().map_err(unusable)?;
    // 5.2.9 converts the libc mount names to UTF-8 with unwrap().
    if mounts.iter().any(|m| m.to_str().is_none()) {
        return Err("home_trash_unusable");
    }
    let mount = |p: &Path| {
        mounts
            .iter()
            .filter(|m| p.starts_with(m))
            .max_by_key(|m| m.components().count())
    };
    if mount(&canonical) != mount(&trash_path) {
        return Err("cross_filesystem");
    }
    let bundle_device = super::sys::identity(&StorageDirectory::open(path).map_err(unusable)?.file)
        .map_err(unusable)?
        .0;
    for name in ["files", "info"] {
        let child = match directory.create_directory(OsStr::new(name)) {
            Ok(child) => child,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                directory.child(OsStr::new(name)).map_err(unusable)?
            }
            Err(_) => return Err("home_trash_unusable"),
        };
        if name == "files" {
            let actual = std::fs::canonicalize(child.path()).map_err(unusable)?;
            if mount(&canonical) != mount(&actual)
                || super::sys::identity(&child.file).map_err(unusable)?.0 != bundle_device
            {
                return Err("cross_filesystem");
            }
        }
        let mut bits = [0; 8];
        getrandom::fill(&mut bits).map_err(|_| "home_trash_unusable")?;
        let probe = format!(".cpf-probe-{:016x}", u64::from_le_bytes(bits));
        let mut file = child.create_file(OsStr::new(&probe)).map_err(unusable)?;
        let result = file.write_all(b"cpf trash probe");
        drop(file);
        let removed = std::fs::remove_file(child.path().join(probe));
        result.map_err(unusable)?;
        removed.map_err(unusable)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn create_directories(path: &Path) -> std::io::Result<StorageDirectory> {
    let root = path
        .ancestors()
        .last()
        .filter(|p| p.is_absolute())
        .ok_or_else(|| std::io::Error::other("relative trash home"))?;
    let mut parent = StorageDirectory::open(root)?;
    for part in path
        .strip_prefix(root)
        .map_err(std::io::Error::other)?
        .components()
    {
        let std::path::Component::Normal(name) = part else {
            return Err(std::io::Error::other("invalid trash home"));
        };
        parent = match parent.create_directory(name) {
            Ok(child) => child,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => parent.child(name)?,
            Err(e) => return Err(e),
        };
    }
    Ok(parent)
}

#[derive(Debug)]
pub(crate) struct BackendError {
    pub sharing: bool,
    pub message: String,
}

pub(crate) fn delete(bundle: &Path, items: &[PathBuf]) -> Result<(), BackendError> {
    #[cfg(feature = "storage-test-hooks")]
    if let Some(mode) = std::env::var_os("CPF_STORAGE_TRASH_BACKEND") {
        return test_delete(bundle, items, &mode.to_string_lossy());
    }
    let _ = items;
    let context = ::trash::TrashContext::new();
    #[cfg(target_os = "macos")]
    let context = {
        use ::trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut context = context;
        context.set_delete_method(DeleteMethod::NsFileManager);
        context
    };
    // Some Windows COM setup failures panic inside 5.2.9. They are ambiguous
    // backend outcomes too: the caller must reconcile before using quarantine.
    let result = std::panic::catch_unwind(|| context.delete(bundle)).map_err(|_| BackendError {
        sharing: false,
        message: "trash backend panicked".into(),
    })?;
    result.map_err(|e| {
        // HRESULT_FROM_WIN32(ERROR_SHARING_VIOLATION), or a raw Win32 code.
        let sharing = cfg!(windows)
            && matches!(&e, ::trash::Error::Os { code, .. } if *code == 32 || *code as u32 == 0x8007_0020);
        // IFileOperation sometimes reports only "aborted" through the crate.
        // Diagnose sharing without moving anything; reconciliation still checks
        // that the entire bundle is intact before allowing the single retry.
        #[cfg(windows)]
        let sharing = sharing || items.iter().any(|path| {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            std::fs::OpenOptions::new()
                .access_mode(0x0001_0000) // DELETE access; no write or deletion.
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
                .is_err_and(|error| error.raw_os_error() == Some(32))
        });
        BackendError { sharing, message: e.to_string() }
    })
}

#[cfg(feature = "storage-test-hooks")]
fn test_directory() -> std::io::Result<PathBuf> {
    std::env::var_os("CPF_STORAGE_TRASH_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| std::io::Error::other("missing test trash directory"))
}

#[cfg(feature = "storage-test-hooks")]
fn test_delete(bundle: &Path, items: &[PathBuf], mode: &str) -> Result<(), BackendError> {
    test_move(bundle, items, mode).map_err(|e| BackendError {
        sharing: false,
        message: e.to_string(),
    })?;
    if matches!(mode, "success" | "partial-success") {
        Ok(())
    } else {
        Err(BackendError {
            sharing: matches!(mode, "sharing-error" | "partial-sharing"),
            message: "test trash error".into(),
        })
    }
}

#[cfg(feature = "storage-test-hooks")]
fn test_move(bundle: &Path, items: &[PathBuf], mode: &str) -> std::io::Result<()> {
    let target = test_directory()?.join(
        bundle
            .file_name()
            .ok_or_else(|| std::io::Error::other("missing bundle name"))?,
    );
    match mode {
        "success" | "all-error" => {
            let object = super::cleanup_inspect(bundle)?.object;
            super::cleanup_move(bundle, &target, &object)?;
        }
        "partial" | "partial-success" | "partial-sharing" => {
            let count = std::env::var("CPF_STORAGE_TRASH_COUNT")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(1);
            for path in items.iter().take(count) {
                let object = super::cleanup_inspect(path)?.object;
                super::cleanup_move(
                    path,
                    &path
                        .strip_prefix(bundle)
                        .map_err(std::io::Error::other)?
                        .components()
                        .fold(target.clone(), |p, c| p.join(c)),
                    &object,
                )?;
            }
        }
        "error" | "sharing-error" => {}
        _ => return Err(std::io::Error::other("unknown test trash mode")),
    }
    Ok(())
}
