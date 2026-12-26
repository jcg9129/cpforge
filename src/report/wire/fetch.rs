//! Fetch documents preserve selection and attempt order, including partial work.
use super::value::*;
use crate::{fetch::SelectionOutcome, http::cache::CachedDispatcher};

/// Storage uses colon payloads and adapters use limits_unparsed{field}. Keep their meaning in the
/// four-field wire note; arbitrary I/O diagnostics belong in `detail`.
pub(crate) fn note(message: &str) -> Value {
    let (kind, payload) = match message {
        "limits_unparsed{time_ms}" => ("limits_unparsed", "time_ms"),
        "limits_unparsed{memory_bytes}" => ("limits_unparsed", "memory_bytes"),
        "statement_language{en}" => ("statement_language", "en"),
        _ => message.split_once(':').unwrap_or((message, "")),
    };
    let (kind, payload) = if token(kind).is_ok() {
        (kind, payload)
    } else {
        ("storage_error", message)
    };
    let mut ordinal = None;
    let mut test = None;
    let mut detail = (!payload.is_empty()).then_some(payload);
    if matches!(
        kind,
        "added" | "updated" | "kept_edited" | "removed_upstream" | "removed_locally"
    ) {
        let (number, name) = payload.split_once(':').unwrap_or((payload, ""));
        ordinal = number.parse::<u32>().ok();
        if ordinal.is_some() {
            test = (!name.is_empty()).then_some(name);
            detail = None;
        } else if !payload.is_empty() {
            test = Some(payload);
            detail = None;
        }
    } else if kind == "edited_sample_kept" {
        test = payload.split_once(':').map(|(name, _)| name);
    }
    obj([
        ("kind", s(kind)),
        ("ordinal", opt(ordinal, n)),
        ("test", opt(test, s)),
        ("detail", opt(detail, s)),
    ])
}

pub(crate) fn encode_fetch(
    platform: &str,
    outcome: &SelectionOutcome,
    http: &CachedDispatcher,
    elapsed_ms: u64,
) -> Result<Vec<u8>> {
    let mut problems = Vec::new();
    for problem in &outcome.problems {
        let failure = match &problem.failure {
            Some(failure) => obj([
                ("class", token(failure.class)?),
                (
                    "reason",
                    opt((!failure.reason.is_empty()).then_some(failure.reason), s),
                ),
                (
                    "http_status",
                    opt(failure.http_status, |status| n(u32::from(status))),
                ),
                (
                    "retry_at",
                    match failure.retry_at_ms {
                        Some(ms) => s(super::timestamp(
                            std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms),
                        )?),
                        None => Value::Null,
                    },
                ),
            ]),
            None => Value::Null,
        };
        let provenance = opt(problem.provenance.as_ref(), |p| {
            let mut fields = vec![
                ("url", s(&p.url)),
                ("final_url", s(&p.final_url)),
                ("fetched_at", s(&p.fetched_at)),
                ("body_sha256", s(&p.body_sha256)),
                ("from_cache", b(p.from_cache)),
            ];
            if let Some(status) = p.status {
                fields.insert(3, ("status", n(u32::from(status))));
            }
            if let Some(source) = p.source {
                fields.push(("source", s(source)));
            }
            Value::Object(fields)
        });
        let mut encoded = obj([
            ("identity", s(&problem.identity)),
            ("outcome", token(&problem.storage.outcome)?),
            ("failure", failure),
            ("provenance", provenance),
            ("warnings", array(&problem.storage.warnings, |m| note(m))),
            (
                "findings",
                array(
                    problem.storage.findings.iter().filter(|message| {
                        !matches!(
                            message.split(':').next(),
                            Some("no_samples" | "zero_samples" | "edited_sample_kept")
                        )
                    }),
                    |message| note(message),
                ),
            ),
            (
                "txn",
                match &problem.storage.txn {
                    Some(txn) => s(txn),
                    None => Value::Null,
                },
            ),
        ]);
        if problem.storage.checker {
            if let Value::Object(fields) = &mut encoded {
                fields.push(("checker", s("checker.cpp")));
            }
        }
        if problem.storage.attachment {
            if let Value::Object(fields) = &mut encoded {
                fields.push(("attachment", s("attachments.zip")));
            }
        }
        if let Value::Object(fields) = &mut encoded {
            fields.push((
                "placeholder",
                opt(problem.placeholder, |state| s(state.token())),
            ));
        }
        if let (Value::Object(fields), Some(io)) = (&mut encoded, &problem.io) {
            fields.push((
                "io",
                obj([
                    ("input", opt(io.input.as_ref(), |name| s(name.as_str()))),
                    ("output", opt(io.output.as_ref(), |name| s(name.as_str()))),
                ]),
            ));
        }
        problems.push(encoded);
    }
    let counts = http.dispatcher.counts;
    Ok(encode(&document(
        "fetch",
        platform,
        vec![
            (
                "selection",
                obj([
                    ("kind", token(outcome.kind)?),
                    ("identity", opt(outcome.identity.as_ref(), s)),
                    ("url", s(&outcome.url)),
                    (
                        "members",
                        n(u32::try_from(outcome.members).map_err(|_| Error("member count"))?),
                    ),
                ]),
            ),
            ("problems", Value::Array(problems)),
            (
                "network",
                obj([
                    ("wire_requests", n(http.dispatcher.wire_requests())),
                    ("connection_attempts", n(counts.connection_attempts)),
                    ("redirects", n(counts.redirects)),
                    ("retries", n(counts.retries)),
                    ("revalidated", n(counts.revalidated)),
                    ("offline", b(http.offline)),
                    ("elapsed_ms", u(elapsed_ms)),
                    ("budget_requests", n(200)),
                    ("budget_seconds", n(900)),
                ]),
            ),
            ("cancelled", b(outcome.cancelled)),
        ],
    )?))
}

#[cfg(test)]
#[path = "fetch_tests.rs"]
mod tests;
