//! One transport sequencer, with a bounded, nonblocking queue to the disk worker.
use super::*;
use crate::report::wire::value::{Value, b, encode, n, obj, opt, s, u};
use crate::supervisor::{global_bounds, sys};
use sha2::{Digest, Sha256};
use std::io;
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::time::Instant;
use tokio::sync::oneshot;

pub(super) const BYTE_CAP: u64 = 1024 * 1024;
pub(super) const RECORD_CAP: u64 = 65_536;
const GAP_CAP: usize = 64;
const NAMES: [&str; 2] = ["s_to_i", "i_to_s"];

#[derive(Clone, Debug)]
struct Failure {
    error: String,
    at_offset: u64,
}
struct Message {
    line: Vec<u8>,
    bytes: Box<[u8]>,
    direction: usize,
    offset: u64,
    gaps: Vec<Vec<u8>>,
}
struct Final {
    gaps: Vec<Vec<u8>>,
    complete: bool,
}
/// Only producers acquire this lock. The disk worker never acquires it.
struct Sequencer {
    mode: TranscriptMode,
    queue: Option<mpsc::SyncSender<Message>>,
    failure: Arc<OnceLock<Failure>>,
    stats: [TranscriptStatistics; 2],
    read: [u64; 2],
    forwarded: [u64; 2],
    closed: [bool; 2],
    exited: [bool; 2],
    raw_dropped: [bool; 2],
    pending: Vec<(usize, TranscriptGap, u64)>,
    last_drop: Option<(usize, u64)>,
    sequence: u64,
    origin: Instant,
}
impl Sequencer {
    fn event(
        &mut self,
        direction: Option<usize>,
        kind: &str,
        fields: Vec<(&'static str, Value)>,
        bytes: &[u8],
    ) {
        self.event_for(
            direction.expect("directional transport event"),
            direction,
            kind,
            fields,
            bytes,
        );
    }
    fn event_for(
        &mut self,
        index: usize,
        direction: Option<usize>,
        kind: &str,
        fields: Vec<(&'static str, Value)>,
        bytes: &[u8],
    ) {
        let seq = self.sequence;
        self.sequence += 1;
        let at = micros(self.origin);
        let mut members = vec![
            ("seq", u(seq)),
            ("at_us", u(at)),
            ("kind", s(kind)),
            ("direction", opt(direction, |d| s(NAMES[d]))),
        ];
        members.extend(fields);
        let mut line = encode(&Value::Object(members));
        line.push(b'\n');
        let offset = self.read[index];
        let stats = &self.stats[index];
        if line.len() > 512 {
            let _ = self.failure.set(Failure {
                error: "transcript event exceeds 512 bytes".into(),
                at_offset: offset,
            });
        }
        if self.failure.get().is_none()
            && stats.retained_records < RECORD_CAP
            && stats.retained_bytes + bytes.len() as u64 <= BYTE_CAP
            && (bytes.is_empty() || !self.raw_dropped[index])
        {
            let message = Message {
                line,
                bytes: bytes.into(),
                direction: index,
                offset,
                gaps: self
                    .pending
                    .iter()
                    .map(|(d, gap, at)| gap_line(*d, gap, *at))
                    .collect(),
            };
            if self
                .queue
                .as_ref()
                .is_some_and(|q| q.try_send(message).is_ok())
            {
                self.pending.clear();
                self.stats[index].retained_records += 1;
                self.stats[index].retained_bytes += bytes.len() as u64;
                self.last_drop = None;
                return;
            }
        }
        self.raw_dropped[index] |= !bytes.is_empty();
        let gap = TranscriptGap {
            first_record: seq,
            last_record: seq,
            start_offset: offset,
            end_offset: offset.saturating_add(bytes.len() as u64),
            dropped_bytes: bytes.len() as u64,
            records: 1,
            ranges: 1,
        };
        let consecutive = self.last_drop == seq.checked_sub(1).map(|last| (index, last));
        let stats = &mut self.stats[index];
        if consecutive {
            if let Some(last) = stats
                .further_gaps
                .as_mut()
                .or_else(|| stats.gaps.last_mut())
            {
                merge(last, &gap);
            }
            if stats.further_gaps.is_none() {
                if let Some((_, last, _)) = self.pending.last_mut().filter(|(d, _, _)| *d == index)
                {
                    merge(last, &gap);
                }
            }
        } else if stats.gaps.len() < GAP_CAP {
            stats.gaps.push(gap.clone());
            self.pending.push((index, gap, at));
        } else if let Some(last) = &mut stats.further_gaps {
            last.ranges += 1;
            merge(last, &gap);
        } else {
            stats.further_gaps = Some(gap);
        }
        self.last_drop = Some((index, seq));
    }
    fn complete(&self) -> bool {
        self.closed.into_iter().all(|v| v)
            && match self.mode {
                TranscriptMode::Session => self.exited[0] && self.exited[1],
                TranscriptMode::Persistent { .. } => self.exited[1],
                TranscriptMode::Playback => self.exited[0],
                TranscriptMode::PlaybackInteractor => self.exited[1],
            }
            && self
                .stats
                .iter()
                .all(|s| s.gaps.is_empty() && s.further_gaps.is_none())
            && self.failure.get().is_none()
    }
}
fn merge(target: &mut TranscriptGap, next: &TranscriptGap) {
    target.last_record = next.last_record;
    target.start_offset = target.start_offset.min(next.start_offset);
    target.end_offset = target.end_offset.max(next.end_offset);
    target.dropped_bytes += next.dropped_bytes;
    target.records += next.records;
}
fn micros(origin: Instant) -> u64 {
    origin.elapsed().as_micros().min(u64::MAX as u128) as u64
}
fn gap_line(direction: usize, gap: &TranscriptGap, at: u64) -> Vec<u8> {
    let mut line = encode(&obj([
        ("seq", u(gap.first_record)),
        ("at_us", u(at)),
        ("kind", s("gap")),
        ("direction", s(NAMES[direction])),
        ("first", u(gap.first_record)),
        ("last", u(gap.last_record)),
        ("records", u(gap.records)),
        ("bytes", u(gap.dropped_bytes)),
    ]));
    line.push(b'\n');
    line
}

pub(super) struct Direction {
    shared: Arc<Mutex<Sequencer>>,
    index: usize,
}
impl Direction {
    pub fn observed(&self, bytes: &[u8]) {
        let mut state = self.shared.lock().unwrap();
        let offset = state.read[self.index];
        if bytes.is_empty() {
            state.event(Some(self.index), "eof", vec![("offset", u(offset))], &[]);
        } else {
            state.event(
                Some(self.index),
                "read",
                vec![("offset", u(offset)), ("bytes", n(bytes.len() as u32))],
                bytes,
            );
            state.read[self.index] += bytes.len() as u64;
        }
    }
    #[cfg(test)]
    pub fn read(&self, bytes: &[u8]) {
        let mut copy = bytes.to_vec();
        self.read_with(&mut copy, |buffer| Ok(buffer.len()))
            .unwrap();
    }
    #[cfg(test)]
    pub fn eof(&self) {
        self.read_with(&mut [0; 1], |_| Ok(0)).unwrap();
    }
    /// Read readiness is awaited outside the sequencer, just like writes.
    pub fn read_with(
        &self,
        buffer: &mut [u8],
        read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
    ) -> io::Result<usize> {
        let mut state = self.shared.lock().unwrap();
        let result = read(buffer);
        if let Ok(bytes) = result {
            let offset = state.read[self.index];
            if bytes == 0 {
                state.event(Some(self.index), "eof", vec![("offset", u(offset))], &[]);
            } else {
                state.event(
                    Some(self.index),
                    "read",
                    vec![("offset", u(offset)), ("bytes", n(bytes as u32))],
                    &buffer[..bytes],
                );
                state.read[self.index] += bytes as u64;
            }
        }
        result
    }
    pub fn write_failed(&self, error: &io::Error) {
        let mut state = self.shared.lock().unwrap();
        let offset = state.forwarded[self.index];
        state.event(
            Some(self.index),
            "write_failed",
            vec![
                ("offset", u(offset)),
                (
                    "os_error",
                    opt(error.raw_os_error(), |e| Value::Number(i64::from(e))),
                ),
            ],
            &[],
        );
    }
    /// The closure must perform exactly one NONBLOCKING write. No await or disk
    /// operation may occur between that write and its observation commit.
    pub fn write(&self, write: impl FnOnce() -> io::Result<usize>) -> io::Result<usize> {
        let mut state = self.shared.lock().unwrap();
        if state.closed[self.index] {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let observed = state.read[0];
        let delivered = state.forwarded[0];
        let offset = state.forwarded[self.index];
        let result = write();
        match &result {
            Ok(bytes) if *bytes > 0 => {
                state.event(
                    Some(self.index),
                    "forward",
                    vec![
                        ("offset", u(offset)),
                        ("bytes", n(*bytes as u32)),
                        ("s_observed", u(observed)),
                        ("s_delivered", u(delivered)),
                    ],
                    &[],
                );
                state.forwarded[self.index] += *bytes as u64;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) => {}
            _ => {
                let os_error = result.as_ref().err().and_then(io::Error::raw_os_error);
                state.event(
                    Some(self.index),
                    "write_failed",
                    vec![
                        ("offset", u(offset)),
                        ("os_error", opt(os_error, |e| Value::Number(i64::from(e)))),
                    ],
                    &[],
                );
            }
        }
        result
    }
    pub fn close(&self, reason: &str, close: impl FnOnce()) {
        let mut state = self.shared.lock().unwrap();
        if state.closed[self.index] {
            return;
        }
        // The persistent S direction terminates at the measured boundary,
        // even when S reaches EOF or I closes its input earlier.
        if self.index == 0 && matches!(state.mode, TranscriptMode::Persistent { .. }) {
            close();
            return;
        }
        let fields = vec![
            ("offset", u(state.forwarded[self.index])),
            ("reason", s(reason)),
            ("s_observed", u(state.read[0])),
            ("s_delivered", u(state.forwarded[0])),
        ];
        close();
        state.closed[self.index] = true;
        state.event(Some(self.index), "close", fields, &[]);
    }
}

#[derive(Default)]
struct Shutdown {
    cancelled: Mutex<bool>,
    wake: Condvar,
}
impl Shutdown {
    fn cancel(&self) {
        *self.cancelled.lock().unwrap() = true;
        self.wake.notify_all();
    }
    fn cancelled(&self) -> bool {
        *self.cancelled.lock().unwrap()
    }
    #[cfg(debug_assertions)]
    fn delay(&self, duration: Duration) {
        let _guard = self
            .wake
            .wait_timeout_while(self.cancelled.lock().unwrap(), duration, |cancelled| {
                !*cancelled
            })
            .unwrap();
    }
}
struct Handle {
    done: oneshot::Receiver<()>,
    thread: Option<std::thread::JoinHandle<()>>,
    _credit: crate::supervisor::Credits,
}
impl Drop for Handle {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
struct Worker {
    mode: TranscriptMode,
    #[cfg(all(
        feature = "storage-test-hooks",
        any(target_os = "linux", target_os = "macos")
    ))]
    _owned: crate::supervisor::test_hooks::OwnedResource,
    files: sys::TranscriptFiles,
    receiver: mpsc::Receiver<Message>,
    final_record: Arc<OnceLock<Final>>,
    failure: Arc<OnceLock<Failure>>,
    shutdown: Arc<Shutdown>,
    test: TranscriptTestOptions,
    idle: Option<Duration>,
    hashes: [Sha256; 3],
    events: u64,
    read: [u64; 2],
    forwarded: [u64; 2],
}
impl Worker {
    fn event(&mut self, line: &[u8]) -> io::Result<()> {
        // Stored records are consecutive even when one gap summarizes many
        // dropped observations. Gap first/last retain the producer positions.
        let comma = line
            .iter()
            .position(|byte| *byte == b',')
            .expect("event common fields");
        let mut stored = format!("{{\"seq\":\"{}\"", self.events).into_bytes();
        stored.extend_from_slice(&line[comma..]);
        debug_assert!(stored.len() <= 512);
        self.files.event(&stored)?;
        self.hashes[0].update(&stored);
        self.events += 1;
        Ok(())
    }
    fn message(&mut self, message: Message) -> io::Result<()> {
        for gap in message.gaps {
            self.event(&gap)?;
        }
        #[cfg(debug_assertions)]
        if !message.bytes.is_empty()
            && self
                .test
                .fail_after_bytes
                .is_some_and(|limit| message.offset + message.bytes.len() as u64 > limit)
        {
            return Err(io::Error::other("injected transcript write failure"));
        }
        self.files.raw(message.direction, &message.bytes)?;
        self.hashes[message.direction + 1].update(&message.bytes);
        self.read[message.direction] += message.bytes.len() as u64;
        let value: serde_json::Value = serde_json::from_slice(&message.line)?;
        if value["kind"] == "forward" {
            self.forwarded[message.direction] += value["bytes"].as_u64().expect("u32 byte count");
        }
        self.event(&message.line)
    }
    fn finalize(&mut self, final_record: &Final) -> io::Result<()> {
        for gap in &final_record.gaps {
            self.event(gap)?;
        }
        let digest = |index: usize| s(format!("{:x}", self.hashes[index].clone().finalize()));
        let mut meta = obj([
            (
                "schema",
                n(if matches!(self.mode, TranscriptMode::Persistent { .. }) {
                    3
                } else {
                    2
                }),
            ),
            (
                "mode",
                s(match self.mode {
                    TranscriptMode::Session | TranscriptMode::Persistent { .. } => "session",
                    TranscriptMode::Playback | TranscriptMode::PlaybackInteractor => "playback",
                }),
            ),
            (
                "idle_us",
                opt(self.idle, |d| u(d.as_micros().min(u64::MAX as u128) as u64)),
            ),
            ("complete", b(final_record.complete)),
            ("events", u(self.events)),
            ("s_read", u(self.read[0])),
            ("i_read", u(self.read[1])),
            ("s_forwarded", u(self.forwarded[0])),
            ("i_forwarded", u(self.forwarded[1])),
            ("events_sha256", digest(0)),
            ("s_sha256", digest(1)),
            ("i_sha256", digest(2)),
        ]);
        if self.mode == TranscriptMode::PlaybackInteractor {
            if let crate::report::wire::value::Value::Object(fields) = &mut meta {
                fields.insert(2, ("side", s("interactor")));
            }
        }
        if let TranscriptMode::Persistent { session, position } = self.mode {
            if let Value::Object(fields) = &mut meta {
                fields.insert(
                    2,
                    (
                        "persistent",
                        obj([("session", n(session)), ("position", n(position))]),
                    ),
                );
            }
        }
        let meta = encode(&meta);
        debug_assert!(meta.len() <= 1024);
        self.files.finish(&meta)
    }
    fn run(mut self) {
        #[cfg(not(debug_assertions))]
        let _ = &self.test;
        #[cfg(debug_assertions)]
        self.shutdown.delay(self.test.writer_delay);
        while !self.shutdown.cancelled() {
            let message = match self.receiver.recv_timeout(Duration::from_millis(2)) {
                Ok(message) => message,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            if self.failure.get().is_none() {
                let offset = message.offset;
                if let Err(error) = self.message(message) {
                    let _ = self.failure.set(Failure {
                        error: error.to_string(),
                        at_offset: offset,
                    });
                }
            }
        }
        if !self.shutdown.cancelled() && self.failure.get().is_none() {
            let final_record = self.final_record.clone();
            if let Some(record) = final_record.get() {
                if let Err(error) = self.finalize(record) {
                    let _ = self.failure.set(Failure {
                        error: error.to_string(),
                        at_offset: self.read.iter().sum(),
                    });
                }
            }
        }
    }
}

pub(super) struct Writer {
    handle: Option<Handle>,
    shared: Arc<Mutex<Sequencer>>,
    final_record: Arc<OnceLock<Final>>,
    shutdown: Arc<Shutdown>,
    event_cursor: usize,
}
impl Drop for Writer {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}
impl Writer {
    pub fn start(
        files: sys::TranscriptFiles,
        origin: Instant,
        idle: Option<Duration>,
        mode: TranscriptMode,
        test: &TranscriptTestOptions,
    ) -> (Self, [Option<Direction>; 2]) {
        #[cfg(debug_assertions)]
        let capacity = test.queue_records.unwrap_or(256).clamp(1, 8192);
        #[cfg(not(debug_assertions))]
        let capacity = 256;
        let (queue, receiver) = mpsc::sync_channel(capacity);
        let failure = Arc::new(OnceLock::new());
        let shared = Arc::new(Mutex::new(Sequencer {
            mode,
            queue: Some(queue),
            failure: failure.clone(),
            stats: std::array::from_fn(|_| TranscriptStatistics::default()),
            read: [0; 2],
            forwarded: [0; 2],
            closed: [false; 2],
            exited: [false; 2],
            raw_dropped: [false; 2],
            pending: Vec::new(),
            last_drop: None,
            sequence: 0,
            origin,
        }));
        let mut writer = Self {
            handle: None,
            shared: shared.clone(),
            final_record: Arc::new(OnceLock::new()),
            shutdown: Arc::new(Shutdown::default()),
            event_cursor: 0,
        };
        let credit = global_bounds().and_then(|b| b.thread_credits.try_reserve(1));
        if let Some(credit) = credit {
            let (done_send, done) = oneshot::channel();
            let worker = Worker {
                mode,
                #[cfg(all(
                    feature = "storage-test-hooks",
                    any(target_os = "linux", target_os = "macos")
                ))]
                _owned: crate::supervisor::test_hooks::OwnedResource::new(),
                files,
                receiver,
                final_record: writer.final_record.clone(),
                failure: failure.clone(),
                shutdown: writer.shutdown.clone(),
                test: test.clone(),
                idle,
                hashes: std::array::from_fn(|_| Sha256::new()),
                events: 0,
                read: [0; 2],
                forwarded: [0; 2],
            };
            match std::thread::Builder::new()
                .name("cpf-transcript".into())
                .spawn(move || {
                    worker.run();
                    let _ = done_send.send(());
                }) {
                Ok(thread) => {
                    writer.handle = Some(Handle {
                        done,
                        thread: Some(thread),
                        _credit: credit,
                    })
                }
                Err(error) => {
                    let _ = failure.set(Failure {
                        error: error.to_string(),
                        at_offset: 0,
                    });
                }
            }
        } else {
            let _ = failure.set(Failure {
                error: "transcript worker capacity exhausted".into(),
                at_offset: 0,
            });
        }
        let directions = std::array::from_fn(|index| {
            Some(Direction {
                shared: shared.clone(),
                index,
            })
        });
        (writer, directions)
    }
    pub fn root_exit(&self, role: Role, status: crate::supervisor::Termination) {
        let mut state = self.shared.lock().unwrap();
        if state.exited[role.index()] {
            return;
        }
        let fields = vec![
            (
                "side",
                s(if role == Role::S {
                    "solution"
                } else {
                    "interactor"
                }),
            ),
            (
                "termination",
                crate::report::wire::transcript_termination(status),
            ),
        ];
        state.event_for(role.index(), None, "root_exit", fields, &[]);
        state.exited[role.index()] = true;
    }
    pub fn boundary(&self, unconsumed: u64) {
        let mut state = self.shared.lock().unwrap();
        let fields = vec![
            ("offset", u(state.forwarded[0])),
            ("unconsumed", u(unconsumed)),
            ("s_observed", u(state.read[0])),
            ("s_delivered", u(state.forwarded[0])),
        ];
        state.closed[0] = true;
        state.event(Some(0), "boundary", fields, &[]);
    }
    pub fn record_events(&mut self, record: &SessionRecord) {
        for event in record.events().iter().skip(self.event_cursor) {
            if let Fact::RootExited {
                role: role @ (Role::S | Role::I),
                status,
                ..
            } = event.fact
            {
                self.root_exit(role, status);
            }
        }
        self.event_cursor = record.events().len();
    }
    pub async fn finish(mut self, deadline: Instant) -> TranscriptOutcome {
        {
            let mut state = self.shared.lock().unwrap();
            let _ = self.final_record.set(Final {
                gaps: state
                    .pending
                    .iter()
                    .map(|(d, gap, at)| gap_line(*d, gap, *at))
                    .chain(state.stats.iter().enumerate().filter_map(|(d, stats)| {
                        stats
                            .further_gaps
                            .as_ref()
                            .map(|gap| gap_line(d, gap, micros(state.origin)))
                    }))
                    .collect(),
                complete: state.complete(),
            });
            state.queue.take();
        }
        if let Some(handle) = &mut self.handle {
            if !matches!(
                tokio::time::timeout_at(deadline.into(), &mut handle.done).await,
                Ok(Ok(()))
            ) {
                self.shutdown.cancel();
                let state = self.shared.lock().unwrap();
                let _ = state.failure.set(Failure {
                    error: "transcript writer did not finish within its finalization deadline"
                        .into(),
                    at_offset: state.read.iter().sum(),
                });
            }
        }
        let state = self.shared.lock().unwrap();
        let mut outcome = TranscriptOutcome {
            dropped_bytes: state
                .stats
                .iter()
                .flat_map(|d| d.gaps.iter().chain(d.further_gaps.iter()))
                .map(|gap| gap.dropped_bytes)
                .sum(),
            status: TranscriptStatus::Complete,
            excerpt: false,
            directions: state.stats.clone(),
        };
        if let Some(failure) = state.failure.get() {
            outcome.excerpt = true;
            outcome.status = TranscriptStatus::Failed {
                error: BoundedText::new(&failure.error),
                at_offset: failure.at_offset,
            };
        } else if !state.complete() {
            outcome.excerpt = true;
            outcome.status = TranscriptStatus::Gapped;
        }
        outcome
    }
}

#[cfg(test)]
mod tests;
