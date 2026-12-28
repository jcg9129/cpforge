use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::config::{
    Cwd, EnvEdit, Origin, Placeholder, Platform, Provenance, StageCommand, StageKind, StagePlan,
    TextValue, Token, env_name_fold_os,
    syntax::{join, native_absolute},
};

use super::{
    Baseline, Context, PrepareError, PrepareErrorKind as Reason, PrepareErrors, PreparedCommand,
    PreparedStage, ProgramRequest, contains_nul,
};

/// Expand one stage without filesystem access, program resolution or shell
/// lowering. Every independent value is visited even after another value fails.
/// CLI extra arguments are appended verbatim and never tokenized or rescanned.
pub fn prepare(
    stage: &StagePlan,
    ctx: &Context,
    baseline: &Baseline,
    platform: Platform,
    extra_args: &[OsString],
) -> Result<PreparedStage, PrepareErrors> {
    let mut expansion = Expansion {
        ctx,
        platform,
        stage: stage.kind,
        errors: Vec::new(),
        size_arguments: Vec::new(),
        size_fragments: Vec::new(),
    };
    if stage != &ctx.plan {
        expansion.error(
            "context",
            None,
            Reason::ContextMismatch,
            &stage.cwd.origin,
            &stage.cwd.provenance,
        );
    }
    let command = match &stage.command {
        StageCommand::Argv(argv) => {
            let program = if let Some(program) = argv.first() {
                expansion.program(program)
            } else {
                expansion.error(
                    "argv",
                    None,
                    Reason::EmptyCommand,
                    &stage.cwd.origin,
                    &stage.cwd.provenance,
                );
                None
            };
            let mut args = expansion.arguments(argv.get(1..).unwrap_or_default());
            expansion.extra(&mut args, extra_args, &stage.cwd.origin);
            program.map(|program| PreparedCommand::Argv { program, args })
        }
        StageCommand::Shell {
            interpreter,
            script,
            args,
        } => {
            let mut args = expansion.arguments(args);
            expansion.extra(&mut args, extra_args, &script.origin);
            Some(PreparedCommand::Shell {
                interpreter: interpreter.clone(),
                script: script.clone(),
                args,
            })
        }
    };
    let cwd = match &stage.cwd.value {
        Cwd::Run => Some(ctx.dirs.run_cwd.clone()),
        Cwd::Problem => match &ctx.dirs.problem {
            Some(problem) => Some(problem.dir.clone()),
            None => {
                expansion.error(
                    "cwd.selector",
                    None,
                    Reason::NoProblem,
                    &stage.cwd.origin,
                    &stage.cwd.provenance,
                );
                None
            }
        },
        Cwd::Workspace => match &ctx.dirs.workspace {
            Some(workspace) => Some(workspace.clone()),
            None => {
                expansion.error(
                    "cwd.selector",
                    None,
                    Reason::NoWorkspace,
                    &stage.cwd.origin,
                    &stage.cwd.provenance,
                );
                None
            }
        },
        Cwd::Path(text) => expansion.scalar(text).map(PathBuf::from),
    };
    if let Some(cwd) = &cwd {
        if contains_nul(cwd.as_os_str()) {
            expansion.error(
                "cwd",
                None,
                Reason::Nul,
                &stage.cwd.origin,
                &stage.cwd.provenance,
            );
        }
        if !native_absolute(cwd.as_os_str(), platform) {
            expansion.error(
                "cwd",
                None,
                Reason::NotAbsolute,
                &stage.cwd.origin,
                &stage.cwd.provenance,
            );
        }
    }
    // Declarations can require identity even without any placeholder (for
    // example needs_build = true with argv = ["echo"]). Existing value errors
    // already explain missing identity, so avoid a redundant context error.
    for (missing, kind, field) in [
        (
            (stage.context.problem || ctx.identity_requirement.is_some())
                && ctx.dirs.problem.is_none(),
            Reason::NoProblem,
            "context.problem",
        ),
        (
            (stage.context.workspace || ctx.identity_requirement.is_some())
                && ctx.dirs.workspace.is_none(),
            Reason::NoWorkspace,
            "context.workspace",
        ),
    ] {
        if missing && !expansion.errors.iter().any(|error| error.kind == kind) {
            let (origin, provenance) = if let Some(declaration) = &ctx.identity_requirement {
                (&declaration.origin, &declaration.provenance)
            } else if let Some(value) = stage.deferred.first() {
                (&value.origin, &value.provenance)
            } else {
                (&stage.cwd.origin, &stage.cwd.provenance)
            };
            expansion.error(field, None, kind, origin, provenance);
        }
    }
    let mut environment = environment(baseline, &stage.environment, platform);
    if let Some(cwd) = &cwd {
        set_pwd(&mut environment, &stage.environment, cwd, platform);
    }
    let artifact_dir = ctx.artifact_dir().cloned();
    if let Some(path) = &artifact_dir {
        for (invalid, reason) in [
            (contains_nul(path.as_os_str()), Reason::Nul),
            (
                !native_absolute(path.as_os_str(), platform),
                Reason::NotAbsolute,
            ),
        ] {
            if invalid {
                expansion.error(
                    "artifact_dir",
                    None,
                    reason,
                    &stage.cwd.origin,
                    &stage.cwd.provenance,
                );
            }
        }
    }
    if expansion.errors.is_empty() {
        Ok(PreparedStage {
            size_arguments: expansion.size_arguments,
            kind: stage.kind,
            command: command.expect("no program error"),
            artifact_dir,
            cwd: cwd.expect("no cwd error"),
            shared_cwd: stage.shared_cwd(),
            environment,
            deadline: stage.deadline.clone(),
            stdout: stage.stdout.clone(),
            stderr: stage.stderr.clone(),
            limits: stage.limits.clone(),
            plan: stage.clone(),
        })
    } else {
        Err(PrepareErrors {
            errors: expansion.errors,
        })
    }
}

struct Expansion<'a> {
    ctx: &'a Context,
    platform: Platform,
    stage: StageKind,
    errors: Vec<PrepareError>,
    size_arguments: Vec<(usize, Vec<Option<OsString>>)>,
    size_fragments: Vec<Option<OsString>>,
}

impl Expansion<'_> {
    fn error(
        &mut self,
        field: &str,
        placeholder: Option<Placeholder>,
        kind: Reason,
        origin: &Origin,
        provenance: &Provenance,
    ) {
        self.errors.push(PrepareError {
            stage: self.stage,
            field: field.into(),
            placeholder,
            kind,
            origin: origin.clone(),
            provenance: provenance.clone(),
        });
    }

    fn text_error(&mut self, text: &TextValue, placeholder: Option<Placeholder>, kind: Reason) {
        self.error(
            &text.origin.key_path,
            placeholder,
            kind,
            &text.origin,
            &text.provenance,
        );
    }

    fn check_value(&mut self, text: &TextValue, placeholder: Option<Placeholder>, value: &OsStr) {
        if contains_nul(value) {
            self.text_error(text, placeholder, Reason::Nul);
        }
        if matches!(
            placeholder,
            Some(
                Placeholder::Source
                    | Placeholder::Sources
                    | Placeholder::SolutionSources
                    | Placeholder::SubmitDir
                    | Placeholder::SubmitFile
                    | Placeholder::Artifact
                    | Placeholder::ArtifactDir
                    | Placeholder::ProblemDir
                    | Placeholder::Workspace
                    | Placeholder::TestInput
                    | Placeholder::TestAnswer
            )
        ) && !native_absolute(value, self.platform)
        {
            self.text_error(text, placeholder, Reason::NotAbsolute);
        }
    }

    fn scalar(&mut self, text: &TextValue) -> Option<OsString> {
        let before = self.errors.len();
        if let Some(path) = &text.path {
            self.check_value(text, None, path.as_os_str());
            return (before == self.errors.len()).then(|| path.as_os_str().to_owned());
        }
        let mut result = OsString::new();
        self.size_fragments.clear();
        for (index, token) in text.tokens.iter().enumerate() {
            let value = match token {
                Token::Literal(literal) => {
                    if let Some(home) = text.expanded_home.as_ref().filter(|_| index == 0) {
                        if literal.starts_with("~/")
                            || (self.platform == Platform::Windows && literal.starts_with("~\\"))
                        {
                            join(home, OsStr::new(&literal[2..]), self.platform).into_os_string()
                        } else {
                            literal.as_str().into()
                        }
                    } else {
                        literal.as_str().into()
                    }
                }
                Token::Placeholder(placeholder) => match self.ctx.scalar(*placeholder) {
                    Ok(value) => {
                        self.check_value(text, Some(*placeholder), &value);
                        value
                    }
                    Err(kind) => {
                        self.text_error(text, Some(*placeholder), kind);
                        continue;
                    }
                },
            };
            result.push(&value);
            self.size_fragments
                .push(if matches!(token, Token::Placeholder(Placeholder::Size)) {
                    None
                } else {
                    Some(value)
                });
        }
        // Individual placeholders already received precise errors; this check
        // covers literal text and a captured native home without duplicating them.
        if contains_nul(&result)
            && !self.errors[before..]
                .iter()
                .any(|error| error.kind == Reason::Nul)
        {
            self.text_error(text, None, Reason::Nul);
        }
        (before == self.errors.len()).then_some(result)
    }

    fn arguments(&mut self, texts: &[TextValue]) -> Vec<OsString> {
        let mut args: Vec<OsString> = Vec::new();
        for text in texts {
            if let [
                Token::Placeholder(
                    placeholder @ (Placeholder::Sources | Placeholder::SolutionSources),
                ),
            ] = text.tokens.as_slice()
            {
                let ctx = self.ctx;
                let sources = if *placeholder == Placeholder::Sources {
                    ctx.sources()
                } else {
                    ctx.solution_sources()
                };
                match sources {
                    Ok(sources) => {
                        for source in sources {
                            self.check_value(text, Some(*placeholder), source.as_os_str());
                            args.push(source.as_os_str().to_owned());
                        }
                    }
                    Err(kind) => self.text_error(text, Some(*placeholder), kind),
                }
            } else if let Some(value) = self.scalar(text) {
                if text.tokens.contains(&Token::Placeholder(Placeholder::Size)) {
                    self.size_arguments
                        .push((args.len(), std::mem::take(&mut self.size_fragments)));
                }
                args.push(value);
            }
        }
        args
    }

    fn program(&mut self, text: &TextValue) -> Option<ProgramRequest> {
        let value = self.scalar(text)?;
        if value.is_empty() {
            self.text_error(text, None, Reason::EmptyProgram);
            return None;
        }
        let bytes = value.as_encoded_bytes();
        let drive_relative = self.platform == Platform::Windows
            && bytes.len() >= 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && !native_absolute(&value, self.platform);
        // Even C:tool (with no separator) is an invalid drive-relative result.
        if drive_relative {
            self.text_error(text, None, Reason::NotAbsolute);
            return None;
        }
        let separator =
            bytes.contains(&b'/') || (self.platform == Platform::Windows && bytes.contains(&b'\\'));
        if text.path.is_some() || (!text.lookup && separator) {
            if !native_absolute(&value, self.platform) {
                self.text_error(text, None, Reason::NotAbsolute);
                None
            } else {
                Some(ProgramRequest::Path(value.into()))
            }
        } else {
            Some(ProgramRequest::Lookup(value))
        }
    }

    fn extra(&mut self, args: &mut Vec<OsString>, extra: &[OsString], origin: &Origin) {
        for (index, value) in extra.iter().enumerate() {
            if contains_nul(value) {
                self.error(
                    &format!("extra_args[{index}]"),
                    None,
                    Reason::Nul,
                    origin,
                    &Provenance::Cli { flag: "--".into() },
                );
            }
            args.push(value.clone());
        }
    }
}

pub(super) fn environment(
    baseline: &Baseline,
    edits: &[EnvEdit],
    platform: Platform,
) -> Vec<(OsString, OsString)> {
    let mut entries: Vec<(OsString, OsString)> = Vec::new();
    for (name, value) in baseline.entries() {
        install(&mut entries, name.clone(), value.clone(), platform);
    }
    for edit in edits {
        match edit {
            EnvEdit::Remove(name) | EnvEdit::Unset(name) => {
                let folded = env_name_fold_os(platform, OsStr::new(&name.value));
                entries.retain(|(key, _): &(OsString, OsString)| {
                    env_name_fold_os(platform, key) != folded
                });
            }
            EnvEdit::Set { name, value }
                if matches!(name.value.as_str(), "ASAN_OPTIONS" | "UBSAN_OPTIONS")
                    && matches!(value.provenance, crate::config::Provenance::BuiltIn)
                    && entries.iter().any(|(key, _)| {
                        env_name_fold_os(platform, key)
                            == env_name_fold_os(platform, OsStr::new(&name.value))
                    }) => {}
            EnvEdit::Set { name, value } => install(
                &mut entries,
                name.value.clone().into(),
                value.value.clone().into(),
                platform,
            ),
        }
    }
    entries
}

/// Cwd is already an absolute native path. Explicit stage edits, including
/// removals and tombstones, always win over the Unix default.
pub(super) fn set_pwd(
    entries: &mut Vec<(OsString, OsString)>,
    edits: &[EnvEdit],
    cwd: &Path,
    platform: Platform,
) {
    if platform == Platform::Windows
        || edits.iter().any(|edit| {
            let name = match edit {
                EnvEdit::Remove(name) | EnvEdit::Unset(name) | EnvEdit::Set { name, .. } => name,
            };
            name.value == "PWD"
        })
    {
        return;
    }
    install(entries, "PWD".into(), cwd.as_os_str().to_owned(), platform);
}

fn install(
    entries: &mut Vec<(OsString, OsString)>,
    name: OsString,
    value: OsString,
    platform: Platform,
) {
    let folded = env_name_fold_os(platform, &name);
    if let Some(index) = entries
        .iter()
        .position(|(key, _): &(OsString, OsString)| env_name_fold_os(platform, key) == folded)
    {
        entries[index] = (name, value);
    } else {
        entries.push((name, value));
    }
}

/// Phase-3 local-limit support and range checks. On macOS, the informative
/// footprint capability probe reads a temporary child, never the user program.
pub fn limit_errors(limits: &crate::config::Limits) -> Vec<String> {
    let mut errors = Vec::new();
    let capabilities = crate::supervisor::capabilities();
    for (name, kind, value) in [
        (
            "address_space",
            crate::supervisor::LimitKind::AddressSpace,
            &limits.address_space,
        ),
        (
            "job_commit",
            crate::supervisor::LimitKind::JobCommit,
            &limits.job_commit,
        ),
        (
            "cgroup_memory",
            crate::supervisor::LimitKind::CgroupMemory,
            &limits.cgroup_memory,
        ),
        (
            "sampled_memory",
            crate::supervisor::LimitKind::SampledMemory,
            &limits.sampled_memory,
        ),
        (
            "cgroup_pids",
            crate::supervisor::LimitKind::CgroupPids,
            &limits.cgroup_pids,
        ),
        (
            "cpu_time",
            crate::supervisor::LimitKind::CpuTime,
            &limits.cpu_time,
        ),
    ] {
        let Some(value) = value else { continue };
        let supported = capabilities.limits.iter().any(|capability| {
            capability.kind == kind && capability.compiled && capability.probe.is_ok()
        });
        if !supported {
            errors.push(format!(
                "{}: limits.{name} unsupported on this platform",
                value.origin
            ));
            continue;
        }
        if kind == crate::supervisor::LimitKind::CgroupPids {
            if !(1..=4_194_304).contains(&value.value) {
                errors.push(format!("{}: limits.{name} outside range", value.origin));
            }
            continue;
        }
        if kind == crate::supervisor::LimitKind::CpuTime {
            if !(1..=86_400).contains(&value.value) {
                errors.push(format!("{}: limits.{name} outside range", value.origin));
            }
            #[cfg(target_os = "linux")]
            if let Ok(inherited) = crate::supervisor::cpu_inherited_hard() {
                if inherited.is_some_and(|hard| hard < value.value.saturating_add(1)) {
                    errors.push(format!(
                        "{}: limits.cpu_time exceeds inherited hard limit",
                        value.origin
                    ));
                }
            }
            continue;
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            // SAFETY: sysconf takes no pointer arguments and only reads the page size.
            let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
            #[allow(clippy::unnecessary_cast)] // rlim_t varies across Unix targets.
            let maximum = if kind == crate::supervisor::LimitKind::AddressSpace {
                libc::RLIM_INFINITY as u64
            } else {
                u64::MAX
            };
            let normalised = u64::try_from(page)
                .ok()
                .filter(|p| *p > 0)
                .and_then(|p| crate::supervisor::normalise_limit(value.value, p, maximum).ok());
            if normalised.is_none() {
                errors.push(format!(
                    "{}: limits.{name} outside the platform range after page rounding",
                    value.origin
                ));
            }
        }
    }
    errors
}
