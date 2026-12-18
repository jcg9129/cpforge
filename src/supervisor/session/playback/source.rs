//! Bounded format-2 reader and format-3 interactor playback reader. Verified
//! values own the source bytes; freezing never reopens a prunable source job.
use super::{Prefix, Side};
use crate::report::wire::read::{read_json, read_u64};
use crate::supervisor::Termination;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

const BYTE_CAP: u64 = 1024 * 1024;
const RECORD_CAP: u64 = 65_536;
const EVENT_CAP: u64 = 2 * RECORD_CAP * 512;
const NAMES: [&str; 4] = ["meta.json", "events.jsonl", "s_to_i.bin", "i_to_s.bin"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceError {
    /// Valid evidence of an unavailable or unsupported source: refusal 7.
    Ineligible(&'static str),
    /// Malformed/unreadable metadata, transport or hashes: workspace 8.
    Invalid(String),
}
impl SourceError {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Ineligible(_) => 7,
            Self::Invalid(_) => 8,
        }
    }
}
impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ineligible(message) => f.write_str(message),
            Self::Invalid(message) => f.write_str(message),
        }
    }
}
impl std::error::Error for SourceError {}
impl From<io::Error> for SourceError {
    fn from(error: io::Error) -> Self {
        Self::Invalid(error.to_string())
    }
}
fn invalid(message: &str) -> SourceError {
    SourceError::Invalid(message.into())
}

/// Available session evidence must agree with the ordered trace. Authoritative
/// transcript status is checked by selection, before opening its payload files.
/// A shared S may exit after this persistent trace has ended; only I needs a
/// case-local exit. Any recorded S exit still has to agree with the evidence.
#[derive(Clone, Debug, Default)]
pub struct Evidence {
    pub termination: [Option<Termination>; 2],
    pub read: [Option<u64>; 2],
    pub forwarded: [Option<u64>; 2],
}

#[derive(Clone, Debug)]
pub struct VerifiedTranscript {
    side: Side,
    persistent: Option<(u32, u32, u64)>,
    other_termination: Termination,
    meta: Box<[u8]>,
    events: Box<[u8]>,
    pub(super) expected: Box<[u8]>,
    pub(super) input: Box<[u8]>,
    pub(super) prefixes: Vec<Prefix>,
    pub(super) close_observed: u64,
    #[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
    pub(super) close_reason: &'static str,
    pub(super) termination: Termination,
    idle_us: Option<u64>,
    digest: [u8; 32],
}
impl VerifiedTranscript {
    /// `directory` is a storage-resolved transcript directory, never a command
    /// or a user-supplied arbitrary path. Its storage resolver checks ancestors;
    /// this reader checks the directory itself and all four regular files.
    pub fn open(directory: &Path, evidence: &Evidence) -> Result<Self, SourceError> {
        Self::open_side(directory, evidence, false)
    }
    pub fn open_interactor(directory: &Path, evidence: &Evidence) -> Result<Self, SourceError> {
        Self::open_side(directory, evidence, true)
    }
    fn open_side(
        directory: &Path,
        evidence: &Evidence,
        interactor_side: bool,
    ) -> Result<Self, SourceError> {
        let missing = |error: io::Error| {
            if error.kind() == io::ErrorKind::NotFound {
                SourceError::Ineligible("transcript source is no longer retained")
            } else {
                SourceError::from(error)
            }
        };
        let metadata = std::fs::symlink_metadata(directory).map_err(missing)?;
        if crate::storage::is_link(&metadata) || !metadata.is_dir() {
            return Err(invalid("expected a transcript directory, no links"));
        }
        let mut files = Vec::with_capacity(4);
        for name in NAMES {
            let path = crate::storage::checked_path(directory, Path::new(name), false)
                .map_err(|e| invalid(&e.to_string()))?;
            files.push(crate::storage::stress_failures::open_regular(&path).map_err(missing)?);
        }
        let [meta, events, solution, interactor] = files.as_mut_slice() else {
            unreachable!("four transcript files")
        };
        let readers: [&mut dyn Read; 4] = [meta, events, solution, interactor];
        Self::read_side(readers, evidence, interactor_side)
    }

    pub fn read(readers: [&mut dyn Read; 4], evidence: &Evidence) -> Result<Self, SourceError> {
        Self::read_side(readers, evidence, false)
    }
    pub fn read_interactor(
        readers: [&mut dyn Read; 4],
        evidence: &Evidence,
    ) -> Result<Self, SourceError> {
        Self::read_side(readers, evidence, true)
    }
    fn read_side(
        readers: [&mut dyn Read; 4],
        evidence: &Evidence,
        interactor: bool,
    ) -> Result<Self, SourceError> {
        let [meta, events, expected, input] = readers;
        let meta = bounded(meta, 1024)?;
        let value = json(&meta)?;
        let schema = member(&value, "schema")?
            .as_u64()
            .ok_or_else(|| invalid("invalid transcript schema"))?;
        if schema != 2 && !(schema == 3 && interactor) {
            return Err(SourceError::Ineligible(
                "playback requires transcript format 2",
            ));
        }
        let mut fields = vec![
            "schema",
            "mode",
            "idle_us",
            "complete",
            "events",
            "s_read",
            "i_read",
            "s_forwarded",
            "i_forwarded",
            "events_sha256",
            "s_sha256",
            "i_sha256",
        ];
        if value.get("side").is_some() {
            if value["mode"] != "playback" || value["side"] != "interactor" {
                return Err(invalid("invalid transcript side"));
            }
            fields.push("side");
        }
        let persistent = if schema == 3 {
            fields.push("persistent");
            let p = member(&value, "persistent")?;
            keys(p, &["session", "position"])?;
            let index = |key| {
                member(p, key)?
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| invalid("invalid persistent transcript index"))
            };
            Some((index("session")?, index("position")?))
        } else {
            None
        };
        keys(&value, &fields)?;
        let mode = text(&value, "mode")?;
        if !matches!(mode, "session" | "playback") {
            return Err(invalid("invalid transcript mode"));
        }
        let complete = member(&value, "complete")?
            .as_bool()
            .ok_or_else(|| invalid("invalid transcript completeness"))?;
        let idle_us = if member(&value, "idle_us")?.is_null() {
            None
        } else {
            let idle = number(&value, "idle_us")?;
            if idle == 0 {
                return Err(invalid("transcript idle bound must be nonzero or null"));
            }
            Some(idle)
        };
        let count = number(&value, "events")?;
        let read = [number(&value, "s_read")?, number(&value, "i_read")?];
        let forwarded = [
            number(&value, "s_forwarded")?,
            number(&value, "i_forwarded")?,
        ];
        let hashes = [
            hash(&value, "events_sha256")?,
            hash(&value, "s_sha256")?,
            hash(&value, "i_sha256")?,
        ];
        if mode == "playback" || !complete {
            return Err(SourceError::Ineligible(
                "source is not a complete session transcript",
            ));
        }
        if count > 2 * RECORD_CAP || read.into_iter().any(|n| n > BYTE_CAP) {
            return Err(invalid("transcript exceeds its record or raw-byte cap"));
        }
        let events = bounded(events, EVENT_CAP)?;
        let expected = bounded(expected, BYTE_CAP)?;
        let input = bounded(input, BYTE_CAP)?;
        for (bytes, expected_hash) in [&events, &expected, &input].into_iter().zip(hashes) {
            if <[u8; 32]>::from(Sha256::digest(bytes)) != expected_hash {
                return Err(invalid("transcript SHA-256 mismatch"));
            }
        }
        if read != [expected.len() as u64, input.len() as u64] {
            return Err(invalid("transcript raw lengths do not match meta"));
        }
        let mut transport = Transport {
            persistent: persistent.is_some(),
            ..Transport::default()
        };
        let mut prefixes = Vec::new();
        let mut close_observed = None;
        let mut close_reason = None;
        for line in events.split_inclusive(|&byte| byte == b'\n') {
            if line.len() > 512 || line.last() != Some(&b'\n') {
                return Err(invalid(
                    "transcript event exceeds 512 bytes or lacks newline",
                ));
            }
            let event = json(line)?;
            transport.event(
                &event,
                0,
                &mut prefixes,
                &mut close_observed,
                &mut close_reason,
            )?;
        }
        if transport.seq != count
            || transport.read != read
            || transport.forwarded != forwarded
            || !transport.closed.into_iter().all(|v| v)
            || transport.termination[1].is_none()
            || (persistent.is_none() && transport.termination[0].is_none())
            || (persistent.is_some() && transport.boundary.is_none())
        {
            return Err(invalid(
                "transcript final counters or terminal events do not match",
            ));
        }
        for (index, termination) in evidence.termination.iter().enumerate() {
            if termination.is_some()
                && *termination != transport.termination[index]
                && !(persistent.is_some() && index == 0 && transport.termination[0].is_none())
                || evidence.read[index].is_some_and(|v| v != read[index])
                || evidence.forwarded[index].is_some_and(|v| v != forwarded[index])
            {
                return Err(invalid("transcript disagrees with session evidence"));
            }
        }
        let digest = Sha256::digest(&meta).into();
        let result = Self {
            side: Side::Solution,
            persistent: persistent.map(|(session, position)| {
                (
                    session,
                    position,
                    transport.boundary.expect("validated boundary"),
                )
            }),
            other_termination: transport.termination[1].expect("validated interactor root exit"),
            meta,
            events,
            expected,
            input,
            prefixes,
            close_observed: close_observed.ok_or_else(|| invalid("missing input close"))?,
            close_reason: close_reason.expect("validated input close reason"),
            termination: transport.termination[0].unwrap_or(Termination::Unknown),
            idle_us,
            digest,
        };
        if interactor {
            result.for_interactor()
        } else {
            Ok(result)
        }
    }
    pub fn persistent(&self) -> Option<(u32, u32, u64)> {
        self.persistent
    }
    pub fn side(&self) -> Side {
        self.side
    }
    /// Mirror already verified ordered events; original file bytes and digest
    /// remain intact when this source is frozen into the new job.
    pub fn for_interactor(&self) -> Result<Self, SourceError> {
        if self.side == Side::Interactor {
            return Ok(self.clone());
        }
        let mut mirrored = self.clone();
        mirrored.side = Side::Interactor;
        std::mem::swap(&mut mirrored.expected, &mut mirrored.input);
        std::mem::swap(&mut mirrored.termination, &mut mirrored.other_termination);
        let mut transport = Transport {
            persistent: self.persistent.is_some(),
            ..Transport::default()
        };
        let mut prefixes = Vec::new();
        let mut close = None;
        let mut reason = None;
        for line in self.events.split_inclusive(|&b| b == b'\n') {
            transport.event(&json(line)?, 1, &mut prefixes, &mut close, &mut reason)?;
        }
        mirrored.prefixes = prefixes;
        mirrored.close_observed = close.ok_or_else(|| invalid("missing interactor input close"))?;
        mirrored.close_reason = reason.expect("verified close reason");
        Ok(mirrored)
    }
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    pub fn recorded_termination(&self) -> Termination {
        self.termination
    }
    pub fn idle(&self) -> Duration {
        Duration::from_micros(self.idle_us.unwrap_or(1_000_000))
    }
    pub fn lengths(&self) -> [u64; 4] {
        self.files().map(|(_, bytes)| bytes.len() as u64)
    }
    fn files(&self) -> [(&'static str, &[u8]); 4] {
        [
            (NAMES[0], &self.meta),
            (NAMES[1], &self.events),
            (
                NAMES[2],
                if self.side == Side::Solution {
                    &self.expected
                } else {
                    &self.input
                },
            ),
            (
                NAMES[3],
                if self.side == Side::Solution {
                    &self.input
                } else {
                    &self.expected
                },
            ),
        ]
    }
    /// All bytes have already been verified and are owned here. The exact
    /// reservation precedes file creation; a second digest check binds each
    /// frozen file to these verified bytes, independently of source pruning.
    pub fn freeze(
        &self,
        job: &crate::storage::admission::RegisteredJob,
    ) -> Result<PathBuf, crate::storage::inputs::InputsError> {
        for (name, bytes) in self.files() {
            let mut reader = bytes;
            let copy = job.inputs().copy_exact(
                &Path::new("transcript").join(name),
                &mut reader,
                bytes.len() as u64,
            )?;
            if copy.len != bytes.len() as u64
                || copy.sha256 != <[u8; 32]>::from(Sha256::digest(bytes))
            {
                return Err(crate::storage::StorageError::io(
                    &copy.path,
                    io::Error::other("frozen transcript length or SHA-256 mismatch"),
                )
                .into());
            }
        }
        Ok(job.dir.join("inputs").join("transcript"))
    }
}

#[derive(Default)]
struct Transport {
    persistent: bool,
    boundary: Option<u64>,
    seq: u64,
    at_us: u64,
    records: [u64; 2],
    read: [u64; 2],
    forwarded: [u64; 2],
    eof: [bool; 2],
    closed: [bool; 2],
    termination: [Option<Termination>; 2],
}
impl Transport {
    fn event(
        &mut self,
        event: &Value,
        output: usize,
        prefixes: &mut Vec<Prefix>,
        close_observed: &mut Option<u64>,
        close_reason: &mut Option<&'static str>,
    ) -> Result<(), SourceError> {
        if self.boundary.is_some() {
            return Err(invalid("transcript event follows persistent boundary"));
        }
        let seq = number(event, "seq")?;
        let at_us = number(event, "at_us")?;
        if seq != self.seq || at_us < self.at_us {
            return Err(invalid(
                "nonconsecutive sequence or decreasing observation time",
            ));
        }
        self.seq += 1;
        self.at_us = at_us;
        let direction = match member(event, "direction")? {
            Value::Null => None,
            Value::String(value) if value == "s_to_i" => Some(0),
            Value::String(value) if value == "i_to_s" => Some(1),
            _ => return Err(invalid("invalid transcript direction")),
        };
        let kind = text(event, "kind")?;
        let variant: &[&str] = match kind {
            "read" => &["offset", "bytes"],
            "forward" => &["offset", "bytes", "s_observed", "s_delivered"],
            "eof" => &["offset"],
            "close" => &["offset", "reason", "s_observed", "s_delivered"],
            "boundary" if self.persistent => &["offset", "unconsumed", "s_observed", "s_delivered"],
            "write_failed" => &["offset", "os_error"],
            "root_exit" => &["side", "termination"],
            "gap" => return Err(invalid("a complete transcript contains a gap")),
            _ => return Err(invalid("invalid transcript event kind")),
        };
        let mut fields = vec!["seq", "at_us", "kind", "direction"];
        fields.extend_from_slice(variant);
        keys(event, &fields)?;
        if kind == "root_exit" {
            if direction.is_some() {
                return Err(invalid("process event has a transport direction"));
            }
            let index = match text(event, "side")? {
                "solution" => 0,
                "interactor" => 1,
                _ => return Err(invalid("invalid root-exit side")),
            };
            self.charge(index)?;
            if self.termination[index].is_some() {
                return Err(invalid("duplicate root exit"));
            }
            self.termination[index] = Some(termination(member(event, "termination")?)?);
            return Ok(());
        }
        let index = direction.ok_or_else(|| invalid("transport event has no direction"))?;
        self.charge(index)?;
        let offset = number(event, "offset")?;
        if matches!(kind, "forward" | "close" | "boundary")
            && (number(event, "s_observed")? != self.read[0]
                || number(event, "s_delivered")? != self.forwarded[0])
        {
            return Err(invalid(
                "transport gates disagree with preceding ordered events",
            ));
        }
        match kind {
            "read" => {
                let bytes = bytes(event)?;
                if self.eof[index] || offset != self.read[index] {
                    return Err(invalid("read after EOF or noncontiguous read offset"));
                }
                self.read[index] = self.read[index]
                    .checked_add(bytes)
                    .filter(|v| *v <= BYTE_CAP)
                    .ok_or_else(|| invalid("transcript raw-byte cap exceeded"))?;
            }
            "forward" => {
                let bytes = bytes(event)?;
                let end = offset
                    .checked_add(bytes)
                    .ok_or_else(|| invalid("forward overflow"))?;
                if self.closed[index] || offset != self.forwarded[index] || end > self.read[index] {
                    return Err(invalid(
                        "forward skips, overlaps, follows close or precedes read",
                    ));
                }
                self.forwarded[index] = end;
                if index != output {
                    prefixes.push(Prefix {
                        offset: offset as usize,
                        bytes: bytes as usize,
                        observed: self.read[output],
                    });
                }
            }
            "eof" => {
                if self.eof[index] || offset != self.read[index] {
                    return Err(invalid("duplicate EOF or invalid final read offset"));
                }
                self.eof[index] = true;
            }
            "boundary" => {
                let unconsumed = number(event, "unconsumed")?;
                if index != 0
                    || self.boundary.is_some()
                    || self.closed[0]
                    || !self.closed[1]
                    || self.termination[1].is_none()
                    || offset != self.forwarded[0]
                    || unconsumed > self.read[0]
                    || unconsumed < self.read[0] - self.forwarded[0]
                {
                    return Err(invalid("invalid persistent boundary"));
                }
                self.boundary = Some(unconsumed);
                self.closed[0] = true;
                if output == 1 {
                    *close_observed = Some(self.read[1]);
                    *close_reason = Some("boundary");
                }
            }
            "close" => {
                let reason = text(event, "reason")?;
                if (self.persistent && index == 0)
                    || !matches!(reason, "eof" | "peer_exit" | "broken_pipe" | "teardown")
                    || self.closed[index]
                    || offset != self.forwarded[index]
                    || reason == "eof" && (!self.eof[index] || offset != self.read[index])
                {
                    return Err(invalid("invalid destination close"));
                }
                self.closed[index] = true;
                if index != output {
                    *close_observed = Some(self.read[output]);
                    *close_reason = Some(match reason {
                        "eof" => "eof",
                        "peer_exit" => "peer_exit",
                        "broken_pipe" => "broken_pipe",
                        _ => "teardown",
                    });
                }
            }
            "write_failed" => {
                if self.closed[index] || offset != self.forwarded[index] {
                    return Err(invalid(
                        "write failure after close or invalid prefix offset",
                    ));
                }
                let error = member(event, "os_error")?;
                if !error.is_null() && error.as_i64().and_then(|v| i32::try_from(v).ok()).is_none()
                {
                    return Err(invalid("invalid transport OS error"));
                }
            }
            _ => unreachable!("validated transport kind"),
        }
        Ok(())
    }
    fn charge(&mut self, direction: usize) -> Result<(), SourceError> {
        self.records[direction] += 1;
        if self.records[direction] > RECORD_CAP {
            return Err(invalid("transcript direction record cap exceeded"));
        }
        Ok(())
    }
}

fn bounded(reader: &mut dyn Read, cap: u64) -> Result<Box<[u8]>, SourceError> {
    let mut bytes = Vec::new();
    reader.take(cap + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(invalid("transcript file exceeds its byte cap"));
    }
    Ok(bytes.into_boxed_slice())
}
fn json(bytes: &[u8]) -> Result<Value, SourceError> {
    read_json(bytes).map_err(|e| invalid(&e.to_string()))
}
fn member<'a>(value: &'a Value, name: &str) -> Result<&'a Value, SourceError> {
    value
        .get(name)
        .ok_or_else(|| invalid("missing transcript field"))
}
fn text<'a>(value: &'a Value, name: &str) -> Result<&'a str, SourceError> {
    member(value, name)?
        .as_str()
        .ok_or_else(|| invalid("expected transcript string"))
}
fn number(value: &Value, name: &str) -> Result<u64, SourceError> {
    read_u64(member(value, name)?).map_err(|e| invalid(&e.to_string()))
}
fn keys(value: &Value, names: &[&str]) -> Result<(), SourceError> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid("expected transcript object"))?;
    if object.len() != names.len() || names.iter().any(|name| !object.contains_key(*name)) {
        return Err(invalid("unknown or missing transcript field"));
    }
    Ok(())
}
fn bytes(event: &Value) -> Result<u64, SourceError> {
    member(event, "bytes")?
        .as_u64()
        .filter(|v| (1..=65_536).contains(v))
        .ok_or_else(|| invalid("transcript byte count must be 1 through 65536"))
}
fn hash(value: &Value, name: &str) -> Result<[u8; 32], SourceError> {
    let value = text(value, name)?;
    if value.len() != 64
        || !value
            .bytes()
            .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
    {
        return Err(invalid("invalid transcript SHA-256"));
    }
    let mut digest = [0; 32];
    for (index, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[2 * index..2 * index + 2], 16)
            .map_err(|_| invalid("invalid transcript SHA-256"))?;
    }
    Ok(digest)
}
fn termination(value: &Value) -> Result<Termination, SourceError> {
    let result = match text(value, "kind")? {
        "exited" => {
            keys(value, &["kind", "code", "ntstatus"])?;
            let code = member(value, "code")?
                .as_i64()
                .filter(|v| (-2_147_483_648..=4_294_967_295).contains(v))
                .ok_or_else(|| invalid("invalid transcript exit code"))?;
            Termination::Exited { code }
        }
        "signalled" => {
            keys(value, &["kind", "signal", "core_dumped"])?;
            let signal = member(value, "signal")?
                .as_i64()
                .and_then(|v| i32::try_from(v).ok())
                .ok_or_else(|| invalid("invalid transcript signal"))?;
            let core_dumped = member(value, "core_dumped")?
                .as_bool()
                .ok_or_else(|| invalid("invalid transcript core flag"))?;
            Termination::Signalled {
                signal,
                core_dumped,
            }
        }
        "unknown" => {
            keys(value, &["kind"])?;
            Termination::Unknown
        }
        _ => return Err(invalid("invalid transcript termination kind")),
    };
    let encoded = crate::report::wire::transcript_termination(result);
    let expected = json(&crate::report::wire::value::encode(&encoded))?;
    if value != &expected {
        return Err(invalid("invalid transcript termination fields"));
    }
    Ok(result)
}
