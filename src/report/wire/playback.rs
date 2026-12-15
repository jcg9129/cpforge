//! The bounded replay section; job-envelope integration owns verdicts/exits.
use super::value::*;
use crate::report::TranscriptReplaySource as Origin;
use crate::report::{SessionTranscript, TranscriptReplay};
use crate::supervisor::{
    Termination,
    session::playback::{Diagnostic, Outcome},
};
use serde_json::Value as Json;

fn section(replay: &TranscriptReplay) -> Result<Value> {
    let (kind, job, test, run, failure) = match &replay.source {
        Origin::Job { job, test, run } => {
            crate::storage::job::JobId::parse(job).map_err(|_| Error("invalid replay job"))?;
            ident(test)?;
            super::schema::run_id(run)?;
            ("job", Some(job), Some(test), run, None)
        }
        Origin::Failure { failure, run } => {
            crate::jobs::engine::stress::FailureId::parse(failure)
                .map_err(|_| Error("invalid replay failure"))?;
            super::schema::warning_run_id(run)?;
            if !run.ends_with(".candidate") {
                return Err(Error("replay source is not a candidate run"));
            }
            ("failure", None, None, run, Some(failure))
        }
    };
    if replay.idle_us == 0 {
        return Err(Error("playback idle must be nonzero"));
    }
    if let Some(d) = replay.diagnostic {
        let shape = match d.outcome {
            Outcome::Diverged => {
                d.offset.is_some_and(|offset| offset < d.s_bytes)
                    && d.expected_byte.is_some()
                    && d.actual_byte.is_some()
                    && d.expected_byte != d.actual_byte
            }
            Outcome::ExtraOutput => {
                d.offset.is_some_and(|offset| offset < d.s_bytes)
                    && d.expected_byte.is_none()
                    && d.actual_byte.is_some()
            }
            Outcome::PrematureEof => {
                d.offset == Some(d.s_bytes) && d.expected_byte.is_some() && d.actual_byte.is_none()
            }
            Outcome::Matched | Outcome::Stalled => {
                d.offset.is_none() && d.expected_byte.is_none() && d.actual_byte.is_none()
            }
        };
        if !shape
            || d.s_bytes != replay.s_bytes
            || d.i_bytes != replay.i_bytes
            || (replay.recorded_termination == Termination::Unknown
                && d.termination_matches.is_some())
        {
            return Err(Error("inconsistent playback diagnostic"));
        }
    }
    match &replay.transcript {
        SessionTranscript::Complete { format, dir }
        | SessionTranscript::Gapped { format, dir, .. } => {
            if *format != Some(2) {
                return Err(Error("new playback trace must have format 2"));
            }
            super::schema::run_id(
                dir.strip_suffix("/transcript")
                    .ok_or(Error("invalid replay transcript path"))?,
            )?;
        }
        SessionTranscript::Unavailable { format } | SessionTranscript::Removed { format }
            if format.is_some() =>
        {
            return Err(Error("inactive transcript format must be null"));
        }
        SessionTranscript::Failed { format, .. } if *format != Some(2) => {
            return Err(Error("failed playback trace must have format 2"));
        }
        _ => {}
    }
    let diagnostic = replay.diagnostic;
    let value = obj([
        ("mode", s("transcript")),
        (
            "source",
            obj([
                ("kind", s(kind)),
                ("job", opt(job, s)),
                ("test", opt(test, s)),
                ("run", s(run)),
                ("failure", opt(failure, s)),
                ("transcript_sha256", hex(&replay.transcript_sha256)),
            ]),
        ),
        ("eager", b(replay.eager)),
        ("idle_us", u(replay.idle_us)),
        ("outcome", opt(diagnostic, |d| s(d.outcome.token()))),
        ("offset", opt(diagnostic.and_then(|d| d.offset), u)),
        (
            "expected_byte",
            opt(diagnostic.and_then(|d| d.expected_byte), |v| {
                n(u32::from(v))
            }),
        ),
        (
            "actual_byte",
            opt(diagnostic.and_then(|d| d.actual_byte), |v| n(u32::from(v))),
        ),
        ("s_bytes", u(replay.s_bytes)),
        ("i_bytes", u(replay.i_bytes)),
        (
            "termination_matches",
            opt(diagnostic.and_then(|d| d.termination_matches), b),
        ),
        (
            "recorded_termination",
            super::run::status(replay.recorded_termination)?,
        ),
        ("execution", n(replay.execution)),
        (
            "transcript",
            super::session::transcript_status(&replay.transcript)?,
        ),
    ]);
    bounded(&value, 2048)?;
    Ok(value)
}
pub fn encode_transcript_replay(replay: &TranscriptReplay) -> Result<Vec<u8>> {
    Ok(encode(&section(replay)?))
}
fn member<'a>(value: &'a Json, key: &str) -> Result<&'a Json> {
    value.get(key).ok_or(Error("missing replay member"))
}
fn string(value: &Json) -> Result<&str> {
    value.as_str().ok_or(Error("expected replay string"))
}
fn optional<T>(value: &Json, read: impl FnOnce(&Json) -> Result<T>) -> Result<Option<T>> {
    if value.is_null() {
        Ok(None)
    } else {
        read(value).map(Some)
    }
}
fn boolean(value: &Json) -> Result<bool> {
    value.as_bool().ok_or(Error("expected replay boolean"))
}
fn byte(value: &Json) -> Result<u8> {
    super::read::read_u32(value)?
        .try_into()
        .map_err(|_| Error("invalid replay byte"))
}
pub fn read_transcript_replay(value: &Json) -> Result<TranscriptReplay> {
    let source = member(value, "source")?;
    let source = match string(member(source, "kind")?)? {
        "job" => Origin::Job {
            job: string(member(source, "job")?)?.into(),
            test: string(member(source, "test")?)?.into(),
            run: string(member(source, "run")?)?.into(),
        },
        "failure" => Origin::Failure {
            failure: string(member(source, "failure")?)?.into(),
            run: string(member(source, "run")?)?.into(),
        },
        _ => return Err(Error("invalid replay source kind")),
    };
    let digest = string(member(member(value, "source")?, "transcript_sha256")?)?;
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error("invalid replay digest"));
    }
    let mut transcript_sha256 = [0; 32];
    for (index, byte) in transcript_sha256.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digest[2 * index..2 * index + 2], 16)
            .map_err(|_| Error("invalid replay digest"))?;
    }
    let s_bytes = super::read::read_u64(member(value, "s_bytes")?)?;
    let i_bytes = super::read::read_u64(member(value, "i_bytes")?)?;
    let diagnostic = optional(member(value, "outcome")?, |value| match string(value)? {
        "matched" => Ok(Outcome::Matched),
        "diverged" => Ok(Outcome::Diverged),
        "premature_eof" => Ok(Outcome::PrematureEof),
        "extra_output" => Ok(Outcome::ExtraOutput),
        "stalled" => Ok(Outcome::Stalled),
        _ => Err(Error("invalid replay outcome")),
    })?
    .map(|outcome| -> Result<Diagnostic> {
        Ok(Diagnostic {
            outcome,
            offset: optional(member(value, "offset")?, super::read::read_u64)?,
            expected_byte: optional(member(value, "expected_byte")?, byte)?,
            actual_byte: optional(member(value, "actual_byte")?, byte)?,
            s_bytes,
            i_bytes,
            termination_matches: optional(member(value, "termination_matches")?, boolean)?,
        })
    })
    .transpose()?;
    let replay = TranscriptReplay {
        source,
        transcript_sha256,
        eager: boolean(member(value, "eager")?)?,
        idle_us: super::read::read_u64(member(value, "idle_us")?)?,
        diagnostic,
        s_bytes,
        i_bytes,
        recorded_termination: super::session::read_status(member(value, "recorded_termination")?)?,
        execution: super::read::read_u32(member(value, "execution")?)?,
        transcript: serde_json::from_value(member(value, "transcript")?.clone())
            .map_err(|_| Error("invalid replay transcript"))?,
    };
    let expected = super::read::read_json(&encode_transcript_replay(&replay)?)?;
    required(value, &expected)?;
    Ok(replay)
}

#[cfg(test)]
mod tests;
