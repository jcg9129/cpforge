//! Source-copy submission document (submission §9.2).
use sha2::{Digest, Sha256};

use super::native::{native_bytes, nsum};
use super::value::*;
use crate::submit::copy::Outcome;

pub(crate) fn encode_submit(
    platform: &str,
    outcome: &Outcome,
    url: Option<&str>,
) -> Result<Vec<u8>> {
    let manifest = &outcome.manifest;
    // Workspace fingerprint primitives: count, then each path and digest as
    // length-prefixed byte strings, followed by the byte count (u64 LE).
    let mut hash = Sha256::new();
    hash.update((manifest.files.len() as u64).to_le_bytes());
    for file in &manifest.files {
        for bytes in [file.path.as_bytes(), file.sha256.as_bytes()] {
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        }
        hash.update(file.bytes.to_le_bytes());
    }
    let submission = obj([
        ("mode", s("source_copy")),
        ("id", s(&manifest.id)),
        (
            "publication",
            obj([("kind", s("published")), ("current", b(outcome.current))]),
        ),
        ("preparation", kind("selected")),
        ("path", nsum(&native_bytes(outcome.path.as_os_str()), 1024)),
        (
            "primary",
            match manifest.files.as_slice() {
                [file] => nsum(file.path.as_bytes(), 128),
                _ => Value::Null,
            },
        ),
        (
            "files",
            array(manifest.files.iter().take(16), |file| {
                obj([
                    ("path", nsum(file.path.as_bytes(), 128)),
                    ("sha256", s(&file.sha256)),
                    ("bytes", u(file.bytes)),
                ])
            }),
        ),
        ("files_count", n(manifest.files.len() as u32)),
        (
            "bytes",
            u(manifest.files.iter().map(|file| file.bytes).sum()),
        ),
        ("inputs_sha256", hex(&hash.finalize())),
        ("tested", b(false)),
        ("tool_version", Value::Null),
        ("judge", Value::Null),
        ("submit_url", opt(url, |url| nsum(url.as_bytes(), 512))),
        ("clipboard", kind("not_requested")),
        ("test_check", Value::Null),
        ("external_dir", Value::Null),
    ]);
    bounded(&submission, 17 * 1024)?;
    Ok(encode(&document(
        "submit",
        platform,
        vec![
            ("problem", s(&manifest.problem)),
            ("submission", submission),
            (
                "warnings",
                array(outcome.warnings.iter().take(24), |warning| {
                    let mut members = vec![("kind", s(warning.kind))];
                    if warning.kind == "recovery" {
                        members.push(("paths", n(warning.paths)));
                        members.push((
                            "first",
                            opt(warning.first.as_ref(), |p| {
                                nsum(&native_bytes(p.as_os_str()), 128)
                            }),
                        ));
                    } else {
                        members.push(("artefact", s("record")));
                        members.push(("detail", s(warning.detail)));
                    }
                    members.push(("message", text(&warning.message)));
                    Value::Object(members)
                }),
            ),
            (
                "warnings_dropped",
                n(outcome
                    .warnings
                    .len()
                    .saturating_sub(24)
                    .min(u32::MAX as usize) as u32),
            ),
        ],
    )?))
}
