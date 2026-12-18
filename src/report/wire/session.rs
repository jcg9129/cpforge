//! Schema-1 session encoding and vocabulary validation; deliberately no reducer.
use super::{judging::serialized, value::*};
use crate::{report as r, supervisor as p};
use p::session as c;
use serde_json::Value as Json;

fn member<'a>(v: &'a Json, key: &str) -> Result<&'a Json> {
    v.get(key).ok_or(Error("missing session member"))
}
fn parsed<T: serde::de::DeserializeOwned>(v: &Json) -> Result<T> {
    serde_json::from_value(v.clone()).map_err(|_| Error("invalid session value"))
}
fn optional<T>(v: &Json, f: impl FnOnce(&Json) -> Result<T>) -> Result<Option<T>> {
    if v.is_null() {
        Ok(None)
    } else {
        f(v).map(Some)
    }
}
fn string(v: &Json) -> Result<&str> {
    v.as_str().ok_or(Error("expected session string"))
}
fn role(v: &Json) -> Result<c::Role> {
    parsed(v)
}
fn small(v: u64) -> Result<Value> {
    Ok(n(
        u32::try_from(v).map_err(|_| Error("session position exceeds u32"))?
    ))
}
fn btext(v: &c::BoundedText) -> Result<Value> {
    if serde_json::to_string(v.as_str())
        .map_err(|_| Error("invalid fact text"))?
        .len()
        - 2
        > 256
    {
        return Err(Error("fact text exceeds escaped cap"));
    }
    Ok(obj([
        ("text", s(v.as_str())),
        ("truncated", b(v.truncated)),
    ]))
}
fn read_btext(v: &Json) -> Result<c::BoundedText> {
    c::BoundedText::from_parts(
        string(member(v, "text")?)?.into(),
        parsed(member(v, "truncated")?)?,
    )
    .ok_or(Error("fact text exceeds escaped cap"))
}
fn score_pair(raw: r::Score, scale: r::Score) -> Result<()> {
    r::test_score(
        r::Scoring::Points {
            scale,
            aggregation: r::Aggregation::Sum,
        },
        &r::TestVerdict::Passed,
        None,
    )
    .map_err(|_| Error("invalid session scoring scale"))?;
    if raw > scale || raw.to_string().len() > 20 || scale.to_string().len() > 20 {
        return Err(Error("invalid canonical session score"));
    }
    Ok(())
}
fn authority(v: &c::AuthorityResult) -> Result<Value> {
    serialized(&match *v {
        c::AuthorityResult::Passed => r::JudgeResult::Passed,
        c::AuthorityResult::Failed { kind } => r::JudgeResult::Rejected { fail: kind },
        c::AuthorityResult::Scored { raw, scale } => {
            score_pair(raw, scale)?;
            r::JudgeResult::Scored { raw, scale }
        }
    })
}
fn read_authority(v: &Json) -> Result<c::AuthorityResult> {
    let result = match super::judging::read_judge_result(v)? {
        r::JudgeResult::Passed => c::AuthorityResult::Passed,
        r::JudgeResult::Rejected { fail } => c::AuthorityResult::Failed { kind: fail },
        r::JudgeResult::Scored { raw, scale } => {
            score_pair(raw, scale)?;
            c::AuthorityResult::Scored { raw, scale }
        }
        _ => return Err(Error("invalid authority result")),
    };
    required(v, &json(&authority(&result)?)?)?;
    Ok(result)
}
fn validation(v: &c::ValidationResult) -> Result<Value> {
    Ok(match v {
        c::ValidationResult::Ok(result) => obj([("kind", s("ok")), ("result", authority(result)?)]),
        c::ValidationResult::Failed { class, reason } => {
            if !matches!(
                class,
                r::JudgeFailClass::DeclaredFail
                    | r::JudgeFailClass::ReportInvalid
                    | r::JudgeFailClass::ProtocolUnsupported
                    | r::JudgeFailClass::ArtefactInvalid
            ) {
                return Err(Error("invalid validation failure class"));
            }
            obj([
                ("kind", s("failed")),
                ("class", serialized(class)?),
                ("reason", serialized(reason)?),
            ])
        }
        c::ValidationResult::Unverified => kind("unverified"),
        c::ValidationResult::NotRead => kind("not_read"),
    })
}
fn read_validation(v: &Json) -> Result<c::ValidationResult> {
    Ok(match string(member(v, "kind")?)? {
        "ok" => c::ValidationResult::Ok(read_authority(member(v, "result")?)?),
        "failed" => c::ValidationResult::Failed {
            class: parsed(member(v, "class")?)?,
            reason: parsed(member(v, "reason")?)?,
        },
        "unverified" => c::ValidationResult::Unverified,
        "not_read" => c::ValidationResult::NotRead,
        _ => return Err(Error("unknown validation outcome")),
    })
}
fn cause(v: c::StopCause) -> Result<Value> {
    Ok(match v {
        c::StopCause::OwnLimit(limit) => {
            obj([("kind", s("own_limit")), ("limit", serialized(&limit)?)])
        }
        c::StopCause::PeerAllowanceExpired => kind("peer_allowance_expired"),
        c::StopCause::SessionLimit => kind("session_limit"),
        c::StopCause::Idle => kind("idle"),
        c::StopCause::Teardown(reason) => obj([
            ("kind", s("teardown")),
            (
                "reason",
                s(match reason {
                    c::Teardown::PeerDecided => "peer_decided",
                    c::Teardown::Cancel => "cancel",
                    c::Teardown::Infrastructure => "infrastructure",
                }),
            ),
        ]),
    })
}
fn read_cause(v: &Json) -> Result<c::StopCause> {
    Ok(match string(member(v, "kind")?)? {
        "own_limit" => c::StopCause::OwnLimit(parsed(member(v, "limit")?)?),
        "peer_allowance_expired" => c::StopCause::PeerAllowanceExpired,
        "session_limit" => c::StopCause::SessionLimit,
        "idle" => c::StopCause::Idle,
        "teardown" => c::StopCause::Teardown(match string(member(v, "reason")?)? {
            "peer_decided" => c::Teardown::PeerDecided,
            "cancel" => c::Teardown::Cancel,
            "infrastructure" => c::Teardown::Infrastructure,
            _ => return Err(Error("unknown teardown reason")),
        }),
        _ => return Err(Error("unknown stop cause")),
    })
}
pub(super) fn fact(v: &c::Event) -> Result<Value> {
    use c::Fact as F;
    if let F::RootExited {
        status,
        provenance,
        cpu_limit: Some(cpu),
        ..
    } = &v.fact
    {
        if !matches!(cpu.signal, 9 | 24)
            || !matches!(status, p::Termination::Signalled { signal, .. } if *signal == cpu.signal)
            || !matches!(provenance, c::Provenance::Natural)
        {
            return Err(Error("inconsistent CPU exit fact"));
        }
    }
    let (name, payload) = match &v.fact {
        F::Started { role } => ("started", vec![("role", serialized(role)?)]),
        F::NotStarted { role, reason } => (
            "not_started",
            vec![
                ("role", serialized(role)?),
                (
                    "reason",
                    obj([
                        ("kind", serialized(&reason.kind)?),
                        ("code", i(reason.code)),
                        ("text", btext(&reason.text)?),
                    ]),
                ),
            ],
        ),
        F::CheckerSkipped { reason } => ("checker_skipped", vec![("reason", serialized(reason)?)]),
        F::StopRequested { role, cause: why } => (
            "stop_requested",
            vec![("role", serialized(role)?), ("cause", cause(*why)?)],
        ),
        F::CancelRequested => ("cancel_requested", vec![]),
        F::RootExited {
            role,
            status,
            provenance,
            memory_limit,
            cpu_limit,
        } => (
            "root_exited",
            vec![
                ("role", serialized(role)?),
                ("status", super::run::status(*status)?),
                (
                    "provenance",
                    match provenance {
                        c::Provenance::Natural => kind("natural"),
                        c::Provenance::Stopped(by) => {
                            obj([("kind", s("stopped")), ("by", small(*by)?)])
                        }
                    },
                ),
                ("memory_limit", b(*memory_limit)),
                ("cpu_limit", opt(*cpu_limit, super::run::cpu_evidence)),
            ],
        ),
        F::CleanupResult { role, cleanup } => (
            "cleanup_result",
            vec![
                ("role", serialized(role)?),
                ("cleanup", super::run::cleanup(*cleanup)),
            ],
        ),
        F::ValidationDone { role, outcome } => {
            if *role == c::Role::S {
                return Err(Error("solution is not a judge"));
            }
            (
                "validation_done",
                vec![
                    ("role", serialized(role)?),
                    ("outcome", validation(outcome)?),
                ],
            )
        }
        F::AuthorityComplete { result } => {
            ("authority_complete", vec![("result", authority(result)?)])
        }
        F::Infrastructure { detail, suppressed } => (
            "infrastructure",
            vec![
                (
                    "detail",
                    obj([
                        ("kind", serialized(&detail.kind)?),
                        ("text", btext(&detail.text)?),
                    ]),
                ),
                ("suppressed", n(*suppressed)),
            ],
        ),
    };
    let mut fields = vec![
        ("kind", s(name)),
        ("obs_seq", small(v.obs_seq)?),
        ("decision_pos", small(v.decision_pos)?),
    ];
    fields.extend(payload);
    let value = Value::Object(fields);
    bounded(&value, 512 + 256)?;
    Ok(value)
}
pub(crate) fn read_status(v: &Json) -> Result<p::Termination> {
    Ok(match string(member(v, "kind")?)? {
        "exited" => {
            let code = member(v, "code")?
                .as_i64()
                .ok_or(Error("invalid exit code"))?;
            super::value::code(code)?;
            if member(v, "ntstatus")?
                != &serde_json::to_value(super::run::ntstatus_name(code))
                    .map_err(|_| Error("invalid status"))?
            {
                return Err(Error("invalid NTSTATUS name"));
            }
            p::Termination::Exited { code }
        }
        "signalled" => p::Termination::Signalled {
            signal: parsed(member(v, "signal")?)?,
            core_dumped: parsed(member(v, "core_dumped")?)?,
        },
        "unknown" => p::Termination::Unknown,
        _ => return Err(Error("unknown termination")),
    })
}
fn read_cleanup(v: &Json) -> Result<p::Cleanup> {
    Ok(match string(member(v, "kind")?)? {
        "released" => p::Cleanup::Released,
        "confirmed" => p::Cleanup::Confirmed,
        "incomplete" => p::Cleanup::Incomplete {
            survivors: super::read::read_u32(member(v, "survivors")?)?,
        },
        "unverified" => p::Cleanup::Unverified {
            reason: match string(member(v, "reason")?)? {
                "namespace_unknown" => p::UnverifiedReason::NamespaceUnknown,
                "proc_filtered" => p::UnverifiedReason::ProcFiltered,
                "io" => p::UnverifiedReason::Io,
                "root_not_observed" => p::UnverifiedReason::RootNotObserved,
                "observer_failed" => p::UnverifiedReason::ObserverFailed,
                "malformed" => p::UnverifiedReason::Malformed,
                "scan_incomplete" => p::UnverifiedReason::ScanIncomplete,
                "unsupported" => p::UnverifiedReason::Unsupported,
                "info_failed" => p::UnverifiedReason::InfoFailed,
                "truncated" => p::UnverifiedReason::Truncated,
                "query_failed" => p::UnverifiedReason::QueryFailed,
                _ => return Err(Error("unknown cleanup reason")),
            },
        },
        _ => return Err(Error("unknown cleanup")),
    })
}
pub fn read_session_fact(v: &Json) -> Result<c::Event> {
    use c::Fact as F;
    let fact = match string(member(v, "kind")?)? {
        "started" => F::Started {
            role: role(member(v, "role")?)?,
        },
        "not_started" => {
            let reason = member(v, "reason")?;
            F::NotStarted {
                role: role(member(v, "role")?)?,
                reason: c::StartFailure {
                    kind: parsed(member(reason, "kind")?)?,
                    code: parsed(member(reason, "code")?)?,
                    text: read_btext(member(reason, "text")?)?,
                },
            }
        }
        "checker_skipped" => F::CheckerSkipped {
            reason: parsed(member(v, "reason")?)?,
        },
        "stop_requested" => F::StopRequested {
            role: role(member(v, "role")?)?,
            cause: read_cause(member(v, "cause")?)?,
        },
        "cancel_requested" => F::CancelRequested,
        "root_exited" => {
            let provenance = member(v, "provenance")?;
            F::RootExited {
                role: role(member(v, "role")?)?,
                status: read_status(member(v, "status")?)?,
                provenance: match string(member(provenance, "kind")?)? {
                    "natural" => c::Provenance::Natural,
                    "stopped" => c::Provenance::Stopped(u64::from(super::read::read_u32(member(
                        provenance, "by",
                    )?)?)),
                    _ => return Err(Error("unknown exit provenance")),
                },
                memory_limit: parsed(member(v, "memory_limit")?)?,
                cpu_limit: super::run::read_cpu_evidence(member(v, "cpu_limit")?)?,
            }
        }
        "cleanup_result" => F::CleanupResult {
            role: role(member(v, "role")?)?,
            cleanup: read_cleanup(member(v, "cleanup")?)?,
        },
        "validation_done" => F::ValidationDone {
            role: role(member(v, "role")?)?,
            outcome: read_validation(member(v, "outcome")?)?,
        },
        "authority_complete" => F::AuthorityComplete {
            result: read_authority(member(v, "result")?)?,
        },
        "infrastructure" => {
            let detail = member(v, "detail")?;
            F::Infrastructure {
                detail: c::InfrastructureDetail {
                    kind: parsed(member(detail, "kind")?)?,
                    text: read_btext(member(detail, "text")?)?,
                },
                suppressed: super::read::read_u32(member(v, "suppressed")?)?,
            }
        }
        _ => return Err(Error("unknown session fact kind")),
    };
    let event = c::Event {
        obs_seq: u64::from(super::read::read_u32(member(v, "obs_seq")?)?),
        decision_pos: u64::from(super::read::read_u32(member(v, "decision_pos")?)?),
        fact,
    };
    required(v, &json(&self::fact(&event)?)?)?;
    Ok(event)
}
fn json(value: &Value) -> Result<Json> {
    super::read::read_json(&encode(value))
}

pub(super) fn session(v: &r::Session) -> Result<Value> {
    if v.persistent.is_some()
        && (v.mode != r::InteractiveMode::Relay || v.checking != r::InteractiveChecking::Interactor)
    {
        return Err(Error(
            "persistent participation requires relay and interactor checking",
        ));
    }
    if v.facts.len() > 17 || v.directions.len() > 2 {
        return Err(Error("session list exceeds bound"));
    }
    if let r::SessionVerdict::Scored { raw, scale, role } = v.verdict {
        score_pair(raw, scale)?;
        if role == r::JudgeRole::Validator {
            return Err(Error("validator cannot decide a session"));
        }
    }
    if matches!(
        v.verdict,
        r::SessionVerdict::Rejected {
            role: r::JudgeRole::Validator,
            ..
        } | r::SessionVerdict::CheckerFailed {
            role: r::JudgeRole::Validator,
            ..
        }
    ) {
        return Err(Error("validator cannot decide a session"));
    }
    if matches!(
        v.verdict,
        r::SessionVerdict::CheckerFailed {
            class: r::JudgeFailClass::TestDataError,
            ..
        }
    ) {
        return Err(Error(
            "test-data failure belongs to validation before the session",
        ));
    }
    if matches!(
        v.decided_by,
        r::SessionDecision::Transferred {
            role: r::SessionRole::Interactor
        }
    ) {
        return Err(Error("transferred pair is attributed to solution"));
    }
    if let r::SessionDecision::Invariant { rule } = &v.decided_by {
        token(rule)?;
    }
    for (index, direction) in v.directions.iter().enumerate() {
        if direction.direction
            != [r::SessionDirectionName::SToI, r::SessionDirectionName::IToS][index]
            || [
                direction.read,
                direction.forwarded,
                direction.discarded_over_cap,
                direction.delivery_incomplete,
            ]
            .iter()
            .any(|n| n.is_none() != (v.mode == r::InteractiveMode::Direct))
        {
            return Err(Error("invalid session directions"));
        }
        bounded(&serialized(direction)?, 353)?;
    }
    if (v.mode == r::InteractiveMode::Direct)
        != matches!(v.transcript, r::SessionTranscript::Unavailable { .. })
        || (v.mode == r::InteractiveMode::Direct && v.idle.is_some())
    {
        return Err(Error("session mode does not match transcript or watchdog"));
    }
    if let Some(idle) = &v.idle {
        if [idle.read.len(), idle.forwarded.len(), idle.queued.len()]
            .iter()
            .any(|v| *v > 2)
        {
            return Err(Error("idle counters exceed bound"));
        }
        bounded(&serialized(idle)?, 243)?;
    }
    if matches!(
        v.transcript,
        r::SessionTranscript::Unavailable { format: Some(_) }
            | r::SessionTranscript::Removed { format: Some(_) }
    ) {
        return Err(Error("inactive transcript format must be null"));
    }
    let transcript = match &v.transcript {
        r::SessionTranscript::Complete { dir, .. } | r::SessionTranscript::Gapped { dir, .. } => {
            let run = dir
                .strip_suffix("/transcript")
                .ok_or(Error("invalid transcript path"))?;
            super::schema::run_id(run)?;
            serialized(&v.transcript)?
        }
        _ => transcript_status(&v.transcript)?,
    };
    bounded(&transcript, 379)?;
    let facts = checked_array(&v.facts, 17, fact)?;
    bounded(&facts, 16 * 1024)?;
    let value = obj([
        ("persistent", serialized(&v.persistent)?),
        ("policy", serialized(&v.policy)?),
        ("checking", serialized(&v.checking)?),
        ("mode", serialized(&v.mode)?),
        ("verdict", serialized(&v.verdict)?),
        ("decided_by", serialized(&v.decided_by)?),
        ("facts", facts),
        ("deadlines", serialized(&v.deadlines)?),
        ("directions", serialized(&v.directions)?),
        ("transcript", transcript),
        ("seeds", serialized(&v.seeds)?),
        ("early_reader_close", b(v.early_reader_close)),
        ("sigpipe_normalised", b(v.sigpipe_normalised)),
        ("timing", serialized(&v.timing)?),
        ("idle", serialized(&v.idle)?),
    ]);
    bounded(&value, 19 * 1024)?;
    Ok(value)
}
pub fn read_session(v: &Json) -> Result<r::Session> {
    let result = r::Session {
        persistent: v
            .get("persistent")
            .map(|v| optional(v, parsed))
            .transpose()?
            .flatten(),
        policy: parsed(member(v, "policy")?)?,
        checking: parsed(member(v, "checking")?)?,
        mode: parsed(member(v, "mode")?)?,
        verdict: parsed(member(v, "verdict")?)?,
        decided_by: parsed(member(v, "decided_by")?)?,
        facts: member(v, "facts")?
            .as_array()
            .ok_or(Error("expected session facts"))?
            .iter()
            .map(read_session_fact)
            .collect::<Result<_>>()?,
        deadlines: parsed(member(v, "deadlines")?)?,
        directions: parsed(member(v, "directions")?)?,
        transcript: parsed(member(v, "transcript")?)?,
        seeds: parsed(member(v, "seeds")?)?,
        early_reader_close: parsed(member(v, "early_reader_close")?)?,
        sigpipe_normalised: parsed(member(v, "sigpipe_normalised")?)?,
        timing: parsed(member(v, "timing")?)?,
        idle: optional(member(v, "idle")?, parsed)?,
    };
    let mut expected = json(&session(&result)?)?;
    if v.get("persistent").is_none() {
        expected
            .as_object_mut()
            .expect("session object")
            .remove("persistent");
    }
    // Old recording statuses predate the format member. Preserve their
    // diagnostic readability; encoding always emits an explicit nullable format.
    if member(v, "transcript")?.get("format").is_none() {
        expected["transcript"]
            .as_object_mut()
            .expect("status object")
            .remove("format");
    }
    required(v, &expected)?;
    if let r::SessionTranscript::Failed { error, .. } = &result.transcript {
        if serde_json::to_string(error)
            .map_err(|_| Error("invalid transcript error"))?
            .len()
            > 260
        {
            return Err(Error("transcript error exceeds text bound"));
        }
    }
    Ok(result)
}
pub(super) fn transcript_status(value: &r::SessionTranscript) -> Result<Value> {
    let value = match value {
        r::SessionTranscript::Failed {
            format,
            error,
            at_offset,
        } => obj([
            ("kind", s("failed")),
            ("format", opt(*format, n)),
            ("error", text(error)),
            ("at_offset", u(*at_offset)),
        ]),
        _ => serialized(value)?,
    };
    bounded(&value, 379)?;
    Ok(value)
}

pub fn encode_session(v: &r::Session) -> Result<Vec<u8>> {
    Ok(encode(&session(v)?))
}
pub fn encode_session_fact(v: &c::Event) -> Result<Vec<u8>> {
    Ok(encode(&fact(v)?))
}

/// The rerun belongs to the test even when its pair never starts.
pub(super) fn rerun(v: &r::TestRerun) -> Result<Value> {
    crate::storage::job::JobId::parse(&v.of_job).map_err(|_| Error("invalid rerun job id"))?;
    ident(&v.of_test)?;
    serialized(v)
}
pub fn read_rerun(v: &Json) -> Result<r::TestRerun> {
    let result = r::TestRerun {
        of_job: member(v, "of_job")?
            .as_str()
            .ok_or(Error("expected job id"))?
            .into(),
        of_index: super::read::read_u32(member(v, "of_index")?)?,
        of_test: member(v, "of_test")?
            .as_str()
            .ok_or(Error("expected test id"))?
            .into(),
        reproduced: optional(member(v, "reproduced")?, parsed)?,
    };
    rerun(&result)?;
    Ok(result)
}
