//! Execution preparation and program resolution before admission or launch:
//! invocation declarations, native placeholder expansion, absolute cwd selection
//! and environment steps 1–3 (§4.3).
//!
//! Construct a [`Context`] from the invocation's plan and caller-allocated paths,
//! capture one [`Baseline`] per job, then call [`prepare`] for each invocation.
//! Source paths are exactly the supplied paths (captured copies when applicable);
//! this module never reads sources, allocates paths or falls back to originals.
//! Contexts retain their originating stage to prevent reuse with another plan's
//! declarations. Supplied undeclared bindings are construction errors.
//!
//! [`PreparedStage`] is not launchable. [`resolve`] performs program lookup and
//! launchability checks through [`Probe`], retaining diagnostics and launch kind.
//! Generated programs yield a [`DeferredStage`] checked only after their producer
//! succeeds. [`ResolvedStage::launch_command`] validates and lowers shell parts
//! to a [`LaunchCommand`] with literal positional arguments. Job
//! admission later injects `CPF_*`, stdin, sinks and normalized limits. Neither
//! preparation nor these types persist, hash or construct an execution spec.

mod context;
mod error;
mod inspect;
mod prepare;
mod probe;
mod resolve;
mod shell;

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use crate::config::{Deadline, Limits, ProgramValue, Sourced, StageKind, StagePlan, StreamCap};

pub use context::{
    CommandBindings, Context, InvocationDirs, LanguageBinding, ProblemBinding, SubmitBindings,
    TargetBindings, TestBinding,
};
pub use error::{PrepareError, PrepareErrorKind, PrepareErrors};
pub(crate) use inspect::{ToolStatus, inspect_program};
pub use prepare::{limit_errors, prepare};
pub use probe::{Executable, NativeProbe, Probe, ProbeResult};
pub use resolve::{
    CandidateReason, DeferredStage, EntryReason, LaunchKind, Resolution, ResolutionRecord,
    ResolutionTrace, ResolveError, ResolveErrorKind, ResolveErrors, ResolvedCommand,
    ResolvedProgram, ResolvedStage, SkippedCandidate, SkippedEntry, resolve,
};
pub use shell::{LaunchCommand, LowerError, LowerErrorKind};

/// One ordered native environment snapshot, captured once by the job caller.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Baseline {
    entries: Vec<(OsString, OsString)>,
}

impl Baseline {
    /// Capture the process environment; preparation itself never reads it.
    pub fn capture() -> Self {
        Self::from_entries(std::env::vars_os().collect())
    }

    /// Explicit ordered snapshot, useful for tests and injected job baselines.
    pub fn from_entries(entries: Vec<(OsString, OsString)>) -> Self {
        Self { entries }
    }

    pub fn entries(&self) -> &[(OsString, OsString)] {
        &self.entries
    }
}

/// A request only; no PATH search or filesystem inspection has occurred.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProgramRequest {
    Path(PathBuf),
    Lookup(OsString),
}

/// Shell parts are retained literally for the positional-argument adapter.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // Preserve the original interpreter metadata.
pub enum PreparedCommand {
    Argv {
        program: ProgramRequest,
        /// Excludes argv[0]; includes CLI extra arguments.
        args: Vec<OsString>,
    },
    Shell {
        interpreter: ProgramValue,
        script: Sourced<String>,
        args: Vec<OsString>,
    },
}

/// Expanded but unresolved, with the original plan's complete provenance.
/// Environment order is baseline order, replacements in place under the winning
/// spelling, then new names in edit order. Duplicate baseline names use the same
/// rule (last spelling/value, first position). Removed and re-added names append.
/// The default Unix PWD replaces its inherited value or appends if absent.
/// `environment` is exactly §4.3 steps 1–3; job admission owns step 4 (`CPF_*`).
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedStage {
    /// Native fragments for generator arguments containing a size placeholder.
    /// A missing fragment is the declared size; literal braces stay literal.
    pub size_arguments: Vec<(usize, Vec<Option<OsString>>)>,
    pub kind: StageKind,
    pub command: PreparedCommand,
    /// Producer output root, retained for lexical generated-program classification.
    pub artifact_dir: Option<PathBuf>,
    pub cwd: PathBuf,
    pub shared_cwd: bool,
    pub environment: Vec<(OsString, OsString)>,
    pub deadline: Deadline,
    pub stdout: StreamCap,
    pub stderr: StreamCap,
    /// Unnormalized C1 limits; support/rounding checks remain with admission.
    pub limits: Limits,
    pub plan: StagePlan,
}

pub(super) fn contains_nul(value: &OsStr) -> bool {
    // NUL has the same representation in UTF-8, WTF-8 and native Unix bytes.
    value.as_encoded_bytes().contains(&0)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) use resolve::helper_program;

#[cfg(test)]
mod tests;
