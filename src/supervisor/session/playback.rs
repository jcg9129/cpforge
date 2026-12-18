//! Verified transport playback for either side. Only successful recorded prefixes
//! become input; observations, delivery and process termination remain separate.
mod source;
pub use source::{Evidence, SourceError, VerifiedTranscript};
mod selection;
pub use selection::{CandidateSession, SelectionError, select_occurrence};
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod runner;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use runner::{PlaybackOutcome, PlaybackSpec, run_playback};

use crate::supervisor::Termination;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Solution,
    Interactor,
}
impl Side {
    pub fn token(self) -> &'static str {
        match self {
            Self::Solution => "solution",
            Self::Interactor => "interactor",
        }
    }
    pub fn output(self) -> usize {
        if self == Self::Solution { 0 } else { 1 }
    }
}

/// E §5.4, including the separately reserved meta file.
pub const TRANSCRIPT_RESERVATION: u64 = 69_273_600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Prefix {
    offset: usize,
    bytes: usize,
    observed: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Diverged,
    ExtraOutput,
    Stalled,
    PrematureEof,
    Matched,
}
impl Outcome {
    pub fn token(self) -> &'static str {
        match self {
            Self::Diverged => "diverged",
            Self::ExtraOutput => "extra_output",
            Self::Stalled => "stalled",
            Self::PrematureEof => "premature_eof",
            Self::Matched => "matched",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub outcome: Outcome,
    pub offset: Option<u64>,
    pub expected_byte: Option<u8>,
    pub actual_byte: Option<u8>,
    pub s_bytes: u64,
    pub i_bytes: u64,
    pub termination_matches: Option<bool>,
}
impl Diagnostic {
    pub fn successful(self) -> bool {
        self.outcome == Outcome::Matched && self.termination_matches == Some(true)
    }
}

/// The next operation, after applying the observed-byte gate. A pending gate
/// must still be bounded by the caller's ordinary deadline and idle watchdog.
#[derive(Debug, PartialEq, Eq)]
pub enum Feed<'a> {
    Bytes(&'a [u8]),
    Wait,
    Close,
    Closed,
}

/// No I/O or clocks: the supervisor owns nonblocking writes, capture and stops.
/// Call `advance` only for a successful write, `observe` for every newly read
/// output byte, and `close` after actually closing the input endpoint.
#[derive(Debug)]
pub struct Playback {
    source: Arc<VerifiedTranscript>,
    eager: bool,
    prefix: usize,
    within: usize,
    observed: u64,
    delivered: u64,
    mismatch: Option<(Outcome, u64, Option<u8>, u8)>,
    closed: bool,
    stalled: bool,
}
impl Playback {
    pub fn new(source: Arc<VerifiedTranscript>, eager: bool) -> Self {
        Self {
            source,
            eager,
            prefix: 0,
            within: 0,
            observed: 0,
            delivered: 0,
            mismatch: None,
            closed: false,
            stalled: false,
        }
    }
    pub fn idle(&self) -> Duration {
        self.source.idle()
    }
    /// Physical observations remain useful when infrastructure or cancellation
    /// prevents a reliable diagnostic outcome.
    pub fn counts(&self) -> [u64; 2] {
        if self.source.side() == Side::Solution {
            [self.observed, self.delivered]
        } else {
            [self.delivered, self.observed]
        }
    }
    pub fn feed(&self) -> Feed<'_> {
        if self.closed {
            return Feed::Closed;
        }
        if self.mismatch.is_some() || self.stalled {
            return Feed::Close;
        }
        if let Some(prefix) = self.source.prefixes.get(self.prefix) {
            if !self.eager && self.observed < prefix.observed {
                return Feed::Wait;
            }
            return Feed::Bytes(
                &self.source.input[prefix.offset + self.within..prefix.offset + prefix.bytes],
            );
        }
        if self.eager || self.observed >= self.source.close_observed {
            Feed::Close
        } else {
            Feed::Wait
        }
    }
    /// Reject impossible acknowledgements rather than skipping a pending suffix.
    pub fn advance(&mut self, bytes: usize) -> Result<(), &'static str> {
        let available = match self.feed() {
            Feed::Bytes(bytes) => bytes.len(),
            _ => return Err("no eligible playback prefix"),
        };
        if bytes == 0 || bytes > available {
            return Err("write does not fit the pending playback prefix");
        }
        self.within += bytes;
        self.delivered += bytes as u64;
        if self.within == self.source.prefixes[self.prefix].bytes {
            self.prefix += 1;
            self.within = 0;
        }
        Ok(())
    }
    pub fn close(&mut self) {
        self.closed = true;
    }
    /// Returns true only for the first mismatch, so the caller can close stdin
    /// immediately, while continuing bounded supervision and final output drain.
    pub fn observe(&mut self, bytes: &[u8]) -> bool {
        let had_mismatch = self.mismatch.is_some();
        for &actual in bytes {
            if self.mismatch.is_none() {
                let expected = usize::try_from(self.observed)
                    .ok()
                    .and_then(|offset| self.source.expected.get(offset))
                    .copied();
                match expected {
                    Some(expected) if expected != actual => {
                        self.mismatch =
                            Some((Outcome::Diverged, self.observed, Some(expected), actual));
                    }
                    None => {
                        self.mismatch = Some((Outcome::ExtraOutput, self.observed, None, actual));
                    }
                    _ => {}
                }
            }
            // A physical output stream cannot exceed u64::MAX on supported
            // platforms. Saturation also keeps subsequent diagnostic accounting
            // total if a synthetic observer repeatedly supplies the same data.
            self.observed = self.observed.saturating_add(1);
        }
        !had_mismatch && self.mismatch.is_some()
    }
    pub fn idle_stop(&mut self) {
        self.stalled = true;
    }
    /// Call only after reliable final drain. Infrastructure and cancellation
    /// must leave the diagnostic absent instead of calling this method.
    pub fn finish(&self, termination: Termination) -> Diagnostic {
        let (outcome, offset, expected_byte, actual_byte) =
            if let Some((kind, at, expected, actual)) = self.mismatch {
                (kind, Some(at), expected, Some(actual))
            } else if self.stalled {
                (Outcome::Stalled, None, None, None)
            } else if self.observed < self.source.expected.len() as u64 {
                (
                    Outcome::PrematureEof,
                    Some(self.observed),
                    Some(self.source.expected[self.observed as usize]),
                    None,
                )
            } else {
                (Outcome::Matched, None, None, None)
            };
        Diagnostic {
            outcome,
            offset,
            expected_byte,
            actual_byte,
            s_bytes: self.counts()[0],
            i_bytes: self.counts()[1],
            termination_matches: if matches!(termination, Termination::Unknown)
                || matches!(self.source.termination, Termination::Unknown)
            {
                None
            } else {
                Some(termination == self.source.termination)
            },
        }
    }
}

#[cfg(test)]
mod tests;
