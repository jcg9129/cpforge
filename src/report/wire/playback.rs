//! The bounded replay section; job-envelope integration owns verdicts/exits.
use super::value::*;
use crate::report::TranscriptReplaySource as Origin;
use crate::report::{ReplayJudge, ReplaySide, SessionTranscript, TranscriptReplay};
use crate::supervisor::{
    Termination,
    session::playback::{Diagnostic, Outcome},
};
use serde_json::Value as Json;

pub(super) fn section(replay: &TranscriptReplay) -> Result<Value> {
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
            if !run.ends_with(if replay.side == ReplaySide::Interactor {
                ".candidate_interactor"
            } else {
                ".candidate"
            }) {
                return Err(Error("replay source is not a candidate run"));
            }
            ("failure", None, None, run, Some(failure))
        }
    };
    if replay.idle_us == 0 {
        return Err(Error("playback idle must be nonzero"));
    }
    if (replay.side == ReplaySide::Interactor) != replay.judge.is_some() {
        return Err(Error("replay judge does not match side"));
    }
    if let Some(j) = &replay.judge {
        for result in std::iter::once(&j.recorded).chain(j.actual.iter()) {
            let json = serde_json::to_value(result).map_err(|_| Error("invalid replay judge"))?;
            super::judging::read_judge_result(&json)?;
        }
        if j.matches != j.actual.as_ref().is_some_and(|a| *a == j.recorded)
            || replay.diagnostic.is_none() && j.actual.is_some()
        {
            return Err(Error("inconsistent replay judge comparison"));
        }
    }
    if let Some(d) = replay.diagnostic {
        let output_bytes = if replay.side == ReplaySide::Solution {
            d.s_bytes
        } else {
            d.i_bytes
        };
        let shape = match d.outcome {
            Outcome::Diverged => {
                d.offset.is_some_and(|offset| offset < output_bytes)
                    && d.expected_byte.is_some()
                    && d.actual_byte.is_some()
                    && d.expected_byte != d.actual_byte
            }
            Outcome::ExtraOutput => {
                d.offset.is_some_and(|offset| offset < output_bytes)
                    && d.expected_byte.is_none()
                    && d.actual_byte.is_some()
            }
            Outcome::PrematureEof => {
                d.offset == Some(output_bytes)
                    && d.expected_byte.is_some()
                    && d.actual_byte.is_none()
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
        ("side", s(replay.side.token())),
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
        (
            "judge",
            replay
                .judge
                .as_ref()
                .map(|j| -> Result<Value> {
                    let recorded = super::judging::serialized(&j.recorded)?;
                    let actual = j
                        .actual
                        .as_ref()
                        .map(super::judging::serialized)
                        .transpose()?
                        .unwrap_or(Value::Null);
                    Ok(obj([
                        ("recorded", recorded),
                        ("actual", actual),
                        ("matches", b(j.matches)),
                    ]))
                })
                .transpose()?
                .unwrap_or(Value::Null),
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
    read_version(value, 2)
}
pub(super) fn read_version(value: &Json, schema: u32) -> Result<TranscriptReplay> {
    let (side, judge) = if schema == 1 {
        if value.get("side").is_some() || value.get("judge").is_some() {
            return Err(Error("schema-2 replay member in schema-1 report"));
        }
        (ReplaySide::Solution, None)
    } else {
        let side = match string(member(value, "side")?)? {
            "solution" => ReplaySide::Solution,
            "interactor" => ReplaySide::Interactor,
            _ => return Err(Error("invalid replay side")),
        };
        let judge = optional(member(value, "judge")?, |j| -> Result<ReplayJudge> {
            Ok(ReplayJudge {
                recorded: super::judging::read_judge_result(member(j, "recorded")?)?,
                actual: optional(member(j, "actual")?, super::judging::read_judge_result)?,
                matches: boolean(member(j, "matches")?)?,
            })
        })?;
        (side, judge)
    };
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
        side,
        judge,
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
    let mut expected = super::read::read_json(&encode_transcript_replay(&replay)?)?;
    if schema == 1 {
        expected.as_object_mut().unwrap().remove("side");
        expected.as_object_mut().unwrap().remove("judge");
    }
    required(value, &expected)?;
    Ok(replay)
}

/// Cross-section invariants for the diagnostic job shape (§4.16).
pub(super) fn envelope(value: &Json) -> Result<()> {
    let replay = &value["replay"];
    if replay.is_null() {
        if value["result"]["verdict"] == "diagnostic"
            || value["stress"]["mode"] == "replay_transcript"
        {
            return Err(Error("diagnostic job requires replay evidence"));
        }
        return Ok(());
    }
    let replay = read_version(replay, super::read::read_u32(&value["schema"])?)?;
    if !matches!(value["command"].as_str(), Some("test" | "stress"))
        || ["tests", "aggregates", "roles", "hooks"]
            .into_iter()
            .any(|key| value[key].as_array().is_none_or(|rows| !rows.is_empty()))
        || !value["fact"].is_null()
        || !value["result"]["score"].is_null()
    {
        return Err(Error("invalid playback job populations"));
    }
    if replay.side == ReplaySide::Solution
        && (value["command"] == "stress") != matches!(replay.source, Origin::Failure { .. })
    {
        return Err(Error("playback source does not match command"));
    }
    if replay.side == ReplaySide::Interactor
        && (value["command"] != "test" || !value["stress"].is_null())
    {
        return Err(Error("interactor playback requires a test job"));
    }
    let executions = value["executions"]
        .as_array()
        .ok_or(Error("missing playback executions"))?;
    let execution = executions
        .get(replay.execution as usize)
        .ok_or(Error("missing playback execution"))?;
    if executions.is_empty()
        || executions.len() > 2
        || replay.execution as usize != executions.len() - 1
        || execution["index"].as_u64() != Some(u64::from(replay.execution))
        || execution["stage"]
            != if replay.side == ReplaySide::Solution {
                "run"
            } else {
                "interactor"
            }
        || execution["role"]["kind"]
            != if replay.side == ReplaySide::Solution {
                "raw"
            } else {
                "interactor"
            }
        || executions[..executions.len() - 1]
            .iter()
            .any(|e| e["stage"] != "build" || e["role"]["kind"] != "build")
    {
        return Err(Error(
            "playback plans only a build and one run of the selected side",
        ));
    }
    if replay.side == ReplaySide::Interactor {
        let test = execution["role"]["test"]
            .as_str()
            .ok_or(Error("missing replay interactor test"))?;
        match &replay.source {
            Origin::Job {
                test: source_test, ..
            } if test != source_test => {
                return Err(Error("replay interactor test differs from source"));
            }
            Origin::Failure { .. } if test != "candidate" => {
                return Err(Error("replay interactor test must be candidate"));
            }
            _ => {}
        }
    }
    if let SessionTranscript::Complete { dir, .. } | SessionTranscript::Gapped { dir, .. } =
        &replay.transcript
    {
        let run = execution["run"]
            .as_str()
            .ok_or(Error("playback trace has no admitted run"))?;
        if dir != &format!("{run}/transcript") {
            return Err(Error("playback trace belongs to another run"));
        }
    }
    if execution["coverage"]["kind"] == "started"
        && super::read::read_u64(&execution["summary"]["stdout"]["observed"])?
            != if replay.side == ReplaySide::Solution {
                replay.s_bytes
            } else {
                replay.i_bytes
            }
    {
        return Err(Error("playback byte count disagrees with observed stdout"));
    }
    if execution["coverage"]["kind"] != "started" && replay.diagnostic.is_some() {
        return Err(Error("unadmitted playback has a diagnostic outcome"));
    }
    if matches!(
        value["result"]["verdict"].as_str(),
        Some("build_failed" | "infrastructure" | "cancelled")
    ) && replay.diagnostic.is_some()
    {
        return Err(Error("unreliable playback has a diagnostic outcome"));
    }
    if value["result"]["verdict"] == "diagnostic"
        && (value["result"]["primary_verdict"] != "diagnostic"
            || value["result"]["cancellation"].is_null()
                && value["result"]["pre_delivery_exit"]["code"].as_i64()
                    != Some(i64::from(!replay.successful())))
    {
        return Err(Error("inconsistent diagnostic verdict or exit status"));
    }
    if value["command"] == "stress" {
        let stress = &value["stress"];
        if stress["mode"] != "replay_transcript"
            || stress["stop"]["reason"] != "replay_transcript"
            || !stress["stop"]["iteration"].is_null()
            || !stress["seeds"]["last"].is_null()
            || ["budget", "replay", "shrink", "cleanup_failed"]
                .into_iter()
                .any(|key| !stress[key].is_null())
            || ["classes", "failures", "timing"]
                .into_iter()
                .any(|key| stress[key].as_array().is_none_or(|rows| !rows.is_empty()))
            || [
                "runs",
                "captured_bytes",
                "binaries_bytes",
                "failures_dropped",
            ]
            .into_iter()
            .any(|key| stress[key] != "0")
            || ["admitted", "retired", "not_saved"]
                .into_iter()
                .any(|key| stress["iterations"][key] != "0")
            || ["saved", "promoted"]
                .into_iter()
                .any(|key| stress["iterations"][key] != 0)
        {
            return Err(Error("invalid transcript playback stress summary"));
        }
    } else if !value["stress"].is_null() {
        return Err(Error("test playback cannot carry stress counters"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
