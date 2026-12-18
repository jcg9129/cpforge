//! Diagnostic playback evidence; judge comparisons do not grant acceptance.
use super::{JudgeResult, SessionTranscript};
pub use crate::supervisor::session::playback::Side as ReplaySide;

#[derive(Clone, Debug)]
pub struct ReplayJudge {
    pub recorded: JudgeResult,
    pub actual: Option<JudgeResult>,
    pub matches: bool,
}

use crate::storage::transcripts::{Origin, Source};
use crate::supervisor::{Termination, session::playback::Diagnostic};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranscriptReplaySource {
    Job {
        job: String,
        test: String,
        run: String,
    },
    Failure {
        failure: String,
        run: String,
    },
}
impl From<&Origin> for TranscriptReplaySource {
    fn from(origin: &Origin) -> Self {
        match origin {
            Origin::Job { job, test, run } => Self::Job {
                job: job.clone(),
                test: test.clone(),
                run: run.clone(),
            },
            Origin::Failure { failure, run, .. } => Self::Failure {
                failure: failure.clone(),
                run: run.clone(),
            },
        }
    }
}

#[derive(Clone, Debug)]
pub struct TranscriptReplay {
    pub side: ReplaySide,
    pub judge: Option<ReplayJudge>,
    pub source: TranscriptReplaySource,
    pub transcript_sha256: [u8; 32],
    pub eager: bool,
    pub idle_us: u64,
    pub diagnostic: Option<Diagnostic>,
    pub s_bytes: u64,
    pub i_bytes: u64,
    pub recorded_termination: Termination,
    pub execution: u32,
    pub transcript: SessionTranscript,
}
impl TranscriptReplay {
    /// Construct before building the replayed role, retaining source identity even if that
    /// build fails or the planned diagnostic execution is skipped.
    pub fn pending(source: &Source, eager: bool, execution: u32) -> Self {
        Self {
            side: source.transcript.side(),
            judge: source.interactor.as_ref().map(|i| ReplayJudge {
                recorded: i.judge.clone(),
                actual: None,
                matches: false,
            }),
            source: (&source.origin).into(),
            transcript_sha256: source.transcript.digest(),
            eager,
            idle_us: source.transcript.idle().as_micros() as u64,
            diagnostic: None,
            s_bytes: 0,
            i_bytes: 0,
            recorded_termination: source.transcript.recorded_termination(),
            execution,
            transcript: SessionTranscript::Unavailable { format: None },
        }
    }
    pub fn successful(&self) -> bool {
        self.diagnostic.is_some_and(Diagnostic::successful)
            && self.judge.as_ref().is_none_or(|j| j.matches)
    }
    pub fn human_lines(&self) -> Vec<String> {
        let pacing = if self.eager { "eager" } else { "paced" };
        let outcome = self.diagnostic.map_or("unavailable", |d| d.outcome.token());
        let offset = self
            .diagnostic
            .and_then(|d| d.offset)
            .map_or_else(String::new, |offset| format!(" at offset {offset}"));
        let termination = match self.diagnostic.and_then(|d| d.termination_matches) {
            Some(true) => "termination matched",
            Some(false) => "termination differed",
            None => "termination unknown",
        };
        let side = if self.side == ReplaySide::Interactor {
            "interactor, "
        } else {
            ""
        };
        let mut lines = vec![
            format!(
                "transcript playback ({side}diagnostic heuristic): {pacing}; {outcome}{offset}"
            ),
            termination.into(),
        ];
        if let Some(judge) = &self.judge {
            lines.push(
                if judge.actual.is_none() {
                    "judge unknown"
                } else if judge.matches {
                    "judge matched"
                } else {
                    "judge differed"
                }
                .into(),
            );
        }
        lines
    }
}
