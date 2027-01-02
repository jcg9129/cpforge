//! Finalized schema evidence owned by the engine, independent of delivery.
use super::CancelPhase;
use crate::config::Comparator;
use crate::jobs::engine as e;
use crate::report::HookOutcome;
use std::path::PathBuf;

/// Display facts supplied with ready-job preparation, where problem metadata
/// and the selection are available. They are frozen before execution.
#[derive(Clone, Debug)]
pub struct ReportPresentation {
    pub problem_name: String,
    pub problem_kind: String,
    pub target_name: Option<String>,
    pub published_limits: Option<(Option<u32>, Option<u64>)>,
}

#[derive(Clone, Debug)]
pub struct Problem {
    pub identity: String,
    pub name: String,
    pub kind: String,
    pub dir: PathBuf,
}
#[derive(Clone, Debug)]
pub struct Target {
    pub judge_limits: Option<crate::config::judge_limits::Policy>,
    pub debug: Option<crate::report::debug::DebugReport>,
    pub pattern: Option<String>,
    pub name: Option<String>,
    pub language: Option<String>,
    pub profile: Option<String>,
    pub build_free: bool,
    pub compare: Option<Comparator>,
    pub check: Option<crate::report::CheckConfig>,
    pub io: Option<crate::report::FileIo>,
    pub run_deadline: Option<(u64, &'static str)>,
    pub published_limits: Option<(Option<u32>, Option<u64>)>,
    pub local_limits: Vec<crate::supervisor::InstalledLimit>,
}
#[derive(Clone, Debug)]
pub enum FactOutcome {
    Published,
    Superseded,
    NotPublished {
        reason: &'static str,
        message: Option<String>,
    },
    NotAttempted {
        reason: &'static str,
    },
}
#[derive(Clone, Debug)]
pub struct Fact {
    pub outcome: FactOutcome,
    pub warnings: Vec<&'static str>,
}
#[derive(Clone, Debug)]
pub enum HookResult {
    Planned(HookOutcome),
    NotPlanned { reason: &'static str },
}
#[derive(Clone, Debug)]
pub struct Hook {
    pub name: String,
    pub trigger: &'static str,
    pub execution: Option<u32>,
    pub outcome: HookResult,
}
#[derive(Clone, Debug)]
pub enum WarningKind {
    BuildCache {
        reason: &'static str,
        key: Option<String>,
    },
    ShrinkOriginalNotSaved,
    SubmitTestDir,
    ToolUnpinned,
    SubmitLink,
    Clipboard(crate::submit::clipboard::Clipboard),
    JudgeScratch {
        run: String,
        detail: crate::report::JudgeScratchDetail,
    },
    TestlibHeader {
        role: crate::report::RoleName,
        detail: crate::report::TestlibHeaderDetail,
    },
    IoScratch {
        run: String,
        detail: crate::report::IoScratchDetail,
    },
    Prune {
        job: Option<crate::storage::job::JobId>,
        detail: &'static str,
    },
    Recovery {
        paths: u32,
        first: Option<PathBuf>,
    },
    Persist {
        artefact: &'static str,
        run: String,
        error: e::PersistError,
    },
    Durability {
        artefact: &'static str,
        detail: &'static str,
    },
    Retention {
        detail: &'static str,
        run: Option<String>,
        bytes: u64,
    },
    CleanupUnverified {
        runs: u32,
    },
    Fact(FactOutcome),
    Hook {
        name: String,
        outcome: HookResult,
    },
    HooksDisabled {
        reason: &'static str,
    },
    LateCancellation {
        phase: CancelPhase,
    },
    ProgressDropped {
        lines: u32,
    },
}
#[derive(Clone, Debug)]
pub struct WireWarning {
    pub kind: WarningKind,
    pub message: String,
}
/// Already selected at finalization; serialization never selects process status.
#[derive(Clone, Copy, Debug)]
pub struct PreDeliveryExit {
    pub code: i64,
    pub reraise: Option<&'static str>,
}
#[derive(Clone, Debug)]
pub struct ReportDetails {
    pub sessions: Vec<crate::report::PersistentSession>,
    pub replay: Option<Box<crate::report::TranscriptReplay>>,
    pub submission: Option<Box<Submission>>,
    pub stress: Option<Box<super::stress::StressReport>>,
    /// The planned shape; None means comparison without file-I/O evidence.
    pub shape: Option<crate::report::wire::ReportShape>,
    pub roles: Vec<crate::report::RoleReport>,
    pub problem: Option<Problem>,
    pub target: Option<Target>,
    pub score: Option<crate::report::AggregateScore>,
    pub judge_fingerprint: Option<[u8; 32]>,
    pub fingerprints: Option<(Option<[u8; 32]>, [u8; 32])>,
    /// None for jobs that publish no run fact; unfinished ordinary tests use NotAttempted.
    pub fact: Option<Fact>,
    pub hooks: Vec<Hook>,
    pub hooks_dropped: u32,
    pub warnings: Vec<WireWarning>,
    pub warnings_dropped: u32,
    pub pre_delivery_exit: PreDeliveryExit,
    pub internal_message: String,
}

#[derive(Clone, Debug)]
pub struct SubmissionFile {
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Clone, Debug)]
pub enum SubmissionPublication {
    Published {
        current: bool,
    },
    NotPublished {
        reason: &'static str,
        message: Option<String>,
    },
    NotAttempted {
        reason: &'static str,
    },
}

impl SubmissionPublication {
    pub(crate) fn failure(&self) -> Option<crate::error::FailureClass> {
        match self {
            Self::Published { current: false } => Some(crate::error::FailureClass::Partial),
            Self::NotPublished { .. } => Some(crate::error::FailureClass::Workspace),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum SubmissionPreparation {
    NotReached,
    Selected,
    ArtifactInvalid {
        reason: &'static str,
        path: Option<PathBuf>,
    },
}

#[derive(Clone, Debug)]
pub enum ToolVersion {
    Pinned(String),
    Mismatch(Option<String>),
    Unpinned,
}

/// Frozen stage submission evidence; artifact testing adds its own evidence.
#[derive(Clone, Debug)]
pub struct Submission {
    pub files_pattern: Option<String>,
    pub tested: bool,
    pub test_check: Option<crate::jobs::CaptureCheck>,
    pub external_dir: Option<(PathBuf, &'static str)>,
    pub id: Option<String>,
    pub publication: SubmissionPublication,
    pub preparation: SubmissionPreparation,
    pub path: Option<PathBuf>,
    pub primary: Option<String>,
    pub files: Vec<SubmissionFile>,
    pub inputs_sha256: [u8; 32],
    pub tool_version: Option<ToolVersion>,
    pub judge: Option<String>,
    pub submit_url: Option<String>,
    pub clipboard: crate::submit::clipboard::Clipboard,
}
#[derive(Clone, Debug)]
pub enum ReportPersistence {
    Published {
        path: PathBuf,
        uncertain: bool,
        /// Retained for stderr delivery after S; omitted from report.json.
        cleanup_pending: bool,
    },
    Failed {
        error: e::PersistError,
        message: String,
    },
    Refusal,
}

/// Report §5.2 rows 3 and 5–14, evaluated once under F's verdict lock.
pub fn pre_delivery_exit(
    kind: crate::report::JobKind,
    verdict: crate::report::JobVerdict,
    cancellation: Option<super::Cancellation>,
    score: Option<&crate::report::AggregateScore>,
) -> PreDeliveryExit {
    use crate::exit::{ExitCode, ExitInputs, exit_status};
    let status = exit_status(&ExitInputs {
        verdict: Some(verdict),
        score_full: matches!(
            score,
            Some(crate::report::AggregateScore::Points { full: true, .. })
        ),
        cancellation: cancellation.is_some(),
        switch_hook: kind == crate::report::JobKind::Hook,
        ..ExitInputs::default()
    });
    let reraise = if status == ExitCode::Cancelled && cfg!(unix) {
        cancellation.and_then(|intent| match intent.source {
            super::CancelSource::Console => Some("sigint"),
            super::CancelSource::Terminate => Some("sigterm"),
            super::CancelSource::Api => None,
        })
    } else {
        None
    };
    PreDeliveryExit {
        code: match reraise {
            Some("sigint") => 130,
            Some("sigterm") => 143,
            _ => status as i64,
        },
        reraise,
    }
}
