//! Interactive report data and the §2.12 mapping, including I4 reduction.
use super::{
    CheckOutcome, Coverage, ExecutionResult, InteractiveChecking, InteractiveMode, InternalFailure,
    InternalLocus, Invariant, JudgeFail, JudgeFailClass, JudgeReason, JudgeRole, NotStartedReason,
    RunClass, Score, Scoring, SkipReason, TestVerdict, test_score,
};
use crate::supervisor::session::{CheckerSkipReason, Event, Fact, Role};
use serde::{Deserialize, Serialize};

macro_rules! tokens {
    ($name:ident { $($variant:ident),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($variant),+ }
    };
}
tokens!(SessionRole {
    Solution,
    Interactor,
    Checker
});
impl From<Role> for SessionRole {
    fn from(role: Role) -> Self {
        match role {
            Role::S => Self::Solution,
            Role::I => Self::Interactor,
            Role::Checker => Self::Checker,
        }
    }
}
tokens!(SessionPolicy { InteractiveV7 });
tokens!(SessionUnchecked { CheckingUnverified });
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionVerdict {
    Passed,
    Rejected {
        fail: JudgeFail,
        role: JudgeRole,
    },
    Scored {
        raw: Score,
        scale: Score,
        role: JudgeRole,
    },
    WallDeadline,
    OutputBudget,
    MemoryLimit,
    CpuTimeLimit,
    RuntimeError,
    SessionLimit,
    Idle,
    CheckerFailed {
        class: JudgeFailClass,
        role: JudgeRole,
        reason: JudgeReason,
    },
    Unchecked {
        reason: SessionUnchecked,
    },
    Cancelled,
    Infrastructure,
    InternalPolicyError,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionDecision {
    Infrastructure { fact: u32 },
    Decisive { fact: u32 },
    Cancelled { fact: u32 },
    Authority { fact: u32 },
    Invariant { rule: String },
    Transferred { role: SessionRole },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDeadlines {
    #[serde(with = "super::judging::duration")]
    pub solution_us: u64,
    #[serde(with = "super::judging::duration")]
    pub interactor_us: u64,
    #[serde(with = "super::judging::duration")]
    pub session_us: u64,
    #[serde(with = "super::judging::duration")]
    pub peer_allowance_us: u64,
    #[serde(with = "super::judging::optional_duration")]
    pub idle_us: Option<u64>,
}
tokens!(SessionDirectionName { SToI, IToS });
tokens!(SessionUnread { None, Unknown });
tokens!(SessionDirectionEnd {
    Eof,
    SinkGone,
    Teardown
});
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDirection {
    pub direction: SessionDirectionName,
    #[serde(with = "super::judging::optional_duration")]
    pub read: Option<u64>,
    #[serde(with = "super::judging::optional_duration")]
    pub forwarded: Option<u64>,
    #[serde(with = "super::judging::optional_duration")]
    pub discarded_over_cap: Option<u64>,
    #[serde(with = "super::judging::optional_duration")]
    pub delivery_incomplete: Option<u64>,
    pub unread: SessionUnread,
    #[serde(with = "super::judging::duration")]
    pub queue_bytes: u64,
    pub queue_records: u32,
    pub end: SessionDirectionEnd,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionTranscript {
    Complete {
        format: Option<u32>,
        dir: String,
    },
    Gapped {
        format: Option<u32>,
        dir: String,
        gaps: u32,
        #[serde(with = "super::judging::duration")]
        dropped_records: u64,
        #[serde(with = "super::judging::duration")]
        dropped_bytes: u64,
    },
    Failed {
        format: Option<u32>,
        error: String,
        #[serde(with = "super::judging::duration")]
        at_offset: u64,
    },
    Unavailable {
        format: Option<u32>,
    },
    Removed {
        format: Option<u32>,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionSeed {
    None,
    Env {
        #[serde(with = "super::judging::duration")]
        value: u64,
    },
    Argv {
        #[serde(with = "super::judging::duration")]
        value: u64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSeeds {
    pub solution: SessionSeed,
    pub interactor: SessionSeed,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTiming {
    #[serde(with = "super::judging::duration")]
    pub elapsed_us: u64,
    #[serde(with = "super::judging::optional_duration")]
    pub solution_cpu_us: Option<u64>,
    #[serde(with = "super::judging::optional_duration")]
    pub interactor_cpu_us: Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionIdle {
    #[serde(with = "super::judging::duration")]
    pub limit_us: u64,
    #[serde(with = "super::judging::duration")]
    pub elapsed_us: u64,
    #[serde(with = "counters")]
    pub read: Vec<u64>,
    #[serde(with = "counters")]
    pub forwarded: Vec<u64>,
    #[serde(with = "counters")]
    pub queued: Vec<u64>,
}
mod counters {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    pub fn serialize<S: Serializer>(v: &[u64], s: S) -> Result<S::Ok, S::Error> {
        v.iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u64>, D::Error> {
        Vec::<String>::deserialize(d)?
            .into_iter()
            .map(|v| {
                super::super::wire::read::read_u64(&serde_json::Value::String(v))
                    .map_err(serde::de::Error::custom)
            })
            .collect()
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestRerun {
    pub of_job: String,
    pub of_index: u32,
    pub of_test: String,
    pub reproduced: Option<bool>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub persistent: Option<PersistentParticipation>,
    pub policy: SessionPolicy,
    pub checking: InteractiveChecking,
    pub mode: InteractiveMode,
    pub verdict: SessionVerdict,
    pub decided_by: SessionDecision,
    pub facts: Vec<Event>,
    pub deadlines: SessionDeadlines,
    pub directions: Vec<SessionDirection>,
    pub transcript: SessionTranscript,
    pub seeds: SessionSeeds,
    pub early_reader_close: bool,
    pub sigpipe_normalised: bool,
    pub timing: SessionTiming,
    pub idle: Option<SessionIdle>,
}

/// Shared S identity and ordered membership, outside all per-test ranges.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistentSession {
    pub index: u32,
    pub solution: u32,
    pub tests: Vec<String>,
    pub ended_by: Option<String>,
    #[serde(with = "super::judging::duration")]
    pub unconsumed: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistentParticipation {
    pub session: u32,
    /// Zero based, matching the ordered sessions[].tests membership.
    pub position: u32,
    #[serde(with = "super::judging::duration")]
    pub unconsumed: u64,
    #[serde(with = "super::judging::optional_duration")]
    pub s_cpu_us: Option<u64>,
    #[serde(with = "super::judging::optional_duration")]
    pub s_wall_us: Option<u64>,
}

/// I1–I4 apply after B1–B7 have settled validation. I1–I3 bypass reduction;
/// I4 requires a closed session record.
#[derive(Debug)]
pub struct InteractiveInput<'a> {
    pub test: &'a str,
    pub solution: &'a ExecutionResult,
    pub interactor: &'a ExecutionResult,
    pub checker: Option<&'a ExecutionResult>,
    pub record: &'a [Event],
    pub authority: super::interactive::InteractiveAuthority,
    pub scoring: Scoring,
}

/// Separate projection input keeps the §2.12 mapping independently testable.
#[derive(Debug)]
pub(crate) struct InteractiveProjectionInput<'a> {
    pub test: &'a str,
    pub solution: &'a ExecutionResult,
    pub interactor: &'a ExecutionResult,
    /// S's root status decides RE's spelling; its run class remains evidence.
    pub solution_status: Option<crate::supervisor::Termination>,
    pub checker: Option<&'a ExecutionResult>,
    pub reduced: &'a SessionVerdict,
    pub scoring: Scoring,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InteractiveOutcome {
    pub verdict: TestVerdict,
    pub score: Option<Score>,
    pub class: Option<RunClass>,
    pub check: Option<CheckOutcome>,
    pub diagnostic: bool,
    /// Supplied for I3; otherwise the reduced session retains its decision.
    pub transferred: Option<SessionDecision>,
    /// Feed this into the existing job-result derivation before V.
    pub internal: Option<InternalFailure>,
    pub reduction: Option<super::interactive::SessionReduction>,
}
pub fn interactive_outcome(input: &InteractiveInput<'_>) -> InteractiveOutcome {
    let admitted = |coverage| matches!(coverage, Coverage::Started | Coverage::NotStarted { .. });
    let reduction = (admitted(input.solution.coverage)
        && admitted(input.interactor.coverage)
        && !input
            .checker
            .is_some_and(|c| c.coverage == Coverage::Transferred))
    .then(|| super::interactive::reduce(input.record, input.authority, input.scoring));
    let mut outcome = project_interactive_outcome(&InteractiveProjectionInput {
        test: input.test,
        solution: input.solution,
        interactor: input.interactor,
        solution_status: input.record.iter().find_map(|e| match e.fact {
            Fact::RootExited {
                role: Role::S,
                status,
                ..
            } => Some(status),
            _ => None,
        }),
        checker: input.checker,
        reduced: reduction
            .as_ref()
            .map_or(&SessionVerdict::InternalPolicyError, |v| &v.verdict),
        scoring: input.scoring,
    });
    outcome.reduction = reduction;
    outcome
}

pub(crate) fn project_interactive_outcome(
    input: &InteractiveProjectionInput<'_>,
) -> InteractiveOutcome {
    let pair = (input.solution.coverage, input.interactor.coverage);
    let mut transferred = None;
    let verdict = match pair {
        (
            Coverage::Skipped {
                reason: SkipReason::Cancelled,
            },
            Coverage::Skipped {
                reason: SkipReason::Cancelled,
            },
        ) => TestVerdict::Cancelled,
        (Coverage::Skipped { reason: a }, Coverage::Skipped { reason: b })
            if a == b
                && matches!(
                    a,
                    SkipReason::BuildNotSucceeded
                        | SkipReason::AdmissionClosed
                        | SkipReason::SubmitNotSucceeded
                ) =>
        {
            TestVerdict::NotRun { reason: a }
        }
        (Coverage::Transferred, Coverage::Transferred) => {
            transferred = Some(SessionDecision::Transferred {
                role: SessionRole::Solution,
            });
            TestVerdict::Cancelled
        }
        _ if input
            .checker
            .is_some_and(|v| v.coverage == Coverage::Transferred) =>
        {
            transferred = Some(SessionDecision::Transferred {
                role: SessionRole::Checker,
            });
            TestVerdict::Cancelled
        }
        _ if matches!(
            input.solution.coverage,
            Coverage::Skipped { .. } | Coverage::Transferred
        ) || matches!(
            input.interactor.coverage,
            Coverage::Skipped { .. } | Coverage::Transferred
        ) =>
        {
            TestVerdict::InternalError {
                invariant: Invariant::InternalPolicyError,
            }
        }
        _ => match input.reduced {
            SessionVerdict::Passed => TestVerdict::Passed,
            SessionVerdict::Rejected {
                fail: JudgeFail::WrongAnswer,
                ..
            } => TestVerdict::WrongAnswer,
            SessionVerdict::Rejected {
                fail: JudgeFail::PresentationError,
                ..
            } => TestVerdict::PresentationError,
            SessionVerdict::Scored { .. } => TestVerdict::Scored,
            SessionVerdict::WallDeadline => TestVerdict::WallDeadline,
            SessionVerdict::OutputBudget => TestVerdict::OutputBudget,
            SessionVerdict::MemoryLimit => TestVerdict::MemoryLimit,
            SessionVerdict::CpuTimeLimit => TestVerdict::CpuTimeLimit,
            SessionVerdict::RuntimeError => match input.solution_status {
                Some(crate::supervisor::Termination::Signalled { .. }) => TestVerdict::Signal,
                Some(crate::supervisor::Termination::Exited { code }) if code != 0 => {
                    TestVerdict::NonzeroExit
                }
                _ => TestVerdict::InternalError {
                    invariant: Invariant::InternalPolicyError,
                },
            },
            SessionVerdict::SessionLimit => TestVerdict::SessionLimit,
            SessionVerdict::Idle => TestVerdict::Idle,
            SessionVerdict::CheckerFailed { .. } => TestVerdict::CheckerFailed,
            SessionVerdict::Unchecked { .. } => TestVerdict::Unchecked,
            SessionVerdict::Cancelled => TestVerdict::Cancelled,
            SessionVerdict::Infrastructure => TestVerdict::Infrastructure,
            SessionVerdict::InternalPolicyError => TestVerdict::InternalError {
                invariant: Invariant::InternalPolicyError,
            },
        },
    };
    let raw = match input.reduced {
        SessionVerdict::Scored { raw, .. } => Some(*raw),
        _ => None,
    };
    let (verdict, score) = match test_score(input.scoring, &verdict, raw) {
        Ok(score) => (verdict, score),
        Err(_) => (
            TestVerdict::InternalError {
                invariant: Invariant::InternalPolicyError,
            },
            None,
        ),
    };
    let internal = matches!(verdict, TestVerdict::InternalError { .. }).then(|| InternalFailure {
        invariant: Invariant::InternalPolicyError,
        locus: InternalLocus::Test {
            test: input.test.into(),
        },
    });
    InteractiveOutcome {
        verdict,
        score,
        class: input.solution.class.clone(),
        check: None,
        diagnostic: false,
        transferred,
        internal,
        reduction: None,
    }
}
/// Only coverage projection: checker eligibility is a coordinator decision.
pub fn session_checker_coverage(fact: &Fact) -> Option<Coverage> {
    match fact {
        Fact::Started {
            role: Role::Checker,
        } => Some(Coverage::Started),
        Fact::NotStarted {
            role: Role::Checker,
            reason,
        } => NotStartedReason::try_from(reason.kind)
            .ok()
            .map(|reason| Coverage::NotStarted { reason }),
        Fact::CheckerSkipped { reason } => Some(Coverage::Skipped {
            reason: match reason {
                CheckerSkipReason::NotEligible => SkipReason::NotEligible,
                CheckerSkipReason::Cancelled => SkipReason::Cancelled,
            },
        }),
        _ => None,
    }
}
