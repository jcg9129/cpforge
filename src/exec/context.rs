use std::num::NonZeroU64;
use std::path::PathBuf;

use crate::config::{
    Artifacts, CommandPlan, HookPlan, Placeholder, Sourced, StageKind, StagePlan, SubmitPlan,
    TargetPlan,
};

use super::{PrepareError, PrepareErrorKind as Reason, PrepareErrors};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProblemBinding {
    pub dir: PathBuf,
    pub id: String,
}

/// Selector directories captured by the caller, without reading current state.
/// All paths must be absolute for preparation's platform. `run_cwd` is the fresh
/// directory allocated for this invocation by the job/storage caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvocationDirs {
    pub run_cwd: PathBuf,
    pub problem: Option<ProblemBinding>,
    pub workspace: Option<PathBuf>,
}

/// Absolute paths allocated by the caller, not checked for existence here.
/// Sources are captured paths when capture was performed; no original-source
/// fallback exists. `artifact` is present iff the target has a file artifact;
/// `artifact_dir` iff it has a build; `entry` iff the target has an effective
/// entry (problem `config.entry`, else the language's).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetBindings {
    pub sources: Vec<PathBuf>,
    pub artifact: Option<PathBuf>,
    pub artifact_dir: Option<PathBuf>,
    pub entry: Option<String>,
}

/// Submission bindings refer only to the caller's captured inputs and output
/// tree. No workspace fallback exists for either source list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmitBindings {
    pub target: TargetBindings,
    pub solution_sources: Vec<PathBuf>,
    pub submit_dir: PathBuf,
    pub submit_file: Option<PathBuf>,
    pub judge: Option<String>,
}

/// Frozen absolute test paths supplied by job admission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestBinding {
    pub input: PathBuf,
    pub answer: Option<PathBuf>,
}

/// Language declarations available independently of a build dependency.
/// Constructed from a selected target so supplying an arbitrary entry value
/// cannot make an undeclared entry available.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanguageBinding {
    entry: Option<String>,
}

impl LanguageBinding {
    pub fn from_target(plan: &TargetPlan) -> Self {
        Self {
            entry: plan.entry.as_ref().map(|entry| entry.value.clone()),
        }
    }
}

/// Bindings for a command invocation. `language` permits `{entry}` independently
/// of `needs_build`: §5.2 gives entry no build declaration gate. Without this
/// binding, the entry in declared target bindings is used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandBindings {
    pub target: Option<TargetBindings>,
    pub test: Option<TestBinding>,
    pub iteration: Option<NonZeroU64>,
    pub language: Option<LanguageBinding>,
}

/// An invocation's declarations and bindings. Private fields ensure that a
/// supplied value cannot grant an undeclared placeholder. Construction errors
/// accumulate just like expansion errors. Paths are validated when used in
/// preparation, using its explicit platform (including cross-platform tests).
#[derive(Clone, Debug, PartialEq)]
pub struct Context {
    pub(super) plan: StagePlan,
    pub(super) dirs: InvocationDirs,
    target: Option<TargetBindings>,
    submission: Option<Box<SubmitBindings>>,
    entry: Option<String>,
    test: Option<TestBinding>,
    iteration: Option<NonZeroU64>,
    target_declared: bool,
    test_declared: bool,
    repeat_declared: bool,
    pub(super) identity_requirement: Option<Sourced<bool>>,
}

impl Context {
    pub(crate) fn submit_probe(plan: &crate::config::SubmitProbe, dirs: InvocationDirs) -> Self {
        Self {
            plan: plan.stage.clone(),
            dirs,
            target: None,
            submission: None,
            entry: None,
            test: None,
            iteration: None,
            target_declared: false,
            test_declared: false,
            repeat_declared: false,
            identity_requirement: None,
        }
    }
    pub fn target_build(
        plan: &TargetPlan,
        dirs: InvocationDirs,
        bindings: TargetBindings,
    ) -> Result<Self, PrepareErrors> {
        let Some(stage) = &plan.build else {
            let mut error = binding_error(&plan.run, &plan.run.cwd, "build", Reason::NoBuild);
            error.stage = StageKind::Build;
            return Err(PrepareErrors {
                errors: vec![error],
            });
        };
        Self::for_target(stage, plan, dirs, bindings)
    }

    pub fn target_run(
        plan: &TargetPlan,
        dirs: InvocationDirs,
        bindings: TargetBindings,
    ) -> Result<Self, PrepareErrors> {
        Self::for_target(&plan.run, plan, dirs, bindings)
    }

    fn for_target(
        stage: &StagePlan,
        plan: &TargetPlan,
        dirs: InvocationDirs,
        bindings: TargetBindings,
    ) -> Result<Self, PrepareErrors> {
        let mut errors: Vec<PrepareError> = Vec::new();
        if bindings.artifact_dir.is_some() != plan.build.is_some() {
            errors.push(binding_error(
                stage,
                &stage.cwd,
                "artifact_dir",
                Reason::InvalidBinding("artifact_dir must be supplied iff the target has a build"),
            ));
        }
        if bindings.artifact.is_some() != matches!(plan.artifacts, Some(Artifacts::File { .. })) {
            errors.push(binding_error(
                stage,
                &stage.cwd,
                "artifact",
                Reason::InvalidBinding(
                    "artifact must be supplied iff the target has a file artifact",
                ),
            ));
        }
        if bindings.entry.as_deref() != plan.entry.as_ref().map(|entry| entry.value.as_str()) {
            errors.push(binding_error(
                stage,
                &stage.cwd,
                "entry",
                Reason::InvalidBinding("entry binding must match the effective entry"),
            ));
        }
        if errors.is_empty() {
            Ok(Self {
                plan: stage.clone(),
                dirs,
                entry: bindings.entry.clone(),
                target: Some(bindings),
                submission: None,
                test: None,
                iteration: None,
                target_declared: true,
                test_declared: false,
                repeat_declared: false,
                identity_requirement: None,
            })
        } else {
            Err(PrepareErrors { errors })
        }
    }

    /// A target binding is accepted only with `needs_build = true`; test and
    /// iteration bindings likewise require `for_each_test = true` and an
    /// explicitly present `repeat` (including `repeat = 1`). Declared bindings
    /// are required even if the stage happens not to reference them.
    pub fn command(
        plan: &CommandPlan,
        dirs: InvocationDirs,
        bindings: CommandBindings,
    ) -> Result<Self, PrepareErrors> {
        let CommandBindings {
            target,
            test,
            iteration,
            language,
        } = bindings;
        let entry = language.map_or_else(
            || target.as_ref().and_then(|t| t.entry.clone()),
            |language| language.entry,
        );
        let mut errors: Vec<PrepareError> = Vec::new();
        let repeat_declared = plan.stage.explicit_fields.contains("repeat");
        for (declared, supplied, field, declaration, origin, provenance) in [
            (
                plan.needs_build.value,
                target.is_some(),
                "target",
                "needs_build = true",
                &plan.needs_build.origin,
                &plan.needs_build.provenance,
            ),
            (
                plan.for_each_test.value,
                test.is_some(),
                "test",
                "for_each_test = true",
                &plan.for_each_test.origin,
                &plan.for_each_test.provenance,
            ),
            (
                repeat_declared,
                iteration.is_some(),
                "iteration",
                "repeat",
                &plan.repeat.origin,
                &plan.repeat.provenance,
            ),
        ] {
            let kind = if supplied && !declared {
                Some(Reason::Undeclared { declaration })
            } else if declared && !supplied {
                Some(Reason::MissingBinding(field))
            } else {
                None
            };
            if let Some(kind) = kind {
                errors.push(PrepareError {
                    stage: plan.stage.kind,
                    field: field.into(),
                    placeholder: None,
                    kind,
                    origin: origin.clone(),
                    provenance: provenance.clone(),
                });
            }
        }
        if repeat_declared && iteration.is_some_and(|i| i.get() > plan.repeat.value) {
            errors.push(binding_error(
                &plan.stage,
                &plan.repeat,
                "iteration",
                Reason::InvalidBinding("iteration exceeds the declared repeat count"),
            ));
        }
        if plan.stage.kind != StageKind::Command {
            errors.push(binding_error(
                &plan.stage,
                &plan.stage.cwd,
                "context",
                Reason::ContextMismatch,
            ));
        }
        if errors.is_empty() {
            Ok(Self {
                plan: plan.stage.clone(),
                dirs,
                target,
                submission: None,
                entry,
                test,
                iteration,
                target_declared: plan.needs_build.value,
                test_declared: plan.for_each_test.value,
                repeat_declared,
                identity_requirement: if plan.needs_build.value {
                    Some(plan.needs_build.clone())
                } else if plan.for_each_test.value {
                    Some(plan.for_each_test.clone())
                } else {
                    None
                },
            })
        } else {
            Err(PrepareErrors { errors })
        }
    }

    pub fn submit(
        plan: &SubmitPlan,
        target: &TargetPlan,
        dirs: InvocationDirs,
        bindings: SubmitBindings,
    ) -> Result<Self, PrepareErrors> {
        if plan.stage.kind != StageKind::Submit
            || bindings.target.artifact.is_some()
            || bindings.target.artifact_dir.is_some()
            || bindings.target.entry.as_deref() != target.entry.as_ref().map(|e| e.value.as_str())
        {
            return Err(PrepareErrors {
                errors: vec![binding_error(
                    &plan.stage,
                    &plan.stage.cwd,
                    "context",
                    Reason::ContextMismatch,
                )],
            });
        }
        Ok(Self {
            plan: plan.stage.clone(),
            dirs,
            entry: bindings.target.entry.clone(),
            target: None,
            submission: Some(Box::new(bindings)),
            test: None,
            iteration: None,
            target_declared: true,
            test_declared: false,
            repeat_declared: false,
            identity_requirement: None,
        })
    }

    /// Hooks expose only problem/workspace identity; there are no parameters
    /// through which target, test or repeat values could be supplied.
    pub fn hook(plan: &HookPlan, dirs: InvocationDirs) -> Result<Self, PrepareErrors> {
        if plan.stage.kind != StageKind::Hook {
            return Err(PrepareErrors {
                errors: vec![binding_error(
                    &plan.stage,
                    &plan.stage.cwd,
                    "context",
                    Reason::ContextMismatch,
                )],
            });
        }
        Ok(Self {
            plan: plan.stage.clone(),
            dirs,
            target: None,
            submission: None,
            entry: None,
            test: None,
            iteration: None,
            target_declared: false,
            test_declared: false,
            repeat_declared: false,
            identity_requirement: None,
        })
    }

    /// Preserve managed paths as slots; literals are never searched for paths.
    pub(crate) fn cache_arguments(
        &self,
        sources: &[crate::storage::build_cache::Native],
        artifact: Option<&crate::storage::build_cache::Native>,
        platform: crate::config::Platform,
    ) -> Result<Vec<crate::storage::build_cache::Value>, crate::storage::build_cache::Invalid> {
        use crate::config::{StageCommand, Token};
        use crate::storage::build_cache::{Invalid, Native, Part};
        let StageCommand::Argv(argv) = &self.plan.command else {
            return Err(Invalid::Malformed);
        };
        let mut args = Vec::new();
        for text in argv.iter().skip(1) {
            if text.tokens == [Token::Placeholder(Placeholder::Sources)] {
                args.extend(
                    sources
                        .iter()
                        .map(|path| vec![Part::Source { path: path.clone() }]),
                );
                continue;
            }
            if let Some(path) = &text.path {
                args.push(vec![Part::Literal {
                    value: Native(path.as_os_str().to_owned()),
                }]);
                continue;
            }
            let mut value = Vec::new();
            for (index, token) in text.tokens.iter().enumerate() {
                let part = match token {
                    Token::Literal(literal) => {
                        let literal = match text.expanded_home.as_ref().filter(|_| index == 0) {
                            Some(home)
                                if literal.starts_with("~/")
                                    || (platform == crate::config::Platform::Windows
                                        && literal.starts_with("~\\")) =>
                            {
                                crate::config::syntax::join(
                                    home,
                                    std::ffi::OsStr::new(&literal[2..]),
                                    platform,
                                )
                                .into_os_string()
                            }
                            _ => literal.into(),
                        };
                        Part::Literal {
                            value: Native(literal),
                        }
                    }
                    Token::Placeholder(Placeholder::Source) => {
                        if sources.len() != 1 {
                            return Err(Invalid::Malformed);
                        }
                        Part::Source {
                            path: sources[0].clone(),
                        }
                    }
                    Token::Placeholder(Placeholder::Artifact) => Part::Output {
                        path: artifact.cloned().ok_or(Invalid::Malformed)?,
                    },
                    Token::Placeholder(Placeholder::ArtifactDir) => Part::Output {
                        path: Native("".into()),
                    },
                    Token::Placeholder(placeholder) => Part::Literal {
                        value: Native(self.scalar(*placeholder).map_err(|_| Invalid::Malformed)?),
                    },
                };
                match part {
                    Part::Literal { value: literal } if literal.0.is_empty() => {}
                    Part::Literal { value: literal } => {
                        if let Some(Part::Literal { value: previous }) = value.last_mut() {
                            previous.0.push(literal.0);
                        } else {
                            value.push(Part::Literal { value: literal });
                        }
                    }
                    part => value.push(part),
                }
            }
            args.push(value);
        }
        Ok(args)
    }

    pub(super) fn sources(&self) -> Result<&[PathBuf], Reason> {
        self.target().map(|target| target.sources.as_slice())
    }

    pub(super) fn solution_sources(&self) -> Result<&[PathBuf], Reason> {
        self.submission
            .as_ref()
            .map(|s| s.solution_sources.as_slice())
            .ok_or(Reason::Undeclared {
                declaration: "submit stage",
            })
    }

    pub(super) fn artifact_dir(&self) -> Option<&PathBuf> {
        self.target
            .as_ref()
            .and_then(|target| target.artifact_dir.as_ref())
    }

    fn target(&self) -> Result<&TargetBindings, Reason> {
        if self.plan.kind == StageKind::Hook {
            return Err(Reason::HookPlaceholder);
        }
        if !self.target_declared {
            return Err(Reason::Undeclared {
                declaration: "needs_build = true",
            });
        }
        self.submission
            .as_ref()
            .map(|s| &s.target)
            .or(self.target.as_ref())
            .ok_or(Reason::MissingBinding("target"))
    }

    pub(super) fn scalar(&self, placeholder: Placeholder) -> Result<std::ffi::OsString, Reason> {
        use Placeholder as P;
        if self.plan.kind == StageKind::Hook
            && !matches!(placeholder, P::ProblemDir | P::ProblemId | P::Workspace)
        {
            return Err(Reason::HookPlaceholder);
        }
        match placeholder {
            P::Sources | P::SolutionSources => Err(Reason::MultiInScalar),
            P::SubmitDir | P::SubmitFile | P::Judge => {
                let submit = self.submission.as_ref().ok_or(Reason::Undeclared {
                    declaration: "submit stage",
                })?;
                match placeholder {
                    P::SubmitDir => Ok(submit.submit_dir.as_os_str().to_owned()),
                    P::SubmitFile => submit
                        .submit_file
                        .as_ref()
                        .map(|p| p.as_os_str().to_owned())
                        .ok_or(Reason::InvalidBinding(
                            "submit_file requires exactly one solution source",
                        )),
                    P::Judge => submit.judge.as_ref().map(std::ffi::OsString::from).ok_or(
                        Reason::InvalidBinding(
                            "judge requires --judge, submit.judge or a remote site",
                        ),
                    ),
                    _ => unreachable!("submit scalar"),
                }
            }
            P::Source => match self.sources()? {
                [source] => Ok(source.as_os_str().to_owned()),
                sources => Err(Reason::SourceCount(sources.len())),
            },
            P::Artifact => self
                .target()?
                .artifact
                .as_ref()
                .map(|p| p.as_os_str().to_owned())
                .ok_or(Reason::NoFileArtifact),
            P::ArtifactDir => self
                .target()?
                .artifact_dir
                .as_ref()
                .map(|p| p.as_os_str().to_owned())
                .ok_or(Reason::NoBuild),
            P::Entry => self
                .entry
                .as_ref()
                .map(std::ffi::OsString::from)
                .ok_or(Reason::NoEntry),
            P::ProblemDir => self
                .dirs
                .problem
                .as_ref()
                .map(|p| p.dir.as_os_str().to_owned())
                .ok_or(Reason::NoProblem),
            P::ProblemId => self
                .dirs
                .problem
                .as_ref()
                .map(|p| std::ffi::OsString::from(&p.id))
                .ok_or(Reason::NoProblem),
            P::Workspace => self
                .dirs
                .workspace
                .as_ref()
                .map(|p| p.as_os_str().to_owned())
                .ok_or(Reason::NoWorkspace),
            P::TestInput | P::TestAnswer | P::Iteration if self.plan.kind != StageKind::Command => {
                Err(Reason::CommandOnly)
            }
            P::TestInput | P::TestAnswer => {
                if !self.test_declared {
                    return Err(Reason::Undeclared {
                        declaration: "for_each_test = true",
                    });
                }
                let test = self.test.as_ref().ok_or(Reason::MissingBinding("test"))?;
                if placeholder == P::TestInput {
                    Ok(test.input.as_os_str().to_owned())
                } else {
                    test.answer
                        .as_ref()
                        .map(|p| p.as_os_str().to_owned())
                        .ok_or(Reason::NoTestAnswer)
                }
            }
            P::Size => Ok("0".into()),
            P::Iteration => {
                if !self.repeat_declared {
                    return Err(Reason::Undeclared {
                        declaration: "repeat",
                    });
                }
                self.iteration
                    .map(|i| i.to_string().into())
                    .ok_or(Reason::MissingBinding("iteration"))
            }
        }
    }
}

fn binding_error<T>(
    stage: &StagePlan,
    value: &Sourced<T>,
    field: &str,
    kind: Reason,
) -> PrepareError {
    PrepareError {
        stage: stage.kind,
        field: field.into(),
        placeholder: None,
        kind,
        origin: value.origin.clone(),
        provenance: value.provenance.clone(),
    }
}
