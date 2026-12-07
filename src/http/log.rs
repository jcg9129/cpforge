//! Opt-in diagnostics for real and replay transports; never log page contents.
use super::Failure;
use std::{fs::File, io::Write};

pub(super) fn open() -> Result<Option<File>, Failure> {
    std::env::var_os("CPF_HTTP_LOG")
        .map(|path| {
            File::options()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|_| Failure::network("http_log"))
        })
        .transpose()
}

pub(super) fn append(file: &mut Option<File>, record: serde_json::Value) -> Result<(), Failure> {
    if let Some(file) = file {
        let mut bytes = serde_json::to_vec(&record).map_err(|_| Failure::network("http_log"))?;
        bytes.push(b'\n');
        file.write_all(&bytes)
            .map_err(|_| Failure::network("http_log"))?;
    }
    Ok(())
}
