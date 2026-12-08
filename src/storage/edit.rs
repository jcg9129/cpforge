//! Optimistic shared-record edits under a borrowed workspace lock.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use toml_edit::DocumentMut;

use super::{
    Cleanup, Conflict, ErrorKind, Published, StorageError, WorkspaceGuard, atomic_replace, sys,
};

/// Every error is pre-commit. Conflicts retain any failed temp cleanup warning.
#[derive(Debug)]
pub enum EditError<E> {
    Storage(StorageError),
    Conflict {
        conflict: Conflict,
        cleanup: Cleanup,
        /// A temp from the first attempt whose removal failed.
        previous_cleanup: Cleanup,
    },
    /// A non-conflict error on replay, with the first attempt's cleanup warning.
    Replay {
        error: Box<EditError<E>>,
        cleanup: Cleanup,
    },
    NotSingleRegularFile {
        path: PathBuf,
    },
    TooLarge {
        path: PathBuf,
    },
    Encoding(std::str::Utf8Error),
    Parse(toml_edit::TomlError),
    Check(E),
    Operations(E),
}

impl<E: fmt::Display> fmt::Display for EditError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage(error) => fmt::Display::fmt(error, f),
            Self::Conflict {
                conflict,
                cleanup,
                previous_cleanup,
            } => {
                write!(
                    f,
                    "{conflict}; cleanup: {cleanup:?}; previous cleanup: {previous_cleanup:?}"
                )
            }
            Self::Replay { error, cleanup } => {
                write!(f, "{error}; previous cleanup: {cleanup:?}")
            }
            Self::NotSingleRegularFile { path } => {
                write!(f, "{} is not a regular file with one link", path.display())
            }
            Self::TooLarge { path } => write!(
                f,
                "{} is malformed: record exceeds the {}-byte size limit",
                path.display(),
                super::RECORD_SIZE_LIMIT
            ),
            Self::Encoding(error) => fmt::Display::fmt(error, f),
            Self::Parse(error) => fmt::Display::fmt(error, f),
            Self::Check(error) => write!(f, "record check failed: {error}"),
            Self::Operations(error) => write!(f, "record edit failed: {error}"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for EditError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Storage(error) => Some(error),
            Self::Conflict { conflict, .. } => Some(conflict),
            Self::Replay { error, .. } => Some(error.as_ref()),
            Self::Encoding(error) => Some(error),
            Self::Parse(error) => Some(error),
            Self::Check(error) | Self::Operations(error) => Some(error),
            Self::NotSingleRegularFile { .. } | Self::TooLarge { .. } => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Baseline {
    bytes: Vec<u8>,
    length: u64,
    hash: [u8; 32],
    identity: [u64; 2],
    file_type: fs::FileType,
    links: u64,
}

fn read_baseline<E>(guard: &WorkspaceGuard<'_>, path: &Path) -> Result<Baseline, EditError<E>> {
    let path = guard.check_path(path).map_err(EditError::Storage)?;
    let metadata = fs::symlink_metadata(&path)
        .map_err(|error| EditError::Storage(StorageError::io(&path, error)))?;
    if sys::is_link(&metadata) || !metadata.is_file() {
        return Err(EditError::NotSingleRegularFile { path });
    }
    let mut open = OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NONBLOCK also prevents a raced FIFO from blocking before fstat.
        open.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        open.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    }
    let file = open
        .open(&path)
        .map_err(|error| EditError::Storage(StorageError::io(&path, error)))?;
    let metadata = file
        .metadata()
        .map_err(|error| EditError::Storage(StorageError::io(&path, error)))?;
    let (identity, links) = identity_and_links(&file)
        .map_err(|error| EditError::Storage(StorageError::io(&path, error)))?;
    if sys::is_link(&metadata) || !metadata.is_file() || links != 1 {
        return Err(EditError::NotSingleRegularFile { path });
    }
    if metadata.len() > super::RECORD_SIZE_LIMIT as u64 {
        return Err(EditError::TooLarge { path });
    }
    let mut bytes = Vec::new();
    file.take(super::RECORD_SIZE_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| EditError::Storage(StorageError::io(&path, error)))?;
    if bytes.len() > super::RECORD_SIZE_LIMIT {
        return Err(EditError::TooLarge { path });
    }
    Ok(Baseline {
        hash: Sha256::digest(&bytes).into(),
        bytes,
        length: metadata.len(),
        identity,
        file_type: metadata.file_type(),
        links,
    })
}

fn identity_and_links(file: &File) -> std::io::Result<([u64; 2], u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = file.metadata()?;
        Ok(([metadata.dev(), metadata.ino()], metadata.nlink()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns a live handle; info is writable for this call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok((
            [
                u64::from(info.dwVolumeSerialNumber),
                (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
            ],
            u64::from(info.nNumberOfLinks),
        ))
    }
}

/// A shared-record edit whose exact output can be journalled before publication.
#[derive(Debug)]
pub(crate) struct PreparedEdit {
    path: PathBuf,
    baseline: Baseline,
    output: String,
}

impl PreparedEdit {
    pub(crate) fn bytes(&self) -> &[u8] {
        self.output.as_bytes()
    }

    pub(crate) fn publish<E>(
        self,
        guard: &WorkspaceGuard<'_>,
        mut validate: impl FnMut() -> Result<(), Conflict>,
    ) -> Result<Published, EditError<E>> {
        let unchanged =
            || read_baseline::<E>(guard, &self.path).is_ok_and(|now| now == self.baseline);
        let mut check = || {
            if !unchanged() {
                return Err(Conflict {
                    path: self.path.clone(),
                });
            }
            validate()
        };
        if self.bytes() == self.baseline.bytes.as_slice() {
            check().map_err(|conflict| EditError::Conflict {
                conflict,
                cleanup: Cleanup::Done,
                previous_cleanup: Cleanup::Done,
            })?;
            return Ok(Published {
                committed: false,
                durability: super::Durability::Ok,
                cleanup: Cleanup::Done,
            });
        }
        atomic_replace(guard, &self.path, self.bytes(), &mut check).map_err(|error| {
            if matches!(&error.kind, ErrorKind::Conflict(_)) || !unchanged() {
                EditError::Conflict {
                    conflict: Conflict {
                        path: self.path.clone(),
                    },
                    cleanup: error.cleanup,
                    previous_cleanup: Cleanup::Done,
                }
            } else {
                EditError::Storage(error)
            }
        })
    }
}

/// Expected hashes are checked against the raw baseline, before applying ops.
pub(crate) fn prepare_toml<E>(
    guard: &WorkspaceGuard<'_>,
    path: &Path,
    expected: Option<&str>,
    check: impl FnOnce(&DocumentMut) -> Result<(), E>,
    ops: impl FnOnce(&mut DocumentMut) -> Result<(), E>,
) -> Result<PreparedEdit, EditError<E>> {
    let path = guard.check_path(path).map_err(EditError::Storage)?;
    let baseline = read_baseline(guard, &path)?;
    if expected.is_some_and(|hash| hash != format!("{:x}", Sha256::digest(&baseline.bytes))) {
        return Err(EditError::Conflict {
            conflict: Conflict { path },
            cleanup: Cleanup::Done,
            previous_cleanup: Cleanup::Done,
        });
    }
    #[cfg(feature = "storage-test-hooks")]
    if let Some(hook) = guard.test_hooks.edit_after_read {
        hook(&path);
    }
    let text = std::str::from_utf8(&baseline.bytes).map_err(EditError::Encoding)?;
    let mut doc = text.parse::<DocumentMut>().map_err(EditError::Parse)?;
    check(&doc).map_err(EditError::Check)?;
    ops(&mut doc).map_err(EditError::Operations)?;
    let output = render_edited_toml(text, &doc);
    if output.len() > super::RECORD_SIZE_LIMIT {
        return Err(EditError::TooLarge { path });
    }
    Ok(PreparedEdit {
        path,
        baseline,
        output,
    })
}

/// Edit a fresh TOML document, checking its schema before applying operations.
/// An unchanged document is validated but never rewritten (`committed = false`).
/// Untouched items retain their original formatting and comments. Neither this
/// primitive nor its caller callbacks retry on Conflict. `check` and `ops` must
/// be replayable functions without external side effects (also when used with
/// [`edit_toml_replay`]); edits belong only in the supplied document.
///
/// Final validation compares bytes, length, SHA-256, identity, type and link
/// count before every rename attempt. This is not compare-and-swap: an editor
/// can still save between validation and rename. Cooperating library users are
/// serialized by the guard. Unix mode is preserved by [`atomic_replace`].
pub fn edit_toml<E>(
    guard: &WorkspaceGuard<'_>,
    path: impl AsRef<Path>,
    check: impl Fn(&DocumentMut) -> Result<(), E>,
    ops: impl Fn(&mut DocumentMut) -> Result<(), E>,
) -> Result<Published, EditError<E>> {
    edit_toml_scoped(guard, path.as_ref(), check, ops, false)
}

fn edit_toml_scoped<E>(
    guard: &WorkspaceGuard<'_>,
    path: &Path,
    check: impl Fn(&DocumentMut) -> Result<(), E>,
    ops: impl Fn(&mut DocumentMut) -> Result<(), E>,
    organisation: bool,
) -> Result<Published, EditError<E>> {
    let path = guard.check_path(path).map_err(EditError::Storage)?;
    let baseline = read_baseline(guard, &path)?;
    #[cfg(feature = "storage-test-hooks")]
    if let Some(hook) = guard.test_hooks.edit_after_read {
        hook(&path);
    }
    let text = std::str::from_utf8(&baseline.bytes).map_err(EditError::Encoding)?;
    let mut document = text.parse::<DocumentMut>().map_err(EditError::Parse)?;
    check(&document).map_err(EditError::Check)?;
    let before = document.to_string();
    ops(&mut document).map_err(EditError::Operations)?;
    let rendered = document.to_string();
    let unchanged = || read_baseline::<E>(guard, &path).is_ok_and(|current| current == baseline);
    if before == rendered {
        if !unchanged() {
            return Err(EditError::Conflict {
                conflict: Conflict { path },
                cleanup: Cleanup::Done,
                previous_cleanup: Cleanup::Done,
            });
        }
        return Ok(Published {
            committed: false,
            durability: super::Durability::Ok,
            cleanup: Cleanup::Done,
        });
    }
    let output = render_edited_toml(text, &document);
    if output.len() > super::RECORD_SIZE_LIMIT {
        return Err(EditError::TooLarge { path });
    }
    let mut first_validation = true;
    let result = super::publish::replace_with_commit(
        guard,
        &path,
        output.as_bytes(),
        || {
            if organisation && first_validation {
                super::crash::barrier("org.before_validation");
                first_validation = false;
            }
            if !unchanged() {
                return Err(Conflict { path: path.clone() });
            }
            if organisation {
                super::crash::point("org.edit_validated");
            }
            super::crash::point("edit_toml.validated");
            Ok(())
        },
        || {
            if organisation {
                super::crash::point("org.edit_committed");
            }
        },
    );
    match result {
        Ok(published) => {
            super::crash::point("edit_toml.published");
            Ok(published)
        }
        Err(error) => {
            // A type change may be noticed while preparing the temp (e.g. when
            // copying its Unix mode), before the final validation is reached.
            if matches!(&error.kind, ErrorKind::Conflict(_)) || !unchanged() {
                Err(EditError::Conflict {
                    conflict: Conflict { path },
                    cleanup: error.cleanup,
                    previous_cleanup: Cleanup::Done,
                })
            } else {
                Err(EditError::Storage(error))
            }
        }
    }
}

/// Explicitly opt into one replay after Conflict: at most two attempts total.
/// Each attempt reads afresh, parses and rechecks the schema, then reapplies the
/// operations. Both callbacks must have no external side effects. A second
/// Conflict is returned. Cleanup warnings from the first attempt survive in
/// the publication result, the second Conflict, or [`EditError::Replay`].
pub fn edit_toml_replay<E>(
    guard: &WorkspaceGuard<'_>,
    path: impl AsRef<Path>,
    check: impl Fn(&DocumentMut) -> Result<(), E>,
    ops: impl Fn(&mut DocumentMut) -> Result<(), E>,
) -> Result<Published, EditError<E>> {
    replay_scoped(guard, path.as_ref(), check, ops, false)
}

pub(crate) fn edit_organisation<E>(
    guard: &WorkspaceGuard<'_>,
    path: &Path,
    check: impl Fn(&DocumentMut) -> Result<(), E>,
    ops: impl Fn(&mut DocumentMut) -> Result<(), E>,
) -> Result<Published, EditError<E>> {
    replay_scoped(guard, path, check, ops, true)
}

fn replay_scoped<E>(
    guard: &WorkspaceGuard<'_>,
    path: &Path,
    check: impl Fn(&DocumentMut) -> Result<(), E>,
    ops: impl Fn(&mut DocumentMut) -> Result<(), E>,
    organisation: bool,
) -> Result<Published, EditError<E>> {
    let cleanup = match edit_toml_scoped(guard, path, &check, &ops, organisation) {
        Err(EditError::Conflict { cleanup, .. }) => cleanup,
        result => return result,
    };
    match edit_toml_scoped(guard, path, check, ops, organisation) {
        Ok(mut published) => {
            // Replacement commits by rename, so its own temp name is gone.
            published.cleanup = cleanup;
            Ok(published)
        }
        Err(mut error) => {
            if cleanup == Cleanup::Done {
                return Err(error);
            }
            if let EditError::Conflict {
                previous_cleanup, ..
            } = &mut error
            {
                *previous_cleanup = cleanup;
                Err(error)
            } else {
                Err(EditError::Replay {
                    error: Box::new(error),
                    cleanup,
                })
            }
        }
    }
}

/// Render a data-only edit with the same line-ending preservation as publication.
/// toml_edit normalizes CRLF and supplies a final newline; unchanged lines retain
/// their original spelling and changed lines use the original newline style.
pub(crate) fn render_edited_toml(original: &str, document: &DocumentMut) -> String {
    let rendered = document.to_string();
    let preserved = preserve_lines(original, &rendered);
    let same = preserved.parse::<DocumentMut>().is_ok_and(|parsed| {
        parsed.to_string().replace("\r\n", "\n") == rendered.replace("\r\n", "\n")
    });
    if same { preserved } else { rendered }
}

fn preserve_lines(original: &str, rendered: &str) -> String {
    use std::collections::{HashMap, VecDeque};

    let (bom, original) = original
        .strip_prefix('\u{feff}')
        .map_or(("", original), |text| ("\u{feff}", text));
    let newline = original.find('\n').map_or("\n", |index| {
        if original[..index].ends_with('\r') {
            "\r\n"
        } else {
            "\n"
        }
    });
    let mut lines: HashMap<String, VecDeque<&str>> = HashMap::new();
    for line in original.split_inclusive('\n') {
        lines
            .entry(line_key(line).to_owned())
            .or_default()
            .push_back(line);
    }
    let mut output = String::from(bom);
    let mut rendered_lines = rendered.split_inclusive('\n').peekable();
    while let Some(line) = rendered_lines.next() {
        // Rendered decor may keep an original `\r` before the newline; it is
        // never written again in front of the chosen newline.
        let key = line_key(line);
        if let Some(raw) = lines.get_mut(key).and_then(VecDeque::pop_front) {
            output.push_str(raw);
            if !raw.ends_with('\n') && rendered_lines.peek().is_some() {
                output.push_str(newline);
            }
        } else {
            output.push_str(key);
            if line.ends_with('\n') {
                output.push_str(newline);
            }
        }
    }
    output
}

// A line without its terminator: the trailing `\n` and one `\r` before it.
fn line_key(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

/// Byte-preserving text edit (storage §5.5): the same baseline read, checks
/// and final validation as [`edit_toml`], without TOML parsing. `ops` maps the
/// whole baseline to the new bytes and must be replayable; the caller owns the
/// edited region. Every validation (also each Windows retry) re-reads the
/// baseline and compares bytes, length, hash, identity, type and link count.
pub fn edit_text<E>(
    guard: &WorkspaceGuard<'_>,
    path: impl AsRef<Path>,
    ops: impl Fn(&[u8]) -> Result<Vec<u8>, E>,
) -> Result<Published, EditError<E>> {
    let path = guard.check_path(path).map_err(EditError::Storage)?;
    let baseline = read_baseline(guard, &path)?;
    #[cfg(feature = "storage-test-hooks")]
    if let Some(hook) = guard.test_hooks.edit_after_read {
        hook(&path);
    }
    let output = ops(&baseline.bytes).map_err(EditError::Operations)?;
    if output.len() > super::RECORD_SIZE_LIMIT {
        return Err(EditError::TooLarge { path });
    }
    let unchanged = || read_baseline::<E>(guard, &path).is_ok_and(|current| current == baseline);
    if output == baseline.bytes {
        if !unchanged() {
            return Err(EditError::Conflict {
                conflict: Conflict { path },
                cleanup: Cleanup::Done,
                previous_cleanup: Cleanup::Done,
            });
        }
        return Ok(Published {
            committed: false,
            durability: super::Durability::Ok,
            cleanup: Cleanup::Done,
        });
    }
    let result = atomic_replace(guard, &path, &output, || {
        if !unchanged() {
            return Err(Conflict { path: path.clone() });
        }
        Ok(())
    });
    result.map_err(|error| {
        if matches!(&error.kind, ErrorKind::Conflict(_)) || !unchanged() {
            EditError::Conflict {
                conflict: Conflict { path: path.clone() },
                cleanup: error.cleanup,
                previous_cleanup: Cleanup::Done,
            }
        } else {
            EditError::Storage(error)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{Durability, WorkspaceLock};
    use std::collections::BTreeMap;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let mut random = [0; 16];
            getrandom::fill(&mut random).unwrap();
            let path = std::env::temp_dir().join(format!(
                "cpforge-prepared-{:032x}",
                u128::from_le_bytes(random)
            ));
            fs::create_dir(&path).unwrap();
            let path = crate::storage::paths::plain(&fs::canonicalize(path).unwrap());
            fs::create_dir(path.join("records")).unwrap();
            Self(path)
        }
        fn path(&self) -> PathBuf {
            self.0.join("records").join("problem.toml")
        }
        fn tree(&self) -> BTreeMap<std::ffi::OsString, Vec<u8>> {
            fs::read_dir(self.0.join("records"))
                .unwrap()
                .map(|e| {
                    let e = e.unwrap();
                    (e.file_name(), fs::read(e.path()).unwrap())
                })
                .collect()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    const ORIGINAL: &str = "# header\r\nschema = 1\r\n[problem] # comment\r\ntitle = 'Old' # title\r\n[user]\r\nodd  =  'keep' # decor\r\n";
    fn prepare(guard: &WorkspaceGuard<'_>, path: &Path) -> PreparedEdit {
        prepare_toml(
            guard,
            path,
            None,
            |_| Ok::<_, String>(()),
            |doc| {
                doc["problem"]["title"] = toml_edit::value("New");
                Ok(())
            },
        )
        .unwrap()
    }

    #[test]
    fn prepared_edit_preserves_exact_bytes_and_baseline() {
        let f = Fixture::new();
        fs::write(f.path(), ORIGINAL).unwrap();
        let lock = WorkspaceLock::new(&f.0).unwrap();
        let guard = lock
            .acquire("prepared bytes and retained baseline")
            .unwrap();
        let before = f.tree();
        let edit = prepare(&guard, &f.path());
        let output = edit.bytes().to_vec();
        assert_eq!(f.tree(), before);
        assert!(
            std::str::from_utf8(&output)
                .unwrap()
                .contains("[user]\r\nodd  =  'keep' # decor\r\n")
        );
        let after_hash = format!("{:x}", Sha256::digest(&output));
        let published = edit.publish::<String>(&guard, || Ok(())).unwrap();
        assert!(published.committed);
        assert!(matches!(published.durability, Durability::Ok));
        assert_eq!(published.cleanup, Cleanup::Done);
        assert_eq!(fs::read(f.path()).unwrap(), output);
        assert_eq!(
            format!("{:x}", Sha256::digest(fs::read(f.path()).unwrap())),
            after_hash
        );
        let unchanged =
            prepare_toml(&guard, &f.path(), None, |_| Ok::<_, String>(()), |_| Ok(())).unwrap();
        assert_eq!(unchanged.bytes(), unchanged.baseline.bytes);
        let before = f.tree();
        let unchanged = unchanged.publish::<String>(&guard, || Ok(())).unwrap();
        assert!(!unchanged.committed);
        assert!(matches!(unchanged.durability, Durability::Ok));
        assert_eq!(unchanged.cleanup, Cleanup::Done);
        assert_eq!(f.tree(), before);
        fs::write(f.path(), ORIGINAL).unwrap();
        let edit = prepare(&guard, &f.path());
        let before = f.tree();
        drop(edit);
        assert_eq!(f.tree(), before);
        let edit = prepare(&guard, &f.path());
        let save = ORIGINAL.replace("Old", "Editor");
        fs::write(f.path(), &save).unwrap();
        assert!(matches!(
            edit.publish::<String>(&guard, || Ok(())).unwrap_err(),
            EditError::Conflict {
                cleanup: Cleanup::Done,
                ..
            }
        ));
        assert_eq!(
            f.tree(),
            BTreeMap::from([(std::ffi::OsString::from("problem.toml"), save.into_bytes())])
        );
    }

    #[cfg(all(windows, feature = "storage-test-hooks"))]
    #[test]
    fn prepared_windows_retry_keeps_the_original_baseline() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
        fn save(path: &Path, attempt: usize) {
            assert_eq!(attempt, 1);
            fs::write(path, ORIGINAL.replace("Old", "Editor")).unwrap();
        }
        let f = Fixture::new();
        fs::write(f.path(), ORIGINAL).unwrap();
        let blocker = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(f.path())
            .unwrap();
        let lock = WorkspaceLock::new(&f.0).unwrap();
        let guard = lock
            .acquire_with_options(
                "prepared retry baseline",
                crate::storage::LockOptions {
                    test_hooks: crate::storage::TestHooks {
                        replace_after_failure: Some(save),
                        ..crate::storage::TestHooks::default()
                    },
                    ..crate::storage::LockOptions::default()
                },
            )
            .unwrap();
        let edit = prepare(&guard, &f.path());
        assert!(matches!(
            edit.publish::<String>(&guard, || Ok(())).unwrap_err(),
            EditError::Conflict {
                cleanup: Cleanup::Done,
                ..
            }
        ));
        drop(blocker);
        assert_eq!(
            f.tree(),
            BTreeMap::from([(
                std::ffi::OsString::from("problem.toml"),
                ORIGINAL.replace("Old", "Editor").into_bytes()
            )])
        );
    }
}
