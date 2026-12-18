//! Playback planning resolves only the selected role, without stress search stages.
use super::*;
use crate::jobs::engine::{CommandKind, Iteration, Recipe, Role};
use crate::storage::transcripts::{Origin, Source};
mod programs;

pub(super) struct Plan {
    pub source: Box<Source>,
    pub eager: bool,
    programs: Option<programs::Preserved>,
}
impl Plan {
    pub fn load(
        kind: JobKind,
        root: &Path,
        selected: &Selected,
        config: &LoadedConfig,
        target: &TargetPlan,
        options: &crate::cli::TranscriptPlayback,
        interactor: bool,
    ) -> Result<Box<Self>, Error> {
        if config
            .problem_kind()
            .map_err(|e| Error::Config(e.to_string()))?
            != "interactive"
        {
            return Err(Error::Config(
                "transcript playback requires an interactive problem".into(),
            ));
        }
        let mut source = if interactor {
            use crate::report::ReplaySide;
            if options.selector.contains('/') {
                crate::storage::transcripts::load_test_side(
                    root,
                    &selected.identity.to_string(),
                    &options.selector,
                    ReplaySide::Interactor,
                )
            } else {
                let scoring = config
                    .judging()
                    .map_err(|e| Error::Config(e.to_string()))?
                    .expect("interactive judging")
                    .report_config()
                    .scoring;
                crate::storage::transcripts::load_failure_side(
                    &selected.dir,
                    &selected.identity.to_string(),
                    &options.selector,
                    ReplaySide::Interactor,
                    scoring,
                )
            }
        } else if kind == JobKind::Stress {
            crate::storage::transcripts::load_failure(
                &selected.dir,
                &selected.identity.to_string(),
                &options.selector,
            )
        } else {
            crate::storage::transcripts::load_test(
                root,
                &selected.identity.to_string(),
                &options.selector,
            )
        }
        .map_err(|e| match e {
            crate::storage::transcripts::Error::Ineligible(s) => Error::Config(s),
            crate::storage::transcripts::Error::Workspace(s) => Error::Workspace(s),
        })?;
        if let Some(i) = &mut source.interactor {
            let check = config
                .judging()
                .map_err(|e| Error::Config(e.to_string()))?
                .expect("interactive judging");
            if check.report_config().answer != crate::report::AnswerPolicy::None
                && i.answer.is_none()
            {
                return Err(Error::Config(
                    "interactor playback needs the recorded test input".into(),
                ));
            }
            i.scoring = check.report_config().scoring;
            let settings = &check
                .interactive
                .as_ref()
                .expect("interactive settings")
                .interactor;
            i.settings = Some(Box::new(settings.clone()));
            if settings
                .seed
                .as_ref()
                .is_some_and(|s| s.value != crate::report::SeedMode::None)
                && i.seed.is_none()
            {
                let mut bytes = [0; 8];
                getrandom::fill(&mut bytes)
                    .map_err(|e| Error::Infrastructure(format!("interactor seed: {e}")))?;
                i.seed = Some(u64::from_le_bytes(bytes));
            }
            for asset in &settings.assets {
                let relative: PathBuf = asset.value.split('/').collect();
                let path = crate::storage::checked_path(&selected.dir, &relative, false)
                    .map_err(|e| Error::Workspace(e.to_string()))?;
                let mut file = crate::storage::stress_failures::open_regular(&path)
                    .map_err(|e| Error::Workspace(e.to_string()))?;
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes)
                    .map_err(|e| Error::Workspace(e.to_string()))?;
                i.assets.push((relative, bytes));
            }
        }
        let programs = options
            .preserved
            .then(|| programs::Preserved::load(root, selected, config, target, &source.origin))
            .transpose()?;
        Ok(Box::new(Self {
            source,
            eager: options.eager,
            programs,
        }))
    }
    pub fn preserved(&self) -> bool {
        self.programs.is_some()
    }
    pub fn freeze(&self, job: &crate::storage::admission::RegisteredJob) -> Result<(), Error> {
        self.source
            .freeze(job)
            .map_err(|e| Error::Workspace(e.to_string()))?;
        if let Some(programs) = &self.programs {
            programs.freeze(job)?;
        }
        Ok(())
    }
    pub fn request(
        &self,
        ready: &crate::jobs::ReadyExecutionJob<'_>,
        baseline: &Baseline,
    ) -> Result<JobRequest, Error> {
        let recipe = self
            .programs
            .as_ref()
            .map(|programs| programs.recipe(ready, baseline))
            .transpose()?
            .unwrap_or(Recipe::TargetRun);
        Ok(JobRequest::Iterations {
            kind: CommandKind::Run,
            needs_build: self.programs.is_none(),
            keep_going: true,
            iterations: vec![Iteration {
                role: self
                    .source
                    .interactor
                    .as_ref()
                    .map_or(Role::Raw, |i| Role::Interactor {
                        test: i.test.clone(),
                    }),
                recipe,
                stdin: None,
                depends_on_build: self.programs.is_none(),
            }],
        })
    }
}
