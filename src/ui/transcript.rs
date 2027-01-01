//! Contract-only transcript presentation models and bounded format-2/3 reader.
use std::io::Read;
use std::path::{Component, Path};

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{documents as doc, format as fmt};
use crate::report::wire::read;

pub const TOTAL_CAP: usize = 8 * 1024 * 1024;
const FILE_CAP: usize = 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Session {
    pub persistent: bool,
    pub dir: Option<String>,
    pub status: String,
    pub header: String,
    pub counts: String,
}
impl Session {
    pub fn from_report(test: &Value, solution: &doc::Run, report: &Value) -> Option<Box<Self>> {
        let mut session = Self::parse(test, solution, report["problem"]["kind"] == "interactive")?;
        if test["session"]["transcript"]["kind"] == "failed" {
            // Failed status has no dir member. Storage places session files in
            // the interactor execution's run directory, even on writer failure.
            session.dir = test["judges"]
                .as_array()
                .and_then(|judges| judges.iter().find(|judge| judge["role"] == "interactor"))
                .and_then(|judge| judge["execution"].as_u64())
                .and_then(|index| usize::try_from(index).ok())
                .and_then(|index| report["executions"].get(index))
                .and_then(|execution| execution["run"].as_str())
                .map(|run| format!("{run}/transcript"));
        }
        if let Some(p) = test["session"].get("persistent").filter(|p| !p.is_null()) {
            if let (Some(index), Some(position)) = (p["session"].as_u64(), p["position"].as_u64()) {
                if let Some(count) = report["sessions"]
                    .get(index as usize)
                    .and_then(|s| s["tests"].as_array())
                    .map(Vec::len)
                {
                    session.header =
                        format!("case {}/{} | {}", position + 1, count, session.header);
                }
            }
        }
        Some(session)
    }
    pub fn parse(test: &Value, solution: &doc::Run, interactive: bool) -> Option<Box<Self>> {
        if !interactive && test["session"].is_null() {
            return None;
        }
        let session = &test["session"];
        let transcript = &session["transcript"];
        let directions = session["directions"].as_array();
        let count = |index: usize| {
            directions
                .and_then(|d| d.get(index))
                .and_then(|d| read::read_u64(&d["read"]).ok())
                .map(crate::human::size)
                .unwrap_or_else(|| "unavailable".into())
        };
        let status = transcript["kind"].as_str().unwrap_or("unavailable");
        let interactor_exit = session["facts"]
            .as_array()
            .and_then(|facts| {
                facts
                    .iter()
                    .find(|fact| fact["kind"] == "root_exited" && fact["role"] == "interactor")
            })
            .map(|fact| fmt::exit("", &fact["status"].to_string()))
            .unwrap_or_else(|| "-".into());
        Some(Box::new(Self {
            persistent: !session["persistent"].is_null(),
            dir: transcript["dir"].as_str().map(str::to_owned),
            status: if status == "gapped" {
                format!(
                    "gapped | {} records / {} dropped",
                    transcript["dropped_records"].as_str().unwrap_or("?"),
                    crate::human::memory_limit(read::read_u64(&transcript["dropped_bytes"]).ok())
                )
            } else if status == "failed" {
                format!("failed | {}", transcript["error"].as_str().unwrap_or("?"))
            } else {
                status.into()
            },
            header: format!(
                "{} | S {} | I {} | {}",
                fmt::human(
                    session["verdict"]["fail"]
                        .as_str()
                        .or_else(|| session["verdict"]["kind"].as_str())
                        .unwrap_or("unknown")
                ),
                fmt::exit("", &solution.exit),
                interactor_exit,
                fmt::duration(read::read_u64(&session["timing"]["elapsed_us"]).ok())
            ),
            counts: format!("S -> I {} | I -> S {}", count(0), count(1)),
        }))
    }
}

#[derive(Clone, Debug)]
pub struct Playback {
    pub source_job: String,
    pub source_test: String,
    pub offset: Option<u64>,
    pub outcome: String,
    pub summary: String,
}
impl Playback {
    // The enclosing versioned report has already passed wire validation.
    pub fn parse(report: &Value) -> Option<Box<Self>> {
        let replay = report.get("replay").filter(|r| r["mode"] == "transcript")?;
        let outcome = replay["outcome"].as_str().unwrap_or("unavailable");
        let offset = read::read_u64(&replay["offset"]).ok();
        let termination = match replay["termination_matches"].as_bool() {
            Some(true) => "termination matched",
            Some(false) => "termination differed",
            None => "termination unknown",
        };
        let bytes = |key: &str| {
            replay[key]
                .as_u64()
                .map(|n| format!("0x{n:02X}"))
                .unwrap_or_else(|| "absent".into())
        };
        Some(Box::new(Self {
            source_job: replay["source"]["job"].as_str().unwrap_or("").into(),
            source_test: replay["source"]["test"].as_str().unwrap_or("").into(),
            offset,
            outcome: outcome.into(),
            summary: format!(
                "{}{} | {}{} | {termination}{}{}",
                if replay["side"] == "interactor" {
                    "interactor playback | "
                } else {
                    ""
                },
                if replay["eager"] == true {
                    "eager"
                } else {
                    "paced"
                },
                fmt::human(outcome),
                offset.map(|n| format!(" at byte {n}")).unwrap_or_default(),
                if offset.is_some() {
                    format!(
                        " | expected {}, actual {}",
                        bytes("expected_byte"),
                        bytes("actual_byte")
                    )
                } else {
                    String::new()
                },
                if replay["side"] == "interactor" {
                    match if replay["judge"]["actual"].is_null() {
                        None
                    } else {
                        replay["judge"]["matches"].as_bool()
                    } {
                        Some(true) => " | judge matched",
                        Some(false) => " | judge differed",
                        None => " | judge unknown",
                    }
                } else {
                    ""
                }
            ),
        }))
    }
}

#[derive(Debug)]
pub enum Kind {
    Read,
    Forward,
    Marker(String),
    Gap(u64),
    Error(String),
}
#[derive(Debug)]
pub struct Row {
    pub at: u64,
    pub direction: Option<usize>,
    pub offset: u64,
    pub bytes: usize,
    pub kind: Kind,
}
impl Row {
    pub fn marker(&self) -> bool {
        !matches!(self.kind, Kind::Read | Kind::Forward)
    }
}
#[derive(Debug, Default)]
pub struct Data {
    pub rows: Vec<Row>,
    pub raw: [Vec<u8>; 2],
    pub truncated: bool,
}
impl Data {
    pub fn error(message: String) -> Self {
        let mut data = Self::default();
        data.push_error(message);
        data
    }
    fn push_error(&mut self, message: String) {
        self.rows.push(Row {
            at: self.rows.last().map_or(0, |r| r.at),
            direction: None,
            offset: 0,
            bytes: 0,
            kind: Kind::Error(message),
        });
    }
    pub fn chunk(&self, row: &Row) -> &[u8] {
        row.direction
            .and_then(|d| self.raw.get(d))
            .and_then(|raw| {
                usize::try_from(row.offset).ok().and_then(|start| {
                    start
                        .checked_add(row.bytes)
                        .and_then(|end| raw.get(start..end))
                })
            })
            .unwrap_or_default()
    }
    pub fn divergence(&self, offset: u64) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| {
                row.direction == Some(0)
                    && matches!(row.kind, Kind::Read)
                    && offset >= row.offset
                    && offset - row.offset < row.bytes as u64
            })
            .or_else(|| {
                // An excess byte is beyond the final chunk: select S's EOF marker.
                self.rows.iter().position(|row| {
                    row.direction == Some(0)
                        && row.offset == offset
                        && matches!(&row.kind, Kind::Marker(label) if label == "EOF")
                })
            })
    }
    pub fn load(cwd: &Path, job: &str, session: &Session) -> Self {
        let result = (|| -> doc::Result<Self> {
            crate::storage::job::JobId::parse(job).map_err(|e| e.to_string())?;
            let relative = session.dir.as_deref().ok_or("transcript not retained")?;
            let relative = Path::new(relative);
            if relative
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
            {
                return Err("invalid transcript path".into());
            }
            let root = crate::workspace::find_root(cwd).map_err(|e| e.to_string())?;
            let base = root.join(".cpforge").join("runs").join(job);
            let mut directory =
                crate::storage::checked_path(&root, &base, false).map_err(|e| e.to_string())?;
            for component in relative.components() {
                directory.push(component);
                let metadata = std::fs::symlink_metadata(&directory).map_err(|e| e.to_string())?;
                if crate::storage::is_link(&metadata) || !metadata.is_dir() {
                    return Err("invalid transcript directory".into());
                }
            }
            let mut remaining = TOTAL_CAP;
            let (meta, meta_cut) =
                bounded_file(&directory.join("meta.json"), 1024, &mut remaining)?;
            if meta_cut {
                return Err("transcript metadata truncated".into());
            }
            let (solution, s_cut) =
                bounded_file(&directory.join("s_to_i.bin"), FILE_CAP, &mut remaining)?;
            let (interactor, i_cut) =
                bounded_file(&directory.join("i_to_s.bin"), FILE_CAP, &mut remaining)?;
            let (events, e_cut) =
                bounded_file(&directory.join("events.jsonl"), remaining, &mut remaining)?;
            Ok(Self::parse(
                &meta,
                &events,
                [solution, interactor],
                s_cut || i_cut || e_cut,
            ))
        })();
        result.unwrap_or_else(Self::error)
    }
    pub fn parse(meta: &[u8], events: &[u8], raw: [Vec<u8>; 2], truncated: bool) -> Self {
        let mut data = Self {
            rows: Vec::new(),
            raw,
            truncated,
        };
        let result = data.parse_records(meta, events);
        if let Err(error) = result {
            data.push_error(error);
        }
        if truncated {
            data.push_error(
                "Transcript truncated at the display read cap (8 MiB total; 1 MiB per raw file)"
                    .into(),
            );
        }
        data
    }
    fn parse_records(&mut self, meta: &[u8], events: &[u8]) -> doc::Result<()> {
        let meta = read::read_json(meta).map_err(|e| e.to_string())?;
        let persistent = meta["schema"] == 3;
        if meta["schema"] != 2 && !persistent {
            return Err("unknown transcript format; diagnostic excerpt unavailable".into());
        }
        if !matches!(meta["mode"].as_str(), Some("session" | "playback"))
            || meta["complete"].as_bool().is_none()
        {
            return Err("invalid transcript metadata".into());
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
        if meta.get("side").is_some() {
            if meta["mode"] != "playback" || meta["side"] != "interactor" {
                return Err("invalid playback side".into());
            }
            fields.push("side");
        }
        if persistent {
            fields.push("persistent");
            let p = &meta["persistent"];
            if meta["mode"] != "session"
                || p.as_object().is_none_or(|o| o.len() != 2)
                || ["session", "position"]
                    .iter()
                    .any(|key| read::read_u32(&p[key]).is_err())
            {
                return Err("invalid persistent transcript metadata".into());
            }
        }
        if meta.as_object().is_none_or(|o| o.len() != fields.len())
            || fields.iter().any(|key| meta.get(key).is_none())
        {
            return Err("unknown or missing transcript metadata field".into());
        }
        for field in ["events", "s_read", "i_read", "s_forwarded", "i_forwarded"] {
            number(&meta, field)?;
        }
        if !meta["idle_us"].is_null() && number(&meta, "idle_us")? == 0 {
            return Err("invalid transcript idle bound".into());
        }
        for field in ["events_sha256", "s_sha256", "i_sha256"] {
            let hash = doc::text(doc::member(&meta, field)?)?;
            if hash.len() != 64
                || !hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("invalid transcript SHA-256".into());
            }
        }
        let mut transport = Transport {
            persistent,
            ..Transport::default()
        };
        for line in events.split_inclusive(|b| *b == b'\n') {
            if line.len() > 512 || !line.ends_with(b"\n") {
                return Err(
                    "corrupt or truncated transcript record (512-byte limit / missing newline)"
                        .into(),
                );
            }
            let value =
                read::read_json(line).map_err(|e| format!("corrupt transcript record: {e}"))?;
            let previous = transport.at;
            let row = transport.record(&value, &self.raw)?;
            if row.at.saturating_sub(previous) > 100_000 {
                self.rows.push(Row {
                    at: row.at,
                    direction: None,
                    offset: 0,
                    bytes: 0,
                    kind: Kind::Gap(row.at - previous),
                });
            }
            self.rows.push(row);
        }
        if self.truncated {
            return Ok(());
        }
        if transport.records != number(&meta, "events")? {
            return Err("transcript event count disagrees with metadata".into());
        }
        for (bytes, key) in [
            (events, "events_sha256"),
            (&self.raw[0], "s_sha256"),
            (&self.raw[1], "i_sha256"),
        ] {
            let digest = Sha256::digest(bytes);
            let expected = doc::text(doc::member(&meta, key)?)?;
            let actual = digest.iter().fold(String::new(), |mut s, byte| {
                use std::fmt::Write;
                let _ = write!(s, "{byte:02x}");
                s
            });
            if actual != expected {
                return Err(format!("transcript {key} mismatch"));
            }
        }
        let exits_complete = if meta["mode"] == "playback" {
            let side = usize::from(meta["side"] == "interactor");
            transport.exited[side] && !transport.exited[1 - side]
        } else if persistent {
            transport.exited[1] && transport.boundary
        } else {
            transport.exited.into_iter().all(|v| v)
        };
        if meta["complete"] == true
            && (transport.gapped
                || !transport.closed.into_iter().all(|v| v)
                || !exits_complete
                || transport.read != [number(&meta, "s_read")?, number(&meta, "i_read")?]
                || transport.forwarded
                    != [number(&meta, "s_forwarded")?, number(&meta, "i_forwarded")?]
                || transport.read != self.raw.each_ref().map(|b| b.len() as u64))
        {
            return Err("incomplete transcript or counters disagree with metadata".into());
        }
        Ok(())
    }
}

fn bounded_file(path: &Path, cap: usize, remaining: &mut usize) -> doc::Result<(Vec<u8>, bool)> {
    let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if crate::storage::is_link(&metadata) || !metadata.is_file() {
        return Err("expected a regular transcript file, no links".into());
    }
    let mut file = crate::tests_store::open_regular(path).map_err(|e| e.to_string())?;
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    let limit = cap.min(*remaining);
    let mut bytes = Vec::new();
    // Every I/O request is bounded to at most 1 MiB, including the event file.
    while bytes.len() < limit {
        let count = (limit - bytes.len()).min(FILE_CAP);
        let before = bytes.len();
        (&mut file)
            .take(count as u64)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() - before < count {
            break;
        }
    }
    *remaining -= bytes.len();
    let cut = len > bytes.len() as u64;
    Ok((bytes, cut))
}
fn number(value: &Value, key: &str) -> doc::Result<u64> {
    read::read_u64(doc::member(value, key)?).map_err(|e| e.to_string())
}

#[derive(Default)]
struct Transport {
    persistent: bool,
    boundary: bool,
    seq: u64,
    records: u64,
    at: u64,
    read: [u64; 2],
    forwarded: [u64; 2],
    eof: [bool; 2],
    closed: [bool; 2],
    exited: [bool; 2],
    gapped: bool,
}
impl Transport {
    fn record(&mut self, value: &Value, raw: &[Vec<u8>; 2]) -> doc::Result<Row> {
        if self.boundary {
            return Err("transcript event follows persistent boundary".into());
        }
        let seq = number(value, "seq")?;
        let at = number(value, "at_us")?;
        if seq != self.seq || at < self.at {
            return Err("transcript sequence/timestamp out of order".into());
        }
        self.seq = seq.checked_add(1).ok_or("transcript sequence overflow")?;
        self.records += 1;
        self.at = at;
        let direction = match doc::member(value, "direction")? {
            Value::Null => None,
            Value::String(s) if s == "s_to_i" => Some(0),
            Value::String(s) if s == "i_to_s" => Some(1),
            _ => return Err("unknown transcript direction".into()),
        };
        let kind = doc::text(doc::member(value, "kind")?)?;
        let mut row = Row {
            at,
            direction,
            offset: 0,
            bytes: 0,
            kind: Kind::Read,
        };
        let fields: &[&str] = match kind {
            "read" => &["offset", "bytes"],
            "forward" => &["offset", "bytes", "s_observed", "s_delivered"],
            "eof" => &["offset"],
            "close" => &["offset", "reason", "s_observed", "s_delivered"],
            "boundary" if self.persistent => &["offset", "unconsumed", "s_observed", "s_delivered"],
            "write_failed" => &["offset", "os_error"],
            "root_exit" => &["side", "termination"],
            "gap" => &["first", "last", "records", "bytes"],
            _ => return Err(format!("unknown transcript record: {}", doc::clean(kind))),
        };
        if value
            .as_object()
            .is_none_or(|o| o.len() != 4 + fields.len())
            || fields.iter().any(|key| value.get(key).is_none())
        {
            return Err("unknown or missing transcript record field".into());
        }
        if kind == "root_exit" {
            let side = match value["side"].as_str() {
                Some("solution") => 0,
                Some("interactor") => 1,
                _ => return Err("unknown transcript process".into()),
            };
            if direction.is_some()
                || self.exited[side]
                || crate::report::wire::read_termination(&value["termination"]).is_err()
            {
                return Err("invalid transcript root exit".into());
            }
            self.exited[side] = true;
            row.kind = Kind::Marker(format!(
                "{} {}",
                if side == 0 { "S" } else { "I" },
                fmt::exit("", &value["termination"].to_string())
            ));
            return Ok(row);
        }
        let d = direction.ok_or("missing transcript direction")?;
        if kind == "gap" {
            let first = number(value, "first")?;
            let last = number(value, "last")?;
            let records = number(value, "records")?;
            let bytes = number(value, "bytes")?;
            if last < first || records == 0 || records - 1 > last - first {
                return Err("invalid transcript gap".into());
            }
            self.gapped = true;
            row.kind = Kind::Marker(format!(
                "GAP | {records} records / {} dropped",
                crate::human::size(bytes)
            ));
            return Ok(row);
        }
        row.offset = number(value, "offset")?;
        if matches!(kind, "forward" | "close" | "boundary") {
            let observed = number(value, "s_observed")?;
            let delivered = number(value, "s_delivered")?;
            if !self.gapped && (observed != self.read[0] || delivered != self.forwarded[0]) {
                return Err("transcript forwarding counters out of order".into());
            }
        }
        match kind {
            "read" | "forward" => {
                row.bytes = doc::member(value, "bytes")?
                    .as_u64()
                    .filter(|n| (1..=65_536).contains(n))
                    .ok_or("invalid transcript chunk size")? as usize;
                let end = row
                    .offset
                    .checked_add(row.bytes as u64)
                    .ok_or("transcript chunk overflow")?;
                if end > raw[d].len() as u64 {
                    return Err("transcript chunk exceeds retained raw bytes".into());
                }
                let read_end = self.read[d];
                let (counter, ended) = if kind == "read" {
                    (&mut self.read[d], self.eof[d])
                } else {
                    (&mut self.forwarded[d], self.closed[d])
                };
                if !self.gapped
                    && (ended || row.offset != *counter || kind == "forward" && end > read_end)
                {
                    return Err("transcript chunk skips/overlaps or follows EOF/close".into());
                }
                *counter = end;
                row.kind = if kind == "read" {
                    Kind::Read
                } else {
                    Kind::Forward
                };
            }
            "eof" => {
                if !self.gapped && (self.eof[d] || row.offset != self.read[d]) {
                    return Err("invalid transcript EOF".into());
                }
                self.eof[d] = true;
                row.kind = Kind::Marker("EOF".into());
            }
            "boundary" => {
                let unconsumed = number(value, "unconsumed")?;
                if d != 0
                    || self.boundary
                    || !self.gapped
                        && (self.closed[0]
                            || !self.closed[1]
                            || !self.exited[1]
                            || row.offset != self.forwarded[0]
                            || unconsumed > self.read[0]
                            || unconsumed < self.read[0] - self.forwarded[0])
                {
                    return Err("invalid persistent boundary".into());
                }
                self.boundary = true;
                self.closed[0] = true;
                row.kind = Kind::Marker(format!(
                    "boundary | {} unconsumed",
                    crate::human::size(unconsumed)
                ));
            }
            "close" => {
                let reason = doc::text(doc::member(value, "reason")?)?;
                if (self.persistent && d == 0)
                    || !matches!(reason, "eof" | "peer_exit" | "broken_pipe" | "teardown")
                    || !self.gapped
                        && (self.closed[d]
                            || row.offset != self.forwarded[d]
                            || reason == "eof" && (!self.eof[d] || row.offset != self.read[d]))
                {
                    return Err("invalid transcript close".into());
                }
                self.closed[d] = true;
                row.kind = Kind::Marker(format!("close | {}", fmt::human(reason)));
            }
            "write_failed" => {
                let error = doc::member(value, "os_error")?;
                if !error.is_null() && error.as_i64().and_then(|n| i32::try_from(n).ok()).is_none()
                    || !self.gapped && (self.closed[d] || row.offset != self.forwarded[d])
                {
                    return Err("invalid transcript write failure".into());
                }
                row.kind = Kind::Marker(format!("write failed | {error}"));
            }
            _ => return Err("invalid transcript record".into()),
        }
        Ok(row)
    }
}

#[cfg(test)]
#[path = "transcript_tests.rs"]
mod tests;
