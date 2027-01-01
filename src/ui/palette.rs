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
            .is_some_and(|long| token == format!("--{long}"))
            || arg
                .get_short()
                .is_some_and(|short| token == format!("-{short}"))
    })
}
fn subcommand<'a>(command: &'a ClapCommand, name: &str) -> Option<&'a ClapCommand> {
    command
        .get_subcommands()
        .find(|sub| sub.get_name() == name || sub.get_all_aliases().any(|alias| alias == name))
}
/// Traverse completed tokens, skipping option values, so nested subcommands and
/// aliases resolve to the very same clap node used by the CLI parser.
pub fn complete(input: &str) -> Vec<Completion> {
    let Ok(mut words) = split(input) else {
        return Vec::new();
    };
    let prefix = if input.ends_with(char::is_whitespace) {
        String::new()
    } else {
        words.pop().unwrap_or_default()
    };
    let local = [Action::OpenUrl, Action::Switch].map(|action| Completion {
        word: action.name().into(),
        help: action.description().into(),
    });
    let tree = tree();
    let mut command = &tree;
    let mut skip = false;
    for word in &words {
        if skip {
            skip = false;
            continue;
        }
        if word == "--" {
            return Vec::new();
        }
        let flag = word.split('=').next().unwrap_or(word);
        if let Some(arg) = option(command, flag) {
            skip = !word.contains('=')
                && !arg.is_require_equals_set()
                && arg
                    .get_num_args()
                    .is_some_and(|range| range.min_values() > 0);
        } else if let Some(sub) = subcommand(command, word) {
            command = sub;
        }
    }
    if skip {
        return Vec::new();
    }
    let mut out = Vec::new();
    if words.is_empty() {
        out.extend(
            local
                .into_iter()
                .filter(|choice| choice.word.starts_with(&prefix)),
        );
    }
    for sub in command.get_subcommands().filter(|sub| !sub.is_hide_set()) {
        let help = sub.get_about().map(ToString::to_string).unwrap_or_default();
        for word in std::iter::once(sub.get_name()).chain(sub.get_all_aliases()) {
            if word.starts_with(&prefix) {
                out.push(Completion {
                    word: word.into(),
                    help: help.clone(),
                });
            }
        }
    }
    for arg in command.get_arguments().filter(|arg| !arg.is_hide_set()) {
        let help = arg.get_help().map(ToString::to_string).unwrap_or_default();
        if let Some(long) = arg.get_long() {
            let word = format!("--{long}");
            if word.starts_with(&prefix) {
                out.push(Completion {
                    word,
                    help: help.clone(),
                });
            }
        }
        if let Some(short) = arg.get_short() {
            let word = format!("-{short}");
            if word.starts_with(&prefix) {
                out.push(Completion { word, help });
            }
        }
    }
    out.sort_by(|a, b| a.word.cmp(&b.word));
    out.dedup_by(|a, b| a.word == b.word);
    out
}

#[derive(Debug)]
pub struct Prepared {
    pub argv: Vec<String>,
    pub job: bool,
    pub console: bool,
    pub destructive: bool,
    pub plan: Option<Vec<String>>,
}
/// Validate with clap before classifying: a token used as an option value can
/// never accidentally select a destructive command or bypass its confirmation.
pub fn prepare(input: &str) -> Result<Prepared> {
    let mut argv = split(input)?;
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
    let console = name == "run" || (name == "contests" && !command.get_flag("json"));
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
    let child = command.subcommand_name();
    let applying = command
        .try_get_one::<bool>("apply")
        .ok()
        .flatten()
        .copied()
        .unwrap_or(false);
    let destructive = matches!(name, "prune")
        || (name == "cache" && child == Some("clear"))
        || (matches!(name, "archive" | "clean") && applying)
        || (name == "quarantine"
            && child == Some("purge")
            && command
                .subcommand()
                .is_some_and(|(_, sub)| sub.get_flag("apply")));
    let plan = if destructive && matches!(name, "archive" | "clean" | "quarantine") {
        let mut plan = Vec::new();
        let mut skip = false;
        for arg in &argv {
            if skip {
                skip = false;
                continue;
            }
            if arg == "--apply" {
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
        Some(plan)
    } else {
        None
    };
    Ok(Prepared {
        argv,
        job,
        console,
        destructive,
        plan,
    })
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
    pub input: String,
    pub choices: Vec<Completion>,
    pub selected: usize,
    pub history: VecDeque<String>,
    pub history_index: Option<usize>,
    pub draft: String,
    pub pending: Option<Prepared>,
    pub confirmation: String,
    pub ready: bool,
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
    state.palette.open = true;
    state.palette.input.clear();
    state.palette.choices = complete("");
    state.palette.selected = 0;
    state.palette.history_index = None;
    state.palette.pending = None;
    state.palette.confirmation.clear();
    state.dirty = true;
}
pub(super) fn execute(state: &mut State, prepared: Prepared) -> Vec<Effect> {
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
            return vec![Effect::Suspend(Foreground::Console(request(
                &prepared.argv,
            )))];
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
    // A command that ran (not a dry-run plan) may have changed status, tags,
    // tests or problems: reload the workspace list so it shows the change.
    let effects = if loaded.plan {
        Vec::new()
    } else {
        vec![Effect::LoadWorkspace]
    };
    match loaded.result {
        Ok(result) => {
            state.palette.ready = result.code == Some(0) && result.error.is_none();
            if loaded.plan && !state.palette.ready {
                state.note = "Plan failed; destructive command will not run".into();
            }
            state.palette.result = Some(result);
        }
        Err(error) => {
            state.palette.ready = false;
            state.palette.result = Some(Box::new(Captured {
                error: Some(error.clone()),
                ..Captured::default()
            }));
            state.note = error;
        }
    }
    effects
}
fn refresh(palette: &mut Palette) {
    palette.choices = complete(&palette.input);
    palette.selected = 0;
    palette.history_index = None;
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
            if state.palette.pending.is_some() {
                state.palette.confirmation.pop();
            } else {
                state.palette.input.pop();
                refresh(&mut state.palette);
            }
            return Some(Vec::new());
        }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            if state.palette.pending.is_some() {
                if state.palette.ready {
                    state.palette.confirmation.push(c);
                }
            } else {
                state.palette.input.push(c);
                refresh(&mut state.palette);
            }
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
    if state.palette.pending.is_some() {
        match action {
            Action::Back => {
                state.palette.open = false;
                state.palette.pending = None;
            }
            Action::Accept if state.palette.ready && state.palette.confirmation == "y" => {
                let prepared = state.palette.pending.take().unwrap();
                return Some(execute(state, prepared));
            }
            Action::Page { down: true } => {
                state.palette.scroll = state
                    .palette
                    .scroll
                    .saturating_add(10)
                    .min(confirmation_len(&state.palette, state.size.0).saturating_sub(1))
            }
            Action::Page { down: false } => {
                state.palette.scroll = state.palette.scroll.saturating_sub(10)
            }
            _ => {}
        }
        return Some(Vec::new());
    }
    match action {
        Action::GuidedForm => {
            return Some(super::flows::from_palette(state));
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
                state.palette.choices = complete(&state.palette.input);
                state.palette.selected = 0;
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
            if let Some(choice) = state.palette.choices.get(state.palette.selected) {
                let prefix_start = state
                    .palette
                    .input
                    .char_indices()
                    .rev()
                    .find(|(_, c)| c.is_whitespace())
                    .map_or(0, |(i, c)| i + c.len_utf8());
                let word = choice.word.clone();
                state.palette.input.truncate(prefix_start);
                state.palette.input.push_str(&word);
                state.palette.input.push(' ');
                refresh(&mut state.palette);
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
            if !state.palette.input.trim().is_empty() {
                state.palette.history.push_back(state.palette.input.clone());
                if state.palette.history.len() > 50 {
                    state.palette.history.pop_front();
                }
            }
            match prepare_for(state) {
                Err(error) => {
                    state.note = error;
                    state.palette.open = false;
                }
                Ok(prepared) => {
                    if prepared.destructive {
                        state.palette.ready = prepared.plan.is_none();
                        state.palette.confirmation.clear();
                        state.palette.scroll = 0;
                        state.palette.result = None;
                        state.palette.epoch = state.palette.epoch.wrapping_add(1);
                        let effect = prepared.plan.as_ref().map(|argv| {
                            Effect::Palette(Work {
                                epoch: state.palette.epoch,
                                argv: argv.clone(),
                                plan: true,
                            })
                        });
                        state.palette.running = effect.is_some();
                        state.palette.pending = Some(prepared);
                        return Some(effect.into_iter().collect());
                    }
                    return Some(execute(state, prepared));
                }
            }
        }
        _ => {}
    }
    Some(Vec::new())
}

fn result_len(palette: &Palette) -> usize {
    palette.result.as_ref().map_or(1, |result| {
        5 + result.stdout.iter().filter(|b| **b == b'\n').count()
            + result.stderr.iter().filter(|b| **b == b'\n').count()
    })
}
fn result_lines(palette: &Palette) -> Box<dyn Iterator<Item = Line<'static>> + '_> {
    let Some(result) = &palette.result else {
        return Box::new(std::iter::once(Line::from(if palette.running {
            "Running..."
        } else {
            "No output"
        })));
    };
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
fn confirmation_len(palette: &Palette, width: u16) -> usize {
    palette
        .pending
        .as_ref()
        .map_or(0, |prepared| argv_lines(palette, prepared, width).len())
        + result_len(palette)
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
        area.height.min(9)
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
    let title;
    if let Some(prepared) = &palette.pending {
        hits.scroll(
            popup,
            super::mouse::Target::Palette,
            confirmation_len(palette, area.width)
                .saturating_sub(usize::from(height.saturating_sub(4))),
        );
        title = " Confirm | PgUp/PgDn plan | Esc cancel ";
        lines.push(Line::from(Span::styled(
            if palette.ready {
                format!("Type y then Enter to execute: {}", palette.confirmation)
            } else if palette.running {
                "Reviewing plan...".into()
            } else {
                "Plan failed; Esc to cancel".into()
            },
            theme.warning(),
        )));
        lines.extend(
            argv_lines(palette, prepared, area.width)
                .into_iter()
                .chain(result_lines(palette))
                .skip(palette.scroll)
                .take(usize::from(height.saturating_sub(4))),
        );
    } else {
        title = " Command palette | Tab complete | Ctrl-F form | Ctrl-Up/Down history ";
        if let Some(target) = &target {
            lines.push(Line::from(Span::styled(
                doc::clean(target),
                theme.warning(),
            )));
        }
        let start = palette.selected.saturating_sub(2);
        let rows = Rect::new(
            popup.x + 1,
            popup.y + 2 + u16::from(target.is_some()),
            popup.width.saturating_sub(2),
            popup
                .height
                .saturating_sub(3 + u16::from(target.is_some()))
                .min(5),
        );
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
                .map(|(i, c)| {
                    Line::from(vec![
                        Span::styled(
                            format!(
                                "{} {}",
                                if i == palette.selected {
                                    theme.glyphs().folded
                                } else {
                                    " "
                                },
                                c.word
                            ),
                            if i == palette.selected {
                                theme.selection()
                            } else {
                                theme.accent()
                            },
                        ),
                        Span::raw(format!("  {}", doc::clean(&c.help))),
                    ])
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
    fn press(state: &mut State, code: KeyCode) -> Vec<Effect> {
        key(state, KeyEvent::new(code, KeyModifiers::NONE)).unwrap()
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
        assert_eq!(prepared.plan.unwrap(), ["archive", "."]);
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
    fn confirmation_waits_for_successful_plan_and_explicit_y() {
        let mut state = State::new(true);
        open(&mut state);
        state.palette.input = "clean --apply".into();
        let effects = press(&mut state, KeyCode::Enter);
        assert!(matches!(
            effects.as_slice(),
            [Effect::Palette(Work { plan: true, .. })]
        ));
        assert!(press(&mut state, KeyCode::Char('y')).is_empty());
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        let epoch = state.palette.epoch;
        loaded(
            &mut state,
            Loaded {
                epoch,
                plan: true,
                result: Ok(Box::new(Captured {
                    code: Some(0),
                    ..Captured::default()
                })),
            },
        );
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        press(&mut state, KeyCode::Char('y'));
        assert!(matches!(
            press(&mut state, KeyCode::Enter).as_slice(),
            [Effect::Palette(Work { plan: false, .. })]
        ));
        state.palette.running = false;
        open(&mut state);
        state.palette.input = "prune".into();
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        assert!(state.palette.ready);
        press(&mut state, KeyCode::Esc);
        assert!(state.palette.pending.is_none());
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
    fn failed_plan_cannot_be_confirmed_and_confirmation_is_exact() {
        let mut state = State::new(true);
        state.workspace_selection = Some("local:p".into());
        open(&mut state);
        state.palette.input = "archive . --apply".into();
        press(&mut state, KeyCode::Enter);
        let epoch = state.palette.epoch;
        loaded(
            &mut state,
            Loaded {
                epoch,
                plan: true,
                result: Ok(Box::new(Captured {
                    code: Some(8),
                    stderr: b"refused".to_vec(),
                    ..Captured::default()
                })),
            },
        );
        press(&mut state, KeyCode::Char('y'));
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        assert!(state.palette.pending.is_some());
        press(&mut state, KeyCode::Esc);
        open(&mut state);
        state.palette.input = "cache clear".into();
        press(&mut state, KeyCode::Enter);
        press(&mut state, KeyCode::Char('y'));
        press(&mut state, KeyCode::Char('n'));
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        press(&mut state, KeyCode::Backspace);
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
        refresh(&mut state.palette);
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
}
