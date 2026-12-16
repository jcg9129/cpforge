//! External submit scratch is reclaimed only through its owning inactive job.
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use toml_edit::Item;

use super::{Record, StorageError, checked_path, read_tool_record};

pub(crate) mod directory;

use directory::Directory;

#[derive(Debug)]
pub(crate) struct External {
    pub base: PathBuf,
    pub name: String,
    pub token: String,
    pub job: String,
}

pub(crate) fn read(job: &Path) -> Record<External, String> {
    let path = job.join("submit").join("external.toml");
    let root = job.ancestors().last().expect("absolute job path");
    if let Err(error) = checked_path(root, &path, false) {
        // Keep native I/O codes: unlocked reclamation must distinguish a
        // transient Windows delete-pending ancestor from a permanent refusal.
        return Record::Unreadable(match error {
            StorageError {
                kind: super::ErrorKind::Io { source, .. },
                ..
            } => source,
            error => io::Error::other(error),
        });
    }
    read_tool_record(path, 1, |doc| {
        if doc
            .iter()
            .any(|(key, _)| !["schema", "base", "name", "token", "job"].contains(&key))
        {
            return Err("unknown external record key".into());
        }
        let string = |key| {
            doc.get(key)
                .and_then(Item::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("missing external {key}"))
        };
        let name = string("name")?;
        let token = string("token")?;
        let id = string("job")?;
        let suffix = name
            .strip_prefix("cpforge-submit-")
            .ok_or("invalid external name")?;
        if !hex128(suffix) || !hex128(&token) || suffix == token {
            return Err("invalid external name or token".into());
        }
        super::job::JobId::parse(&id).map_err(|e| e.to_string())?;
        let owner = job.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if owner.strip_prefix(".reclaim-").unwrap_or(owner) != id {
            return Err("external record names another job".into());
        }
        let native = doc
            .get("base")
            .and_then(Item::as_table_like)
            .ok_or("missing external base")?;
        if native.len() != 1 {
            return Err("external base needs one native representation".into());
        }
        let base = if let Some(text) = native.get("text").and_then(Item::as_str) {
            PathBuf::from(text)
        } else if let Some(text) = native.get("bytes_b64").and_then(Item::as_str) {
            let bytes = crate::report::wire::decode_base64(text).map_err(|e| e.to_string())?;
            let path = raw_path(bytes)?;
            if path.to_str().is_some() {
                return Err("Unicode external base must use text".into());
            }
            path
        } else {
            return Err("invalid native external base".into());
        };
        if !base.is_absolute()
            || base
                .components()
                .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
            || base.as_os_str().as_encoded_bytes().contains(&0)
        {
            return Err("external base must be an absolute canonical path".into());
        }
        let workspace = job.ancestors().nth(3).ok_or("invalid job location")?;
        if inside(&base, workspace) {
            return Err("external base is inside the workspace".into());
        }
        Ok(External {
            base,
            name,
            token,
            job: id,
        })
    })
}

fn inside(path: &Path, parent: &Path) -> bool {
    let path = super::paths::comparable(path);
    let parent = super::paths::comparable(parent);
    path.components().count() >= parent.components().count()
        && path.components().zip(parent.components()).all(|(a, b)| {
            let a = crate::report::wire::native_bytes(a.as_os_str());
            let b = crate::report::wire::native_bytes(b.as_os_str());
            if cfg!(target_os = "linux") {
                a == b
            } else {
                a.eq_ignore_ascii_case(&b)
            }
        })
}

fn hex128(text: &str) -> bool {
    text.len() == 32
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn raw_path(bytes: Vec<u8>) -> Result<PathBuf, String> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(std::ffi::OsString::from_vec(bytes).into())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        if !bytes.len().is_multiple_of(2) {
            return Err("external base has incomplete WTF-16LE".into());
        }
        let units: Vec<_> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        Ok(std::ffi::OsString::from_wide(&units).into())
    }
}

impl External {
    pub fn path(&self) -> PathBuf {
        self.base.join(&self.name)
    }

    fn open(&self) -> io::Result<Option<(Directory, Directory)>> {
        let result: io::Result<(Directory, Directory)> = (|| {
            let base = Directory::open(&self.base)?;
            let directory = base.child(std::ffi::OsStr::new(&self.name))?;
            Ok((base, directory))
        })();
        match result {
            Ok(opened) => Ok(Some(opened)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn state(&self) -> &'static str {
        match self.open() {
            Ok(None) => "absent",
            Ok(Some((_, directory))) => match self.prove_marker(&directory) {
                Ok(()) => "present and marked",
                Err(e) if e.kind() == io::ErrorKind::NotFound => "unmarked",
                Err(_) => "foreign",
            },
            Err(_) => "foreign",
        }
    }

    fn prove_marker(&self, directory: &Directory) -> io::Result<()> {
        let file = directory.open_file(std::ffi::OsStr::new(".cpforge-submit"))?;
        let mut bytes = Vec::new();
        file.take(257).read_to_end(&mut bytes)?;
        if bytes.len() > 256 || bytes != format!("{}\n{}\n", self.token, self.job).as_bytes() {
            return Err(io::Error::other("external marker does not match"));
        }
        Ok(())
    }

    pub fn remove(&self) -> io::Result<()> {
        let Some((base, directory)) = self.open()? else {
            return Ok(());
        };
        self.prove_marker(&directory)?;
        super::crash::barrier("submit.external_proven");
        directory.check()?;
        let walk = super::walk::remove_opened_tree(base.file, directory.file, &self.path())?;
        if !walk.errors.is_empty() || !walk.skipped.is_empty() {
            return Err(io::Error::other("external directory removal incomplete"));
        }
        Ok(())
    }
}

/// A protected record must survive even an interrupted previous reclamation.
/// Findings do not prevent pruning malformed records or unproven directories.
pub(crate) fn reclaim(
    job: &Path,
    findings: &mut Vec<(PathBuf, &'static str)>,
) -> Result<(), StorageError> {
    match read(job) {
        Record::Missing => {}
        Record::Valid(external) => {
            if external.remove().is_err() {
                findings.push((external.path(), "test_dir_kept"));
            }
        }
        Record::Malformed(_) => {
            findings.push((job.join("submit").join("external.toml"), "test_dir_lost"))
        }
        Record::Unreadable(error) => return Err(StorageError::io(job, error)),
        Record::TooNew { .. } => {
            return Err(StorageError::io(
                job,
                io::Error::other("external record needs a newer cpf"),
            ));
        }
    }
    Ok(())
}
