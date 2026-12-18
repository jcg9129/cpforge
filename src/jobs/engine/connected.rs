//! Judge producers for connected sessions.
use super::{JudgeEvidence, cwd, judge_files, judging};
use crate::jobs::roles::StagedFile;
use crate::report::{self as r, InteractiveChecking as Checking};
use crate::storage::{budget::JobBudget, job::JobOwner};
use crate::supervisor::{self as s, session::*};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::AtomicBool};
use std::time::Duration;

mod persistent;
pub use persistent::{
    JudgedPersistentCase, JudgedPersistentSession, run_judged_persistent_session,
};
pub(super) use persistent::{PersistentObserver, run_observed_persistent_session};

#[derive(Debug)]
pub struct SessionChecker {
    /// Profile arguments are appended by the session, using private copies.
    pub program: s::ProgramSpec,
    pub profile: r::JudgeProfile,
    pub wall_deadline: Duration,
    pub spawn_options: s::SpawnOptions,
    pub resources: Option<SessionResources>,
    /// CLI defers checker directory creation until its start decision.
    pub create_directory: bool,
    pub directory_prepared: Option<Arc<AtomicBool>>,
    pub retention: Option<Box<CheckerRetention>>,
    pub prepared_failure: Option<StartFailure>,
}

/// Retirement barriers published before session workers receive their resources.
#[derive(Debug)]
pub(super) struct SessionTracking {
    pub streams: [(super::stress::RunRelease, Arc<std::sync::atomic::AtomicU64>); 3],
    pub scratch: [super::stress::RunRelease; 3],
    pub preparation: [super::stress::RunRelease; 3],
    pub cwd: [super::stress::RunRelease; 3],
}
impl Default for SessionTracking {
    fn default() -> Self {
        Self {
            streams: std::array::from_fn(|_| {
                (super::stress::RunRelease::not_held(), Arc::default())
            }),
            scratch: std::array::from_fn(|_| super::stress::RunRelease::not_held()),
            preparation: std::array::from_fn(|_| super::stress::RunRelease::not_held()),
            cwd: std::array::from_fn(|_| super::stress::RunRelease::not_held()),
        }
    }
}

#[derive(Debug)]
pub struct CheckerRetention {
    pub budget: Arc<JobBudget>,
    pub owner: JobOwner,
    pub streams: u64,
    pub metadata: Arc<std::sync::Mutex<Option<crate::storage::budget::Reservation>>>,
    pub refused: Arc<AtomicBool>,
    pub(super) tracking: Option<Arc<std::sync::Mutex<SessionTracking>>>,
}

#[derive(Debug)]
pub struct SessionJudging {
    pub(super) tracking: Option<Arc<std::sync::Mutex<SessionTracking>>>,
    pub(super) walker: Arc<cwd::Walker>,
    pub checking: Checking,
    pub scoring: r::Scoring,
    /// Frozen input and answer. None means an intentionally empty answer.
    pub input: PathBuf,
    pub answer: Option<PathBuf>,
    pub checker: Option<Box<SessionChecker>>,
    pub owner: JobOwner,
    pub budget: Arc<JobBudget>,
    pub cwd_bytes: u64,
    pub early_reader_close: bool,
    /// Captured assets, rebased into each judge's private cwd.
    pub assets: [Vec<StagedFile>; 2],
    pub arguments_prepared: bool,
    #[cfg(any(test, feature = "storage-test-hooks"))]
    pub(super) checker_cleanup: Option<s::Cleanup>,
    #[cfg(any(test, feature = "storage-test-hooks"))]
    pub(super) before_checker: Option<s::CancelToken>,
    #[cfg(test)]
    pub(super) directory_cancel: Option<Arc<std::sync::Barrier>>,
    #[cfg(test)]
    pub(super) staging_cancel: Option<(Role, Arc<std::sync::Barrier>)>,
}

#[derive(Debug)]
pub struct JudgedSession {
    pub execution: SessionOutcome,
    pub checker: Option<RunRecord>,
    pub interactor_evidence: Option<Box<JudgeEvidence>>,
    pub checker_evidence: Option<Box<JudgeEvidence>>,
    pub tout: Option<PathBuf>,
    pub notes: Vec<(Role, r::RunNote)>,
    pub cwd_overflow: Vec<(Role, u64)>,
    pub scratch_kept: Vec<Role>,
}

/// Job publication at the supervisor's finalization and checker admission
/// boundaries. Engine-only; the standalone session API needs no persistence.
pub(super) trait SessionObserver {
    fn admission_closed(&mut self) {}
    fn checker_start(&mut self, _checker: &mut SessionChecker, _assets: &mut [Vec<StagedFile>; 2]) {
    }
    fn checker_admitted(&mut self) -> super::JobFuture<'_, ()>;
    fn pair_finalized(&mut self) -> super::JobFuture<'_, ()>;
    fn finalized(&mut self, role: Role, record: &RunRecord) -> super::JobFuture<'_, ()>;
}

/// Execute and close a judged session. Configuration errors are refused before
/// admission. Judge or storage failures are represented in the returned record.
/// Pair creation transfers leave a cancellation snapshot; never-started members
/// close their roles and participate in the checker decision (emission item 6).
pub async fn run_judged_session(
    spec: SessionSpec,
    judging_spec: Box<SessionJudging>,
) -> io::Result<Box<JudgedSession>> {
    run_observed_session(spec, judging_spec, None).await
}

pub(super) async fn run_observed_session(
    mut spec: SessionSpec,
    mut judging_spec: Box<SessionJudging>,
    mut observer: Option<&mut dyn SessionObserver>,
) -> io::Result<Box<JudgedSession>> {
    if (judging_spec.checking == Checking::Interactor) != judging_spec.checker.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "checking mode requires exactly its declared checker",
        ));
    }
    for path in std::iter::once(&spec.interactor.cwd)
        .chain(judging_spec.checker.as_ref().map(|c| &c.program.cwd))
    {
        if !path.is_absolute() || path.file_name() != Some(std::ffi::OsStr::new("cwd")) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "judge cwd must be an absolute run/cwd path",
            ));
        }
    }
    let Some(creator) = spec.creator.clone() else {
        let mut result = Box::new(empty(s::session::failed(&spec, s::NotStarted::Worker)));
        publish_pair(&mut observer, &result.execution).await;
        observe_cancel(&mut result.execution.record, &spec.cancel);
        if judging_spec.checking != Checking::Interactor {
            skip(&mut result.execution.record);
        }
        return Ok(result);
    };
    spec.owner = Some(judging_spec.owner.clone());
    let cancel = spec.cancel.clone();
    let i_directory = spec
        .interactor
        .cwd
        .parent()
        .expect("run directory")
        .to_owned();
    let preparation = prepare(
        &creator,
        &cancel,
        &mut spec.interactor,
        &judging_spec,
        None,
        r::JudgeProfile::Testlib,
    )
    .await;
    let (execution, scratch) = match preparation {
        Ok(scratch) => (s::session::run_session(spec).await, Some(scratch)),
        Err(reason) => (s::session::failed(&spec, reason), None),
    };
    let mut result = Box::new(JudgedSession {
        execution,
        checker: None,
        interactor_evidence: None,
        checker_evidence: None,
        tout: None,
        notes: Vec::new(),
        cwd_overflow: Vec::new(),
        scratch_kept: Vec::new(),
    });
    publish_pair(&mut observer, &result.execution).await;
    let walking = judging_spec.walker.clone();
    if let RunRecord::Started(root) = &result.execution.interactor {
        let initial = before_read(
            &result.execution.record,
            Role::I,
            r::JudgeProfile::Testlib,
            root,
        );
        let finished = read_judge(
            &creator,
            &judging_spec,
            i_directory,
            scratch,
            initial.is_none(),
            r::JudgeProfile::Testlib,
            Role::I,
        )
        .await;
        result.tout = finished.tout.clone();
        result.interactor_evidence = finished.evidence.clone();
        let validation = initial.unwrap_or_else(|| {
            validation(
                root,
                r::JudgeProfile::Testlib,
                &finished,
                judging_spec.scoring,
            )
        });
        let validation = if judging_spec.checking != Checking::Interactor
            && matches!(
                validation,
                ValidationResult::Ok(AuthorityResult::Scored { .. })
            ) {
            ValidationResult::Failed {
                class: r::JudgeFailClass::ProtocolUnsupported,
                reason: r::JudgeReason::OutsideAuthority,
            }
        } else {
            validation
        };
        emit_validation(
            &mut result.execution.record,
            Role::I,
            validation,
            judging_spec.checking,
            finished.extraction_failed,
        );
        finish_cwd(
            &judging_spec,
            &walking,
            Role::I,
            finished,
            &mut result.notes,
            &mut result.cwd_overflow,
            &mut result.scratch_kept,
        )
        .await;
    }
    #[cfg(any(test, feature = "storage-test-hooks"))]
    if let Some(cancel) = judging_spec.before_checker.take() {
        cancel.cancel();
    }
    observe_cancel(&mut result.execution.record, &cancel);
    if judging_spec.checking == Checking::Interactor {
        return Ok(result);
    }
    // Transferred creation remains a cancellation snapshot until physical
    // ownership settles; a NotStarted role is already closed.
    if !pair_closed(&result.execution.record) {
        return Ok(result);
    }
    if !checker_eligible(&result.execution.record, judging_spec.early_reader_close) {
        skip(&mut result.execution.record);
        return Ok(result);
    }
    let checker = judging_spec.checker.take().expect("validated checker mode");
    run_checker(
        &mut result,
        checker,
        &mut judging_spec,
        &creator,
        &cancel,
        &walking,
        &mut observer,
    )
    .await;
    if let (Some(observer), Some(record)) = (&mut observer, &result.checker) {
        observer.finalized(Role::Checker, record).await;
    }
    Ok(result)
}

async fn publish_pair(observer: &mut Option<&mut dyn SessionObserver>, execution: &SessionOutcome) {
    if let Some(observer) = observer {
        observer.finalized(Role::S, &execution.solution).await;
        observer.finalized(Role::I, &execution.interactor).await;
        observer.pair_finalized().await;
    }
}

#[allow(clippy::too_many_arguments)] // The coordinator lends its existing session capabilities.
async fn run_checker(
    result: &mut JudgedSession,
    mut checker: Box<SessionChecker>,
    judging_spec: &mut SessionJudging,
    creator: &s::Creator,
    cancel: &s::CancelToken,
    walking: &Arc<cwd::Walker>,
    observer: &mut Option<&mut dyn SessionObserver>,
) {
    if let Some(observer) = observer {
        observer.checker_start(&mut checker, &mut judging_spec.assets);
    }
    if let Some(retention) = checker.retention.take() {
        let Some((reservation, metadata)) = super::reserve(&retention.budget, retention.streams)
        else {
            retention
                .refused
                .store(true, std::sync::atomic::Ordering::Release);
            if let Some(observer) = observer {
                observer.admission_closed();
            }
            checker_failure(
                result,
                StartFailure {
                    kind: StartFailureKind::RetentionBudget,
                    code: 0,
                    text: BoundedText::new("checker retention budget exceeded"),
                },
            );
            return;
        };
        *retention.metadata.lock().unwrap_or_else(|e| e.into_inner()) = Some(metadata);
        let mut resources = super::RunResources {
            #[cfg(target_os = "linux")]
            cgroup_marker: None,
            file_io: None,
            release: None,
            reservation,
            _owner: retention.owner,
            retained_bytes: Arc::default(),
        };
        let counter = resources.retained_counter();
        let release = retention.tracking.as_ref().map(|tracking| {
            let release = resources.track_release();
            tracking.lock().unwrap_or_else(|e| e.into_inner()).streams[2] =
                (release.clone(), counter.clone());
            release
        });
        let resources = SessionResources::new(resources, counter);
        checker.resources = Some(match release {
            Some(release) => resources.on_admission(move |ticket| release.bind(ticket)),
            None => resources,
        });
    }
    let c_directory = checker
        .program
        .cwd
        .parent()
        .expect("run directory")
        .to_owned();
    if checker.create_directory {
        let directory = c_directory.clone();
        let owner = judging_spec.owner.clone();
        #[cfg(test)]
        let directory_cancel = judging_spec.directory_cancel.clone();
        #[cfg(test)]
        let worker_cancel = cancel.clone();
        let completion = judging_spec.tracking.as_ref().map(|tracking| {
            let release = super::stress::RunRelease::default();
            tracking
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .preparation[2] = release.clone();
            super::executor::PreparationRelease(release)
        });
        let preparation = creator
            .prepare(cancel, move || {
                let _completion = completion;
                let _owner = owner;
                std::fs::create_dir(&directory)?;
                #[cfg(test)]
                if let Some(gate) = directory_cancel {
                    worker_cancel.cancel();
                    gate.wait();
                }
                std::fs::create_dir(directory.join("cwd"))?;
                std::fs::create_dir(directory.join("out"))
            })
            .await
            .and_then(|result| result.map_err(s::NotStarted::Setup));
        if let Err(reason) = preparation {
            checker_not_started(result, reason);
            return;
        }
        if let Some(prepared) = &checker.directory_prepared {
            prepared.store(true, std::sync::atomic::Ordering::Release);
        }
    }
    if let Some(observer) = observer {
        observer.checker_admitted().await;
    }
    if let Some(failure) = checker.prepared_failure.take() {
        checker_failure(result, failure);
        return;
    }
    let preparation = prepare(
        creator,
        cancel,
        &mut checker.program,
        judging_spec,
        result.tout.as_deref(),
        checker.profile,
    )
    .await;
    let scratch = match preparation {
        Ok(scratch) => scratch,
        Err(reason) => {
            checker_not_started(result, reason);
            return;
        }
    };
    #[cfg(target_os = "linux")]
    {
        checker.spawn_options.cgroup_owner = Some(judging_spec.owner.clone());
    }
    let spawned = match s::admit() {
        Ok(mut admission) => {
            if let Some(resources) = checker.resources.take() {
                resources.bind(&mut admission);
            } else {
                admission.hold_resources(judging_spec.owner.clone(), Arc::default());
            }
            s::create_root(
                creator,
                checker.program,
                admission,
                &checker.spawn_options,
                cancel,
            )
            .await
        }
        Err(reason) => Err(s::CreationError::NotStarted(reason)),
    };
    let spawned = match spawned {
        Ok(spawned) => spawned,
        Err(s::CreationError::NotStarted(reason)) => {
            checker_not_started(result, reason);
            return;
        }
        Err(s::CreationError::Transferred) => {
            // Physical ownership remains with cleanup, just as for the pair.
            observe_cancel(&mut result.execution.record, cancel);
            result.checker = Some(RunRecord::Transferred);
            return;
        }
    };
    result.execution.record.checker_profile(checker.profile);
    result.execution.record.wakeup(vec![Fact::Started {
        role: Role::Checker,
    }]);
    let root = Box::new(
        s::wait_root(
            spawned,
            s::RunControls {
                wall_deadline: checker.wall_deadline,
                cancel: cancel.clone(),
                events: None,
            },
        )
        .await,
    );
    #[cfg(any(test, feature = "storage-test-hooks"))]
    let root = {
        let mut root = root;
        if let Some(cleanup) = judging_spec.checker_cleanup {
            root.termination.cleanup = cleanup;
        }
        root
    };
    observe_cancel(&mut result.execution.record, cancel);
    if let Some(trigger) = root.stop_trigger {
        let cause = match trigger {
            s::StopTrigger::WallDeadline => StopCause::OwnLimit(OwnLimit::Wall),
            s::StopTrigger::OutputBudget(_) => StopCause::OwnLimit(OwnLimit::DialogueOutput),
            s::StopTrigger::MemorySampleLimit { .. } => StopCause::OwnLimit(OwnLimit::Memory),
            s::StopTrigger::Cancelled => StopCause::Teardown(Teardown::Cancel),
        };
        result.execution.record.wakeup(vec![Fact::StopRequested {
            role: Role::Checker,
            cause,
        }]);
    }
    let provenance = if root.stop_trigger.is_some() {
        Provenance::Stopped(0)
    } else {
        Provenance::Natural
    };
    result.execution.record.wakeup(vec![
        Fact::RootExited {
            role: Role::Checker,
            status: root.status,
            provenance,
            cpu_limit: root.cpu_limit,
            memory_limit: r::RunInput::from_root(&root, false, [s::Exceed::Discard; 2])
                .memory_limit,
        },
        Fact::CleanupResult {
            role: Role::Checker,
            cleanup: root.termination.cleanup,
        },
    ]);
    if !root.errors.is_empty()
        || root
            .stdout
            .as_ref()
            .is_some_and(|c| c.has_infrastructure_loss())
        || root
            .stderr
            .as_ref()
            .is_some_and(|c| c.has_infrastructure_loss())
    {
        extraction_infrastructure(&mut result.execution.record, InfrastructureKind::Supervisor);
    }
    if let Some(observer) = observer {
        observer
            .finalized(Role::Checker, &RunRecord::Started(root.clone()))
            .await;
    }
    let initial = before_read(
        &result.execution.record,
        Role::Checker,
        checker.profile,
        &root,
    );
    let finished = read_judge(
        creator,
        judging_spec,
        c_directory,
        Some(scratch),
        initial.is_none(),
        checker.profile,
        Role::Checker,
    )
    .await;
    result.checker_evidence = finished.evidence.clone();
    let validation = initial
        .unwrap_or_else(|| validation(&root, checker.profile, &finished, judging_spec.scoring));
    emit_validation(
        &mut result.execution.record,
        Role::Checker,
        validation,
        judging_spec.checking,
        finished.extraction_failed,
    );
    finish_cwd(
        judging_spec,
        walking,
        Role::Checker,
        finished,
        &mut result.notes,
        &mut result.cwd_overflow,
        &mut result.scratch_kept,
    )
    .await;
    result.checker = Some(RunRecord::Started(root));
    observe_cancel(&mut result.execution.record, cancel);
}

fn empty(execution: SessionOutcome) -> JudgedSession {
    JudgedSession {
        execution,
        checker: None,
        interactor_evidence: None,
        checker_evidence: None,
        tout: None,
        notes: Vec::new(),
        cwd_overflow: Vec::new(),
        scratch_kept: Vec::new(),
    }
}

async fn prepare(
    creator: &s::Creator,
    cancel: &s::CancelToken,
    program: &mut s::ProgramSpec,
    config: &SessionJudging,
    output: Option<&Path>,
    profile: r::JudgeProfile,
) -> Result<judge_files::Scratch, s::NotStarted> {
    let cwd = program.cwd.clone();
    let mut files = config.assets[usize::from(output.is_some())].clone();
    files.extend([
        StagedFile {
            source: Some(config.input.clone()),
            destination: cwd.join("input"),
            bytes: None,
        },
        StagedFile {
            source: config.answer.clone(),
            destination: cwd.join("answer"),
            bytes: None,
        },
        StagedFile {
            source: output.map(Path::to_owned),
            destination: cwd.join(if output.is_some() { "output" } else { "tout" }),
            bytes: None,
        },
    ]);
    if !config.arguments_prepared {
        program.args.extend([
            cwd.join("input").into_os_string(),
            cwd.join(if output.is_some() { "output" } else { "tout" })
                .into_os_string(),
            cwd.join("answer").into_os_string(),
        ]);
        if profile == r::JudgeProfile::Testlib {
            program
                .args
                .extend([cwd.join("report").into_os_string(), "-appes".into()]);
        }
    }
    if output.is_some() {
        program.stdin = s::StdinSpec::Null;
    }
    let owner = config.owner.clone();
    let budget = config.budget.clone();
    let worker_cancel = cancel.clone();
    #[cfg(test)]
    let staging_cancel = config.staging_cancel.as_ref().and_then(|(role, gate)| {
        (*role
            == if output.is_some() {
                Role::Checker
            } else {
                Role::I
            })
        .then(|| gate.clone())
    });
    let mut scratch = judge_files::Scratch::new(owner);
    if let Some(tracking) = &config.tracking {
        tracking.lock().unwrap_or_else(|e| e.into_inner()).scratch
            [if output.is_some() { 2 } else { 1 }] = scratch.release();
    }
    #[cfg(test)]
    {
        scratch.staging_cancel = staging_cancel;
    }
    creator
        .prepare(cancel, move || {
            std::fs::create_dir_all(&cwd).map_err(s::NotStarted::Setup)?;
            // A report must never be inherited from a previous run.
            if std::fs::symlink_metadata(cwd.join("report")).is_ok() {
                return Err(s::NotStarted::Setup(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "judge report already exists",
                )));
            }
            scratch
                .stage(&files, &budget, Some(&worker_cancel))
                .map_err(|error| staging_error(error, &worker_cancel))?;
            Ok(scratch)
        })
        .await?
}

fn staging_error(error: io::Error, cancel: &s::CancelToken) -> s::NotStarted {
    if error.kind() == io::ErrorKind::Interrupted && cancel.is_cancelled() {
        s::NotStarted::CancelledBeforeStart
    } else {
        s::NotStarted::Setup(error)
    }
}

#[derive(Clone, Debug)]
struct ReadJudge {
    directory: PathBuf,
    evidence: Option<Box<JudgeEvidence>>,
    tout: Option<PathBuf>,
    invalid: Option<r::JudgeReason>,
    extraction_failed: bool,
    kept: u64,
    cwd: bool,
}

async fn read_judge(
    creator: &s::Creator,
    config: &SessionJudging,
    directory: PathBuf,
    scratch: Option<judge_files::Scratch>,
    eligible: bool,
    profile: r::JudgeProfile,
    role: Role,
) -> ReadJudge {
    let fallback = ReadJudge {
        directory: directory.clone(),
        evidence: None,
        tout: None,
        invalid: None,
        extraction_failed: eligible && (role == Role::I || profile == r::JudgeProfile::Testlib),
        kept: 0,
        cwd: false,
    };
    let owner = config.owner.clone();
    let request = judge_files::ReportRequest {
        directory: directory.clone(),
        budget: config.budget.clone(),
        scoring: config.scoring,
        policies: [s::Exceed::Kill; 2],
        retained: scratch
            .as_ref()
            .map(judge_files::Scratch::extracted_counter),
    };
    let walking = config.walker.extraction().await;
    let finish_cancel = s::CancelToken::new();
    let work = creator.prepare(&finish_cancel, move || {
        let _walking = walking;
        let _owner = owner;
        let mut result = ReadJudge {
            directory,
            evidence: None,
            tout: None,
            invalid: None,
            extraction_failed: false,
            kept: 0,
            cwd: true,
        };
        if eligible {
            if role == Role::I {
                match request.extract_tout() {
                    Ok(path) => result.tout = Some(path),
                    Err(judge_files::ToutError::Invalid(reason)) => result.invalid = Some(reason),
                    Err(judge_files::ToutError::Extraction) => result.extraction_failed = true,
                }
            }
            #[cfg(feature = "storage-test-hooks")]
            if role == Role::Checker
                && crate::storage::crash::judge_fault("checker_report_write").is_err()
            {
                result.extraction_failed = true;
            }
            if profile == r::JudgeProfile::Testlib
                && result.invalid.is_none()
                && !result.extraction_failed
            {
                let evidence = request.extract();
                result.extraction_failed = matches!(evidence.read, r::JudgeRead::Io { .. });
                result.evidence = Some(evidence);
            }
        }
        let mut scratch = scratch;
        result.kept = scratch.as_mut().map_or(0, judge_files::Scratch::clear);
        result
    });
    match tokio::time::timeout(Duration::from_secs(5), work).await {
        Ok(Ok(result)) => result,
        _ => fallback,
    }
}

fn before_read(
    record: &SessionRecord,
    role: Role,
    profile: r::JudgeProfile,
    root: &s::RootOutcome,
) -> Option<ValidationResult> {
    if record.events().iter().any(|e| matches!(e.fact, Fact::RootExited { role: r, provenance: Provenance::Stopped(_), .. } | Fact::RootExited { role: r, memory_limit: true, .. } | Fact::RootExited { role: r, cpu_limit: Some(_), .. } if r == role)) || crash(root.status, profile) {
        return Some(ValidationResult::NotRead);
    }
    match root.termination.cleanup {
        s::Cleanup::Incomplete { .. } => Some(ValidationResult::NotRead),
        s::Cleanup::Unverified { .. } => Some(ValidationResult::Unverified),
        s::Cleanup::Confirmed => None,
        s::Cleanup::Released => unreachable!("connected judges never release containment"),
    }
}
fn crash(status: s::Termination, profile: r::JudgeProfile) -> bool {
    match status {
        s::Termination::Exited { code } => {
            profile == r::JudgeProfile::Simple && code != 0 && code != 1
        }
        _ => true,
    }
}
fn validation(
    root: &s::RootOutcome,
    profile: r::JudgeProfile,
    read: &ReadJudge,
    scoring: r::Scoring,
) -> ValidationResult {
    if read.extraction_failed {
        return ValidationResult::NotRead;
    }
    if let Some(reason) = read.invalid {
        return ValidationResult::Failed {
            class: r::JudgeFailClass::ArtefactInvalid,
            reason,
        };
    }
    let class = match root.status {
        s::Termination::Exited { code: 0 } => r::RunClass::ExitedZero,
        s::Termination::Exited { code } => r::RunClass::NonzeroExit { code },
        _ => unreachable!("crashes handled before reading"),
    };
    let input = r::JudgeInput {
        execution: r::ExecutionResult {
            coverage: r::Coverage::Started,
            class: Some(class),
            invariant: None,
        },
        profile,
        cleanup_unverified: false,
        read: read
            .evidence
            .as_ref()
            .map_or(r::JudgeRead::Invalid(r::JudgeReason::ReportMissing), |e| {
                e.read.clone()
            }),
    };
    match judging::own_result(&input, scoring).expect("validated judge execution") {
        r::JudgeResult::Passed => ValidationResult::Ok(AuthorityResult::Passed),
        r::JudgeResult::Rejected { fail } => {
            ValidationResult::Ok(AuthorityResult::Failed { kind: fail })
        }
        r::JudgeResult::Scored { raw, scale } => {
            ValidationResult::Ok(AuthorityResult::Scored { raw, scale })
        }
        r::JudgeResult::JudgeFailed { class, reason } => ValidationResult::Failed { class, reason },
        _ => unreachable!("cleanup and extraction handled before profile validation"),
    }
}
fn emit_validation(
    record: &mut SessionRecord,
    role: Role,
    validation: ValidationResult,
    checking: Checking,
    extraction_failed: bool,
) {
    let authority = match &validation {
        ValidationResult::Ok(result)
            if (role == Role::Checker || checking == Checking::Interactor)
                && !matches!((role, result), (Role::I, AuthorityResult::Failed { .. })) =>
        {
            Some(result.clone())
        }
        _ => None,
    };
    let mut facts = vec![Fact::ValidationDone {
        role,
        outcome: validation,
    }];
    if extraction_failed {
        facts.push(Fact::Infrastructure {
            detail: InfrastructureDetail::new(
                InfrastructureKind::JudgeExtraction,
                "judge artefact extraction failed",
            ),
            suppressed: 0,
        });
    }
    record.wakeup(facts);
    if let Some(result) = authority {
        record.wakeup(vec![Fact::AuthorityComplete { result }]);
    }
}
fn extraction_infrastructure(record: &mut SessionRecord, kind: InfrastructureKind) {
    record.wakeup(vec![Fact::Infrastructure {
        detail: InfrastructureDetail::new(kind, "judge artefact extraction failed"),
        suppressed: 0,
    }]);
}
fn observe_cancel(record: &mut SessionRecord, cancel: &s::CancelToken) {
    if cancel.is_cancelled() {
        record.wakeup(vec![Fact::CancelRequested]);
    }
}
fn skip(record: &mut SessionRecord) {
    let reason = if record
        .events()
        .iter()
        .any(|e| matches!(e.fact, Fact::CancelRequested))
    {
        CheckerSkipReason::Cancelled
    } else {
        CheckerSkipReason::NotEligible
    };
    record.wakeup(vec![Fact::CheckerSkipped { reason }]);
}
fn checker_not_started(result: &mut JudgedSession, reason: s::NotStarted) {
    checker_failure(result, StartFailure::from_reason(&reason));
}
fn checker_failure(result: &mut JudgedSession, reason: StartFailure) {
    if reason.kind == StartFailureKind::CancelledBeforeStart {
        result.execution.record.wakeup(vec![Fact::CancelRequested]);
    }
    result.execution.record.wakeup(vec![Fact::NotStarted {
        role: Role::Checker,
        reason: reason.clone(),
    }]);
    result.checker = Some(RunRecord::NotStarted(reason));
}
fn pair_closed(record: &SessionRecord) -> bool {
    let events = record.events();
    [Role::S, Role::I].into_iter().all(|role| {
        events
            .iter()
            .any(|e| matches!(e.fact, Fact::NotStarted { role: r, .. } if r == role))
            || (events
                .iter()
                .any(|e| matches!(e.fact, Fact::CleanupResult { role: r, .. } if r == role))
                && (role == Role::S
                    || events
                        .iter()
                        .any(|e| matches!(e.fact, Fact::ValidationDone { role: Role::I, .. }))))
    })
}
fn checker_eligible(record: &SessionRecord, early_reader_close: bool) -> bool {
    let events = record.events();
    let i_passed = events.iter().any(|e| {
        matches!(
            e.fact,
            Fact::ValidationDone {
                role: Role::I,
                outcome: ValidationResult::Ok(AuthorityResult::Passed)
            }
        )
    });
    let i_exit = events
        .iter()
        .find(|e| matches!(e.fact, Fact::RootExited { role: Role::I, .. }))
        .map(|e| e.obs_seq);
    i_passed
        && pair_closed(record)
        && !events.iter().any(|e| match e.fact {
            Fact::Infrastructure { .. } | Fact::CancelRequested => true,
            Fact::RootExited {
                provenance: Provenance::Natural,
                memory_limit: true,
                ..
            }
            | Fact::RootExited {
                provenance: Provenance::Natural,
                cpu_limit: Some(_),
                ..
            } => true,
            Fact::StopRequested { cause, .. } => !matches!(cause, StopCause::Teardown(_)),
            Fact::RootExited {
                role: Role::S,
                status,
                provenance: Provenance::Natural,
                ..
            } => match status {
                s::Termination::Exited { code: 0 } => false,
                s::Termination::Signalled {
                    signal: libc::SIGPIPE,
                    ..
                } if early_reader_close && i_exit.is_some_and(|i| i < e.obs_seq) => false,
                _ => true,
            },
            _ => false,
        })
}
async fn finish_cwd(
    config: &SessionJudging,
    walking: &Arc<cwd::Walker>,
    role: Role,
    read: ReadJudge,
    notes: &mut Vec<(Role, r::RunNote)>,
    overflow: &mut Vec<(Role, u64)>,
    scratch_kept: &mut Vec<Role>,
) {
    if read.kept != 0 {
        scratch_kept.push(role);
    }
    if !read.cwd {
        notes.push((role, r::RunNote::CwdUnmeasuredTimeout));
        return;
    }
    let release = config.tracking.as_ref().map(|tracking| {
        let release = super::stress::RunRelease::default();
        tracking.lock().unwrap_or_else(|e| e.into_inner()).cwd[role as usize] = release.clone();
        release
    });
    match cwd::finish(
        config.owner.clone(),
        read.directory.join("cwd"),
        config.cwd_bytes,
        read.kept,
        s::CancelToken::new(),
        walking,
        release,
        None,
        #[cfg(feature = "storage-test-hooks")]
        None,
        #[cfg(feature = "storage-test-hooks")]
        0,
    )
    .await
    {
        Ok(Some(bytes)) => {
            overflow.push((role, bytes));
            notes.push((role, r::RunNote::CwdOverflow));
        }
        Err(note) => notes.push((role, note)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committed_staging_errors_keep_their_cause() {
        let cancel = s::CancelToken::new();
        assert!(matches!(
            staging_error(io::ErrorKind::Interrupted.into(), &cancel),
            s::NotStarted::Setup(_)
        ));
        cancel.cancel();
        // The worker may commit an Interrupted result before the waiter sees
        // cancellation; it must agree with the outer prepare cancellation.
        assert!(matches!(
            staging_error(io::ErrorKind::Interrupted.into(), &cancel),
            s::NotStarted::CancelledBeforeStart
        ));
        assert!(matches!(
            staging_error(io::ErrorKind::PermissionDenied.into(), &cancel),
            s::NotStarted::Setup(error) if error.kind() == io::ErrorKind::PermissionDenied
        ));
    }
}
