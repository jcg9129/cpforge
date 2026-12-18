use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use super::Cancellation;
use crate::build::BuildId;
use crate::config::{Comparator, TargetPlan};
use crate::exec::{LaunchCommand, ProblemBinding, ResolvedStage};
use crate::jobs::CaptureCheck;
use crate::report::{
    self, BuildResult, Counts, ExecutionResult, InternalFailure, JobKind, JobVerdict,
};
use crate::storage::inputs::{CapturedSourceCopy, SourceRole};
use crate::storage::job::{Epoch, JobId, JobOwner};
use crate::supervisor::{RootOutcome, StreamCapture};
use crate::tests_store::FrozenTest;

/// Admission identity, distinct from the plan index. Only the engine allocates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunId(pub(super) String);
impl RunId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Execution identities keep iteration runs out of the report-run namespace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunIdentity {
    Report(RunId),
    Iteration(super::stress::IterationRunId),
}
impl RunIdentity {
    pub fn as_str(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Self::Report(id) => std::borrow::Cow::Borrowed(id.as_str()),
            Self::Iteration(id) => std::borrow::Cow::Owned(id.to_string()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Build,
    Generator,
    Brute,
    Run,
    Command,
    Hook,
    Checker,
    Validator,
    Interactor,
    Bridge,
    SubmitProbe,
    Submit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Role {
    Session {
        session: u32,
    },
    SubmitProbe,
    Submit,
    Build,
    RoleBuild {
        role: crate::report::RoleName,
    },
    Checker {
        test: String,
    },
    Validator {
        test: String,
    },
    Interactor {
        test: String,
    },
    Test {
        test: String,
    },
    Pass {
        test: String,
        pass: u32,
    },
    Bridge {
        test: String,
    },
    Command {
        test: Option<String>,
        iteration: u32,
    },
    Raw,
    Hook {
        name: String,
        trigger: String,
    },
}

/// Generic, already-preflighted iterations. A target run is resolved only
/// through the build capability after successful validation.
#[derive(Clone, Debug)]
pub enum Recipe {
    TargetRun,
    Resolved(Box<ResolvedStage>),
    /// Generated program, checked only after the producer has succeeded.
    Deferred(Box<crate::exec::DeferredStage>),
}

#[derive(Clone, Debug)]
pub struct Iteration {
    pub role: Role,
    pub recipe: Recipe,
    pub stdin: Option<PathBuf>,
    pub depends_on_build: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandKind {
    Cmd,
    Run,
    Hook,
    Submit,
}
impl CommandKind {
    pub(super) fn job_kind(self) -> JobKind {
        match self {
            Self::Cmd => JobKind::Cmd,
            Self::Run => JobKind::Run,
            Self::Hook => JobKind::Hook,
            Self::Submit => JobKind::Submit,
        }
    }
}

#[derive(Debug)]
pub enum JobRequest {
    Build,
    /// The ready job's frozen manifest is the only source of tests and answers.
    Test {
        comparator: Comparator,
    },
    Iterations {
        kind: CommandKind,
        iterations: Vec<Iteration>,
        needs_build: bool,
        keep_going: bool,
    },
}

#[derive(Clone, Debug)]
pub struct PlannedExecution {
    pub index: u32,
    pub stage: Stage,
    pub role: Role,
    pub depends_on_build: bool,
    pub(super) recipe: Recipe,
    pub(super) stdin: Option<PathBuf>,
    pub(super) test: Option<FrozenTest>,
}
impl PlannedExecution {
    #[cfg(test)]
    pub(crate) fn set_test(&mut self, test: Option<FrozenTest>) {
        self.test = test;
    }
}

/// Immutable execution input submitted at admission. Persistence can retain it
/// separately from a supervisor's physical resources.
#[derive(Clone, Debug)]
pub struct ExecutionSpec {
    pub playback: bool,
    /// Other member of a connected test pair; ordinary executions have none.
    pub connected_peer: Option<RunId>,
    pub run: RunIdentity,
    pub execution: u32,
    pub role: Role,
    pub stage: Stage,
    pub command: LaunchCommand,
    pub resolved: ResolvedStage,
    pub stdin: Option<PathBuf>,
    pub stage_input: Option<crate::supervisor::StagedInput>,
    pub output_file: Option<crate::supervisor::OutputFileSpec>,
    pub directory: PathBuf,
    pub output_events: bool,
    /// Digest of the independent binary execution description.
    pub digest: Option<[u8; 32]>,
}

#[derive(Clone, Debug)]
pub struct StartFailure {
    pub reason: report::NotStartedReason,
    pub api: Option<&'static str>,
    pub os_error: Option<i32>,
    /// The supervisor has no schema-1 token for this observation. `reason` is
    /// only an adapter placeholder in that case; retain this raw evidence and
    /// report summary_underivable rather than an ordinary unsupported outcome.
    pub invalid_limit: Option<crate::supervisor::LimitValidation>,
}

#[derive(Clone, Debug)]
pub enum ExecutionRecord {
    /// Cancellation returned before the committed OS creation call completed.
    Transferred,
    NotStarted(StartFailure),
    Started(Box<RootOutcome>),
}
impl ExecutionRecord {
    pub(super) fn input(
        &self,
        consumed: bool,
        policies: [crate::supervisor::Exceed; 2],
    ) -> report::RunInput {
        match self {
            Self::Transferred => report::RunInput::transferred(),
            Self::NotStarted(reason) => report::RunInput::not_started(reason.reason),
            Self::Started(root) => report::RunInput::from_root(root, consumed, policies),
        }
    }
    pub fn stdout(&self) -> Option<&StreamCapture> {
        match self {
            Self::Started(root) => root.stdout.as_ref(),
            Self::NotStarted(_) | Self::Transferred => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SummaryEvidence {
    pub capture_files: [Option<PathBuf>; 2],
    pub not_started_timing: Option<(Duration, &'static str)>,
}

#[derive(Clone, Debug)]
pub struct RunSummary {
    pub observation: SummaryEvidence,
    pub class: report::RunClass,
    /// Final supervisor evidence includes timing, streams, limits and measurements.
    pub record: Arc<ExecutionRecord>,
    pub deadline: Duration,
    pub notes: Vec<report::RunNote>,
    pub cwd_overflow_bytes: Option<u64>,
}

/// No path is named before publication is observed. The in-memory service
/// returns `WorkerUnavailable`; the disk-backed service supplies the later variants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PersistError {
    Timeout,
    QueueFull,
    Cancelled,
    WorkerUnavailable,
    Io { os_error: Option<i32> },
}
#[derive(Clone, Debug)]
pub struct ArtifactRef {
    pub digest: Option<[u8; 32]>,
    pub path: Option<PathBuf>,
    pub error: Option<PersistError>,
}
impl ArtifactRef {
    pub(super) fn memory() -> Self {
        Self {
            digest: None,
            path: None,
            error: Some(PersistError::WorkerUnavailable),
        }
    }
}

/// Extracted testlib evidence, frozen before cwd measurement.
#[derive(Clone, Debug)]
pub struct JudgeEvidence {
    pub read: report::JudgeRead,
    pub report: report::JudgeReport,
    pub message: Option<report::JudgeText>,
}

#[derive(Clone, Debug)]
pub struct ExecutionReport {
    pub io_warnings: Vec<report::IoScratchDetail>,
    pub plan: PlannedExecution,
    pub run: Option<RunId>,
    pub program: Option<PathBuf>,
    pub spec: Option<ArtifactRef>,
    pub record: Option<ArtifactRef>,
    pub summary: Option<Arc<RunSummary>>,
    /// The derivation evidence preserves class even when summary construction
    /// fails. A serializer emits class only when summary is absent.
    pub result: ExecutionResult,
    pub evidence: Option<Arc<ExecutionRecord>>,
    pub judge_stderr: Option<report::JudgeText>,
    pub judge_evidence: Option<Box<JudgeEvidence>>,
    pub judge_scratch_kept: bool,
}

#[derive(Clone, Debug)]
pub struct Passes {
    pub run1: u32,
    pub bridge: Option<u32>,
    pub run2: u32,
}

#[derive(Clone, Debug)]
pub struct TestReport {
    pub passes: Option<Passes>,
    pub frozen: FrozenTest,
    pub first_execution: u32,
    pub execution_count: u32,
    pub class: Option<report::RunClass>,
    pub check: Option<report::CheckOutcome>,
    pub verdict: Option<report::TestVerdict>,
    pub output_file: Option<report::OutputFile>,
    pub score: Option<report::Score>,
    pub validation: Option<report::Validation>,
    pub judges: Vec<report::Judge>,
    pub session: Option<Box<report::Session>>,
    pub rerun: Option<report::TestRerun>,
}

#[derive(Clone, Debug)]
pub struct BuildReport {
    pub execution: Option<u32>,
    pub cache: Option<report::BuildCache>,
    pub artifact_digest: Option<report::ArtifactDigest>,
    pub build_id: Option<BuildId>,
    pub output_root: Option<PathBuf>,
    pub result: BuildResult,
    pub artifacts: Vec<OsString>,
}

#[derive(Clone, Debug)]
pub struct Aggregate {
    pub test: Option<String>,
    pub iterations: u32,
    pub succeeded: u32,
    pub wall: Option<[Duration; 3]>,
}

#[derive(Clone, Debug)]
pub struct ReportResult {
    pub verdict: JobVerdict,
    pub primary_verdict: JobVerdict,
    pub partial: bool,
    pub cancellation: Option<Cancellation>,
    pub internal: Option<InternalFailure>,
    pub counts: Counts,
}

#[derive(Clone, Debug)]
pub enum Warning {
    LateCancellation,
    Prune {
        job: Option<JobId>,
        detail: &'static str,
    },
    Recovery {
        paths: u32,
        first: Option<PathBuf>,
    },
    Durability {
        artefact: &'static str,
        detail: &'static str,
    },
    CleanupUnverified {
        runs: u32,
    },
    Persistence {
        artefact: &'static str,
        run: RunId,
        error: PersistError,
    },
}
#[derive(Clone, Debug)]
pub struct JobIdentity {
    pub id: JobId,
    pub dir: PathBuf,
    pub sequence: (Epoch, u64),
    pub kind: JobKind,
}
#[derive(Clone, Debug)]
pub struct CaptureReport {
    pub outputs: Vec<crate::storage::outputs::Output>,
    pub check: CaptureCheck,
    pub sources: Vec<PathBuf>,
    pub support_files: Vec<PathBuf>,
    pub sources_dropped: u32,
    pub support_files_dropped: u32,
    pub counts: [u32; 2],
    pub bytes: u64,
    pub lists_sha256: [u8; 32],
    /// Present only after no-clobber publication of the full manifest.
    pub manifest: Option<PathBuf>,
}
impl CaptureReport {
    pub(crate) fn from_sources(check: CaptureCheck, files: &[CapturedSourceCopy]) -> Self {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        let mut lists = [Vec::new(), Vec::new()];
        let mut counts = [0_u32; 2];
        for (index, role) in [SourceRole::Source, SourceRole::Support]
            .into_iter()
            .enumerate()
        {
            let selected: Vec<_> = files.iter().filter(|file| file.role == role).collect();
            counts[index] = selected.len() as u32;
            hash.update((selected.len() as u64).to_le_bytes());
            for file in selected {
                let name = file.problem_path.components().join("/");
                hash.update((name.len() as u64).to_le_bytes());
                hash.update(name.as_bytes());
                if lists[index].len() < 16 {
                    lists[index].push(file.problem_path.components().iter().collect::<PathBuf>());
                }
            }
        }
        let [sources, support_files] = lists;
        Self {
            outputs: Vec::new(),
            check,
            sources,
            support_files,
            sources_dropped: counts[0].saturating_sub(16),
            support_files_dropped: counts[1].saturating_sub(16),
            counts,
            bytes: files.iter().map(|file| file.len).sum(),
            lists_sha256: hash.finalize().into(),
            manifest: None,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Timing {
    pub started_at: SystemTime,
    pub finished_at: SystemTime,
    pub duration: Duration,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EventSummary {
    pub dropped: u64,
}

#[derive(Clone, Debug)]
pub struct ReportData {
    pub details: super::ReportDetails,
    pub schema: u32,
    pub document: &'static str,
    pub platform: &'static str,
    pub outcome: &'static str,
    pub cpf_version: &'static str,
    pub command: JobKind,
    pub job: JobIdentity,
    pub workspace: PathBuf,
    pub problem: Option<ProblemBinding>,
    pub target: Option<TargetPlan>,
    pub comparator: Option<Comparator>,
    pub capture: Option<CaptureReport>,
    pub build: Option<BuildReport>,
    pub executions: Vec<ExecutionReport>,
    pub tests: Vec<TestReport>,
    pub aggregates: Vec<Aggregate>,
    pub result: ReportResult,
    pub warnings: Vec<Warning>,
    pub events: EventSummary,
    pub timing: Timing,
}

/// Frozen at F. There is deliberately no mutable accessor, including when its
/// Arc has a single owner. The lease lives as long as this report or any run.
#[derive(Debug)]
pub struct FinalizedReport {
    pub(super) data: Arc<ReportData>,
    pub(super) _owner: JobOwner,
    pub(super) persistence: super::ReportPersistence,
    pub(super) post_freeze_internal: bool,
}
impl FinalizedReport {
    pub fn post_freeze_internal(&self) -> bool {
        self.post_freeze_internal
    }
    pub fn persistence(&self) -> &super::ReportPersistence {
        &self.persistence
    }
    pub fn data(&self) -> &ReportData {
        &self.data
    }
}

#[cfg(test)]
pub(crate) fn wire_fixture_plan(index: u32, role: Role) -> PlannedExecution {
    PlannedExecution {
        index,
        stage: Stage::Run,
        role,
        depends_on_build: false,
        recipe: Recipe::TargetRun,
        stdin: None,
        test: None,
    }
}

#[cfg(test)]
pub(crate) fn wire_fixture_run(index: u32) -> RunId {
    RunId(format!("r{index:05}"))
}

/// Recorded inputs and comparison for one selected original entry.
#[derive(Clone, Debug)]
pub struct SeededTest {
    pub rerun: report::TestRerun,
    pub seeds: report::SessionSeeds,
    /// None for an unstarted member of a recorded persistent session.
    pub verdict: Option<report::SessionVerdict>,
}

/// Reliable comparison is absent when cancellation or observation fails.
#[derive(Clone, Debug)]
pub struct PlaybackObservation {
    pub diagnostic: Option<crate::supervisor::session::playback::Diagnostic>,
    pub s_bytes: u64,
    pub i_bytes: u64,
    pub transcript: report::SessionTranscript,
}
