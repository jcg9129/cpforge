//! Playback planning never resolves judge or stress search stages.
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
        let source = if kind == JobKind::Stress {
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
                role: Role::Raw,
                recipe,
                stdin: None,
                depends_on_build: self.programs.is_none(),
            }],
        })
    }
}
