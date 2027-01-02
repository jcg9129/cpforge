//! Clap-derived completion, literal argv parsing and explicit confirmation.
use super::actions::{Action, Context, KeyMap};
use super::{
    documents::{self as doc, Result},
    runner::{Captured, Foreground, Request},
    state::{Effect, Screen, State},
    theme::Theme,
};
use clap::{Command as ClapCommand, CommandFactory, Parser};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};
use std::{collections::VecDeque, ffi::OsString};

#[derive(Clone, Debug)]
pub struct Completion {
    pub word: String,
    pub help: String,
    pub label: String,
    pub indices: Vec<usize>,
    pub argument: String,
    pub start: usize,
    pub space: bool,
    pub action: Option<super::menu::Entry>,
}
impl Completion {
    fn new(word: String, help: String, start: usize) -> Self {
        Self {
            label: word.clone(),
            word,
            help,
            start,
            indices: Vec::new(),
            argument: String::new(),
            space: true,
            action: None,
        }
    }
}

/// A cursor at the end of the editor. Offsets refer to the original UTF-8 input,
/// including opening quotes and escaped spaces, rather than decoded words.
#[derive(Debug, PartialEq, Eq)]
struct Cursor {
    words: Vec<String>,
    word: String,
    start: usize,
    quote: Option<char>,
    escape: bool,
}
fn cursor(input: &str) -> Cursor {
    let mut cursor = Cursor {
        words: Vec::new(),
        word: String::new(),
        start: input.len(),
        quote: None,
        escape: false,
    };
    let mut started = false;
    for (offset, c) in input.char_indices() {
        if !started && !c.is_whitespace() {
            cursor.start = offset;
            started = true;
        }
        if cursor.escape {
            if cursor.quote == Some('"') && !matches!(c, '$' | '`' | '"' | '\\' | '\n') {
                cursor.word.push('\\');
            }
            if c != '\n' {
                cursor.word.push(c);
            }
            cursor.escape = false;
        } else if c == '\\' && cursor.quote != Some('\'') {
            cursor.escape = true;
        } else if let Some(q) = cursor.quote {
            if c == q {
                cursor.quote = None;
            } else {
                cursor.word.push(c);
            }
        } else if matches!(c, '\'' | '"') {
            cursor.quote = Some(c);
        } else if c.is_whitespace() {
            if started {
                cursor.words.push(std::mem::take(&mut cursor.word));
                started = false;
            }
            cursor.start = input.len();
        } else {
            cursor.word.push(c);
        }
    }
    cursor
}

/// Quotes and backslashes only. Dollar signs, tilde and shell operators remain
/// literal bytes. Empty quoted arguments are retained.
pub fn split(input: &str) -> Result<Vec<String>> {
    let mut args = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut escape = false;
    let mut started = false;
    for c in input.chars() {
        if escape {
            if quote == Some('"') && !matches!(c, '$' | '`' | '"' | '\\' | '\n') {
                word.push('\\');
            }
            if c != '\n' {
                word.push(c);
            }
            escape = false;
            started = true;
        } else if c == '\\' && quote != Some('\'') {
            escape = true;
            started = true;
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.push(c);
            }
        } else if matches!(c, '\'' | '"') {
            quote = Some(c);
            started = true;
        } else if c.is_whitespace() {
            if started {
                args.push(std::mem::take(&mut word));
                started = false;
            }
        } else {
            word.push(c);
            started = true;
        }
    }
    if escape {
        return Err("Trailing backslash".into());
    }
    if quote.is_some() {
        return Err("Unterminated quote".into());
    }
    if started {
        args.push(word);
    }
    Ok(args)
}

fn tree() -> ClapCommand {
    let mut command = crate::cli::Cli::command();
    command.build();
    command
}
fn option<'a>(command: &'a ClapCommand, token: &str) -> Option<&'a clap::Arg> {
    command.get_arguments().find(|arg| {
        arg.get_long()
            .into_iter()
            .chain(arg.get_all_aliases().unwrap_or_default())
            .any(|long| token == format!("--{long}"))
            || arg
                .get_short()
                .into_iter()
                .chain(arg.get_all_short_aliases().unwrap_or_default())
                .any(|short| token == format!("-{short}"))
    })
}
fn subcommand<'a>(command: &'a ClapCommand, name: &str) -> Option<&'a ClapCommand> {
    command
        .get_subcommands()
        .find(|sub| sub.get_name() == name || sub.get_all_aliases().any(|alias| alias == name))
}
/// Traverse completed words using clap's canonical paths, also resolving aliases.
/// The editor deliberately accepts incomplete quoting; execution still uses split.
pub fn complete(input: &str) -> Vec<Completion> {
    complete_at(input, None)
}
fn complete_at(input: &str, cwd: Option<&std::path::Path>) -> Vec<Completion> {
    suggestions(input, cwd, None)
}
fn suggestions(
    input: &str,
    cwd: Option<&std::path::Path>,
    selection: Option<&str>,
) -> Vec<Completion> {
    use crate::completion_values;
    let cursor = cursor(input);
    let tree = tree();
    let mut command = &tree;
    let mut path = String::new();
    let mut pending: Option<(&clap::Arg, usize)> = None;
    let mut positional = 1;
    let mut stopped = false;
    for word in &cursor.words {
        if let Some((arg, count)) = pending {
            let max = arg.get_num_args().map_or(1, |range| range.max_values());
            if !word.starts_with('-') || arg.is_allow_hyphen_values_set() {
                pending = (count + 1 < max).then_some((arg, count + 1));
                continue;
            }
            pending = None;
        }
        if !stopped && word == "--" {
            stopped = true;
            continue;
        }
        let flag = word.split('=').next().unwrap_or(word);
        if !stopped && let Some(arg) = option(command, flag) {
            if !word.contains('=')
                && !arg.is_require_equals_set()
                && arg
                    .get_num_args()
                    .is_some_and(|range| range.max_values() > 0)
            {
                pending = Some((arg, 0));
            }
        } else if !stopped && let Some(sub) = subcommand(command, word) {
            if !path.is_empty() {
                path.push(' ');
            }
            path.push_str(sub.get_name());
            command = sub;
            positional = 1;
        } else if let Some(arg) = command
            .get_positionals()
            .find(|arg| arg.get_index() == Some(positional))
        {
            if arg
                .get_num_args()
                .is_none_or(|range| range.max_values() <= 1)
            {
                positional += 1;
            }
        }
    }
    let mut prefix = cursor.word.as_str();
    let mut value_arg = pending.map(|(arg, _)| arg);
    let mut out = Vec::new();
    let start = cursor.start;
    let mut equals_flag = None;
    if !stopped
        && let Some((flag, value)) = cursor.word.split_once('=')
        && let Some(arg) = option(command, flag)
        && arg
            .get_num_args()
            .is_some_and(|range| range.max_values() > 0)
    {
        value_arg = Some(arg);
        prefix = value;
        // Replace the whole raw word, preserving --flag= even inside a quote.
        equals_flag = Some(flag);
    }
    if value_arg.is_none() && (!prefix.starts_with('-') || stopped) {
        value_arg = command
            .get_positionals()
            .find(|arg| arg.get_index() == Some(positional) && (!arg.is_last_set() || stopped));
    }
    if let Some(arg) = value_arg {
        let mut reference = selection;
        for (index, word) in cursor.words.iter().enumerate() {
            let explicit = word.strip_prefix("--problem=").or_else(|| {
                (word == "--problem")
                    .then(|| cursor.words.get(index + 1).map(String::as_str))
                    .flatten()
            });
            if let Some(explicit) = explicit {
                reference = if explicit == "." {
                    selection
                } else {
                    Some(explicit)
                };
            }
        }
        let values = completion_values::argument_values(
            cwd,
            cursor.words.iter().any(|w| w == "--contest"),
            &path,
            arg,
            reference,
        );
        let name = if matches!(
            completion_values::kind(&path, arg.get_id().as_str()),
            Some(completion_values::Kind::Problems)
        ) {
            "problem".into()
        } else {
            arg.get_value_names()
                .and_then(|names| names.first())
                .map_or_else(|| arg.get_id().to_string(), ToString::to_string)
                .to_lowercase()
        };
        let argument = if let Some(long) = arg.get_long() {
            format!("--{long} <{name}>")
        } else {
            format!("<{name}>")
        };
        // The value source lists every spelling of a problem (name, site:name,
        // contest/label). Offer one row per problem, inserting its shortest
        // spelling and keeping the others in the label so they still match.
        let mut spellings = std::collections::BTreeMap::<String, Vec<String>>::new();
        for value in &values {
            if let Some(identity) = &value.identity {
                spellings
                    .entry(identity.clone())
                    .or_default()
                    .push(value.value.clone());
            }
        }
        let preferred = |identity: &str| {
            spellings.get(identity).and_then(|words| {
                words
                    .iter()
                    .min_by_key(|word| (word.contains(':'), word.contains('/'), word.len()))
                    .cloned()
            })
        };
        for value in values {
            let others = match &value.identity {
                Some(identity) if preferred(identity).as_deref() != Some(value.value.as_str()) => {
                    continue;
                }
                Some(identity) => spellings[identity]
                    .iter()
                    .filter(|word| **word != value.value)
                    .cloned()
                    .collect::<Vec<_>>(),
                None => Vec::new(),
            };
            let mut choice = Completion::new(value.value, value.description, start);
            let display = choice
                .word
                .split_once(':')
                .filter(|(site, _)| {
                    *site != "contest"
                        && matches!(
                            completion_values::kind(&path, arg.get_id().as_str()),
                            Some(
                                completion_values::Kind::Problems
                                    | completion_values::Kind::Objects
                                    | completion_values::Kind::TabsAdd
                                    | completion_values::Kind::TabTargets
                            )
                        )
                })
                .map_or(choice.word.as_str(), |(_, native)| native);
            choice.label = if display == choice.word && others.is_empty() {
                format!("{display}  {}", choice.help)
            } else {
                let mut aliases = others;
                if display != choice.word {
                    aliases.insert(0, choice.word.clone());
                }
                format!("{display}  {}  ({})", choice.help, aliases.join(", "))
            };
            choice.argument = argument.clone();
            if let Some(flag) = equals_flag {
                choice.word = format!("{flag}={}", choice.word);
            }
            out.push(choice);
        }
    }
    // A positional value and a child command may both be legal (e.g. test).
    if pending.is_none() && equals_flag.is_none() && !stopped {
        if cursor.words.is_empty() {
            out.extend([Action::OpenUrl, Action::Switch].map(|action| {
                Completion::new(action.name().into(), action.description().into(), start)
            }));
        }
        for sub in command.get_subcommands().filter(|sub| !sub.is_hide_set()) {
            let help = sub.get_about().map(ToString::to_string).unwrap_or_default();
            for word in std::iter::once(sub.get_name()).chain(sub.get_all_aliases()) {
                out.push(Completion::new(word.into(), help.clone(), start));
            }
        }
        for arg in command.get_arguments().filter(|arg| !arg.is_hide_set()) {
            let help = arg.get_help().map(ToString::to_string).unwrap_or_default();
            for word in arg
                .get_long_and_visible_aliases()
                .into_iter()
                .flatten()
                .map(|long| format!("--{long}"))
                .chain(
                    arg.get_short_and_visible_aliases()
                        .into_iter()
                        .flatten()
                        .map(|short| format!("-{short}")),
                )
            {
                let mut choice = Completion::new(word, help.clone(), start);
                if arg.is_require_equals_set()
                    && arg
                        .get_num_args()
                        .is_some_and(|range| range.min_values() > 0)
                {
                    choice.word.push('=');
                    choice.space = false;
                }
                out.push(choice);
            }
        }
    }
    // Keep the local action's existing help when it shares a CLI spelling.
    out.sort_by(|a, b| a.word.cmp(&b.word));
    out.dedup_by(|a, b| a.word == b.word);
    rank(out, prefix)
}
fn rank(choices: Vec<Completion>, query: &str) -> Vec<Completion> {
    use crate::query::fuzzy::{Candidate, Pattern};
    let pattern = Pattern::new(query);
    let mut ranked =
        choices
            .into_iter()
            .filter_map(|mut choice| {
                let score =
                    pattern
                        .score(&Candidate::new(&choice.label))
                        .max(pattern.score(&Candidate::new(&choice.word)))
                        .max(choice.action.as_ref().and_then(|entry| {
                            pattern.score(&Candidate::new(entry.descriptor.id))
                        }))?;
                choice.indices = pattern.indices(&choice.label);
                Some((score, choice))
            })
            .collect::<Vec<_>>();
    ranked.sort_by(|(a, ac), (b, bc)| {
        b.cmp(a)
            .then_with(|| ac.action.is_some().cmp(&bc.action.is_some()))
            .then_with(|| ac.argument.is_empty().cmp(&bc.argument.is_empty()))
            .then_with(|| ac.word.cmp(&bc.word))
    });
    ranked.into_iter().map(|(_, choice)| choice).collect()
}

fn quote(word: &str) -> String {
    if !word.is_empty()
        && !word
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '\'' | '"' | '\\'))
    {
        return word.into();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

#[derive(Debug)]
pub struct Prepared {
    pub argv: Vec<String>,
    pub job: bool,
    pub console: bool,
    pub destructive: bool,
    pub confirm: super::confirmation::Class,
    pub plan: Option<Vec<String>>,
    fetch_asset: Option<String>,
    resume_omissions: Option<Vec<String>>,
}
/// Validate with clap before classifying: a token used as an option value can
/// never accidentally select a destructive command or bypass its confirmation.
pub fn prepare(input: &str) -> Result<Prepared> {
    prepare_argv(split(input)?)
}

/// Admit literal arguments from widgets without shell/string reparsing.
pub fn prepare_argv(mut argv: Vec<String>) -> Result<Prepared> {
    if argv.is_empty() {
        return Err("Enter a cpf command".into());
    }
    let matches = tree()
        .try_get_matches_from(std::iter::once("cpf").chain(argv.iter().map(String::as_str)))
        .map_err(|e| e.to_string())?;
    let (name, command) = matches.subcommand().ok_or("Enter a subcommand")?;
    if name == "ui" {
        return Err("The palette cannot start ui recursively".into());
    }
    let console =
        matches!(name, "run" | "debug") || (name == "contests" && !command.get_flag("json"));
    let stage = name == "submit-prep" && !command.get_flag("source_copy");
    let job =
        (matches!(name, "test" | "build" | "stress") || stage) && command.subcommand().is_none();
    if job {
        if argv.iter().any(|arg| {
            arg == "--json" || arg.starts_with("--json=") || arg.starts_with("--events=")
        }) {
            return Err(
                "Live jobs require plain --events; --json and output event modes are unavailable"
                    .into(),
            );
        }
        if !argv.iter().any(|arg| arg == "--events") {
            let position = argv
                .iter()
                .position(|arg| arg == "--")
                .unwrap_or(argv.len());
            argv.insert(position, "--events".into());
        }
    }
    use super::confirmation::Class;
    let cli = crate::cli::Cli::try_parse_from(
        std::iter::once("cpf").chain(argv.iter().map(String::as_str)),
    )
    .map_err(|e| e.to_string())?;
    let confirm = command_class(cli.command.as_ref().ok_or("Enter a subcommand")?);
    let destructive = confirm != Class::Instant;
    let plan = if destructive
        && matches!(
            name,
            "archive" | "clean" | "quarantine" | "layout" | "fsck" | "gitignore"
        ) {
        let mut plan = Vec::new();
        let mut skip = false;
        for arg in &argv {
            if skip {
                skip = false;
                continue;
            }
            if arg == "--apply" || (name == "gitignore" && arg == "--write") {
                continue;
            }
            if arg == "--plan" {
                skip = true;
                continue;
            }
            if arg.starts_with("--plan=") {
                continue;
            }
            plan.push(arg.clone());
        }
        if name == "archive"
            && matches!(cli.command.as_ref(), Some(crate::cli::Command::Archive(args)) if args.close.is_none())
            && !plan.iter().any(|s| s == "--json")
        {
            add_options(&mut plan, ["--json".into()]);
        }
        Some(plan)
    } else {
        None
    };
    Ok(Prepared {
        argv,
        job,
        console,
        destructive,
        confirm,
        plan,
        fetch_asset: None,
        resume_omissions: None,
    })
}

/// Exhaustive CLI classification. A new command cannot silently inherit Instant.
fn command_class(command: &crate::cli::Command) -> super::confirmation::Class {
    use super::confirmation::Class;
    use crate::cli::{Command as C, QuarantineCommand as Q, TestCommand as T};
    match command {
        C::Archive(args) => {
            if args.apply {
                Class::Recoverable
            } else {
                Class::Instant
            }
        }
        C::Clean { apply } | C::Fsck { apply } => {
            if *apply {
                Class::Unrecoverable
            } else {
                Class::Instant
            }
        }
        C::Layout { apply, .. } => {
            if *apply {
                Class::Recoverable
            } else {
                Class::Instant
            }
        }
        C::Gitignore { write } => {
            if *write {
                Class::Unrecoverable
            } else {
                Class::Instant
            }
        }
        C::Quarantine { command } => match command {
            Q::Ls => Class::Instant,
            Q::Purge { apply, .. } => {
                if *apply {
                    Class::Unrecoverable
                } else {
                    Class::Instant
                }
            }
        },
        C::Cache { command } => match command {
            crate::cli::CacheCommand::Clear { .. } => Class::Recoverable,
        },
        C::Prune => Class::Unrecoverable,
        C::Restore { .. } => Class::Recoverable,
        C::Fetch(args) => {
            if args.history {
                Class::Instant
            } else {
                Class::Recoverable
            }
        }
        C::Test {
            command: Some(command),
            ..
        } => match command {
            T::Add { replace: true, .. } => Class::Recoverable,
            T::Add { .. } | T::Ls | T::Register { .. } | T::Enable { .. } | T::Disable { .. } => {
                Class::Instant
            }
        },
        C::Ui { .. }
        | C::Listen(_)
        | C::Contests(_)
        | C::Tabs(_)
        | C::Tag(_)
        | C::Untag(_)
        | C::Mark { .. }
        | C::Notes { .. }
        | C::Ls(_)
        | C::Search(_)
        | C::Stress(_)
        | C::InteractorTest { .. }
        | C::SubmitPrep(_)
        | C::Config { .. }
        | C::Completions { .. }
        | C::Doctor
        | C::Cmd { .. }
        | C::Build { .. }
        | C::Run { .. }
        | C::Debug(_)
        | C::Test { command: None, .. }
        | C::Status { .. }
        | C::Adopt { .. }
        | C::Ignore { .. }
        | C::Current { .. }
        | C::Switch { .. }
        | C::Edit { .. }
        | C::Add { .. }
        | C::Init { .. } => Class::Instant,
    }
}

/// Semantic target slots, using the same typed command grammar as dispatch.
/// None means this invocation has no single problem target; Some(None) uses
/// the workspace selection, as does an explicit `.` in a problem slot.
fn target(argv: &[String]) -> Result<Option<Option<String>>> {
    use crate::cli::Command;
    let cli = crate::cli::Cli::try_parse_from(
        std::iter::once("cpf").chain(argv.iter().map(String::as_str)),
    )
    .map_err(|error| error.to_string())?;
    cli.validate_surfaces().map_err(|error| error.to_string())?;
    let reference = match cli.command {
        Some(
            Command::Build { .. }
            | Command::Run { .. }
            | Command::Debug(_)
            | Command::Test { .. }
            | Command::Cmd { .. }
            | Command::InteractorTest { .. }
            | Command::Stress(_)
            | Command::SubmitPrep(_)
            | Command::Adopt { .. }
            | Command::Ignore { .. }
            | Command::Current { .. },
        ) => cli.problem,
        Some(Command::Edit { reference, .. } | Command::Notes { reference, .. }) => {
            reference.or(cli.problem)
        }
        Some(Command::Status {
            reference,
            all,
            filters,
            ..
        }) if !all && (reference.is_some() || cli.problem.is_some() || filters.is_empty()) => {
            reference.or(cli.problem)
        }
        Some(Command::Mark { target, .. }) => Some(target),
        Some(Command::Tag(args) | Command::Untag(args)) => Some(args.target),
        Some(Command::Archive(args)) if args.target.is_some() => args.target,
        Some(Command::Fetch(args)) if !args.history => args.reference,
        Some(Command::Tabs(args)) => match args.command {
            Some(crate::cli::TabsCommand::Add {
                references,
                contest: false,
            }) if references.len() <= 1 => references.into_iter().next(),
            _ => return Ok(None),
        },
        Some(Command::Switch {
            reference: Some(reference),
        }) => Some(reference),
        _ => return Ok(None),
    };
    Ok(Some(reference))
}

fn uses_selection(reference: &Option<Option<String>>) -> bool {
    matches!(reference, Some(None)) || matches!(reference, Some(Some(value)) if value == ".")
}

/// Freeze only problem selectors. Parsing each candidate replacement keeps
/// literal dots in filenames, notes, flags and trailing command arguments intact.
fn freeze_argv(argv: &mut Vec<String>, selection: &str) -> Result<()> {
    let reference = target(argv)?;
    if !uses_selection(&reference) {
        return Ok(());
    }
    if reference == Some(None) {
        let cli = crate::cli::Cli::try_parse_from(
            std::iter::once("cpf").chain(argv.iter().map(String::as_str)),
        )
        .map_err(|error| error.to_string())?;
        if matches!(cli.command, Some(crate::cli::Command::Tabs(_))) {
            argv.push(selection.into());
        } else {
            argv.splice(0..0, ["--problem".into(), selection.into()]);
        }
        return Ok(());
    }
    for index in 0..argv.len() {
        let replacement = if argv[index] == "." {
            selection.to_owned()
        } else if argv[index] == "--problem=." {
            format!("--problem={selection}")
        } else {
            continue;
        };
        let mut candidate = argv.clone();
        candidate[index] = replacement;
        if target(&candidate).ok() == Some(Some(Some(selection.into()))) {
            *argv = candidate;
            return Ok(());
        }
    }
    Err("Could not freeze the selection target".into())
}

pub(super) fn bind_target(argv: &mut Vec<String>, identity: &str) -> Result<()> {
    let Some(Some(reference)) = target(argv)? else {
        return Ok(());
    };
    if reference == identity {
        return Ok(());
    }
    for index in 0..argv.len() {
        let replacement = if argv[index] == reference {
            identity.to_owned()
        } else if argv[index] == format!("--problem={reference}") {
            format!("--problem={identity}")
        } else {
            continue;
        };
        let mut candidate = argv.clone();
        candidate[index] = replacement;
        if target(&candidate).ok() == Some(Some(Some(identity.into()))) {
            *argv = candidate;
            return Ok(());
        }
    }
    Err("Could not capture the command target identity".into())
}
fn add_options(argv: &mut Vec<String>, options: impl IntoIterator<Item = String>) {
    let at = argv
        .iter()
        .position(|word| word == "--")
        .unwrap_or(argv.len());
    argv.splice(at..at, options);
}

fn prepare_for(state: &State) -> Result<Prepared> {
    let mut prepared = prepare(&state.palette.input)?;
    if (prepared.job || prepared.console) && (state.active || state.busy) {
        return Err("A job or operation is already running".into());
    }
    if uses_selection(&target(&prepared.argv)?) {
        let selection = state
            .workspace_selection
            .as_deref()
            .ok_or("No workspace selection; use Switch or an explicit problem")?;
        freeze_argv(&mut prepared.argv, selection)?;
        if let Some(plan) = &mut prepared.plan {
            freeze_argv(plan, selection)?;
        }
    }
    Ok(prepared)
}

/// The only fetched root files replaced in place are the adapter-owned checker
/// and attachment. Unlike sample revisions, their old bytes are not retained.
fn overwritten_fetch_asset(state: &State, argv: &[String]) -> Option<String> {
    let cli = crate::cli::Cli::try_parse_from(
        std::iter::once("cpf").chain(argv.iter().map(String::as_str)),
    )
    .ok()?;
    let crate::cli::Command::Fetch(args) = cli.command? else {
        return None;
    };
    if args.history {
        return None;
    }
    let reference = args.reference?;
    let identity = match crate::sites::resolve(&reference) {
        Ok(crate::sites::Resolved::Problem(problem)) => problem.identity.to_string(),
        _ => state
            .problems
            .iter()
            .find(|p| p.id == reference || p.name == reference)
            .map_or(reference, |p| p.id.clone()),
    };
    let asset = if identity.starts_with("librarychecker:") {
        "checker.cpp"
    } else if identity.starts_with("ojuz:") {
        "attachments.zip"
    } else {
        return None;
    };
    let cwd = state.palette.cwd.as_deref()?;
    let root = crate::workspace::find_root(cwd).ok()?;
    let selected = crate::selection::resolve(&root, cwd, Some(&identity)).ok()?;
    let path = selected.dir.join(asset);
    std::fs::symlink_metadata(&path).ok()?;
    Some(crate::workspace::layout::display_relative(
        path.strip_prefix(&root).ok()?,
    ))
}

fn archive_resume(argv: &[String]) -> Option<Option<String>> {
    let cli = crate::cli::Cli::try_parse_from(
        std::iter::once("cpf").chain(argv.iter().map(String::as_str)),
    )
    .ok()?;
    match cli.command {
        Some(crate::cli::Command::Archive(args)) => args.resume,
        _ => None,
    }
}
fn resume_omissions(state: &State, argv: &[String]) -> Result<Option<Vec<String>>> {
    let Some(selected) = archive_resume(argv) else {
        return Ok(None);
    };
    let Some(cwd) = state.palette.cwd.as_deref() else {
        return Ok(Some(Vec::new()));
    };
    let root = crate::workspace::find_root(cwd).map_err(|e| e.to_string())?;
    crate::archive::omitted_submissions(&root, selected.as_deref())
        .map(Some)
        .map_err(|e| e.to_string())
}

fn resume_lines(bytes: &[u8]) -> Result<Vec<String>> {
    let value = crate::report::wire::read::read_json(bytes).map_err(|e| e.to_string())?;
    doc::envelope(&value, "archive")?;
    let mut lines = Vec::new();
    for problem in doc::array(doc::member(&value, "resumed")?)? {
        lines.push(format!(
            "Problem: {}",
            doc::text(doc::member(problem, "problem")?)?
        ));
        if let Some(txn) = problem["txn"].as_str() {
            crate::storage::job::JobId::parse(txn).map_err(|e| e.to_string())?;
            lines.push(format!("Continue cleanup in .cpforge/archive/{txn}/"));
        }
        let cleanup = &problem["cleanup"];
        if let Some(state) = cleanup["state"].as_str() {
            lines.push(format!("Cleanup state: {state}"));
        }
        for key in ["trashed", "quarantined", "deleted", "snapshot_only"] {
            if let Some(count) = cleanup[key].as_u64().filter(|count| *count > 0) {
                lines.push(format!("Already {key}: {count}"));
            }
        }
        if let Some(pending) = cleanup["unsettled"].as_array() {
            for entry in pending {
                lines.push(format!(
                    "Pending {}: {}",
                    doc::text(doc::member(entry, "path")?)?,
                    doc::text(doc::member(entry, "reason")?)?
                ));
            }
        }
    }
    Ok(lines)
}

fn plain_error(error: &str) -> String {
    error
        .trim()
        .trim_start_matches("error: ")
        .split("\n\n")
        .next()
        .unwrap_or(error)
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" ")
}

fn preview_reference(
    cli: &crate::cli::Cli,
    cwd: &std::path::Path,
    reference: &str,
) -> Result<String> {
    use crate::cli::Command;
    let root = crate::workspace::find_root(cwd).map_err(|error| error.to_string())?;
    match &cli.command {
        Some(Command::Status { .. }) if cli.problem.is_none() => {
            // Status also accepts unqualified contest names and contest URLs.
            crate::selection::select_many(&root, cwd, Some(reference), false, None)
                .map_err(|error| plain_error(&error.to_string()))?;
            if let Ok(problem) = crate::selection::lookup(&root, reference) {
                return Ok(problem.identity.to_string());
            }
            return Ok(reference.into());
        }
        Some(Command::Tabs(_)) => {
            let entry = crate::tabs::reference(&root, cwd, reference, false)
                .map_err(|error| plain_error(&error.to_string()))?;
            return Ok(match entry.kind {
                crate::storage::tabs::Kind::Problem => entry.reference,
                crate::storage::tabs::Kind::Contest => format!("contest:{}", entry.reference),
            });
        }
        Some(Command::Tag(_) | Command::Untag(_) | Command::Archive(_) | Command::Fetch(_)) => {
            if let Some(contest) = reference
                .strip_prefix("contest:")
                .or_else(|| crate::selection::contest_url_key(reference).map(|_| reference))
            {
                crate::selection::lookup_contest(&root, contest)
                    .map_err(|error| plain_error(&error.to_string()))?;
                return Ok(reference.into());
            }
        }
        _ => {}
    }
    crate::selection::resolve(&root, cwd, Some(reference))
        .map(|problem| problem.identity.to_string())
        .map_err(|error| {
            if error.is_not_found() {
                format!("Unknown problem: {reference}")
            } else {
                plain_error(&error.to_string())
            }
        })
}

/// Read-only validation: no reducer effects, subprocess, or storage admission.
fn preview(state: &State) -> Result<String> {
    let input = state.palette.input.trim();
    if input.is_empty() {
        return Ok("Type a command or find a UI action".into());
    }
    let action_id = matches!(input, "switch" | "open_url") || subcommand(&tree(), input).is_none();
    if let Some(choice) = action_choices(state).into_iter().find(|choice| {
        choice.word == input
            || (action_id
                && choice
                    .action
                    .as_ref()
                    .is_some_and(|entry| entry.descriptor.id == input))
    }) {
        if let Some(reason) = choice
            .action
            .as_ref()
            .and_then(|entry| entry.availability.as_ref().err().cloned())
        {
            return Err(reason);
        }
        let confirms = choice.action.as_ref().is_some_and(|entry| {
            matches!(
                entry.descriptor.confirm,
                super::confirmation::Class::Recoverable
                    | super::confirmation::Class::Unrecoverable
                    | super::confirmation::Class::FetchOverwrite
            )
        });
        return Ok(format!(
            "{}: {}",
            if confirms {
                "Enter shows what will change"
            } else {
                "Runs"
            },
            choice.label
        ));
    }
    let mut prepared = prepare_for(state).map_err(|error| plain_error(&error))?;
    let cli = crate::cli::Cli::try_parse_from(
        std::iter::once("cpf").chain(prepared.argv.iter().map(String::as_str)),
    )
    .map_err(|error| plain_error(&error.to_string()))?;
    cli.validate_surfaces()
        .map_err(|error| plain_error(&error.to_string()))?;
    let remote = matches!(cli.command, Some(crate::cli::Command::Fetch(_)));
    if let Some(Some(reference)) = target(&prepared.argv)?
        && !remote
    {
        let resolved = if let Some(cwd) = &state.palette.cwd {
            preview_reference(&cli, cwd, &reference)?
        } else {
            // Unit reducers have no filesystem. Use the same identity vocabulary
            // as their workspace document, when one has been loaded.
            state
                .problems
                .iter()
                .find(|problem| problem.id == reference || problem.name == reference)
                .map_or(reference.clone(), |problem| problem.id.clone())
        };
        for index in 0..prepared.argv.len() {
            let mut candidate = prepared.argv.clone();
            if candidate[index] == reference {
                candidate[index] = resolved.clone();
            } else if candidate[index] == format!("--problem={reference}") {
                candidate[index] = format!("--problem={resolved}");
            } else {
                continue;
            }
            if target(&candidate).ok() == Some(Some(Some(resolved.clone()))) {
                prepared.argv = candidate;
                break;
            }
        }
    }
    Ok(format!(
        "{}: cpf {}",
        if prepared.destructive {
            "Enter shows what will change"
        } else {
            "Runs"
        },
        prepared
            .argv
            .iter()
            .map(|word| quote(word))
            .collect::<Vec<_>>()
            .join(" ")
    ))
}

pub(super) fn target_hint(state: &State) -> Option<String> {
    let argv = split(&state.palette.input).ok()?;
    if !uses_selection(&target(&argv).ok()?) {
        return None;
    }
    let selection = state.workspace_selection.as_deref();
    let mut hint = selection.map_or_else(
        || "Target: no selection".into(),
        |id| format!("Target: selection {}", super::format::name(id)),
    );
    if let Some(viewed) = &state.problem
        && Some(viewed.as_str()) != selection
        && state.screen != Screen::Workspace
    {
        hint.push_str(&format!(
            "{}Viewing {}",
            if state.ascii { " | " } else { " · " },
            super::format::name(viewed)
        ));
    }
    Some(hint)
}

#[derive(Debug, Default)]
pub struct Palette {
    pub open: bool,
    pub cwd: Option<std::path::PathBuf>,
    pub actions: Option<Box<super::menu::Menu>>,
    pub suggestions_closed: bool,
    pub input: String,
    pub choices: Vec<Completion>,
    pub selected: usize,
    pub history: VecDeque<String>,
    pub history_index: Option<usize>,
    pub draft: String,
    pub pending: Option<Prepared>,
    pub reviewed_plan: Option<Vec<u8>>,
    pub reviewed_stderr: Vec<u8>,
    pub rechecking: bool,
    pub plan_workspace: String,
    pub result: Option<Box<Captured>>,
    pub scroll: usize,
    pub previous: Screen,
    pub epoch: u64,
    pub running: bool,
    pub config: Option<std::path::PathBuf>,
}
#[derive(Debug)]
pub struct Work {
    pub epoch: u64,
    pub argv: Vec<String>,
    pub plan: bool,
}
#[derive(Debug)]
pub struct Loaded {
    pub epoch: u64,
    pub plan: bool,
    pub result: Result<Box<Captured>>,
}
fn request(argv: &[String]) -> Request {
    Request {
        problem: None,
        args: argv.iter().map(OsString::from).collect(),
    }
}
pub fn work(
    runner: &super::runner::ProcessRunner,
    work: Work,
    stop: &std::sync::atomic::AtomicBool,
) -> Loaded {
    Loaded {
        epoch: work.epoch,
        plan: work.plan,
        result: super::runner::capture_until(runner, request(&work.argv), stop).map(Box::new),
    }
}
pub fn open(state: &mut State) {
    if state.palette.running {
        state.note = "Palette command is still running".into();
        return;
    }
    let target = super::menu::Captured::new(state);
    let entries = super::menu::entries(state, &target);
    state.palette.actions = Some(Box::new(super::menu::Menu {
        target,
        entries,
        query: String::new(),
        selected: 0,
        help: false,
        filtering: false,
    }));
    state.palette.open = true;
    state.palette.input.clear();
    refresh(state);
    state.palette.selected = 0;
    state.palette.history_index = None;
    state.palette.pending = None;
    state.dirty = true;
}
pub(super) fn execute(state: &mut State, mut prepared: Prepared) -> Vec<Effect> {
    state.dirty = true;
    if let Ok(Some(Some(reference))) = target(&prepared.argv) {
        // Resolve aliases with the CLI's lookup rules before opening review.
        // A displayed short name need not be unique across sites or contests.
        let identity = if let Some(cwd) = state.palette.cwd.as_deref() {
            let cli = crate::cli::Cli::try_parse_from(
                std::iter::once("cpf").chain(prepared.argv.iter().map(String::as_str)),
            )
            .expect("prepared command");
            let resolved = if matches!(cli.command, Some(crate::cli::Command::Fetch(_))) {
                match crate::sites::resolve(&reference) {
                    // URLs already identify their target, and new problems
                    // must retain the URL for the CLI's creation path.
                    Ok(_) => Ok(reference.clone()),
                    Err(_) => preview_reference(&cli, cwd, &reference),
                }
            } else {
                preview_reference(&cli, cwd, &reference)
            };
            match resolved {
                Ok(identity) => identity,
                Err(error) => {
                    state.note = error;
                    return Vec::new();
                }
            }
        } else {
            state
                .problems
                .iter()
                .find(|p| p.name == reference || p.id == reference)
                .map_or(reference, |p| p.id.clone())
        };
        if let Err(error) = bind_target(&mut prepared.argv, &identity) {
            state.note = error;
            return Vec::new();
        }
        if let Some(plan) = &mut prepared.plan {
            if let Err(error) = bind_target(plan, &identity) {
                state.note = error;
                return Vec::new();
            }
        }
    }
    prepared.fetch_asset = overwritten_fetch_asset(state, &prepared.argv);
    if prepared.fetch_asset.is_some() {
        prepared.confirm = super::confirmation::Class::Unrecoverable;
        prepared.destructive = true;
    }
    if !prepared.destructive {
        return execute_unchecked(state, prepared);
    }
    state.palette.open = false;
    state.palette.reviewed_plan = None;
    state.palette.rechecking = false;
    state.palette.plan_workspace = super::confirmation::workspace(state);
    if let Some(argv) = prepared.plan.clone() {
        state.palette.pending = Some(prepared);
        state.palette.epoch = state.palette.epoch.wrapping_add(1);
        state.palette.running = true;
        state.note = "Preparing plan; no action applied".into();
        return vec![Effect::Palette(Work {
            epoch: state.palette.epoch,
            argv,
            plan: true,
        })];
    }
    review(state, prepared, Vec::new())
}
fn review(state: &mut State, mut prepared: Prepared, mut lines: Vec<String>) -> Vec<Effect> {
    use super::confirmation::{Class, Confirmation, Pending};
    let archive = crate::cli::Cli::try_parse_from(
        std::iter::once("cpf").chain(prepared.argv.iter().map(String::as_str)),
    )
    .ok()
    .and_then(|cli| match cli.command {
        Some(crate::cli::Command::Archive(args)) if args.target.is_some() => Some(args),
        _ => None,
    });
    if let Some(args) = &archive {
        let output = state
            .palette
            .reviewed_plan
            .as_deref()
            .ok_or_else(|| "Archive plan is missing".to_owned())
            .and_then(super::flows::plan);
        match output {
            Ok(output)
                if args
                    .plan
                    .as_ref()
                    .is_none_or(|hash| Some(hash) == output.hash.as_ref()) => {}
            Ok(_) => {
                state.note = "Requested archive plan changed; nothing applied. Plan again".into();
                return Vec::new();
            }
            Err(error) => {
                state.note = format!("Invalid archive plan: {error}; nothing applied. Plan again");
                return Vec::new();
            }
        }
    }
    // Archive's machine plan supplies both the display and the CLI's atomic
    // stale-plan guard, including when --plan was explicitly typed.
    if let Some(bytes) = state.palette.reviewed_plan.as_deref()
        && let Ok(output) = super::flows::plan(bytes)
        && let Some(hash) = output.hash
    {
        let mut argv = prepared.plan.clone().unwrap();
        // JSON is a transport for the review, not a change to the command's
        // requested result format.
        if !prepared.argv.iter().any(|arg| arg == "--json") {
            argv.retain(|arg| arg != "--json");
        }
        add_options(&mut argv, ["--apply".into(), "--plan".into(), hash]);
        if let Some(identity) = output
            .lines
            .iter()
            .find_map(|line| line.strip_prefix("Target argument: "))
            .or_else(|| {
                output
                    .lines
                    .iter()
                    .find_map(|line| line.strip_prefix("Target identity: "))
            })
        {
            if let Err(error) = bind_target(&mut argv, identity) {
                state.note = error;
                return Vec::new();
            }
        }
        prepared.argv = argv;
        if output.irreversible {
            prepared.confirm = Class::Unrecoverable;
        }
        lines = output.lines;
    }
    let cli = crate::cli::Cli::try_parse_from(
        std::iter::once("cpf").chain(prepared.argv.iter().map(String::as_str)),
    )
    .ok();
    let command = cli.as_ref().and_then(|cli| cli.command.as_ref());
    if matches!(command, Some(crate::cli::Command::Archive(args)) if args.resume.is_some()) {
        match state
            .palette
            .reviewed_plan
            .as_deref()
            .ok_or_else(|| "Missing resume plan".to_owned())
            .and_then(resume_lines)
        {
            Ok(preview) => lines = preview,
            Err(error) => {
                state.note =
                    format!("Invalid archive resume plan: {error}; nothing applied. Plan again");
                return Vec::new();
            }
        }
        lines.extend(
            String::from_utf8_lossy(&state.palette.reviewed_stderr)
                .lines()
                .map(doc::clean),
        );
    }
    prepared.resume_omissions = match resume_omissions(state, &prepared.argv) {
        Ok(omissions) => omissions,
        Err(error) => {
            state.note =
                format!("Cannot review archive resume: {error}; nothing applied. Plan again");
            return Vec::new();
        }
    };
    if let Some(omissions) = &prepared.resume_omissions {
        if !omissions.is_empty() {
            prepared.confirm = Class::Unrecoverable;
            lines.extend(
                omissions
                    .iter()
                    .map(|path| format!("Delete omitted submission: {path} (no snapshot copy)")),
            );
        }
    }
    let (title, mut undo, summary) = match command {
        Some(crate::cli::Command::Test { command: Some(crate::cli::TestCommand::Add { id, replace: true, .. }), .. }) => (format!("Replace test {}", id.as_deref().unwrap_or("selection")), "Undo: previous data files remain in tests/; register them again".into(), "Publish new test files and replace this catalog entry; previous input and answer files are retained".into()),
        Some(crate::cli::Command::Restore { snapshot, into, .. }) => {
            let destination = into.as_deref().map_or_else(
                || "problems/ and contests/ at the snapshot's recorded identities".into(),
                |dir| super::confirmation::problem_path(state, &format!("local:{dir}"))
                    .map_or_else(|| format!("problems/{dir}/"), |path| format!("{path}/")),
            );
            (format!("Restore snapshot {snapshot}"), "Undo: archive the restored copy".into(), format!("Create restored files under {destination}; restore stored records in .cpforge/facts/, .cpforge/fetch/ and .cpforge/submit/. Existing destinations are refused"))
        },
        Some(crate::cli::Command::Fetch(args)) => (format!("Fetch {}", args.reference.as_deref().unwrap_or("selection")), "Undo: prior sample revisions remain in tests/; enable or register them again".into(), "Create or update problem metadata, tests.toml and tests/sample-*.in / .ans; edited samples and previous revisions are retained. Record fetch history in .cpforge/fetch/ and rebuildable HTTP cache in .cpforge/cache/".into()),
        Some(crate::cli::Command::Archive(args)) => {
            let (title, summary) = if let Some(txn) = &args.close {
                (format!("Close archive transaction {txn}"), "Preserve remaining transaction files in .cpforge/quarantine/ and close the transaction")
            } else if let Some(txn) = &args.resume {
                (format!("Resume archive transaction {}", txn.as_deref().unwrap_or("all")), "Continue pending archive cleanup in .cpforge/archive/; retained snapshots are unchanged")
            } else if let Some(contest) = args.target.as_deref().and_then(|t| t.strip_prefix("contest:")) {
                (format!("Archive contest {contest}"), "Create a snapshot and apply the reviewed cleanup")
            } else {
                (format!("Archive problem {}", super::format::name(args.target.as_deref().unwrap_or("selection"))), "Create a snapshot and apply the reviewed cleanup")
            };
            (title, "Undo: cpf restore <snapshot>; omitted problem files remain in trash/quarantine".into(), summary.into())
        },
        Some(crate::cli::Command::Cache { .. }) => ("Clear build cache".into(), "Undo: builds recreate cache entries automatically".into(), "Remove idle build-cache entries in .cpforge/cache/builds/; busy keys are kept".into()),
        Some(crate::cli::Command::Prune) => ("Prune workspace history".into(), "Cannot be undone".into(), "Remove inactive job history in .cpforge/runs/ under configured retention; evict rebuildable build-cache entries in .cpforge/cache/builds/. Saved job reports, transcripts and inputs are lost; archive snapshots are retained".into()),
        Some(crate::cli::Command::Clean { .. }) => ("Clean workspace history and cache".into(), "Cannot be undone".into(), "Delete inactive job directories in .cpforge/runs/ and disposable .cpforge/cache/ contents; saved reports, transcripts and inputs are lost".into()),
        Some(crate::cli::Command::Quarantine { .. }) => ("Purge quarantined files".into(), "Cannot be undone".into(), "Delete selected .cpforge/quarantine/ entries; files omitted from snapshots cannot be recovered".into()),
        Some(crate::cli::Command::Layout { layout, .. }) => (format!("Change workspace layout to {}", layout.as_deref().unwrap_or("current")), "Undo: cpf layout <previous-layout> --apply".into(), "Move problem directories and update workspace layout".into()),
        Some(crate::cli::Command::Fsck { .. }) => ("Repair workspace records".into(), "Cannot be undone".into(), "Repair dangling membership, orphan facts, sequence and interrupted fetch records".into()),
        Some(crate::cli::Command::Gitignore { .. }) => ("Update .gitignore".into(), "Cannot be undone: existing managed-block contents are replaced".into(), "Replace the managed cpforge block in .gitignore; preserve other lines".into()),
        _ => ("Apply command".into(), "Cannot be undone".into(), "Apply the reviewed command".into()),
    };
    if let Some(path) = overwritten_fetch_asset(state, &prepared.argv) {
        prepared.confirm = Class::Unrecoverable;
        lines.insert(0, format!("May overwrite {path} when it matches its previous download; edited files are kept. Previous downloaded bytes have no local undo"));
    }
    if let Some(crate::cli::Command::Layout { .. }) = command
        && let Some(cwd) = state.palette.cwd.as_deref()
        && let Ok(root) = crate::workspace::find_root(cwd)
        && let Ok(layout) = crate::workspace::layout::Layout::read(&root)
    {
        undo = format!("Undo: cpf layout {} --apply", layout.as_str());
    }
    if matches!(command, Some(crate::cli::Command::Fsck { .. })) {
        prepared.confirm = Class::Unrecoverable;
    }
    if prepared.confirm == Class::Unrecoverable {
        undo = "Cannot be undone".into();
    }
    if let Some(crate::cli::Command::Fetch(args)) = command {
        let identity =
            args.reference
                .as_ref()
                .and_then(|reference| match crate::sites::resolve(reference) {
                    Ok(crate::sites::Resolved::Problem(problem)) => {
                        Some(problem.identity.to_string())
                    }
                    _ => state
                        .problems
                        .iter()
                        .find(|p| p.id == *reference || p.name == *reference)
                        .map(|p| p.id.clone()),
                });
        if let Some(path) = identity
            .as_deref()
            .and_then(|identity| super::confirmation::problem_path(state, identity))
        {
            lines.insert(0, format!("Workspace target: {path}/ (problem.toml, tests.toml, tests/ and any downloaded root asset)"));
        }
    }

    lines.insert(0, summary);
    lines.extend(
        argv_lines(&state.palette, &prepared, state.size.0.max(40))
            .into_iter()
            .map(|line| line.to_string()),
    );
    state.flows.archive = Some(Confirmation::new(
        state,
        title,
        lines,
        undo,
        prepared.confirm,
        Pending::Palette(prepared),
    ));
    state.dirty = true;
    Vec::new()
}
pub(super) fn apply_reviewed(state: &mut State, prepared: Prepared) -> Vec<Effect> {
    match resume_omissions(state, &prepared.argv) {
        Ok(omissions) if omissions == prepared.resume_omissions => {}
        _ => {
            state.note =
                "Archive resume plan changed; nothing changed. Enter the command to plan again"
                    .into();
            return Vec::new();
        }
    }
    if prepared.fetch_asset != overwritten_fetch_asset(state, &prepared.argv) {
        state.note =
            "Fetch target files changed; nothing changed. Enter the command to plan again".into();
        return Vec::new();
    }
    if let Some(argv) = prepared.plan.clone() {
        state.palette.pending = Some(prepared);
        state.palette.rechecking = true;
        state.palette.epoch = state.palette.epoch.wrapping_add(1);
        state.palette.running = true;
        state.note = "Checking the reviewed plan before Apply".into();
        return vec![Effect::Palette(Work {
            epoch: state.palette.epoch,
            argv,
            plan: true,
        })];
    }
    execute_unchecked(state, prepared)
}
pub(super) fn execute_unchecked(state: &mut State, prepared: Prepared) -> Vec<Effect> {
    state.palette.open = false;
    state.palette.pending = None;
    if let Ok(cli) = crate::cli::Cli::try_parse_from(
        std::iter::once("cpf").chain(prepared.argv.iter().map(String::as_str)),
    ) && let Some(crate::cli::Command::Switch {
        reference: Some(reference),
    }) = cli.command
    {
        return vec![Effect::Switch(reference)];
    }
    state.submission = None;
    state.logs = false;
    if prepared.job || prepared.console {
        if state.active || state.busy {
            state.note = "A job or operation is already running".into();
            return Vec::new();
        }
        if prepared.job && super::flows::is_stage(&prepared.argv) {
            return super::flows::start_stage(state, prepared.argv);
        }
        state.history.shown = None;
        if prepared.console {
            state.busy = true;
            let request = request(&prepared.argv);
            return vec![Effect::Suspend(Foreground::command(request))];
        }
        let problem = crate::cli::Cli::try_parse_from(
            std::iter::once("cpf").chain(prepared.argv.iter().map(String::as_str)),
        )
        .ok()
        .and_then(|cli| cli.problem);
        let effects = state.start_tests(request(&prepared.argv), &[]);
        state.problem.clone_from(&problem);
        state.live.problem = problem.unwrap_or_default();
        return effects;
    }
    if state.screen != Screen::PaletteResult {
        state.palette.previous = state.screen;
    }
    state.screen = Screen::PaletteResult;
    state.palette.running = true;
    state.palette.result = None;
    state.palette.scroll = 0;
    state.palette.epoch = state.palette.epoch.wrapping_add(1);
    vec![Effect::Palette(Work {
        epoch: state.palette.epoch,
        argv: prepared.argv,
        plan: false,
    })]
}
pub fn loaded(state: &mut State, loaded: Loaded) -> Vec<Effect> {
    if state.palette.epoch != loaded.epoch {
        return Vec::new();
    }
    state.palette.running = false;
    state.dirty = true;
    if loaded.plan && state.palette.pending.is_some() {
        let prepared = state.palette.pending.take().unwrap();
        match loaded.result {
            Ok(result)
                if (result.code == Some(0)
                    || result.code == Some(9) && archive_resume(&prepared.argv).is_some())
                    && result.error.is_none()
                    && !result.stdout_truncated
                    && !result.stderr_truncated =>
            {
                if state.palette.plan_workspace != super::confirmation::workspace(state) {
                    state.note =
                        "Workspace changed; nothing changed. Enter the command to plan again"
                            .into();
                    state.palette.rechecking = false;
                    return Vec::new();
                }
                if state.palette.rechecking {
                    state.palette.rechecking = false;
                    if state.palette.reviewed_plan.as_deref() != Some(result.stdout.as_slice())
                        || state.palette.reviewed_stderr != result.stderr
                    {
                        state.note =
                            "Plan changed; nothing changed. Enter the command to plan again".into();
                        return Vec::new();
                    }
                    if resume_omissions(state, &prepared.argv).ok().as_ref()
                        != Some(&prepared.resume_omissions)
                    {
                        state.note = "Archive resume plan changed; nothing changed. Enter the command to plan again".into();
                        return Vec::new();
                    }
                    return execute_unchecked(state, prepared);
                }
                state.palette.reviewed_stderr = result.stderr.clone();
                state.palette.reviewed_plan = Some(result.stdout.clone());
                return review(state, prepared, super::flows::captured_lines(&result));
            }
            Ok(result) => {
                state.palette.result = Some(result);
                state.note = "Plan failed; nothing applied. Enter the command to plan again".into();
            }
            Err(error) => state.note = error,
        }
        state.palette.rechecking = false;
        return Vec::new();
    }
    // A command that ran (not a dry-run plan) may have changed status, tags,
    // tests or problems: reload the workspace list so it shows the change.
    let effects = if loaded.plan {
        Vec::new()
    } else {
        vec![Effect::LoadWorkspace]
    };
    match loaded.result {
        Ok(result) => {
            let ready = result.code == Some(0) && result.error.is_none();
            if loaded.plan && !ready {
                state.note = "Plan failed; destructive command will not run".into();
            }
            state.palette.result = Some(result);
        }
        Err(error) => {
            state.palette.result = Some(Box::new(Captured {
                error: Some(error.clone()),
                ..Captured::default()
            }));
            state.note = error;
        }
    }
    effects
}
fn action_choices(state: &State) -> Vec<Completion> {
    let Some(menu) = &state.palette.actions else {
        return Vec::new();
    };
    menu.entries
        .iter()
        .map(|entry| {
            let mut entry = entry.clone();
            entry.availability =
                super::menu::availability(state, &menu.target, entry.descriptor.action);
            let help = entry
                .availability
                .as_ref()
                .err()
                .cloned()
                .unwrap_or_else(|| entry.descriptor.description.into());
            let mut choice = Completion::new(entry.descriptor.label.into(), help, 0);
            let destination = match entry.descriptor.action {
                Action::SetStatus
                | Action::Tags
                | Action::GoProblem
                | Action::FindTest
                | Action::FindFailure
                | Action::ChooseTests => "picker",
                Action::Add | Action::Fetch | Action::Contests => "form",
                _ => "action",
            };
            choice.label = format!(
                "{}  {} {} {destination}",
                entry.descriptor.label,
                entry.key,
                if state.ascii { "->" } else { "⟶" }
            );
            choice.action = Some(entry);
            choice
        })
        .collect()
}
fn refresh(state: &mut State) {
    let input = &state.palette.input;
    let current = cursor(input);
    let first = current
        .words
        .first()
        .map_or(current.word.as_str(), String::as_str);
    let root_query = current.words.is_empty();
    let action_query =
        !first.starts_with('-') && (root_query || subcommand(&tree(), first).is_none());
    let mut choices = if root_query || !action_query {
        if let Some(cwd) = state.palette.cwd.as_deref() {
            suggestions(input, Some(cwd), state.workspace_selection.as_deref())
        } else {
            complete(input)
        }
    } else {
        Vec::new()
    };
    if action_query {
        let actions = rank(action_choices(state), input.trim());
        if root_query {
            choices.extend(actions);
            choices = rank(choices, &current.word);
        } else {
            choices = actions;
        }
    }
    state.palette.choices = choices;
    state.palette.selected = 0;
    state.palette.suggestions_closed = false;
    state.palette.history_index = None;
}
pub(super) fn refresh_availability(state: &mut State) {
    if !state.palette.open || state.palette.pending.is_some() {
        return;
    }
    let Some(menu) = &state.palette.actions else {
        return;
    };
    let availability = state
        .palette
        .choices
        .iter()
        .map(|choice| {
            choice.action.as_ref().map(|entry| {
                super::menu::availability(state, &menu.target, entry.descriptor.action)
            })
        })
        .collect::<Vec<_>>();
    for (choice, available) in state.palette.choices.iter_mut().zip(availability) {
        if let (Some(entry), Some(available)) = (&mut choice.action, available)
            && entry.availability != available
        {
            choice.help = available
                .as_ref()
                .err()
                .cloned()
                .unwrap_or_else(|| entry.descriptor.description.into());
            entry.availability = available;
            state.dirty = true;
        }
    }
}

fn choose_action(state: &mut State, entry: super::menu::Entry) -> Vec<Effect> {
    let Some(menu) = &state.palette.actions else {
        return Vec::new();
    };
    if let Err(reason) = super::menu::availability(state, &menu.target, entry.descriptor.action) {
        state.note = reason;
        return Vec::new();
    }
    state.menu = Some(Box::new(super::menu::Menu {
        target: menu.target.clone(),
        entries: vec![entry],
        query: String::new(),
        selected: 0,
        help: false,
        filtering: false,
    }));
    state.palette.open = false;
    super::menu::run(state, 0)
}
/// Text is offered to the active editor before resolving control bindings.
pub fn key(state: &mut State, key: KeyEvent) -> Option<Vec<Effect>> {
    if !state.palette.open {
        if let Some(action) = KeyMap::defaults().resolve(state.screen, key.into()) {
            return apply(state, action);
        }
        if state.screen == Screen::PaletteResult {
            state.dirty = true;
            return Some(Vec::new());
        }
        return None;
    }
    state.dirty = true;
    match key.code {
        KeyCode::Esc => return Some(super::state::apply(state, Action::Back)),
        KeyCode::Enter => return Some(super::state::apply(state, Action::Accept)),
        KeyCode::Backspace => {
            state.palette.input.pop();
            refresh(state);
            return Some(Vec::new());
        }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            state.palette.input.push(c);
            refresh(state);
            return Some(Vec::new());
        }
        _ => {}
    }
    let context = if state.palette.pending.is_some() {
        Context::PaletteConfirm
    } else {
        Context::Palette
    };
    Some(
        KeyMap::defaults()
            .resolve_context(context, key.into())
            .map_or_else(Vec::new, |action| super::state::apply(state, action)),
    )
}

/// Use the palette's normal preparation and execution path for named bindings.
pub fn command(state: &mut State, name: &str) -> Vec<Effect> {
    if state.palette.running {
        state.note = "Palette command is still running".into();
        return Vec::new();
    }
    let problem = if state.screen == Screen::Workspace {
        state.selected_problem().map(|problem| problem.id.clone())
    } else {
        let historical = if state.screen == Screen::History {
            state
                .history
                .entries
                .get(state.history.selected)
                .and_then(|entry| entry.loaded.as_ref())
                .and_then(|loaded| loaded.as_ref().ok())
                .map(|snapshot| snapshot.report.problem.clone())
        } else if state.screen == Screen::Comparison {
            state
                .history
                .compared
                .as_ref()
                .map(|compared| compared.b.report.problem.clone())
        } else {
            state
                .history
                .shown
                .as_ref()
                .map(|report| report.problem.clone())
        };
        historical
            .filter(|problem| !problem.is_empty())
            .or_else(|| state.problem.clone())
            .or_else(|| state.selected_problem().map(|problem| problem.id.clone()))
    };
    let Some(problem) = problem else {
        state.note = "Select a problem to run a command".into();
        return Vec::new();
    };
    state.help = false;
    state.filtering = false;
    open(state);
    state.palette.input = format!("--problem {problem} cmd {name}");
    apply(state, Action::Accept).unwrap_or_default()
}

pub fn apply(state: &mut State, action: Action) -> Option<Vec<Effect>> {
    if !state.palette.open {
        if state.screen != Screen::PaletteResult || action == Action::LastStderr {
            return None;
        }
        match action {
            Action::Back => state.screen = state.palette.previous,
            Action::Quit => state.quit = true,
            Action::Help => state.help = true,
            Action::Move { down: true } | Action::Page { down: true } => {
                state.palette.scroll = state
                    .palette
                    .scroll
                    .saturating_add(if action == (Action::Page { down: true }) {
                        usize::from(state.size.1.saturating_sub(5))
                    } else {
                        1
                    })
                    .min(result_len(&state.palette).saturating_sub(1))
            }
            Action::Move { down: false } | Action::Page { down: false } => {
                state.palette.scroll = state.palette.scroll.saturating_sub(
                    if action == (Action::Page { down: false }) {
                        usize::from(state.size.1.saturating_sub(5))
                    } else {
                        1
                    },
                )
            }
            _ => {}
        }
        state.dirty = true;
        return Some(Vec::new());
    }
    state.dirty = true;
    match action {
        Action::GuidedForm => {
            return Some(super::flows::from_palette(state));
        }
        Action::Back if !state.palette.suggestions_closed && !state.palette.choices.is_empty() => {
            state.palette.suggestions_closed = true;
        }
        Action::Back => state.palette.open = false,
        Action::Recall { previous } => {
            let len = state.palette.history.len();
            if len > 0 {
                if state.palette.history_index.is_none() {
                    state.palette.draft = state.palette.input.clone();
                }
                let index = state.palette.history_index.unwrap_or(len);
                let index = if previous {
                    index.saturating_sub(1)
                } else {
                    index.saturating_add(1).min(len)
                };
                state.palette.input = if index == len {
                    state.palette.draft.clone()
                } else {
                    state.palette.history[index].clone()
                };
                refresh(state);
                state.palette.history_index = Some(index);
            }
        }
        Action::Move { down: false } => {
            state.palette.selected = state.palette.selected.saturating_sub(1)
        }
        Action::Move { down: true } => {
            state.palette.selected = state
                .palette
                .selected
                .saturating_add(1)
                .min(state.palette.choices.len().saturating_sub(1))
        }
        Action::Complete => {
            if state.palette.suggestions_closed {
                refresh(state);
            } else if let Some(choice) = state.palette.choices.get(state.palette.selected).cloned()
            {
                if let Some(entry) = choice.action {
                    return Some(choose_action(state, entry));
                }
                state.palette.input.truncate(choice.start);
                state.palette.input.push_str(&quote(&choice.word));
                if choice.space {
                    state.palette.input.push(' ');
                }
                refresh(state);
            }
        }
        Action::Accept => {
            if let Some(action) = [Action::OpenUrl, Action::Switch]
                .into_iter()
                .find(|action| state.palette.input.trim() == action.name())
            {
                state.palette.open = false;
                return Some(super::state::apply(state, action));
            }
            // Enter only dispatches an exactly typed action; the highlighted
            // suggestion never participates in execution.
            if let Some(entry) = state.palette.actions.as_ref().and_then(|menu| {
                menu.entries
                    .iter()
                    .find(|entry| {
                        let input = state.palette.input.trim();
                        input == entry.descriptor.label
                            || (input == entry.descriptor.id
                                && subcommand(&tree(), input).is_none())
                    })
                    .cloned()
            }) {
                return Some(choose_action(state, entry));
            }
            if !state.palette.input.trim().is_empty() {
                state.palette.history.push_back(state.palette.input.clone());
                if state.palette.history.len() > 50 {
                    state.palette.history.pop_front();
                }
            }
            match prepare_for(state) {
                Err(error) => {
                    state.note = plain_error(&error);
                }
                Ok(prepared) => {
                    return Some(execute(state, prepared));
                }
            }
        }
        _ => {}
    }
    Some(Vec::new())
}

fn result_len(palette: &Palette) -> usize {
    result_lines(palette).count()
}

fn result_lines(palette: &Palette) -> Box<dyn Iterator<Item = Line<'static>> + '_> {
    let Some(result) = &palette.result else {
        return Box::new(std::iter::once(Line::from(if palette.running {
            "Running..."
        } else {
            "No output"
        })));
    };
    if !result.stdout_truncated
        && let Ok(mut fetched) = super::flows::fetch(&result.stdout)
    {
        fetched.lines.extend(super::flows::diagnostics(result));
        return Box::new(fetched.lines.into_iter().map(Line::from));
    }
    let header = Line::from(format!(
        "cpf {}{}",
        crate::human::process_exit(result.code),
        result
            .error
            .as_ref()
            .map(|s| format!(" | {}", doc::clean(s)))
            .unwrap_or_default()
    ));
    let pipes = [
        ("stdout", &result.stdout, result.stdout_truncated),
        ("stderr", &result.stderr, result.stderr_truncated),
    ];
    Box::new(std::iter::once(header).chain(pipes.into_iter().flat_map(
        |(label, bytes, truncated)| {
            std::iter::once(Line::from(format!(
                "{label}{}",
                if truncated {
                    " | truncated at 1 MiB"
                } else {
                    ""
                }
            )))
            .chain(
                bytes
                    .split(|b| *b == b'\n')
                    .map(|line| Line::from(super::details::escape(line, false))),
            )
        },
    )))
}
fn exact_argv(palette: &Palette, prepared: &Prepared) -> String {
    let mut argv = vec![
        OsString::from("cpf"),
        OsString::from("--color"),
        OsString::from("never"),
    ];
    if let Some(config) = &palette.config {
        argv.push("--config".into());
        argv.push(config.as_os_str().to_owned());
    }
    argv.extend(prepared.argv.iter().map(OsString::from));
    format!("argv: {argv:?}")
}
// Split the confirmation argv into display-width-bounded lines so every
// argument remains reviewable through the same page controls as the plan.
fn argv_lines(palette: &Palette, prepared: &Prepared, width: u16) -> Vec<Line<'static>> {
    let argv = doc::clean(&exact_argv(palette, prepared));
    let width = usize::from(width.saturating_sub(2)).max(1);
    let mut lines = Vec::new();
    let mut text = String::new();
    let mut used = 0;
    for c in argv.chars() {
        let cells = Span::raw(c.to_string()).width();
        if used + cells > width && !text.is_empty() {
            lines.push(Line::from(std::mem::take(&mut text)));
            used = 0;
        }
        text.push(c);
        used += cells;
    }
    lines.push(Line::from(text));
    lines
}
pub fn result_view(
    palette: &Palette,
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    hits: &crate::ui::mouse::Hits,
) {
    hits.scroll(
        area,
        super::mouse::Target::Result,
        result_len(palette).saturating_sub(usize::from(area.height.saturating_sub(2))),
    );
    let lines = result_lines(palette)
        .skip(palette.scroll)
        .take(usize::from(area.height.saturating_sub(2)))
        .collect::<Vec<_>>();
    frame.render_widget(
        Paragraph::new(lines)
            .block(
                Block::default()
                    .title(" Command result | Up/Down PgUp/PgDn | Esc back ")
                    .borders(Borders::ALL)
                    .border_set(theme.borders()),
            )
            .style(theme.text()),
        area,
    );
}
pub fn overlay(
    state: &State,
    frame: &mut Frame<'_>,
    area: Rect,
    theme: Theme,
    hits: &super::mouse::Hits,
    bindings: Option<&super::bindings::Bindings>,
) {
    let palette = &state.palette;
    if !palette.open {
        return;
    }
    let target = target_hint(state);
    let height = if palette.pending.is_some() {
        area.height.saturating_sub(2)
    } else {
        area.height.min(12)
    };
    let popup = Rect::new(
        area.x,
        area.y + area.height.saturating_sub(height),
        area.width,
        height,
    );
    hits.add(popup, super::mouse::Target::Palette, None);
    frame.render_widget(Clear, popup);
    let mut lines = vec![Line::from(Span::styled(
        format!(": {}", doc::clean(&palette.input)),
        theme.accent(),
    ))];
    let title = " Command palette | Tab insert | Enter run | Ctrl-F form | Esc close suggestions ";
    // While an argument is still being typed and suggestions match it, an
    // unresolved word is not an error yet.
    let typing = !palette.suggestions_closed
        && !palette.input.ends_with(char::is_whitespace)
        && palette
            .choices
            .get(palette.selected)
            .is_some_and(|choice| !choice.argument.is_empty());
    let preview = match preview(state) {
        Ok(preview) => Line::from(Span::styled(doc::clean(&preview), theme.dim())),
        Err(_) if typing => Line::from(Span::styled(
            "Keep typing, or press Tab to insert the highlighted suggestion",
            theme.dim(),
        )),
        Err(error) => Line::from(Span::styled(doc::clean(&error), theme.warning())),
    };
    lines.push(preview);
    if let Some(target) = &target {
        lines.push(Line::from(Span::styled(
            doc::clean(target),
            theme.warning(),
        )));
    }
    let choice = (!palette.suggestions_closed)
        .then(|| palette.choices.get(palette.selected))
        .flatten();
    let detail = choice.map_or_else(
        || "Tab shows suggestions".into(),
        |choice| {
            if choice.argument.is_empty() {
                choice.help.clone()
            } else {
                format!("Completing {}: {}", choice.argument, choice.help)
            }
        },
    );
    lines.push(Line::from(Span::styled(doc::clean(&detail), theme.dim())));
    let start = palette.selected.saturating_sub(2);
    let rows = Rect::new(
        popup.x + 1,
        popup.y + 4 + u16::from(target.is_some()),
        popup.width.saturating_sub(2),
        popup
            .height
            .saturating_sub(5 + u16::from(target.is_some()))
            .min(5),
    );
    if !palette.suggestions_closed {
        hits.rows(
            rows,
            super::mouse::Target::Palette,
            start..palette.choices.len(),
        );
        lines.extend(
            palette
                .choices
                .iter()
                .enumerate()
                .skip(start)
                .take(usize::from(rows.height))
                .map(|(i, choice)| {
                    let unavailable = choice
                        .action
                        .as_ref()
                        .is_some_and(|entry| entry.availability.is_err());
                    let style = if unavailable {
                        theme.dim()
                    } else if i == palette.selected {
                        theme.selection()
                    } else {
                        theme.text()
                    };
                    let mut spans = vec![Span::styled(
                        format!(
                            "{} ",
                            if i == palette.selected {
                                theme.glyphs().folded
                            } else {
                                " "
                            }
                        ),
                        style,
                    )];
                    spans.extend(doc::clean(&choice.label).chars().enumerate().map(
                        |(index, ch)| {
                            Span::styled(
                                ch.to_string(),
                                if !unavailable && choice.indices.contains(&index) {
                                    style
                                        .patch(theme.accent())
                                        .add_modifier(ratatui::style::Modifier::UNDERLINED)
                                } else {
                                    style
                                },
                            )
                        },
                    ));
                    Line::from(spans)
                }),
        );
    }
    let title =
        if let Some(bindings) = bindings.filter(|bindings| !bindings.user.bindings.is_empty()) {
            let context = if palette.pending.is_some() {
                Context::PaletteConfirm
            } else {
                Context::Palette
            };
            let actions = if palette.pending.is_some() {
                vec![
                    (Action::Page { down: false }, "page up"),
                    (Action::Page { down: true }, "page down"),
                ]
            } else {
                vec![
                    (Action::Complete, "complete"),
                    (Action::GuidedForm, "form"),
                    (Action::Recall { previous: true }, "previous"),
                    (Action::Recall { previous: false }, "next"),
                ]
            };
            let hints = actions
                .into_iter()
                .filter_map(|(action, label)| {
                    bindings
                        .hint_for(context, action)
                        .map(|key| format!("{key} {label}"))
                })
                .collect::<Vec<_>>()
                .join(" | ");
            format!(" Command palette | Enter accept | Esc cancel | {hints} ")
        } else {
            title.into()
        };
    frame.render_widget(
        Paragraph::new(lines)
            .block(
                Block::default()
                    .title(title)
                    .borders(Borders::ALL)
                    .border_set(theme.borders()),
            )
            .style(theme.text()),
        popup,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::completions::support as completion_support;
    fn press(state: &mut State, code: KeyCode) -> Vec<Effect> {
        super::super::state::update(
            state,
            super::super::state::Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)),
        )
    }
    #[test]
    fn real_clap_completion_includes_help_nested_options_and_aliases() {
        assert!(complete("tes").iter().any(|c| c.word == "test"));
        assert!(
            complete("test --ca")
                .iter()
                .any(|c| c.word == "--case" && !c.help.is_empty())
        );
        assert!(
            complete("sub")
                .iter()
                .any(|c| c.word == "submit" && !c.help.is_empty())
        );
        assert!(
            complete("submit --source")
                .iter()
                .any(|c| c.word == "--source-copy")
        );
        assert!(complete("quarantine p").iter().any(|c| c.word == "purge"));
        assert!(
            complete("--problem local:p test --ca")
                .iter()
                .any(|c| c.word == "--case")
        );
    }
    #[test]
    fn selection_targets_are_visible_and_frozen_at_submission() {
        let mut state = State::new(true);
        state.screen = Screen::Problem;
        state.problem = Some("local:2-a".into());
        state.workspace_selection = Some("local:1-c".into());
        open(&mut state);
        state.palette.input = "test --case sample-1".into();
        assert_eq!(
            target_hint(&state).as_deref(),
            Some("Target: selection 1-c · Viewing 2-a")
        );
        state.ascii = true;
        assert_eq!(
            target_hint(&state).as_deref(),
            Some("Target: selection 1-c | Viewing 2-a")
        );
        let effects = press(&mut state, KeyCode::Enter);
        state.workspace_selection = Some("local:other".into());
        let [Effect::Start(request)] = effects.as_slice() else {
            panic!("{effects:?}")
        };
        let args: Vec<_> = request
            .args
            .iter()
            .map(|arg| arg.to_str().unwrap().to_owned())
            .collect();
        assert_eq!(target(&args).unwrap(), Some(Some("local:1-c".into())));
        assert_eq!(state.live.problem, "local:1-c");
    }

    #[test]
    fn freeze_changes_only_semantic_problem_slots_and_keeps_plans_bound() {
        for input in [
            "test",
            "--problem . test",
            "test --problem=.",
            "notes . --path",
            "edit . --path",
            "status .",
            "tag . dp",
            "mark . solved",
            "archive .",
            "fetch . --offline",
            "tabs add",
            "tabs add .",
            "test add --input .",
            "cmd check -- .",
        ] {
            let mut args = split(input).unwrap();
            freeze_argv(&mut args, "local:chosen").unwrap();
            assert_eq!(
                target(&args).unwrap(),
                Some(Some("local:chosen".into())),
                "{input}: {args:?}"
            );
            if input.ends_with("--input .") || input.ends_with("-- .") {
                assert_eq!(args.last().unwrap(), ".");
            }
        }
        for input in [
            "ls",
            "status --all",
            "status --tag dp",
            "fetch local:explicit --from-html .",
            "--problem local:explicit test",
        ] {
            let mut args = split(input).unwrap();
            let before = args.clone();
            freeze_argv(&mut args, "local:chosen").unwrap();
            assert_eq!(args, before);
        }
        let mut state = State::new(true);
        state.workspace_selection = Some("local:first".into());
        open(&mut state);
        state.palette.input = "archive . --apply".into();
        press(&mut state, KeyCode::Enter);
        state.workspace_selection = Some("local:later".into());
        let pending = state.palette.pending.as_ref().unwrap();
        assert_eq!(
            target(&pending.argv).unwrap(),
            Some(Some("local:first".into()))
        );
        assert_eq!(
            target(pending.plan.as_ref().unwrap()).unwrap(),
            Some(Some("local:first".into()))
        );
    }

    #[test]
    fn no_selection_is_reported_and_ui_switch_is_reachable_without_its_key() {
        let mut state = State::new(true);
        open(&mut state);
        state.palette.input = "test".into();
        assert_eq!(target_hint(&state).as_deref(), Some("Target: no selection"));
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        assert!(state.note.contains("No workspace selection"));
        state.screen = Screen::Problem;
        state.problem = Some("local:viewed".into());
        open(&mut state);
        state.palette.input = "switch".into();
        assert!(
            complete("swi").iter().any(
                |choice| choice.word == "switch" && choice.help == Action::Switch.description()
            )
        );
        assert!(
            matches!(press(&mut state, KeyCode::Enter).as_slice(), [Effect::Switch(id)] if id == "local:viewed")
        );
        open(&mut state);
        state.palette.input = "switch local:explicit".into();
        assert!(
            matches!(press(&mut state, KeyCode::Enter).as_slice(), [Effect::Switch(id)] if id == "local:explicit")
        );
    }

    #[test]
    fn literal_splitting() {
        assert_eq!(
            split(r#"test --case 'a b' --profile "c d" a\ b '' "$HOME" \;"#).unwrap(),
            [
                "test",
                "--case",
                "a b",
                "--profile",
                "c d",
                "a b",
                "",
                "$HOME",
                ";"
            ]
        );
        assert_eq!(split(r#"'a\b' "a\"b""#).unwrap(), [r"a\b", "a\"b"]);
        assert!(split("test 'unfinished").unwrap_err().contains("quote"));
        assert!(split(r"test \").is_err());
        assert_eq!(split(r#""a\q""#).unwrap(), [r"a\q"]);
    }
    #[test]
    fn fetched_root_assets_with_no_local_undo_require_exact_yes() {
        struct Directory(std::path::PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let scratch = std::env::var_os("CARGO_TARGET_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let root = scratch.join(format!("cpf-confirm-{:032x}", u128::from_le_bytes(random)));
        std::fs::create_dir_all(root.join(".cpforge")).unwrap();
        let root = crate::storage::paths::plain(&std::fs::canonicalize(root).unwrap());
        let _directory = Directory(root.clone());
        std::fs::write(root.join("cpforge.toml"), "schema=1\n").unwrap();
        std::fs::write(
            root.join(".cpforge/layout.toml"),
            "schema=1\nlayout='site'\n",
        )
        .unwrap();
        for (url, asset) in [
            ("https://judge.yosupo.jp/problem/aplusb", "checker.cpp"),
            ("https://oj.uz/problem/view/IOI18_doll", "attachments.zip"),
        ] {
            let crate::sites::Resolved::Problem(problem) = crate::sites::resolve(url).unwrap()
            else {
                panic!("problem URL");
            };
            let dir = crate::workspace::layout::problem_dir(
                &root,
                crate::workspace::layout::Layout::Site,
                &crate::names::ProblemIdentity::parse(&problem.identity.to_string()).unwrap(),
            );
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("problem.toml"),
                format!("schema=1\n[problem]\nid='{}'\n", problem.identity),
            )
            .unwrap();
            let mut state = State::new(true);
            state.palette.cwd = Some(root.clone());
            let input = format!("fetch {url}");
            execute(&mut state, prepare(&input).unwrap());
            assert_eq!(
                state.flows.archive.as_ref().unwrap().class,
                super::super::confirmation::Class::Recoverable
            );
            super::super::confirmation::cancel(&mut state);
            execute(&mut state, prepare(&input).unwrap());
            std::fs::write(dir.join(asset), b"previous download").unwrap();
            assert!(press(&mut state, KeyCode::Enter).is_empty());
            assert!(state.note.contains("plan again"));
            assert!(!state.palette.running && state.flows.archive.is_none());
            execute(&mut state, prepare(&input).unwrap());
            let review = state.flows.archive.as_ref().unwrap();
            assert_eq!(
                review.class,
                super::super::confirmation::Class::Unrecoverable
            );
            assert!(!review.enabled());
            assert!(review.lines.iter().any(|line| line.contains(asset)));
            super::super::confirmation::cancel(&mut state);
            assert_eq!(
                std::fs::read(dir.join(asset)).unwrap(),
                b"previous download"
            );
            execute(&mut state, prepare(&input).unwrap());
            std::fs::write(
                root.join(".cpforge/layout.toml"),
                "schema=1\nlayout='flat'\n",
            )
            .unwrap();
            for c in "yes".chars() {
                press(&mut state, KeyCode::Char(c));
            }
            assert!(press(&mut state, KeyCode::Enter).is_empty());
            assert!(state.note.contains("plan again"));
            std::fs::write(
                root.join(".cpforge/layout.toml"),
                "schema=1\nlayout='site'\n",
            )
            .unwrap();
        }
    }
    #[test]
    fn command_classification_covers_the_clap_registry_and_mutation_variants() {
        use super::super::confirmation::Class::{
            Instant as I, Recoverable as R, Unrecoverable as U,
        };
        let cases = [
            ("fetch https://cses.fi/problemset/task/1", R),
            ("fetch --history", I),
            ("listen", I),
            ("contests atcoder --json", I),
            ("tabs", I),
            ("tag . dp", I),
            ("untag . dp", I),
            ("mark . solved", I),
            ("notes .", I),
            ("ls", I),
            ("search dp", I),
            ("stress", I),
            ("stress ls", I),
            ("interactor-test", I),
            ("submit-prep", I),
            ("submit --source-copy", I),
            ("archive .", I),
            ("archive . --apply", R),
            ("archive . --cleanup delete --apply", R),
            ("archive --resume --apply", R),
            (
                "archive --close 20261123101500123-0123456789abcdef --apply",
                R,
            ),
            ("quarantine ls", I),
            ("quarantine purge", I),
            ("quarantine purge --apply", U),
            ("restore p-0123456789abcdef", R),
            ("config paths", I),
            ("cache clear", R),
            ("prune", U),
            ("completions bash", I),
            ("doctor", I),
            ("cmd custom", I),
            ("build", I),
            ("run", I),
            ("debug", I),
            ("test", I),
            ("test add --input input", I),
            ("test register tests/input", I),
            ("test enable sample-1", I),
            ("test disable sample-1", I),
            ("test ls", I),
            ("status", I),
            ("adopt main.cpp", I),
            ("ignore '*.tmp'", I),
            ("fsck", I),
            ("fsck --apply", U),
            ("clean", I),
            ("clean --apply", U),
            ("gitignore", I),
            ("gitignore --write", U),
            ("current", I),
            ("switch local:p", I),
            ("edit", I),
            ("add local", I),
            ("layout", I),
            ("layout flat", I),
            ("layout site --apply", R),
            ("init", I),
        ];
        let mut seen = std::collections::BTreeSet::new();
        for (input, expected) in cases {
            let prepared = prepare(input).unwrap_or_else(|error| panic!("{input}: {error}"));
            assert_eq!(prepared.confirm, expected, "{input}");
            let matches = tree()
                .try_get_matches_from(
                    std::iter::once("cpf".to_owned()).chain(split(input).unwrap()),
                )
                .unwrap();
            seen.insert(matches.subcommand_name().unwrap().to_owned());
            let mut state = State::new(true);
            let effects = execute(&mut state, prepared);
            assert_eq!(
                state.flows.archive.is_some() || state.palette.pending.is_some(),
                expected != I,
                "{input}"
            );
            if expected != I {
                assert!(
                    effects
                        .iter()
                        .all(|e| matches!(e, Effect::Palette(Work { plan: true, .. }))),
                    "{input}"
                );
            }
        }
        for command in tree()
            .get_subcommands()
            .filter(|command| !matches!(command.get_name(), "ui" | "help"))
        {
            assert!(
                seen.contains(command.get_name()),
                "{} needs classification coverage",
                command.get_name()
            );
        }
    }
    #[test]
    fn archive_review_binds_targets_after_options_and_preserves_output_mode() {
        let fixtures: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../report/wire/fixtures/archive_plan_documents.json"
        ))
        .unwrap();
        for json in [false, true] {
            let mut state = State::new(true);
            let input = format!(
                "archive --cleanup keep local:p --apply{}",
                if json { " --json" } else { "" }
            );
            execute(&mut state, prepare(&input).unwrap());
            let epoch = state.palette.epoch;
            loaded(
                &mut state,
                Loaded {
                    epoch,
                    plan: true,
                    result: Ok(Box::new(Captured {
                        code: Some(0),
                        stdout: serde_json::to_vec(&fixtures[0]).unwrap(),
                        ..Captured::default()
                    })),
                },
            );
            let super::super::confirmation::Pending::Palette(prepared) =
                &state.flows.archive.as_ref().unwrap().pending
            else {
                panic!("palette review");
            };
            assert_eq!(prepared.argv.iter().any(|arg| arg == "--json"), json);
            assert_eq!(
                target(&prepared.argv).unwrap(),
                Some(Some("local:p".into()))
            );
            assert!(prepared.argv.iter().any(|arg| arg == "--plan"));
        }
    }
    #[test]
    fn malformed_or_explicitly_stale_archive_plans_never_enable_apply() {
        for input in [
            "archive local:p --apply".to_owned(),
            format!("archive local:p --apply --plan {}", "a".repeat(64)),
        ] {
            let mut state = State::new(true);
            execute(&mut state, prepare(&input).unwrap());
            let epoch = state.palette.epoch;
            let stdout = if input.contains("--plan") {
                let fixtures: serde_json::Value = serde_json::from_slice(include_bytes!(
                    "../report/wire/fixtures/archive_plan_documents.json"
                ))
                .unwrap();
                serde_json::to_vec(&fixtures[0]).unwrap()
            } else {
                b"invalid plan".to_vec()
            };
            assert!(
                loaded(
                    &mut state,
                    Loaded {
                        epoch,
                        plan: true,
                        result: Ok(Box::new(Captured {
                            stdout,
                            code: Some(0),
                            ..Captured::default()
                        }))
                    }
                )
                .is_empty()
            );
            assert!(state.flows.archive.is_none());
            assert!(state.note.contains("Plan again"));
        }
    }
    #[test]
    fn jobs_modes_recursive_ui_and_destructive_plans() {
        assert!(prepare("ui").is_err());
        let console = prepare("run --color always").unwrap();
        assert!(console.console && !console.job);
        assert_eq!(console.argv, ["run", "--color", "always"]);
        assert!(prepare("test --json").is_err());
        assert!(prepare("test --events=output").is_err());
        assert!(prepare("test").unwrap().argv.contains(&"--events".into()));
        for input in [
            "archive . --apply",
            "clean --apply",
            "quarantine purge --apply",
        ] {
            let prepared = prepare(input).unwrap();
            assert!(prepared.destructive);
            assert!(!prepared.plan.unwrap().iter().any(|s| s == "--apply"));
        }
        let prepared = prepare("test --").unwrap();
        assert_eq!(prepared.argv, ["test", "--events", "--"]);
        let prepared = prepare(&format!("archive . --apply --plan {}", "a".repeat(64))).unwrap();
        assert_eq!(prepared.plan.unwrap(), ["archive", ".", "--json"]);
        assert!(!prepare("archive .").unwrap().destructive);
        assert!(!prepare("clean").unwrap().destructive);
        for input in ["prune", "cache clear"] {
            let p = prepare(input).unwrap();
            assert!(p.destructive && p.plan.is_none());
        }
    }
    #[test]
    fn console_runs_suspend_without_events_and_refuse_overlapping_jobs() {
        for (active, busy) in [(false, false), (true, false), (false, true)] {
            let mut state = State::new(true);
            state.screen = Screen::Problem;
            state.active = active;
            state.busy = busy;
            open(&mut state);
            state.palette.input = "--problem local:p run --color always".into();
            let effects = press(&mut state, KeyCode::Enter);
            if active || busy {
                assert!(effects.is_empty());
                assert!(state.note.contains("already running"));
            } else {
                assert!(
                    matches!(effects.as_slice(), [Effect::Suspend(Foreground::Console(request))]
                    if request.args == ["--problem", "local:p", "run", "--color", "always"].map(OsString::from))
                );
                assert!(state.busy && !state.active && !state.palette.running);
                assert_eq!(state.screen, Screen::Problem);
                let effects = super::super::state::update(
                    &mut state,
                    super::super::state::Msg::Returned {
                        result: Ok(()),
                        note: "Console run returned; reloading status...",
                    },
                );
                assert!(!state.busy && state.dirty);
                assert!(
                    effects
                        .iter()
                        .any(|effect| matches!(effect, Effect::LoadWorkspace))
                );
            }
        }
    }
    #[test]
    fn confirmation_waits_for_plan_and_exact_yes_then_checks_again() {
        let mut state = State::new(true);
        open(&mut state);
        state.palette.input = "clean --apply".into();
        assert!(matches!(
            press(&mut state, KeyCode::Enter).as_slice(),
            [Effect::Palette(Work { plan: true, .. })]
        ));
        assert!(state.flows.archive.is_none());
        let complete = |state: &mut State, bytes: &[u8]| {
            let epoch = state.palette.epoch;
            loaded(
                state,
                Loaded {
                    epoch,
                    plan: true,
                    result: Ok(Box::new(Captured {
                        code: Some(0),
                        stdout: bytes.into(),
                        ..Captured::default()
                    })),
                },
            )
        };
        complete(&mut state, b"remove .cpforge/runs/job\n");
        assert!(state.flows.archive.is_some());
        for c in "YES".chars() {
            press(&mut state, KeyCode::Char(c));
        }
        assert!(!state.flows.archive.as_ref().unwrap().enabled());
        for _ in 0..3 {
            press(&mut state, KeyCode::Backspace);
        }
        for c in "yes".chars() {
            press(&mut state, KeyCode::Char(c));
        }
        assert!(matches!(
            press(&mut state, KeyCode::Enter).as_slice(),
            [Effect::Palette(Work { plan: true, .. })]
        ));
        assert!(matches!(
            complete(&mut state, b"remove .cpforge/runs/job\n").as_slice(),
            [Effect::Palette(Work { plan: false, .. })]
        ));
    }
    #[test]
    fn changed_plan_refuses_apply() {
        let mut state = State::new(true);
        execute(&mut state, prepare("clean --apply").unwrap());
        let epoch = state.palette.epoch;
        loaded(
            &mut state,
            Loaded {
                epoch,
                plan: true,
                result: Ok(Box::new(Captured {
                    code: Some(0),
                    stdout: b"old plan".into(),
                    ..Captured::default()
                })),
            },
        );
        for c in "yes".chars() {
            press(&mut state, KeyCode::Char(c));
        }
        press(&mut state, KeyCode::Enter);
        let epoch = state.palette.epoch;
        assert!(
            loaded(
                &mut state,
                Loaded {
                    epoch,
                    plan: true,
                    result: Ok(Box::new(Captured {
                        code: Some(0),
                        stdout: b"new plan".into(),
                        ..Captured::default()
                    }))
                }
            )
            .is_empty()
        );
        assert!(state.note.contains("Plan changed"));
        assert!(!state.palette.running);
    }
    #[test]
    fn archive_resume_reviews_partial_previews_and_checks_omitted_submissions_again() {
        const TXN: &str = "20261123101500123-0123456789abcdef";
        for (keep, stale) in [(true, false), (false, false), (false, true)] {
            let dir = completion_support::workspace();
            let transaction = format!(".cpforge/archive/{TXN}");
            completion_support::write(
                &dir.0,
                &format!("{transaction}/journal.toml"),
                &format!(
                    "schema=1\nkind='problem'\ntxn='{TXN}'\nphase='retired'\nidentity='local:alpha'\ndir='alpha'\nsnapshot='p-20261123T101500000Z-0123456789abcdef'\nsnapshot_path='{}'\nmanifest_sha256='{}'\ncleanup='quarantine'\nsource_object='unix:1:2'\nclear_selection=false\n",
                    dir.path("snapshot").display(),
                    "a".repeat(64)
                ),
            );
            let inventory = serde_json::json!({
                "schema": 1, "document": "archive_plan_inventory", "platform": "unix",
                "entries": [{"tree":"submit", "kind":"file", "path":"version/source.cpp", "decision": if keep { "keep" } else { "omit" }}]
            });
            completion_support::write(
                &dir.0,
                &format!("{transaction}/plan.json"),
                &inventory.to_string(),
            );
            let source = format!("{transaction}/submit/version/source.cpp");
            completion_support::write(&dir.0, &source, "saved submission");
            completion_support::write(&dir.0, ".cpforge/staging/review-leftover/input", "preserve");
            let mut state = State::new(true);
            state.palette.cwd = Some(dir.0.clone());
            let prepared = prepare(&format!("archive --resume {TXN} --apply")).unwrap();
            assert!(!prepared.argv.iter().any(|arg| arg == "--json"));
            assert!(
                prepared
                    .plan
                    .as_ref()
                    .unwrap()
                    .iter()
                    .any(|arg| arg == "--json")
            );
            execute(&mut state, prepared);
            let complete = |state: &mut State| {
                let epoch = state.palette.epoch;
                loaded(
                    state,
                    Loaded {
                        epoch,
                        plan: true,
                        result: Ok(Box::new(Captured {
                            code: Some(9),
                            stdout: serde_json::to_vec(&serde_json::json!({
                                "schema": 1, "document": "archive", "platform": "unix",
                                "resumed": [{"problem": "local:alpha", "txn": TXN,
                                    "cleanup": {"state": "incomplete", "unsettled": []}}]
                            }))
                            .unwrap(),
                            ..Captured::default()
                        })),
                    },
                )
            };
            complete(&mut state);
            let confirm = state.flows.archive.as_ref().unwrap();
            assert!(confirm.title.contains(TXN));
            assert_eq!(
                confirm.class == super::super::confirmation::Class::Unrecoverable,
                !keep
            );
            if !keep {
                assert!(confirm.lines.iter().any(|line| line.contains(&source)));
                for c in "yes".chars() {
                    press(&mut state, KeyCode::Char(c));
                }
            }
            if stale {
                std::fs::rename(dir.path(&source), dir.path(format!("{source}.moved"))).unwrap();
                assert!(press(&mut state, KeyCode::Enter).is_empty());
                assert!(state.note.contains("plan again"));
                assert!(!state.palette.running);
            } else {
                assert!(matches!(
                    press(&mut state, KeyCode::Enter).as_slice(),
                    [Effect::Palette(Work { plan: true, .. })]
                ));
                assert!(matches!(
                    complete(&mut state).as_slice(),
                    [Effect::Palette(Work { plan: false, .. })]
                ));
                assert_eq!(
                    std::fs::read(dir.path(&source)).unwrap(),
                    b"saved submission"
                );
            }
            assert_eq!(
                std::fs::read(dir.path(".cpforge/staging/review-leftover/input")).unwrap(),
                b"preserve"
            );
        }
    }
    #[test]
    fn archive_resume_json_is_plain_in_review_and_keeps_json_for_execution() {
        let fixtures: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../report/wire/fixtures/archive_documents.json"
        ))
        .unwrap();
        let mut state = State::new(true);
        execute(
            &mut state,
            prepare("archive --resume --apply --json").unwrap(),
        );
        let epoch = state.palette.epoch;
        loaded(
            &mut state,
            Loaded {
                epoch,
                plan: true,
                result: Ok(Box::new(Captured {
                    code: Some(9),
                    stdout: serde_json::to_vec(&fixtures[1]).unwrap(),
                    stderr: b"Pending cleanup\n".to_vec(),
                    ..Captured::default()
                })),
            },
        );
        let confirm = state.flows.archive.as_ref().unwrap();
        assert!(confirm.lines.iter().any(|line| line == "Problem: local:p"));
        assert!(
            confirm
                .lines
                .iter()
                .any(|line| line.starts_with("Continue cleanup in .cpforge/archive/"))
        );
        assert!(
            confirm
                .lines
                .iter()
                .any(|line| line == "Pending other.txt: replaced")
        );
        assert!(confirm.lines.iter().any(|line| line == "Pending cleanup"));
        assert!(
            confirm
                .lines
                .iter()
                .all(|line| !line.contains("\"document\""))
        );
        let super::super::confirmation::Pending::Palette(prepared) = &confirm.pending else {
            panic!("palette review")
        };
        assert!(prepared.argv.iter().any(|arg| arg == "--json"));
    }
    #[test]
    fn finished_commands_reload_the_workspace_and_plans_do_not() {
        for (plan, reloads) in [(false, true), (true, false)] {
            let mut state = State::new(true);
            open(&mut state);
            state.palette.input = "mark 1-a solved".into();
            press(&mut state, KeyCode::Enter);
            let epoch = state.palette.epoch;
            let effects = loaded(
                &mut state,
                Loaded {
                    epoch,
                    plan,
                    result: Ok(Box::new(Captured {
                        code: Some(0),
                        ..Captured::default()
                    })),
                },
            );
            assert_eq!(
                effects.iter().any(|e| matches!(e, Effect::LoadWorkspace)),
                reloads,
                "plan={plan}"
            );
        }
    }
    #[test]
    fn failed_plan_cannot_be_confirmed_and_cache_clear_is_recoverable() {
        let mut state = State::new(true);
        execute(&mut state, prepare("clean --apply").unwrap());
        let epoch = state.palette.epoch;
        loaded(
            &mut state,
            Loaded {
                epoch,
                plan: true,
                result: Ok(Box::new(Captured {
                    code: Some(8),
                    ..Captured::default()
                })),
            },
        );
        assert!(state.flows.archive.is_none());
        assert!(state.palette.pending.is_none());
        assert!(state.note.contains("Plan failed"));
        execute(&mut state, prepare("cache clear").unwrap());
        assert!(state.flows.archive.as_ref().unwrap().enabled());
        assert!(matches!(
            press(&mut state, KeyCode::Enter).as_slice(),
            [Effect::Palette(Work { plan: false, .. })]
        ));
    }
    #[test]
    fn command_history_is_bounded_and_result_escape_returns_to_origin() {
        let mut state = State::new(true);
        state.screen = Screen::History;
        for n in 0..55 {
            open(&mut state);
            state.palette.input = format!("unknown-{n}");
            press(&mut state, KeyCode::Enter);
        }
        assert_eq!(state.palette.history.len(), 50);
        assert_eq!(state.palette.history.front().unwrap(), "unknown-5");
        open(&mut state);
        key(
            &mut state,
            KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL),
        );
        assert_eq!(state.palette.input, "unknown-54");
        press(&mut state, KeyCode::Esc);
        for _ in 0..2 {
            open(&mut state);
            state.palette.input = "ls".into();
            assert!(matches!(
                press(&mut state, KeyCode::Enter).as_slice(),
                [Effect::Palette(_)]
            ));
            state.palette.running = false;
        }
        press(&mut state, KeyCode::Esc);
        assert_eq!(state.screen, Screen::History);
    }
    #[test]
    fn global_dispatch_respects_text_focus_and_job_admission() {
        use super::super::state::{self, Msg};
        let mut state = State::new(true);
        for screen in [
            Screen::Workspace,
            Screen::Problem,
            Screen::Live,
            Screen::History,
            Screen::Comparison,
            Screen::PaletteResult,
        ] {
            state.screen = screen;
            state::update(
                &mut state,
                Msg::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)),
            );
            assert!(state.palette.open);
            press(&mut state, KeyCode::Esc);
            assert!(state.palette.open);
            press(&mut state, KeyCode::Esc);
        }
        state.screen = Screen::Workspace;
        state.filtering = true;
        state::update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
        );
        assert!(!state.palette.open);
        assert_eq!(state.filter, ":");
        state.filtering = false;
        open(&mut state);
        state.palette.input = "build".into();
        state.active = true;
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        assert!(state.note.contains("already running"));
        state.active = false;
        open(&mut state);
        state.palette.input = "test\u{2003}--cas".into();
        refresh(&mut state);
        press(&mut state, KeyCode::Tab);
        assert!(state.palette.input.ends_with("--case "));
    }
    #[test]
    fn captured_pipes_keep_independent_one_mib_prefixes() {
        let mut result = Captured::default();
        result.retain(true, b"first");
        result.retain(false, b"error");
        let excess = vec![b'x'; 1024 * 1024 + 7];
        result.retain(true, &excess);
        result.retain(false, &excess);
        result.retain(true, b"discarded");
        assert_eq!(result.stdout.len(), 1024 * 1024);
        assert_eq!(result.stderr.len(), 1024 * 1024);
        assert!(result.stdout_truncated && result.stderr_truncated);
        assert!(result.stdout.starts_with(b"first") && result.stderr.starts_with(b"error"));
    }
    #[test]
    fn exact_argv_and_output_can_be_reviewed_without_unbounded_line_allocation() {
        let mut palette = Palette {
            config: Some("settings file.toml".into()),
            ..Palette::default()
        };
        let prepared = prepare("prune").unwrap();
        let argv = exact_argv(&palette, &prepared);
        assert!(
            argv.contains("--color")
                && argv.contains("never")
                && argv.contains("settings file.toml")
        );
        assert!(
            argv_lines(&palette, &prepared, 20)
                .iter()
                .all(|line| line.width() <= 18)
        );
        palette.result = Some(Box::new(Captured {
            stdout: vec![b'\n'; 1024 * 1024],
            ..Captured::default()
        }));
        assert_eq!(result_len(&palette), 1024 * 1024 + 5);
        assert_eq!(result_lines(&palette).skip(1024 * 1024).take(3).count(), 3);
    }
    #[test]
    fn renders_overlay_and_bounded_escaped_results_at_supported_sizes() {
        for (w, h) in [(80, 24), (100, 30), (160, 48)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            let mut state = State::new(true);
            open(&mut state);
            state.palette.result = Some(Box::new(Captured {
                stdout: b"ok\x1b\xff".to_vec(),
                stderr: b"failed".to_vec(),
                code: Some(8),
                ..Captured::default()
            }));
            terminal
                .draw(|frame| {
                    result_view(
                        &state.palette,
                        frame,
                        frame.area(),
                        Theme::new(true),
                        &Default::default(),
                    );
                    overlay(
                        &state,
                        frame,
                        frame.area(),
                        Theme::new(true),
                        &Default::default(),
                        None,
                    );
                })
                .unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect::<String>();
            assert!(text.contains("Command palette"));
            assert!(text.contains(r"\x1B\xFF"));
        }
    }

    #[test]
    fn command_result_renders_exit_status_without_rust_values() {
        for (code, expected) in [
            (Some(8), "cpf exited with code 8"),
            (None, "cpf was terminated"),
        ] {
            let palette = Palette {
                result: Some(Box::new(Captured {
                    code,
                    ..Captured::default()
                })),
                ..Palette::default()
            };
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
            terminal
                .draw(|frame| {
                    result_view(
                        &palette,
                        frame,
                        frame.area(),
                        Theme::new(true),
                        &Default::default(),
                    )
                })
                .unwrap();
            let text = super::super::test_support::buffer_text(terminal.backend().buffer());
            assert!(text.contains(expected), "{text}");
            for forbidden in ["Some(", "None", "{ "] {
                assert!(!text.contains(forbidden), "{text}");
            }
        }
    }
    #[test]
    fn tolerant_cursor_retains_raw_offsets_and_quote_state() {
        for (input, words, word, start, quote, escape) in [
            (
                "switch 'Theatre Sq",
                vec!["switch"],
                "Theatre Sq",
                7,
                Some('\''),
                false,
            ),
            (
                "switch \"Theatre Sq",
                vec!["switch"],
                "Theatre Sq",
                7,
                Some('"'),
                false,
            ),
            (
                r"switch Theatre\ Sq",
                vec!["switch"],
                "Theatre Sq",
                7,
                None,
                false,
            ),
            (r"switch Theatre\", vec!["switch"], "Theatre", 7, None, true),
            (
                "test --profile=de",
                vec!["test"],
                "--profile=de",
                5,
                None,
                false,
            ),
            ("switch -- 1", vec!["switch", "--"], "1", 10, None, false),
            ("switch 'é x' ", vec!["switch", "é x"], "", 14, None, false),
        ] {
            let current = cursor(input);
            assert_eq!(current.words, words, "{input}");
            assert_eq!(
                (
                    current.word.as_str(),
                    current.start,
                    current.quote,
                    current.escape
                ),
                (word, start, quote, escape),
                "{input}"
            );
        }
    }

    #[test]
    fn fuzzy_values_match_titles_and_keep_insertion_ids() {
        let dir = completion_support::workspace();
        for (id, title) in [
            ("1-a", "Theatre Square"),
            ("1-b", "Spreadsheets"),
            ("1-c", "Ancient Berland Circus"),
            ("10-a", "Power"),
        ] {
            completion_support::write(
                &dir.0,
                &format!("problems/codeforces-{id}/problem.toml"),
                &format!(
                    "schema=1\n[problem]\nid='codeforces:{id}'\ntitle='{title}'\nstatus='solving'\n"
                ),
            );
        }
        let choices = complete_at("switch 1", Some(&dir.0));
        for id in ["1-a", "1-b", "1-c"] {
            // Codeforces' key includes the site prefix; native ids remain
            // available through their full identity as in the shell.
            assert!(
                choices.iter().any(|choice| choice.word.ends_with(id)),
                "{id}: {choices:?}"
            );
        }
        let choices = complete_at("switch thsq", Some(&dir.0));
        let choice = choices
            .iter()
            .find(|choice| choice.word.ends_with("1-a"))
            .unwrap();
        assert!(choice.label.contains("Theatre Square") && choice.help.contains("solving"));
        assert!(!choice.indices.is_empty());
        assert_eq!(choice.argument, "<problem>");
        // The full spelling is not a row of its own: it finds the problem's
        // one row, where it is listed and highlighted in the label.
        let canonical = complete_at("switch codeforces:1-a", Some(&dir.0))
            .into_iter()
            .next()
            .unwrap();
        assert!(canonical.word.ends_with("1-a"), "{}", canonical.word);
        assert!(
            canonical.label.contains("codeforces:1-a"),
            "{}",
            canonical.label
        );
        let highlighted = canonical
            .label
            .chars()
            .enumerate()
            .filter(|(index, _)| canonical.indices.contains(index))
            .map(|(_, ch)| ch)
            .collect::<String>();
        assert_eq!(highlighted, "codeforces:1-a");
        assert!(
            complete_at("switch -- 1", Some(&dir.0))
                .iter()
                .any(|choice| choice.word.ends_with("1-a"))
        );
        assert!(
            !complete_at("switch -- --", Some(&dir.0))
                .iter()
                .any(|choice| choice.word == "--help")
        );
        assert!(
            complete_at("switch 'thsq", Some(&dir.0))
                .iter()
                .any(|choice| choice.word.ends_with("1-a"))
        );
        assert!(
            complete_at(r"switch thsq\", Some(&dir.0))
                .iter()
                .any(|choice| choice.word.ends_with("1-a"))
        );
    }

    #[test]
    fn fuzzy_ranking_commands_aliases_flags_and_values() {
        assert!(complete("tst").iter().any(|choice| choice.word == "test"));
        assert!(
            complete("sbmt")
                .iter()
                .any(|choice| choice.word == "submit")
        );
        assert!(
            complete("test --cs")
                .iter()
                .any(|choice| choice.word == "--case")
        );
        assert!(
            complete("restore --as")
                .iter()
                .any(|choice| choice.word == "--as")
        );
        let tree = tree();
        let restore = subcommand(&tree, "restore").unwrap();
        assert_eq!(option(restore, "--as").unwrap().get_id(), "into");
        let ranked = rank(
            ["deep", "dp", "dynamic programming"]
                .into_iter()
                .map(|word| Completion::new(word.into(), String::new(), 0))
                .collect(),
            "dp",
        );
        assert_eq!(ranked[0].word, "dp");
        assert_eq!(ranked[0].indices, [0, 1]);
        assert!(
            complete("--color au")
                .iter()
                .any(|choice| choice.word == "auto")
        );
        assert!(
            complete("test --debug")
                .iter()
                .any(|choice| choice.word == "--debug")
        );
        assert!(complete("test --debug=t").is_empty());
        let values = complete("--color=au");
        assert_eq!(values[0].word, "--color=auto");
        assert_eq!(values[0].argument, "--color <color>");
    }

    #[test]
    fn tab_uses_raw_word_boundaries_and_quotes_literal_values() {
        let mut state = State::new(true);
        for prefix in [
            "test --profile 'a",
            "test --profile a\\ b",
            "test --profile a\\",
        ] {
            open(&mut state);
            state.palette.input = prefix.into();
            state.palette.choices = vec![Completion::new(
                "a b'c\\d".into(),
                String::new(),
                cursor(prefix).start,
            )];
            press(&mut state, KeyCode::Tab);
            assert_eq!(
                split(&state.palette.input).unwrap(),
                ["test", "--profile", "a b'c\\d"]
            );
            assert!(state.palette.input.ends_with(' '));
        }
        open(&mut state);
        state.palette.input = "--color=au".into();
        refresh(&mut state);
        press(&mut state, KeyCode::Tab);
        assert_eq!(state.palette.input, "--color=auto ");
        for word in ["", "a b", "a'b", "a\\b", "$HOME", "é space", "a\nb"] {
            assert_eq!(split(&quote(word)).unwrap(), [word]);
        }
    }

    #[test]
    fn enter_never_accepts_highlighted_suggestion_and_escape_closes_in_stages() {
        let mut state = State::new(true);
        open(&mut state);
        state.palette.input = "swi".into();
        refresh(&mut state);
        assert_eq!(state.palette.choices[0].word, "switch");
        assert!(state.palette.choices[0].action.is_none());
        assert!(press(&mut state, KeyCode::Tab).is_empty());
        assert_eq!(state.palette.input, "switch ");
        state.palette.input = "stat".into();
        refresh(&mut state);
        assert!(
            state
                .palette
                .choices
                .iter()
                .any(|choice| choice.word == "status")
        );
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        assert!(state.note.contains("unrecognized subcommand") && state.palette.open);
        assert_eq!(state.palette.input, "stat");
        press(&mut state, KeyCode::Esc);
        assert!(state.palette.open && state.palette.suggestions_closed);
        press(&mut state, KeyCode::Esc);
        assert!(!state.palette.open);
        open(&mut state);
        state.palette.input = "switch local:typed".into();
        state.palette.choices = vec![Completion::new("local:other".into(), String::new(), 7)];
        assert!(
            matches!(press(&mut state, KeyCode::Enter).as_slice(), [Effect::Switch(id)] if id == "local:typed")
        );
    }

    #[test]
    fn preview_resolves_targets_and_reports_live_errors_without_effects() {
        let dir = completion_support::workspace();
        let mut state = State::new(true);
        state.palette.cwd = Some(dir.0.clone());
        state.workspace_selection = Some("local:alpha".into());
        open(&mut state);
        for (input, expected) in [
            ("switch alpha", "Runs: cpf switch local:alpha"),
            (
                "test --case sample-1",
                "--problem local:alpha test --case sample-1 --events",
            ),
            ("switch unknown", "Unknown problem: unknown"),
            ("status round", "Runs: cpf status round"),
            ("status contest:round", "Runs: cpf status contest:round"),
            ("tag contest:round dp", "Runs: cpf tag contest:round dp"),
            ("tag contest:absent dp", "no contest"),
            ("tabs add round", "Runs: cpf tabs add contest:round"),
            ("switch contest:round", "invalid problem reference"),
            ("nonesuch", "unrecognized subcommand"),
            ("mark", "required arguments"),
            ("switch 'alpha", "Unterminated quote"),
        ] {
            state.palette.input = input.into();
            let line = preview(&state).unwrap_or_else(|error| error);
            assert!(line.contains(expected), "{input}: {line}");
            assert!(state.palette.pending.is_none() && !state.palette.running && !state.busy);
        }
        assert!(!dir.path(".cpforge/lock").exists());
    }

    #[test]
    fn preview_preserves_ambiguous_problem_diagnostics() {
        let dir = completion_support::workspace();
        for site in ["cses", "qoj"] {
            completion_support::write(
                &dir.0,
                &format!("problems/{site}-1068/problem.toml"),
                &format!("schema=1\n[problem]\nid='{site}:1068'\n"),
            );
        }
        let mut state = State::new(true);
        state.palette.cwd = Some(dir.0.clone());
        open(&mut state);
        state.palette.input = "switch 1068".into();
        let error = preview(&state).unwrap_err();
        assert!(
            error.contains("cses:1068") && error.contains("qoj:1068"),
            "{error}"
        );
        assert!(error.contains("use one of these identities"), "{error}");
        state.problems = vec![doc::Problem {
            id: "cses:1068".into(),
            name: "1068".into(),
            ..Default::default()
        }];
        assert!(execute(&mut state, prepare("archive 1068 --apply").unwrap()).is_empty());
        assert!(state.note.contains("use one of these identities"));
        assert!(state.palette.pending.is_none() && state.flows.archive.is_none());
    }

    #[test]
    fn execution_captures_contest_member_aliases_and_preserves_new_fetch_urls() {
        let dir = completion_support::workspace();
        let mut state = State::new(true);
        state.palette.cwd = Some(dir.0.clone());
        let effects = execute(&mut state, prepare("archive round/A --apply").unwrap());
        let [Effect::Palette(work)] = effects.as_slice() else {
            panic!("expected archive plan: {}", state.note);
        };
        assert!(work.plan);
        assert_eq!(
            target(&work.argv).unwrap(),
            Some(Some("atcoder:abc300_a".into()))
        );
        assert_eq!(
            target(&state.palette.pending.take().unwrap().argv).unwrap(),
            Some(Some("atcoder:abc300_a".into()))
        );
        state.palette.running = false;
        let url = "https://cses.fi/problemset/task/9999";
        assert!(execute(&mut state, prepare(&format!("fetch {url}")).unwrap()).is_empty());
        let super::super::confirmation::Pending::Palette(prepared) =
            &state.flows.archive.as_ref().unwrap().pending
        else {
            panic!("expected fetch confirmation");
        };
        assert_eq!(target(&prepared.argv).unwrap(), Some(Some(url.into())));
    }

    #[test]
    fn ui_actions_use_menu_descriptors_keys_availability_and_captured_targets() {
        let mut state = State::new(true);
        state.problems = vec![doc::Problem {
            id: "local:alpha".into(),
            name: "alpha".into(),
            ..Default::default()
        }];
        state.selected = 1;
        open(&mut state);
        state.palette.input = "Set problem status".into();
        refresh(&mut state);
        let choice = state
            .palette
            .choices
            .iter()
            .find(|choice| {
                choice
                    .action
                    .as_ref()
                    .is_some_and(|entry| entry.descriptor.action == Action::SetStatus)
            })
            .unwrap();
        assert!(choice.label.contains("picker"));
        state.palette.selected = state
            .palette
            .choices
            .iter()
            .position(|choice| {
                choice
                    .action
                    .as_ref()
                    .is_some_and(|entry| entry.descriptor.action == Action::SetStatus)
            })
            .unwrap();
        let effects = press(&mut state, KeyCode::Tab);
        assert!(
            !state.palette.open && state.picker.is_some(),
            "{effects:?}: {}",
            state.note
        );
        assert_eq!(
            state.picker.as_ref().unwrap().target.problem.as_deref(),
            Some("local:alpha")
        );
        state.picker = None;
        state.problems.clear();
        open(&mut state);
        state.palette.input = "Set problem status".into();
        refresh(&mut state);
        let choice = state
            .palette
            .choices
            .iter()
            .find(|choice| {
                choice
                    .action
                    .as_ref()
                    .is_some_and(|entry| entry.descriptor.action == Action::SetStatus)
            })
            .unwrap();
        assert!(choice.action.as_ref().unwrap().availability.is_err());
        assert!(choice.help.contains("No problem selected"));
        state.palette.selected = state
            .palette
            .choices
            .iter()
            .position(|choice| choice.action.is_some())
            .unwrap();
        assert!(press(&mut state, KeyCode::Tab).is_empty());
        assert!(state.palette.open);
    }
    #[test]
    fn each_problem_is_offered_once_by_its_shortest_spelling() {
        let dir = completion_support::workspace();
        let choices = suggestions("switch ", Some(&dir.0), None);
        let words: Vec<&str> = choices.iter().map(|choice| choice.word.as_str()).collect();
        assert!(words.contains(&"alpha"), "{words:?}");
        assert!(words.contains(&"atcoder-abc300_a"), "{words:?}");
        for spelling in ["local:alpha", "atcoder:abc300_a", "round/A"] {
            assert!(!words.contains(&spelling), "{spelling}: {words:?}");
        }
        // The other spellings stay in the label, so typing them still finds the row.
        let row = choices
            .iter()
            .find(|choice| choice.word == "atcoder-abc300_a")
            .unwrap();
        assert!(row.label.contains("atcoder:abc300_a"), "{}", row.label);
        assert!(row.label.contains("round/A"), "{}", row.label);
        assert_eq!(
            suggestions("switch round/A", Some(&dir.0), None)[0].word,
            "atcoder-abc300_a"
        );
    }
    #[test]
    fn values_follow_explicit_problem_and_workspace_selection() {
        let dir = completion_support::workspace();
        completion_support::write(
            &dir.0,
            "problems/atcoder-abc300_a/tests.toml",
            "schema=1\n[[test]]\nid='other-case'\ninput='tests/other.in'\norigin='custom'\nenabled=true\n",
        );
        for input in [
            "--problem atcoder:abc300_a test --case ",
            "test --problem=atcoder:abc300_a --case ",
        ] {
            let choices = suggestions(input, Some(&dir.0), Some("local:alpha"));
            assert!(
                choices.iter().any(|choice| choice.word == "other-case"),
                "{input}: {choices:?}"
            );
            assert!(!choices.iter().any(|choice| choice.word == "sample-1"));
        }
        assert!(
            suggestions("test --case ", Some(&dir.0), Some("atcoder:abc300_a"))
                .iter()
                .any(|choice| choice.word == "other-case")
        );
        assert!(complete_at("--problem absent test --case ", Some(&dir.0)).is_empty());
    }

    #[test]
    fn mouse_hover_moves_selection_and_click_inserts_the_rendered_row() {
        use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let mut state = State::new(true);
        open(&mut state);
        state.palette.input = "--color ".into();
        refresh(&mut state);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 24)).unwrap();
        terminal
            .draw(|frame| super::super::view::view(&mut state, frame))
            .unwrap();
        let hit = state
            .mouse
            .hits
            .snapshot()
            .into_iter()
            .find(|hit| hit.target == super::super::mouse::Target::Palette && hit.index == Some(1))
            .unwrap();
        let event = |kind| MouseEvent {
            kind,
            column: hit.area.x,
            row: hit.area.y,
            modifiers: KeyModifiers::NONE,
        };
        assert!(super::super::mouse::update(&mut state, event(MouseEventKind::Moved)).is_empty());
        assert_eq!(state.palette.selected, 1);
        let word = state.palette.choices[1].word.clone();
        assert!(
            super::super::mouse::update(&mut state, event(MouseEventKind::Down(MouseButton::Left)))
                .is_empty()
        );
        assert_eq!(state.palette.input, format!("--color {word} "));
        assert!(state.palette.open && !state.palette.running);
    }
}
