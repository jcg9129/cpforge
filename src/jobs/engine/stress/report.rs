//! Fixed-size aggregates; no history of passing iterations survives retirement.
use super::*;
use crate::jobs::engine::warnings::push as push_warning;
use crate::jobs::engine::{ExecutionRecord, ExecutionReport};
use crate::report::{self as r, JobVerdict};
use crate::storage::job::Epoch;

pub const STRESS_REPORT_BOUND: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FailureId {
    pub epoch: Epoch,
    pub sequence: u64,
    pub iteration: u64,
    pub shrunk: bool,
}
impl FailureId {
    pub fn parse(value: &str) -> Result<Self, &'static str> {
        let mut fields = value.split('-');
        if fields.next() != Some("f") {
            return Err("invalid failure id prefix");
        }
        let epoch = Epoch::parse(fields.next().ok_or("missing epoch")?)?;
        let number = |field: Option<&str>| {
            field
                .and_then(|v| {
                    (!v.is_empty()
                        && (v == "0" || !v.starts_with('0'))
                        && v.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| v.parse::<u64>().ok())
                    .flatten()
                })
                .ok_or("invalid failure id number")
        };
        let sequence = number(fields.next())?;
        let iteration = number(fields.next())?;
        let shrunk = match fields.next() {
            None => false,
            Some("s") if fields.next().is_none() => true,
            _ => return Err("extra failure id field"),
        };
        Ok(Self {
            epoch,
            sequence,
            iteration,
            shrunk,
        })
    }
}
impl std::fmt::Display for FailureId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "f-{}-{}-{}{}",
            self.epoch,
            self.sequence,
            self.iteration,
            if self.shrunk { "-s" } else { "" }
        )
    }
}

impl IterationClass {
    pub const ALL: [Self; 8] = [
        Self::Passed,
        Self::GeneratorFailure,
        Self::ValidatorFailure,
        Self::OracleFailure,
        Self::JudgeFailure,
        Self::CandidateFailure,
        Self::Infrastructure,
        Self::Cancelled,
    ];
    pub fn token(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::GeneratorFailure => "generator_failure",
            Self::ValidatorFailure => "validator_failure",
            Self::OracleFailure => "oracle_failure",
            Self::JudgeFailure => "judge_failure",
            Self::CandidateFailure => "candidate_failure",
            Self::Infrastructure => "infrastructure",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Clone, Debug)]
pub struct StressDiagnostic {
    pub iteration: u64,
    pub seed: u64,
    pub decision: BatchDecision,
    pub source: &'static str,
    pub text: r::JudgeText,
}
#[derive(Clone, Debug)]
pub struct ClassAggregate {
    pub first: (u64, u64),
    pub diagnostics: Vec<StressDiagnostic>,
    pub diagnostics_dropped: u32,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct RoleTiming {
    pub runs: u64,
    pub wall: Option<[u64; 3]>, // min/max/total microseconds
}
#[derive(Clone, Debug)]
pub struct FailureRef {
    pub id: FailureId,
    pub seed: u64,
    pub decision: BatchDecision,
    pub saved: SaveOutcome,
    pub binaries: Binaries,
    pub runs: Vec<(BatchRole, r::RunClass)>,
    pub records: Vec<SettledRun>,
}
#[derive(Clone, Debug)]
pub struct ReplayReport {
    pub of: String,
    pub requested: String,
    pub original_class: String,
    pub reproduced: bool,
    pub from_input: bool,
    pub binaries: bool,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct JudgeObservation {
    pub iteration: String,
    pub role: String,
    pub over_judge: Vec<crate::judge_limits::OverJudge>,
}

#[derive(Clone, Debug)]
pub struct StressReport {
    pub over_judge: Vec<JudgeObservation>,
    pub over_judge_runs: u64,
    pub over_judge_dropped: u64,
    pub judge_memory_measured: Option<bool>,
    pub shrink: Option<ShrinkReport>,
    pub replay: Option<ReplayReport>,
    pub schedule: Schedule,
    pub interactive: bool,
    pub two_pass: bool,
    pub stop: Stop,
    pub counters: StressCounters,
    pub binaries_bytes: u64,
    pub classes: [Option<ClassAggregate>; 8],
    pub timing: [RoleTiming; ROLE_SLOTS],
    pub failures: Vec<FailureRef>,
    pub cleanup_failed: CleanupFailure,
}
impl StressReport {
    pub(crate) fn new(schedule: Schedule) -> Self {
        Self {
            over_judge: Vec::new(),
            over_judge_runs: 0,
            over_judge_dropped: 0,
            judge_memory_measured: None,
            schedule,
            shrink: None,
            interactive: false,
            two_pass: false,
            replay: None,
            stop: Stop {
                reason: StopReason::Infrastructure,
                iteration: None,
            },
            counters: StressCounters::default(),
            binaries_bytes: 0,
            classes: Default::default(),
            timing: Default::default(),
            failures: Vec::new(),
            cleanup_failed: CleanupFailure::default(),
        }
    }
    pub(super) fn fold_run(
        &mut self,
        role: BatchRole,
        run: &ExecutionReport,
    ) -> Result<(), AdmissionError> {
        let Some(ExecutionRecord::Started(root)) = run.evidence.as_deref() else {
            return Ok(());
        };
        let timing = &mut self.timing[role.index()];
        timing.runs = timing.runs.checked_add(1).ok_or(AdmissionError::State)?;
        if let Some(wall) = root.timing.wall {
            let wall = u64::try_from(wall.as_micros()).map_err(|_| AdmissionError::State)?;
            timing.wall = Some(match timing.wall {
                None => [wall; 3],
                Some([min, max, total]) => [
                    min.min(wall),
                    max.max(wall),
                    total.checked_add(wall).ok_or(AdmissionError::State)?,
                ],
            });
        }
        Ok(())
    }
    pub(super) fn judge_observation(
        &mut self,
        policy: Option<&crate::config::judge_limits::Policy>,
        id: IterationRunId,
        run: &ExecutionReport,
    ) {
        if !matches!(
            id.role,
            BatchRole::Candidate | BatchRole::CandidateRun1 | BatchRole::CandidateRun2
        ) {
            return;
        }
        let Some(policy) = policy else {
            return;
        };
        let Some(ExecutionRecord::Started(root)) = run.evidence.as_deref() else {
            return;
        };
        let measured = crate::judge_limits::memory_measurement(&root.measurements).is_some();
        self.judge_memory_measured = Some(self.judge_memory_measured.unwrap_or(false) || measured);
        let over = crate::judge_limits::compare(
            policy,
            root.timing
                .wall
                .map_or(0, |w| w.as_micros().min(u128::from(u64::MAX)) as u64),
            &root.measurements,
        );
        if over.is_empty() {
            return;
        }
        self.over_judge_runs = self.over_judge_runs.saturating_add(1);
        if self.over_judge.len() < 16 {
            self.over_judge.push(JudgeObservation {
                iteration: id.iteration.to_string(),
                role: id.role.token().into(),
                over_judge: over,
            });
        } else {
            self.over_judge_dropped = self.over_judge_dropped.saturating_add(1);
        }
    }
    pub(super) fn fold(
        &mut self,
        k: u64,
        seed: u64,
        decision: BatchDecision,
        diagnostic: Option<(&'static str, r::JudgeText)>,
    ) {
        let aggregate =
            self.classes[decision.class.index()].get_or_insert_with(|| ClassAggregate {
                first: (k, seed),
                diagnostics: Vec::new(),
                diagnostics_dropped: 0,
            });
        if decision.class != IterationClass::Passed {
            if aggregate.diagnostics.len() < 16 {
                let (source, text) =
                    diagnostic.unwrap_or_else(|| ("none", r::JudgeText::new(&[], 1024)));
                let mut text = text;
                let head = r::JudgeText::new(&text.head, 1024).head;
                text.head = head;
                aggregate.diagnostics.push(StressDiagnostic {
                    iteration: k,
                    seed,
                    decision,
                    source,
                    text,
                });
            } else {
                aggregate.diagnostics_dropped = aggregate.diagnostics_dropped.saturating_add(1);
            }
        }
    }
    pub(super) fn finish_iteration(
        &mut self,
        id: FailureId,
        seed: u64,
        decision: BatchDecision,
        mut result: RetirementResult,
        evidence: &[BatchRunEvidence],
    ) {
        if self.replay.is_some() && decision.class.failing() {
            result.saved = Some(SaveOutcome::NotSaved(NotSavedReason::Replay));
        }
        if let Some(saved) = result.saved {
            self.failures.push(FailureRef {
                id,
                seed,
                decision,
                saved,
                binaries: Binaries::None,
                records: result.records,
                runs: evidence
                    .iter()
                    .map(|run| (run.role, run.class.clone()))
                    .collect(),
            });
        }
        self.cleanup_failed = result.cleanup_failed;
    }

    #[cfg(test)]
    pub(crate) fn result_lines(&self, elapsed: Duration) -> Vec<String> {
        self.result_lines_in(
            elapsed,
            std::path::Path::new(""),
            std::path::Path::new("problems/A"),
            std::path::Path::new(".cpforge/runs/job"),
        )
    }

    pub(crate) fn result_lines_in(
        &self,
        elapsed: Duration,
        workspace: &std::path::Path,
        problem: &std::path::Path,
        job: &std::path::Path,
    ) -> Vec<String> {
        use crate::human;
        let start = match self.schedule {
            Schedule::Search { start_seed, .. } => start_seed,
            Schedule::Replay { seed, .. } => seed,
        };
        if self.stop.reason == StopReason::BuildFailed {
            return Vec::new();
        }
        let mut lines = Vec::new();
        if self.over_judge_runs > 0 {
            lines.push(format!("{} over judge limits", self.over_judge_runs));
            for observation in &self.over_judge {
                for over in &observation.over_judge {
                    lines.push(crate::judge_limits::warning(
                        &format!("iteration {} {}", observation.iteration, observation.role),
                        over,
                    ));
                }
            }
            if self.over_judge_dropped > 0 {
                lines.push(format!(
                    "{} further judge warning runs omitted",
                    self.over_judge_dropped
                ));
            }
        }
        if self.failures.is_empty() {
            let count = self.counters.retired;
            if matches!(
                self.stop.reason,
                StopReason::Iterations | StopReason::TimeBudget | StopReason::Replay
            ) {
                if count == 0 {
                    lines.push(format!(
                        "no iterations ran ({})",
                        human::human(self.stop.reason.token())
                    ));
                } else {
                    let end = start.saturating_add(count - 1);
                    let noun = if count == 1 {
                        "iteration"
                    } else {
                        "iterations"
                    };
                    lines.push(format!(
                        "no failure in {count} {noun} (seeds {start}–{end}, {})",
                        human::duration(Some(elapsed.as_micros() as u64))
                    ));
                }
            } else {
                lines.push(format!(
                    "stress stopped: {} after {count} iterations",
                    human::human(self.stop.reason.token())
                ));
            }
        }
        for failure in &self.failures {
            let decision = failure.decision;
            let role = decision
                .role
                .map_or_else(|| "stress".into(), |r| human::human(r.token()));
            let run = failure
                .runs
                .iter()
                .find(|(r, _)| Some(*r) == decision.role)
                .map(|(_, c)| c);
            let comparison = decision.class == IterationClass::CandidateFailure
                && matches!(
                    decision.reason,
                    "token_mismatch"
                        | "line_mismatch"
                        | "byte_mismatch"
                        | "count_mismatch"
                        | "class_mismatch"
                        | "integer_mismatch"
                        | "tolerance"
                        | "ulp_excess"
                        | "score_below_threshold"
                        | "wrong_answer"
                        | "presentation_error"
                );
            let cause = if comparison {
                "wrong answer".into()
            } else {
                match run {
                    Some(r::RunClass::Signal { signal, .. }) => {
                        format!("{role}: {}", human::signal(*signal))
                    }
                    Some(r::RunClass::NonzeroExit { code }) => {
                        format!("{role} exited with code {code}")
                    }
                    _ => format!("{role}: {}", human::human(decision.reason)),
                }
            };
            lines.push(format!(
                "{cause} at iteration {}, seed {}",
                failure.id.iteration, failure.seed
            ));
            let shrink = self.shrink.as_ref().filter(|s| s.original == failure.id);
            let mut id = failure.id.clone();
            let (saved, path) = if let Some(shrink) = shrink {
                id.shrunk = shrink.best_attempt.is_some();
                lines.push(format!(
                    "  shrunk from size {} ({}) to size {} ({}) in {} attempts",
                    shrink.from.size,
                    human::size(shrink.from.bytes),
                    shrink.to.size,
                    human::size(shrink.to.bytes),
                    shrink.attempts
                ));
                let path = if matches!(shrink.publication, SaveOutcome::Staged(_)) {
                    job.join(&shrink.publication_path)
                } else {
                    shrink.publication_path.clone()
                };
                (shrink.publication, path)
            } else {
                (
                    failure.saved,
                    match failure.saved {
                        SaveOutcome::Promoted => {
                            problem.join("stress/failures").join(id.to_string())
                        }
                        _ => job.join("failures").join(id.to_string()),
                    },
                )
            };
            // A shrunk example has its own output; don't describe it using the original comparison.
            let preview = |name: &str| -> Option<String> {
                use std::io::Read;
                let file = crate::jobs::engine::judge_files::open_regular(
                    &workspace.join(&path).join(name),
                )
                .ok()?;
                let mut bytes = Vec::new();
                file.take(256).read_to_end(&mut bytes).ok()?;
                let text = String::from_utf8_lossy(&bytes);
                Some(text.lines().take(3).collect::<Vec<_>>().join(" / "))
            };
            let expected = if self.two_pass {
                "out/brute_run2"
            } else {
                "out/brute"
            };
            let actual = if self.two_pass {
                "out/candidate_run2"
            } else {
                "out/candidate"
            };
            if comparison && !self.interactive {
                if let (Some(expected), Some(actual)) = (preview(expected), preview(actual)) {
                    lines.push(format!("  expected: {expected}"));
                    lines.push(format!("  actual:   {actual}"));
                } else if let Some(diag) = self.classes[decision.class.index()]
                    .as_ref()
                    .and_then(|a| a.diagnostics.first())
                {
                    let text = String::from_utf8_lossy(&diag.text.head);
                    if !text.trim().is_empty() {
                        lines.push(format!("  {text}"));
                    }
                }
            } else if let Some(diag) = self.classes[decision.class.index()]
                .as_ref()
                .and_then(|a| a.diagnostics.first())
            {
                let text = String::from_utf8_lossy(&diag.text.head);
                if !text.trim().is_empty() {
                    lines.push(format!("  {text}"));
                }
            }
            match saved {
                SaveOutcome::Promoted => {
                    lines.push(format!("  input: {}", path.join("input").display()));
                    lines.push(format!("  replay: cpf stress --replay {id}"));
                    if decision.class == IterationClass::CandidateFailure && !self.interactive {
                        lines.push(format!("  keep it: cpf test add --from-stress {id}"));
                    }
                }
                SaveOutcome::Staged(reason) => lines.push(format!(
                    "  input saved in {} ({}); publication failed",
                    path.join("input").display(),
                    human::human(reason.token())
                )),
                SaveOutcome::NotSaved(reason) => lines.push(format!(
                    "  input not saved: {}",
                    human::human(reason.token())
                )),
            }
        }
        if let Some(replay) = &self.replay {
            lines.push(format!(
                "replay {}: {}",
                replay.requested,
                if replay.reproduced {
                    "reproduced"
                } else {
                    "not reproduced"
                }
            ));
        }
        if !self.cleanup_failed.paths.is_empty() {
            lines.push(format!(
                "stress cleanup: {} leftover paths",
                self.cleanup_failed.paths.len()
            ));
        }
        lines
    }

    /// Report §2.14, independent of exit-status arbitration and late intent.
    pub fn verdict(&self, build: JobVerdict, internal: bool) -> JobVerdict {
        let has = |class: IterationClass| self.counters.classes[class.index()] != 0;
        if internal || build == JobVerdict::InternalError {
            JobVerdict::InternalError
        } else if build == JobVerdict::Infrastructure
            || has(IterationClass::Infrastructure)
            || self.stop.reason == StopReason::Infrastructure
            || self.stop.reason == StopReason::AdmissionClosed
        {
            JobVerdict::Infrastructure
        } else if build == JobVerdict::Cancelled
            || has(IterationClass::Cancelled)
            || self.stop.reason == StopReason::Cancelled
        {
            JobVerdict::Cancelled
        } else if build == JobVerdict::BuildFailed {
            JobVerdict::BuildFailed
        } else if self.stop.reason == StopReason::CleanupFailed {
            JobVerdict::StressCleanupFailed
        } else {
            for (class, verdict) in [
                (
                    IterationClass::CandidateFailure,
                    JobVerdict::CandidateFailure,
                ),
                (IterationClass::JudgeFailure, JobVerdict::JudgeFailure),
                (IterationClass::OracleFailure, JobVerdict::OracleFailure),
                (
                    IterationClass::ValidatorFailure,
                    JobVerdict::ValidatorFailure,
                ),
                (
                    IterationClass::GeneratorFailure,
                    JobVerdict::GeneratorFailure,
                ),
            ] {
                if has(class) {
                    return verdict;
                }
            }
            if self.counters.retired == 0 {
                JobVerdict::NoIterations
            } else {
                JobVerdict::Passed
            }
        }
    }
}

pub(super) fn run_warnings(
    details: &mut crate::jobs::engine::ReportDetails,
    id: IterationRunId,
    run: &ExecutionReport,
) {
    use crate::jobs::engine::{WarningKind, WireWarning};
    if let Some(bytes) = run.summary.as_ref().and_then(|s| s.cwd_overflow_bytes) {
        push_warning(
            details,
            WireWarning {
                kind: WarningKind::Retention {
                    detail: "cwd_overflow",
                    run: Some(id.to_string()),
                    bytes,
                },
                message: format!(
                    "working directory exceeded its size limit ({})",
                    crate::human::size(bytes)
                ),
            },
        );
    }
    if run.judge_scratch_kept {
        push_warning(
            details,
            WireWarning {
                kind: WarningKind::JudgeScratch {
                    run: id.to_string(),
                    detail: r::JudgeScratchDetail::StagedCopyKept,
                },
                message: "judge staged copies could not be removed".into(),
            },
        );
    }
}

pub(super) fn persistence_warnings(
    details: &mut crate::jobs::engine::ReportDetails,
    runs: &[SettledRun],
) {
    use crate::jobs::engine::{WarningKind, WireWarning};
    for run in runs {
        for (index, (artefact, reference)) in [
            ("spec", &run.spec),
            ("record", &run.record),
            ("cleanup_log", &run.cleanup),
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(error) = &reference.error {
                push_warning(
                    details,
                    WireWarning {
                        kind: WarningKind::Persist {
                            artefact,
                            run: run.id.to_string(),
                            error: error.clone(),
                        },
                        message: "artefact publication failed".into(),
                    },
                );
            }
            for (present, detail) in [
                (run.uncertain[index], "uncertain"),
                (run.cleanup_pending[index], "cleanup_pending"),
            ] {
                if present {
                    push_warning(
                        details,
                        WireWarning {
                            kind: WarningKind::Durability { artefact, detail },
                            message: "publication durability uncertain".into(),
                        },
                    );
                }
            }
        }
    }
}
