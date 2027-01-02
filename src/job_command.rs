//! Shared problem job pipeline: preflight, admission, capture, execution and delivery.
//!
//! Implement [`JobCommand`] to supply the kind, configuration operation, selected
//! tests, engine request and human summary. [`run`] owns the invocation lifecycle;
//! commands supply phase hooks (build uses `NoHooks`, test can publish facts/hooks).
//! No executor can see original source bindings or an incomplete capture.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use crate::build::{self, PlanInputs};
use crate::cancel_signals::CancelSignals;
use crate::config::{
    CommandPlan, ConfigRequest, Environment, LoadedConfig, Operation, Platform, Stdin, TargetPlan,
    load_config,
};
use crate::error::Error;
use crate::exec::{
    self, Baseline, CommandBindings, Context, InvocationDirs, LanguageBinding, NativeProbe,
    ProblemBinding, Resolution, TargetBindings, TestBinding,
};
use crate::exit::{ExitCode, ExitInputs, exit_status};
use crate::jobs::engine::{
    CancelState, Engine, ExecutionRecord, FinalizedReport, JobIdentity, JobRequest, NoHooks,
    PhaseHooks, ReportPersistence, ReportPresentation,
};
use crate::jobs::persist::JobPersistence;
use crate::jobs::{PrepareJobInputs, ReadyError, prepare_build_job, prepare_job};
use crate::names::Identifier;
use crate::progress::ProgressWriter;
use crate::report::{
    BuildCause, BuildResult, DisplayContext, JobKind, JobVerdict, LabelSubject, Qualifier,
    RunClass, label, wire,
};
use crate::selection::{self, Selected};
use crate::storage::WorkspaceLock;
use crate::storage::admission::register_job;
use crate::storage::inputs::CapturedSource;
use crate::storage::prune::PrunePolicy;
use crate::tests_store::TestStore;
use crate::transport::{self, Delivery, MachineArgs, MachineMode};

mod interactor;
pub(crate) use interactor::playback as interactor_playback;
mod persistent;
mod playback;
mod rerun;
mod stress;
mod warnings;
pub(crate) use interactor::run as interactor_test;
pub(crate) use stress::StressSearch;

/// Command-specific policy, evaluated before job registration. Test selection
/// must return stable catalog ids; the shared pipeline freezes that exact list.
pub trait JobCommand {
    /// Called once at delivery; commands containing several jobs share a notice gate.
    fn take_judge_notices(&self) -> bool {
        true
    }
    fn iteration_progress(&self) -> bool {
        true
    }
    fn jobs(&self) -> u8 {
        1
    }
    fn kind(&self) -> JobKind;
    fn operation(&self) -> Operation;
    /// Declared solutions have their own target binding and no user hooks.
    fn declared_solution(&self) -> Option<(&str, usize)> {
        None
    }
    fn playback_interactor(&self) -> bool {
        false
    }
    fn rerun_job(&self) -> Option<&str> {
        None
    }
    fn seeded_tests(&self) -> Vec<crate::jobs::engine::SeededTest> {
        Vec::new()
    }
    fn publishes_run_fact(&self) -> bool {
        self.declared_solution().is_none()
    }
    fn replay(&self) -> Option<(&str, bool)> {
        None
    }
    fn transcript_playback(&self) -> Option<&crate::cli::TranscriptPlayback> {
        None
    }
    fn stress_schedule(
        &self,
        _config: &LoadedConfig,
    ) -> Result<Option<crate::jobs::engine::stress::Schedule>, Error> {
        Ok(None)
    }
    fn stress_shrink(
        &self,
        _config: &LoadedConfig,
    ) -> Result<Option<crate::jobs::engine::stress::ShrinkBudget>, Error> {
        Ok(None)
    }
    fn named(&self) -> Option<(&str, &[OsString])> {
        None
    }
    fn deadline_ms(&self) -> Result<Option<u64>, Error> {
        Ok(None)
    }
    fn select_tests(
        &self,
        selected: &Selected,
        config: &LoadedConfig,
        target: &TargetPlan,
    ) -> Result<Vec<Identifier>, Error>;
    fn request(&self, target: &TargetPlan) -> JobRequest;
    /// Construct callbacks once capture is complete, with the job identity and
    /// frozen manifest available for fact publication and after-test hooks.
    fn phase_hooks(
        &self,
        _ready: &crate::jobs::ReadyJob<'_>,
        _config: &LoadedConfig,
    ) -> Result<Box<dyn PhaseHooks>, Error> {
        Ok(Box::new(NoHooks))
    }
    /// Bounded by the stderr writer, one rendered line per entry.
    fn summary(&self, report: &FinalizedReport) -> Vec<String>;
}

#[derive(Debug)]
pub struct NamedCommand {
    pub name: String,
    pub extra: Vec<OsString>,
}
impl JobCommand for NamedCommand {
    fn kind(&self) -> JobKind {
        JobKind::Cmd
    }
    fn operation(&self) -> Operation {
        Operation::Other
    }
    fn named(&self) -> Option<(&str, &[OsString])> {
        Some((&self.name, &self.extra))
    }
    fn select_tests(
        &self,
        _selected: &Selected,
        _config: &LoadedConfig,
        _target: &TargetPlan,
    ) -> Result<Vec<Identifier>, Error> {
        unreachable!("named commands select from their command plan")
    }
    fn request(&self, _target: &TargetPlan) -> JobRequest {
        unreachable!("named commands bind iterations after freezing")
    }
    fn summary(&self, report: &FinalizedReport) -> Vec<String> {
        if report.data().result.verdict == JobVerdict::BuildFailed {
            return build_summary(report);
        }
        let mut lines = Vec::new();
        let mut output_lines = 0;
        let commands = report
            .data()
            .executions
            .iter()
            .filter(|e| e.plan.stage == crate::jobs::engine::Stage::Command);
        // Keep the first later failure visible when a large repeat plan is summarized.
        let last = commands
            .clone()
            .skip(19)
            .find(|e| {
                e.result
                    .class
                    .as_ref()
                    .is_some_and(|c| *c != RunClass::ExitedZero)
            })
            .or_else(|| commands.clone().nth(19));
        for execution in commands.clone().take(19).chain(last) {
            for line in execution_output(execution) {
                if output_lines < 40 {
                    lines.push(line);
                }
                output_lines += 1;
            }
            if let Some(ExecutionRecord::Started(root)) = execution.evidence.as_deref() {
                // A clean exit needs no line: the final verdict already says OK.
                let termination = match root.status {
                    crate::supervisor::Termination::Exited { code: 0 } => continue,
                    crate::supervisor::Termination::Exited { code } => {
                        format!("command exited with code {code}")
                    }
                    crate::supervisor::Termination::Signalled { signal, .. } => {
                        format!("command: {}", crate::human::signal(signal))
                    }
                    crate::supervisor::Termination::Unknown => "command status unknown".into(),
                };
                lines.push(termination);
            }
        }
        if output_lines > 40 {
            lines.push("[further command output truncated]".into());
        }
        let failed = commands.clone().any(|e| {
            e.result
                .class
                .as_ref()
                .is_some_and(|c| *c != RunClass::ExitedZero)
        });
        if commands.count() > 20 && (failed || output_lines > 0) {
            lines.push("[further command executions omitted; see the job report]".into());
        }
        lines.push(crate::report::render_label(&label(
            LabelSubject::Job(report.data().result.verdict),
            &DisplayContext::default(),
        )));
        lines
    }
}

#[derive(Debug)]
pub struct BuildCommand;
impl JobCommand for BuildCommand {
    fn kind(&self) -> JobKind {
        JobKind::Build
    }
    fn operation(&self) -> Operation {
        Operation::Other
    }
    fn select_tests(
        &self,
        _selected: &Selected,
        _config: &LoadedConfig,
        _target: &TargetPlan,
    ) -> Result<Vec<Identifier>, Error> {
        Ok(Vec::new())
    }
    fn request(&self, _target: &TargetPlan) -> JobRequest {
        JobRequest::Build
    }
    fn summary(&self, report: &FinalizedReport) -> Vec<String> {
        build_summary(report)
    }
}

/// Raw mode occupies the entire invocation; it never admits a comparison.
#[derive(Debug)]
pub struct RunCommand {
    pub deadline: Option<String>,
}
impl JobCommand for RunCommand {
    fn kind(&self) -> JobKind {
        JobKind::Run
    }
    fn operation(&self) -> Operation {
        Operation::Run
    }
    fn deadline_ms(&self) -> Result<Option<u64>, Error> {
        self.deadline
            .as_deref()
            .map(crate::config::parse_deadline)
            .transpose()
            .map_err(|e| Error::Config(format!("--deadline: {e}")))
    }
    fn select_tests(
        &self,
        _selected: &Selected,
        _config: &LoadedConfig,
        _target: &TargetPlan,
    ) -> Result<Vec<Identifier>, Error> {
        Ok(Vec::new())
    }
    fn request(&self, _target: &TargetPlan) -> JobRequest {
        use crate::jobs::engine::{CommandKind, Iteration, Recipe, Role};
        JobRequest::Iterations {
            kind: CommandKind::Run,
            iterations: vec![Iteration {
                role: Role::Raw,
                recipe: Recipe::TargetRun,
                stdin: None,
                depends_on_build: true,
            }],
            needs_build: true,
            keep_going: true,
        }
    }
    fn summary(&self, report: &FinalizedReport) -> Vec<String> {
        let data = report.data();
        if data.result.verdict == JobVerdict::BuildFailed {
            let mut lines = build_summary(report);
            if let Some(line) = lines.last_mut() {
                line.push_str("; the program was not run");
            }
            return lines;
        }
        let raw = data
            .executions
            .iter()
            .find(|e| matches!(e.plan.role, crate::jobs::engine::Role::Raw));
        let class = raw.and_then(|e| e.result.class.as_ref());
        if matches!(class, Some(RunClass::ExitedZero)) {
            return Vec::new();
        }
        // Only the raw execution's termination is "the child's" (D2); a
        // build or a run that never started is named by the job verdict.
        let execution = raw.filter(|e| e.result.class.is_some());
        let subject = if data.result.verdict == JobVerdict::InternalError {
            LabelSubject::Job(data.result.verdict)
        } else if let Some(build) = data
            .build
            .as_ref()
            .filter(|_| data.result.verdict == JobVerdict::BuildFailed)
        {
            LabelSubject::Build(&build.result)
        } else {
            execution.map_or(LabelSubject::Job(data.result.verdict), |e| {
                LabelSubject::Run(&e.result)
            })
        };
        let display = label(
            subject,
            &DisplayContext {
                wall_deadline: execution
                    .and_then(|e| e.summary.as_ref())
                    .map(|s| s.deadline),
                ..DisplayContext::default()
                    .with_execution(execution.and_then(|e| e.evidence.as_deref()))
            },
        );
        let mut line = crate::report::render_label(&display);
        if class == Some(&RunClass::WallDeadline) {
            if let Some(ms) = data
                .target
                .as_ref()
                .and_then(|t| t.judge_limits.as_ref())
                .and_then(|p| p.enforced_deadline_ms)
            {
                line.push_str(&format!(
                    " | judge time limit {}",
                    crate::human::time_limit(Some(ms.saturating_mul(1000)))
                ));
            }
        }
        if let Some(ExecutionRecord::Started(root)) = execution.and_then(|e| e.evidence.as_deref())
        {
            line.push_str(&match root.status {
                crate::supervisor::Termination::Exited { code } => {
                    format!(" | child exited with code {code}")
                }
                crate::supervisor::Termination::Signalled {
                    signal,
                    core_dumped,
                } => format!(
                    " | child: {}{}",
                    crate::human::signal(signal),
                    if core_dumped { " (core dumped)" } else { "" }
                ),
                crate::supervisor::Termination::Unknown => " | child status unknown".into(),
            });
        }
        vec![line]
    }
}

#[derive(Debug)]
pub struct TestRunCommand {
    judge_notices: std::cell::Cell<bool>,
    jobs: u8,
    playback: Option<crate::cli::TranscriptPlayback>,
    cases: Vec<String>,
    deadline: Option<String>,
    rerun: Option<String>,
    seeded: std::cell::RefCell<Vec<crate::jobs::engine::SeededTest>>,
}
impl TestRunCommand {
    pub fn with_jobs(mut self, jobs: u8) -> Self {
        self.jobs = jobs;
        self
    }
    pub fn new(cases: Vec<String>, deadline: Option<String>) -> Result<Self, Error> {
        Self::with_rerun(cases, deadline, None)
    }
    pub fn with_rerun(
        cases: Vec<String>,
        deadline: Option<String>,
        rerun: Option<String>,
    ) -> Result<Self, Error> {
        if let Some(job) = &rerun {
            crate::storage::job::JobId::parse(job).map_err(|e| {
                crate::cli::usage_error(
                    clap::error::ErrorKind::InvalidValue,
                    format!("--rerun: {e}"),
                )
            })?;
            let mut seen = std::collections::BTreeSet::new();
            for id in &cases {
                if !seen.insert(id) {
                    return Err(crate::cli::usage_error(
                        clap::error::ErrorKind::ArgumentConflict,
                        format!("duplicate --case {id:?}"),
                    )
                    .into());
                }
            }
        }
        Ok(Self {
            judge_notices: std::cell::Cell::new(true),
            jobs: 1,
            playback: None,
            cases,
            deadline,
            rerun,
            seeded: Default::default(),
        })
    }
    pub fn with_playback(mut self, playback: Option<crate::cli::TranscriptPlayback>) -> Self {
        self.playback = playback;
        self
    }
}
impl JobCommand for TestRunCommand {
    fn take_judge_notices(&self) -> bool {
        self.judge_notices.replace(false)
    }
    fn jobs(&self) -> u8 {
        self.jobs
    }
    fn transcript_playback(&self) -> Option<&crate::cli::TranscriptPlayback> {
        self.playback.as_ref()
    }
    fn rerun_job(&self) -> Option<&str> {
        self.rerun.as_deref()
    }
    fn publishes_run_fact(&self) -> bool {
        self.rerun.is_none() && self.playback.is_none()
    }
    fn seeded_tests(&self) -> Vec<crate::jobs::engine::SeededTest> {
        self.seeded.borrow().clone()
    }

    fn phase_hooks(
        &self,
        ready: &crate::jobs::ReadyJob<'_>,
        _config: &LoadedConfig,
    ) -> Result<Box<dyn PhaseHooks>, Error> {
        // Keep captured-input fingerprints for seeded jobs too. The engine's
        // no-fact policy gates publication; their after_test plan is empty.
        Ok(Box::new(crate::jobs::facts::TestFacts::new(ready)))
    }
    fn kind(&self) -> JobKind {
        JobKind::Test
    }
    fn operation(&self) -> Operation {
        Operation::Test
    }
    fn deadline_ms(&self) -> Result<Option<u64>, Error> {
        self.deadline
            .as_deref()
            .map(crate::config::parse_deadline)
            .transpose()
            .map_err(|e| Error::Config(format!("--deadline: {e}")))
    }
    fn select_tests(
        &self,
        selected: &Selected,
        config: &LoadedConfig,
        _target: &TargetPlan,
    ) -> Result<Vec<Identifier>, Error> {
        if let Some(job) = &self.rerun {
            return rerun::select(self, selected, config, job);
        }
        let judging = config.judging().map_err(|e| Error::Config(e.to_string()))?;
        if judging.is_some_and(|c| c.persistent()) {
            let mut seen = std::collections::BTreeSet::new();
            if self.cases.iter().any(|id| !seen.insert(id)) {
                return Err(Error::Config(
                    "persistent session membership cannot repeat test ids".into(),
                ));
            }
        }
        if judging.is_some_and(|c| c.interactive.is_some() && c.grouped()) {
            let mut seen = std::collections::BTreeSet::new();
            if self.cases.iter().any(|id| !seen.insert(id)) {
                return Err(Error::Config(
                    "group scoring for repeated interactive test ids is unspecified".into(),
                ));
            }
        }
        if judging.is_none_or(|c| c.interactive.is_none()) {
            let mut seen = std::collections::BTreeSet::new();
            for id in &self.cases {
                if !seen.insert(id) {
                    return Err(crate::cli::usage_error(
                        clap::error::ErrorKind::ArgumentConflict,
                        format!("duplicate --case {id:?}"),
                    )
                    .into());
                }
            }
        }
        let catalog = TestStore::new(selected.dir.clone())
            .catalog()
            .map_err(Error::Workspace)?;
        let entries = if self.cases.is_empty() {
            catalog
                .entries
                .iter()
                .filter(|e| e.enabled)
                .collect::<Vec<_>>()
        } else {
            let by_id: std::collections::BTreeMap<_, _> = catalog
                .entries
                .iter()
                .map(|entry| (entry.id.as_str(), entry))
                .collect();
            let find = |id: &String| {
                by_id.get(id.as_str()).copied().ok_or_else(|| {
                    Error::Workspace(format!(
                        "no test {id:?}; tests: {}",
                        catalog
                            .entries
                            .iter()
                            .map(|e| e.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                })
            };
            self.cases.iter().map(find).collect::<Result<Vec<_>, _>>()?
        };
        if config
            .problem_kind()
            .map_err(|e| Error::Config(e.to_string()))?
            == "output_only"
        {
            let selected: std::collections::BTreeSet<_> =
                entries.iter().map(|e| e.id.as_str()).collect();
            return Ok(catalog
                .entries
                .iter()
                .filter(|e| selected.contains(e.id.as_str()))
                .map(|e| e.id.clone())
                .collect());
        }
        if config
            .judging()
            .map_err(|e| Error::Config(e.to_string()))?
            .is_some_and(|c| c.grouped())
            && entries.iter().any(|e| !e.enabled)
        {
            return Err(Error::Config(
                "disabled tests cannot be selected with group scoring".into(),
            ));
        }
        Ok(entries.into_iter().map(|entry| entry.id.clone()).collect())
    }
    fn request(&self, target: &TargetPlan) -> JobRequest {
        JobRequest::Test {
            comparator: target.compare.value.clone(),
        }
    }
    fn summary(&self, report: &FinalizedReport) -> Vec<String> {
        let data = report.data();
        let mut lines = if data.result.verdict == JobVerdict::BuildFailed {
            build_summary(report)
        } else {
            Vec::new()
        };
        if data
            .details
            .target
            .as_ref()
            .is_some_and(|t| t.debug.is_some())
        {
            // Debug builds exist only on Linux and macOS.
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            for test in &data.tests {
                if let (Some(target), Some(check)) = (
                    &data.target,
                    data.details.target.as_ref().and_then(|t| t.check.as_ref()),
                ) {
                    let display = crate::jobs::engine::test_display(
                        test,
                        &data.executions,
                        &target.compare.value,
                        target,
                        check,
                        data.details.target.as_ref().and_then(|t| t.io.as_ref()),
                    );
                    lines.push(format!(
                        "{}  {}",
                        test.frozen.id,
                        crate::jobs::engine::render_test_label(&display, test, &data.executions)
                    ));
                }
            }
        }
        let passed = data
            .tests
            .iter()
            .filter(|t| matches!(t.verdict, Some(crate::report::TestVerdict::Passed)))
            .count() as u32;
        let unchecked = data
            .tests
            .iter()
            .filter(|t| {
                matches!(t.verdict, Some(crate::report::TestVerdict::Unchecked))
                    && t.check
                        .as_ref()
                        .is_some_and(|c| matches!(c.kind, crate::report::CheckKind::Unchecked))
            })
            .count() as u32;
        let comparator = data
            .comparator
            .as_ref()
            .map_or("tokens", crate::report::comparator_token);
        let template = if data.result.verdict == JobVerdict::NoTests {
            crate::report::SummaryTemplate::NoTests
        } else if let Some(crate::report::AggregateScore::Points {
            value,
            max,
            aggregation,
            ..
        }) = &data.details.score
        {
            crate::report::SummaryTemplate::Points {
                value: *value,
                max: *max,
                aggregation: *aggregation,
                selected: data.tests.len() as u32,
            }
        } else if let Some(crate::report::AggregateScore::Incomplete { missing, .. }) =
            &data.details.score
        {
            crate::report::SummaryTemplate::IncompleteScore { missing: *missing }
        } else if let Some(interactive) = data
            .details
            .target
            .as_ref()
            .and_then(|t| t.check.as_ref())
            .and_then(|c| c.interactive.as_ref())
        {
            crate::report::SummaryTemplate::Interactive {
                passed,
                selected: data.tests.len() as u32,
                checking: interactive.checking,
            }
        } else if let Some(profile) = data
            .details
            .roles
            .iter()
            .find(|r| r.role == crate::report::RoleName::Checker)
            .and_then(|r| r.profile)
        {
            crate::report::SummaryTemplate::Checker {
                passed,
                selected: data.tests.len() as u32,
                profile,
            }
        } else {
            crate::report::SummaryTemplate::Passed {
                passed,
                selected: data.tests.len() as u32,
                comparator,
            }
        };
        for test in &data.tests {
            if let Some(raw) = &test.frozen.settings.check {
                if let Ok(effective) = crate::config::parse_override(raw) {
                    let name = match effective {
                        crate::config::CheckOverride::Compare(compare) => {
                            format!("compare {}", crate::report::comparator_token(&compare))
                        }
                        crate::config::CheckOverride::Checker(name) => format!("checker {name}"),
                    };
                    lines.push(format!("{}: override {name}", test.frozen.id));
                }
            }
        }
        if let Some(groups) = data
            .details
            .score
            .as_ref()
            .and_then(crate::report::AggregateScore::groups)
        {
            lines.extend(groups.iter().map(|g| crate::report::group_line(g, groups)));
        }
        let completed = !matches!(
            data.result.verdict,
            JobVerdict::Cancelled | JobVerdict::Infrastructure | JobVerdict::InternalError
        );
        if unchecked > 0 {
            lines.push(crate::report::SummaryTemplate::Unchecked { count: unchecked }.render());
        }
        let mut summary =
            crate::report::summary(template, completed, data.result.cancellation.is_some());
        if data
            .details
            .roles
            .iter()
            .any(|r| r.role == crate::report::RoleName::Validator)
        {
            summary = summary.with_validated_inputs();
        }
        if data
            .details
            .target
            .as_ref()
            .is_some_and(|target| target.io.is_some())
        {
            summary = summary.with_file_io();
        }
        let display = label(
            LabelSubject::Job(data.result.verdict),
            &DisplayContext::default(),
        );
        let verdict = crate::human::verdict(
            display
                .token
                .map_or("", crate::report::LabelToken::wire_token),
        );
        let mut rendered = if matches!(
            data.result.verdict,
            JobVerdict::NoTests | JobVerdict::BuildFailed
        ) {
            summary.render()
        } else {
            format!("{verdict}  {}", summary.render())
        };
        if let Some(policy) = data
            .target
            .as_ref()
            .and_then(|t| t.judge_limits.as_ref())
            .filter(|p| !p.debug)
        {
            let observations: Vec<_> = data
                .executions
                .iter()
                .filter(|e| crate::judge_limits::solution(&e.plan.role))
                .map(|e| {
                    let id = match &e.plan.role {
                        crate::jobs::engine::Role::Test { test }
                        | crate::jobs::engine::Role::Pass { test, .. } => test.as_str(),
                        _ => "solution",
                    };
                    (id, crate::judge_limits::for_execution(policy, e))
                })
                .collect();
            let count = observations
                .iter()
                .filter(|(_, over)| !over.is_empty())
                .count();
            if count > 0 {
                rendered.push_str(&format!("; {count} over judge limits"));
            }
        }
        if data
            .details
            .target
            .as_ref()
            .is_some_and(|t| t.pattern.is_some())
        {
            rendered.push_str(" (output-only)");
        }
        if data
            .details
            .score
            .as_ref()
            .and_then(crate::report::AggregateScore::selection)
            == Some(crate::report::GroupSelection::Partial)
        {
            rendered.push_str(" (partial selection)");
        }
        if self.jobs > 1 {
            lines.push(format!(
                "ran up to {} tests at a time; wall times may be inflated",
                self.jobs
            ));
        }
        lines.push(rendered);
        lines
    }
}

/// Configuration contract §8.2: builds + tests × repeats + hooks, at most
/// 10 000. Test jobs have one execution per test, plus eligible hooks.
fn exceeds_run_cap(tests: usize, build: bool) -> bool {
    tests
        .checked_add(usize::from(build))
        .is_none_or(|planned| planned > 10_000)
}

/// Run one invocation. Completed jobs return their selected status without
/// becoming application errors. Refusals are delivered here, then returned for
/// the CLI's stderr diagnostic. Machine preflight always precedes admission.
pub fn run(
    command: &impl JobCommand,
    problem: Option<&str>,
    profile: Option<String>,
    machine: MachineArgs,
) -> Result<ExitCode, Error> {
    run_with_config(command, problem, profile, machine, None)
}

pub fn run_with_config(
    command: &impl JobCommand,
    problem: Option<&str>,
    profile: Option<String>,
    machine: MachineArgs,
    config_path: Option<PathBuf>,
) -> Result<ExitCode, Error> {
    run_with_cache_config(
        command,
        problem,
        profile,
        machine,
        config_path,
        Default::default(),
    )
}

pub(crate) fn run_with_cache_config(
    command: &impl JobCommand,
    problem: Option<&str>,
    profile: Option<String>,
    machine: MachineArgs,
    config_path: Option<PathBuf>,
    cache: crate::cli::CacheArgs,
) -> Result<ExitCode, Error> {
    run_job(command, problem, profile, machine, config_path, None, cache)
}

/// A watch iteration shares only the process cancellation listener; planning,
/// admission, engine, report and persistence remain independent for every job.
pub(crate) fn run_watch_iteration(
    command: &TestRunCommand,
    problem: Option<&str>,
    profile: Option<String>,
    config_path: Option<PathBuf>,
    cache: crate::cli::CacheArgs,
    cancel: CancelState,
) -> Result<ExitCode, Error> {
    run_job(
        command,
        problem,
        profile,
        MachineArgs::default(),
        config_path,
        Some(SharedInvocation { cancel, plan: None }),
        cache,
    )
}

struct SharedInvocation {
    cancel: CancelState,
    plan: Option<Box<InvocationPlan>>,
}

fn run_job(
    command: &impl JobCommand,
    problem: Option<&str>,
    profile: Option<String>,
    machine: MachineArgs,
    config_path: Option<PathBuf>,
    shared: Option<SharedInvocation>,
    cache: crate::cli::CacheArgs,
) -> Result<ExitCode, Error> {
    let standalone = shared.is_none();
    let kind = command.kind();
    let mode = machine.mode();
    let mut delivery = Some(machine.prepare(kind)?);
    let mut refusal = transport::early_refusal(kind, &Error::Internal("preparing job".into()));
    let (cancel, prepared) = shared.map_or_else(
        || (CancelState::new(), None),
        |shared| (shared.cancel, shared.plan),
    );
    let mut signals = None;
    let mut progress = None;
    let mut events = None;
    let outcome = (|| {
        let supported = cfg!(any(target_os = "linux", target_os = "macos"));
        let cwd = std::env::current_dir()
            .map_err(|e| Error::Workspace(format!("cannot read current directory: {e}")))?;
        // Outside a workspace no problem configuration can be loaded, so the
        // platform refusal comes first. Inside one, planning reports
        // configuration errors first and then refuses (`plan_invocation`).
        if !supported && crate::workspace::find_optional_root(&cwd)?.is_none() {
            return Err(Error::Infrastructure(
                "unsupported platform: build/test/run/cmd execution requires Linux or macOS".into(),
            ));
        }
        // An unsupported platform always refuses during planning; it installs
        // no signal listener.
        if supported && standalone {
            signals = Some(
                CancelSignals::install(cancel.clone())
                    .map_err(|e| Error::Infrastructure(format!("signal listener: {e}")))?,
            );
        }
        let root = crate::workspace::find_root(&cwd)?;
        refusal.workspace = Some(root.clone());
        let plan = prepared.map_or_else(
            || {
                plan_invocation(
                    command,
                    &root,
                    &cwd,
                    problem,
                    profile,
                    config_path,
                    &mut refusal,
                    cache.judge,
                )
            },
            Ok,
        );
        // Planning can fail concurrently with a signal. Cancellation selects
        // the refusal before any workspace admission or execution is attempted.
        check_cancel(&cancel)?;
        let plan = plan?;
        let InvocationPlan {
            config,
            selected,
            presentation,
            target,
            named,
            tests,
            baseline,
            replay,
            playback,
        } = *plan;
        let hook_plans = if kind == JobKind::Test && command.publishes_run_fact() {
            config
                .hooks()
                .map_err(|e| Error::Config(e.to_string()))?
                .after_test
        } else {
            Vec::new()
        };
        let hook_reason = crate::hooks::authorize(config.hook_settings(), &root, &baseline).err();
        if !hook_plans.is_empty() && hook_reason.is_none() {
            let selected = selected.as_ref().expect("test selection");
            let job = root.join(".cpforge/runs/00000000000000000-0000000000000000");
            crate::hooks::prepare(
                &hook_plans,
                "after_test",
                &job,
                &root,
                problem_binding(selected),
                &baseline,
            )?;
            let build = usize::from(target.as_ref().is_some_and(|t| t.build.is_some()));
            if tests
                .len()
                .saturating_add(build)
                .saturating_add(hook_plans.len())
                > 10_000
            {
                return Err(Error::Config(
                    "planned runs exceed the 10 000 execution cap".into(),
                ));
            }
        }
        // Config §8.2: a judged plan counts every role build and role run and
        // is capped before admission; the same bounds are recomputed after freezing.
        let file_io = if kind == JobKind::Test {
            config
                .file_io()
                .map_err(|e| Error::Config(e.to_string()))?
                .map(|io| io.value)
        } else {
            None
        };
        let judge_options = crate::jobs::plan::JudgeOptions {
            hooks: if hook_reason.is_none() {
                hook_plans.len()
            } else {
                0
            },
            output_file: file_io.as_ref().is_some_and(|io| io.output.is_some()),
        };
        if kind == JobKind::Test && playback.is_none() {
            let check = config
                .judging()
                .map_err(|e| Error::Config(e.to_string()))?
                .map(|c| c.selected(&tests));
            if let (Some(target), Some(check)) = (target.as_ref(), check.as_ref()) {
                crate::jobs::plan::validate_test_plan(
                    target,
                    Some(check),
                    tests.len(),
                    judge_options.hooks,
                    judge_options.output_file,
                )
                .map_err(|e| Error::Config(e.to_string()))?;
            }
        }
        let retention = config
            .retention()
            .map_err(|e| Error::Config(e.to_string()))?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| Error::Infrastructure(format!("job runtime: {e}")))?;
        let writer = ProgressWriter::new(io::stderr(), tests.len())
            .map_err(|e| Error::Infrastructure(format!("stderr worker: {e}")))?;
        let diagnostics = config.diagnostics();
        for diagnostic in diagnostics
            .iter()
            .take(if diagnostics.len() > 64 { 63 } else { 64 })
        {
            writer.queue().result(&diagnostic.to_string());
        }
        if diagnostics.len() > 64 {
            writer.queue().result(&format!(
                "cpf: {} further configuration diagnostics",
                diagnostics.len() - 63
            ));
        }
        let schedule = if playback.is_some() {
            None
        } else if let Some(replay) = &replay {
            Some(replay.schedule())
        } else {
            command.stress_schedule(&config)?
        };
        if let Some(crate::jobs::engine::stress::Schedule::Search { start_seed, .. }) = schedule {
            writer
                .queue()
                .result(&format!("stress start seed: {start_seed}"));
        }
        progress = Some(writer);
        check_cancel(&cancel)?;
        let lock = WorkspaceLock::new(&root)?;
        let registered = register_job(
            lock.acquire("job command")?,
            PrunePolicy::new(retention.keep_jobs.value, retention.workspace_bytes.value),
            retention.job_bytes.value,
            SystemTime::now(),
        )
        .map_err(|e| {
            admission_observations(&mut refusal, &e.report);
            Error::Workspace(e.to_string())
        })?;
        admission_observations(&mut refusal, &registered.prune_report);
        refusal.job = Some(JobIdentity {
            id: registered.id.clone(),
            dir: registered.dir.clone(),
            sequence: registered.sequence.clone(),
            kind,
        });
        refusal.timing.started_at = registered.started_at;
        check_cancel(&cancel)?;
        if let Some(playback) = &playback {
            playback.freeze(&registered)?;
        }
        let replay_input = replay
            .as_ref()
            .map(|r| r.freeze_input(&registered))
            .transpose()?
            .flatten();
        let mut hooks: Box<dyn PhaseHooks> = Box::new(NoHooks);
        if let Some(replay) = replay.as_deref().filter(|r| r.binaries) {
            replay.freeze_programs(
                &registered,
                &config,
                target.as_ref().expect("stress target"),
                &selected.as_ref().expect("stress selection").dir,
            )?;
        }
        let mut ready: crate::jobs::ReadyExecutionJob<'_> =
            if replay.as_ref().is_some_and(|r| r.binaries)
                || playback.as_ref().is_some_and(|p| p.preserved())
            {
                let mut ready = crate::jobs::prepare_command_job(
                    registered,
                    root.clone(),
                    selected
                        .as_ref()
                        .zip(presentation.clone())
                        .map(|(p, r)| (problem_binding(p), r)),
                    &[],
                )
                .map_err(ready_error)?;
                ready.target = target.clone();
                ready
            } else if let Some(target) = target
                .as_ref()
                .filter(|_| named.as_ref().is_none_or(|p| p.needs_build.value))
            {
                let selected = selected.as_ref().expect("target selection");
                let inputs = PrepareJobInputs {
                    workspace_root: root.clone(),
                    problem: problem_binding(selected),
                    report: presentation.clone().expect("problem presentation"),
                    baseline: baseline.clone(),
                    platform: Platform::host(),
                    build_bytes: retention.build_bytes.value,
                    judge_options,
                    probe: &NativeProbe,
                };
                // Test jobs freeze even an empty selection, as before; build, raw
                // run and commands without tests only capture the target.
                let ready = if playback.is_some()
                    || matches!(kind, JobKind::Build | JobKind::Run)
                    || (kind == JobKind::Cmd && tests.is_empty())
                {
                    prepare_build_job(registered, target, inputs)
                } else {
                    let store = TestStore::new(inputs.problem.dir.clone());
                    let check = config
                        .judging()
                        .map_err(|e| Error::Config(e.to_string()))?
                        .filter(|_| kind == JobKind::Test);
                    let frozen = if kind == JobKind::Stress {
                        registered.inputs().freeze_stress(
                            &store,
                            target,
                            config
                                .judging()
                                .map_err(|e| Error::Config(e.to_string()))?
                                .expect("stress judging defaults"),
                            config
                                .stress()
                                .map_err(|e| Error::Config(e.to_string()))?
                                .expect("validated stress"),
                            &inputs.problem.dir,
                        )
                    } else if let Some(check) = check {
                        registered.inputs().freeze_judged(
                            &store,
                            &tests,
                            target,
                            check,
                            &inputs.problem.dir,
                        )
                    } else {
                        registered.inputs().freeze(
                            &store,
                            &tests,
                            &CapturedSource::from_target(target),
                            &inputs.problem.dir,
                        )
                    }
                    .map_err(|e| Error::Workspace(e.to_string()))?;
                    prepare_job(registered, frozen, target, inputs)
                }
                .map_err(ready_error)?;
                hooks = command.phase_hooks(&ready, &config)?;
                ready.into()
            } else {
                crate::jobs::prepare_command_job(
                    registered,
                    root.clone(),
                    selected
                        .as_ref()
                        .zip(presentation)
                        .map(|(p, r)| (problem_binding(p), r)),
                    &tests,
                )
                .map_err(ready_error)?
            };
        let mut policy = crate::config::cache::Policy::from_config(config.merged());
        policy.enabled = cache.enabled(policy.enabled);
        ready.cache_policy = policy;
        // Judged jobs remove staged scratch before measuring each private cwd.
        ready.cwd_bytes = (kind == JobKind::Cmd
            || ready.judging.is_some()
            || file_io.is_some()
            || command.playback_interactor())
        .then_some(retention.cwd_bytes.value);
        let shrink = if playback.is_none() {
            command.stress_shrink(&config)?
        } else {
            None
        };
        let mut stress_request = schedule
            .map(|schedule| {
                stress::prepare_request(
                    &ready,
                    &config,
                    schedule,
                    &baseline,
                    replay.as_deref(),
                    replay_input,
                )
            })
            .transpose()?;
        if let Some(request) = &mut stress_request {
            request.shrink = shrink;
        }
        let request = if let Some(playback) = &playback {
            playback.request(&ready, &baseline)?
        } else if let Some(named) = &named {
            let bindings = ready.planned_target.as_ref().map(|p| p.command_bindings());
            let frozen: Vec<_> = ready
                .manifest
                .entries()
                .iter()
                .map(|t| {
                    (
                        t.id.to_string(),
                        TestBinding {
                            input: t.input.path.clone(),
                            answer: match &t.answer {
                                crate::tests_store::FrozenAnswer::Absent => None,
                                crate::tests_store::FrozenAnswer::Present { path, .. } => {
                                    Some(path.clone())
                                }
                            },
                        },
                    )
                })
                .collect();
            command_request(
                named,
                command.named().expect("named command").1,
                CommandInputs {
                    job: &ready.dir,
                    workspace: &root,
                    problem: ready.problem.clone(),
                    target: target.as_ref(),
                    bindings,
                    tests: &frozen,
                    baseline: &baseline,
                },
            )?
        } else {
            command.request(target.as_ref().expect("target job"))
        };
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let (mut executor, persistence_credit) =
            crate::jobs::engine::SupervisorExecutor::start_job()
                .map(|(executor, credit)| (executor, Some(credit)))
                .map_err(|e| Error::Infrastructure(format!("creation worker: {e:?}")))?;
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let persistence_credit = None;
        let mut persistence = JobPersistence::for_execution(&ready, persistence_credit)
            .map_err(|e| Error::Infrastructure(format!("persistence worker: {e}")))?;
        let after_test = if hook_reason.is_none() && !hook_plans.is_empty() {
            crate::hooks::prepare(
                &hook_plans,
                "after_test",
                &ready.dir,
                &root,
                ready.problem.clone().expect("test problem"),
                &baseline,
            )?
        } else {
            Vec::new()
        };
        let mut engine = if let Some(request) = stress_request {
            Engine::stress_with_cancellation(ready, request, cancel.clone())
        } else {
            Engine::with_cancellation(ready, request, cancel.clone())
        }
        .map_err(|e| Error::Config(e.to_string()))?
        .file_io(file_io)
        .map_err(|e| Error::Config(e.to_string()))?
        .output_events(mode.output_chunks())
        .iteration_progress(command.iteration_progress())
        .test_jobs(command.jobs());
        if let Some(playback) = playback {
            engine = engine.transcript_playback(playback.source, playback.eager, kind);
        }
        if !command.publishes_run_fact() {
            engine = engine.without_run_fact();
        }
        if command.declared_solution().is_none() {
            engine = engine.progress(progress.as_ref().expect("stderr writer").queue());
        }
        engine = engine.seeded_tests(command.seeded_tests());
        if kind == JobKind::Test {
            if let Some(reason) = hook_reason {
                engine = engine.disabled_hooks(
                    hook_plans.iter().map(|p| p.name.value.clone()).collect(),
                    "after_test",
                    reason,
                );
            } else {
                engine = engine
                    .after_test(after_test)
                    .map_err(|e| Error::Config(e.to_string()))?;
            }
        }
        if let MachineMode::Events { output } = mode {
            let receiver = engine.events().subscribe().expect("first event subscriber");
            events = Some(
                delivery
                    .take()
                    .expect("stdout delivery")
                    .start_events(receiver, kind, output)?,
            );
        }
        execute(
            engine,
            &runtime,
            &mut persistence,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            &mut executor,
            hooks.as_mut(),
        )
    })();
    match outcome {
        Ok(report) => {
            crate::process::freeze_report();
            let delivered = if let Some(events) = events {
                events.finish()
            } else if mode == MachineMode::Json {
                delivery.as_mut().expect("stdout delivery").report(&report)
            } else {
                Ok(())
            };
            let mut status = transport::delivered_status(&report, mode, &delivered);
            let has_judge_notices = report
                .data()
                .details
                .target
                .as_ref()
                .and_then(|t| t.judge_limits.as_ref())
                .is_some_and(|policy| !crate::judge_limits::notices(policy).is_empty());
            let mut lines =
                final_warnings_for(&report, !has_judge_notices || command.take_judge_notices());
            if let Err(error) = &delivered {
                lines.push(format!("cpf: error: {error}"));
            }
            lines.extend(cache_summary(&report));
            lines.extend(debug_summary(&report));
            if let Some(replay) = &report.data().details.replay {
                if report.data().result.verdict == JobVerdict::BuildFailed {
                    lines.extend(build_summary(&report));
                }
                lines.extend(replay.human_lines());
            } else {
                lines.extend(command.summary(&report));
            }
            let lines = source_diagnostics(&report, lines);
            let writer = progress.expect("stderr writer");
            let finished = if kind == JobKind::Run {
                writer.finish_raw_lines(&lines)
            } else {
                writer.finish_lines(&lines)
            };
            if finished.is_err() {
                status = ExitCode::Internal;
            }
            // The report retains the lease through delivery and the summary.
            crate::storage::crash::barrier("job.after_delivery");
            Ok(signals.map_or(status, |signals| signals.finish(status)))
        }
        Err(error) => {
            if matches!(error, Error::Cli(_)) {
                return Err(error);
            }
            let base = transport::early_refusal(kind, &error);
            refusal.class = base.class;
            refusal.error = base.error;
            refusal.cancellation = cancel.cancellation();
            refusal.timing.finished_at = SystemTime::now();
            refusal.timing.duration = refusal
                .timing
                .finished_at
                .duration_since(refusal.timing.started_at)
                .unwrap_or_default();
            let status = exit_status(&ExitInputs {
                failure: Some(error.class()),
                cancellation: refusal.cancellation.is_some(),
                ..ExitInputs::default()
            });
            refusal.pre_delivery_exit = if status == ExitCode::Cancelled {
                crate::jobs::engine::pre_delivery_exit(
                    kind,
                    JobVerdict::Cancelled,
                    refusal.cancellation,
                    None,
                )
            } else {
                crate::jobs::engine::PreDeliveryExit {
                    code: status as i64,
                    reraise: None,
                }
            };
            let delivered = delivery
                .get_or_insert_with(Delivery::stdout)
                .refusal(&refusal, mode);
            let status = exit_status(&ExitInputs {
                failure: if error.class() == crate::error::FailureClass::Internal {
                    Some(error.class())
                } else {
                    delivered
                        .as_ref()
                        .err()
                        .map(Error::class)
                        .or(Some(error.class()))
                },
                cancellation: refusal.cancellation.is_some(),
                machine_output: mode.requested(),
                delivery_failed: delivered
                    .as_ref()
                    .err()
                    .is_some_and(|e| e.class() == crate::error::FailureClass::Delivery),
                ..ExitInputs::default()
            });
            let mut lines: Vec<_> = refusal
                .warnings
                .iter()
                .map(|w| format!("cpf: warning: {}", w.message))
                .collect();
            lines.push(format!("cpf: error: {error}"));
            if let Err(delivery_error) = &delivered {
                lines.push(format!("cpf: error: {delivery_error}"));
            }
            if let Some(progress) = progress {
                progress.finish_lines(&lines)?;
            } else {
                // No stderr worker exists yet; write directly, ignoring errors.
                let mut stderr = io::stderr().lock();
                for line in &lines {
                    let _ = writeln!(stderr, "{}", crate::color::diagnostic(line));
                }
            }
            Ok(signals.map_or(status, |signals| signals.finish(status)))
        }
    }
}

struct InvocationPlan {
    config: LoadedConfig,
    selected: Option<Selected>,
    presentation: Option<ReportPresentation>,
    target: Option<TargetPlan>,
    named: Option<CommandPlan>,
    tests: Vec<Identifier>,
    baseline: Baseline,
    replay: Option<Box<stress::ReplaySource>>,
    playback: Option<Box<playback::Plan>>,
}

fn problem_binding(selected: &Selected) -> ProblemBinding {
    ProblemBinding {
        dir: selected.dir.clone(),
        id: selected.identity.to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn plan_invocation(
    command: &impl JobCommand,
    root: &Path,
    cwd: &Path,
    problem: Option<&str>,
    profile: Option<String>,
    config_path: Option<PathBuf>,
    refusal: &mut wire::Refusal,
    judge_overrides: crate::config::judge_limits::Overrides,
) -> Result<Box<InvocationPlan>, Error> {
    let mut request = ConfigRequest {
        environment: Environment {
            home: std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(PathBuf::from),
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
            appdata: std::env::var_os("APPDATA"),
        },
        workspace_root: Some(root.to_owned()),
        config_path,
        current_dir: cwd.to_owned(),
        platform: Platform::host(),
        operation: command.operation(),
        profile: if command.declared_solution().is_some() {
            None
        } else {
            profile.clone()
        },
        deadline_ms: command.deadline_ms()?,
        ..ConfigRequest::default()
    };
    // Commands are declared at user/workspace level. Resolve their requirements
    // before attempting selection, so no saved selection or target is required
    // by an independent command.
    let initial = command.named().map(|_| {
        load_config(&ConfigRequest {
            profile: None,
            ..request.clone()
        })
    });
    let mut named = initial
        .as_ref()
        .zip(command.named())
        .map(|(initial, (name, _))| initial.command(name))
        .transpose()
        .map_err(|e| {
            refusal.diagnostics = diagnostics(&e.diagnostics);
            Error::Config(e.to_string())
        })?;
    let selected = if named.as_ref().is_none_or(|p| p.context.problem) || problem.is_some() {
        match selection::resolve(root, cwd, problem) {
            // A command whose fields require a problem, run without one, is
            // missing context: a plan error (C §5.2, §8.1; report §5.1 row 7).
            Err(error @ selection::SelectionError::NoSelection { .. }) if named.is_some() => {
                return Err(Error::Config(format!(
                    "command {:?} requires a selected problem: {}",
                    command.named().map_or("", |(name, _)| name),
                    error
                )));
            }
            result => Some(result?),
        }
    } else {
        None
    };
    let presentation = selected.as_ref().map(problem_metadata).transpose()?;
    refusal.problem =
        selected
            .as_ref()
            .zip(presentation.as_ref())
            .map(|(p, r)| crate::jobs::engine::Problem {
                identity: p.identity.to_string(),
                name: r.problem_name.clone(),
                kind: r.problem_kind.clone(),
                dir: p.dir.clone(),
            });
    if let Some(selected) = &selected {
        request = selected.config_request(request);
    }
    let config = match initial {
        Some(initial) if selected.is_none() => initial,
        _ => load_config(&request),
    };
    // Surface all loader errors even when another target rule (for example
    // an unsupported problem kind) would also refuse this invocation.
    if config.has_errors() {
        let error = crate::config::ConfigErrors {
            diagnostics: config.diagnostics().to_vec(),
        };
        refusal.diagnostics = diagnostics(&error.diagnostics);
        return Err(Error::Config(error.to_string()));
    }
    if let Some((name, _)) = command.named() {
        named = Some(config.command(name).map_err(|e| {
            refusal.diagnostics = diagnostics(&e.diagnostics);
            Error::Config(e.to_string())
        })?);
    }
    if config
        .judging()
        .map_err(|e| Error::Config(e.to_string()))?
        .is_some_and(|c| c.persistent())
    {
        persistent::validate(
            command.kind(),
            command.jobs(),
            command.transcript_playback().is_some(),
            command.playback_interactor(),
            named.as_ref().is_some_and(|p| p.for_each_test.value),
        )?;
    }
    if presentation
        .as_ref()
        .is_some_and(|r| r.problem_kind == "run_twice")
    {
        if command.kind() == JobKind::Run {
            return Err(Error::Config("run-twice needs cpf test".into()));
        }
        if command.declared_solution().is_some() {
            return Err(Error::Config(
                "interactor-test does not support run-twice problems".into(),
            ));
        }
        if named.as_ref().is_some_and(|p| p.for_each_test.value) {
            return Err(Error::Config(
                "cmd with for_each_test on a run-twice problem is unsupported in this version"
                    .into(),
            ));
        }
    }
    if named
        .as_ref()
        .is_none_or(|p| p.needs_build.value || p.for_each_test.value)
    {
        if presentation
            .as_ref()
            .is_some_and(|r| r.problem_kind == "output_only")
            && (command.kind() != JobKind::Test
                || command.declared_solution().is_some()
                || named.is_some())
        {
            return Err(Error::Config("the problem is output-only".into()));
        }
        if let Some(presentation) = presentation.as_ref().filter(|r| {
            !matches!(
                r.problem_kind.as_str(),
                "batch" | "interactive" | "output_only" | "run_twice"
            )
        }) {
            return Err(Error::Config(format!(
                "problem kind {:?}: build/test/run unsupported in this version",
                presentation.problem_kind
            )));
        }
        if named.as_ref().is_some_and(|p| p.for_each_test.value)
            && (presentation
                .as_ref()
                .is_some_and(|r| r.problem_kind == "interactive")
                || config
                    .judging()
                    .map_err(|e| Error::Config(e.to_string()))?
                    .is_some_and(|c| c.kind.value == crate::report::CheckMode::Interactive))
        {
            return Err(Error::Config(
                "cmd with for_each_test on an interactive problem is unsupported in this version"
                    .into(),
            ));
        }
    }

    let needs_target = named.as_ref().is_none_or(|p| {
        p.needs_build.value
            || p.stage
                .deferred
                .iter()
                .any(|v| v.placeholder == crate::config::Placeholder::Entry)
    });
    let mut target = if command.playback_interactor() {
        let settings = config
            .judging()
            .map_err(|e| Error::Config(e.to_string()))?
            .and_then(|c| c.interactive.as_ref())
            .ok_or_else(|| {
                Error::Config("interactor playback requires an interactive problem".into())
            })?;
        let mut target = TargetPlan::for_role(&settings.interactor);
        // Normal sessions give I the current solution deadline plus its allowance.
        // An interactor-only problem can omit the solution declaration entirely.
        let wall = command.deadline_ms()?.unwrap_or_else(|| {
            config
                .target()
                .map_or(target.run.deadline.milliseconds.value, |s| {
                    s.run.deadline.milliseconds.value
                })
        });
        target.run.deadline.milliseconds.value =
            wall.saturating_add(settings.interactor_allowance_ms.value);
        Some(target)
    } else if let Some((list, index)) = command.declared_solution() {
        if presentation
            .as_ref()
            .is_none_or(|p| p.problem_kind != "interactive")
        {
            return Err(Error::Config(
                "interactor-test requires an interactive problem".into(),
            ));
        }
        Some(config.interactor_target(list, index, profile)?)
    } else {
        needs_target
            .then(|| config.target())
            .transpose()
            .map_err(|e| {
                refusal.diagnostics = diagnostics(&e.diagnostics);
                Error::Config(e.to_string())
            })?
    };
    if named.is_none()
        && !command.playback_interactor()
        && matches!(
            command.kind(),
            JobKind::Test | JobKind::Run | JobKind::Stress | JobKind::Submit
        )
    {
        if let Some(target) = &mut target {
            crate::judge_limits::plan(
                target,
                presentation.as_ref().and_then(|p| p.published_limits),
                judge_overrides,
                Platform::host(),
                &crate::supervisor::capabilities(),
            );
        }
    }
    let mut presentation = presentation;
    if let Some((list, index)) = command.declared_solution() {
        if let Some(presentation) = &mut presentation {
            presentation.target_name = Some(format!("{list}-{}", index + 1));
        }
    }
    // Group selection errors are phase-2 refusals, also on unsupported
    // platforms. Other catalog/selection failures keep their existing
    // precedence: Windows does not enter phase 3 or open test data.
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        // Recorded-source and hash checks belong after the platform refusal.
        if named.is_none()
            && command.kind() == JobKind::Test
            && command.rerun_job().is_none()
            && command.transcript_playback().is_none()
        {
            if let Err(Error::Config(message)) = command.select_tests(
                selected.as_ref().expect("selection"),
                &config,
                target.as_ref().expect("target"),
            ) {
                return Err(Error::Config(message));
            }
        }
        return Err(Error::Infrastructure(
            "unsupported platform: build/test/run/cmd execution requires Linux or macOS".into(),
        ));
    }
    if let Some(options) = command.transcript_playback() {
        let playback = playback::Plan::load(
            command.kind(),
            root,
            selected.as_ref().expect("playback selection"),
            &config,
            target.as_ref().expect("playback target"),
            options,
            command.playback_interactor(),
        )?;
        let baseline = Baseline::capture();
        if !playback.preserved() {
            let selected = selected.as_ref().expect("playback selection");
            let retention = config
                .retention()
                .map_err(|e| Error::Config(e.to_string()))?;
            preflight(
                selected,
                target.as_ref().expect("target"),
                &baseline,
                &problem_binding(selected),
                retention.build_bytes.value,
                None,
            )?;
        }
        return Ok(Box::new(InvocationPlan {
            config,
            selected,
            presentation,
            target,
            named: None,
            tests: Vec::new(),
            baseline,
            replay: None,
            playback: Some(playback),
        }));
    }
    let replay = command
        .replay()
        .map(|(id, binaries)| {
            stress::ReplaySource::load(
                selected.as_ref().expect("stress selection"),
                id,
                binaries,
                config
                    .problem_kind()
                    .map_err(|e| Error::Config(e.to_string()))?,
            )
        })
        .transpose()?;
    if replay.is_none() {
        command.stress_schedule(&config)?;
        command.stress_shrink(&config)?;
    }
    if let Some(replay) = replay.as_deref().filter(|r| r.binaries) {
        replay.validate_programs(&config, target.as_ref().expect("stress target"))?;
    } else if command.kind() == JobKind::Stress {
        stress::preflight_roles(
            &config,
            selected.as_ref().expect("stress selection"),
            target.as_ref().expect("stress target"),
        )?;
    }
    let (tests, command_tests) = if let Some(named) = &named {
        let entries = if named.for_each_test.value {
            let selected = selected.as_ref().expect("test context");
            TestStore::new(selected.dir.clone())
                .catalog()
                .map_err(Error::Workspace)?
                .entries
                .into_iter()
                .filter(|t| t.enabled)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        (
            entries.iter().map(|t| t.id.clone()).collect::<Vec<_>>(),
            entries,
        )
    } else {
        (
            command.select_tests(
                selected.as_ref().expect("selection"),
                &config,
                target.as_ref().expect("target"),
            )?,
            Vec::new(),
        )
    };
    // File-set failures decide before answer absence, so their answer policy
    // is checked against successful captures during preparation.
    // Other targets retain the ordinary pre-admission answer check.
    if command.kind() == JobKind::Test
        && target
            .as_ref()
            .is_none_or(|target| target.output_only.is_none())
    {
        if let Some(check) = config
            .judging()
            .map_err(|e| Error::Config(e.to_string()))?
            .filter(|check| check.answer.value == crate::report::AnswerPolicy::File)
        {
            let catalog = TestStore::new(selected.as_ref().expect("test selection").dir.clone())
                .catalog()
                .map_err(Error::Workspace)?;
            let selected_ids: std::collections::BTreeSet<_> =
                tests.iter().map(|id| id.as_str()).collect();
            crate::jobs::plan::validate_answer_presence(
                check,
                catalog
                    .entries
                    .iter()
                    .filter(|entry| selected_ids.contains(entry.id.as_str()))
                    .filter(|entry| match check.effective_override(entry.id.as_str()) {
                        Some(crate::config::CheckOverride::Compare(_)) => false,
                        Some(crate::config::CheckOverride::Checker(_)) => true,
                        None => check.kind.value != crate::report::CheckMode::Compare,
                    })
                    .map(|entry| {
                        (
                            entry.id.to_string(),
                            !matches!(entry.answer, crate::tests_store::Answer::Absent),
                        )
                    }),
            )
            .map_err(Error::Config)?;
        }
    }
    let build = named.as_ref().is_none_or(|p| p.needs_build.value)
        && target.as_ref().is_some_and(|t| t.build.is_some());
    let primary = if let Some(named) = &named {
        planned_command_runs(named, tests.len(), build)?
    } else {
        tests
            .len()
            .checked_add(usize::from(command.kind() == JobKind::Run))
    };
    if primary.is_none_or(|count| exceeds_run_cap(count, build)) {
        return Err(Error::Config(
            "planned runs exceed the 10 000 execution cap".into(),
        ));
    }
    if command.kind() == JobKind::Test {
        if let Some(check) = config.judging().map_err(|e| Error::Config(e.to_string()))? {
            if let Some(target) = &target {
                crate::jobs::plan::validate_test_plan(
                    target,
                    Some(&check.selected(&tests)),
                    tests.len(),
                    0,
                    false,
                )
                .map_err(|e| Error::Config(e.to_string()))?;
            }
        }
    }
    // Role limits are phase-3 configuration checks, before registration or
    // capture, just as for the invocation's own stages. Preparation repeats
    // this against the frozen role plans.
    if command.kind() == JobKind::Test {
        if let Some(check) = config.judging().map_err(|e| Error::Config(e.to_string()))? {
            let check = check.selected(&tests);
            for (name, spec) in crate::storage::inputs::roles::declarations(&check) {
                let target = Box::new(TargetPlan::for_role(spec));
                for stage in target.build.iter().chain(std::iter::once(&target.run)) {
                    let errors = crate::exec::limit_errors(&stage.limits);
                    if !errors.is_empty() {
                        return Err(Error::Config(format!(
                            "{} role: {}",
                            name.wire_token(),
                            errors.join("\n")
                        )));
                    }
                }
            }
        }
    }
    if let Some(target) = target.as_ref().filter(|t| t.output_only.is_some()) {
        let selected = selected.as_ref().expect("file target selection");
        let catalog = TestStore::new(selected.dir.clone())
            .catalog()
            .map_err(Error::Workspace)?;
        let mapping = crate::storage::outputs::mapping(target, &catalog)?;
        if command.kind() == JobKind::Test {
            let selected_ids: std::collections::BTreeSet<_> =
                tests.iter().map(Identifier::as_str).collect();
            let disabled: Vec<_> = catalog
                .entries
                .iter()
                .filter(|entry| !entry.enabled && selected_ids.contains(entry.id.as_str()))
                .map(|entry| entry.id.to_string())
                .collect();
            if !disabled.is_empty() {
                return Err(Error::Config(format!(
                    "disabled output-only tests have no output path to judge: {}",
                    disabled.join(", ")
                )));
            }
        }
        crate::storage::outputs::preflight(
            &selected.dir,
            &mapping,
            &catalog,
            target.run.stdout.bytes.value,
        )?;
    }
    let baseline = Baseline::capture();
    let retention = config
        .retention()
        .map_err(|e| Error::Config(e.to_string()))?;
    let bindings = if let Some(target) = target.as_ref().filter(|target| {
        target.output_only.is_none()
            && named.as_ref().is_none_or(|p| p.needs_build.value)
            && !replay.as_ref().is_some_and(|r| r.binaries)
    }) {
        let selected = selected.as_ref().expect("target selection");
        Some(preflight(
            selected,
            target,
            &baseline,
            &problem_binding(selected),
            retention.build_bytes.value,
            (command.kind() == JobKind::Stress).then_some("candidate"),
        )?)
    } else {
        None
    };
    if let Some(named) = &named {
        let job = root.join(".cpforge/runs/00000000000000000-0000000000000000");
        let frozen = command_tests
            .iter()
            .map(|t| {
                (
                    t.id.to_string(),
                    TestBinding {
                        input: job.join("inputs").join(format!("{}.in", t.id)),
                        answer: matches!(t.answer, crate::tests_store::Answer::Named(_))
                            .then(|| job.join("inputs").join(format!("{}.ans", t.id))),
                    },
                )
            })
            .collect::<Vec<_>>();
        command_request(
            named,
            command.named().expect("named").1,
            CommandInputs {
                job: &job,
                workspace: root,
                problem: selected.as_ref().map(problem_binding),
                target: target.as_ref(),
                bindings,
                tests: &frozen,
                baseline: &baseline,
            },
        )?;
    }
    Ok(Box::new(InvocationPlan {
        config,
        selected,
        presentation,
        target,
        named,
        tests,
        baseline,
        replay,
        playback: None,
    }))
}

fn planned_command_runs(
    plan: &CommandPlan,
    tests: usize,
    build: bool,
) -> Result<Option<usize>, Error> {
    if plan.for_each_test.value && tests == 0 {
        return Err(Error::Config(
            "for_each_test requires at least one enabled test".into(),
        ));
    }
    let count = if plan.for_each_test.value { tests } else { 1 };
    let primary = usize::try_from(plan.repeat.value)
        .ok()
        .and_then(|repeat| count.checked_mul(repeat));
    if primary.is_none_or(|count| exceeds_run_cap(count, build)) {
        return Err(Error::Config(
            "planned runs exceed the 10 000 execution cap".into(),
        ));
    }
    Ok(primary)
}

struct CommandInputs<'a> {
    job: &'a Path,
    workspace: &'a Path,
    problem: Option<ProblemBinding>,
    target: Option<&'a TargetPlan>,
    bindings: Option<TargetBindings>,
    tests: &'a [(String, TestBinding)],
    baseline: &'a Baseline,
}

fn command_request(
    plan: &CommandPlan,
    extra: &[OsString],
    inputs: CommandInputs<'_>,
) -> Result<JobRequest, Error> {
    use crate::jobs::engine::{CommandKind, Iteration, Recipe, Role};
    let mut iterations = Vec::new();
    let mut errors = crate::exec::limit_errors(&plan.stage.limits);
    let tests: Vec<_> = if plan.for_each_test.value {
        inputs.tests.iter().map(Some).collect()
    } else {
        vec![None]
    };
    for test in tests {
        for iteration in 1..=plan.repeat.value {
            let result = (|| {
                let context = Context::command(
                    plan,
                    InvocationDirs {
                        run_cwd: inputs.job.join("run/cwd"),
                        problem: inputs.problem.clone(),
                        workspace: Some(inputs.workspace.to_owned()),
                    },
                    CommandBindings {
                        target: inputs.bindings.clone(),
                        test: test.map(|(_, t)| t.clone()),
                        iteration: plan
                            .stage
                            .explicit_fields
                            .contains("repeat")
                            .then(|| NonZeroU64::new(iteration).expect("positive iteration")),
                        language: inputs.target.map(LanguageBinding::from_target),
                    },
                )
                .map_err(|e| e.to_string())?;
                let prepared = exec::prepare(
                    &plan.stage,
                    &context,
                    inputs.baseline,
                    Platform::host(),
                    extra,
                )
                .map_err(|e| e.to_string())?;
                let resolution = exec::resolve(prepared, &NativeProbe, Platform::host())
                    .map_err(|e| e.to_string())?;
                let recipe = match resolution {
                    Resolution::Resolved(stage) => {
                        stage
                            .launch_command(Platform::host())
                            .map_err(|e| e.to_string())?;
                        Recipe::Resolved(Box::new(stage))
                    }
                    Resolution::AwaitingProducer(stage) => Recipe::Deferred(Box::new(stage)),
                };
                Ok::<_, String>(Iteration {
                    role: Role::Command {
                        test: test.map(|(id, _)| id.clone()),
                        iteration: iteration as u32,
                    },
                    recipe,
                    stdin: test
                        .filter(|_| plan.stdin.value == Stdin::Test)
                        .map(|(_, t)| t.input.clone()),
                    depends_on_build: plan.needs_build.value,
                })
            })();
            match result {
                Ok(iteration) => iterations.push(iteration),
                Err(error) => errors.push(format!(
                    "test {} iteration {iteration}: {error}",
                    test.map_or("(none)", |(id, _)| id.as_str())
                )),
            }
        }
    }
    if !errors.is_empty() {
        return Err(Error::Config(errors.join("\n")));
    }
    Ok(JobRequest::Iterations {
        kind: CommandKind::Cmd,
        iterations,
        needs_build: plan.needs_build.value,
        keep_going: plan.keep_going.value,
    })
}

pub(crate) fn problem_metadata(selected: &Selected) -> Result<ReportPresentation, Error> {
    let path = selected.dir.join("problem.toml");
    let record = crate::storage::read_user_record(&path, 1, |document| {
        let kind = document.get("problem").and_then(|p| p.get("kind"));
        let kind = kind
            .map(|v| v.as_str().ok_or("problem.kind must be a string"))
            .transpose()?
            .unwrap_or("batch");
        Ok::<_, String>(ReportPresentation {
            problem_name: selected.identity.name().as_str().into(),
            problem_kind: kind.into(),
            target_name: None,
            published_limits: document
                .get("problem")
                .and_then(|p| p.get("limits"))
                .map(|limits| {
                    (
                        limits
                            .get("time_ms")
                            .and_then(|v| v.as_integer())
                            .and_then(|v| u32::try_from(v).ok()),
                        limits
                            .get("memory_bytes")
                            .and_then(|v| v.as_integer())
                            .and_then(|v| u64::try_from(v).ok()),
                    )
                }),
        })
    });
    selection::record_result(record)
        .map_err(|e| Error::Workspace(format!("{}: {e}", path.display())))
}

fn admission_observations(
    refusal: &mut wire::Refusal,
    report: &crate::storage::admission::AdmissionReport,
) {
    refusal.warnings = crate::jobs::engine::warnings::admission(report)
        .iter()
        .filter_map(|w| wire::engine_warning(w, None).ok())
        .collect();
    if let (Some(dir), Some(sequence)) = (&report.created_dir, &report.allocated) {
        if let Some(id) = dir
            .file_name()
            .and_then(|v| v.to_str())
            .and_then(|v| crate::storage::job::JobId::parse(v).ok())
        {
            refusal.job = Some(JobIdentity {
                id,
                dir: dir.clone(),
                sequence: sequence.clone(),
                kind: refusal.command,
            });
        }
    }
}

fn diagnostics(values: &[crate::config::Diagnostic]) -> Vec<wire::Diagnostic> {
    values
        .iter()
        .map(|d| wire::Diagnostic {
            file: Some(d.origin.file.clone()),
            key: (!d.origin.key_path.is_empty()).then(|| d.origin.key_path.clone()),
            line: d.origin.line.and_then(|n| u32::try_from(n).ok()),
            col: d.origin.col.and_then(|n| u32::try_from(n).ok()),
            message: d.message.clone(),
        })
        .collect()
}

fn check_cancel(cancel: &CancelState) -> Result<(), Error> {
    if cancel.cancellation().is_some() {
        Err(Error::Cancelled("job cancelled before readiness".into()))
    } else {
        Ok(())
    }
}

fn ready_error(error: ReadyError) -> Error {
    match error {
        ReadyError::Plan(_)
        | ReadyError::Guard(_)
        | ReadyError::JudgingPlan(_)
        | ReadyError::Judging(_) => Error::Config(error.to_string()),
        ReadyError::WrongJob { .. } | ReadyError::WrongTarget | ReadyError::FailedInputs => {
            Error::Internal(error.to_string())
        }
        ReadyError::Freeze(_) | ReadyError::Storage(_) => Error::Workspace(error.to_string()),
    }
}

pub(crate) fn preflight(
    selected: &Selected,
    target: &TargetPlan,
    baseline: &Baseline,
    problem: &ProblemBinding,
    build_bytes: u64,
    iteration_role: Option<&str>,
) -> Result<TargetBindings, Error> {
    for stage in target.build.iter().chain(std::iter::once(&target.run)) {
        let errors = exec::limit_errors(&stage.limits);
        if !errors.is_empty() {
            return Err(Error::Config(errors.join("\n")));
        }
    }
    // Same depth and spelling as a real job, without creating any storage.
    // The actual plan is checked again after capture; this is not a capability.
    let job = selected
        .root
        .join(".cpforge/runs/00000000000000000-0000000000000000");
    let cwd = if target.build.is_some() {
        job.join("build").join("cwd")
    } else if let Some(role) = iteration_role {
        job.join("iterations").join(format!("0.{role}")).join("cwd")
    } else {
        job.join("run").join("cwd")
    };
    let outputs = job.join("builds").join("b00000");
    let plan = build::preflight_target(
        target,
        PlanInputs {
            sources: target
                .sources
                .iter()
                .map(|file| {
                    file.value
                        .components()
                        .iter()
                        .fold(job.join("inputs/src"), |p, c| p.join(c))
                })
                .collect(),
            dirs: InvocationDirs {
                run_cwd: cwd,
                problem: Some(problem.clone()),
                workspace: Some(selected.root.clone()),
            },
            baseline: baseline.clone(),
            platform: Platform::host(),
            build_bytes,
            probe: &NativeProbe,
        },
        target.build.as_ref().map(|_| outputs.as_path()),
    )
    .map_err(|e| Error::Config(e.to_string()))?;
    let (stage, arguments) = plan.source_stage();
    crate::jobs::guard::check_capture(
        target.build.as_ref().unwrap_or(&target.run),
        arguments,
        &stage.cwd,
        &selected.root,
        &job,
        Platform::host(),
    )
    .map_err(|e| Error::Config(e.to_string()))?;
    Ok(plan.command_bindings())
}

fn execute(
    engine: Engine<'_>,
    runtime: &tokio::runtime::Runtime,
    persistence: &mut JobPersistence,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    executor: &mut crate::jobs::engine::SupervisorExecutor,
    hooks: &mut dyn PhaseHooks,
) -> Result<Arc<FinalizedReport>, Error> {
    let mut retirement = crate::jobs::engine::stress::NoRetirementHooks;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let report = if engine.kind() == JobKind::Stress {
            runtime.block_on(Box::pin(engine.run_stress(
                executor,
                persistence,
                &mut retirement,
            )))
        } else {
            runtime.block_on(Box::pin(engine.run(executor, persistence, hooks)))
        };
        #[cfg(feature = "storage-test-hooks")]
        if let Some(path) = std::env::var_os("CPF_STORAGE_PERSISTENCE_STATS") {
            let stats = persistence.stats();
            let samples: Vec<_> = stats
                .service_cycles
                .iter()
                .map(|d| d.as_micros().to_string())
                .collect();
            let bytes = serde_json::to_vec(&serde_json::json!({
                "peak_credits": stats.peak_credits,
                "credit_wait_us": stats.credit_wait.as_micros().to_string(),
                "service_cycles_us": samples,
                "last_write": stats.last_write,
                "settlement_to_finished_us": stats.settlement_elapsed.map(|d| d.as_micros().to_string()),
            })).expect("test statistics encode");
            std::fs::write(path, bytes).expect("test statistics publish");
        }
        Ok(report)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (engine, runtime, persistence, hooks, &mut retirement);
        Err(Error::Infrastructure(
            "unsupported execution platform".into(),
        ))
    }
}

pub(crate) fn final_warnings(report: &FinalizedReport) -> Vec<String> {
    final_warnings_for(report, true)
}

fn final_warnings_for(report: &FinalizedReport, judge_notices: bool) -> Vec<String> {
    use crate::jobs::engine::Warning;
    // The report's `warnings` list (§4.10): engine warnings, then the job's
    // own, then a late cancellation, at most 24, the rest counted. The final
    // allowance of report contract §8 holds exactly these lines.
    let data = report.data();
    let judge_policy = data
        .details
        .target
        .as_ref()
        .and_then(|t| t.judge_limits.as_ref());
    let render = |w: &Warning| {
        wire::engine_warning(w, data.result.cancellation)
            .map_or_else(|e| format!("cpf: warning: {e}"), |w| warnings::line(&w))
    };
    let late = |w: &&Warning| matches!(w, Warning::LateCancellation);
    let mut lines: Vec<_> = data
        .warnings
        .iter()
        .filter(|w| !late(w))
        .map(render)
        .chain(
            data.details
                .warnings
                .iter()
                .map(|w| format!("cpf: warning: {}", w.message)),
        )
        .chain(data.warnings.iter().filter(late).map(render))
        .take(24)
        .collect();
    if let Some(policy) = judge_policy {
        if judge_notices {
            lines.extend(
                crate::judge_limits::notices(policy)
                    .into_iter()
                    .map(|message| format!("cpf: warning: {message}")),
            );
        }
        let observations: Vec<_> = data
            .executions
            .iter()
            .map(|execution| {
                let id = match &execution.plan.role {
                    crate::jobs::engine::Role::Test { test }
                    | crate::jobs::engine::Role::Pass { test, .. } => test.as_str(),
                    _ => "solution",
                };
                (id, crate::judge_limits::for_execution(policy, execution))
            })
            .filter(|(_, over)| !over.is_empty())
            .collect();
        let count = observations.len();
        if count > 0 {
            lines.push(format!(
                "Judge limit warnings ({count} {}):",
                if count == 1 { "run" } else { "runs" }
            ));
            for (id, over) in observations {
                for observation in over {
                    lines.push(crate::judge_limits::warning(id, &observation));
                }
            }
        }
    }
    if let Some(internal) = &data.result.internal {
        let locus = match &internal.locus {
            crate::report::InternalLocus::Phase { phase } => format!("phase {phase}"),
            crate::report::InternalLocus::Execution { index } => format!("execution {index}"),
            crate::report::InternalLocus::Test { test } => format!("test {test}"),
            locus => locus.wire_token().into(),
        };
        lines.push(format!(
            "cpf: internal error: {} ({}, {locus}); report: {}",
            data.details.internal_message,
            internal.invariant.wire_token(),
            data.job.dir.join("report.json").display(),
        ));
    }
    let overflow = (data.warnings.len() + data.details.warnings.len()).saturating_sub(24);
    let dropped = data
        .details
        .warnings_dropped
        .saturating_add(overflow.min(u32::MAX as usize) as u32);
    if dropped != 0 {
        lines.push(format!("cpf: warning: {dropped} further warnings dropped"));
    }
    match report.persistence() {
        ReportPersistence::Failed { message, .. } => lines.push(format!(
            "cpf: warning: report persistence failed: {message}"
        )),
        ReportPersistence::Published {
            uncertain,
            cleanup_pending,
            ..
        } => {
            if *uncertain {
                lines.push("cpf: warning: report durability uncertain".into());
            }
            if *cleanup_pending {
                lines.push("cpf: warning: report temporary cleanup pending".into());
            }
        }
        ReportPersistence::Refusal => {}
    }
    lines
}

fn debug_summary(report: &FinalizedReport) -> Vec<String> {
    let Some(debug) = report
        .data()
        .details
        .target
        .as_ref()
        .and_then(|t| t.debug.as_ref())
    else {
        return Vec::new();
    };
    // Stress prints its findings with the result before the engine closes progress.
    if report.data().command == JobKind::Stress {
        return Vec::new();
    }
    let mut lines = debug.human_lines(|finding| {
        finding
            .execution
            .and_then(|index| report.data().executions.get(index as usize))
            .is_some_and(|e| e.result.class != Some(RunClass::ExitedZero))
    });
    let wall = report.data().executions.iter().any(|e| {
        e.plan.stage == crate::jobs::engine::Stage::Run
            && e.result.class == Some(RunClass::WallDeadline)
    }) || report.data().details.stress.as_ref().is_some_and(|stress| {
        stress
            .classes
            .iter()
            .flatten()
            .flat_map(|class| &class.diagnostics)
            .any(|diag| {
                diag.decision.class == crate::jobs::engine::stress::IterationClass::CandidateFailure
                    && diag.decision.reason == "wall_deadline"
            })
    });
    if debug.safety_deadline && wall {
        lines.push("TLE  debug safety deadline".into());
    }
    lines
}

pub(crate) fn cache_summary(report: &FinalizedReport) -> Vec<String> {
    let mut lines = Vec::new();
    let data = report.data();
    if let Some(cache) = data
        .build
        .as_ref()
        .and_then(|build| build.cache.as_ref())
        .filter(|cache| cache.hit)
    {
        lines.push(format!(
            "build: OK (cache hit {}, from {})",
            cache.key,
            cache.source_job.as_deref().expect("hit source")
        ));
    }
    for role in &data.details.roles {
        if let Some(cache) = role
            .build
            .as_ref()
            .and_then(|build| build.cache.as_ref())
            .filter(|cache| cache.hit)
        {
            let name = role
                .name
                .as_ref()
                .map_or(String::new(), |name| format!(" {name}"));
            lines.push(format!(
                "{}{name} build: OK (cache hit {}, from {})",
                crate::human::human(role.role.wire_token()),
                cache.key,
                cache.source_job.as_deref().expect("hit source")
            ));
        }
    }
    lines
}

pub(crate) fn source_diagnostics(report: &FinalizedReport, lines: Vec<String>) -> Vec<String> {
    let data = report.data();
    let Some(problem) = &data.problem else {
        return lines;
    };
    if data.result.verdict != JobVerdict::BuildFailed {
        return lines;
    }
    let captured = data.job.dir.join("inputs").join("src");
    lines
        .into_iter()
        .map(|line| {
            crate::human::source_diagnostic(&line, &captured, &problem.dir, &data.workspace)
        })
        .collect()
}

pub(crate) fn build_summary(report: &FinalizedReport) -> Vec<String> {
    let data = report.data();
    let context = DisplayContext {
        cleanup_unverified: data
            .warnings
            .iter()
            .any(|w| matches!(w, crate::jobs::engine::Warning::CleanupUnverified { .. })),
        invariant: data.result.internal.as_ref().map(|i| i.invariant),
        ..DisplayContext::default().with_execution(
            data.build
                .as_ref()
                .and_then(|b| {
                    b.execution
                        .and_then(|index| data.executions.get(index as usize))
                })
                .and_then(|e| e.evidence.as_deref()),
        )
    };
    let subject = if data.result.verdict != JobVerdict::InternalError {
        data.build
            .as_ref()
            .map_or(LabelSubject::Job(data.result.verdict), |build| {
                LabelSubject::Build(&build.result)
            })
    } else {
        LabelSubject::Job(data.result.verdict)
    };
    if data.result.verdict == JobVerdict::BuildFailed
        && data
            .build
            .as_ref()
            .is_none_or(|build| build.result == BuildResult::Succeeded)
    {
        return role_build_failures(report);
    }
    let display = label(subject, &context);
    let mut parts = vec![
        display
            .token
            .map_or("", |token| crate::human::verdict(token.wire_token()))
            .to_owned(),
    ];
    if data
        .target
        .as_ref()
        .is_some_and(|target| target.build.is_none())
    {
        parts.push("nothing was compiled (build-free target)".into());
    }
    for qualifier in display.qualifiers {
        parts.push(match qualifier {
            Qualifier::BuildCause(BuildCause::Run(RunClass::NonzeroExit { code })) => {
                format!("compiler exited with code {code}")
            }
            Qualifier::BuildCause(cause) => crate::human::human(cause.wire_token()),
            Qualifier::MemoryEvidence(text) => text,
            other => other
                .fixed_text()
                .map_or_else(|| crate::human::human(other.wire_token()), str::to_owned),
        });
    }
    let mut lines = Vec::new();
    if let Some(build) = &data.build {
        if build.result == BuildResult::Succeeded {
            parts.push(format!(
                "artifacts: {}",
                build
                    .artifacts
                    .iter()
                    .map(|name| name.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if let Some(execution) = build
            .execution
            .and_then(|index| data.executions.get(index as usize))
        {
            if let Some(ExecutionRecord::Started(root)) = execution.evidence.as_deref() {
                if data.result.verdict == JobVerdict::BuildFailed {
                    for capture in [root.stdout.as_ref(), root.stderr.as_ref()]
                        .into_iter()
                        .flatten()
                    {
                        lines.extend(captured_lines(capture));
                    }
                }
            }
        }
    }
    if data.result.cancellation.is_some() && data.result.verdict != JobVerdict::Cancelled {
        parts.push("(interrupted after completion)".into());
    }
    lines.push(parts.join(" | "));
    lines.extend(role_build_failures(report));
    lines
}

/// Execute the captured on-switch plan after the selection transaction ended.
/// Selection is already committed: ordinary admission/execution failures warn.
pub(crate) fn switch_hooks(
    selected: &Selected,
    config: LoadedConfig,
    shared_cancel: Option<CancelState>,
) -> ExitCode {
    let standalone = shared_cancel.is_none();
    // Each hook job freezes its own verdict; invocation cancellation stays live.
    let cancel = shared_cancel.map_or_else(CancelState::new, |cancel| cancel.job_state());
    let mut signals = None;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || -> Result<Option<Arc<FinalizedReport>>, Error> {
            let plans = config
                .hooks()
                .map_err(|e| Error::Config(e.to_string()))?
                .on_switch;
            if plans.is_empty() {
                return Ok(None);
            }
            let baseline = Baseline::capture();
            if let Err(reason) =
                crate::hooks::authorize(config.hook_settings(), &selected.root, &baseline)
            {
                crate::stderrln!("cpf: warning: hooks_disabled: {reason}");
                return Ok(None);
            }
            if !cfg!(any(target_os = "linux", target_os = "macos")) {
                crate::stderrln!("cpf: warning: hooks are unsupported on this platform");
                return Ok(None);
            }
            let dummy = selected
                .root
                .join(".cpforge/runs/00000000000000000-0000000000000000");
            crate::hooks::prepare(
                &plans,
                "on_switch",
                &dummy,
                &selected.root,
                problem_binding(selected),
                &baseline,
            )?;
            let retention = config
                .retention()
                .map_err(|e| Error::Config(e.to_string()))?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| Error::Infrastructure(format!("hook runtime: {e}")))?;
            if standalone {
                signals = Some(
                    CancelSignals::install(cancel.clone())
                        .map_err(|e| Error::Infrastructure(format!("signal listener: {e}")))?,
                );
            }
            check_cancel(&cancel)?;
            let lock = WorkspaceLock::new(&selected.root)?;
            let registered = register_job(
                lock.acquire("switch hooks")?,
                PrunePolicy::new(retention.keep_jobs.value, retention.workspace_bytes.value),
                retention.job_bytes.value,
                SystemTime::now(),
            )
            .map_err(|e| Error::Workspace(e.to_string()))?;
            let mut ready = crate::jobs::prepare_command_job(
                registered,
                selected.root.clone(),
                Some((problem_binding(selected), problem_metadata(selected)?)),
                &[],
            )
            .map_err(ready_error)?;
            ready.cwd_bytes = Some(retention.cwd_bytes.value);
            let iterations = crate::hooks::prepare(
                &plans,
                "on_switch",
                &ready.dir,
                &selected.root,
                problem_binding(selected),
                &baseline,
            )?;
            let request = JobRequest::Iterations {
                kind: crate::jobs::engine::CommandKind::Hook,
                iterations,
                needs_build: false,
                keep_going: true,
            };
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            let (mut executor, persistence_credit) =
                crate::jobs::engine::SupervisorExecutor::start_job()
                    .map(|(executor, credit)| (executor, Some(credit)))
                    .map_err(|e| Error::Infrastructure(format!("creation worker: {e:?}")))?;
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let persistence_credit = None;
            let mut persistence = JobPersistence::for_execution(&ready, persistence_credit)
                .map_err(|e| Error::Infrastructure(format!("persistence worker: {e}")))?;
            let engine = Engine::with_cancellation(ready, request, cancel.clone())
                .map_err(|e| Error::Config(e.to_string()))?;
            execute(
                engine,
                &runtime,
                &mut persistence,
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                &mut executor,
                &mut NoHooks,
            )
            .map(Some)
        },
    ));
    let status = match outcome {
        Ok(Ok(Some(report))) => {
            crate::process::freeze_report();
            // Replay retained streams only to stderr. Both stream budgets and
            // supervisor deadlines remain those of the hook's execution spec.
            let mut stderr = io::stderr().lock();
            for execution in &report.data().executions {
                if let Some(ExecutionRecord::Started(root)) = execution.evidence.as_deref() {
                    for capture in [root.stdout.as_ref(), root.stderr.as_ref()]
                        .into_iter()
                        .flatten()
                    {
                        if let Some(file) = capture
                            .sink
                            .as_ref()
                            .and_then(|path| std::fs::File::open(path).ok())
                        {
                            let _ = io::copy(&mut file.take(capture.stored), &mut stderr);
                        } else {
                            let _ = stderr.write_all(&capture.retained);
                        }
                    }
                }
            }
            for line in final_warnings(&report) {
                let _ = writeln!(stderr, "{}", crate::color::diagnostic(&line));
            }
            let _ = writeln!(
                stderr,
                "cpf: switch hooks: {}",
                crate::human::human(report.data().result.verdict.wire_token())
            );
            exit_status(&ExitInputs {
                failure: report
                    .post_freeze_internal()
                    .then_some(crate::error::FailureClass::Internal),
                verdict: Some(report.data().result.verdict),
                cancellation: report.data().result.cancellation.is_some(),
                switch_hook: true,
                ..ExitInputs::default()
            })
        }
        Ok(Ok(None)) => ExitCode::Success,
        Ok(Err(error)) => {
            crate::stderrln!("cpf: warning: switch hook job: {error}");
            exit_status(&ExitInputs {
                failure: Some(error.class()),
                cancellation: cancel.cancellation().is_some(),
                switch_hook: true,
                ..ExitInputs::default()
            })
        }
        Err(_) => {
            crate::stderrln!("cpf: error: internal failure in switch hook job");
            ExitCode::Internal
        }
    };
    if status != ExitCode::Success {
        crate::stderrln!("cpf: note: selection was committed before switch hooks");
    }
    crate::storage::crash::barrier("job.after_delivery");
    signals.map_or(status, |signals| signals.finish(status))
}

/// Read only a bounded head of CPF's retained stream, and escape terminal controls.
pub(crate) fn captured_lines(capture: &crate::supervisor::StreamCapture) -> Vec<String> {
    let mut bytes = Vec::new();
    if let Some(path) = &capture.sink {
        if let Ok(file) = std::fs::File::open(path) {
            let _ = file.take(4097).read_to_end(&mut bytes);
        }
    } else {
        bytes.extend(capture.retained.iter().copied().take(4097));
    }
    let truncated = bytes.len() > 4096;
    bytes.truncate(4096);
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<_> = text.lines().take(20).map(escape_output).collect();
    if truncated || text.lines().count() > 20 || capture.stored > bytes.len() as u64 {
        lines.push("[output truncated]".into());
    }
    lines
}

pub(crate) fn escape_output(text: &str) -> String {
    let mut output = String::new();
    for ch in text.chars() {
        if ch.is_control() {
            output.extend(ch.escape_default());
        } else {
            output.push(ch);
        }
    }
    output
}

pub(crate) fn execution_output(execution: &crate::jobs::engine::ExecutionReport) -> Vec<String> {
    let Some(ExecutionRecord::Started(root)) = execution.evidence.as_deref() else {
        return Vec::new();
    };
    [root.stdout.as_ref(), root.stderr.as_ref()]
        .into_iter()
        .flatten()
        .flat_map(captured_lines)
        .collect()
}

fn role_build_failures(report: &FinalizedReport) -> Vec<String> {
    let data = report.data();
    let mut lines = Vec::new();
    for role in &data.details.roles {
        let Some(build) = role
            .build
            .as_ref()
            .filter(|b| matches!(b.result, crate::report::RoleBuildResult::Failed { .. }))
        else {
            continue;
        };
        if let Some(execution) = build
            .execution
            .and_then(|i| data.executions.get(i as usize))
        {
            lines.extend(execution_output(execution));
        }
        let sources = role
            .capture
            .sources
            .iter()
            .map(|s| escape_output(&String::from_utf8_lossy(&s.head)))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!(
            "could not build the {} ({sources})",
            crate::human::human(role.role.wire_token())
        ));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::exceeds_run_cap;

    #[test]
    fn planned_run_cap_counts_the_build() {
        assert!(!exceeds_run_cap(0, false));
        assert!(!exceeds_run_cap(10_000, false));
        assert!(exceeds_run_cap(10_001, false));
        assert!(!exceeds_run_cap(9_999, true));
        assert!(exceeds_run_cap(10_000, true));
        assert!(exceeds_run_cap(usize::MAX, true));
    }
}
