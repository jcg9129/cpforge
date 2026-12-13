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
        (
            "target_kind",
            s(if manifest.files_pattern.is_some() {
                "files"
            } else {
                "program"
            }),
        ),
        (
            "files_pattern",
            manifest
                .files_pattern
                .as_ref()
                .map_or(Value::Null, |p| nsum(p.as_bytes(), 1024)),
        ),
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
        (
            "inputs_sha256",
            if let Some(pattern) = &manifest.files_pattern {
                hex(&crate::storage::outputs::fingerprint(
                    pattern,
                    manifest.mapping_cap,
                    &manifest.mapping,
                )
                .ok_or(Error("incomplete submitted mapping"))?)
            } else {
                hex(&hash.finalize())
            },
        ),
        ("tested", b(false)),
        ("tool_version", Value::Null),
        ("judge", Value::Null),
        ("submit_url", opt(url, |url| nsum(url.as_bytes(), 512))),
        ("clipboard", clipboard(&outcome.clipboard)),
        ("test_check", Value::Null),
        ("external_dir", Value::Null),
    ]);
    bounded(&submission, 20 * 1024)?;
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
                    if warning.kind == "clipboard" {
                        members.push(("outcome", clipboard(&outcome.clipboard)));
                    } else if warning.kind == "recovery" {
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
                    if warning.kind != "clipboard" {
                        members.push(("message", text(&warning.message)));
                    }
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

pub(super) fn clipboard(value: &crate::submit::clipboard::Clipboard) -> Value {
    let mut members = vec![("kind", s(value.kind()))];
    if let Some(reason) = value.reason() {
        members.push(("reason", s(reason)));
    }
    if let Some(message) = value.message() {
        members.push(("message", text(message)));
    }
    Value::Object(members)
}

pub(super) fn stage(value: &crate::jobs::engine::Submission) -> Result<Value> {
    use crate::jobs::engine::{
        SubmissionPreparation as P, SubmissionPublication as U, ToolVersion as T,
    };
    let publication = match &value.publication {
        U::Published { current } => obj([("kind", s("published")), ("current", b(*current))]),
        U::NotAttempted { reason } => obj([("kind", s("not_attempted")), ("reason", s(*reason))]),
        U::NotPublished { reason, message } => {
            let mut fields = vec![("kind", s("not_published")), ("reason", s(*reason))];
            if let Some(message) = message {
                fields.push(("message", text(message)));
            }
            Value::Object(fields)
        }
    };
    let preparation = match &value.preparation {
        P::NotReached => kind("not_reached"),
        P::Selected => kind("selected"),
        P::ArtifactInvalid { reason, path } => obj([
            ("kind", s("artifact_invalid")),
            ("reason", s(*reason)),
            (
                "path",
                opt(path.as_ref(), |p| nsum(&native_bytes(p.as_os_str()), 128)),
            ),
        ]),
    };
    let tool = match &value.tool_version {
        None => Value::Null,
        Some(T::Unpinned) => kind("unpinned"),
        Some(T::Pinned(line)) => obj([("kind", s("pinned")), ("line", nsum(line.as_bytes(), 256))]),
        Some(T::Mismatch(line)) => obj([
            ("kind", s("mismatch")),
            ("line", opt(line.as_ref(), |l| nsum(l.as_bytes(), 256))),
        ]),
    };
    let submission = obj([
        ("mode", s("stage")),
        ("id", opt(value.id.as_ref(), s)),
        ("publication", publication),
        ("preparation", preparation),
        (
            "path",
            opt(value.path.as_ref(), |p| {
                nsum(&native_bytes(p.as_os_str()), 1024)
            }),
        ),
        (
            "primary",
            opt(value.primary.as_ref(), |p| nsum(p.as_bytes(), 128)),
        ),
        (
            "files",
            array(value.files.iter().take(16), |file| {
                obj([
                    ("path", nsum(file.path.as_bytes(), 128)),
                    ("sha256", s(&file.sha256)),
                    ("bytes", u(file.bytes)),
                ])
            }),
        ),
        ("files_count", n(value.files.len() as u32)),
        ("bytes", u(value.files.iter().map(|file| file.bytes).sum())),
        (
            "target_kind",
            s(if value.files_pattern.is_some() {
                "files"
            } else {
                "program"
            }),
        ),
        (
            "files_pattern",
            value
                .files_pattern
                .as_ref()
                .map_or(Value::Null, |p| nsum(p.as_bytes(), 1024)),
        ),
        ("inputs_sha256", hex(&value.inputs_sha256)),
        ("tested", b(value.tested)),
        ("tool_version", tool),
        ("judge", opt(value.judge.as_ref(), s)),
        (
            "submit_url",
            opt(value.submit_url.as_ref(), |url| nsum(url.as_bytes(), 512)),
        ),
        ("clipboard", clipboard(&value.clipboard)),
        (
            "test_check",
            match &value.test_check {
                Some(check) => super::schema::capture_check(check)?,
                None => Value::Null,
            },
        ),
        (
            "external_dir",
            opt(value.external_dir.as_ref(), |(path, state)| {
                obj([
                    ("path", nsum(&native_bytes(path.as_os_str()), 1024)),
                    ("state", s(*state)),
                ])
            }),
        ),
    ]);
    bounded(&submission, 20 * 1024)?;
    Ok(submission)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::submit::clipboard::Clipboard;

    #[test]
    fn clipboard_variants_match_the_independent_json_shapes() {
        for (outcome, expected) in [
            (Clipboard::NotRequested, r#"{"kind":"not_requested"}"#),
            (Clipboard::Copied, r#"{"kind":"copied"}"#),
            (
                Clipboard::Skipped("no_primary"),
                r#"{"kind":"skipped","reason":"no_primary"}"#,
            ),
            (
                Clipboard::Skipped("not_published"),
                r#"{"kind":"skipped","reason":"not_published"}"#,
            ),
            (
                Clipboard::Unavailable("tool_missing"),
                r#"{"kind":"unavailable","reason":"tool_missing"}"#,
            ),
            (
                Clipboard::Failed {
                    reason: "exit",
                    message: "exit 1".into(),
                },
                r#"{"kind":"failed","reason":"exit","message":"exit 1"}"#,
            ),
        ] {
            assert_eq!(encode(&clipboard(&outcome)), expected.as_bytes());
        }
        let outcome = Clipboard::Failed {
            reason: "helper",
            message: "\"".repeat(2000),
        };
        let json: serde_json::Value =
            serde_json::from_slice(&encode(&clipboard(&outcome))).unwrap();
        assert!(serde_json::to_vec(&json["message"]).unwrap().len() <= 260);
        assert!(
            encode(&obj([
                ("kind", s("clipboard")),
                ("outcome", clipboard(&outcome))
            ]))
            .len()
                <= 768
        );
    }
}
