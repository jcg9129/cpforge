//! Advisory diagnostics read through the regular-file, nonblocking capture reader.
use super::ExecutionRecord;
use crate::report::debug::{SanitizerFinding, detect};

pub(super) fn from_record(
    record: &ExecutionRecord,
    sources: &[String],
    execution: u32,
) -> Option<SanitizerFinding> {
    use std::io::Read as _;
    let ExecutionRecord::Started(root) = record else {
        return None;
    };
    let capture = root.stderr.as_ref()?;
    if let Some(path) = &capture.sink {
        let mut bytes = Vec::new();
        let file = super::judge_files::open_regular(path).ok()?;
        file.take(capture.stored.min(64 * 1024))
            .read_to_end(&mut bytes)
            .ok()?;
        detect(&bytes, sources, execution)
    } else {
        detect(&capture.retained, sources, execution)
    }
}
