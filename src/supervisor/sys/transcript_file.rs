//! Transcript paths are created before admission; the worker owns regular files.
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

fn create_new(path: &Path) -> io::Result<BufWriter<File>> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("transcript must be a new regular file"));
    }
    Ok(BufWriter::new(file))
}

pub(in crate::supervisor) struct TranscriptFiles {
    raw: [BufWriter<File>; 2],
    events: BufWriter<File>,
    meta: BufWriter<File>,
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
        })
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
