//! Owned, typed consumer plans for phases 1–2.
//!
//! [`load_config`] is the filesystem entry point. Inspection remains available
//! after errors; every plan accessor checks the complete diagnostic report.
//! Plans are declarative: programs, placeholders, source files and output paths
//! still need phase 3, and artifacts still need phase 4.
//!
//! # Consumers
//!
//! C2 takes [`StagePlan`] and [`TextValue`] for resolution and expansion. C4d
//! calls [`TargetPlan::template_destination`] before publishing a new problem.
//! C5 takes the selected language/profile and stages from [`LoadedConfig::target`].
//! C8 takes sources, artifacts and entry from that target. C10 takes
//! [`LoadedConfig::retention`] and [`LoadedConfig::workspace_ignore`]. C12a uses
//! [`LoadedConfig::command`], [`LoadedConfig::hooks`] and their context requirements;
//! the separate raw [`HookSettings`] are inputs to the later trust decision.
//! C13 uses diagnostics and [`LoadedConfig::merged`] for inspection, including
//! histories, explicit fields and ignored modifiers; it need not obtain a plan.

use std::collections::BTreeSet;
use std::fmt;
use std::path::PathBuf;

use super::{
    CapPolicy, CheckReport, Comparator, ContextRequirements, DeferredValue, Diagnostic,
    DiscoveryOptions, EffectiveNode, Environment, ExecutableStage, LayerKind, LayerSource,
    LayerState, MergedConfig, Operation, Origin, Platform, Provenance, PublishedLimit, RawLayer,
    RawNode, ResolvedTarget, Selection, Severity, StageHistory, StageKind, Token, TypedValue,
    check, compose, discover, load, resolve,
};

/// Invocation inputs. Paths are native paths; `current_dir` and discovered
/// workspace/problem paths should be absolute. Only `config_path` is rebased
/// against `current_dir`; a relative `config_path` with a `current_dir` that
/// is not absolute for `platform` is a discovery diagnostic. No process
/// environment or current directory is read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigRequest {
    pub environment: Environment,
    pub platform: Platform,
    pub current_dir: PathBuf,
    pub config_path: Option<PathBuf>,
    pub workspace_root: Option<PathBuf>,
    pub problem_file: Option<PathBuf>,
    /// In-memory prospective problem document, parsed at `problem_file` instead
    /// of reading it. Requires a workspace and problem path, just like loading
    /// an existing problem; used before `cpf add` publishes the record.
    pub prospective_problem: Option<String>,
    pub published_limit: Option<PublishedLimit>,
    pub operation: Operation,
    /// Language-only selection; ignored for an existing or prospective problem.
    pub language: Option<String>,
    pub profile: Option<String>,
    /// Already parsed CLI duration, in milliseconds.
    pub deadline_ms: Option<u64>,
}

/// All diagnostics accompanying a refused plan, including any warnings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigErrors {
    pub diagnostics: Vec<Diagnostic>,
}

impl fmt::Display for ConfigErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, diagnostic) in self.diagnostics.iter().enumerate() {
            if index != 0 {
                writeln!(f)?;
            }
            write!(f, "{}", crate::human::diagnostic_message(diagnostic))?;
        }
        Ok(())
    }
}
impl std::error::Error for ConfigErrors {}

/// An effective leaf with its supplying location and provenance.
#[derive(Clone, Debug, PartialEq)]
pub struct Sourced<T> {
    pub value: T,
    pub origin: Origin,
    pub provenance: Provenance,
    pub overlay: Option<String>,
}

fn sourced<T>(node: &EffectiveNode, value: T) -> Sourced<T> {
    Sourced {
        value,
        origin: node.origin.clone(),
        provenance: node.provenance.clone(),
        overlay: node.overlay.clone(),
    }
}

fn built_in<T>(key: &str, value: T) -> Sourced<T> {
    Sourced {
        value,
        origin: super::stages::origin(key, "<built-in>"),
        provenance: Provenance::BuiltIn,
        overlay: None,
    }
}

/// Parsed text, without phase-3 expansion. Paths and native home prefixes are
/// copied from phase 1 without converting them through UTF-8.
#[derive(Clone, Debug, PartialEq)]
pub struct TextValue {
    /// Phase-1 text for input fingerprints: joined paths and expanded home,
    /// retaining literal placeholders and brace escaping before phase 3.
    pub unexpanded: std::ffi::OsString,
    pub tokens: Vec<Token>,
    pub path: Option<PathBuf>,
    pub lookup: bool,
    pub expanded_home: Option<PathBuf>,
    pub origin: Origin,
    pub provenance: Provenance,
    pub overlay: Option<String>,
}

fn text(node: &EffectiveNode) -> TextValue {
    let Some(TypedValue::Text(parsed)) = &node.typed else {
        unreachable!("validated execution text has parsed tokens")
    };
    TextValue {
        unexpanded: parsed.unexpanded.clone(),
        tokens: parsed.tokens.clone(),
        path: parsed.path.clone(),
        lookup: parsed.lookup,
        expanded_home: parsed.expanded_home.clone(),
        origin: node.origin.clone(),
        provenance: node.provenance.clone(),
        overlay: node.overlay.clone(),
    }
}

/// Literal shell program and its fixed `-c` argument (§5.3). Resolution is C2's
/// responsibility; the interpreter is never expanded for placeholders.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgramValue {
    pub program: TextValue,
    pub args: Vec<Sourced<String>>,
}

/// The two explicit command forms; no implicit shell is introduced.
#[derive(Clone, Debug, PartialEq)]
// Keep the owned command fields directly accessible to expansion consumers.
#[allow(clippy::large_enum_variant)]
pub enum StageCommand {
    Argv(Vec<TextValue>),
    Shell {
        interpreter: ProgramValue,
        /// Literal script; braces are not placeholder syntax here.
        script: Sourced<String>,
        args: Vec<TextValue>,
    },
}

/// Symbolic working directory or phase-1 parsed path text.
#[derive(Clone, Debug, PartialEq)]
// Path text carries full provenance; selectors need no allocation.
#[allow(clippy::large_enum_variant)]
pub enum Cwd {
    Run,
    Problem,
    Workspace,
    Path(TextValue),
}

/// Apply in list order after capturing the baseline environment. `name` is
/// the spelling to install, including the winning Windows spelling; on Windows
/// a removal or unset matches baseline names using `env_name_fold_os` (§4.3).
/// Reserved `CPF_*` variables are injected later by the job consumer.
#[derive(Clone, Debug, PartialEq)]
// A set retains separate metadata for the installed name and literal value.
#[allow(clippy::large_enum_variant)]
pub enum EnvEdit {
    Remove(Sourced<String>),
    Unset(Sourced<String>),
    Set {
        name: Sourced<String>,
        /// Literal, never tokenized or expanded.
        value: Sourced<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Deadline {
    pub milliseconds: Sourced<u64>,
    /// A supplied configuration field or CLI override, rather than a default.
    pub explicit: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StreamCap {
    pub bytes: Sourced<u64>,
    pub policy: CapPolicy,
}

/// Limits from the active platform's composition: unrounded memory bytes,
/// task counts and integer CPU seconds. All kinds are retained so phase 3
/// can diagnose unsupported mechanisms;
/// this API neither rounds nor checks platform support.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limits {
    pub address_space: Option<Sourced<u64>>,
    pub job_commit: Option<Sourced<u64>>,
    pub cgroup_memory: Option<Sourced<u64>>,
    pub sampled_memory: Option<Sourced<u64>>,
    pub cgroup_pids: Option<Sourced<u64>>,
    pub cpu_time: Option<Sourced<u64>>,
}

/// Private proof that a plan was built by this module from a clean report;
/// it keeps plans from being assembled from inspectable, unchecked stages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Validated;

/// A stage obtained from C1c's executable capability. It still needs C2's
/// context, program resolution and expansion before launch. Only this module
/// constructs plans; their fields are readable and may be adjusted by the
/// planner (e.g. appended `cpf cmd` arguments).
#[derive(Clone, Debug, PartialEq)]
pub struct StagePlan {
    pub kind: StageKind,
    pub command: StageCommand,
    pub cwd: Sourced<Cwd>,
    pub environment: Vec<EnvEdit>,
    pub deadline: Deadline,
    pub stdout: StreamCap,
    pub stderr: StreamCap,
    pub limits: Limits,
    pub context: ContextRequirements,
    pub deferred: Vec<DeferredValue>,
    pub explicit_fields: BTreeSet<String>,
    pub history: StageHistory,
    _validated: Validated,
}

// A conversion cannot accept an inspectable, potentially invalid stage.
#[derive(Clone, Copy, Debug)]
enum ValidatedStage<'a> {
    Build(&'a ResolvedTarget),
    Run(&'a ResolvedTarget),
    Executable(ExecutableStage<'a>),
}

impl StagePlan {
    /// Supplying key paths for persisted execution evidence. Values and source
    /// spans are omitted; repeated origins are recorded once in stable order.
    pub(crate) fn configuration_origins(&self) -> Vec<Origin> {
        let mut origins = vec![
            self.cwd.origin.clone(),
            self.deadline.milliseconds.origin.clone(),
            self.stdout.bytes.origin.clone(),
            self.stderr.bytes.origin.clone(),
        ];
        match &self.command {
            StageCommand::Argv(argv) => {
                origins.extend(argv.iter().map(|value| value.origin.clone()))
            }
            StageCommand::Shell {
                interpreter,
                script,
                args,
            } => {
                origins.push(interpreter.program.origin.clone());
                origins.extend(interpreter.args.iter().map(|value| value.origin.clone()));
                origins.push(script.origin.clone());
                origins.extend(args.iter().map(|value| value.origin.clone()));
            }
        }
        for edit in &self.environment {
            match edit {
                EnvEdit::Remove(name) | EnvEdit::Unset(name) => origins.push(name.origin.clone()),
                EnvEdit::Set { name, value } => {
                    origins.push(name.origin.clone());
                    origins.push(value.origin.clone());
                }
            }
        }
        for limit in [
            &self.limits.address_space,
            &self.limits.job_commit,
            &self.limits.cgroup_memory,
            &self.limits.sampled_memory,
            &self.limits.cgroup_pids,
            &self.limits.cpu_time,
        ]
        .into_iter()
        .flatten()
        {
            origins.push(limit.origin.clone());
        }
        origins.sort_by(|a, b| {
            (&a.file, &a.key_path, a.line, a.col).cmp(&(&b.file, &b.key_path, b.line, b.col))
        });
        origins.dedup_by(|a, b| {
            a.file == b.file && a.key_path == b.key_path && a.line == b.line && a.col == b.col
        });
        for origin in &mut origins {
            origin.span = None;
        }
        origins
    }

    /// Every cwd except the fresh run directory is shared (§4.2).
    pub fn shared_cwd(&self) -> bool {
        !matches!(self.cwd.value, Cwd::Run)
    }

    fn from_executable(stage: ExecutableStage<'_>) -> Self {
        Self::validated(ValidatedStage::Executable(stage))
    }

    fn validated(stage: ValidatedStage<'_>) -> Self {
        let stage = match stage {
            ValidatedStage::Build(resolved) => {
                resolved.target().build.as_ref().expect("existing build")
            }
            ValidatedStage::Run(resolved) => &resolved.target().run,
            ValidatedStage::Executable(executable) => executable.stage(),
        };
        Self::from_composed(stage)
    }

    fn from_composed(stage: &super::ComposedStage) -> Self {
        let node = &stage.node;
        let command = if let Some(argv) = node.get("argv") {
            StageCommand::Argv(array(argv).iter().map(text).collect())
        } else {
            let shell = field(node, "shell");
            let interpreter = array(field(shell, "interpreter"));
            StageCommand::Shell {
                interpreter: ProgramValue {
                    program: text(&interpreter[0]),
                    args: interpreter[1..].iter().map(string).collect(),
                },
                script: string(field(shell, "script")),
                args: array(field(shell, "args")).iter().map(text).collect(),
            }
        };
        let cwd_node = field(node, "cwd");
        let cwd = if let Some(path) = cwd_node.get("path") {
            sourced(path, Cwd::Path(text(path)))
        } else {
            let selector = field(cwd_node, "selector");
            let value = match selector.string() {
                Some("run") => Cwd::Run,
                Some("problem") => Cwd::Problem,
                Some("workspace") => Cwd::Workspace,
                _ => unreachable!("validated cwd selector"),
            };
            sourced(selector, value)
        };
        let mut environment: Vec<EnvEdit> = node
            .get("env_remove")
            .into_iter()
            .flat_map(array)
            .map(|entry| EnvEdit::Remove(string(entry)))
            .collect();
        if let Some(env) = node.get("env").and_then(EffectiveNode::table) {
            for entry in env.values() {
                let name = sourced(entry, entry.name.clone());
                environment.push(if entry.is_tombstone() {
                    EnvEdit::Unset(name)
                } else {
                    EnvEdit::Set {
                        name,
                        value: string(entry),
                    }
                });
            }
        }
        Self {
            kind: stage.kind,
            command,
            cwd,
            environment,
            deadline: Deadline {
                milliseconds: quantity(field(node, "deadline_s")),
                explicit: stage.explicitly_set("deadline_s"),
            },
            stdout: StreamCap {
                bytes: quantity(field(node, "stdout_cap")),
                policy: stage.stdout_policy,
            },
            stderr: StreamCap {
                bytes: quantity(field(node, "stderr_cap")),
                policy: stage.stderr_policy,
            },
            limits: Limits {
                address_space: node.at(&["limits", "address_space"]).map(quantity),
                job_commit: node.at(&["limits", "job_commit"]).map(quantity),
                cgroup_memory: node.at(&["limits", "cgroup_memory"]).map(quantity),
                sampled_memory: node.at(&["limits", "sampled_memory"]).map(quantity),
                cgroup_pids: node.at(&["limits", "cgroup_pids"]).map(quantity),
                cpu_time: node.at(&["limits", "cpu_time"]).map(quantity),
            },
            context: stage.context,
            deferred: stage.deferred.clone(),
            explicit_fields: stage.explicit_fields.clone(),
            history: stage.history.clone(),
            _validated: Validated,
        }
    }
}

/// Language submission settings; still declarative until phase 3 supplies
/// captured paths, resolves the tools and checks the accident guard.
#[derive(Clone, Debug, PartialEq)]
pub struct SubmitPlan {
    pub stage: StagePlan,
    pub version: Option<Box<SubmitProbe>>,
    pub test: Sourced<bool>,
    pub judge: Option<Sourced<String>>,
    pub profile: Option<Sourced<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubmitProbe {
    pub stage: StagePlan,
    pub expect: Sourced<String>,
}

pub(super) fn compile_submit_expect(pattern: &str) -> Result<regex::Regex, regex::Error> {
    regex::RegexBuilder::new(pattern)
        .size_limit(64 * 1024)
        .build()
}

impl SubmitProbe {
    /// The first stdout line only, with one trailing CR removed. An empty
    /// stream has no line. Matching searches unless the pattern anchors itself.
    pub fn version_line<'a>(&self, stdout: &'a [u8]) -> Option<&'a str> {
        if stdout.is_empty() {
            return None;
        }
        let line = stdout.split(|byte| *byte == b'\n').next()?;
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.len() > 256 {
            return None;
        }
        std::str::from_utf8(line).ok()
    }

    pub fn matches_version(&self, stdout: &[u8]) -> bool {
        self.version_line(stdout).is_some_and(|line| {
            compile_submit_expect(&self.expect.value)
                .expect("phase-1 validated version expect")
                .is_match(line)
        })
    }
}

impl SubmitPlan {
    fn from_composed(submit: &super::ComposedStage) -> Self {
        let stage = StagePlan::from_composed(submit);
        let version = submit.node.get("version").map(|version| {
            let mut probe = stage.clone();
            probe.kind = StageKind::SubmitProbe;
            probe.command =
                StageCommand::Argv(array(field(version, "argv")).iter().map(text).collect());
            probe.cwd = built_in("submit.version.cwd", Cwd::Run);
            probe.deadline = Deadline {
                milliseconds: built_in("submit.version.deadline_s", 10_000),
                explicit: false,
            };
            probe.stdout = StreamCap {
                bytes: built_in("submit.version.stdout_cap", 64 << 10),
                policy: CapPolicy::Kill,
            };
            probe.stderr = StreamCap {
                bytes: built_in("submit.version.stderr_cap", 64 << 10),
                policy: CapPolicy::Discard,
            };
            probe.limits = Limits::default();
            probe.deferred.clear();
            probe.explicit_fields.clear();
            probe.history.clear();
            probe.context = ContextRequirements::default();
            Box::new(SubmitProbe {
                stage: probe,
                expect: string(field(version, "expect")),
            })
        });
        Self {
            stage,
            version,
            test: sourced(
                field(&submit.node, "test"),
                field(&submit.node, "test")
                    .boolean()
                    .expect("validated submit.test"),
            ),
            judge: submit.node.get("judge").map(string),
            profile: submit.node.get("profile").map(string),
        }
    }
}

/// The mode depends only on the effective language table and the force flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitMode {
    SourceCopy,
    Stage,
}
impl SubmitMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::SourceCopy => "source_copy",
            Self::Stage => "stage",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubmitSettings {
    pub link: Sourced<bool>,
    pub clipboard: Sourced<bool>,
    /// None means the OS temporary directory, chosen by the phase-3 consumer.
    pub test_dir: Option<Sourced<PathBuf>>,
}

/// Validated problem-relative components. Constructed only from phase-1
/// validated source strings; no host-path parsing or filesystem access occurs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProblemPath {
    components: Vec<String>,
}

impl ProblemPath {
    pub(crate) fn from_role(file: &Sourced<String>) -> Self {
        role_path(file).value
    }

    /// Ordered UTF-8 components, validated without interpreting host separators.
    pub fn components(&self) -> &[String] {
        &self.components
    }
}

/// The selector that supplied the effective language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LanguageSource {
    Problem,
    DefaultLanguage,
    /// A language-only request, outside a selected problem.
    Selection,
}

/// Declarative output names; file extensions and fresh output roots are
/// handled by the execution consumer. Java's derived required class is included.
#[derive(Clone, Debug, PartialEq)]
pub enum Artifacts {
    File { name: Sourced<String> },
    Dir { required: Vec<Sourced<String>> },
}

/// Effective language settings and stages, obtained only after target resolution.
#[derive(Clone, Debug, PartialEq)]
pub struct TargetPlan {
    pub judge_limits: Option<super::judge_limits::Policy>,
    pub debug: Option<super::DebugRun>,
    pub output_only: Option<String>,
    pub language: Sourced<String>,
    pub language_source: LanguageSource,
    pub profile: Option<Sourced<String>>,
    pub build: Option<StagePlan>,
    pub run: StagePlan,
    /// Tool inputs; these alone supply `{sources}` and `{source}`.
    pub sources: Vec<Sourced<ProblemPath>>,
    /// Captured companions, excluded from tool inputs. Defaults to an empty list.
    pub support_files: Vec<Sourced<ProblemPath>>,
    /// Effective contestant files. Defaults derive from sources then support
    /// files, with Derived provenance on each member.
    pub solution_files: Vec<Sourced<ProblemPath>>,
    /// Absent for a language without an artifact declaration (e.g. Python)
    /// and for every build-free target, whose artifacts are never checked (§6.3).
    pub artifacts: Option<Artifacts>,
    /// Effective entry: problem `config.entry`, otherwise the language's entry.
    pub entry: Option<Sourced<String>>,
    /// Config-relative path already joined at load, without canonicalisation.
    pub template: Option<Sourced<PathBuf>>,
    pub compare: Sourced<Comparator>,
    pub ignored: StageHistory,
    pub build_history: StageHistory,
    _validated: Validated,
}

/// `cpf add` needs exactly one solution file for its template (§6.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateDestinationError {
    pub solution_file_count: usize,
    pub template_origin: Origin,
}

impl fmt::Display for TemplateDestinationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: template requires exactly one solution file, found {} solution files",
            self.template_origin, self.solution_file_count
        )
    }
}
impl std::error::Error for TemplateDestinationError {}

/// Borrowed template and validated destination, ready for C4d's copy checks.
pub type TemplateDestination<'a> = (&'a Sourced<PathBuf>, &'a Sourced<ProblemPath>);

impl TargetPlan {
    /// Adapt a validated role to the ordinary language build/run planner.
    pub(crate) fn for_role(role: &super::RoleSpec) -> Self {
        let (language, sources, support_files, entry, artifacts, build, run) = match &role.input {
            super::RoleInput::Built(built) => (
                built.language.clone(),
                built.sources.iter().map(role_path).collect(),
                built.support_files.iter().map(role_path).collect(),
                built.entry.clone(),
                built.artifacts.clone(),
                built.build.as_ref().map(StagePlan::from_composed),
                StagePlan::from_composed(&built.run),
            ),
            super::RoleInput::Prebuilt(prebuilt) => (
                Sourced {
                    value: "prebuilt".into(),
                    origin: prebuilt.program.origin.clone(),
                    provenance: prebuilt.program.provenance.clone(),
                    overlay: prebuilt.program.overlay.clone(),
                },
                vec![role_path(&prebuilt.program)],
                vec![],
                None,
                None,
                None,
                StagePlan::from_composed(&prebuilt.run),
            ),
        };
        Self {
            judge_limits: None,
            debug: None,
            output_only: None,
            language,
            language_source: LanguageSource::Problem,
            profile: None,
            build,
            run,
            sources,
            support_files,
            solution_files: vec![],
            artifacts,
            entry,
            template: None,
            compare: built_in("compare", Comparator::Tokens),
            ignored: StageHistory::default(),
            build_history: StageHistory::default(),
            _validated: Validated,
        }
    }

    /// Captured file declarations, in sources-then-support order (§6.2).
    pub fn captured_files(&self) -> impl Iterator<Item = &Sourced<ProblemPath>> {
        self.sources.iter().chain(&self.support_files)
    }

    /// Check the add-time solution-file count without reading or copying files.
    pub fn template_destination(
        &self,
    ) -> Result<Option<TemplateDestination<'_>>, TemplateDestinationError> {
        let Some(template) = &self.template else {
            return Ok(None);
        };
        if let [solution] = self.solution_files.as_slice() {
            Ok(Some((template, solution)))
        } else {
            Err(TemplateDestinationError {
                solution_file_count: self.solution_files.len(),
                template_origin: template.origin.clone(),
            })
        }
    }

    fn from_resolved(
        resolved: &ResolvedTarget,
        merged: &MergedConfig,
        selection: &Selection,
    ) -> Self {
        let target = resolved.target();
        let problem_language = merged.problem().and_then(|p| p.language());
        let (language, language_source) = if super::stages::has_problem(merged, selection) {
            if let Some(node) = problem_language {
                (string(node), LanguageSource::Problem)
            } else {
                (
                    string(merged.default_language().expect("resolved language")),
                    LanguageSource::DefaultLanguage,
                )
            }
        } else if selection.language.is_some() {
            (
                Sourced {
                    value: target.language.clone(),
                    origin: super::stages::origin("language", "<selection>"),
                    provenance: Provenance::Cli {
                        flag: "language".into(),
                    },
                    overlay: None,
                },
                LanguageSource::Selection,
            )
        } else {
            (
                string(merged.default_language().expect("resolved language")),
                LanguageSource::DefaultLanguage,
            )
        };
        let settings = &target.settings;
        Self {
            judge_limits: Some(super::judge_limits::Policy::compose(
                merged,
                &target.language,
                target.profile.as_deref(),
            )),
            debug: target.debug.clone(),
            output_only: None,
            language,
            language_source,
            profile: target.profile.as_ref().map(|value| Sourced {
                value: value.clone(),
                origin: super::stages::origin("profile", "<cli:--profile>"),
                provenance: Provenance::Cli {
                    flag: "--profile".into(),
                },
                overlay: None,
            }),
            build: target
                .build
                .as_ref()
                .map(|_| StagePlan::validated(ValidatedStage::Build(resolved))),
            run: StagePlan::validated(ValidatedStage::Run(resolved)),
            sources: problem_paths(settings.sources.as_ref()),
            support_files: problem_paths(Some(&settings.support_files)),
            solution_files: problem_paths(Some(&settings.solution_files)),
            artifacts: settings
                .artifacts
                .as_ref()
                .filter(|_| target.build.is_some())
                .and_then(role_artifacts),
            entry: settings.entry.as_ref().map(string),
            template: settings.template.as_ref().map(|node| {
                let path = field(node, "path");
                let Some(TypedValue::Path(value)) = &path.typed else {
                    unreachable!("validated template path")
                };
                sourced(path, value.clone())
            }),
            compare: settings.compare.as_ref().map_or_else(
                || built_in("compare", Comparator::Tokens),
                |node| {
                    let Some(TypedValue::Compare(value)) = &node.typed else {
                        unreachable!("validated comparator")
                    };
                    sourced(node, value.clone())
                },
            ),
            ignored: target.ignored.clone(),
            build_history: target.build_history.clone(),
            _validated: Validated,
        }
    }
}

/// Commands receive either null input or the current test's frozen input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stdin {
    Null,
    Test,
}

/// A command with its effective repetition, input and context settings (§8.1).
#[derive(Clone, Debug, PartialEq)]
pub struct CommandPlan {
    pub stage: StagePlan,
    pub needs_build: Sourced<bool>,
    pub for_each_test: Sourced<bool>,
    pub repeat: Sourced<u64>,
    pub keep_going: Sourced<bool>,
    pub stdin: Sourced<Stdin>,
    pub context: ContextRequirements,
    _validated: Validated,
}

impl CommandPlan {
    fn from_executable(executable: ExecutableStage<'_>) -> Self {
        let node = &executable.stage().node;
        let stdin = field(node, "stdin");
        Self {
            stage: StagePlan::from_executable(executable),
            needs_build: boolean(field(node, "needs_build")),
            for_each_test: boolean(field(node, "for_each_test")),
            repeat: quantity(field(node, "repeat")),
            keep_going: boolean(field(node, "keep_going")),
            stdin: sourced(
                stdin,
                match stdin.string() {
                    Some("null") => Stdin::Null,
                    Some("test") => Stdin::Test,
                    _ => unreachable!("validated stdin"),
                },
            ),
            context: executable.stage().context,
            _validated: Validated,
        }
    }
}

/// Raw values read only from the default user file. Absence is preserved;
/// §8.3's enabled default and trust/canonicalisation belong to C12c.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HookSettings {
    pub enabled: Option<Sourced<bool>>,
    pub trusted_workspaces: Option<Vec<Sourced<PathBuf>>>,
    pub user_file_replaced: bool,
}

/// One named hook invocation in the event's configured order.
#[derive(Clone, Debug, PartialEq)]
pub struct HookPlan {
    pub name: Sourced<String>,
    /// Hook-context stage, including its own deadline or the 30-second default.
    pub stage: StagePlan,
}

/// Both hook event lists, independent of enabled/trust decisions.
#[derive(Clone, Debug, PartialEq)]
pub struct HookPlans {
    pub on_switch: Vec<HookPlan>,
    pub after_test: Vec<HookPlan>,
}

/// Retention quantities with §7.3 defaults, without allocating job paths.
#[derive(Clone, Debug, PartialEq)]
pub struct Retention {
    pub keep_jobs: Sourced<u64>,
    pub job_bytes: Sourced<u64>,
    pub workspace_bytes: Sourced<u64>,
    pub cwd_bytes: Sourced<u64>,
    pub build_bytes: Sourced<u64>,
}

/// Inspection plus gated access to owned plans. Errors anywhere in the
/// phase-1/2 universe prevent every plan, even for an unrelated command.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedConfig {
    merged: MergedConfig,
    report: CheckReport,
    selection: Selection,
    diagnostics: Vec<Diagnostic>,
    hook_settings: HookSettings,
}

#[derive(Debug)]
pub(crate) struct InspectionStage {
    pub name: String,
    pub stage: StagePlan,
    pub entry: Option<String>,
}

impl LoadedConfig {
    /// Every phase-1/2 diagnostic, including errors in unused definitions.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Warnings never block a plan.
    pub fn has_errors(&self) -> bool {
        self.diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
    }

    /// Inspect even invalid or partial effective values and their histories.
    pub fn merged(&self) -> &MergedConfig {
        &self.merged
    }

    /// Typed judging declarations after all phase-1/2 checks; grants no role execution.
    pub fn judging(&self) -> Result<Option<&super::CheckConfig>, ConfigErrors> {
        self.clean()?;
        Ok(self.report.universe().check.as_deref())
    }

    pub fn stress(&self) -> Result<Option<&super::StressConfig>, ConfigErrors> {
        self.clean()?;
        Ok(self.report.universe().stress.as_deref())
    }

    /// Validated literal file names, with the problem-layer declaration's
    /// provenance. Execution consumers apply these only to test solutions.
    pub fn file_io(&self) -> Result<Option<Sourced<crate::report::FileIo>>, ConfigErrors> {
        self.clean()?;
        Ok(self.merged.at(&["config", "io"]).map(|io| {
            let name = |key| {
                io.get(key).map(|node| {
                    crate::names::PortableComponent::new(node.string().expect("validated io name"))
                        .expect("phase-1 portable component")
                })
            };
            sourced(
                io,
                crate::report::FileIo {
                    input: name("input"),
                    output: name("output"),
                },
            )
        }))
    }

    /// Inspect composed stages and derived defaults without an execution capability.
    pub fn universe(&self) -> &super::ComposedUniverse {
        self.report.universe()
    }

    /// All validated inspection stages, including every profile and the selected
    /// problem. This grants no phase-3 context and performs no tool probes.
    pub(crate) fn inspection_stages(&self) -> Result<Vec<InspectionStage>, ConfigErrors> {
        self.clean()?;
        let mut stages = Vec::new();
        let mut target_stages = |name: String, target: &super::ComposedTarget| {
            let entry = target
                .settings
                .entry
                .as_ref()
                .and_then(EffectiveNode::string)
                .map(str::to_owned);
            if let Some(build) = &target.build {
                stages.push(InspectionStage {
                    name: format!("{name}.build"),
                    stage: StagePlan::from_composed(build),
                    entry: entry.clone(),
                });
            }
            stages.push(InspectionStage {
                name: format!("{name}.run"),
                stage: StagePlan::from_composed(&target.run),
                entry: entry.clone(),
            });
            if let Some(submit) = &target.submit {
                let submit = SubmitPlan::from_composed(submit);
                stages.push(InspectionStage {
                    name: format!("{name}.submit"),
                    stage: submit.stage,
                    entry: entry.clone(),
                });
                if let Some(probe) = submit.version {
                    stages.push(InspectionStage {
                        name: format!("{name}.submit.version"),
                        stage: probe.stage,
                        entry,
                    });
                }
            }
        };
        for ((language, profile), target) in self
            .universe()
            .languages
            .iter()
            .filter(|_| !super::output_only::is_files(&self.merged))
        {
            let name = profile.as_ref().map_or_else(
                || format!("languages.{language}"),
                |p| format!("languages.{language}.profiles.{p}"),
            );
            target_stages(name, target);
        }
        if let Some(target) = &self.universe().selected {
            target_stages("target".into(), target);
        }
        if super::output_only::is_files(&self.merged) || super::run_twice::is_twice(&self.merged) {
            if let Some(check) = self.judging()? {
                for (role, spec) in crate::storage::inputs::roles::declarations(check) {
                    let target = TargetPlan::for_role(spec);
                    let name = crate::storage::inputs::roles::checker_name(check, spec)
                        .map_or_else(
                            || {
                                if role == crate::report::RoleName::Bridge {
                                    "check.run_twice.bridge".into()
                                } else {
                                    format!("check.{}", role.wire_token())
                                }
                            },
                            |name| format!("check.checkers.{name}"),
                        );
                    let entry = target.entry.as_ref().map(|e| e.value.clone());
                    if let Some(build) = target.build {
                        stages.push(InspectionStage {
                            name: format!("{name}.build"),
                            stage: build,
                            entry: entry.clone(),
                        });
                    }
                    stages.push(InspectionStage {
                        name: format!("{name}.run"),
                        stage: target.run,
                        entry,
                    });
                }
            }
            if let Some(submit) = self.submit()? {
                stages.push(InspectionStage {
                    name: "output_only.submit".into(),
                    stage: submit.stage,
                    entry: None,
                });
                if let Some(probe) = submit.version {
                    stages.push(InspectionStage {
                        name: "output_only.submit.version".into(),
                        stage: probe.stage,
                        entry: None,
                    });
                }
            }
        }
        for (name, stage) in &self.universe().commands {
            stages.push(InspectionStage {
                name: format!("commands.{name}"),
                stage: StagePlan::from_composed(stage),
                entry: self
                    .universe()
                    .selected
                    .as_ref()
                    .and_then(|target| target.settings.entry.as_ref())
                    .and_then(EffectiveNode::string)
                    .map(str::to_owned),
            });
        }
        Ok(stages)
    }

    /// Record-owned kind, defaulting to batch when the problem omitted it.
    pub fn problem_kind(&self) -> Result<&str, ConfigErrors> {
        self.clean()?;
        Ok(self
            .merged
            .problem_kind
            .as_deref()
            .and_then(EffectiveNode::string)
            .unwrap_or("batch"))
    }

    fn file_target(&self) -> TargetPlan {
        // Retain the capture policy in the existing target carrier. This stage
        // has no command and is never planned, probed or executed.
        let cap = self
            .merged
            .at(&["run", "stdout_cap"])
            .map_or_else(|| built_in("run.stdout_cap", 64 * 1024 * 1024), quantity);
        TargetPlan {
            judge_limits: None,
            debug: None,
            output_only: Some(super::output_only::pattern(&self.merged).into()),
            language: built_in("language", String::new()),
            language_source: LanguageSource::Problem,
            profile: None,
            build: None,
            run: StagePlan {
                kind: StageKind::Run,
                command: StageCommand::Argv(Vec::new()),
                cwd: built_in("cwd", Cwd::Run),
                environment: Vec::new(),
                deadline: Deadline {
                    milliseconds: built_in("deadline_s", 10_000),
                    explicit: false,
                },
                stdout: StreamCap {
                    bytes: cap,
                    policy: CapPolicy::Kill,
                },
                stderr: StreamCap {
                    bytes: built_in("stderr_cap", 1024 * 1024),
                    policy: CapPolicy::Kill,
                },
                limits: Limits::default(),
                context: ContextRequirements::default(),
                deferred: Vec::new(),
                explicit_fields: BTreeSet::new(),
                history: StageHistory::default(),
                _validated: Validated,
            },
            sources: Vec::new(),
            support_files: Vec::new(),
            solution_files: Vec::new(),
            artifacts: None,
            entry: None,
            template: None,
            compare: self
                .merged
                .at(&["config", "compare"])
                .or_else(|| self.merged.at(&["compare"]))
                .map_or_else(
                    || built_in("compare", Comparator::Tokens),
                    |node| {
                        let Some(TypedValue::Compare(value)) = &node.typed else {
                            unreachable!("validated comparator")
                        };
                        sourced(node, value.clone())
                    },
                ),
            ignored: StageHistory::default(),
            build_history: StageHistory::default(),
            _validated: Validated,
        }
    }

    /// Obtain the selected language's submit table after complete validation.
    pub fn submit(&self) -> Result<Option<SubmitPlan>, ConfigErrors> {
        self.target()?;
        if super::output_only::is_files(&self.merged) {
            return Ok(super::stages::output_submit(&self.merged)
                .as_deref()
                .map(SubmitPlan::from_composed));
        }
        Ok(self
            .universe()
            .selected
            .as_ref()
            .and_then(|target| target.submit.as_deref())
            .map(SubmitPlan::from_composed))
    }

    pub fn submit_mode(&self, source_copy: bool) -> Result<SubmitMode, ConfigErrors> {
        Ok(if !source_copy && self.submit()?.is_some() {
            SubmitMode::Stage
        } else {
            SubmitMode::SourceCopy
        })
    }

    pub fn submit_settings(&self) -> Result<SubmitSettings, ConfigErrors> {
        self.clean()?;
        Ok(SubmitSettings {
            link: self.merged.at(&["submit", "link"]).map_or_else(
                || built_in("submit.link", false),
                |node| sourced(node, node.boolean().expect("validated link boolean")),
            ),
            clipboard: self.merged.at(&["submit", "clipboard"]).map_or_else(
                || built_in("submit.clipboard", false),
                |node| sourced(node, node.boolean().expect("validated clipboard boolean")),
            ),
            test_dir: self.merged.at(&["submit", "test_dir"]).map(|node| {
                let Some(TypedValue::Path(path)) = &node.typed else {
                    unreachable!("validated config-relative path")
                };
                sourced(node, path.clone())
            }),
        })
    }

    /// Raw default-user trust inputs, available for inspection even after errors.
    pub fn hook_settings(&self) -> &HookSettings {
        &self.hook_settings
    }

    fn clean(&self) -> Result<(), ConfigErrors> {
        if self.has_errors() {
            Err(ConfigErrors {
                diagnostics: self.diagnostics.clone(),
            })
        } else {
            Ok(())
        }
    }

    /// Require a selected target, even if loading for a plain check permitted
    /// an unresolved language. Uses C1c's resolution capability.
    pub fn target(&self) -> Result<TargetPlan, ConfigErrors> {
        self.clean()?;
        if super::output_only::is_files(&self.merged) {
            return Ok(self.file_target());
        }
        let resolved = resolve(&self.merged, &self.selection)
            .map_err(|diagnostics| ConfigErrors { diagnostics })?;
        Ok(TargetPlan::from_resolved(
            &resolved,
            &self.merged,
            &self.selection,
        ))
    }

    /// Bind a declared solution as the target, retaining ordinary test stage
    /// composition, profile and deadline. Reused nodes retain their origins.
    pub(crate) fn interactor_target(
        &self,
        list: &str,
        index: usize,
        profile: Option<String>,
    ) -> Result<TargetPlan, crate::error::Error> {
        use super::EffectiveValue;
        use crate::error::Error;
        self.clean().map_err(|e| Error::Config(e.to_string()))?;
        let declaration = self.merged.at(&["check", "interactor_test"])
            .ok_or_else(|| Error::Config("interactor-test requires [check.interactor_test] and at least one declared solution".into()))?;
        let count = |key| {
            declaration
                .get(key)
                .and_then(EffectiveNode::array)
                .map_or(0, <[_]>::len)
        };
        if count("good") + count("bad") == 0 {
            return Err(Error::Config(
                "check.interactor_test: at least one declared solution is required".into(),
            ));
        }
        if list.is_empty() {
            for key in ["good", "bad"] {
                for index in 0..count(key) {
                    let _ = Box::new(self.interactor_target(key, index, profile.clone())?);
                }
            }
        }
        let list = if list.is_empty() {
            if count("good") > 0 { "good" } else { "bad" }
        } else {
            list
        };
        let solution = declaration
            .get(list)
            .and_then(EffectiveNode::array)
            .and_then(|solutions| solutions.get(index))
            .ok_or_else(|| Error::Internal("declared solution index out of range".into()))?;
        let mut merged = self.merged.clone();
        let super::EffectiveValue::Table(root) = &mut merged.root.value else {
            unreachable!("effective configuration root is a table")
        };
        let config = root
            .entry("config".into())
            .or_insert_with(|| solution.clone());
        config.name = "config".into();
        let EffectiveValue::Table(settings) = &mut config.value else {
            unreachable!("validated config is a table")
        };
        for key in [
            "language",
            "sources",
            "support_files",
            "entry",
            "solution_files",
            "template",
        ] {
            settings.remove(key);
        }
        for key in ["language", "sources", "support_files", "entry"] {
            if let Some(node) = solution.get(key) {
                settings.insert(key.into(), node.clone());
            }
        }
        let selection = Selection {
            operation: Operation::Test,
            profile,
            ..self.selection.clone()
        };
        let resolved = resolve(&merged, &selection)
            .map_err(|diagnostics| Error::Config(ConfigErrors { diagnostics }.to_string()))?;
        Ok(TargetPlan::from_resolved(&resolved, &merged, &selection))
    }

    /// Require a clean report and a named command; no target is needed here.
    pub fn command(&self, name: &str) -> Result<CommandPlan, ConfigErrors> {
        self.clean()?;
        let executable = self.report.executable().expect("clean report");
        executable
            .command(name)
            .map(CommandPlan::from_executable)
            .ok_or_else(|| {
                self.missing(
                    format!(
                        "no command {name:?}; configured: {}",
                        self.merged
                            .at(&["commands"])
                            .and_then(EffectiveNode::table)
                            .map(|t| t.keys().cloned().collect::<Vec<_>>().join(", "))
                            .unwrap_or_else(|| "none".into())
                    ),
                    "commands",
                )
            })
    }

    /// Preserve hook event order, including repeated command references.
    /// Enabled, trust and recursion decisions are deliberately deferred.
    pub fn hooks(&self) -> Result<HookPlans, ConfigErrors> {
        self.clean()?;
        let executable = self.report.executable().expect("clean report");
        let event = |key: &str| -> Vec<HookPlan> {
            self.merged
                .at(&["hooks", key])
                .into_iter()
                .flat_map(array)
                .map(|node| {
                    let name = string(node);
                    let stage = executable
                        .hook(&name.value)
                        .expect("validated hook reference");
                    HookPlan {
                        name,
                        stage: StagePlan::from_executable(stage),
                    }
                })
                .collect()
        };
        Ok(HookPlans {
            on_switch: event("on_switch"),
            after_test: event("after_test"),
        })
    }

    /// Effective retention values with all absent fields supplied by §7.3.
    pub fn retention(&self) -> Result<Retention, ConfigErrors> {
        self.clean()?;
        let value = |key: &str, default: u64| -> Sourced<u64> {
            self.merged
                .at(&["retention", key])
                .map_or_else(|| built_in(&format!("retention.{key}"), default), quantity)
        };
        Ok(Retention {
            keep_jobs: value("keep_jobs", 20),
            job_bytes: value("job_bytes", 1 << 30),
            workspace_bytes: value("workspace_bytes", 4 << 30),
            cwd_bytes: value("cwd_bytes", 256 << 20),
            build_bytes: value("build_bytes", 1 << 30),
        })
    }

    /// Optional workspace-relative editing link (absent by default).
    pub fn workspace_active(&self) -> Result<Option<Sourced<String>>, ConfigErrors> {
        self.clean()?;
        Ok(self.merged.at(&["workspace", "active"]).map(string))
    }

    /// Validated, uncompiled patterns; matching and visibility belong to the consumer.
    pub fn workspace_ignore(&self) -> Result<Vec<Sourced<String>>, ConfigErrors> {
        self.clean()?;
        Ok(self
            .merged
            .workspace_ignore()
            .into_iter()
            .flat_map(array)
            .map(string)
            .collect())
    }

    fn missing(&self, message: String, key: &str) -> ConfigErrors {
        let mut diagnostics = self.diagnostics.clone();
        diagnostics.push(Diagnostic {
            severity: Severity::Error,
            message,
            origin: super::stages::origin(key, "<selection>"),
            second_origin: None,
        });
        ConfigErrors { diagnostics }
    }
}

/// Discover, load, compose and check every phase-1/2 definition. Test and run
/// requests require a target immediately; other operations may call `target`
/// later (e.g. a build/add consumer), while command-only checks need none.
/// Discovery failures become diagnostics and an unknown user input; known
/// workspace/problem files are still loaded independently.
pub fn load_config(request: &ConfigRequest) -> LoadedConfig {
    crate::storage::crash::barrier("config.load");
    let options = DiscoveryOptions {
        config_override: request.config_path.clone(),
        workspace_root: request.workspace_root.clone(),
        problem_file: request
            .problem_file
            .clone()
            .filter(|_| request.prospective_problem.is_none()),
        // A relative base would silently resolve against the process directory.
        current_dir: Some(request.current_dir.clone())
            .filter(|dir| super::syntax::native_absolute(dir.as_os_str(), request.platform)),
    };
    let mut layers: Vec<RawLayer> = match discover(&request.environment, request.platform, &options)
    {
        Ok(sources) => load(&sources, &request.environment, request.platform),
        Err(error) => {
            let origin = super::stages::origin("", "<discovery>");
            let kind = if request.config_path.is_some() {
                LayerKind::OverrideUser
            } else {
                LayerKind::DefaultUser
            };
            let mut layers = vec![RawLayer {
                kind,
                platform: request.platform,
                file: origin.file.clone(),
                state: LayerState::Invalid(origin.clone()),
                problem_check: None,
                problem_stress: None,
                problem_outputs: None,
                problem_kind: None,
                problem_identity: None,
                diagnostics: vec![Diagnostic {
                    severity: Severity::Error,
                    message: error.to_string(),
                    origin,
                    second_origin: None,
                }],
            }];
            let mut sources: Vec<LayerSource> = Vec::new();
            if let Some(root) = &request.workspace_root {
                sources.push(LayerSource {
                    kind: LayerKind::Workspace,
                    file: super::syntax::join(
                        root,
                        std::ffi::OsStr::new("cpforge.toml"),
                        request.platform,
                    ),
                });
                if let Some(file) = &options.problem_file {
                    sources.push(LayerSource {
                        kind: LayerKind::Problem,
                        file: file.clone(),
                    });
                }
            }
            layers.extend(load(&sources, &request.environment, request.platform));
            layers
        }
    };
    if let (Some(_), Some(file), Some(document)) = (
        &request.workspace_root,
        &request.problem_file,
        &request.prospective_problem,
    ) {
        layers.push(super::parse(
            document.as_bytes(),
            &LayerSource {
                kind: LayerKind::Problem,
                file: file.clone(),
            },
            &request.environment,
            request.platform,
        ));
    }
    if !matches!(
        request.operation,
        Operation::Stress | Operation::Check | Operation::Inspect
    ) {
        for layer in &mut layers {
            layer.problem_stress = None;
            layer.diagnostics.retain(|d| {
                d.origin.key_path != "stress" && !d.origin.key_path.starts_with("stress.")
            });
        }
    }
    let hook_settings = raw_hook_settings(&layers, request.config_path.is_some());
    let merged = compose(&layers, request.platform);
    let selection = Selection {
        language: request.language.clone(),
        profile: request.profile.clone(),
        problem: request.workspace_root.is_some() && request.problem_file.is_some(),
        operation: request.operation,
        deadline_ms: request.deadline_ms,
        published_time_limit: request.published_limit.clone(),
    };
    let mut report = check(&merged, &selection);
    if matches!(
        request.operation,
        Operation::Test | Operation::Check | Operation::Inspect
    ) {
        if let (Some(file), Some(check)) = (&request.problem_file, report.universe.check.as_mut()) {
            let store = crate::tests_store::TestStore::new(
                file.parent().expect("problem parent").to_owned(),
            );
            if let Ok(catalog) = store.catalog() {
                if let Err(message) = check.resolve_catalog(&catalog) {
                    report.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        message,
                        origin: Origin {
                            file: file.clone(),
                            key_path: "check".into(),
                            line: None,
                            col: None,
                            span: None,
                        },
                        second_origin: None,
                    });
                }
            }
        }
    }
    let mut diagnostics = if matches!(request.operation, Operation::Test | Operation::Run)
        && !super::output_only::is_files(&merged)
    {
        match resolve(&merged, &selection) {
            Ok(resolved) => resolved.diagnostics().to_vec(),
            Err(diagnostics) => diagnostics,
        }
    } else {
        report.diagnostics().to_vec()
    };
    for diagnostic in report.diagnostics() {
        if !diagnostics.contains(diagnostic) {
            diagnostics.push(diagnostic.clone());
        }
    }
    let mut loaded = LoadedConfig {
        merged,
        report,
        selection,
        diagnostics,
        hook_settings,
    };
    if super::output_only::is_files(&loaded.merged) && !loaded.has_errors() {
        if let Some(file) = &request.problem_file {
            let store = crate::tests_store::TestStore::new(
                file.parent().expect("problem parent").to_owned(),
            );
            if let Ok(catalog) = store.catalog() {
                if let Err(error) =
                    crate::storage::outputs::mapping(&loaded.file_target(), &catalog)
                {
                    loaded.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        message: error.to_string(),
                        origin: Origin {
                            file: file.clone(),
                            key_path: "output_only.files".into(),
                            line: None,
                            col: None,
                            span: None,
                        },
                        second_origin: None,
                    });
                }
            }
        }
    }
    loaded
}

fn raw_hook_settings(layers: &[RawLayer], user_file_replaced: bool) -> HookSettings {
    let mut settings = HookSettings {
        user_file_replaced,
        ..HookSettings::default()
    };
    let Some(layer) = layers
        .iter()
        .find(|layer| layer.kind == LayerKind::DefaultUser)
    else {
        return settings;
    };
    let LayerState::Loaded(root) = &layer.state else {
        return settings;
    };
    let Some(hooks) = root.get("hooks") else {
        return settings;
    };
    // These are raw default-user values, never values from the merged tree.
    if let Some(node) = hooks.get("enabled").filter(|node| !node.invalid) {
        if let super::RawValue::Boolean(value) = node.value {
            settings.enabled = Some(raw_sourced(node, value));
        }
    }
    if let Some(node) = hooks
        .get("trusted_workspaces")
        .filter(|node| !node.has_errors())
    {
        if let super::RawValue::Array(entries) = &node.value {
            settings.trusted_workspaces = Some(
                entries
                    .iter()
                    .map(|entry| {
                        raw_sourced(
                            entry,
                            PathBuf::from(entry.string().expect("validated trusted path")),
                        )
                    })
                    .collect(),
            );
        }
    }
    settings
}

fn raw_sourced<T>(node: &RawNode, value: T) -> Sourced<T> {
    Sourced {
        value,
        origin: node.origin.clone(),
        provenance: Provenance::File {
            path: node.origin.file.clone(),
            line: node.origin.line,
            col: node.origin.col,
        },
        overlay: None,
    }
}

fn field<'a>(node: &'a EffectiveNode, key: &str) -> &'a EffectiveNode {
    node.get(key).expect("validated stage field")
}
fn array(node: &EffectiveNode) -> &[EffectiveNode] {
    node.array().expect("validated array")
}
fn role_path(file: &Sourced<String>) -> Sourced<ProblemPath> {
    Sourced {
        value: ProblemPath {
            components: file.value.split('/').map(str::to_owned).collect(),
        },
        origin: file.origin.clone(),
        provenance: file.provenance.clone(),
        overlay: file.overlay.clone(),
    }
}

pub(crate) fn role_artifacts(node: &EffectiveNode) -> Option<Artifacts> {
    if let Some(file) = node.get("file") {
        file.string()?;
        Some(Artifacts::File { name: string(file) })
    } else {
        let required = node
            .get("required")?
            .array()?
            .iter()
            .map(|file| {
                file.string()?;
                Some(string(file))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Artifacts::Dir { required })
    }
}

fn problem_paths(node: Option<&EffectiveNode>) -> Vec<Sourced<ProblemPath>> {
    node.into_iter()
        .flat_map(array)
        .map(|file| {
            sourced(
                file,
                ProblemPath {
                    components: file
                        .string()
                        .expect("validated problem path")
                        .split('/')
                        .map(str::to_owned)
                        .collect(),
                },
            )
        })
        .collect()
}
fn string(node: &EffectiveNode) -> Sourced<String> {
    sourced(node, node.string().expect("validated string").to_owned())
}
fn boolean(node: &EffectiveNode) -> Sourced<bool> {
    sourced(node, node.boolean().expect("validated boolean"))
}
fn quantity(node: &EffectiveNode) -> Sourced<u64> {
    let value = match node.typed {
        Some(
            TypedValue::Milliseconds(value) | TypedValue::Bytes(value) | TypedValue::Count(value),
        ) => value,
        _ => unreachable!("validated quantity"),
    };
    sourced(node, value)
}

#[cfg(test)]
#[path = "api_tests.rs"]
mod tests;
