//! Leased external scratch: record first, a proven marker before any removal.
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};
use toml_edit::{DocumentMut, value};

use crate::error::Error;
use crate::storage::{self, budget::JobBudget};
use crate::submit::records::{File, native, relative};

#[derive(Debug)]
pub(crate) struct Directory {
    pub base: PathBuf,
    pub path: PathBuf,
    token: String,
    attempted: bool,
    pub created: bool,
    retained: u64,
    record_bytes: u64,
}

impl Directory {
    pub fn choose(base: PathBuf) -> Result<Self, Error> {
        let mut bits = [0; 32];
        getrandom::fill(&mut bits).map_err(|e| Error::Config(e.to_string()))?;
        let name = format!(
            "cpforge-submit-{:032x}",
            u128::from_le_bytes(bits[..16].try_into().expect("random half"))
        );
        let mut token = u128::from_le_bytes(bits[16..].try_into().expect("random half"));
        let first = u128::from_le_bytes(bits[..16].try_into().expect("random half"));
        // A distinct token is required even on the one-in-2^128 collision.
        if token == first {
            token ^= 1;
        }
        Ok(Self {
            path: base.join(name),
            base,
            token: format!("{token:032x}"),
            attempted: false,
            created: false,
            retained: 0,
            record_bytes: 0,
        })
    }

    pub fn prepare(
        &mut self,
        job: &Path,
        id: &str,
        files: &[(&Path, &File)],
        budget: &Arc<JobBudget>,
    ) -> io::Result<()> {
        if self.attempted {
            return Ok(());
        }
        self.attempted = true;
        let submit = job.join("submit");
        let mut doc = DocumentMut::new();
        doc["schema"] = value(1);
        doc["base"] = native(&self.base);
        doc["name"] = value(
            self.path
                .file_name()
                .and_then(|s| s.to_str())
                .expect("chosen name"),
        );
        doc["token"] = value(&self.token);
        doc["job"] = value(id);
        let bytes = doc.to_string().into_bytes();
        let mut reservation = budget
            .reserve(bytes.len() as u64)
            .map_err(io::Error::other)?;
        let record = submit.join("external.toml");
        let result = write(&record, &bytes);
        self.record_bytes = fs::symlink_metadata(&record).map_or(0, |m| m.len());
        reservation
            .commit(self.record_bytes)
            .map_err(io::Error::other)?;
        result?;
        fs::File::open(&submit)?.sync_all()?;
        storage::crash::point("submit.external_recorded");
        #[cfg(unix)]
        let mut builder = fs::DirBuilder::new();
        #[cfg(not(unix))]
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        // Never adopt even an empty directory created by somebody else.
        builder.create(&self.path)?;
        self.created = true;
        storage::crash::point("submit.external_created");
        let marker = marker(&self.token, id);
        let mut reservation = budget
            .reserve(marker.len() as u64)
            .map_err(io::Error::other)?;
        let marker_path = self.path.join(".cpforge-submit");
        let result = write(&marker_path, marker.as_bytes());
        self.retained = fs::symlink_metadata(marker_path).map_or(0, |m| m.len());
        reservation
            .commit(self.retained)
            .map_err(io::Error::other)?;
        result?;
        storage::crash::point("submit.external_marked");
        for (source, file) in files {
            let mut reservation = budget.reserve(file.bytes).map_err(io::Error::other)?;
            let destination = relative(&self.path, &file.path);
            storage::checked_path(&self.path, &destination, false).map_err(io::Error::other)?;
            fs::create_dir_all(destination.parent().expect("relative parent"))?;
            storage::checked_path(&self.path, &destination, false).map_err(io::Error::other)?;
            let result = copy(source, &destination, file);
            let actual = fs::symlink_metadata(&destination).map_or(0, |m| m.len());
            reservation.commit(actual).map_err(io::Error::other)?;
            self.retained += actual;
            result?;
        }
        storage::crash::point("submit.external_filled");
        Ok(())
    }

    /// A failure keeps the pointer and the tree for later pruning.
    pub fn remove(&mut self, job: &Path, id: &str, budget: &Arc<JobBudget>) -> io::Result<()> {
        if !self.attempted {
            return Ok(());
        }
        remove_marked(&self.base, &self.path, &self.token, id)?;
        budget
            .release_retained(self.retained)
            .map_err(io::Error::other)?;
        self.retained = 0;
        storage::crash::point("submit.external_removed");
        match fs::remove_file(job.join("submit").join("external.toml")) {
            Ok(()) => {
                budget
                    .release_retained(self.record_bytes)
                    .map_err(io::Error::other)?;
                self.record_bytes = 0;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok(())
    }
}

fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn marker(token: &str, job: &str) -> String {
    format!("{token}\n{job}\n")
}

fn copy(source: &Path, destination: &Path, expected: &File) -> io::Result<()> {
    let mut source = storage::stress_failures::open_regular(source)?;
    let mut destination = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    let mut hash = Sha256::new();
    let mut count = 0_u64;
    let mut bytes = [0; 64 * 1024];
    loop {
        let limit = (expected.bytes - count).min(bytes.len() as u64) as usize;
        if limit == 0 {
            break;
        }
        let n = source.read(&mut bytes[..limit])?;
        if n == 0 {
            break;
        }
        destination.write_all(&bytes[..n])?;
        hash.update(&bytes[..n]);
        count += n as u64;
    }
    if count != expected.bytes
        || source.read(&mut [0])? != 0
        || format!("{:x}", hash.finalize()) != expected.sha256
    {
        return Err(io::Error::other(
            "external test copy differs from its captured hash",
        ));
    }
    destination.sync_all()
}

fn remove_marked(base: &Path, path: &Path, token: &str, job: &str) -> io::Result<()> {
    let root = base
        .ancestors()
        .last()
        .ok_or_else(|| io::Error::other("relative base"))?;
    storage::checked_path(root, base, false).map_err(io::Error::other)?;
    storage::checked_path(root, path, false).map_err(io::Error::other)?;
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
        _ => {
            return Err(io::Error::other(
                "external test directory is not a directory",
            ));
        }
    }
    let file = storage::stress_failures::open_regular(&path.join(".cpforge-submit"))?;
    let mut bytes = Vec::new();
    file.take(257).read_to_end(&mut bytes)?;
    if bytes.len() > 256 || bytes != marker(token, job).as_bytes() {
        return Err(io::Error::other(
            "external test directory marker does not match",
        ));
    }
    let walk = storage::remove_owned_tree(base, path).map_err(io::Error::other)?;
    if !walk.errors.is_empty() || !walk.skipped.is_empty() {
        return Err(io::Error::other(
            "external test directory could not be completely removed",
        ));
    }
    Ok(())
}
