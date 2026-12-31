//! Search command policy and frozen role templates.
use super::*;
use crate::jobs::engine::Recipe;
use crate::jobs::engine::stress::{
    BatchTemplates, RunTemplate, Schedule, SearchBudget, StressRequest,
};
use crate::report::RoleName;
use std::cell::Cell;
use std::time::Duration;
mod binaries;

pub(crate) struct StressSearch {
    playback: Option<crate::cli::TranscriptPlayback>,
    seed: Cell<Option<u64>>,
    iterations: Option<u64>,
    time: Option<String>,
    keep_going: bool,
    iteration_progress: bool,
    shrink: bool,
    shrink_attempts: Option<u32>,
    shrink_time: Option<String>,
    deadline: Option<String>,
    replay: Option<(String, bool)>,
}
impl StressSearch {
    pub(crate) fn new(args: &crate::cli::StressArgs) -> Self {
        Self {
            playback: args.playback_request(),
            replay: args
                .replay
                .clone()
                .map(|id| (id, false))
                .or_else(|| args.replay_binaries.clone().flatten().map(|id| (id, true))),
            seed: Cell::new(args.seed),
            iterations: args.iterations,
            time: args.time.clone(),
            keep_going: args.keep_going,
            iteration_progress: !args.no_iteration_progress,
            shrink: args.shrink,
            shrink_attempts: args.shrink_attempts,
            shrink_time: args.shrink_time.clone(),
            deadline: args.deadline.clone(),
        }
    }
}
impl JobCommand for StressSearch {
    fn iteration_progress(&self) -> bool {
        self.iteration_progress
    }
    fn transcript_playback(&self) -> Option<&crate::cli::TranscriptPlayback> {
        self.playback.as_ref()
    }
    fn replay(&self) -> Option<(&str, bool)> {
        self.replay
            .as_ref()
            .map(|(id, binaries)| (id.as_str(), *binaries))
    }
    fn kind(&self) -> JobKind {
        JobKind::Stress
    }
    fn operation(&self) -> Operation {
        Operation::Stress
    }
    fn deadline_ms(&self) -> Result<Option<u64>, Error> {
        self.deadline
            .as_deref()
            .map(crate::config::parse_deadline)
            .transpose()
            .map_err(|e| Error::Config(format!("--deadline: {e}")))
    }
    fn stress_schedule(&self, config: &LoadedConfig) -> Result<Option<Schedule>, Error> {
        let stress = config
            .stress()
            .map_err(|e| Error::Config(e.to_string()))?
            .expect("validated stress");
        let start_seed = match self.seed.get() {
            Some(seed) => seed,
            None => {
                let mut bytes = [0; 8];
                getrandom::fill(&mut bytes)
                    .map_err(|e| Error::Infrastructure(format!("start seed: {e}")))?;
                let seed = u64::from_le_bytes(bytes) & (u64::MAX >> 1);
                self.seed.set(Some(seed));
                seed
            }
        };
        let iterations = self.iterations.unwrap_or(stress.iterations.value);
        if iterations == 0 || start_seed.checked_add(iterations - 1).is_none() {
            return Err(Error::Config(format!(
                "--seed {start_seed} with --iterations {iterations}: generator seeds would wrap"
            )));
        }
        let time = self
            .time
            .as_deref()
            .map(crate::config::parse_deadline)
            .transpose()
            .map_err(|e| Error::Config(format!("--time: {e}")))?
            .unwrap_or(stress.time_ms.value);
        Ok(Some(Schedule::Search {
            start_seed,
            budget: SearchBudget {
                iterations,
                time: Duration::from_millis(time),
            },
            keep_going: self.keep_going,
        }))
    }
    fn stress_shrink(
        &self,
        config: &LoadedConfig,
    ) -> Result<Option<crate::jobs::engine::stress::ShrinkBudget>, Error> {
        if self.replay.is_some() {
            return Ok(None);
        }
        let stress = config
            .stress()
            .map_err(|e| Error::Config(e.to_string()))?
            .expect("stress");
        if !(self.shrink
            || self.shrink_attempts.is_some()
            || self.shrink_time.is_some()
            || stress.shrink)
        {
            return Ok(None);
        }
        if self.keep_going {
            return Err(Error::Config(
                "shrinking conflicts with --keep-going".into(),
            ));
        }
        if stress.size.is_none() {
            return Err(Error::Config("shrinking requires stress.size".into()));
        }
        let time = self
            .shrink_time
            .as_deref()
            .map(crate::config::parse_deadline)
            .transpose()
            .map_err(|e| Error::Config(format!("--shrink-time: {e}")))?
            .unwrap_or(stress.shrink_time_ms);
        Ok(Some(crate::jobs::engine::stress::ShrinkBudget {
            attempts: self.shrink_attempts.unwrap_or(stress.shrink_attempts),
            time: Duration::from_millis(time),
            extra_seeds: stress.shrink_seeds,
        }))
    }
    fn select_tests(
        &self,
        _: &Selected,
        _: &LoadedConfig,
        _: &TargetPlan,
    ) -> Result<Vec<Identifier>, Error> {
        Ok(Vec::new())
    }
    fn request(&self, _: &TargetPlan) -> JobRequest {
        JobRequest::Build
    }
    fn summary(&self, report: &FinalizedReport) -> Vec<String> {
        let data = report.data();
        if data.result.verdict == JobVerdict::BuildFailed {
            let mut lines = build_summary(report);
            if data
                .build
                .as_ref()
                .is_some_and(|b| matches!(b.result, BuildResult::Failed { .. }))
            {
                let sources = data
                    .target
                    .as_ref()
                    .map(|t| {
                        t.sources
                            .iter()
                            .map(|s| s.value.components().join("/"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                lines.push(format!("could not build the solution ({sources})"));
            }
            lines.push("stress: build failed; no iterations ran.".into());
            return lines;
        }
        let mut lines = Vec::new();
        // The verdict token: a test-job label would call a harness failure
        // an invalid answer.
        let judge = data
            .details
            .target
            .as_ref()
            .and_then(|t| t.check.as_ref())
            .map_or("compare", |c| c.kind.wire_token());
        lines.push(format!(
            "effective judge: {judge}; catalog overrides ignored; groups not applicable"
        ));
        lines.push(format!("stress: {}", data.result.verdict.wire_token()));
        lines
    }
}

fn recipe(resolution: &Resolution) -> Recipe {
    match resolution {
        Resolution::Resolved(stage) => Recipe::Resolved(Box::new(stage.clone())),
        Resolution::AwaitingProducer(stage) => Recipe::Deferred(Box::new(stage.clone())),
    }
}

pub(super) fn preflight_roles(
    config: &LoadedConfig,
    selected: &Selected,
    candidate: &TargetPlan,
) -> Result<(), Error> {
    let stress = config
        .stress()
        .map_err(|e| Error::Config(e.to_string()))?
        .expect("stress");
    let check = config
        .judging()
        .map_err(|e| Error::Config(e.to_string()))?
        .expect("judging defaults")
        .for_stress();
    let baseline = Baseline::capture();
    let retention = config
        .retention()
        .map_err(|e| Error::Config(e.to_string()))?;
    if !matches!(candidate.run.cwd.value, crate::config::Cwd::Run) {
        return Err(Error::Config(
            "stress candidate run cwd must select the private run directory".into(),
        ));
    }
    crate::storage::inputs::sources::current_source_files(candidate, &selected.dir)
        .map_err(|e| Error::Config(e.to_string()))?;
    let extra = [
        (RoleName::Generator, Some(stress.generator.as_ref())),
        (RoleName::Brute, stress.brute.as_deref()),
    ]
    .into_iter()
    .filter_map(|(name, role)| role.map(|role| (name, role)));
    for (name, spec) in crate::storage::inputs::roles::declarations(&check).chain(extra) {
        let target = TargetPlan::for_role(spec);
        crate::storage::inputs::sources::validate_declarations(
            &crate::storage::inputs::roles::files(spec),
            &selected.dir,
        )
        .map_err(|e| Error::Config(format!("{} role: {e}", name.wire_token())))?;
        for stage in target.build.iter().chain(std::iter::once(&target.run)) {
            let errors = exec::limit_errors(&stage.limits);
            if !errors.is_empty() {
                return Err(Error::Config(format!(
                    "{} role: {}",
                    name.wire_token(),
                    errors.join("\n")
                )));
            }
        }
        // A prebuilt role executes its exclusive captured copy, made executable
        // during freezing. Its fixed argv has no external program to probe;
        // the declarations above are checked before admission.
        if matches!(spec.input, crate::config::RoleInput::Prebuilt(_)) {
            continue;
        }
        preflight(
            selected,
            &target,
            &baseline,
            &problem_binding(selected),
            retention.build_bytes.value,
            Some(name.wire_token()),
        )
        .map_err(|e| Error::Config(format!("{} role: {e}", name.wire_token())))?;
    }
    Ok(())
}

pub(super) fn prepare_request(
    ready: &crate::jobs::ReadyExecutionJob<'_>,
    config: &LoadedConfig,
    schedule: Schedule,
    baseline: &Baseline,
    replay: Option<&ReplaySource>,
    replay_input: Option<crate::storage::inputs::FrozenFile>,
) -> Result<StressRequest, Error> {
    if let Some(replay) = replay.filter(|r| r.binaries) {
        return binaries::prepare(ready, config, schedule, baseline, replay, replay_input);
    }
    let target = ready.target.as_ref().expect("stress target");
    let judging = ready.judging.as_ref().expect("stress roles");
    let candidate_ctx = Context::target_run(
        target,
        InvocationDirs {
            run_cwd: ready.dir.join("iterations").join("0.candidate").join("cwd"),
            problem: ready.problem.clone(),
            workspace: Some(ready.workspace.clone()),
        },
        ready
            .planned_target
            .as_ref()
            .expect("target plan")
            .command_bindings(),
    )
    .map_err(|e| Error::Config(e.to_string()))?;
    let candidate = exec::resolve(
        exec::prepare(&target.run, &candidate_ctx, baseline, ready.platform, &[])
            .map_err(|e| Error::Config(e.to_string()))?,
        &NativeProbe,
        ready.platform,
    )
    .map_err(|e| Error::Config(e.to_string()))?;
    let template = |stage: Recipe, target: &TargetPlan| {
        RunTemplate::new(
            stage,
            target.run.stdout.bytes.value,
            target.run.stderr.bytes.value,
        )
        .map_err(|e| Error::Config(e.to_string()))
    };
    let role = |name| -> Result<Option<RunTemplate<Recipe>>, Error> {
        judging
            .roles
            .iter()
            .find(|r| r.captured.role == name)
            .map(|r| {
                template(
                    recipe(r.template.as_deref().expect("stress role template")),
                    &r.target,
                )
            })
            .transpose()
    };
    let mut templates = BatchTemplates::new(
        role(RoleName::Generator)?.expect("generator"),
        role(RoleName::Validator)?,
        role(RoleName::Brute)?,
        template(recipe(&candidate), target)?,
        role(RoleName::Checker)?,
    )
    .map_err(|e| Error::Config(e.to_string()))?;
    if judging.check.interactive.is_some() {
        templates = templates
            .interactive(role(RoleName::Interactor)?.expect("interactor"))
            .map_err(|e| Error::Config(e.to_string()))?;
    }
    if judging.check.run_twice.is_some() {
        templates = templates
            .two_pass(role(RoleName::Bridge)?)
            .map_err(|e| Error::Config(e.to_string()))?;
    }
    let mut request = StressRequest::planned(templates, schedule, target.compare.value.clone());
    request.size = config
        .stress()
        .map_err(|e| Error::Config(e.to_string()))?
        .and_then(|s| s.size);
    request.two_pass = judging.check.run_twice.clone();
    request.answer_none = judging.check.answer.value == crate::report::AnswerPolicy::None;
    if judging.check.interactive.is_some() {
        request.interactive = Some(judging.check.clone());
        request.seeds = replay.map(|r| r.seeds(&judging.check));
    }

    if let Some(replay) = replay {
        request.replay = Some(replay.report());
        request.input = replay_input.map(|f| (f.path, f.len));
    } else {
        request.saver = Some(Box::new(
            crate::jobs::engine::stress::FailureSaver::prepare(ready)
                .map_err(|e| Error::Workspace(e.to_string()))?,
        ));
    }
    request.validator_profile = judging
        .check
        .validator
        .as_ref()
        .map_or(crate::report::JudgeProfile::Simple, |r| r.profile.value);
    request.checker_profile = judging
        .check
        .checker
        .as_ref()
        .map_or(crate::report::JudgeProfile::Simple, |r| r.profile.value);
    request.scoring = judging.check.report_config().scoring;
    request.min_score = config
        .stress()
        .map_err(|e| Error::Config(e.to_string()))?
        .and_then(|s| s.min_score.as_ref())
        .map(|s| s.value);
    for run_role in crate::jobs::engine::stress::BatchRole::ORDER {
        let index = run_role.index();
        let name = run_role.build_role();
        if let Some(role) = judging.roles.iter().find(|r| Some(r.captured.role) == name) {
            request.assets[index] = role
                .captured
                .files
                .files()
                .iter()
                .filter(|f| f.role == crate::storage::inputs::SourceRole::Asset)
                .map(|file| crate::jobs::roles::StagedFile {
                    source: Some(file.copy_path.clone()),
                    bytes: None,
                    destination: file.problem_path.components().iter().collect(),
                })
                .collect();
        }
    }
    Ok(request)
}

/// Metadata is classified once, after the platform boundary and before admission.
pub(super) struct ReplaySource {
    requested: String,
    directory: PathBuf,
    failure: Box<crate::storage::stress_failures::Failure>,
    pub(super) binaries: bool,
}
impl ReplaySource {
    pub(super) fn load(
        selected: &Selected,
        id: &str,
        binaries: bool,
        kind: &str,
    ) -> Result<Box<Self>, Error> {
        let (directory, failure) = crate::storage::stress_failures::load(
            &selected.dir,
            &selected.identity.to_string(),
            id,
        )
        .map_err(Error::Workspace)?;
        if failure.shape != kind {
            return Err(Error::Config(format!(
                "the failure was saved for an {} problem",
                failure.shape
            )));
        }
        if binaries
            && (failure.os != std::env::consts::OS || failure.arch != std::env::consts::ARCH)
        {
            return Err(Error::Config(format!(
                "saved programs require {}/{}, running cpf is {}/{}",
                failure.os,
                failure.arch,
                std::env::consts::OS,
                std::env::consts::ARCH
            )));
        }
        Ok(Box::new(Self {
            requested: id.to_owned(),
            directory,
            failure,
            binaries,
        }))
    }
    pub(super) fn seeds(&self, check: &crate::config::CheckConfig) -> crate::report::SessionSeeds {
        let settings = check.interactive.as_ref().expect("interactive");
        let seed = |role, mode, recorded: Option<u64>| {
            // Stress §8: a role may be newly seeded, or no saved session ran.
            let value = recorded.unwrap_or_else(|| {
                crate::jobs::engine::stress::derived_seed(role, self.failure.seed)
            });
            match mode {
                crate::report::SeedMode::None => crate::report::SessionSeed::None,
                crate::report::SeedMode::Env => crate::report::SessionSeed::Env { value },
                crate::report::SeedMode::Argv => crate::report::SessionSeed::Argv { value },
            }
        };
        crate::report::SessionSeeds {
            solution: seed(
                "solution",
                settings.solution_seed.value,
                self.failure.solution_seed,
            ),
            interactor: seed(
                "interactor",
                settings
                    .interactor
                    .seed
                    .as_ref()
                    .map_or(crate::report::SeedMode::None, |v| v.value),
                self.failure.interactor_seed,
            ),
        }
    }

    pub(super) fn schedule(&self) -> Schedule {
        Schedule::Replay {
            iteration: self.failure.iteration,
            seed: self.failure.seed,
        }
    }
    fn report(&self) -> crate::jobs::engine::stress::ReplayReport {
        crate::jobs::engine::stress::ReplayReport {
            of: self.failure.id.clone(),
            requested: self.requested.clone(),
            original_class: self.failure.class.clone(),
            reproduced: false,
            from_input: self.failure.class != "generator_failure",
            binaries: self.binaries,
        }
    }
    pub(super) fn freeze_input(
        &self,
        job: &crate::storage::admission::RegisteredJob,
    ) -> Result<Option<crate::storage::inputs::FrozenFile>, Error> {
        if self.failure.class == "generator_failure" {
            return Ok(None);
        }
        self.failure
            .copy_verified(&self.directory, "input", |mut reader| {
                job.inputs()
                    .copy(&Path::new("replay").join("input"), &mut reader)
                    .map_err(|e| io::Error::other(e.to_string()))
            })
            .map(Some)
            .map_err(|e| Error::Workspace(format!("input: {e}")))
    }
}
