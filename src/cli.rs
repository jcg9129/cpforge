//! Command-line argument definitions.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

// Flatten into each job command as it is implemented. Existing catalog and
// metadata commands have no schema-1 machine document.
pub use crate::transport::MachineArgs;

/// Command-line arguments for `cpf`.
#[derive(Debug, Parser)]
#[command(name = "cpf", version, about)]
pub struct Cli {
    /// Control colored output.
    #[arg(long, global = true, value_enum, default_value_t = Color::Auto)]
    pub color: Color,

    /// Select a problem (<name>, local:<name>, site:native or <contest>/<label>).
    #[arg(long, global = true)]
    pub problem: Option<String>,

    /// Replace the default user configuration for this invocation (disables hooks).
    #[arg(long, global = true)]
    pub config: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Workspace commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Download or refetch problems and sample tests, or inspect fetch history.
    Fetch(FetchArgs),
    /// Add tags to a problem or contest.
    Tag(TagArgs),
    /// Remove tags from a problem or contest.
    Untag(TagArgs),
    /// Set a problem's workflow status.
    Mark {
        target: String,
        #[arg(value_parser = status_name)]
        status: String,
    },
    /// Locate or create a problem's notes.
    Notes {
        reference: Option<String>,
        #[arg(long)]
        path: bool,
        #[arg(long)]
        json: bool,
    },
    /// List active or archived problems and contests.
    Ls(ListArgs),
    /// Search problem metadata and notes.
    Search(SearchArgs),
    /// Search for failing inputs or replay a saved failure.
    Stress(StressArgs),
    /// Check an interactor against declared good and bad solutions.
    InteractorTest {
        #[command(flatten)]
        cache: CacheArgs,
        #[arg(long = "case")]
        cases: Vec<String>,
        #[arg(long)]
        profile: Option<String>,
        /// Override only the solution run deadline, validated as for `cpf test`.
        #[arg(long, allow_hyphen_values = true)]
        deadline: Option<String>,
    },
    /// Prepare a submission version.
    #[command(visible_alias = "submit")]
    SubmitPrep(SubmitArgs),
    /// Plan or apply an archive, or finish an archive transaction.
    Archive(ArchiveArgs),
    /// Inspect or purge quarantined archive files.
    Quarantine {
        #[command(subcommand)]
        command: QuarantineCommand,
    },
    /// Restore a verified archive snapshot.
    Restore {
        snapshot: String,
        #[arg(long)]
        into: Option<String>,
        #[arg(long)]
        partial: bool,
        #[arg(long)]
        root: Vec<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Inspect configuration without creating jobs or changing the workspace.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Remove build-cache entries under their key locks.
    Cache {
        #[command(subcommand)]
        command: CacheCommand,
    },
    /// Apply configured job retention and build-cache LRU eviction.
    Prune,
    /// Inspect configuration, toolchains and machine capabilities.
    Doctor,

    /// Run a configured command in a managed job.
    Cmd {
        #[command(flatten)]
        cache: CacheArgs,
        name: String,
        #[arg(long)]
        profile: Option<String>,
        #[command(flatten)]
        machine: MachineArgs,
        /// Arguments appended verbatim to the configured command.
        #[arg(last = true)]
        extra: Vec<std::ffi::OsString>,
    },
    /// Compile the selected problem in a fresh job directory.
    Build {
        #[command(flatten)]
        cache: CacheArgs,
        /// Select a language profile for this build.
        #[arg(long)]
        profile: Option<String>,
        #[command(flatten)]
        machine: MachineArgs,
    },
    /// Build and run the selected problem once with console I/O.
    Run {
        #[command(flatten)]
        cache: CacheArgs,
        /// Select a language profile.
        #[arg(long)]
        profile: Option<String>,
        /// Override only the run deadline (e.g. 500ms, 2s, 1m).
        #[arg(long, allow_hyphen_values = true)]
        deadline: Option<String>,
    },
    /// Run selected tests, or manage the problem's test catalog.
    Test {
        #[command(flatten)]
        cache: CacheArgs,
        #[command(flatten)]
        playback: TestPlaybackArgs,
        /// Rerun eligible failed sessions with their recorded seeds.
        #[arg(long, value_parser = job_id)]
        rerun: Option<String>,
        /// Run exactly these registered ids, including disabled tests, in order.
        #[arg(long = "case", action = clap::ArgAction::Append)]
        cases: Vec<String>,
        /// Select a language profile.
        #[arg(long)]
        profile: Option<String>,
        /// Override only the run deadline (e.g. 500ms, 2s, 1m).
        #[arg(long, allow_hyphen_values = true)]
        deadline: Option<String>,
        #[command(flatten)]
        machine: MachineArgs,
        #[command(subcommand)]
        command: Option<TestCommand>,
    },
    /// Compare current files with the last completed run (read-only).
    Status {
        /// A problem (<name>, local:<name>, site:native or <contest>/<label>),
        /// or a contest (contest:<name>, or a bare name naming no problem).
        #[arg(conflicts_with = "all")]
        reference: Option<String>,
        /// Every problem of the workspace.
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        filters: Filters,
        /// Write the status document to stdout.
        #[arg(long)]
        json: bool,
    },
    /// Adopt an existing file, relative to the selected problem directory.
    Adopt { path: PathBuf },
    /// Validate and print a workspace ignore setting (does not edit configuration).
    Ignore { pattern: String },
    /// Inspect workspace records and optionally repair supported inconsistencies.
    Fsck {
        /// Repair dangling membership, orphan facts and an unavailable sequence.
        #[arg(long)]
        apply: bool,
    },
    /// Plan removal of inactive job directories and the cache.
    Clean {
        /// Remove them (active jobs are always kept).
        #[arg(long)]
        apply: bool,
    },
    /// Print ignore patterns for tool-owned content.
    Gitignore {
        /// Maintain the cpforge block in <root>/.gitignore.
        #[arg(long)]
        write: bool,
    },
    /// Print the problem selected for this invocation.
    Current {
        /// Print the absolute problem directory instead of its identity.
        #[arg(long)]
        path: bool,
    },
    /// Change the saved problem selection.
    Switch {
        /// Existing problem name, identity, or <contest>/<label> reference.
        reference: String,
    },
    /// Add a local problem, optionally to a contest.
    Add {
        /// Problem name (the identity becomes `local:<name>`).
        name: String,
        /// Contest to add the problem to.
        #[arg(long)]
        contest: Option<String>,
        /// Problem label within the contest (requires --contest).
        #[arg(long, requires = "contest")]
        label: Option<String>,
        /// Language recorded for the new problem and used for its template.
        #[arg(long)]
        language: Option<String>,
    },
    /// Initialise an existing directory as a workspace.
    Init {
        /// Workspace directory (defaults to the current directory).
        #[arg(default_value = ".")]
        path: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum CacheCommand {
    /// Clear supported build entries, skipping busy keys and keeping newer entries.
    Clear {
        /// Write the cache maintenance document to stdout.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum TestCommand {
    /// Copy a new custom test; paths (including FIFOs) are read as streams.
    Add {
        /// Input path, or - for stdin (captured before locking).
        #[arg(
            long,
            required_unless_present = "from_stress",
            conflicts_with = "from_stress"
        )]
        input: Option<PathBuf>,
        /// Register the input and validated answer of a saved stress failure.
        #[arg(long, value_parser = failure_id, conflicts_with = "answer")]
        from_stress: Option<String>,
        /// Assign this test to a declared scoring group.
        #[arg(long, value_parser = group_name)]
        group: Option<String>,
        /// Answer path, or - for stdin; omit for no reference answer.
        #[arg(long)]
        answer: Option<PathBuf>,
    },
    /// List registered tests, candidates and strays (human-readable, unstable format).
    Ls,
    /// Register existing files; paths are relative to the current directory.
    Register {
        input: PathBuf,
        /// Reference answer; otherwise use a sibling .ans if it exists.
        #[arg(long, conflicts_with = "no_answer")]
        answer: Option<PathBuf>,
        /// Deliberately register without a reference answer.
        #[arg(long)]
        no_answer: bool,
        /// Stable test id (defaults to a valid, available input stem).
        #[arg(long)]
        id: Option<String>,
    },
    /// Enable a registered test.
    Enable { id: String },
    /// Disable a registered test.
    Disable { id: String },
}

/// Invocation-only cache policy, applied to every managed build.
#[derive(Clone, Copy, Debug, Default, Args)]
pub struct CacheArgs {
    /// Enable best-effort deterministic build reuse.
    #[arg(long)]
    pub cache: bool,
    /// Disable build reuse, including when --cache is also supplied.
    #[arg(long)]
    pub no_cache: bool,
}

impl CacheArgs {
    pub fn enabled(self, configured: bool) -> bool {
        !self.no_cache && (self.cache || configured)
    }
}

/// Requested output color policy (stored for future commands).
#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum Color {
    Auto,
    Always,
    Never,
}

/// Read-only configuration inspection.
#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Show effective declarative values and job-time requirements.
    Show {
        #[arg(long)]
        origin: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Validate all layers, languages, profiles and commands.
    Check {
        /// Also locate external programs; missing programs are informative.
        #[arg(long)]
        tools: bool,
    },
    /// List discovered configuration files and their existence.
    Paths,
}

#[derive(Debug, Args)]
pub struct FetchArgs {
    /// Site URL or existing problem / contest reference.
    #[arg(required_unless_present = "history")]
    pub reference: Option<String>,
    /// Read all fetch records and the latest attempt without locking or networking.
    #[arg(long, conflicts_with_all = ["only", "all_in_section", "disable_removed", "offline", "json"])]
    pub history: bool,
    /// Select a contest label or CSES task number (repeatable; at most 50 members).
    #[arg(long)]
    pub only: Vec<String>,
    /// Fetch the section containing the supplied CSES task URL.
    #[arg(long)]
    pub all_in_section: bool,
    /// Disable registered samples that disappeared upstream.
    #[arg(long)]
    pub disable_removed: bool,
    /// Read cached pages only; send no requests.
    #[arg(long)]
    pub offline: bool,
    /// Write one schema-1 document to stdout; outcomes and warnings stay on stderr.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct TagArgs {
    pub target: String,
    #[arg(required = true, num_args = 1.., value_parser = tag_name)]
    pub tags: Vec<String>,
}

/// Shared problem filters. Empty filters preserve the existing status path.
#[derive(Clone, Debug, Default, Args)]
pub struct Filters {
    #[arg(long, value_parser = status_name)]
    pub status: Vec<String>,
    #[arg(long, value_parser = tag_name)]
    pub tag: Vec<String>,
    #[arg(long, value_parser = site_name)]
    pub site: Vec<String>,
    #[arg(long, value_parser = identifier)]
    pub contest: Vec<String>,
    #[arg(long, value_parser = date_range)]
    pub created: Option<String>,
    #[arg(long, value_parser = date_range)]
    pub updated: Option<String>,
    #[arg(long, value_parser = date_range)]
    pub solved: Option<String>,
    #[arg(long, value_parser = date_range)]
    pub archived_in: Option<String>,
}
impl Filters {
    pub fn has_dates(&self) -> bool {
        self.created.is_some()
            || self.updated.is_some()
            || self.solved.is_some()
            || self.archived_in.is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.status.is_empty()
            && self.tag.is_empty()
            && self.site.is_empty()
            && self.contest.is_empty()
            && self.created.is_none()
            && self.updated.is_none()
            && self.solved.is_none()
            && self.archived_in.is_none()
    }
}

#[derive(Debug, Args)]
pub struct ListArgs {
    #[command(flatten)]
    pub filters: Filters,
    #[arg(long, conflicts_with_all = ["status", "contest", "created", "updated", "solved", "archived_in"])]
    pub contests: bool,
    #[arg(long)]
    pub archived: bool,
    #[arg(long, requires = "archived")]
    pub root: Vec<PathBuf>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct SearchArgs {
    #[arg(required = true, num_args = 1..=16, value_parser = nonempty_term)]
    pub terms: Vec<String>,
    #[command(flatten)]
    pub filters: Filters,
    #[arg(long)]
    pub no_notes: bool,
    #[arg(long)]
    pub no_archives: bool,
    #[arg(long)]
    pub root: Vec<PathBuf>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct StressArgs {
    #[command(flatten)]
    pub cache: CacheArgs,
    #[arg(long, conflicts_with = "replay_binaries")]
    pub profile: Option<String>,
    /// Validated as for `cpf test` (a configuration error, not a usage error).
    #[arg(long, allow_hyphen_values = true)]
    pub deadline: Option<String>,
    #[arg(long, value_parser = failure_id, conflicts_with = "replay_binaries")]
    pub replay: Option<String>,
    #[arg(long, value_parser = failure_id, num_args = 0..=1)]
    pub replay_binaries: Option<Option<String>>,
    /// Play the saved candidate transcript against one diagnostic solution run.
    #[arg(long, value_parser = failure_id, conflicts_with_all = ["replay", "seed", "iterations", "time", "keep_going", "shrink", "shrink_attempts", "shrink_time"])]
    pub replay_transcript: Option<String>,
    /// Feed recorded successful input prefixes without output-byte gates.
    #[arg(long, requires = "replay_transcript")]
    pub eager: bool,
    #[arg(long, value_parser = seed, conflicts_with_all = ["replay", "replay_binaries"])]
    pub seed: Option<u64>,
    #[arg(long, value_parser = iteration_budget, conflicts_with_all = ["replay", "replay_binaries"])]
    pub iterations: Option<u64>,
    #[arg(long, value_parser = duration, conflicts_with_all = ["replay", "replay_binaries"])]
    pub time: Option<String>,
    #[arg(long, conflicts_with_all = ["replay", "replay_binaries"])]
    pub keep_going: bool,
    #[arg(long, conflicts_with_all = ["replay", "replay_binaries", "keep_going"])]
    pub shrink: bool,
    #[arg(long, value_parser = shrink_attempt_budget, conflicts_with_all = ["replay", "replay_binaries", "keep_going"])]
    pub shrink_attempts: Option<u32>,
    #[arg(long, value_parser = duration, conflicts_with_all = ["replay", "replay_binaries", "keep_going"])]
    pub shrink_time: Option<String>,
    #[command(flatten)]
    pub machine: MachineArgs,
    #[command(subcommand)]
    pub command: Option<StressCommand>,
}

/// Validated command policy shared by the two transcript selectors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptPlayback {
    pub selector: String,
    pub preserved: bool,
    pub eager: bool,
}

#[derive(Clone, Debug, Default, Args)]
pub struct TestPlaybackArgs {
    /// Play a retained failed session, selected by job/test or job/solution-run.
    #[arg(long, value_parser = transcript_selector, conflicts_with_all = ["rerun", "cases"])]
    pub replay_transcript: Option<String>,
    /// Use the retained solution program with current run stages and limits.
    #[arg(long, requires = "replay_transcript", conflicts_with = "profile")]
    pub replay_binaries: bool,
    /// Feed recorded successful input prefixes without output-byte gates.
    #[arg(long, requires = "replay_transcript")]
    pub eager: bool,
}
impl TestPlaybackArgs {
    pub fn request(&self) -> Option<TranscriptPlayback> {
        self.replay_transcript
            .as_ref()
            .map(|selector| TranscriptPlayback {
                selector: selector.clone(),
                preserved: self.replay_binaries,
                eager: self.eager,
            })
    }
}
impl StressArgs {
    /// The optional value preserves ordinary stress syntax. Its interpretation
    /// depends on the transcript selector, independent of argument order.
    pub fn validate_playback(&self) -> Result<(), clap::Error> {
        let invalid = if self.replay_transcript.is_some() {
            self.replay_binaries.as_ref().is_some_and(Option::is_some)
        } else {
            matches!(self.replay_binaries, Some(None))
                || (self.replay_binaries.is_some() && self.deadline.is_some())
        };
        if invalid {
            return Err(clap::Error::raw(
                clap::error::ErrorKind::ArgumentConflict,
                "use valueless --replay-binaries with --replay-transcript; ordinary stress --replay-binaries requires a failure id and conflicts with --deadline",
            ));
        }
        Ok(())
    }
    pub fn playback_request(&self) -> Option<TranscriptPlayback> {
        self.replay_transcript
            .as_ref()
            .map(|selector| TranscriptPlayback {
                selector: selector.clone(),
                preserved: self.replay_binaries.is_some(),
                eager: self.eager,
            })
    }
}

fn transcript_selector(value: &str) -> Result<String, String> {
    let (job, suffix) = value
        .split_once('/')
        .ok_or_else(|| "expected <job>/<test-id> or <job>/<run-id>".to_owned())?;
    job_id(job)?;
    identifier(suffix)?;
    Ok(value.to_owned())
}
#[derive(Debug, Subcommand)]
pub enum StressCommand {
    /// List saved stress failures without checking their hashes.
    Ls {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
pub struct SubmitArgs {
    #[command(flatten)]
    pub cache: CacheArgs,
    #[arg(long, conflicts_with_all = ["profile", "judge", "events"])]
    pub source_copy: bool,
    #[arg(long)]
    pub no_test: bool,
    #[arg(long)]
    pub profile: Option<String>,
    #[arg(long)]
    pub judge: Option<String>,
    #[arg(long, conflicts_with = "no_copy")]
    pub copy: bool,
    #[arg(long)]
    pub no_copy: bool,
    #[arg(long, conflicts_with = "events")]
    pub json: bool,
    #[arg(long)]
    pub events: bool,
}

#[derive(Clone, Debug, Args)]
pub struct ArchiveArgs {
    #[arg(required_unless_present_any = ["resume", "close"], conflicts_with_all = ["resume", "close"])]
    pub target: Option<String>,
    #[arg(long, conflicts_with_all = ["resume", "close"])]
    pub to: Option<PathBuf>,
    #[arg(long, conflicts_with_all = ["resume", "close"])]
    pub keep_profile: Option<String>,
    #[arg(long, value_parser = ["trash", "quarantine", "delete", "keep"], conflicts_with_all = ["resume", "close"])]
    pub cleanup: Option<String>,
    #[arg(long, value_parser = ["error", "reuse-identical", "new"], conflicts_with_all = ["resume", "close"])]
    pub on_existing: Option<String>,
    #[arg(long)]
    pub apply: bool,
    #[arg(long, requires = "apply", conflicts_with_all = ["resume", "close"])]
    pub plan: Option<String>,
    #[arg(long, num_args = 0..=1, value_parser = archive_transaction, conflicts_with = "close")]
    pub resume: Option<Option<String>>,
    #[arg(long, value_parser = archive_transaction, conflicts_with = "json")]
    pub close: Option<String>,
    #[arg(long)]
    pub json: bool,
}
#[derive(Debug, Subcommand)]
pub enum QuarantineCommand {
    /// List entries and their origin, age and size.
    Ls,
    /// Plan or apply removal of ready quarantine entries.
    Purge {
        #[arg(value_parser = archive_transaction)]
        ids: Vec<String>,
        #[arg(long)]
        apply: bool,
    },
}

fn archive_transaction(value: &str) -> Result<String, String> {
    crate::storage::job::JobId::parse(value)
        .map(|_| value.to_owned())
        .map_err(|_| "invalid archive transaction id".to_owned())
}

fn duration(value: &str) -> Result<String, String> {
    crate::config::parse_deadline(value)
        .map(|_| value.to_owned())
        .map_err(str::to_owned)
}
fn nonempty_term(value: &str) -> Result<String, String> {
    if value.is_empty() || value.len() > 256 || value.contains('\0') {
        Err("search terms must be non-empty text of at most 256 bytes".into())
    } else {
        Ok(value.to_owned())
    }
}
pub(crate) fn tag_name(value: &str) -> Result<String, String> {
    if (1..=32).contains(&value.len())
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        Ok(value.to_owned())
    } else {
        Err(
            "expected a tag of 1–32 ASCII letters, digits, - or _, starting with a letter or digit"
                .into(),
        )
    }
}
pub(crate) fn status_name(value: &str) -> Result<String, String> {
    if (1..=32).contains(&value.len())
        && value.as_bytes()[0].is_ascii_lowercase()
        && !value.ends_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        Ok(value.to_owned())
    } else {
        Err("expected a status of 1–32 lowercase ASCII letters, digits or -, starting with a letter and not ending in -".into())
    }
}
/// `local` or the general site grammar (storage §2.1).
fn site_name(value: &str) -> Result<String, String> {
    // `local` satisfies the general grammar; one definition lives in `names`.
    crate::names::Site::new(value)
        .map(|_| value.to_owned())
        .map_err(|_| "expected local or a site of 1–32 lowercase ASCII letters, digits or -, starting with a letter".into())
}
fn identifier(value: &str) -> Result<String, String> {
    crate::names::Identifier::new(value)
        .map(|_| value.to_owned())
        .map_err(|error| error.to_string())
}
fn seed(value: &str) -> Result<u64, String> {
    if value.is_empty()
        || !value.bytes().all(|b| b.is_ascii_digit())
        || value.len() > 1 && value.starts_with('0')
    {
        return Err("expected a decimal u64 without a sign or leading zeroes".into());
    }
    value.parse().map_err(|_| "seed exceeds u64::MAX".into())
}
fn iteration_budget(value: &str) -> Result<u64, String> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err("expected a positive decimal u64".into());
    }
    value
        .parse::<u64>()
        .ok()
        .filter(|n| *n != 0)
        .ok_or_else(|| "iteration budget must be in 1..=u64::MAX".into())
}
fn job_id(value: &str) -> Result<String, String> {
    crate::storage::job::JobId::parse(value)
        .map(|_| value.to_owned())
        .map_err(|e| e.to_string())
}

fn group_name(value: &str) -> Result<String, String> {
    crate::names::Identifier::new(value)
        .map(|_| value.to_owned())
        .map_err(|e| e.to_string())
}

fn failure_id(value: &str) -> Result<String, String> {
    crate::jobs::engine::stress::FailureId::parse(value)
        .map(|_| value.to_owned())
        .map_err(|_| "expected f-<32 lowercase hex epoch>-<job>-<iteration>[-s]".into())
}
/// Classifies a fetch operand for the `--only` / `--all-in-section` usage
/// rules: (contest selection, CSES task URL). URLs are normalized as in sites
/// contract §8.4: `http` or `https`, trailing `/`, query and fragment dropped.
fn fetch_selection(reference: &str) -> (bool, bool) {
    if reference.starts_with("contest:") {
        return (true, false);
    }
    let Some(rest) = reference
        .strip_prefix("https://")
        .or_else(|| reference.strip_prefix("http://"))
    else {
        return (false, false);
    };
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let segments: Vec<_> = rest.split('/').collect();
    let nonempty = |s: &&str| !s.is_empty();
    match segments.as_slice() {
        ["atcoder.jp", "contests", c] | ["atcoder.jp", "contests", c, "tasks"] => {
            (nonempty(c), false)
        }
        ["cses.fi", "problemset", "task" | "view", n] => (false, nonempty(n)),
        _ => (false, false),
    }
}
fn date_range(value: &str) -> Result<String, String> {
    fn day(s: &str) -> bool {
        let b = s.as_bytes();
        if b.len() != 10
            || b[4] != b'-'
            || b[7] != b'-'
            || !b
                .iter()
                .enumerate()
                .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
        {
            return false;
        }
        let y = s[..4].parse::<u32>().unwrap_or(0);
        let m = s[5..7].parse::<u32>().unwrap_or(0);
        let d = s[8..].parse::<u32>().unwrap_or(0);
        let days = match m {
            4 | 6 | 9 | 11 => 30,
            2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
            2 => 28,
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            _ => 0,
        };
        y > 0 && d > 0 && d <= days
    }
    let valid = if let Some((a, b)) = value.split_once("..") {
        (!a.is_empty() || !b.is_empty())
            && (a.is_empty() || day(a))
            && (b.is_empty() || day(b))
            && (a.is_empty() || b.is_empty() || a <= b)
    } else {
        day(value)
    };
    if valid {
        Ok(value.to_owned())
    } else {
        Err("expected a day or inclusive date range (YYYY-MM-DD[..YYYY-MM-DD])".into())
    }
}

impl Cli {
    /// Cross-command combinations involving the global selector are usage
    /// checks, performed before the unavailable-command boundary or any I/O.
    pub(crate) fn validate_surfaces(&self) -> Result<(), clap::Error> {
        let reason = match self.command.as_ref() {
            Some(
                Command::Fetch(_)
                | Command::Tag(_)
                | Command::Untag(_)
                | Command::Mark { .. }
                | Command::Archive(_)
                | Command::Restore { .. }
                | Command::Quarantine { .. },
            ) if self.problem.is_some() => {
                Some("--problem cannot be used with this command; use its target operand")
            }
            Some(Command::Prune | Command::Cache { .. }) if self.problem.is_some() => {
                Some("--problem cannot be used with cache or retention maintenance")
            }
            Some(Command::Notes {
                reference: None, ..
            }) if self
                .problem
                .as_deref()
                .is_some_and(|reference| reference.starts_with("contest:")) =>
            {
                Some("this command requires a problem, not a contest")
            }
            Some(Command::Notes {
                reference: Some(_), ..
            }) if self.problem.is_some() => {
                Some("a notes operand cannot be combined with --problem")
            }
            Some(
                Command::Notes {
                    reference: Some(reference),
                    ..
                }
                | Command::Mark {
                    target: reference, ..
                },
            ) if reference.starts_with("contest:") => {
                Some("this command requires a problem, not a contest")
            }
            Some(Command::Fetch(args)) if !args.only.is_empty() || args.all_in_section => {
                let reference = args.reference.as_deref().unwrap_or("");
                let (contest, cses) = fetch_selection(reference);
                let only_allowed = contest || (cses && args.all_in_section);
                if (args.all_in_section && !cses) || (!args.only.is_empty() && !only_allowed) {
                    Some(
                        "--only requires a contest or section; --all-in-section requires a CSES task URL",
                    )
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(reason) = reason {
            use clap::CommandFactory;
            Err(Self::command().error(clap::error::ErrorKind::ArgumentConflict, reason))
        } else {
            Ok(())
        }
    }
}

fn shrink_attempt_budget(value: &str) -> Result<u32, String> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err("expected a decimal attempt count in 1..=1000".into());
    }
    value
        .parse::<u32>()
        .ok()
        .filter(|n| (1..=1000).contains(n))
        .ok_or_else(|| "expected a decimal attempt count in 1..=1000".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn clap_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    fn stress_args(args: &[&str]) -> Result<StressArgs, clap::Error> {
        let cli = Cli::try_parse_from(args)?;
        let Some(Command::Stress(args)) = cli.command else {
            panic!("expected stress")
        };
        args.validate_playback()?;
        Ok(args)
    }

    #[test]
    fn transcript_modifiers_preserve_ordinary_stress_binary_selector_syntax() {
        let failure = "f-0123456789abcdef0123456789abcdef-0-0";
        let args = stress_args(&["cpf", "stress", "--replay-binaries", failure]).unwrap();
        assert_eq!(args.replay_binaries, Some(Some(failure.into())));
        assert!(args.playback_request().is_none());
        for extra in [
            &[
                "--replay-transcript",
                failure,
                "--replay-binaries",
                "--eager",
            ][..],
            &[
                "--eager",
                "--replay-binaries",
                "--replay-transcript",
                failure,
            ][..],
        ] {
            let mut argv = vec!["cpf", "stress"];
            argv.extend_from_slice(extra);
            let args = stress_args(&argv).unwrap();
            assert_eq!(args.replay_binaries, Some(None));
            assert_eq!(
                args.playback_request(),
                Some(TranscriptPlayback {
                    selector: failure.into(),
                    preserved: true,
                    eager: true,
                })
            );
        }
        assert!(
            stress_args(&[
                "cpf",
                "stress",
                "--replay-transcript",
                failure,
                "--replay-binaries",
                "--deadline",
                "2s"
            ])
            .is_ok()
        );
        for extra in [
            &["--replay-binaries"][..],
            &["--replay-binaries", failure, "--deadline", "2s"][..],
            &["--replay-binaries", failure, "--replay-transcript", failure][..],
            &["--replay-transcript", failure, "--replay-binaries", failure][..],
            &[
                "--replay-transcript",
                failure,
                "--replay-binaries",
                "--profile",
                "fast",
            ][..],
            &["--eager"][..],
        ] {
            let mut argv = vec!["cpf", "stress"];
            argv.extend_from_slice(extra);
            assert!(stress_args(&argv).is_err(), "{argv:?}");
        }
    }

    #[test]
    fn transcript_playback_conflicts_with_search_rerun_cases_and_multiple_selectors() {
        let failure = "f-0123456789abcdef0123456789abcdef-0-0";
        for extra in [
            &["--seed", "0"][..],
            &["--iterations", "1"][..],
            &["--time", "1s"][..],
            &["--keep-going"][..],
            &["--shrink"][..],
            &["--shrink-attempts", "1"][..],
            &["--shrink-time", "1s"][..],
            &["--replay", failure][..],
            &["--replay-transcript", failure][..],
            &["ls"][..],
        ] {
            let mut argv = vec!["cpf", "stress", "--replay-transcript", failure];
            argv.extend_from_slice(extra);
            assert!(stress_args(&argv).is_err(), "{argv:?}");
        }
        let job = "00000000000000000-0000000000000000";
        let selector = format!("{job}/a");
        for extra in [
            &["--rerun", job][..],
            &["--case", "a"][..],
            &["--replay-transcript", selector.as_str()][..],
            &["--replay-binaries", "--profile", "fast"][..],
        ] {
            let mut argv = vec!["cpf", "test", "--replay-transcript", &selector];
            argv.extend_from_slice(extra);
            assert!(Cli::try_parse_from(&argv).is_err(), "{argv:?}");
        }
        for command in ["test", "stress"] {
            assert!(Cli::try_parse_from(["cpf", command, "--eager"]).is_err());
        }
        assert!(Cli::try_parse_from(["cpf", "test", "--replay-binaries"]).is_err());
        for suffix in ["a", "r00001"] {
            let selector = format!("{job}/{suffix}");
            let cli = Cli::try_parse_from([
                "cpf",
                "test",
                "--replay-transcript",
                &selector,
                "--replay-binaries",
                "--eager",
                "--deadline",
                "2s",
            ])
            .unwrap();
            let Some(Command::Test { playback, .. }) = cli.command else {
                panic!("expected test")
            };
            assert_eq!(
                playback.request(),
                Some(TranscriptPlayback {
                    selector,
                    preserved: true,
                    eager: true,
                })
            );
        }
    }

    #[test]
    fn strict_seed_failure_ids_and_date_ranges() {
        for value in ["", "+1", "01", "-1", "18446744073709551616"] {
            assert!(seed(value).is_err(), "{value}");
        }
        assert_eq!(seed("0"), Ok(0));
        assert_eq!(seed("18446744073709551615"), Ok(u64::MAX));
        for suffix in ["", "-s"] {
            let id = format!(
                "f-0123456789abcdef0123456789abcdef-18446744073709551615-18446744073709551615{suffix}"
            );
            assert!(failure_id(&id).is_ok());
        }
        assert!(failure_id("f-0123456789abcdef0123456789abcdef-0-0-s-s").is_err());
        for value in ["f-0123456789abcdef0123456789abcdef-01-0", "f-ABC-0-0"] {
            assert!(failure_id(value).is_err());
        }
        for (value, expected) in [
            ("https://atcoder.jp/contests/abc300", (true, false)),
            (
                "http://atcoder.jp/contests/abc300/tasks/?lang=en",
                (true, false),
            ),
            (
                "https://atcoder.jp/contests/abc300/tasks/abc300_a",
                (false, false),
            ),
            ("https://cses.fi/problemset/task/1068#x", (false, true)),
            ("https://cses.fi/problemset/view/1068/", (false, true)),
            ("https://cses.fi/problemset/list", (false, false)),
            ("contest:abc300", (true, false)),
            ("abc300", (false, false)),
        ] {
            assert_eq!(fetch_selection(value), expected, "{value}");
        }
        for value in ["local", "atcoder", "cses", "a-1"] {
            assert!(site_name(value).is_ok(), "{value}");
        }
        for value in ["", "AtCoder", "1a", "a_b"] {
            assert!(site_name(value).is_err(), "{value}");
        }
        assert!(identifier("abc300").is_ok());
        assert!(identifier("a..b").is_err());
        assert!(date_range("2024-02-29").is_ok());
        for value in ["..", "2026-02-29", "2026-12-01..2026-11-01"] {
            assert!(date_range(value).is_err());
        }
    }
}
