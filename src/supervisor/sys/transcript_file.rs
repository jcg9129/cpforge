//! Transcript paths are created before admission; the worker owns regular files.
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

struct CountedFile {
    file: File,
    retained: Option<Arc<AtomicU64>>,
}
impl Write for CountedFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.file.write(bytes)?;
        if let Some(retained) = &self.retained {
            retained.fetch_add(written as u64, Ordering::AcqRel);
        }
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn create_new(path: &Path) -> io::Result<BufWriter<CountedFile>> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("transcript must be a new regular file"));
    }
    Ok(BufWriter::new(CountedFile {
        file,
        retained: None,
    }))
}

pub(in crate::supervisor) struct TranscriptFiles {
    raw: [BufWriter<CountedFile>; 2],
    events: BufWriter<CountedFile>,
    meta: BufWriter<CountedFile>,
    // Last field: buffered file drops and their accounting precede release.
    _resources: Option<Box<dyn Send>>,
}
impl TranscriptFiles {
    pub(in crate::supervisor) fn create(directory: &Path) -> io::Result<Self> {
        fs::create_dir_all(directory)?;
        Ok(Self {
            raw: [
                create_new(&directory.join("s_to_i.bin"))?,
                create_new(&directory.join("i_to_s.bin"))?,
            ],
            events: create_new(&directory.join("events.jsonl"))?,
            meta: create_new(&directory.join("meta.json"))?,
            _resources: None,
        })
    }
    pub(in crate::supervisor) fn hold_resources(
        &mut self,
        resources: impl Send + 'static,
        retained: Arc<AtomicU64>,
    ) {
        for file in self
            .raw
            .iter_mut()
            .chain([&mut self.events, &mut self.meta])
        {
            file.get_mut().retained = Some(retained.clone());
        }
        self._resources = Some(Box::new(resources));
    }
    pub(in crate::supervisor) fn raw(&mut self, direction: usize, bytes: &[u8]) -> io::Result<()> {
        self.raw[direction].write_all(bytes)
    }
    pub(in crate::supervisor) fn event(&mut self, line: &[u8]) -> io::Result<()> {
        self.events.write_all(line)?;
        // Keep the live diagnostic stream visible, independently of raw buffering.
        self.events.flush()
    }
    pub(in crate::supervisor) fn finish(&mut self, meta: &[u8]) -> io::Result<()> {
        for raw in &mut self.raw {
            raw.flush()?;
        }
        self.events.flush()?;
        self.meta.write_all(meta)?;
        self.meta.flush()
    }
}
