//! Command-line argument definitions.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

// Flatten into each job command as it is implemented. Existing catalog and
// metadata commands have no schema-1 machine document.
pub use crate::transport::MachineArgs;

/// Construct a usage error without changing its message for machine consumers.
/// The stderr renderer attaches the invocation's subcommand usage and help hint.
pub(crate) fn usage_error(kind: clap::error::ErrorKind, message: impl Into<String>) -> clap::Error {
    let message: String = message.into();
    clap::Error::raw(kind, message)
}

/// Command-line arguments for `cpf`.
#[derive(Debug, Parser)]
#[command(name = "cpf", version, about)]
pub struct Cli {
    /// Control colored output.
    #[arg(long, global = true, value_enum, default_value_t = Color::Auto)]
    pub color: Color,

    /// Select a problem by name, identity or <contest>/<label>
    #[arg(long, global = true, value_name = "REF")]
    pub problem: Option<String>,

    /// Use this user configuration file and disable hooks
    #[arg(long, global = true, value_name = "FILE")]
    pub config: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

impl Cli {
    /// Normalize the shorthand before dispatch, including watch and inspection.
    pub fn resolve_debug(&mut self) {
        let pair = match self.command.as_mut() {
            Some(
                Command::Build { profile, debug, .. }
                | Command::Run { profile, debug, .. }
                | Command::Test { profile, debug, .. }
                | Command::Cmd { profile, debug, .. }
                | Command::InteractorTest { profile, debug, .. },
            ) => Some((profile, debug)),
            Some(Command::Stress(args)) => Some((&mut args.profile, &mut args.debug)),
            Some(Command::SubmitPrep(args)) => Some((&mut args.profile, &mut args.debug)),
            Some(Command::Config {
                command: ConfigCommand::Show { profile, debug, .. },
            }) => Some((profile, debug)),
            _ => None,
        };
        if let Some((profile, true)) = pair {
            *profile = Some("debug".into());
        }
    }
}

/// Workspace commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Open the full-screen terminal interface
    #[cfg(feature = "ui")]
    Ui {
        #[command(flatten)]
        judge: crate::config::judge_limits::Overrides,
        /// Open this problem's work tab
        #[arg(value_name = "REF")]
        reference: Option<String>,
        /// Use plain ASCII terminal symbols
        #[arg(long)]
        ascii: bool,
    },
    /// Fetch problems, contests or problemset sections from supported judges (see docs/commands.md for the sites), or inspect fetch history
    Fetch(FetchArgs),
    /// Receive problems from the Competitive Companion browser extension
    Listen(ListenArgs),
    /// List contests from a judge and the local user index.
    Contests(ContestArgs),
    /// Manage up to nine workspace work tabs.
    Tabs(TabsArgs),
    /// Add tags to a problem or contest.
    Tag(TagArgs),
    /// Remove tags from a problem or contest.
    Untag(TagArgs),
    /// Set a problem's workflow status.
    Mark {
        /// Problem reference, or . for the selected problem
        target: String,
        /// Workflow status to set
        #[arg(value_parser = status_name)]
        status: String,
    },
    /// Locate or create a problem's notes.
    Notes {
        /// Problem reference (defaults to the selected problem)
        #[arg(value_name = "REF")]
        reference: Option<String>,
        /// Print the notes path without creating a file
        #[arg(long)]
        path: bool,
        /// Write the notes document to stdout
        #[arg(long)]
        json: bool,
    },
    /// List active or archived problems and contests.
    Ls(ListArgs),
    /// Search problem metadata and notes.
    Search(SearchArgs),
    /// Search for failing inputs or replay a saved failure.
    Stress(StressArgs),
    /// Check an interactor against declared solutions or a recorded transcript.
    #[command(mut_arg("json", |arg| arg.requires("replay_transcript")), mut_arg("events", |arg| arg.requires("replay_transcript")))]
    InteractorTest {
        #[command(flatten)]
        judge_policy: crate::config::judge_limits::Overrides,
        #[command(flatten)]
        cache: CacheArgs,
        /// Run these registered test ids, including disabled tests
        #[arg(long = "case", value_name = "ID")]
        cases: Vec<String>,
        /// Select a language profile
        #[arg(long, value_name = "NAME")]
        profile: Option<String>,
        /// Use the debug solution profile.
        #[arg(long, conflicts_with = "profile")]
        debug: bool,
        /// Replay a recorded failed session against the current interactor
        #[arg(long, value_parser = interactor_transcript_selector, conflicts_with = "cases", value_name = "SOURCE")]
        replay_transcript: Option<String>,
        /// Feed recorded input without output-byte gates
        #[arg(long, requires = "replay_transcript")]
        eager: bool,
        #[command(flatten)]
        machine: MachineArgs,
        // Validated as for `cpf test`.
        /// Override the solution run deadline (e.g. 500ms, 2s, 1m)
        #[arg(long, allow_hyphen_values = true, value_name = "DURATION")]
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
        /// Snapshot id or path to a snapshot directory
        snapshot: String,
        /// Restore a problem copy with this local directory name
        #[arg(long, visible_alias = "as", value_name = "DIR")]
        into: Option<String>,
        /// Allow incomplete contests or problems with contest membership
        #[arg(long)]
        partial: bool,
        /// Search only these archive roots for a snapshot id
        #[arg(long, value_name = "DIR")]
        root: Vec<PathBuf>,
        /// Write the restore document to stdout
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
    /// Print a dynamic shell completion registration script.
    Completions {
        /// Shell to register (bash, zsh or fish)
        #[arg(value_parser = crate::completions::ShellParser)]
        shell: crate::completions::Shell,
    },
    /// Inspect configuration, toolchains and machine capabilities.
    Doctor,

    /// Run a configured command in a managed job.
    Cmd {
        #[command(flatten)]
        cache: CacheArgs,
        /// Configured command to run
        name: String,
        /// Select a language profile
        #[arg(long, value_name = "NAME")]
        profile: Option<String>,
        /// Use the debug solution profile.
        #[arg(long, conflicts_with = "profile")]
        debug: bool,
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
        #[arg(long, value_name = "NAME")]
        profile: Option<String>,
        /// Use the debug solution profile.
        #[arg(long, conflicts_with = "profile")]
        debug: bool,
        #[command(flatten)]
        machine: MachineArgs,
    },
    /// Step through the selected solution in a foreground debugger.
    Debug(DebugArgs),
    /// Build and run the selected problem once with console I/O.
    Run {
        #[command(flatten)]
        judge_policy: crate::config::judge_limits::Overrides,
        #[command(flatten)]
        cache: CacheArgs,
        /// Select a language profile.
        #[arg(long, value_name = "NAME")]
        profile: Option<String>,
        /// Use the debug solution profile.
        #[arg(long, conflicts_with = "profile")]
        debug: bool,
        /// Override only the run deadline (e.g. 500ms, 2s, 1m).
        #[arg(long, allow_hyphen_values = true, value_name = "DURATION")]
        deadline: Option<String>,
    },
    /// Run selected tests, or manage the problem's test catalog.
    Test {
        #[command(flatten)]
        judge_policy: crate::config::judge_limits::Overrides,
        /// Run up to N tests at a time (default 1; wall times may be inflated).
        #[arg(long, value_parser = test_jobs, value_name = "N")]
        jobs: Option<u8>,
        #[command(flatten)]
        cache: CacheArgs,
        #[command(flatten)]
        playback: TestPlaybackArgs,
        /// Rerun tests after input changes until interrupted (human output only).
        #[arg(long, conflicts_with_all = ["json", "events", "rerun", "replay_transcript"])]
        watch: bool,
        /// Rerun eligible failed sessions with their recorded seeds.
        #[arg(long, value_parser = job_id, value_name = "JOB")]
        rerun: Option<String>,
        /// Run exactly these registered ids, including disabled tests, in order.
        #[arg(long = "case", action = clap::ArgAction::Append, value_name = "ID")]
        cases: Vec<String>,
        /// Select a language profile.
        #[arg(long, value_name = "NAME")]
        profile: Option<String>,
        /// Use the debug solution profile.
        #[arg(long, conflicts_with = "profile")]
        debug: bool,
        /// Override only the run deadline (e.g. 500ms, 2s, 1m).
        #[arg(long, allow_hyphen_values = true, value_name = "DURATION")]
        deadline: Option<String>,
        #[command(flatten)]
        machine: MachineArgs,
        #[command(subcommand)]
        command: Option<TestCommand>,
    },
    /// Compare current files with the last completed run (read-only).
    Status {
        /// Problem or contest (default: the selected problem; with filters, all problems)
        #[arg(conflicts_with = "all", value_name = "REF")]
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
    Adopt {
        /// Existing file path relative to the selected problem directory
        path: PathBuf,
    },
    /// Validate and print a workspace ignore setting
    Ignore {
        /// Problem-relative ignore pattern to validate and print
        pattern: String,
    },
    /// Inspect workspace records and optionally repair inconsistencies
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
        /// Existing name, identity, key, URL, short name, . or <contest>/<label>; omit for a picker.
        reference: Option<String>,
    },
    /// Open the selected problem's solution files in your editor.
    Edit {
        /// Problem reference (defaults to the selected problem)
        #[arg(value_name = "PROBLEM")]
        reference: Option<String>,
        /// Print absolute solution paths without starting an editor
        #[arg(long)]
        path: bool,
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
        /// Human title recorded for a newly created problem.
        #[arg(long)]
        title: Option<String>,
        /// Override the configured template file for a newly created problem.
        #[arg(long, conflicts_with = "no_template")]
        template: Option<PathBuf>,
        /// Create without copying a template.
        #[arg(long)]
        no_template: bool,
        /// Language recorded for the new problem and used for its template.
        #[arg(long)]
        language: Option<String>,
    },
    /// Inspect or migrate the workspace directory layout.
    Layout {
        /// Destination layout (omit to print the current layout)
        #[arg(value_parser = ["flat", "site"])]
        layout: Option<String>,
        /// Apply the planned moves under the workspace lock
        #[arg(long, requires = "layout")]
        apply: bool,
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
    /// Clear build-cache entries, skipping busy keys and newer entries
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
            required_unless_present_any = ["from_stress", "input_text"],
            conflicts_with_all = ["from_stress", "input_text"]
        )]
        input: Option<PathBuf>,
        /// Literal input text; preserves whitespace and trailing newlines.
        #[arg(long, allow_hyphen_values = true, conflicts_with = "from_stress")]
        input_text: Option<String>,
        /// Literal reference answer text, including an empty answer.
        #[arg(long, allow_hyphen_values = true, conflicts_with_all = ["answer", "from_stress"])]
        answer_text: Option<String>,
        /// Stable test id (otherwise allocate the next free custom id).
        #[arg(long, value_parser = identifier, conflicts_with = "from_stress")]
        id: Option<String>,
        /// Replace this id's catalog entry, retaining its previous data files.
        #[arg(long, requires = "id", conflicts_with = "from_stress")]
        replace: bool,
        /// Create the test disabled.
        #[arg(long, conflicts_with = "from_stress")]
        disabled: bool,
        /// Register the input and validated answer of a saved stress failure.
        #[arg(long, value_parser = failure_id, conflicts_with = "answer", value_name = "ID")]
        from_stress: Option<String>,
        /// Assign this test to a declared scoring group.
        #[arg(long, value_parser = group_name)]
        group: Option<String>,
        /// Answer path, or - for stdin; omit for no reference answer.
        #[arg(long)]
        answer: Option<PathBuf>,
    },
    /// List registered tests, candidates and strays
    Ls,
    /// Register existing files; paths are relative to the current directory.
    Register {
        /// Existing input file path relative to the current directory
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
    Enable {
        /// Registered test id to enable
        id: String,
    },
    /// Disable a registered test.
    Disable {
        /// Registered test id to disable
        id: String,
    },
}

// Invocation-only cache policy, applied to every managed build.
#[derive(Clone, Copy, Debug, Default, Args)]
pub struct CacheArgs {
    #[arg(skip)]
    pub judge: crate::config::judge_limits::Overrides,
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

/// Requested stderr color policy.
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
        /// Inspect UI bindings or theme styles, including defaults and origins
        #[arg(value_name = "KEY")]
        key: Option<String>,
        /// Include the configuration layer that supplied each value
        #[arg(long)]
        origin: bool,
        /// Write the effective configuration document to stdout
        #[arg(long)]
        json: bool,
        /// Select a target profile
        #[arg(long, value_name = "NAME")]
        profile: Option<String>,
        /// Use the debug solution profile.
        #[arg(long, conflicts_with = "profile")]
        debug: bool,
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
    /// Problem, contest or section URL of a supported judge, or an existing problem / contest reference.
    /// Supported sites: atcoder, cses, codeforces, kattis, yukicoder, dmoj, timus, poj, hackerrank (practice), hackerearth (practice), algotester, ecnu, infoarena, dotcpp, koistudy, aceptaelreto, jutge,
    /// laptrinhonline, mcpt, husc, librarychecker, projecteuler, qoj, ucup, uoj, usaco, aoj, loj, luogu, quera,
    /// szkopul, boj, spoj, eolymp, ojuz, tioj, ntucpc, nthu, nzoi, toph, matcom, codechef, zerojudge, informatics.
    /// Recognised without a parser: HackerRank contests, csacademy,
    /// hackercup, codejam, kickstart, hdu, vnoj, acmp,
    /// lightoj, uva, livearchive, HackerEarth challenges, and Codeforces EDU.
    #[arg(required_unless_present = "history")]
    pub reference: Option<String>,
    #[arg(hide = true, value_name = "EXTRA-TARGET")]
    pub extra_references: Vec<String>,
    /// Show fetch history without locking or networking
    #[arg(long, conflicts_with_all = ["only", "all_in_section", "disable_removed", "offline", "json", "create_on_failure", "from_html", "switch", "no_switch"])]
    pub history: bool,
    /// Select a contest label or CSES task number (repeatable)
    #[arg(long, value_name = "LABEL-OR-NUMBER")]
    pub only: Vec<String>,
    /// Fetch the section containing the supplied CSES problemset task URL.
    #[arg(long)]
    pub all_in_section: bool,
    /// Disable registered samples that disappeared upstream.
    #[arg(long)]
    pub disable_removed: bool,
    /// Read cached pages only; send no requests.
    #[arg(long)]
    pub offline: bool,
    /// Create a problem without samples when its fetch fails
    #[arg(long)]
    pub create_on_failure: bool,
    /// Parse a page saved in your browser with Save as → Web page, HTML only; use - for stdin.
    #[arg(long, value_name = "PATH", conflicts_with_all = ["history", "only", "all_in_section", "create_on_failure"])]
    pub from_html: Option<PathBuf>,
    /// Select the fetched problem (requires exactly one selected member).
    #[arg(long, conflicts_with = "no_switch")]
    pub switch: bool,
    /// Override fetch.switch for this invocation.
    #[arg(long)]
    pub no_switch: bool,
    /// Write the fetch document to stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct TagArgs {
    /// Problem reference, . for the selected problem, or contest:<name>
    pub target: String,
    /// Tags to add or remove
    #[arg(required = true, num_args = 1.., value_parser = tag_name, value_name = "TAG")]
    pub tags: Vec<String>,
}

// Shared problem filters. Empty filters preserve the existing status path.
#[derive(Clone, Debug, Default, Args)]
pub struct Filters {
    /// Filter with words, fields, negation, parentheses and OR
    #[arg(short = 'q', long, value_name = "QUERY", allow_hyphen_values = true)]
    pub query: Option<String>,
    #[arg(skip)]
    pub(crate) parsed_query: Option<crate::query::Query>,
    #[arg(skip)]
    pub(crate) query_archived: bool,
    /// Keep any of these workflow statuses (repeatable)
    #[arg(long, value_parser = status_name)]
    pub status: Vec<String>,
    /// Require every specified tag (repeatable)
    #[arg(long, value_parser = tag_name)]
    pub tag: Vec<String>,
    /// Keep any of these sites, including local (repeatable)
    #[arg(long, value_parser = site_name)]
    pub site: Vec<String>,
    /// Keep members of any of these contests (repeatable)
    #[arg(long, value_parser = identifier)]
    pub contest: Vec<String>,
    /// Keep creation dates within this day or inclusive date range
    #[arg(long, value_parser = date_range, value_name = "RANGE")]
    pub created: Option<String>,
    /// Keep update dates within this day or inclusive date range
    #[arg(long, value_parser = date_range, value_name = "RANGE")]
    pub updated: Option<String>,
    /// Keep first-solved dates within this day or inclusive date range
    #[arg(long, value_parser = date_range, value_name = "RANGE")]
    pub solved: Option<String>,
    /// Keep archive dates within this day or inclusive date range
    #[arg(long, value_parser = date_range, value_name = "RANGE")]
    pub archived_in: Option<String>,
}
impl Filters {
    pub(crate) fn prepare(&mut self) -> Result<(), crate::error::Error> {
        self.parsed_query = self
            .query
            .as_deref()
            .map(crate::query::Query::problems)
            .transpose()?;
        Ok(())
    }
    pub(crate) fn ranked(&self) -> bool {
        self.parsed_query
            .as_ref()
            .is_some_and(|query| query.has_words)
    }

    pub fn has_dates(&self) -> bool {
        self.parsed_query
            .as_ref()
            .is_some_and(|query| query.has_dates)
            || self.created.is_some()
            || self.updated.is_some()
            || self.solved.is_some()
            || self.archived_in.is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.query.is_none()
            && self.status.is_empty()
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
    /// List contests instead of problems
    #[arg(long, conflicts_with_all = ["status", "contest", "created", "updated", "solved", "archived_in"])]
    pub contests: bool,
    /// List archive snapshots instead of active workspace entries
    #[arg(long)]
    pub archived: bool,
    /// Append an archive root to list (requires --archived)
    #[arg(long, requires = "archived", value_name = "DIR")]
    pub root: Vec<PathBuf>,
    /// Write the listing document to stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct SearchArgs {
    /// Terms that must all match metadata or notes (1 to 16; optional with --query)
    #[arg(required_unless_present = "query", num_args = 1..=16, value_parser = nonempty_term, value_name = "TERM")]
    pub terms: Vec<String>,
    #[command(flatten)]
    pub filters: Filters,
    /// Skip notes when searching
    #[arg(long)]
    pub no_notes: bool,
    /// Search only the active workspace
    #[arg(long)]
    pub no_archives: bool,
    /// Append an archive root to search
    #[arg(long, value_name = "DIR")]
    pub root: Vec<PathBuf>,
    /// Write the search document to stdout
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct StressArgs {
    #[command(flatten)]
    pub judge_policy: crate::config::judge_limits::Overrides,
    #[command(flatten)]
    pub cache: CacheArgs,
    /// Select a language profile
    #[arg(long, conflicts_with = "replay_binaries", value_name = "NAME")]
    pub profile: Option<String>,
    /// Use the debug solution profile.
    #[arg(long, conflicts_with_all = ["profile", "replay_binaries"])]
    pub debug: bool,
    // Validated as for `cpf test` (a configuration error, not a usage error).
    /// Override the solution run deadline (e.g. 500ms, 2s, 1m)
    #[arg(long, allow_hyphen_values = true, value_name = "DURATION")]
    pub deadline: Option<String>,
    /// Replay a saved failure using current sources
    #[arg(long, value_parser = failure_id, conflicts_with = "replay_binaries", value_name = "ID")]
    pub replay: Option<String>,
    /// Use saved programs for a failure id or transcript playback
    #[arg(long, value_parser = failure_id, num_args = 0..=1, value_name = "ID")]
    pub replay_binaries: Option<Option<String>>,
    /// Play a saved candidate transcript against a diagnostic solution run
    #[arg(long, value_parser = failure_id, conflicts_with_all = ["replay", "seed", "iterations", "time", "keep_going", "shrink", "shrink_attempts", "shrink_time"], value_name = "ID")]
    pub replay_transcript: Option<String>,
    /// Feed recorded successful input prefixes without output-byte gates.
    #[arg(long, requires = "replay_transcript")]
    pub eager: bool,
    /// Starting generator seed (defaults to a random seed)
    #[arg(long, value_parser = seed, conflicts_with_all = ["replay", "replay_binaries"])]
    pub seed: Option<u64>,
    /// Maximum number of search iterations
    #[arg(long, value_parser = iteration_budget, conflicts_with_all = ["replay", "replay_binaries"], value_name = "COUNT")]
    pub iterations: Option<u64>,
    /// Time budget for starting new search iterations
    #[arg(long, value_parser = duration, conflicts_with_all = ["replay", "replay_binaries"], value_name = "DURATION")]
    pub time: Option<String>,
    /// Continue searching after a failing iteration
    #[arg(long, conflicts_with_all = ["replay", "replay_binaries"])]
    pub keep_going: bool,
    /// Suppress human iteration progress notices
    #[arg(long)]
    pub no_iteration_progress: bool,
    /// Try smaller declared input sizes after a candidate failure
    #[arg(long, conflicts_with_all = ["replay", "replay_binaries", "keep_going"])]
    pub shrink: bool,
    /// Enable shrinking with this maximum attempt count
    #[arg(long, value_parser = shrink_attempt_budget, conflicts_with_all = ["replay", "replay_binaries", "keep_going"], value_name = "COUNT")]
    pub shrink_attempts: Option<u32>,
    /// Enable shrinking with this time budget
    #[arg(long, value_parser = duration, conflicts_with_all = ["replay", "replay_binaries", "keep_going"], value_name = "DURATION")]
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
    /// Play a retained failed session selected by job/test or job/run
    #[arg(long, value_parser = transcript_selector, conflicts_with_all = ["rerun", "cases"], value_name = "JOB/TEST-OR-RUN")]
    pub replay_transcript: Option<String>,
    /// Use the retained solution program with current run stages and limits.
    #[arg(long, requires = "replay_transcript", conflicts_with_all = ["profile", "debug"])]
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
            return Err(crate::cli::usage_error(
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

fn test_jobs(value: &str) -> Result<u8, String> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err("--jobs requires a decimal integer in 1..=4".into());
    }
    value
        .parse::<u8>()
        .ok()
        .filter(|n| (1..=4).contains(n))
        .ok_or_else(|| "--jobs requires a decimal integer in 1..=4".into())
}

fn interactor_transcript_selector(value: &str) -> Result<String, String> {
    if value.contains('/') {
        transcript_selector(value)
    } else {
        failure_id(value)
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
        /// Write the saved stress failures document to stdout
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
pub struct SubmitArgs {
    #[command(flatten)]
    pub judge_policy: crate::config::judge_limits::Overrides,
    /// Print the current submission path without preparing a new version
    #[arg(long, conflicts_with_all = ["source_copy", "no_test", "test", "profile", "debug", "judge", "copy", "no_copy", "json", "events", "no_cache", "cache", "judge_limits", "judge_time", "judge_memory"])]
    pub path: bool,
    #[command(flatten)]
    pub cache: CacheArgs,
    /// Copy solution sources instead of running a submission stage
    #[arg(long, conflicts_with_all = ["profile", "debug", "judge", "events"])]
    pub source_copy: bool,
    /// Test the prepared artifact even when submit.test is disabled in config.
    #[arg(long, conflicts_with_all = ["no_test", "source_copy"])]
    pub test: bool,
    /// Skip artifact tests in stage mode
    #[arg(long)]
    pub no_test: bool,
    /// Select a language profile for stage mode
    #[arg(long, value_name = "NAME")]
    pub profile: Option<String>,
    /// Use the debug solution profile.
    #[arg(long, conflicts_with = "profile")]
    pub debug: bool,
    /// Override the submit stage's judge value
    #[arg(long, value_name = "NAME")]
    pub judge: Option<String>,
    /// Copy the prepared submission to the clipboard
    #[arg(long, conflicts_with = "no_copy")]
    pub copy: bool,
    /// Disable copying the prepared submission to the clipboard
    #[arg(long)]
    pub no_copy: bool,
    /// Write the submission document to stdout
    #[arg(long, conflicts_with = "events")]
    pub json: bool,
    /// Stream job events in stage mode
    #[arg(long)]
    pub events: bool,
}

#[derive(Clone, Debug, Args)]
pub struct ArchiveArgs {
    /// Problem reference, . for the selected problem, or contest:<name>
    #[arg(required_unless_present_any = ["resume", "close"], conflicts_with_all = ["resume", "close"])]
    pub target: Option<String>,
    /// Override the destination archive root
    #[arg(long, conflicts_with_all = ["resume", "close"], value_name = "DIR")]
    pub to: Option<PathBuf>,
    /// Select a configured keep profile
    #[arg(long, conflicts_with_all = ["resume", "close"], value_name = "NAME")]
    pub keep_profile: Option<String>,
    /// Select how to handle workspace files after archiving
    #[arg(long, value_parser = ["trash", "quarantine", "delete", "keep"], conflicts_with_all = ["resume", "close"], value_name = "MODE")]
    pub cleanup: Option<String>,
    /// Select how to handle an existing snapshot
    #[arg(long, value_parser = ["error", "reuse-identical", "new"], conflicts_with_all = ["resume", "close"], value_name = "MODE")]
    pub on_existing: Option<String>,
    /// Apply the archive, resume or close plan
    #[arg(long)]
    pub apply: bool,
    /// Require this plan hash before applying (requires --apply)
    #[arg(long, requires = "apply", conflicts_with_all = ["resume", "close"], value_name = "HASH")]
    pub plan: Option<String>,
    /// Inspect interrupted transactions, or continue with --apply
    #[arg(long, num_args = 0..=1, value_parser = archive_transaction, conflicts_with = "close", value_name = "TXN")]
    pub resume: Option<Option<String>>,
    /// Plan preservation of remaining files, or close with --apply
    #[arg(long, value_parser = archive_transaction, conflicts_with = "json", value_name = "TXN")]
    pub close: Option<String>,
    /// Write the archive plan or result document to stdout
    #[arg(long)]
    pub json: bool,
}
#[derive(Debug, Subcommand)]
pub enum QuarantineCommand {
    /// List entries and their origin, age and size.
    Ls,
    /// Plan or apply removal of ready quarantine entries.
    Purge {
        /// Quarantine ids to purge (defaults to ready entries old enough)
        #[arg(value_parser = archive_transaction, value_name = "ID")]
        ids: Vec<String>,
        /// Remove the selected quarantine entries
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
/// rules: (contest selection, CSES problemset task URL). URLs are normalized as in sites
/// contract §8: HTTP becomes HTTPS except POJ; query-based identities retain their queries.
fn fetch_selection(reference: &str) -> (bool, bool) {
    if reference.starts_with("contest:") {
        return (true, false);
    }
    match crate::sites::resolve(reference) {
        Ok(crate::sites::Resolved::Contest(_)) => (true, false),
        Ok(crate::sites::Resolved::Problem(p)) => (
            false,
            p.identity.site().as_str() == "cses" && p.contest.is_none(),
        ),
        _ => (false, false),
    }
}
pub(crate) fn date_range(value: &str) -> Result<String, String> {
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

/// Public contest listing; independent of workspace selection.
#[derive(Clone, Debug, Args)]
pub struct ContestArgs {
    /// Judge: codeforces or atcoder
    pub site: String,
    /// Include upcoming contests
    #[arg(long)]
    pub upcoming: bool,
    /// Include running contests
    #[arg(long)]
    pub running: bool,
    /// Include ended contests; also walk AtCoder archive pages
    #[arg(long)]
    pub past: bool,
    /// List public Codeforces Gym contests
    #[arg(long)]
    pub gym: bool,
    /// Filter with the contest query language
    #[arg(short = 'q', long, allow_hyphen_values = true)]
    pub query: Option<String>,
    /// Refresh the current list regardless of its age
    #[arg(long)]
    pub refresh: bool,
    /// Use only the local contest index
    #[arg(long)]
    pub offline: bool,
    /// Switch to the first fetched task after a successful interactive fetch.
    #[arg(long, conflicts_with = "no_switch")]
    pub switch: bool,
    /// Override fetch.switch for this invocation.
    #[arg(long)]
    pub no_switch: bool,
    /// Write a schema-1 contests document
    #[arg(long)]
    pub json: bool,
}

/// Workspace work tabs; JSON applies to the listing only.
#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct TabsArgs {
    /// Write a schema-1 tabs document
    #[arg(long)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Option<TabsCommand>,
}
#[derive(Debug, Subcommand)]
pub enum TabsCommand {
    /// Add problems or workspace contests (defaults to the current problem)
    Add {
        /// Problem or contest references, resolved like cpf switch
        #[arg(value_name = "REF")]
        references: Vec<String>,
        /// Treat the references as workspace contests
        #[arg(long)]
        contest: bool,
    },
    /// Remove tabs by number or problem/contest reference
    Rm {
        /// Tab numbers or problem/contest references
        #[arg(required = true, num_args = 1.., value_name = "N|REF")]
        targets: Vec<String>,
    },
    /// Move tab n to position m
    Move {
        /// Tab number to move
        n: usize,
        /// New position (1-9)
        m: usize,
    },
    /// Select a tab without changing the workspace selection; show contest members
    Go {
        /// Tab number (1-9)
        n: usize,
    },
    /// Replace the record with an empty tab list
    Clear,
}

impl Cli {
    /// Cross-command combinations involving the global selector are usage
    /// checks, performed before the unavailable-command boundary or any I/O.
    pub(crate) fn validate_surfaces(&self) -> Result<(), clap::Error> {
        let reason = match self.command.as_ref() {
            Some(
                Command::Fetch(_)
                | Command::Listen(_)
                | Command::Contests(_)
                | Command::Tabs(_)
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
            Some(Command::Edit {
                reference: Some(_), ..
            }) if self.problem.is_some() => {
                Some("an edit operand cannot be combined with --problem")
            }
            #[cfg(feature = "ui")]
            Some(Command::Ui {
                reference: Some(_), ..
            }) if self.problem.is_some() => Some("a ui operand cannot be combined with --problem"),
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
            Err(usage_error(
                clap::error::ErrorKind::ArgumentConflict,
                reason,
            ))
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

/// Competitive Companion receiver options.
#[derive(Debug, Args)]
pub struct ListenArgs {
    /// Loopback TCP port (Competitive Companion also tries 10043)
    #[arg(long, default_value_t = 27121, value_parser = clap::value_parser!(u16).range(1..))]
    pub port: u16,
    /// Exit after the first complete batch
    #[arg(long)]
    pub once: bool,
    /// Switch to each stored problem using normal switch hooks
    #[arg(long)]
    pub switch: bool,
    /// Write the final listen report as JSON
    #[arg(long, conflicts_with = "events")]
    pub json: bool,
    /// Stream one event per received problem and a final report
    #[arg(long, conflicts_with = "json")]
    pub events: bool,
}

/// Foreground debugger options; deliberately no judge or resource policy.
#[derive(Debug, Args)]
pub struct DebugArgs {
    /// Use this registered test's input
    #[arg(long = "case", value_name = "ID", conflicts_with_all = ["input", "stress_failure"])]
    pub case: Option<String>,
    /// Use a file as the program's input
    #[arg(long, value_name = "FILE", conflicts_with = "stress_failure")]
    pub input: Option<PathBuf>,
    /// Use the latest saved stress counterexample
    #[arg(long)]
    pub stress_failure: bool,
    /// Choose a debugger's default template
    #[arg(long, value_parser = ["lldb", "gdb"], value_name = "NAME")]
    pub debugger: Option<String>,
    /// Debug the current prepared submission file
    #[arg(long)]
    pub submission: bool,
    /// Build afresh (debugger sessions always own a fresh build)
    #[arg(long)]
    pub no_cache: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn clap_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn every_visible_command_and_argument_has_help() {
        fn collect_missing_help(command: &clap::Command, path: &str, missing: &mut Vec<String>) {
            if command.get_about().is_none() {
                missing.push(format!("{path}: missing command about"));
            }
            for argument in command.get_arguments() {
                if !argument.is_hide_set()
                    && !matches!(argument.get_id().as_str(), "help" | "version")
                    && argument.get_help().is_none()
                {
                    missing.push(format!(
                        "{path}: argument {} missing help",
                        argument.get_id()
                    ));
                }
            }
            for subcommand in command.get_subcommands() {
                if !subcommand.is_hide_set() {
                    let subcommand_path = format!("{path} {}", subcommand.get_name());
                    collect_missing_help(subcommand, &subcommand_path, missing);
                }
            }
        }

        let mut command = Cli::command();
        // Build the full tree so inherited globals and clap's help are covered.
        command.build();
        let mut missing = Vec::new();
        collect_missing_help(&command, command.get_name(), &mut missing);
        assert!(missing.is_empty(), "{}", missing.join("\n"));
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
    fn stress_iteration_progress_is_enabled_unless_disabled() {
        assert!(
            !stress_args(&["cpf", "stress"])
                .unwrap()
                .no_iteration_progress
        );
        assert!(
            stress_args(&["cpf", "stress", "--no-iteration-progress"])
                .unwrap()
                .no_iteration_progress
        );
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
            ("http://cses.fi/510/list/?x=y#z", (true, false)),
            ("https://cses.fi/510", (true, false)),
            ("https://cses.fi/510/task/A", (false, false)),
            ("https://open.kattis.com/problems/pebbles", (false, false)),
            ("https://yukicoder.me/problems/no/123", (false, false)),
            ("https://dmoj.ca/problem/sum1", (false, false)),
            ("https://laptrinhonline.club/problem/sum1", (false, false)),
            ("https://mcpt.ca/problem/sum1", (false, false)),
            ("https://coder.husc.edu.vn/problem/sum1", (false, false)),
            ("https://jutge.org/problems/P10047_ca", (false, false)),
            ("jutge:P10047", (false, false)),
            ("https://acm.timus.ru/problem.aspx?num=1000", (false, false)),
            ("http://www.poj.org/problem?id=1000", (false, false)),
            (
                "https://hackerrank.com/challenges/a/problem",
                (false, false),
            ),
            (
                "https://www.hackerearth.com/problem/algorithm/synthetic-sum/",
                (false, false),
            ),
            (
                "https://algotester.com/uk/ArchiveProblem/DisplayWithEditor/40500",
                (false, false),
            ),
            (
                "https://www.koistudy.net/prob_page?ignored=1&NO=1",
                (false, false),
            ),
            (
                "http://dotcpp.com/oj/problem1000.html?ignored=1",
                (false, false),
            ),
            ("http://acm.ecnu.edu.cn/problem/1", (false, false)),
            (
                "http://www.infoarena.ro/problema/suma/?action=attach-list",
                (false, false),
            ),
            ("https://train.nzoi.org.nz/problems/1040", (false, false)),
            (
                "https://informatics.msk.ru/mod/statements/view3.php?id=99&chapterid=1",
                (false, false),
            ),
            ("https://train.nzoi.org.nz/contests/176", (false, false)),
            ("https://judge.yosupo.jp/problem/aplusb", (false, false)),
            ("https://projecteuler.net/problem=1", (false, false)),
            ("https://oj.ntucpc.org/contests/12", (true, false)),
            ("https://oj.ntucpc.org/problems/1001", (false, false)),
            ("https://acm.cs.nthu.edu.tw/problem/1/", (false, false)),
            (
                "https://oj.ntucpc.org/contests/12/problems/1001",
                (false, false),
            ),
            ("https://toph.co/c/synthetic-contest", (true, false)),
            (
                "https://toph.co/problems/contests/synthetic-contest",
                (true, false),
            ),
            ("https://toph.co/p/synthetic-edge.html", (false, false)),
            (
                "https://matcomgrader.com/problem/17/synthetic-edge/",
                (false, false),
            ),
            (
                "https://matcomgrader.com/contest/problems/31",
                (true, false),
            ),
            (
                "https://matcomgrader.com/contest/overview/31",
                (true, false),
            ),
            (
                "https://matcomgrader.com/contest/standing/31",
                (true, false),
            ),
            ("https://contest.ucup.ac/contest/4937", (true, false)),
            (
                "https://contest.ucup.ac/contest/4937/problem/28900",
                (false, false),
            ),
            ("https://qoj.ac/problem/1", (false, false)),
            ("https://uoj.ac/problem/1", (false, false)),
            (
                "https://usaco.org/index.php?page=viewproblem2&cpid=1444",
                (false, false),
            ),
            ("https://loj.ac/p/1", (false, false)),
            ("https://acmicpc.net/problem/1000", (false, false)),
            ("https://www.spoj.com/problems/TEST/", (false, false)),
            ("https://eolymp.com/en/problems/73", (false, false)),
            (
                "https://oj.uz/problem/view/APIO14_palindrome",
                (false, false),
            ),
            ("https://www.luogu.com.cn/problem/CF1A", (false, false)),
            ("http://www.quera.org/problemset/368743/", (false, false)),
            (
                "https://szkopul.edu.pl/problemset/problem/18l/site/?key=statement",
                (false, false),
            ),
            (
                "https://onlinejudge.u-aizu.ac.jp/problems/ITP1_2_A",
                (false, false),
            ),
            ("https://yukicoder.me/contests/456", (true, false)),
            ("https://codeforces.com/contest/1950", (true, false)),
            ("https://codeforces.com/gym/100001", (true, false)),
            (
                "https://codeforces.com/problemset/problem/1950/A",
                (false, false),
            ),
            (
                "https://aceptaelreto.com/problem/statement.php?potw=1&id=100",
                (false, false),
            ),
            ("contest:abc300", (true, false)),
            ("abc300", (false, false)),
        ] {
            assert_eq!(fetch_selection(value), expected, "{value}");
        }
        for value in ["local", "a-1"]
            .into_iter()
            .chain(crate::names::SITES.iter().copied())
        {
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
    #[cfg(feature = "ui")]
    #[test]
    fn ui_accepts_explicit_ascii_and_defaults_to_capability_detection() {
        for (args, expected) in [
            (vec!["cpf", "ui"], false),
            (vec!["cpf", "ui", "--ascii"], true),
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert!(matches!(cli.command, Some(Command::Ui { ascii, .. }) if ascii == expected));
        }
    }
    #[cfg(feature = "ui")]
    #[test]
    fn ui_accepts_a_problem_reference_without_shadowing_global_selection() {
        let cli = Cli::try_parse_from(["cpf", "ui", "local:p", "--ascii"]).unwrap();
        assert!(
            matches!(cli.command, Some(Command::Ui { reference: Some(reference), ascii: true, .. }) if reference == "local:p")
        );
        // The global selector is checked with the other cross-command surfaces.
        let both = Cli::try_parse_from(["cpf", "--problem", "a", "ui", "b"]).unwrap();
        assert!(both.validate_surfaces().is_err());
    }
    #[test]
    fn shared_query_flags_accept_expressions_and_query_only_search() {
        for command in ["ls", "status", "search"] {
            for flag in ["-q", "--query"] {
                let cli =
                    Cli::try_parse_from(["cpf", command, flag, "-tag:dp status:new", "--json"])
                        .unwrap();
                let filters = match cli.command.unwrap() {
                    Command::Ls(args) => args.filters,
                    Command::Status { filters, .. } => filters,
                    Command::Search(args) => {
                        assert!(args.terms.is_empty());
                        args.filters
                    }
                    _ => unreachable!(),
                };
                assert_eq!(filters.query.as_deref(), Some("-tag:dp status:new"));
                assert!(!filters.is_empty());
            }
        }
        assert!(Cli::try_parse_from(["cpf", "search"]).is_err());
    }
}
