//! Leased, job-side staging followed by one locked no-clobber publication.
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::SystemTime;

use sha2::{Digest, Sha256};
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, Value, value};

use super::*;
use crate::jobs::ReadyExecutionJob;
use crate::jobs::engine::{
    ExecutionRecord, ExecutionReport, JobFuture, Role, WarningKind, WireWarning,
};
use crate::storage::budget::JobBudget;
use crate::storage::job::JobOwner;
use crate::storage::{self, Cleanup, Durability, ErrorKind, Record, WorkspaceLock};

const PROGRAM_CAP: u64 = 64 * 1024 * 1024;
const JOB_PROGRAM_CAP: u64 = 256 * 1024 * 1024;
const MANIFEST_CAP: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Binaries {
    All,
    Partial,
    #[default]
    None,
}
impl Binaries {
    pub fn token(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Partial => "partial",
            Self::None => "none",
        }
    }
}

#[derive(Debug)]
struct Program {
    role: &'static str,
    origin: &'static str,
    content: [u8; 32],
    build_digest: Option<[u8; 32]>,
    cache_key: Option<String>,
    root: Option<PathBuf>,
    files: Vec<(PathBuf, PathBuf)>, // absolute captured file, relative destination
}

#[derive(Debug)]
pub(crate) struct FailureSaver {
    workspace: PathBuf,
    problem: crate::exec::ProblemBinding,
    owner: JobOwner,
    budget: Arc<JobBudget>,
    job: String,
    sequence: (crate::storage::job::Epoch, u64),
    source: [u8; 32],
    judge: Option<[u8; 32]>,
    check_kind: &'static str,
    two_pass: bool,
    programs: Vec<Program>,
    pub(super) binaries_bytes: u64,
    pub(super) binaries: Binaries,
    iteration: Option<Box<SavingIteration>>,
    original_input: Option<(u64, String)>,
    warnings: Vec<WireWarning>,
    leftovers: Vec<PathBuf>,
}

#[derive(Debug)]
pub(super) struct SavingIteration {
    pub decision: BatchDecision,
    pub size: Option<u64>,
    pub candidate_verdict: Option<&'static str>,
    pub seed: u64,
    pub seeds: Option<crate::report::SessionSeeds>,
    pub interactor_result: Option<crate::report::JudgeResult>,
    pub start: u64,
    pub answer: bool,
    pub evidence: Vec<BatchRunEvidence>,
}

#[derive(Debug)]
pub(super) struct BestAttempt {
    pub iteration: SavingIteration,
    pub runs: Vec<RetirementRun>,
}

impl FailureSaver {
    pub(crate) fn prepare(ready: &ReadyExecutionJob<'_>) -> io::Result<Self> {
        let judging = ready.judging.as_ref().expect("stress roles");
        let target = ready.target.as_ref().expect("stress target");
        let copies = crate::storage::inputs::CapturedSource::from_target(target)
            .into_iter()
            .map(|file| {
                let relative: PathBuf = file.problem_path.components().iter().collect();
                let copy_path = relative
                    .components()
                    .fold(ready.dir.join("inputs").join("src"), |p, c| p.join(c));
                crate::storage::inputs::CapturedSourceCopy {
                    role: file.role,
                    problem_path: file.problem_path,
                    copy_path,
                    len: 0,
                    sha256: [0; 32],
                }
            })
            .collect::<Vec<_>>();
        let candidate = ready.planned_target.as_ref().expect("target plan");
        let pending = match candidate {
            crate::build::PlannedTarget::Build(pending) => Some(pending),
            crate::build::PlannedTarget::BuildFree(_) => None,
        };
        let mut programs = vec![Program {
            role: "candidate",
            origin: if pending.is_some() {
                "built"
            } else {
                "build_free"
            },
            content: storage::facts::fingerprint::captured_content_fingerprint(&copies)?,
            build_digest: None,
            cache_key: None,
            root: pending.map(|p| p.output_root().to_owned()),
            files: copies
                .iter()
                .map(|f| {
                    (
                        f.copy_path.clone(),
                        f.problem_path.components().iter().collect(),
                    )
                })
                .collect(),
        }];
        for role in &judging.roles {
            let prebuilt = matches!(
                role.captured.spec.input,
                crate::config::RoleInput::Prebuilt(_)
            );
            programs.push(Program {
                role: role.captured.role.wire_token(),
                origin: if prebuilt {
                    "prebuilt"
                } else if role.pending_build.is_some() {
                    "built"
                } else {
                    "build_free"
                },
                content: role.report.capture.content_sha256,
                build_digest: None,
                cache_key: None,
                root: role
                    .pending_build
                    .as_ref()
                    .map(|p| p.output_root().to_owned()),
                files: role
                    .captured
                    .files
                    .files()
                    .iter()
                    .filter(|f| !prebuilt || f.role == storage::inputs::SourceRole::Program)
                    .map(|f| {
                        (
                            f.copy_path.clone(),
                            f.problem_path.components().iter().collect(),
                        )
                    })
                    .collect(),
            });
        }
        Ok(Self {
            workspace: ready.workspace.clone(),
            problem: ready.problem.clone().expect("stress problem"),
            owner: ready.owner.clone(),
            budget: ready.budget.clone(),
            job: ready.id.to_string(),
            sequence: ready.sequence.clone(),
            source: judging.fingerprints.expect("stress fingerprints").0,
            judge: judging.judge_fingerprint,
            two_pass: judging.check.run_twice.is_some(),
            check_kind: if judging.check.interactive.is_some() {
                "interactive"
            } else if judging.check.checker.is_some() {
                "checker"
            } else {
                "compare"
            },
            programs,
            binaries_bytes: 0,
            binaries: Binaries::None,
            iteration: None,
            original_input: None,
            warnings: Vec::new(),
            leftovers: Vec::new(),
        })
    }

    pub(crate) fn builds(
        &mut self,
        executions: &[ExecutionReport],
        candidate: Option<&crate::jobs::engine::BuildReport>,
        roles: &[crate::report::RoleReport],
    ) {
        for program in &mut self.programs {
            if program.origin != "built" {
                continue;
            }
            let cache = if program.role == "candidate" {
                candidate.and_then(|build| build.cache.as_ref())
            } else {
                roles
                    .iter()
                    .find(|role| role.role.wire_token() == program.role)
                    .and_then(|role| role.build.as_ref())
                    .and_then(|build| build.cache.as_ref())
            };
            program.cache_key = cache
                .filter(|cache| cache.hit)
                .map(|cache| cache.key.clone());
            program.build_digest = if program.cache_key.is_some() {
                None
            } else {
                executions
                    .iter()
                    .find(|e| match e.plan.role {
                        Role::Build => program.role == "candidate",
                        Role::RoleBuild { role } => role.wire_token() == program.role,
                        _ => false,
                    })
                    .and_then(|e| e.spec.as_ref())
                    .and_then(|s| s.digest)
            };
        }
    }

    pub(super) fn iteration(&mut self, iteration: SavingIteration) {
        self.iteration = Some(Box::new(iteration));
        self.binaries = Binaries::None;
    }

    pub(super) fn warnings(&mut self) -> Vec<WireWarning> {
        self.iteration = None;
        std::mem::take(&mut self.warnings)
    }

    fn warning(&mut self, detail: &'static str) {
        self.warnings.push(WireWarning {
            kind: WarningKind::Durability {
                artefact: "failure",
                detail,
            },
            message: format!("saved failure: {detail}"),
        });
    }

    fn save(&mut self, runs: &[RetirementRun]) -> SaveOutcome {
        let iteration = self.iteration.take().expect("saving iteration");
        let id = FailureId {
            shrunk: false,
            epoch: self.sequence.0.clone(),
            sequence: self.sequence.1,
            iteration: runs
                .first()
                .expect("failing iteration has runs")
                .id
                .iteration,
        };
        #[cfg(feature = "storage-test-hooks")]
        storage::crash::stress_trace(format_args!("attempt {}", id.iteration));
        let parent = self.owner.directory().join("failures");
        let staged = parent.join(id.to_string());
        let mut retained = 0;
        let mut programs_bytes = 0;
        let result = (|| {
            storage::checked_path(self.owner.directory(), &parent, false)
                .map_err(|_| NotSavedReason::Io)?;
            fs::create_dir_all(&parent).map_err(|_| NotSavedReason::Io)?;
            fs::create_dir(&staged).map_err(|_| NotSavedReason::Io)?;
            self.stage(
                &staged,
                &id,
                &iteration,
                runs,
                &mut retained,
                &mut programs_bytes,
                None,
            )
        })();
        if let Err(reason) = result {
            if removed(self.owner.directory(), &staged) {
                self.budget
                    .release_retained(retained)
                    .expect("staging accounting");
            } else {
                self.leftovers
                    .push(PathBuf::from("failures").join(id.to_string()));
            }
            return SaveOutcome::NotSaved(reason);
        }
        self.binaries_bytes += programs_bytes;
        storage::crash::point("stress.failure_staged");
        storage::crash::barrier("stress.promote");
        let outcome = self.publish(&staged, &id);
        if outcome == SaveOutcome::Promoted {
            self.budget
                .release_retained(retained)
                .expect("promoted accounting");
        }
        outcome
    }

    /// Copy the completed best attempt, preserving its staged evidence even if
    /// staging or publication fails. Programs consume the same per-job cap.
    pub(super) fn child(
        &mut self,
        report: &mut ShrinkReport,
        iteration: &SavingIteration,
        runs: &[RetirementRun],
    ) {
        let mut id = report.original.clone();
        id.shrunk = true;
        let parent = self.owner.directory().join("failures");
        let staged = parent.join(id.to_string());
        let mut retained = 0;
        let mut programs_bytes = 0;
        let mut created = false;
        let result = (|| {
            storage::checked_path(self.owner.directory(), &parent, false)
                .map_err(|_| NotSavedReason::Io)?;
            fs::create_dir(&staged).map_err(|_| NotSavedReason::Io)?;
            created = true;
            self.stage(
                &staged,
                &id,
                iteration,
                runs,
                &mut retained,
                &mut programs_bytes,
                Some(report),
            )
        })();
        if let Err(reason) = result {
            if !created || removed(self.owner.directory(), &staged) {
                self.budget
                    .release_retained(retained)
                    .expect("child staging accounting");
            } else {
                self.leftovers
                    .push(PathBuf::from("failures").join(id.to_string()));
            }
            report.publication = SaveOutcome::NotSaved(reason);
            return;
        }
        self.binaries_bytes += programs_bytes;
        report.publication_path = PathBuf::from("failures").join(id.to_string());
        report.publication_binaries = self.binaries;
        storage::crash::point("stress.failure_staged");
        storage::crash::barrier("stress.promote");
        report.publication = self.publish(&staged, &id);
        if report.publication == SaveOutcome::Promoted {
            self.budget
                .release_retained(retained)
                .expect("child publication accounting");
            report.publication_path = report.original_path.with_file_name(id.to_string());
        }
    }

    fn publish(&mut self, staged: &Path, id: &FailureId) -> SaveOutcome {
        let lock = match WorkspaceLock::new(&self.workspace) {
            Ok(lock) => lock,
            Err(_) => return SaveOutcome::Staged(NotPromotedReason::Io),
        };
        let options = storage::LockOptions::default();
        #[cfg(feature = "storage-test-hooks")]
        let options = {
            let mut options = options;
            options.test_hooks.fail_publish_disk_full = fault("publish");
            options.test_hooks.force_cross_filesystem = fault("cross_filesystem");
            options.test_hooks.force_directory_unsupported = fault("unsupported");
            options.test_hooks.post_commit_sync_failure = fault("uncertain");
            options
        };
        let guard = match lock.acquire_with_options("stress.promote", options) {
            Ok(guard) => guard,
            Err(e) => {
                return SaveOutcome::Staged(match e.kind {
                    ErrorKind::Busy { .. } => NotPromotedReason::LockBusy,
                    _ => NotPromotedReason::Io,
                });
            }
        };
        if guard.recovery_warning().is_some() {
            self.warning("cleanup_pending");
        }
        let problem_file = self.problem.dir.join("problem.toml");
        let valid = guard.check_path(&problem_file).is_ok()
            && matches!(storage::read_user_record(&problem_file, 1, crate::selection::problem_identity),
                Record::Valid(identity) if identity == self.problem.id);
        if !valid {
            return SaveOutcome::Staged(NotPromotedReason::ProblemChanged);
        }
        let stress = self.problem.dir.join("stress");
        let failures = stress.join("failures");
        for path in [&stress, &failures] {
            match fs::symlink_metadata(path) {
                Ok(metadata) if !metadata.is_dir() || storage::is_link(&metadata) => {
                    return SaveOutcome::Staged(NotPromotedReason::PathBlocked);
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(_) => return SaveOutcome::Staged(NotPromotedReason::Io),
            }
        }
        if let Err(e) = guard.create_dir_all(&failures) {
            return SaveOutcome::Staged(match e.kind {
                ErrorKind::LinkInPath { .. } | ErrorKind::InvalidPath { .. } => {
                    NotPromotedReason::PathBlocked
                }
                _ => NotPromotedReason::Io,
            });
        }
        storage::crash::point("stress.failure_parents");
        match storage::publish_failure_noclobber(
            &guard,
            &self.owner,
            staged,
            &failures.join(id.to_string()),
        ) {
            Ok(publication) => {
                storage::crash::point("stress.failure_published");
                if matches!(publication.durability, Durability::Uncertain(_)) {
                    self.warning("uncertain");
                }
                if matches!(publication.cleanup, Cleanup::Pending(_)) {
                    self.warning("cleanup_pending");
                }
                SaveOutcome::Promoted
            }
            Err(e) => SaveOutcome::Staged(match e.kind {
                ErrorKind::Exists { .. } => NotPromotedReason::Exists,
                ErrorKind::CrossFilesystem { .. } => NotPromotedReason::CrossFilesystem,
                ErrorKind::Unsupported { .. } => NotPromotedReason::Unsupported,
                ErrorKind::LinkInPath { .. } | ErrorKind::InvalidPath { .. } => {
                    NotPromotedReason::PathBlocked
                }
                _ => NotPromotedReason::Io,
            }),
        }
    }

    #[allow(clippy::too_many_arguments)] // One staging transaction and its accounting totals.
    fn stage(
        &mut self,
        staged: &Path,
        id: &FailureId,
        iteration: &SavingIteration,
        runs: &[RetirementRun],
        retained: &mut u64,
        programs_bytes: &mut u64,
        child: Option<&ShrinkReport>,
    ) -> Result<(), NotSavedReason> {
        let mut doc = DocumentMut::new();
        doc["schema"] = value(1);
        for (key, text) in [
            ("id", id.to_string()),
            ("problem", self.problem.id.clone()),
            ("job", self.job.clone()),
            (
                "created_at",
                crate::report::wire::timestamp(SystemTime::now())
                    .map_err(|_| NotSavedReason::Io)?,
            ),
            ("cpf_version", env!("CARGO_PKG_VERSION").to_owned()),
            ("os", std::env::consts::OS.to_owned()),
            ("arch", std::env::consts::ARCH.to_owned()),
            (
                "shape",
                if self.two_pass {
                    "run_twice"
                } else if self.check_kind == "interactive" {
                    "interactive"
                } else {
                    "batch"
                }
                .to_owned(),
            ),
            ("class", iteration.decision.class.token().to_owned()),
            (
                "role",
                iteration
                    .decision
                    .role
                    .expect("failing role")
                    .token()
                    .to_owned(),
            ),
            ("reason", iteration.decision.reason.to_owned()),
            ("iteration", id.iteration.to_string()),
            ("start_seed", iteration.start.to_string()),
            ("check_kind", self.check_kind.to_owned()),
            ("source", hex(&self.source)),
        ] {
            doc[key] = value(text);
        }
        if let Some(size) = iteration.size {
            doc["size"] = value(size.to_string());
        }
        if let Some(verdict) = iteration.candidate_verdict {
            doc["candidate_verdict"] = value(verdict);
        }
        if let Some(shrink) = child {
            let (bytes, digest) = self.original_input.as_ref().ok_or(NotSavedReason::Io)?;
            let mut from = Table::new();
            from["id"] = value(shrink.original.to_string());
            from["seed"] = value(shrink.from.seed.to_string());
            from["size"] = value(shrink.from.size.to_string());
            from["input_bytes"] = value(bytes.to_string());
            from["input_sha256"] = value(digest.clone());
            doc["shrunk_from"] = Item::Table(from);
            let mut summary = Table::new();
            summary["attempt"] = value(shrink.best_attempt.ok_or(NotSavedReason::Io)?.to_string());
            summary["attempts"] = value(shrink.attempts.to_string());
            summary["stop"] = value(shrink.stop);
            summary["elapsed_us"] = value(
                u64::try_from(shrink.elapsed.as_micros())
                    .map_err(|_| NotSavedReason::Io)?
                    .to_string(),
            );
            doc["shrink"] = Item::Table(summary);
        }
        if let Some(result) = &iteration.interactor_result {
            doc["interactor_result"] =
                value(serde_json::to_string(result).map_err(|_| NotSavedReason::Io)?);
        }
        if let Some(judge) = self.judge {
            doc["judge"] = value(hex(&judge));
        }
        if iteration.answer {
            doc["answer"] = value(if self.two_pass {
                "out/brute_run2"
            } else {
                "out/brute"
            });
        }
        doc["seeds"]["generator"] = value(iteration.seed.to_string());
        if let Some(seeds) = &iteration.seeds {
            for (key, seed) in [
                ("interactor", seeds.interactor),
                ("solution", seeds.solution),
            ] {
                if let crate::report::SessionSeed::Env { value: seed }
                | crate::report::SessionSeed::Argv { value: seed } = seed
                {
                    doc["seeds"][key] = value(seed.to_string());
                }
            }
        }
        let mut run_tables = ArrayOfTables::new();
        for run in runs {
            let mut table = Table::new();
            table["role"] = value(run.id.role.token());
            table["stage"] = value(run.id.role.stage_token());
            if let Some(pass) = run.id.role.pass() {
                table["pass"] = value(i64::from(pass));
            }
            let mut argv = Array::new();
            if let Some(encoded) = &run.encoded_spec {
                let spec: serde_json::Value =
                    serde_json::from_slice(encoded).map_err(|_| NotSavedReason::Io)?;
                argv.push(native(&spec["program"])?);
                for arg in spec["args"].as_array().ok_or(NotSavedReason::Io)? {
                    argv.push(native(arg)?);
                }
            }
            #[cfg(feature = "storage-test-hooks")]
            if fault("huge_argv") {
                let mut arg = InlineTable::new();
                arg.insert("utf8", Value::from("x".repeat(MANIFEST_CAP)));
                argv.push(Value::InlineTable(arg));
            }
            table["argv"] = value(argv);
            table["spec_sha256"] = value(hex(&run.digest.ok_or(NotSavedReason::Io)?));
            let evidence = iteration
                .evidence
                .iter()
                .find(|e| e.role == run.id.role)
                .ok_or(NotSavedReason::Io)?;
            table["class"] = value(evidence.class.wire_token());
            run_tables.push(table);
        }
        doc["run"] = Item::ArrayOfTables(run_tables);
        let mut files = Vec::new();
        for run in runs {
            let ExecutionRecord::Started(root) = run.record.as_ref() else {
                continue;
            };
            for (capture, name) in [
                (
                    root.stdout.as_ref(),
                    match run.id.role {
                        BatchRole::Generator => Some("input".to_owned()),
                        BatchRole::Brute | BatchRole::Candidate
                            if self.check_kind != "interactive" =>
                        {
                            Some(format!("out/{}", run.id.role.token()))
                        }
                        _ if self.two_pass => Some(format!("out/{}", run.id.role.token())),
                        _ => None,
                    },
                ),
                (
                    root.stderr.as_ref(),
                    Some(format!("err/{}", run.id.role.token())),
                ),
            ] {
                if let (Some(source), Some(name)) = (capture.and_then(|c| c.sink.as_ref()), name) {
                    let bytes =
                        self.stage_payload(source, staged, &name, child.is_some(), retained)?;
                    *retained += bytes;
                    if child.is_none() {
                        run.retained_bytes.fetch_sub(bytes, Ordering::AcqRel);
                        run.release.moved(bytes).map_err(|_| NotSavedReason::Io)?;
                    }
                    files.push((name, None));
                }
            }
            for artifact in ["report", "tout"] {
                let source = run
                    .id
                    .directory(self.owner.directory())
                    .join("judge")
                    .join(artifact);
                if source.try_exists().map_err(|_| NotSavedReason::Io)? {
                    let name = format!("judge/{}/{artifact}", run.id.role.token());
                    let bytes =
                        self.stage_payload(&source, staged, &name, child.is_some(), retained)?;
                    *retained += bytes;
                    if child.is_none() {
                        run.staging_release
                            .moved(bytes)
                            .map_err(|_| NotSavedReason::Io)?;
                    }
                    files.push((name, None));
                }
            }
            if matches!(
                run.id.role,
                BatchRole::BruteInteractor | BatchRole::CandidateInteractor
            ) {
                let source = run.id.directory(self.owner.directory()).join("transcript");
                if source.try_exists().map_err(|_| NotSavedReason::Io)? {
                    let side = if run.id.role == BatchRole::BruteInteractor {
                        "brute"
                    } else {
                        "candidate"
                    };
                    for entry in fs::read_dir(source).map_err(|_| NotSavedReason::Io)? {
                        let entry = entry.map_err(|_| NotSavedReason::Io)?;
                        let name = entry
                            .file_name()
                            .into_string()
                            .map_err(|_| NotSavedReason::Io)?;
                        let name = format!("transcript/{side}/{name}");
                        let bytes = self.stage_payload(
                            &entry.path(),
                            staged,
                            &name,
                            child.is_some(),
                            retained,
                        )?;
                        *retained += bytes;
                        if child.is_none() {
                            run.auxiliary
                                .last()
                                .ok_or(NotSavedReason::Io)?
                                .moved(bytes)
                                .map_err(|_| NotSavedReason::Io)?;
                        }
                        files.push((name, None));
                    }
                }
            }
        }
        let mut builds = ArrayOfTables::new();
        let mut preserved = 0;
        for program in &self.programs {
            let mut table = Table::new();
            table["role"] = value(program.role);
            table["origin"] = value(program.origin);
            table["content_sha256"] = value(hex(&program.content));
            if program.origin == "built" {
                match (&program.build_digest, &program.cache_key) {
                    (Some(digest), None) => table["spec_sha256"] = value(hex(digest)),
                    (None, Some(key)) => table["cache_key"] = value(key.clone()),
                    _ => return Err(NotSavedReason::Io),
                }
            }
            let destination = staged.join("bin").join(program.role);
            let before = *retained;
            let result = self.copy_program(program, &destination, retained, *programs_bytes);
            match result {
                Ok(names) => {
                    *programs_bytes += *retained - before;
                    preserved += 1;
                    table["program"] = value(format!("bin/{}", program.role));
                    files.extend(names.into_iter().map(|(name, bytes, digest)| {
                        (
                            format!("bin/{}/{name}", program.role),
                            Some((bytes, digest)),
                        )
                    }));
                }
                Err(reason) => {
                    if !removed(self.owner.directory(), &destination) {
                        return Err(NotSavedReason::Io);
                    }
                    self.budget
                        .release_retained(*retained - before)
                        .expect("omitted program accounting");
                    *retained = before;
                    table["omitted"] = value(reason);
                }
            }
            builds.push(table);
        }
        self.binaries = if preserved == self.programs.len() {
            Binaries::All
        } else if preserved == 0 {
            Binaries::None
        } else {
            Binaries::Partial
        };
        doc["build"] = Item::ArrayOfTables(builds);
        files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        if files.len() > 4096 {
            return Err(NotSavedReason::Io);
        }
        let mut file_tables = ArrayOfTables::new();
        for (name, recorded) in files {
            let (bytes, sha256) = match recorded {
                Some(recorded) => recorded,
                None => hash_file(&joined(staged, &name)).map_err(|_| NotSavedReason::Io)?,
            };
            let mut table = Table::new();
            if name == "input" && child.is_none() {
                self.original_input = Some((bytes, sha256.clone()));
            }
            table["path"] = value(name);
            table["bytes"] = value(bytes.to_string());
            table["sha256"] = value(sha256);
            file_tables.push(table);
        }
        doc["file"] = Item::ArrayOfTables(file_tables);
        let bytes = doc.to_string().into_bytes();
        if bytes.len() > MANIFEST_CAP {
            return Err(NotSavedReason::ManifestTooLarge);
        }
        if child.is_some() {
            crate::storage::stress_failures::validate(&doc, id, &self.problem.id)
                .map_err(|_| NotSavedReason::Io)?;
        }
        let mut reservation = self
            .budget
            .reserve(bytes.len() as u64)
            .map_err(|_| NotSavedReason::RetentionBudget)?;
        let path = staged.join("failure.toml");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| NotSavedReason::Io)?;
        let mut length = 0;
        let result = write_manifest(&mut file, &bytes, &mut length);
        reservation.commit(length).expect("manifest reservation");
        *retained += length;
        result.map_err(|_| NotSavedReason::Io)?;
        storage::sync_owned_tree(self.owner.directory(), staged).map_err(|_| NotSavedReason::Io)?;
        Ok(())
    }

    fn stage_payload(
        &self,
        source: &Path,
        staged: &Path,
        name: &str,
        copying: bool,
        retained: &mut u64,
    ) -> Result<u64, NotSavedReason> {
        if !copying {
            return move_file(self.owner.directory(), source, staged, name);
        }
        storage::checked_path(self.owner.directory(), source, false)
            .map_err(|_| NotSavedReason::Io)?;
        let mut input = crate::storage::stress_failures::open_regular(source)
            .map_err(|_| NotSavedReason::Io)?;
        let length = input.metadata().map_err(|_| NotSavedReason::Io)?.len();
        let mut reservation = self
            .budget
            .reserve(length)
            .map_err(|_| NotSavedReason::RetentionBudget)?;
        let destination = joined(staged, name);
        fs::create_dir_all(destination.parent().expect("payload parent"))
            .map_err(|_| NotSavedReason::Io)?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&destination)
            .map_err(|_| NotSavedReason::Io)?;
        let mut actual = 0;
        let result = copy_hashed(&mut input, &mut output, length, &mut actual)
            .and_then(|_| output.sync_all());
        // Failed copies are removed before their reservation is released.
        if result.is_err() {
            drop(output);
            if fs::remove_file(&destination).is_err() {
                reservation
                    .commit(actual)
                    .expect("partial child payload accounting");
                *retained += actual;
            }
            return Err(NotSavedReason::Io);
        }
        reservation
            .commit(actual)
            .expect("child payload accounting");
        Ok(actual)
    }

    fn copy_program(
        &self,
        program: &Program,
        destination: &Path,
        retained: &mut u64,
        staged_bytes: u64,
    ) -> Result<Vec<(String, u64, String)>, &'static str> {
        let files = match &program.root {
            Some(root) => list_files(root).map_err(|_| "io")?,
            None => program.files.clone(),
        };
        // The caps are decided on these lengths; a file whose opened length
        // differs below changed since the scan and is not copied.
        let mut total = 0u64;
        let mut scanned = Vec::with_capacity(files.len());
        for (source, _) in &files {
            storage::checked_path(self.owner.directory(), source, false).map_err(|_| "io")?;
            let metadata = fs::symlink_metadata(source).map_err(|_| "io")?;
            if !metadata.is_file() {
                return Err("io");
            }
            total = total.checked_add(metadata.len()).ok_or("too_large")?;
            scanned.push(metadata.len());
        }
        if total > PROGRAM_CAP {
            return Err("too_large");
        }
        if self.binaries_bytes + staged_bytes + total > JOB_PROGRAM_CAP {
            return Err("job_cap");
        }
        fs::create_dir_all(destination).map_err(|_| "io")?;
        let mut names = Vec::new();
        let mut keys = std::collections::HashSet::new();
        for ((source, relative), scanned) in files.into_iter().zip(scanned) {
            let name = portable(&relative).map_err(|_| "io")?;
            if !keys.insert(crate::names::collision_key(&name)) {
                return Err("io");
            }
            let dest = joined(destination, &name);
            let mut input = crate::tests_store::open_regular(&source).map_err(|_| "io")?;
            let length = input.metadata().map_err(|_| "io")?.len();
            if length != scanned {
                return Err("io");
            }
            let mut reservation = self
                .budget
                .reserve(length)
                .map_err(|_| "retention_budget")?;
            fs::create_dir_all(dest.parent().expect("program parent")).map_err(|_| "io")?;
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&dest)
                .map_err(|_| "io")?;
            let mut actual = 0;
            let result =
                copy_hashed(&mut input, &mut output, length, &mut actual).and_then(|digest| {
                    output.set_permissions(input.metadata()?.permissions())?;
                    output.sync_all()?;
                    Ok(digest)
                });
            reservation.commit(actual).expect("program reservation");
            *retained += actual;
            let digest = result.map_err(|_| "io")?;
            names.push((name, actual, digest));
        }
        Ok(names)
    }
}

impl RetirementHooks for FailureSaver {
    fn promote<'a>(&'a mut self, runs: &'a [RetirementRun]) -> JobFuture<'a, SaveOutcome> {
        Box::pin(async move { self.save(runs) })
    }
    fn take_cleanup_failures(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.leftovers)
    }
}

fn removed(root: &Path, path: &Path) -> bool {
    if matches!(fs::symlink_metadata(path), Err(e) if e.kind() == io::ErrorKind::NotFound) {
        return true;
    }
    storage::remove_owned_tree(root, path)
        .is_ok_and(|r| r.errors.is_empty() && r.skipped.is_empty())
}
fn joined(root: &Path, name: &str) -> PathBuf {
    name.split('/').fold(root.to_owned(), |p, c| p.join(c))
}
fn move_file(root: &Path, source: &Path, staged: &Path, name: &str) -> Result<u64, NotSavedReason> {
    storage::checked_path(root, source, false).map_err(|_| NotSavedReason::Io)?;
    #[cfg(feature = "storage-test-hooks")]
    if name == "out/candidate" {
        stage_fault().map_err(|_| NotSavedReason::Io)?;
    }
    let metadata = fs::symlink_metadata(source).map_err(|_| NotSavedReason::Io)?;
    if !metadata.is_file() {
        return Err(NotSavedReason::Io);
    }
    let destination = joined(staged, name);
    fs::create_dir_all(destination.parent().expect("evidence parent"))
        .map_err(|_| NotSavedReason::Io)?;
    fs::rename(source, destination).map_err(|_| NotSavedReason::Io)?;
    Ok(metadata.len())
}
fn portable(path: &Path) -> io::Result<String> {
    let mut names = Vec::new();
    for component in path.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(io::Error::other("program path"));
        };
        crate::names::PortableComponent::from_os_str(name).map_err(io::Error::other)?;
        names.push(
            name.to_str()
                .ok_or_else(|| io::Error::other("program path encoding"))?,
        );
    }
    if names.is_empty() || names.len() > 14 {
        return Err(io::Error::other("program path depth"));
    }
    Ok(names.join("/"))
}
fn list_files(root: &Path) -> io::Result<Vec<(PathBuf, PathBuf)>> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .map_err(io::Error::other)?
                .to_owned();
            portable(&relative)?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                files.push((path, relative));
            } else {
                return Err(io::Error::other("program contains a link or special file"));
            }
            if files.len() + pending.len() > 4096 {
                return Err(io::Error::other("program file count"));
            }
        }
    }
    files.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(files)
}
fn native(v: &serde_json::Value) -> Result<Value, NotSavedReason> {
    let mut table = InlineTable::new();
    for key in ["utf8", "bytes_b64"] {
        if let Some(text) = v[key].as_str() {
            table.insert(key, Value::from(text));
            return Ok(Value::InlineTable(table));
        }
    }
    Err(NotSavedReason::Io)
}
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(text, "{byte:02x}").expect("String formatting");
    }
    text
}
fn hash_file(path: &Path) -> io::Result<(u64, String)> {
    let mut file =
        crate::tests_store::open_regular(path).map_err(|e| io::Error::other(e.to_string()))?;
    let mut hash = Sha256::new();
    let mut bytes = 0;
    let mut buffer = Box::new([0; 64 * 1024]);
    loop {
        let n = file.read(buffer.as_mut())?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        bytes += n as u64;
    }
    Ok((bytes, hex(&hash.finalize())))
}
#[cfg(feature = "storage-test-hooks")]
fn fault(name: &str) -> bool {
    std::env::var("CPF_STORAGE_STRESS_FAULT").is_ok_and(|v| v == name)
}

#[cfg(feature = "storage-test-hooks")]
fn stage_fault() -> io::Result<()> {
    if fault("stage") || fault("stage_eio") {
        #[cfg(unix)]
        let code = if fault("stage_eio") {
            libc::EIO
        } else {
            libc::ENOSPC
        };
        #[cfg(windows)]
        let code = windows_sys::Win32::Foundation::ERROR_DISK_FULL as i32;
        return Err(io::Error::from_raw_os_error(code));
    }
    Ok(())
}

fn copy_hashed(
    input: &mut impl Read,
    output: &mut impl Write,
    length: u64,
    written: &mut u64,
) -> io::Result<String> {
    let mut remaining = length;
    let mut hash = Sha256::new();
    let mut buffer = Box::new([0; 64 * 1024]);
    while remaining != 0 {
        let size = remaining.min(buffer.len() as u64) as usize;
        input.read_exact(&mut buffer[..size])?;
        let mut pending = &buffer[..size];
        while !pending.is_empty() {
            let n = output.write(pending)?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            hash.update(&pending[..n]);
            *written += n as u64;
            pending = &pending[n..];
        }
        remaining -= size as u64;
    }
    Ok(hex(&hash.finalize()))
}

fn write_manifest(file: &mut fs::File, bytes: &[u8], written: &mut u64) -> io::Result<()> {
    let mut pending = bytes;
    while !pending.is_empty() {
        let n = file.write(pending)?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        *written += n as u64;
        pending = &pending[n..];
    }
    file.sync_all()
}
