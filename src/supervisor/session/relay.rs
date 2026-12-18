use super::{CancelToken, DeliveryIncomplete, RelayState, RelayStatistics};
use crate::supervisor::{ParentReader, ReadResult};
use std::collections::VecDeque;
use std::io;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Instant;
use tokio::net::unix::pipe::Sender;

/// Coalesced progress; byte accounting remains owned by the direction's driver.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Progress {
    pub exceeded: bool,
    pub done: bool,
    pub error: Option<String>,
    pub state: RelayState,
}

/// Each direction publishes independently, without waking the coordinator.
#[derive(Debug, Default)]
pub(super) struct Counters {
    version: AtomicU64,
    read: AtomicU64,
    forwarded: AtomicU64,
    queued: AtomicU64,
    pub last_forward_ns: AtomicU64,
}
impl Counters {
    fn publish(&self, stats: &RelayStatistics) {
        self.version.fetch_add(1, Ordering::AcqRel);
        self.read.store(stats.bytes_read, Ordering::Relaxed);
        self.forwarded
            .store(stats.bytes_forwarded, Ordering::Relaxed);
        self.queued
            .store(stats.bytes_queued_at_end, Ordering::Relaxed);
        self.version.fetch_add(1, Ordering::Release);
    }
    pub fn snapshot(&self) -> super::DialogueSnapshot {
        loop {
            let version = self.version.load(Ordering::Acquire);
            if !version.is_multiple_of(2) {
                continue;
            }
            let snapshot = super::DialogueSnapshot {
                bytes_read: self.read.load(Ordering::Acquire),
                bytes_forwarded: self.forwarded.load(Ordering::Acquire),
                bytes_queued: self.queued.load(Ordering::Acquire),
            };
            if self.version.load(Ordering::Acquire) == version {
                return snapshot;
            }
        }
    }
}

/// Each direction owns its endpoints; only nonblocking observations are sequenced.
pub(super) struct Relay {
    #[cfg(all(
        feature = "storage-test-hooks",
        any(target_os = "linux", target_os = "macos")
    ))]
    _owned: crate::supervisor::test_hooks::OwnedResource,
    pub counters: Arc<Counters>,
    pub transcript: Option<super::transcript::Direction>,
    pub origin: Instant,
    #[cfg(debug_assertions)]
    pub pause_after: Option<(u64, CancelToken)>,
    source: Option<ParentReader>,
    destination: Option<Sender>,
    queue: VecDeque<Box<[u8]>>,
    prefix: usize,
    buffer: Box<[u8]>,
    cap: u64,
    bytes: usize,
    records: usize,
    keep_destination_at_eof: bool,
    discard: bool,
    pub stats: RelayStatistics,
    pub exceeded: bool,
    pub error: Option<String>,
}
impl Relay {
    pub fn new(
        source: ParentReader,
        destination: Sender,
        cap: u64,
        bytes: usize,
        records: usize,
    ) -> Self {
        Self::with_source(Some(source), destination, cap, bytes, records)
    }
    /// A shared S may already have exited zero. Later interactors still see
    /// its EOF, without recreating a solution or inventing output bytes.
    pub fn at_eof(destination: Sender, cap: u64, bytes: usize, records: usize) -> Self {
        let mut relay = Self::with_source(None, destination, cap, bytes, records);
        relay.stats.source_eof = true;
        relay
    }
    fn with_source(
        source: Option<ParentReader>,
        destination: Sender,
        cap: u64,
        bytes: usize,
        records: usize,
    ) -> Self {
        Self {
            #[cfg(all(
                feature = "storage-test-hooks",
                any(target_os = "linux", target_os = "macos")
            ))]
            _owned: crate::supervisor::test_hooks::OwnedResource::new(),
            counters: Arc::new(Counters::default()),
            transcript: None,
            origin: Instant::now(),
            #[cfg(debug_assertions)]
            pause_after: None,
            source,
            destination: Some(destination),
            queue: VecDeque::new(),
            prefix: 0,
            buffer: vec![0; 64 * 1024].into_boxed_slice(),
            cap,
            bytes,
            records,
            keep_destination_at_eof: false,
            discard: false,
            stats: RelayStatistics {
                transitions: vec![RelayState::Open],
                ..RelayStatistics::default()
            },
            exceeded: false,
            error: None,
        }
    }
    /// Persistent I→S EOF ends a case, but must not end S's input stream.
    pub fn keep_destination_at_eof(&mut self) {
        self.keep_destination_at_eof = true;
    }

    /// Stop delivery immediately at I's root exit. Keep reading S throughout
    /// containment cleanup and the boundary window, counting every read byte.
    /// The caller retains the writer until the unread input pipe can be drained.
    pub fn begin_boundary(&mut self) -> Option<Sender> {
        self.discard = true;
        self.queue.clear();
        self.prefix = 0;
        self.stats.bytes_queued_at_end = 0;
        self.destination.take()
    }

    /// Move persistent endpoints into the next case without closing them or
    /// carrying offsets, queues, counters or timestamps across the boundary.
    pub fn into_parts(mut self) -> (Option<ParentReader>, Option<Sender>, RelayStatistics) {
        let source = self.source.take();
        let destination = self.destination.take();
        (source, destination, self.finish())
    }
    /// This future stays alive while the coordinator waits on unrelated events.
    /// The session owns an abort-on-drop task guard for these endpoints.
    pub async fn run(
        mut self,
        progress: tokio::sync::watch::Sender<Progress>,
        stop: &CancelToken,
        #[cfg(debug_assertions)] start_gate: Option<&CancelToken>,
    ) -> RelayStatistics {
        #[cfg(debug_assertions)]
        if let Some(gate) = start_gate {
            tokio::select! {
                _ = gate.cancelled() => {},
                _ = stop.cancelled() => return self.finish(),
            }
        }
        let mut last_progress = Progress::default();
        let mut operations = 0;
        loop {
            tokio::select! {
                biased;
                _ = stop.cancelled() => break,
                _ = self.step() => {},
            }
            let update = Progress {
                exceeded: self.exceeded,
                done: self.done(),
                error: self.error.clone(),
                state: self.stats.final_state,
            };
            self.counters.publish(&self.stats);
            if update != last_progress {
                last_progress = update.clone();
                progress.send_replace(update);
            }
            // A continuously ready pipe must let the coordinator observe caps
            // within one bounded batch, without a reschedule for every chunk.
            operations += 1;
            if operations == 64 {
                operations = 0;
                tokio::task::yield_now().await;
            }
        }
        self.finish()
    }
    pub fn done(&self) -> bool {
        self.stats.final_state != RelayState::Open
    }
    pub fn finish(mut self) -> RelayStatistics {
        self.close_destination("teardown");
        self.transition(RelayState::Closed);
        self.stats.delivery_incomplete = DeliveryIncomplete {
            bytes: self.stats.bytes_read
                - self.stats.bytes_forwarded
                - self.stats.discarded_over_cap,
            unread_pipe_contents: if self.stats.source_eof {
                super::UnreadPipeContents::KnownZero
            } else {
                super::UnreadPipeContents::Unknown
            },
        };
        self.counters.publish(&self.stats);
        self.stats
    }
    pub async fn step(&mut self) {
        self.step_inner(None).await;
    }
    /// Persistent boundary reads stop at the cutoff even if readiness and the
    /// timer become observable together, or a coarse timer tick arrives late.
    pub async fn step_before(&mut self, deadline: Instant) {
        self.step_inner(Some(deadline)).await;
    }
    async fn step_inner(&mut self, deadline: Option<Instant>) {
        if self.done() {
            std::future::pending::<()>().await;
        }
        if self.source.is_none() && self.queue.is_empty() {
            if !self.keep_destination_at_eof || !self.stats.source_eof {
                self.close_destination(if self.stats.source_eof {
                    "eof"
                } else {
                    "teardown"
                });
            }
            if self.keep_destination_at_eof && self.stats.source_eof {
                if let Some(transcript) = &self.transcript {
                    transcript.close("eof", || {});
                }
            }
            self.transition(if self.stats.source_eof {
                RelayState::HalfClosed
            } else {
                RelayState::Closed
            });
            return;
        }
        let available = self.bytes - self.stats.bytes_queued_at_end as usize;
        // Beyond the cap no queue space is needed: keep consuming through EOF.
        let remaining = self.cap.saturating_sub(self.stats.bytes_read);
        let can_read = self.source.is_some()
            && (self.discard
                || remaining == 0
                || (available > 0 && self.queue.len() < self.records));
        let length = if remaining == 0 && !self.exceeded {
            1
        } else if remaining == 0 {
            self.buffer.len()
        } else {
            available
                .min(self.buffer.len())
                .min(remaining.min(self.buffer.len() as u64) as usize)
        };
        enum Progress {
            Readable(io::Result<()>),
            Writable(io::Result<()>),
        }
        let write_length = self.write_length();
        let progress = tokio::select! { biased;
            result = async {
                self.destination.as_ref().expect("live destination").writable().await
            }, if write_length > 0 => Progress::Writable(result),
            result = async { self.source.as_ref().expect("read enabled").readable().await }, if can_read => Progress::Readable(result),
            else => { std::future::pending::<()>().await; unreachable!() }
        };
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return;
        }
        let result = match progress {
            Progress::Writable(Ok(())) => {
                self.try_forward();
                return;
            }
            Progress::Writable(Err(error)) => {
                if let Some(transcript) = &self.transcript {
                    transcript.write_failed(&error);
                }
                self.failed(error);
                return;
            }
            Progress::Readable(Err(error)) => Err(error),
            Progress::Readable(Ok(())) => {
                let source = self.source.as_ref().expect("read enabled");
                match &self.transcript {
                    Some(transcript) => transcript
                        .read_with(&mut self.buffer[..length], |buffer| source.try_read(buffer)),
                    None => source.try_read(&mut self.buffer[..length]),
                }
            }
        };
        let result = match result {
            Ok(0) => ReadResult::Eof,
            Ok(bytes) => ReadResult::Data(bytes),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) =>
            {
                return;
            }
            Err(error) => ReadResult::Failed(error),
        };
        match result {
            ReadResult::Data(n) => {
                let forwarded = n.min(remaining.min(n as u64) as usize);
                self.stats.bytes_read += n as u64;
                self.stats.discarded_over_cap += (n - forwarded) as u64;
                if forwarded > 0 && !self.discard {
                    self.stats.bytes_queued_at_end += forwarded as u64;
                    self.queue.push_back(self.buffer[..forwarded].into());
                }
                self.stats.peak_queued_bytes = self
                    .stats
                    .peak_queued_bytes
                    .max(self.stats.bytes_queued_at_end);
                self.stats.peak_queued_records =
                    self.stats.peak_queued_records.max(self.queue.len());
                if self.stats.bytes_read > self.cap {
                    self.exceeded = true;
                }
                // Do not spend a reactor round trip discovering that a pipe
                // we just read into has a writable destination.
                self.try_forward();
            }
            ReadResult::Eof => {
                self.stats.source_eof = true;
                self.source.take();
            }
            ReadResult::Failed(error) => {
                self.error = Some(error.to_string());
                self.source.take();
            }
        }
    }
    fn write_length(&self) -> usize {
        let Some(front) = self.queue.front() else {
            return 0;
        };
        #[cfg(debug_assertions)]
        if let Some((limit, _)) = &self.pause_after {
            let allowed = limit.saturating_sub(self.stats.bytes_forwarded);
            return ((front.len() - self.prefix) as u64).min(allowed) as usize;
        }
        front.len() - self.prefix
    }
    fn try_forward(&mut self) {
        let length = self.write_length();
        if length == 0 {
            return;
        }
        let Some(front) = self.queue.front() else {
            return;
        };
        let write = || {
            self.destination
                .as_ref()
                .expect("live destination")
                .try_write(&front[self.prefix..self.prefix + length])
        };
        let result = match &self.transcript {
            Some(transcript) => transcript.write(write),
            None => write(),
        };
        self.wrote(result);
    }
    fn wrote(&mut self, result: io::Result<usize>) {
        match result {
            Ok(0) => self.failed(io::Error::new(
                io::ErrorKind::WriteZero,
                "relay write returned zero",
            )),
            Ok(n) => {
                self.counters.last_forward_ns.store(
                    self.origin.elapsed().as_nanos().min(u64::MAX as u128) as u64,
                    Ordering::Release,
                );
                self.stats.bytes_forwarded += n as u64;
                #[cfg(debug_assertions)]
                if let Some((limit, entered)) = &self.pause_after {
                    if self.stats.bytes_forwarded == *limit {
                        entered.cancel();
                    }
                }
                self.stats.bytes_queued_at_end -= n as u64;
                self.prefix += n;
                if self.prefix == self.queue.front().unwrap().len() {
                    self.queue.pop_front();
                    self.prefix = 0;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) => {}
            Err(error) => self.failed(error),
        }
    }
    fn close_destination(&mut self, reason: &str) {
        if self.destination.is_some() {
            if let Some(transcript) = &self.transcript {
                transcript.close(reason, || {
                    self.destination.take();
                });
            } else {
                self.destination.take();
            }
        }
    }
    fn transition(&mut self, state: RelayState) {
        if self.stats.final_state != state {
            self.stats.final_state = state;
            self.stats.transitions.push(state);
            debug_assert!(self.stats.transitions.len() <= 3);
        }
    }
    fn failed(&mut self, error: io::Error) {
        if error.kind() != io::ErrorKind::BrokenPipe {
            self.error = Some(error.to_string());
        }
        self.transition(RelayState::SinkGone);
        // Never drain-and-discard: closing this read end delivers EPIPE upstream.
        self.source.take();
        self.close_destination(if error.kind() == io::ErrorKind::BrokenPipe {
            "broken_pipe"
        } else {
            "teardown"
        });
    }
}
