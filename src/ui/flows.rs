//! Guided workflows, admission and asynchronous work. No engine calls or spawns.
use super::actions::{Action, Context, KeyMap};
use std::{io::Read, sync::atomic::AtomicBool};

use clap::Parser;
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    text::Line,
    widgets::{Block, Borders, Paragraph},
};
use serde_json::Value;

use super::{
    details, doctor, documents as doc,
    events::Event,
    forms::{self, Form},
    palette,
    runner::{self, Captured, ProcessRunner, Request, RunnerEvent},
    state::{Effect, Screen, State},
    theme::Theme,
};

#[derive(Debug, Default)]
pub struct Model {
    pub form: Option<Box<Form>>,
    pub task: Option<Box<super::task_forms::Form>>,
    pub previous: Screen,
    pub title: String,
    pub lines: Vec<String>,
    pub scroll: usize,
    pub epoch: u64,
    pub running: bool,
    pub stage: bool,
    pub stage_summary: bool,
    pub debug_submission: bool,
    pub submit_url: Option<String>,
    pub artifact: Option<std::path::PathBuf>,
    pub terminal: Vec<String>,
    pub archive: Option<Confirmation>,
}
pub use super::confirmation::Confirmation;
#[derive(Debug)]
pub enum Work {
    Capture {
        epoch: u64,
        argv: Vec<String>,
        plan: bool,
    },
    Doctor {
        epoch: u64,
    },
    StageReport {
        epoch: u64,
        job: String,
    },
}
#[derive(Debug)]
pub struct Loaded {
    pub epoch: u64,
    pub stage: bool,
    pub plan: Option<Vec<String>>,
    pub result: doc::Result<Output>,
}
#[derive(Debug)]
pub struct Output {
    pub irreversible: bool,
    pub lines: Vec<String>,
    pub hash: Option<String>,
    pub submit_url: Option<String>,
    pub artifact: Option<std::path::PathBuf>,
}

fn request(argv: &[String]) -> Request {
    Request {
        problem: None,
        args: argv.iter().map(Into::into).collect(),
    }
}
fn begin(state: &mut State, title: &str) {
    let model = &mut state.flows;
    if state.screen != Screen::Guided {
        model.previous = state.screen;
    }
    model.title = title.into();
    model.form = None;
    model.task = None;
    model.stage_summary = false;
    model.debug_submission = false;
    model.submit_url = None;
    model.artifact = None;
    model.lines.clear();
    model.archive = None;
    model.scroll = 0;
    model.epoch = model.epoch.wrapping_add(1);
    state.screen = Screen::Guided;
    state.dirty = true;
}
fn available(state: &mut State) -> bool {
    if state.active || state.busy || state.flows.running || state.palette.running {
        state.note = "A job or operation is already running".into();
        state.dirty = true;
        false
    } else {
        true
    }
}
pub fn open(state: &mut State, name: &str) -> Vec<Effect> {
    if !available(state) {
        return Vec::new();
    }
    if let Some(task) = super::task_forms::open_kind(name) {
        let form = super::task_forms::Form::new(state, task);
        begin(state, form.title());
        state.flows.task = Some(Box::new(form));
        return Vec::new();
    }
    match Form::new(name) {
        Ok(mut form) => {
            let selected = if state.screen == Screen::Workspace {
                if name == "archive" {
                    match state.rows().get(state.selected) {
                        Some(super::state::WorkspaceRow::Contest(name)) => {
                            Some(format!("contest:{name}"))
                        }
                        _ => state.selected_problem().map(|p| p.id.clone()),
                    }
                } else {
                    state.selected_problem().map(|p| p.id.clone())
                }
            } else {
                state.problem.clone()
            };
            if let Some(field) = form.fields.iter_mut().find(|f| {
                f.arg.get_id() == "problem" || (name == "archive" && f.arg.get_id() == "target")
            }) {
                field.value = selected.unwrap_or_default();
            }
            begin(state, "Guided form");
            state.flows.form = Some(Box::new(form));
        }
        Err(error) => state.note = error,
    }
    Vec::new()
}
pub fn from_palette(state: &mut State) -> Vec<Effect> {
    if !available(state) {
        return Vec::new();
    }
    match Form::from_input(&state.palette.input) {
        Ok(form) => {
            state.palette.open = false;
            begin(state, "Guided form");
            state.flows.form = Some(Box::new(form));
        }
        Err(error) => {
            state.note = error;
            state.dirty = true;
        }
    }
    Vec::new()
}
pub fn inspect(state: &mut State) -> Vec<Effect> {
    if !available(state) {
        return Vec::new();
    }
    begin(state, "Doctor / configuration | read-only");
    state.flows.running = true;
    state.busy = true;
    vec![Effect::Flows(Box::new(Work::Doctor {
        epoch: state.flows.epoch,
    }))]
}
pub(super) fn capture(state: &mut State, argv: Vec<String>, plan: bool) -> Vec<Effect> {
    state.flows.archive = None;
    if plan {
        state.flows.title = "Archive plan".into();
    } else if argv.first().is_some_and(|command| command == "fetch") {
        state.flows.title = "Fetch result".into();
    } else if argv.first().is_some_and(|command| command == "archive") {
        state.flows.title = "Archive result".into();
    }
    state.flows.running = true;
    state.busy = true;
    state.flows.form = None;
    state.flows.task = None;
    state.flows.scroll = 0;
    state.flows.lines = vec![format!(
        "Running: {}",
        forms::preview(&argv, state.palette.config.as_deref())
    )];
    state.flows.epoch = state.flows.epoch.wrapping_add(1);
    vec![Effect::Flows(Box::new(Work::Capture {
        epoch: state.flows.epoch,
        argv,
        plan,
    }))]
}
pub fn start_stage(state: &mut State, argv: Vec<String>) -> Vec<Effect> {
    if !available(state) {
        return Vec::new();
    }
    let previous = if state.screen == Screen::Guided {
        state.flows.previous
    } else {
        state.screen
    };
    state.flows.epoch = state.flows.epoch.wrapping_add(1);
    state.flows.previous = previous;
    state.flows.stage = true;
    state.flows.stage_summary = false;
    let cli = crate::cli::Cli::try_parse_from(
        std::iter::once("cpf").chain(argv.iter().map(String::as_str)),
    )
    .ok();
    state.flows.debug_submission = cli.as_ref().is_some_and(|cli| {
        matches!(&cli.command, Some(crate::cli::Command::SubmitPrep(args)) if args.debug && args.no_copy)
    });
    state.flows.title = if state.flows.debug_submission {
        "Debug preparation result"
    } else {
        "Prepare submission result"
    }
    .into();
    state.flows.artifact = None;
    state.flows.lines.clear();
    state.flows.terminal.clear();
    state.flows.form = None;
    state.flows.task = None;
    state.flows.archive = None;
    // Keep the request's global problem selector in argv. JobStarted and the
    // final report supply the admitted identity; do not infer another target.
    let problem = cli.and_then(|cli| cli.problem);
    let effects = state.start_tests(request(&argv), &[]);
    state.problem.clone_from(&problem);
    state.live.problem = problem.unwrap_or_default();
    effects
}
pub fn is_stage(argv: &[String]) -> bool {
    crate::cli::Cli::try_parse_from(std::iter::once("cpf").chain(argv.iter().map(String::as_str)))
        .ok().is_some_and(|cli| matches!(cli.command, Some(crate::cli::Command::SubmitPrep(args)) if !args.source_copy))
}
pub fn submit(state: &mut State) -> Vec<Effect> {
    prepare_submission(state, false)
}
pub fn debug_submission(state: &mut State) -> Vec<Effect> {
    prepare_submission(state, true)
}
fn prepare_submission(state: &mut State, debug: bool) -> Vec<Effect> {
    if !available(state) {
        return Vec::new();
    }
    let Some(problem) = state.problem.clone() else {
        return Vec::new();
    };
    let mut argv = vec!["--problem".into(), problem, "submit-prep".into()];
    if debug {
        argv.extend(["--debug".into(), "--no-copy".into()]);
    }
    argv.push("--events".into());
    start_stage(state, argv)
}

fn stage_lines(model: &Model, mut lines: Vec<String>) -> Vec<String> {
    if model.debug_submission {
        lines.insert(0, "Debug preparation; clipboard was not touched".into());
    }
    lines
}

pub(super) fn confirmation_shown(state: &State) -> bool {
    super::confirmation::shown(state)
}
pub fn text_focused(state: &State) -> bool {
    state.screen == Screen::Guided
        && (state
            .flows
            .form
            .as_ref()
            .is_some_and(|form| !form.reviewing)
            || state.flows.task.is_some()
            || confirmation_shown(state))
}
/// Preserve text-editor precedence, including confirmation phrases.
pub fn key(state: &mut State, key: KeyEvent) -> Option<Vec<Effect>> {
    if state.screen != Screen::Guided {
        return None;
    }
    if KeyMap::defaults().resolve(state.screen, key.into()) == Some(Action::Interrupt) {
        return None;
    }
    if state.flows.task.is_some() {
        return Some(super::task_forms::key(state, key));
    }
    if text_focused(state) {
        if key.code == KeyCode::Esc {
            return Some(super::state::apply(state, Action::Back));
        }
        if key.code == KeyCode::Enter {
            return Some(super::state::apply(state, Action::Accept));
        }
    }
    state.dirty = true;
    if let Some(form) = &mut state.flows.form {
        if !form.reviewing && matches!(key.code, KeyCode::Char(_) | KeyCode::Backspace) {
            form.input(key);
            return Some(Vec::new());
        }
        let context = if form.reviewing {
            Context::FormReview
        } else {
            Context::Form
        };
        let action = KeyMap::defaults().resolve_context(context, key.into());
        if action.is_none() && !form.reviewing {
            form.validate_focused();
        }
        return Some(action.map_or_else(Vec::new, |action| super::state::apply(state, action)));
    }
    Some(
        KeyMap::defaults()
            .resolve(state.screen, key.into())
            .filter(|action| *action != Action::Palette || !text_focused(state))
            .map_or_else(Vec::new, |action| super::state::apply(state, action)),
    )
}

pub fn apply(state: &mut State, action: Action) -> Option<Vec<Effect>> {
    if state.flows.stage && state.screen == Screen::Live && action == Action::Back {
        state.screen = state.flows.previous;
        state.dirty = true;
        return Some(Vec::new());
    }
    if state.screen != Screen::Guided {
        return None;
    }
    if action == Action::Interrupt {
        return None;
    }
    state.dirty = true;
    if action == Action::Edit && state.flows.stage_summary {
        return Some(
            state
                .flows
                .artifact
                .clone()
                .map_or_else(Vec::new, |path| vec![Effect::LoadPreparedPath(path)]),
        );
    }
    if state.flows.task.is_some() {
        return Some(match action {
            Action::Back => super::task_forms::activate(state, super::task_forms::Control::Cancel),
            Action::Accept => super::task_forms::key(
                state,
                KeyEvent::new(
                    KeyCode::Enter,
                    ratatui::crossterm::event::KeyModifiers::NONE,
                ),
            ),
            Action::Field { previous } => super::task_forms::key(
                state,
                KeyEvent::new(
                    if previous {
                        KeyCode::BackTab
                    } else {
                        KeyCode::Tab
                    },
                    ratatui::crossterm::event::KeyModifiers::NONE,
                ),
            ),
            _ => Vec::new(),
        });
    }
    if action == Action::Back {
        if let Some(form) = state.flows.form.as_mut().filter(|f| f.reviewing) {
            form.reviewing = false;
            form.scroll = 0;
        } else {
            state.flows.archive = None;
            state.screen = state.flows.previous;
        }
        return Some(Vec::new());
    }
    if action == Action::Help && !text_focused(state) {
        state.help = true;
        return Some(Vec::new());
    }
    if let Some(form) = &mut state.flows.form {
        if action == Action::Accept {
            match form.argv() {
                Err(error) => {
                    if let Some(index) = form.fields.iter().position(|f| f.error.is_some()) {
                        form.selected = index;
                    }
                    if form.error.is_empty() {
                        form.error = error;
                    }
                    form.reviewing = false;
                }
                Ok(_) if !form.reviewing => {
                    form.reviewing = true;
                    form.scroll = 0;
                }
                Ok(mut argv) => {
                    if form.command == "contests" {
                        argv.push("--no-switch".into());
                    }
                    if form.command == "archive" {
                        return Some(capture(state, argv, true));
                    }
                    let prepared = match palette::prepare_argv(argv) {
                        Ok(prepared) => prepared,
                        Err(error) => {
                            form.error = error;
                            return Some(Vec::new());
                        }
                    };
                    // Fetch needs its interpreted result and workspace refresh;
                    // all other commands use precisely the palette execution path.
                    let previous = state.flows.previous;
                    state.flows.form = None;
                    state.flows.task = None;
                    state.screen = previous;
                    return Some(palette::execute(state, prepared));
                }
            }
        } else {
            form.apply(action);
        }
        return Some(Vec::new());
    }
    if action == Action::Quit && state.flows.archive.is_none() {
        state.quit = true;
    }
    match action {
        Action::Move { down: true } | Action::Page { down: true } => {
            state.flows.scroll =
                state
                    .flows
                    .scroll
                    .saturating_add(if action == (Action::Page { down: true }) {
                        10
                    } else {
                        1
                    })
        }
        Action::Move { down: false } | Action::Page { down: false } => {
            state.flows.scroll =
                state
                    .flows
                    .scroll
                    .saturating_sub(if action == (Action::Page { down: false }) {
                        10
                    } else {
                        1
                    })
        }
        _ => {}
    }
    Some(Vec::new())
}

/// Parse refusal envelopes before interpreting command-specific documents.
pub fn refusal(value: &Value) -> doc::Result<Option<String>> {
    if value["document"] == "error" {
        doc::envelope(value, "error")?;
        return Ok(Some(format!(
            "Refused: {}",
            doc::clean(doc::text(&value["error"]["message"])?)
        )));
    }
    if value["document"] == "job_report" && value["outcome"] == "refused" {
        doc::envelope(value, "job_report")?;
        return Ok(Some(format!(
            "Refused: {}",
            doc::clean(doc::text(&value["refusal"]["error"]["message"])?)
        )));
    }
    Ok(None)
}
fn string(value: &Value, key: &str) -> doc::Result<String> {
    doc::text(doc::member(value, key)?).map(doc::clean)
}
fn document(bytes: &[u8], kind: &str) -> doc::Result<Value> {
    if bytes.len() as u64 > details::CAP {
        return Err("Document exceeds 1 MiB display cap".into());
    }
    let value = crate::report::wire::read::read_json(bytes).map_err(|e| e.to_string())?;
    if let Some(message) = refusal(&value)? {
        return Err(message);
    }
    doc::envelope(&value, kind)?;
    Ok(value)
}
pub fn plan(bytes: &[u8]) -> doc::Result<Output> {
    let value = document(bytes, "archive_plan")?;
    let hash = string(&value, "plan")?;
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("Invalid archive plan hash".into());
    }
    let mut lines = vec!["Archive plan".into()];
    if let Some(identity) = value["target"]["identity"].as_str() {
        lines.push(format!("Target identity: {}", doc::clean(identity)));
    }
    if value["target"]["kind"] == "contest" {
        lines.push(format!(
            "Target argument: contest:{}",
            string(&value["target"], "dir")?
        ));
    }
    if let Some(dir) = value["target"]["dir"].as_str() {
        lines.push(format!("Workspace target: {}/", doc::clean(dir)));
    }
    for problem in doc::array(doc::member(&value, "problems")?)? {
        lines.push(format!(
            "{} | {} | cleanup {}",
            string(problem, "problem")?,
            string(problem, "decision")?,
            string(problem, "cleanup")?
        ));
        if let Some(reason) = problem["reason"].as_str() {
            lines.push(doc::clean(reason));
        }
        lines.push(format!(
            "Create snapshot: {}/{}",
            doc::clean(
                problem["destination"]["root"]["utf8"]
                    .as_str()
                    .unwrap_or("<archive root>")
            ),
            doc::clean(
                problem["destination"]["path"]
                    .as_str()
                    .unwrap_or("<snapshot>")
            )
        ));
        for class in doc::array(doc::member(problem, "classes")?)? {
            let files = crate::report::wire::read::read_u32(doc::member(class, "files")?)
                .map_err(|e| e.to_string())?;
            let bytes = crate::report::wire::read::read_u64(doc::member(class, "bytes")?)
                .map_err(|e| e.to_string())?;
            let kept = doc::member(class, "kept")?
                .as_bool()
                .ok_or("Invalid keep decision")?;
            lines.push(format!(
                "  {}: {files} files | {} | {}",
                string(class, "class")?,
                crate::human::size(bytes),
                if kept { "keep" } else { "discard" }
            ));
        }
        for entry in doc::array(doc::member(problem, "other_files")?)? {
            lines.push(format!("Other file: {}", doc::clean(doc::text(entry)?)));
        }
        for entry in doc::array(doc::member(problem, "omissions")?)? {
            lines.push(format!(
                "Not in snapshot: {} {} files",
                entry["count"],
                string(entry, "what")?
            ));
        }
        for entry in doc::array(doc::member(problem, "externals")?)? {
            lines.push(format!(
                "External {}: {}",
                string(entry, "kind")?,
                doc::summary_head(&entry["value"])
            ));
        }
        for entry in doc::array(doc::member(problem, "contests")?)? {
            lines.push(format!(
                "Update contest membership: {}",
                doc::clean(doc::text(entry)?)
            ));
        }
        if let Some(warning) = problem["delete_warning"].as_str() {
            lines.push(doc::clean(warning));
        }
    }
    for warning in doc::array(doc::member(&value, "warnings")?)? {
        lines.push(format!(
            "Warning: {}",
            doc::clean(warning.as_str().unwrap_or("Archive warning"))
        ));
    }
    let irreversible = value["problems"].as_array().is_some_and(|problems| {
        problems.iter().any(|p| {
            p["decision"] == "retire"
                && p["omissions"].as_array().is_some_and(|omissions| {
                    omissions.iter().any(|o| {
                        o["what"] == "submit" && o["count"].as_u64().is_some_and(|n| n > 0)
                    })
                })
        })
    });
    lines.push("Cleanup: changed files go to quarantine; discarded problem files go to quarantine when deleting".into());
    if irreversible {
        lines.push("Delete omitted submission versions in .cpforge/submit/; their bytes are not in the snapshot".into());
    }
    Ok(Output {
        irreversible,
        lines,
        hash: Some(hash),
        submit_url: None,
        artifact: None,
    })
}
pub fn fetch(bytes: &[u8]) -> doc::Result<Output> {
    let value = document(bytes, "fetch")?;
    let mut lines =
        vec!["Created / updated problems (committed); other outcomes listed below:".into()];
    for problem in doc::array(doc::member(&value, "problems")?)? {
        lines.push(format!(
            "{}: {}",
            string(problem, "identity")?,
            match problem["placeholder"].as_str() {
                Some("created") => format!("{}, placeholder created", string(problem, "outcome")?),
                Some("existing") => "placeholder exists".into(),
                Some("failed") => {
                    let reason = problem["findings"]
                        .as_array()
                        .and_then(|notes| {
                            notes
                                .iter()
                                .find(|note| note["kind"] == "placeholder_failed")
                        })
                        .and_then(|note| note["detail"].as_str())
                        .unwrap_or("io");
                    format!("placeholder not created: {reason}")
                }
                Some("declined") => "placeholder not created: declined".into(),
                _ => string(problem, "outcome")?,
            }
        ));
        if matches!(
            problem["placeholder"].as_str(),
            Some("created" | "existing")
        ) {
            lines.push("  Empty problem: no samples fetched; fetching did not succeed".into());
        } else if matches!(
            problem["outcome"].as_str(),
            Some("created" | "updated" | "unchanged")
        ) {
            lines.push("  Fetched problem: statement and sample results above".into());
        }
        for key in ["failure", "warnings", "findings"] {
            if let Some(entry) = problem.get(key).filter(|v| !v.is_null()) {
                lines.push(format!("  {key}: {}", doc::clean(&entry.to_string())));
            }
        }
    }
    if value["problems"]
        .as_array()
        .is_some_and(|problems| problems.iter().any(|p| p["placeholder"] == "not_requested"))
    {
        lines.push("Hint: rerun with --create-on-failure to create them without samples".into());
    }
    if value["cancelled"] == true {
        lines.push("Fetch cancelled; committed changes are retained".into());
    }
    Ok(Output {
        irreversible: false,
        lines,
        hash: None,
        submit_url: None,
        artifact: None,
    })
}
pub fn archive(bytes: &[u8]) -> doc::Result<Output> {
    let value = document(bytes, "archive")?;
    let mut lines = Vec::new();
    for key in ["problems", "resumed"] {
        for problem in doc::array(doc::member(&value, key)?)? {
            lines.push(format!(
                "{}: {}",
                string(problem, "problem")?,
                string(problem, "retirement")?
            ));
            for key in ["reason", "snapshot", "cleanup"] {
                if let Some(entry) = problem.get(key).filter(|v| !v.is_null()) {
                    lines.push(format!("{key}: {}", doc::clean(&entry.to_string())));
                }
            }
            if problem["cleanup"]["state"] != "complete" {
                if let Some(txn) = problem["txn"].as_str() {
                    crate::storage::job::JobId::parse(txn).map_err(|e| e.to_string())?;
                    lines.push(format!(
                        "Transaction {txn} needs finishing: cpf archive --resume {txn} --apply"
                    ));
                    lines.push(format!(
                        "To preserve remaining files and close: cpf archive --close {txn} --apply"
                    ));
                }
            }
        }
    }
    if !value["contest"].is_null() {
        lines.push(format!(
            "Contest: {}",
            doc::clean(&value["contest"].to_string())
        ));
        if value["contest"]["complete"] == false || value["contest"]["retired"] == false {
            let contest = string(&value["contest"], "contest")?;
            lines.push(format!(
                "To finish the contest archive: cpf archive {} --apply",
                forms::quote(&format!("contest:{contest}"))
            ));
        }
    }
    Ok(Output {
        irreversible: false,
        lines,
        hash: None,
        submit_url: None,
        artifact: None,
    })
}
pub fn stage(value: &Value) -> doc::Result<Output> {
    if let Some(message) = refusal(value)? {
        return Ok(Output {
            irreversible: false,
            lines: vec![message],
            hash: None,
            submit_url: None,
            artifact: None,
        });
    }
    let report = doc::Report::parse(value)?;
    if value["command"] != "submit_prep" {
        return Err("Expected stage-submit report".into());
    }
    let submission = doc::member(value, "submission")?;
    if submission["mode"] != "stage" {
        return Err("Expected stage submission".into());
    }
    let tested = doc::member(submission, "tested")?
        .as_bool()
        .ok_or("Invalid artifact test flag")?;
    let mut lines = vec![
        format!(
            "Version: {}",
            submission["id"].as_str().unwrap_or("not published")
        ),
        format!(
            "Artifact test: {} | result {} | {} tests",
            if tested {
                "tested"
            } else {
                "not published as tested"
            },
            crate::human::human(&report.verdict),
            report.tests.len()
        ),
        format!(
            "Preparation: {}",
            crate::human::human(
                submission["preparation"]["kind"]
                    .as_str()
                    .unwrap_or("unknown")
            )
        ),
        format!(
            "Publication: {}",
            crate::human::human(
                submission["publication"]["kind"]
                    .as_str()
                    .unwrap_or("unknown")
            )
        ),
    ];
    let clipboard = doc::member(submission, "clipboard")?;
    if let Some(line) = crate::human::clipboard(
        &string(clipboard, "kind")?,
        clipboard["reason"].as_str(),
        clipboard["message"].as_str(),
    ) {
        lines.push(line);
    } else {
        lines.push("Copying: not requested (file only)".into());
    }
    for test in report.tests {
        lines.push(format!(
            "{}: {}",
            doc::clean(&test.id),
            doc::clean(&crate::human::human(&test.verdict))
        ));
    }
    if !submission["path"].is_null() {
        lines.push(format!(
            "Artifact: {}",
            doc::summary_head(&submission["path"])
        ));
    }
    let summary = doc::member(submission, "submit_url")?;
    let submit_url = doc::submission_url(summary)?;
    if !summary.is_null() {
        lines.push(doc::summary_head(summary));
    }
    Ok(Output {
        irreversible: false,
        lines: lines.into_iter().map(|s| doc::clean(&s)).collect(),
        hash: None,
        submit_url,
        artifact: if submission["path"]["truncated"] == false {
            serde_json::to_vec(&submission["path"]["head"])
                .ok()
                .and_then(|bytes| crate::report::wire::decode_native(&bytes).ok())
                .map(std::path::PathBuf::from)
        } else {
            None
        },
    })
}
pub fn diagnostics(output: &Captured) -> Vec<String> {
    let mut lines = vec![format!(
        "Process {}",
        crate::human::process_exit(output.code)
    )];
    if let Some(error) = &output.error {
        lines.push(doc::clean(error));
    }
    if output.stdout_truncated {
        lines.push("stdout truncated at 1 MiB".into());
    }
    if output.stderr_truncated {
        lines.push("stderr truncated at 1 MiB".into());
    }
    lines.extend(
        output
            .stderr
            .split(|b| *b == b'\n')
            .filter(|b| !b.is_empty())
            .map(|b| details::escape(b, false)),
    );
    lines
}
pub fn captured_lines(output: &Captured) -> Vec<String> {
    let mut lines = diagnostics(output);
    lines.extend(
        output
            .stdout
            .split(|b| *b == b'\n')
            .map(|b| details::escape(b, false)),
    );
    lines
}
fn capture_output(output: &Captured, argv: &[String], is_plan: bool) -> Output {
    let parsed = if output.stdout_truncated {
        Err("Document truncated at 1 MiB".into())
    } else if is_plan {
        plan(&output.stdout)
    } else if argv.first().is_some_and(|s| s == "archive") {
        archive(&output.stdout)
    } else if argv.first().is_some_and(|s| s == "fetch") && argv.iter().any(|s| s == "--json") {
        fetch(&output.stdout)
    } else {
        return Output {
            irreversible: false,
            lines: captured_lines(output),
            hash: None,
            submit_url: None,
            artifact: None,
        };
    };
    match parsed {
        Ok(mut parsed) => {
            if output.code != Some(0) || output.error.is_some() {
                parsed.hash = None;
            }
            parsed.lines.extend(diagnostics(output));
            parsed
        }
        Err(error) => {
            let mut lines = vec![doc::clean(&error)];
            if argv.first().is_some_and(|arg| arg == "archive") && !is_plan {
                lines.push("Open Archive again to plan again after reviewing this refusal".into());
            }
            lines.extend(captured_lines(output));
            Output {
                irreversible: false,
                lines,
                hash: None,
                submit_url: None,
                artifact: None,
            }
        }
    }
}
fn retained_stage(runner: &ProcessRunner, job: &str) -> doc::Result<Output> {
    crate::storage::job::JobId::parse(job).map_err(|e| e.to_string())?;
    let root = crate::workspace::find_root(&runner.cwd).map_err(|e| e.to_string())?;
    let path = root
        .join(".cpforge")
        .join("runs")
        .join(job)
        .join("report.json");
    let file = crate::tests_store::open_regular(&path).map_err(|e| e.to_string())?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    if size > details::CAP {
        return Err("Report exceeds 1 MiB display cap".into());
    }
    let mut bytes = Vec::new();
    file.take(details::CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > details::CAP {
        return Err("Report exceeds 1 MiB display cap".into());
    }
    let value = crate::report::wire::read::read_json(&bytes).map_err(|e| e.to_string())?;
    if value["job"]["id"] != job {
        return Err("Retained report belongs to another job".into());
    }
    stage(&value)
}
pub fn work(runner: &ProcessRunner, work: Work, stop: &AtomicBool) -> Loaded {
    match work {
        Work::Doctor { epoch } => Loaded {
            epoch,
            stage: false,
            plan: None,
            result: Ok(Output {
                irreversible: false,
                lines: doctor::load(runner, stop),
                hash: None,
                submit_url: None,
                artifact: None,
            }),
        },
        Work::StageReport { epoch, job } => Loaded {
            epoch,
            stage: true,
            plan: None,
            result: retained_stage(runner, &job),
        },
        Work::Capture {
            epoch,
            argv,
            plan: is_plan,
        } => {
            let result = runner::capture_until(runner, request(&argv), stop)
                .map(|output| capture_output(&output, &argv, is_plan));
            Loaded {
                epoch,
                stage: false,
                plan: is_plan.then_some(argv),
                result,
            }
        }
    }
}
pub fn loaded(state: &mut State, loaded: Loaded) -> Vec<Effect> {
    if loaded.epoch != state.flows.epoch {
        return Vec::new();
    }
    state.flows.running = false;
    state.busy = false;
    state.dirty = true;
    match loaded.result {
        Ok(mut output) => {
            if loaded.stage {
                output.lines = stage_lines(&state.flows, output.lines);
                state.flows.submit_url = output.submit_url;
                state.flows.artifact = output.artifact;
                state.flows.stage_summary = true;
            }
            if let Some(mut argv) = loaded.plan {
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
                    && let Some(target) = argv.get_mut(1)
                {
                    *target = identity.into();
                }
                if let Some(hash) = output.hash {
                    state.flows.lines = output.lines;
                    if let Some(identity) = state
                        .flows
                        .lines
                        .iter()
                        .find_map(|line| line.strip_prefix("Target identity: "))
                        && let Some(path) = super::confirmation::problem_path(state, identity)
                        && let Some(line) = state
                            .flows
                            .lines
                            .iter_mut()
                            .find(|line| line.starts_with("Workspace target: "))
                    {
                        *line = format!("Workspace target: {path}/");
                    }
                    let target = argv.get(1).cloned().unwrap_or_else(|| "workspace".into());
                    let mut confirm = Confirmation::new(
                        state,
                        if let Some(contest) = target.strip_prefix("contest:") {
                            format!("Archive contest {contest}")
                        } else {
                            format!("Archive problem {}", super::format::name(&target))
                        },
                        state.flows.lines.clone(),
                        if output.irreversible {
                            "Cannot be undone: omitted submission versions will be deleted"
                        } else {
                            "Undo: cpf restore <snapshot>; omitted files remain in trash/quarantine"
                        }
                        .into(),
                        if output.irreversible {
                            super::confirmation::Class::Unrecoverable
                        } else {
                            super::confirmation::Class::Recoverable
                        },
                        super::confirmation::Pending::Archive,
                    );
                    confirm.epoch = loaded.epoch;
                    confirm.argv = argv;
                    confirm.hash = hash;
                    state.flows.archive = Some(confirm);
                } else {
                    state.flows.lines = output.lines;
                }
                return Vec::new();
            }
            state.flows.lines = output.lines;
            if loaded.stage {
                let model = &mut *state.flows;
                model.lines.extend(model.terminal.iter().cloned());
            }
        }
        Err(error) => {
            // Keep the streamed summary if persistence failed after publication.
            state.flows.lines.push(doc::clean(&error));
        }
    }
    vec![Effect::LoadWorkspace]
}

/// Stage jobs share the existing live row renderer and cancellation boundary,
/// but their final report is a submission result rather than a test fact.
pub fn runner(state: &mut State, event: RunnerEvent) -> Vec<Effect> {
    state.dirty = true;
    match event {
        RunnerEvent::Line(bytes) => {
            if bytes.len() as u64 > details::CAP {
                state.note = "Stage report exceeds 1 MiB display cap".into();
                return Vec::new();
            }
            match state.live.reader.line(&bytes) {
                Ok(Event::Report(report)) => {
                    state.live.refusal_seen = report.verdict == "refused";
                    if state.live.job.is_empty() {
                        state.live.job.clone_from(&report.job);
                    }
                    let result = crate::report::wire::read::read_json(&bytes)
                        .map_err(|e| e.to_string())
                        .and_then(|v| stage(&v["report"]));
                    state.flows.lines = result
                        .map(|r| {
                            state.flows.submit_url = r.submit_url;
                            state.flows.artifact = r.artifact;
                            stage_lines(&state.flows, r.lines)
                        })
                        .unwrap_or_else(|e| vec![doc::clean(&e)]);
                    state.flows.stage_summary = true;
                    state.screen = Screen::Guided;
                }
                Ok(event) => {
                    return super::state::apply_event(state, event);
                }
                Err(error) => state.note = format!("Stream error: {}", doc::clean(&error)),
            }
        }
        RunnerEvent::Error(error) => {
            state.flows.lines.push(doc::clean(&error));
            state.note = error;
        }
        RunnerEvent::Exited { code, stderr } => {
            state.active = false;
            state.flows.stage = false;
            state.stderr = stderr;
            state.flows.terminal = vec![format!("Process {}", crate::human::process_exit(code))];
            state
                .flows
                .terminal
                .extend(state.stderr.iter().map(|s| doc::clean(s)));
            let model = &mut *state.flows;
            model.lines.extend(model.terminal.iter().cloned());
            state.screen = Screen::Guided;
            let mut effects = vec![Effect::LoadWorkspace];
            if !state.live.job.is_empty() {
                state.flows.running = true;
                state.busy = true;
                effects.push(Effect::Flows(Box::new(Work::StageReport {
                    epoch: state.flows.epoch,
                    job: state.live.job.clone(),
                })));
            } else if !state.flows.stage_summary {
                state
                    .flows
                    .lines
                    .push("No final report; see child diagnostics above".into());
            }
            return effects;
        }
    }
    Vec::new()
}
pub fn view(state: &State, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    state
        .mouse
        .hits
        .add(area, super::mouse::Target::Guided, None);
    if let Some(form) = &state.flows.task {
        super::task_forms::draw(
            form,
            frame,
            area,
            theme,
            state.palette.config.as_deref(),
            &state.mouse.hits,
        );
        return;
    }
    if let Some(form) = &state.flows.form {
        forms::view(
            form,
            frame,
            area,
            theme,
            state.palette.config.as_deref(),
            &state.mouse.hits,
        );
        return;
    }
    let mut text = Vec::new();
    if state.flows.running {
        text.push("Running...".into());
    }
    text.extend(state.flows.lines.iter().map(|line| doc::clean(line)));
    let wrapped: Vec<_> = text
        .into_iter()
        .flat_map(|line| {
            if state
                .flows
                .submit_url
                .as_deref()
                .is_some_and(|url| doc::clean(url) == line)
            {
                vec![line]
            } else {
                forms::lines(&line, area.width.saturating_sub(2))
            }
        })
        .collect();
    state.mouse.hits.scroll(
        area,
        super::mouse::Target::Guided,
        wrapped
            .len()
            .saturating_sub(usize::from(area.height.saturating_sub(2))),
    );
    let scroll = state.flows.scroll.min(
        wrapped
            .len()
            .saturating_sub(usize::from(area.height.saturating_sub(2))),
    );
    let title = format!(" {} | PgUp/PgDn scroll | Esc back ", state.flows.title);
    frame.render_widget(
        Paragraph::new(
            wrapped
                .into_iter()
                .skip(scroll)
                .map(Line::from)
                .collect::<Vec<_>>(),
        )
        .block(
            Block::default()
                .title(title)
                .title_style(theme.accent())
                .borders(Borders::ALL)
                .border_set(theme.borders()),
        )
        .style(theme.text()),
        area,
    );
    if state.flows.stage_summary && state.flows.artifact.is_some() && area.height > 2 {
        let rect = Rect::new(
            area.x + 1,
            area.bottom() - 2,
            area.width.saturating_sub(2),
            1,
        );
        frame.render_widget(
            Paragraph::new(if state.flows.debug_submission {
                "[ e Open prepared file ]"
            } else {
                "[ e Open prepared file ] · Copy manually if clipboard copying failed"
            })
            .style(theme.accent()),
            rect,
        );
        state
            .mouse
            .hits
            .add(rect, super::mouse::Target::Footer(Action::Edit), None);
    }
}

#[cfg(test)]
mod tests {
    use super::super::state::{self, Msg};
    use super::*;
    use ratatui::{Terminal, backend::TestBackend, crossterm::event::KeyModifiers, style::Color};

    const STAGE: &[u8] = include_bytes!("../../tests/fixtures/submit/submit_stage.json");
    fn press(state: &mut State, code: KeyCode) -> Vec<Effect> {
        state::update(state, Msg::Key(KeyEvent::new(code, KeyModifiers::NONE)))
    }
    fn plan_fixture() -> Output {
        let fixtures = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/archive_plan_documents.json"
        ))
        .unwrap();
        plan(&serde_json::to_vec(&fixtures[0]).unwrap()).unwrap()
    }
    fn planned(state: &mut State) {
        open(state, "archive");
        state.flows.form = None;
        state.flows.task = None;
        let epoch = state.flows.epoch;
        loaded(
            state,
            Loaded {
                epoch,
                stage: false,
                plan: Some(vec!["archive".into(), "local:p".into(), "--json".into()]),
                result: Ok(plan_fixture()),
            },
        );
    }
    /// R-P03: placeholder states are visible in current fetch results.
    #[test]
    fn placeholder_results_and_hint() {
        let out = fetch(include_bytes!(
            "../report/wire/fixtures/fetch_placeholder.json"
        ))
        .unwrap();
        assert!(
            out.lines
                .iter()
                .any(|s| s == "cses:1: failed, placeholder created")
        );
        let out = fetch(include_bytes!(
            "../report/wire/fixtures/fetch_placeholder_not_requested.json"
        ))
        .unwrap();
        assert!(out.lines.iter().any(|s| s.contains("--create-on-failure")));
        let out = fetch(include_bytes!(
            "../report/wire/fixtures/fetch_contest_placeholders.json"
        ))
        .unwrap();
        assert!(
            out.lines
                .iter()
                .any(|s| s.contains("placeholder not created: fetch_incomplete"))
        );
    }

    #[test]
    fn archive_requires_yes_for_omitted_submission_versions_not_quarantined_notes() {
        let fixtures: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../report/wire/fixtures/archive_plan_documents.json"
        ))
        .unwrap();
        let mut state = State::new(true);
        open(&mut state, "archive");
        state.flows.form = None;
        state.flows.task = None;
        assert!(
            !plan(&serde_json::to_vec(&fixtures[1]).unwrap())
                .unwrap()
                .irreversible
        );
        let mut fixture = fixtures[1].clone();
        fixture["problems"][0]["decision"] = "retire".into();
        assert!(
            !plan(&serde_json::to_vec(&fixture).unwrap())
                .unwrap()
                .irreversible
        );
        fixture["problems"][0]["omissions"][0]["what"] = "submit".into();
        let output = plan(&serde_json::to_vec(&fixture).unwrap()).unwrap();
        assert!(output.irreversible);
        let epoch = state.flows.epoch;
        loaded(
            &mut state,
            Loaded {
                epoch,
                stage: false,
                plan: Some(vec!["archive".into(), "local:p".into(), "--json".into()]),
                result: Ok(output),
            },
        );
        let review = state.flows.archive.as_ref().unwrap();
        assert_eq!(
            review.class,
            super::super::confirmation::Class::Unrecoverable
        );
        assert!(!review.enabled());
        assert!(review.undo.contains("Cannot be undone"));
        assert!(
            review
                .lines
                .iter()
                .any(|line| line.contains("Not in snapshot: 1 submit files"))
        );
        super::super::confirmation::answer(&mut state, true);
        assert!(!state.flows.running);
        for c in "yes".chars() {
            press(&mut state, KeyCode::Char(c));
        }
        assert!(matches!(
            press(&mut state, KeyCode::Enter).as_slice(),
            [Effect::Flows(_)]
        ));
    }
    #[test]
    fn archive_apply_button_applies_the_reviewed_hash() {
        let mut state = State::new(true);
        planned(&mut state);
        assert!(
            state
                .flows
                .lines
                .iter()
                .any(|line| line.contains("2") || line.contains("files"))
        );
        assert!(state.flows.archive.as_ref().unwrap().enabled());
        assert!(!state.flows.archive.as_ref().unwrap().cancel);
        let effects = press(&mut state, KeyCode::Enter);
        let [Effect::Flows(work)] = effects.as_slice() else {
            panic!("expected archive apply")
        };
        let Work::Capture {
            argv, plan: false, ..
        } = work.as_ref()
        else {
            panic!("expected apply, not another plan")
        };
        let binding = argv.iter().position(|arg| arg == "--plan").unwrap();
        assert_eq!(argv[binding + 1], "f".repeat(64));
        assert!(argv.iter().any(|s| s == "--apply"));
        crate::cli::Cli::try_parse_from(
            std::iter::once("cpf").chain(argv.iter().map(String::as_str)),
        )
        .unwrap();
        assert!(state.busy && state.flows.running);
    }
    #[test]
    fn failed_plans_and_stale_loads_cannot_enable_confirmation() {
        let mut state = State::new(true);
        open(&mut state, "archive");
        let epoch = state.flows.epoch;
        loaded(
            &mut state,
            Loaded {
                epoch: epoch.wrapping_sub(1),
                stage: false,
                plan: Some(Vec::new()),
                result: Ok(plan_fixture()),
            },
        );
        assert!(state.flows.archive.is_none());
        loaded(
            &mut state,
            Loaded {
                epoch,
                stage: false,
                plan: Some(Vec::new()),
                result: Ok(Output {
                    irreversible: false,
                    lines: vec!["Refused: busy".into()],
                    hash: None,
                    submit_url: None,
                    artifact: None,
                }),
            },
        );
        assert!(state.flows.archive.is_none());
        assert!(
            state
                .flows
                .lines
                .iter()
                .any(|line| line.contains("Refused"))
        );
    }
    #[test]
    fn starting_other_flows_clears_archive_confirmation() {
        for next in ["stage", "fetch", "form", "palette", "doctor", "capture"] {
            let mut state = State::new(true);
            planned(&mut state);
            assert!(state.flows.archive.is_some());
            match next {
                "stage" => {
                    start_stage(&mut state, vec!["submit-prep".into(), "--events".into()]);
                }
                "fetch" => {
                    open(&mut state, "fetch");
                }
                "form" => {
                    open(&mut state, "test");
                }
                "palette" => {
                    state.palette.input = "fetch https://cses.fi/problemset/task/1".into();
                    from_palette(&mut state);
                }
                "doctor" => {
                    inspect(&mut state);
                }
                _ => {
                    capture(&mut state, vec!["fetch".into()], false);
                }
            }
            assert!(state.flows.archive.is_none(), "{next}");
        }
    }
    #[test]
    fn archive_apply_requires_the_current_confirmation_screen() {
        for other in ["hidden", "stale", "stage"] {
            let mut state = State::new(true);
            planned(&mut state);
            for c in "yes".chars() {
                press(&mut state, KeyCode::Char(c));
            }
            match other {
                "hidden" => state.screen = Screen::Problem,
                "stale" => state.flows.epoch = state.flows.epoch.wrapping_add(1),
                _ => state.flows.stage = true,
            }

            assert!(press(&mut state, KeyCode::Enter).is_empty(), "{other}");
            assert!(!state.busy && !state.flows.running, "{other}");
        }
    }
    #[test]
    fn fetch_capture_diagnostics_appear_once_for_plain_and_structured_output() {
        for (json, stdout, truncated) in [
            (false, b"fetched problems\n".to_vec(), false),
            (
                true,
                include_bytes!("../report/wire/fixtures/fetch.json").to_vec(),
                false,
            ),
            (true, b"invalid document".to_vec(), false),
            (true, b"partial document".to_vec(), true),
        ] {
            let mut argv = vec!["fetch".into()];
            if json {
                argv.push("--json".into());
            }
            let output = Captured {
                stdout,
                stderr: b"fetch diagnostic\n".to_vec(),
                code: Some(8),
                error: Some("capture error".into()),
                stdout_truncated: truncated,
                stderr_truncated: true,
            };
            let result = capture_output(&output, &argv, false);
            for diagnostic in diagnostics(&output) {
                assert_eq!(
                    result
                        .lines
                        .iter()
                        .filter(|line| **line == diagnostic)
                        .count(),
                    1,
                    "{diagnostic}: {:?}",
                    result.lines
                );
            }
            if !json {
                assert_eq!(result.lines, captured_lines(&output));
            } else if !truncated && output.stdout.starts_with(b"{") {
                assert!(result.lines.iter().any(|line| line == "cses:1: committed"));
            }
            assert!(result.hash.is_none());
        }
    }
    #[test]
    fn archive_and_fetch_fixture_documents_explain_results_and_recovery() {
        let fixtures = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/archive_documents.json"
        ))
        .unwrap();
        let result = archive(&serde_json::to_vec(&fixtures[1]).unwrap()).unwrap();
        assert!(
            result
                .lines
                .iter()
                .any(|line| line.contains("--resume") && line.contains("--apply"))
        );
        assert!(result.lines.iter().any(|line| line.contains("--close")));
        let result = fetch(include_bytes!("../report/wire/fixtures/fetch.json")).unwrap();
        assert!(result.lines.iter().any(|line| line == "cses:1: committed"));
        assert!(
            plan(include_bytes!("../report/wire/fixtures/error.json"))
                .unwrap_err()
                .contains("invalid configuration")
        );
        assert!(plan(&vec![b' '; details::CAP as usize + 1]).is_err());
    }
    #[test]
    fn fetch_versions_preserve_saved_page_validation() {
        let mut online = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/fetch.json"
        ))
        .unwrap();
        for schema in [4, 3, 2, 1] {
            online["schema"] = schema.into();
            if schema < 4 {
                online["problems"][0].as_object_mut().unwrap().remove("io");
            }
            if schema == 1 {
                online["problems"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("placeholder");
            }
            let result = fetch(&serde_json::to_vec(&online).unwrap()).unwrap();
            assert!(result.lines.iter().any(|line| line == "cses:1: committed"));
        }
        let mut saved = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/fetch_saved_page.json"
        ))
        .unwrap();
        assert!(fetch(&serde_json::to_vec(&saved).unwrap()).is_ok());
        for schema in [1, 2, 5] {
            saved["schema"] = schema.into();
            assert!(fetch(&serde_json::to_vec(&saved).unwrap()).is_err());
        }
        saved["schema"] = 3.into();
        saved["problems"][0].as_object_mut().unwrap().remove("io");
        assert!(fetch(&serde_json::to_vec(&saved).unwrap()).is_ok());
        saved["schema"] = 4.into();
        saved["problems"][0]["provenance"]["status"] = 200.into();
        assert!(fetch(&serde_json::to_vec(&saved).unwrap()).is_err());
    }
    #[test]
    fn stage_fixture_shows_version_testing_and_clipboard_outcome() {
        let value = crate::report::wire::read::read_json(STAGE).unwrap();
        let result = stage(&value).unwrap().lines.join("\n");
        assert!(result.contains("v-20261124T153012345Z-1a2b3c4d"));
        assert!(result.contains("Artifact test: tested | result passed | 1 tests"));
        assert!(!result.contains("Clipboard:"));
        assert!(result.contains("Copying: not requested (file only)"));
        assert!(result.contains("Preparation: selected"));
        assert!(result.contains("Publication: published"));
        assert!(result.contains("Publication:"));
    }
    #[test]
    fn debug_preparation_result_labels_streamed_and_retained_reports() {
        let mut state = State::new(true);
        state.screen = Screen::Problem;
        state.problem = Some("local:a".into());
        debug_submission(&mut state);
        let report = crate::report::wire::read::read_json(STAGE).unwrap();
        let header = crate::report::wire::encode_event_header(
            "unix",
            crate::report::JobKind::Submit,
            "0.1.0",
            false,
        )
        .unwrap();
        runner(&mut state, RunnerEvent::Line(header));
        let mut started = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/job_started.json"
        ))
        .unwrap();
        started["kind"] = "submit".into();
        runner(
            &mut state,
            RunnerEvent::Line(serde_json::to_vec(&started).unwrap()),
        );
        let id = crate::storage::job::JobId::parse(&state.live.job).unwrap();
        let finish =
            crate::report::wire::job_finished(1, &id, crate::report::JobVerdict::Passed, None, 0)
                .unwrap();
        runner(&mut state, RunnerEvent::Line(finish));
        let line =
            serde_json::to_vec(&serde_json::json!({"event":"report", "report":report})).unwrap();
        runner(&mut state, RunnerEvent::Line(line));
        assert_eq!(state.screen, Screen::Guided);
        assert!(state.flows.title.contains("Debug preparation"));
        assert_eq!(
            state.flows.lines[0],
            "Debug preparation; clipboard was not touched"
        );
        let epoch = state.flows.epoch;
        loaded(
            &mut state,
            Loaded {
                epoch,
                stage: true,
                plan: None,
                result: stage(&report),
            },
        );
        assert_eq!(
            state.flows.lines[0],
            "Debug preparation; clipboard was not touched"
        );
        state.active = false;
        state.screen = Screen::Problem;
        submit(&mut state);
        assert!(!state.flows.debug_submission);
        assert_eq!(state.flows.title, "Prepare submission result");
    }
    #[test]
    fn stage_submit_url_is_visible_and_reaches_the_browser_effect() {
        let mut value = crate::report::wire::read::read_json(STAGE).unwrap();
        value["submission"]["submit_url"] =
            serde_json::from_slice(&crate::report::wire::encode_native_summary(
                std::ffi::OsStr::new("https://example.test/stage"),
                512,
            ))
            .unwrap();
        let output = stage(&value).unwrap();
        let mut state = State::new(true);
        begin(&mut state, "Stage submission");
        let epoch = state.flows.epoch;
        loaded(
            &mut state,
            Loaded {
                epoch,
                stage: true,
                plan: None,
                result: Ok(output),
            },
        );
        assert_eq!(
            state.flows.submit_url.as_deref(),
            Some("https://example.test/stage")
        );
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| crate::ui::view::view(&mut state, frame))
            .unwrap();
        assert!(
            crate::ui::test_support::buffer_text(terminal.backend().buffer())
                .contains("https://example.test/stage")
        );
        let effects = super::super::state::key_update(
            &mut state,
            KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
        );
        assert!(
            matches!(effects.as_slice(), [Effect::OpenUrl(url)] if url == "https://example.test/stage")
        );
    }
    #[test]
    fn clipboard_failure_retains_the_prepared_file_and_its_open_button() {
        use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let mut report = crate::report::wire::read::read_json(STAGE).unwrap();
        report["submission"]["clipboard"] =
            serde_json::json!({"kind":"failed","reason":"io","message":"clipboard unavailable"});
        let output = stage(&report).unwrap();
        let artifact = output.artifact.clone().expect("published artifact");
        assert!(output.lines.iter().any(|line| line.contains("copy failed")));
        let mut state = State::new(true);
        state.screen = Screen::Guided;
        state.problem = Some("local:a".into());
        state.problems.push(doc::Problem {
            id: "local:a".into(),
            name: "a".into(),
            ..Default::default()
        });
        state.live.problem = "local:a".into();
        state.flows.title = "Prepare submission result".into();
        state.flows.stage_summary = true;
        state.flows.artifact = Some(artifact.clone());
        state.flows.lines = output.lines;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 30)).unwrap();
        terminal
            .draw(|frame| super::super::view::view(&mut state, frame))
            .unwrap();
        let text = super::super::test_support::buffer_text(terminal.backend().buffer());
        assert!(text.contains("Open prepared file"));
        let hit = state
            .mouse
            .hits
            .snapshot()
            .into_iter()
            .find(|hit| hit.target == super::super::mouse::Target::Footer(Action::Edit))
            .unwrap();
        let effects = state::update(
            &mut state,
            Msg::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: hit.area.x,
                row: hit.area.y,
                modifiers: KeyModifiers::NONE,
            }),
        );
        assert!(
            matches!(effects.as_slice(), [Effect::LoadPreparedPath(path)] if path == &artifact),
            "effects={effects:?}; note={}",
            state.note
        );
    }
    #[test]
    fn palette_and_form_stage_commands_share_job_admission() {
        let prepared = palette::prepare("submit --no-copy").unwrap();
        assert!(prepared.job && is_stage(&prepared.argv));
        assert!(prepared.argv.iter().any(|arg| arg == "--events"));
        let mut state = State::new(true);
        let effects = palette::execute(&mut state, prepared);
        assert!(state.flows.stage && state.active);
        assert!(matches!(effects.as_slice(), [Effect::Start(_)]));
        assert!(!palette::prepare("submit --source-copy --json").unwrap().job);
        assert!(!is_stage(
            &palette::prepare("test --profile submit-prep").unwrap().argv
        ));
    }
    #[test]
    fn cancelled_archive_cannot_apply_after_stage_submit_recovers_the_job_report() {
        let mut state = State::new(true);
        state.screen = Screen::Problem;
        state.problem = Some("local:a".into());
        planned(&mut state);
        for c in "yes".chars() {
            press(&mut state, KeyCode::Char(c));
        }
        assert!(state.flows.archive.as_ref().unwrap().enabled());
        press(&mut state, KeyCode::Esc);
        assert_eq!(state.screen, Screen::Problem);
        assert!(state.flows.archive.is_none());
        let effects = press(&mut state, KeyCode::Char('u'));
        assert!(state.flows.task.is_none());
        let [Effect::Start(request)] = effects.as_slice() else {
            panic!("expected stage job")
        };
        assert_eq!(
            request.args,
            ["--problem", "local:a", "submit-prep", "--events"].map(std::ffi::OsString::from)
        );
        assert!(state.active && state.flows.stage);
        assert!(state.flows.archive.is_none());
        assert_eq!(state.screen, Screen::Live);
        let header = crate::report::wire::encode_event_header(
            "unix",
            crate::report::JobKind::Submit,
            "0.1.0",
            false,
        )
        .unwrap();
        state::update(&mut state, Msg::Runner(RunnerEvent::Line(header)));
        let mut started = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/job_started.json"
        ))
        .unwrap();
        started["kind"] = "submit".into();
        state::update(
            &mut state,
            Msg::Runner(RunnerEvent::Line(serde_json::to_vec(&started).unwrap())),
        );
        let job = state.live.job.clone();
        let id = crate::storage::job::JobId::parse(&job).unwrap();
        let finish =
            crate::report::wire::job_finished(1, &id, crate::report::JobVerdict::Passed, None, 0)
                .unwrap();
        state::update(&mut state, Msg::Runner(RunnerEvent::Line(finish)));
        let report = crate::report::wire::read::read_json(STAGE).unwrap();
        let line =
            serde_json::to_vec(&serde_json::json!({"event":"report", "report":report})).unwrap();
        state::update(&mut state, Msg::Runner(RunnerEvent::Line(line)));
        assert_eq!(state.screen, Screen::Guided);
        assert!(
            state
                .flows
                .lines
                .iter()
                .any(|line| line.contains("Version:"))
        );
        let effects = state::update(
            &mut state,
            Msg::Runner(RunnerEvent::Exited {
                code: Some(0),
                stderr: ["diagnostic".into()].into(),
            }),
        );
        assert!(!state.active && !state.flows.stage);
        assert!(effects.iter().any(|effect| matches!(effect, Effect::Flows(work) if matches!(work.as_ref(), Work::StageReport { job: loaded, .. } if loaded == &job))));
        let epoch = state.flows.epoch;
        loaded(
            &mut state,
            Loaded {
                epoch,
                stage: true,
                plan: None,
                result: stage(&report),
            },
        );
        assert!(
            state
                .flows
                .lines
                .iter()
                .any(|line| line == "Process exited with code 0")
        );
        assert!(state.flows.lines.iter().any(|line| line == "diagnostic"));
        assert_eq!(state.screen, Screen::Guided);
        assert!(state.flows.archive.is_none());
        assert!(press(&mut state, KeyCode::Enter).is_empty());
        assert!(!state.busy && !state.flows.running);
        press(&mut state, KeyCode::Esc);
        assert_eq!(state.screen, Screen::Problem);
    }
    #[test]
    fn stage_escape_returns_to_previous_screen_without_stopping_the_job() {
        let mut state = State::new(true);
        state.screen = Screen::Problem;
        state.problem = Some("local:a".into());
        press(&mut state, KeyCode::Char('u'));
        assert_eq!(state.screen, Screen::Live);
        assert!(press(&mut state, KeyCode::Char('u')).is_empty());
        press(&mut state, KeyCode::Esc);
        assert_eq!(state.screen, Screen::Problem);
        assert!(state.active);
    }
    #[test]
    fn windows_stage_refusal_and_nonzero_child_diagnostics_remain_inline() {
        let mut state = State::new(true);
        state.screen = Screen::Problem;
        state.problem = Some("local:p".into());
        submit(&mut state);
        let header = crate::report::wire::encode_event_header(
            "windows",
            crate::report::JobKind::Submit,
            "0.1.0",
            false,
        )
        .unwrap();
        runner(&mut state, RunnerEvent::Line(header));
        let mut refusal = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/final_refusal.json"
        ))
        .unwrap();
        refusal["report"]["platform"] = "windows".into();
        refusal["report"]["command"] = "submit_prep".into();
        refusal["report"]["result"]["pre_delivery_exit"]["code"] = 10.into();
        refusal["report"]["refusal"]["class"] = "infrastructure".into();
        refusal["report"]["refusal"]["error"]["kind"] = "infrastructure".into();
        refusal["report"]["refusal"]["error"]["message"] =
            "job commands unavailable on Windows".into();
        runner(
            &mut state,
            RunnerEvent::Line(serde_json::to_vec(&refusal).unwrap()),
        );
        runner(
            &mut state,
            RunnerEvent::Exited {
                code: Some(10),
                stderr: Default::default(),
            },
        );
        assert_eq!(state.screen, Screen::Guided);
        assert!(state.flows.lines.join("\n").contains("Refused:"));
        assert!(
            state
                .flows
                .lines
                .join("\n")
                .contains("Process exited with code 10")
        );
    }
    #[test]
    fn assigned_keys_and_palette_form_respect_text_focus_and_busy_operations() {
        let mut state = State::new(true);
        press(&mut state, KeyCode::Char('F'));
        assert_eq!(
            state.flows.task.as_ref().unwrap().task,
            super::super::task_forms::Task::Fetch
        );
        for c in "https://cses.fi/problemset/task/1?x=y".chars() {
            press(&mut state, KeyCode::Char(c));
        }
        assert!(!state.palette.open && !state.help);
        assert!(
            state.flows.task.as_ref().unwrap().fields[0]
                .value
                .ends_with("?x=y")
        );
        press(&mut state, KeyCode::Esc);
        assert_eq!(state.screen, Screen::Workspace);
        press(&mut state, KeyCode::Char('D'));
        assert!(state.busy && state.flows.running);
        press(&mut state, KeyCode::Esc);
        assert!(press(&mut state, KeyCode::Char('a')).is_empty());
        assert!(state.note.contains("already running"));
        state.busy = false;
        state.flows.running = false;
        palette::open(&mut state);
        state.palette.input = "test --case 'a b' --events".into();
        state::update(
            &mut state,
            Msg::Key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL)),
        );
        assert!(!state.palette.open);
        assert_eq!(state.screen, Screen::Guided);
        assert_eq!(state.flows.form.as_ref().unwrap().command, "test");
    }
    #[test]
    fn interpreted_results_refresh_workspace_and_render_with_bounded_escaped_lines() {
        for (w, h) in [(80, 24), (100, 30), (160, 48)] {
            for no_color in [false, true] {
                for kind in ["archive", "fetch", "stage", "doctor"] {
                    let mut state = State::new(no_color);
                    begin(&mut state, kind);
                    let epoch = state.flows.epoch;
                    let output = match kind {
                        "archive" => plan_fixture(),
                        "fetch" => {
                            fetch(include_bytes!("../report/wire/fixtures/fetch.json")).unwrap()
                        }
                        "stage" => {
                            stage(&crate::report::wire::read::read_json(STAGE).unwrap()).unwrap()
                        }
                        _ => Output {
                            irreversible: false,
                            lines: vec![
                                "[Capabilities]".into(),
                                "[Toolchains]".into(),
                                "[Limits support]".into(),
                                "[Configuration files in effect]".into(),
                            ],
                            hash: None,
                            submit_url: None,
                            artifact: None,
                        },
                    };
                    let effects = loaded(
                        &mut state,
                        Loaded {
                            epoch,
                            stage: false,
                            plan: None,
                            result: Ok(output),
                        },
                    );
                    assert!(effects.iter().any(|e| matches!(e, Effect::LoadWorkspace)));
                    state.flows.lines.extend(captured_lines(&Captured {
                        stdout: b"bad\x1b\xff".to_vec(),
                        code: Some(8),
                        ..Captured::default()
                    }));
                    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
                    terminal
                        .draw(|frame| super::super::view::view(&mut state, frame))
                        .unwrap();
                    let buffer = terminal.backend().buffer();
                    assert_eq!(buffer.content.len(), usize::from(w) * usize::from(h));
                    if no_color {
                        assert!(
                            buffer
                                .content
                                .iter()
                                .all(|cell| cell.fg == Color::Reset && cell.bg == Color::Reset)
                        );
                    }
                    state.flows.scroll = usize::MAX;
                    terminal
                        .draw(|frame| super::super::view::view(&mut state, frame))
                        .unwrap();
                    let text = terminal
                        .backend()
                        .buffer()
                        .content
                        .iter()
                        .map(|c| c.symbol())
                        .collect::<String>();
                    assert!(text.contains(r"\x1B\xFF"));
                }
            }
        }
    }
}
