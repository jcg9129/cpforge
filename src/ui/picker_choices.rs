//! Shared fuzzy chooser, with captured targets and staged multi-selection.
use super::super::{
    documents::{self as doc, clean},
    menu::Captured,
    mouse::{Hits, Target},
    runner::{self, ProcessRunner, Request},
    state::{Effect, Screen, State},
    theme::Theme,
};
use crate::query::fuzzy::{Candidate, Pattern};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
    layout::{Constraint, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Row, Table, TableState},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::AtomicBool,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Status,
    Tags,
    Problem,
    Test,
    RunTests,
    Failure,
}
#[derive(Clone, Debug)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub checked: bool,
}
impl Choice {
    fn new(id: impl Into<String>, label: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            detail: detail.into(),
            checked: false,
        }
    }
    fn text(&self) -> String {
        format!("{} {}", self.label, self.detail)
    }
}
#[derive(Debug)]
pub struct Model {
    pub kind: Kind,
    pub target: Captured,
    pub epoch: u64,
    pub title: String,
    pub query: String,
    pub selected: usize,
    pub rows: Vec<Choice>,
    pub initial: BTreeSet<String>,
    pub query_focus: bool,
    pub loading: bool,
    pub error: Option<String>,
}
#[derive(Debug)]
pub enum Work {
    Load {
        epoch: u64,
        kind: Kind,
        problem: String,
    },
    Mark {
        problem: String,
        status: String,
    },
    Tags {
        problem: String,
        add: Vec<String>,
        remove: Vec<String>,
    },
    Notes(String),
}
#[derive(Debug)]
pub enum Loaded {
    Rows {
        epoch: u64,
        result: doc::Result<Vec<Choice>>,
    },
    Applied(doc::Result<String>),
    Notes(doc::Result<NotesPath>),
}
#[derive(Debug)]
pub struct NotesPath {
    pub path: std::path::PathBuf,
    pub created: bool,
}

impl Model {
    fn multi(&self) -> bool {
        matches!(self.kind, Kind::Tags | Kind::RunTests)
    }
    pub fn visible(&self) -> Vec<usize> {
        matching(
            self.rows.iter().enumerate().map(|(i, row)| (i, row.text())),
            &self.query,
        )
    }
    fn add_name(&self) -> Option<&str> {
        let name = self.query.trim();
        (self.kind == Kind::Tags
            && crate::cli::tag_name(name).is_ok()
            && !self.rows.iter().any(|r| r.id.eq_ignore_ascii_case(name)))
        .then_some(name)
    }
    fn count(&self) -> usize {
        self.visible().len() + usize::from(self.add_name().is_some())
    }
    fn changes(&self) -> (Vec<String>, Vec<String>) {
        let checked: BTreeSet<_> = self
            .rows
            .iter()
            .filter(|r| r.checked)
            .map(|r| r.id.clone())
            .collect();
        (
            checked.difference(&self.initial).cloned().collect(),
            self.initial.difference(&checked).cloned().collect(),
        )
    }
    fn change_line(&self) -> String {
        let (mut add, remove) = self.changes();
        if self.selected == self.visible().len()
            && let Some(name) = self.add_name()
        {
            add.push(name.into());
            add.sort();
        }
        let line = add
            .iter()
            .map(|s| format!("+{s}"))
            .chain(remove.iter().map(|s| format!("-{s}")))
            .collect::<Vec<_>>()
            .join(" ");
        if line.is_empty() {
            "No tag changes".into()
        } else {
            format!("Changes: {line}")
        }
    }
    fn toggle(&mut self) {
        if let Some(index) = self.visible().get(self.selected).copied() {
            self.rows[index].checked = !self.rows[index].checked;
        } else if let Some(name) = self.add_name().map(str::to_owned) {
            let mut row = Choice::new(&name, &name, "new tag");
            row.checked = true;
            self.rows.push(row);
            self.query.clear();
            self.selected = 0;
        }
    }
    fn navigate(&mut self, code: KeyCode, page: usize) -> bool {
        let last = self.count().saturating_sub(1);
        self.selected = match code {
            KeyCode::Up => self.selected.saturating_sub(1),
            KeyCode::Down => (self.selected + 1).min(last),
            KeyCode::PageUp => self.selected.saturating_sub(page),
            KeyCode::PageDown => self.selected.saturating_add(page).min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            _ => return false,
        };
        true
    }
    fn empty(&self) -> String {
        let noun = match self.kind {
            Kind::Status => "statuses",
            Kind::Tags => "tags",
            Kind::Problem => "problems",
            Kind::Test | Kind::RunTests => "tests",
            Kind::Failure => "failures",
        };
        format!("No {noun} match \"{}\"", clean(&self.query))
    }
}
fn effect(work: Work) -> Effect {
    Effect::Picker(Box::new(work))
}

pub fn open(state: &mut State, kind: Kind) -> Vec<Effect> {
    let target = Captured::new(state);
    let problem = target.problem.clone().unwrap_or_default();
    state.picker_epoch = state.picker_epoch.wrapping_add(1);
    let title = match kind {
        Kind::Status => format!("Set status of {}", super::super::format::name(&problem)),
        Kind::Tags => format!("Edit tags of {}", super::super::format::name(&problem)),
        Kind::Problem => "Go to problem".into(),
        Kind::Test => format!("Go to test of {}", super::super::format::name(&problem)),
        Kind::RunTests => format!("Run tests of {}", super::super::format::name(&problem)),
        Kind::Failure => format!(
            "Go to stress failure of {}",
            super::super::format::name(&problem)
        ),
    };
    let mut model = Model {
        kind,
        target,
        epoch: state.picker_epoch,
        title,
        query: String::new(),
        selected: 0,
        rows: Vec::new(),
        initial: BTreeSet::new(),
        query_focus: true,
        loading: false,
        error: None,
    };
    match kind {
        Kind::Status => {
            if let Some(p) = state.problems.iter().find(|p| p.id == problem) {
                model.initial.insert(p.workflow.clone());
            }
            model.loading = true;
        }
        Kind::Tags => {
            let mut counts: BTreeMap<String, (String, usize)> = BTreeMap::new();
            for p in &state.problems {
                for tag in &p.tags {
                    let entry = counts
                        .entry(tag.to_ascii_lowercase())
                        .or_insert_with(|| (tag.clone(), 0));
                    entry.1 += 1;
                }
            }
            if let Some(p) = state.problems.iter().find(|p| p.id == problem) {
                model.initial.extend(p.tags.clone());
            }
            for (_, (tag, count)) in counts {
                let id = model
                    .initial
                    .iter()
                    .find(|t| t.eq_ignore_ascii_case(&tag))
                    .cloned()
                    .unwrap_or(tag);
                let mut row = Choice::new(
                    &id,
                    &id,
                    format!("{count} problem{}", if count == 1 { "" } else { "s" }),
                );
                row.checked = model.initial.contains(&id);
                model.rows.push(row);
            }
        }
        Kind::Problem => {
            model.rows = state
                .problems
                .iter()
                .map(|p| {
                    Choice::new(
                        &p.id,
                        format!("{}  {}", p.name, p.title.as_deref().unwrap_or("")),
                        format!("{}  {}  {}", p.id, p.contests.join(", "), p.workflow),
                    )
                })
                .collect();
        }
        Kind::Test => {
            if let Some(report) = state.report() {
                model.target.job = Some(report.job.clone());
                model.rows = report
                    .tests
                    .iter()
                    .map(|t| {
                        Choice::new(
                            &t.id,
                            &t.id,
                            format!("{}  {}  {}", t.group, t.display, t.verdict),
                        )
                    })
                    .collect();
            }
        }
        Kind::RunTests => model.loading = true,
        Kind::Failure => {
            model.rows = state
                .stress
                .listing
                .failures
                .iter()
                .filter_map(|f| {
                    f.id.as_ref().map(|id| {
                        Choice::new(
                            id,
                            format!(
                                "seed {}",
                                f.seed.map_or_else(|| "?".into(), |n| n.to_string())
                            ),
                            format!("{}  {}  {}", f.verdict, f.class, id),
                        )
                    })
                })
                .collect();
        }
    }
    let effects = if model.loading {
        vec![effect(Work::Load {
            epoch: model.epoch,
            kind,
            problem,
        })]
    } else {
        Vec::new()
    };
    state.bindings.clear_pending();
    state.picker = Some(Box::new(model));
    state.dirty = true;
    effects
}

pub fn notes(state: &mut State) -> Vec<Effect> {
    let Some(problem) = Captured::new(state).problem else {
        return Vec::new();
    };
    state.busy = true;
    state.note =
        "Opening notes in the configured editor; creates the normal template if absent…".into();
    vec![effect(Work::Notes(problem))]
}
pub fn key(state: &mut State, key: KeyEvent) -> Vec<Effect> {
    let page = usize::from(state.size.1.saturating_sub(2).min(24).saturating_sub(6)).max(1);
    let Some(model) = state.picker.as_mut() else {
        return Vec::new();
    };
    state.dirty = true;
    if model.navigate(key.code, page) {
        model.query_focus = false;
        return Vec::new();
    }
    match key.code {
        KeyCode::Esc => {
            state.picker = None;
        }
        KeyCode::Enter => return choose(state, false),
        KeyCode::Tab => model.query_focus = !model.query_focus,
        KeyCode::Char('s')
            if model.kind == Kind::Problem && !model.query_focus && key.modifiers.is_empty() =>
        {
            return choose(state, true);
        }
        KeyCode::Char(' ') if model.multi() => model.toggle(),
        KeyCode::Backspace => {
            model.query.pop();
            model.query_focus = true;
            model.selected = 0;
        }
        KeyCode::Char(c)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                && model.query.len() < 8192 =>
        {
            model.query.push(c);
            model.query_focus = true;
            model.selected = 0;
        }
        _ => {}
    }
    Vec::new()
}
fn choose(state: &mut State, switch: bool) -> Vec<Effect> {
    let Some(mut model) = state.picker.take() else {
        return Vec::new();
    };
    if model.loading || model.error.is_some() {
        state.picker = Some(model);
        return Vec::new();
    }
    if model.kind == Kind::Tags
        && model.selected == model.visible().len()
        && model.add_name().is_some()
    {
        model.toggle();
    }
    let problem = model.target.problem.clone().unwrap_or_default();
    let row = model
        .visible()
        .get(model.selected)
        .map(|i| model.rows[*i].clone());
    if !model.multi() && row.is_none() {
        state.picker = Some(model);
        return Vec::new();
    }
    let mut effects = Vec::new();
    match model.kind {
        Kind::Tags => {
            let (add, remove) = model.changes();
            if !add.is_empty() || !remove.is_empty() {
                state.busy = true;
                effects.push(effect(Work::Tags {
                    problem,
                    add,
                    remove,
                }));
            }
        }
        Kind::RunTests => {
            let cases: Vec<_> = model
                .rows
                .iter()
                .filter(|r| r.checked)
                .map(|r| r.id.clone())
                .collect();
            if cases.is_empty() {
                model.error = None;
                state.note = "Choose at least one test".into();
                state.picker = Some(model);
                return Vec::new();
            }
            if state.active || state.busy {
                state.note = "A job or operation is already running".into();
                return Vec::new();
            }
            return state.start_tests(Request::tests(problem, &cases), &cases);
        }
        Kind::Status => {
            if let Some(row) = row {
                state.busy = true;
                effects.push(effect(Work::Mark {
                    problem,
                    status: row.id,
                }));
            }
        }
        Kind::Problem => {
            if let Some(row) = row {
                if switch {
                    return vec![Effect::Switch(row.id)];
                }
                state.problem = Some(row.id.clone());
                state.history.shown = None;
                state.screen = Screen::Problem;
                state.test_selected = 0;
                state.keep_test = None;
                if !state.reports.contains_key(&row.id) && state.pending.insert(row.id.clone()) {
                    effects.push(Effect::LoadReport {
                        problem: row.id,
                        job: None,
                    });
                }
            }
        }
        Kind::Test => {
            if let Some(row) = row {
                if let Some(position) = state
                    .report()
                    .filter(|r| Some(&r.job) == model.target.job.as_ref() && r.problem == problem)
                    .and_then(|r| r.tests.iter().position(|t| t.id == row.id))
                {
                    state.test_selected = position;
                    state.detail = None;
                    state.detail_pending = None;
                    state.detail_scroll = 0;
                    state.detail_focused = false;
                } else {
                    state.note = "The captured test is no longer available".into();
                }
            }
        }
        Kind::Failure => {
            if let Some(row) = row {
                if state.stress.problem == problem
                    && let Some(position) = state
                        .stress
                        .listing
                        .failures
                        .iter()
                        .position(|f| f.id.as_ref() == Some(&row.id))
                {
                    state.stress.selected = position;
                    state.stress.detail = None;
                    state.stress.detail_pending = None;
                    state.stress.detail_focus = false;
                } else {
                    state.note = "The captured failure is no longer available".into();
                }
            }
        }
    }
    state.dirty = true;
    effects
}

pub fn loaded(state: &mut State, loaded: Loaded) -> Vec<Effect> {
    state.dirty = true;
    match loaded {
        Loaded::Rows { epoch, result } => {
            if let Some(model) = state.picker.as_mut().filter(|m| m.epoch == epoch) {
                model.loading = false;
                match result {
                    Ok(mut rows) => {
                        for row in &mut rows {
                            if model.kind == Kind::Status && model.initial.contains(&row.id) {
                                row.detail.push_str(" · current");
                            }
                            if model.kind == Kind::RunTests {
                                if let Some(report) = state
                                    .reports
                                    .get(model.target.problem.as_deref().unwrap_or_default())
                                    && let Some(test) = report.tests.iter().find(|t| t.id == row.id)
                                {
                                    row.detail
                                        .push_str(&format!(" · {} {}", test.display, test.verdict));
                                }
                            }
                        }
                        model.rows = rows;
                    }
                    Err(error) => model.error = Some(error),
                }
            }
        }
        Loaded::Applied(result) => {
            state.busy = false;
            state.note = result.unwrap_or_else(|e| e);
            return vec![Effect::LoadWorkspace];
        }
        Loaded::Notes(_) if state.quit => {
            state.busy = false;
        }
        Loaded::Notes(result) => match result {
            Ok(notes) => {
                let note = if notes.created {
                    "Created notes from the normal template and opened in the configured editor"
                } else {
                    "Opened existing notes in the configured editor"
                };
                state.note = note.into();
                state.editor_note = Some(note.into());
                return vec![Effect::Suspend(super::super::runner::Foreground::Editor(
                    notes.path,
                ))];
            }
            Err(error) => {
                state.busy = false;
                state.note = error;
            }
        },
    }
    Vec::new()
}

pub fn work(runner: &ProcessRunner, work: Work, stop: &AtomicBool) -> Loaded {
    let root = || crate::workspace::find_root(&runner.cwd).map_err(|e| e.to_string());
    match work {
        Work::Load {
            epoch,
            kind,
            problem,
        } => Loaded::Rows {
            epoch,
            result: (|| {
                if kind == Kind::Status {
                    return crate::organisation::status_values(
                        &root()?,
                        runner.cwd.clone(),
                        runner.config.clone(),
                        false,
                    )
                    .map_err(|e| e.to_string())
                    .map(|values| {
                        values
                            .into_iter()
                            .map(|id| {
                                let meaning = match id.as_str() {
                                    "new" => "Not started",
                                    "in-progress" => "Currently working on this problem",
                                    "solved" => "Solved; records the first solved date",
                                    "skipped" => "Set aside for later",
                                    _ => "Custom workspace status",
                                };
                                Choice::new(&id, &id, meaning)
                            })
                            .collect()
                    });
                }
                let selected = crate::selection::resolve(&root()?, &runner.cwd, Some(&problem))
                    .map_err(|e| e.to_string())?;
                let catalog = crate::tests_store::TestStore::new(selected.dir).catalog()?;
                Ok(catalog
                    .entries
                    .into_iter()
                    .filter(|t| t.enabled)
                    .map(|t| {
                        let mut row = Choice::new(
                            t.id.as_str(),
                            t.id.as_str(),
                            format!("{}  {}", t.group.as_deref().unwrap_or(""), t.input),
                        );
                        row.checked = true;
                        row
                    })
                    .collect())
            })(),
        },
        Work::Mark { problem, status } => {
            let request = Request {
                problem: None,
                args: vec!["mark".into(), problem.clone().into(), status.clone().into()],
            };
            Loaded::Applied(command(runner, request, stop).map(|output| {
                if output.is_empty() {
                    format!("{}: status {status}", super::super::format::name(&problem))
                } else {
                    output.replace('\n', " · ")
                }
            }))
        }
        Work::Tags {
            problem,
            add,
            remove,
        } => Loaded::Applied(
            crate::organisation::run_at(
                runner.cwd.clone(),
                &problem,
                crate::organisation::Operation::TagChanges {
                    add: &add,
                    remove: &remove,
                },
                runner.config.clone(),
            )
            .map(|lines| lines.join(" · "))
            .map_err(|e| e.to_string()),
        ),
        Work::Notes(problem) => Loaded::Notes((|| {
            let request = Request::document("notes", Some(problem));
            let bytes = runner::document_until(runner, request, stop)?;
            notes_path(&bytes)
        })()),
    }
}
fn notes_path(bytes: &[u8]) -> doc::Result<NotesPath> {
    let value = crate::report::wire::read::read_json(bytes).map_err(|e| e.to_string())?;
    doc::envelope(&value, "notes")?;
    let state = doc::text(doc::member(&value, "state")?)?;
    if !matches!(state, "created" | "existing") {
        return Err("Notes are not a regular file".into());
    }
    let bytes = serde_json::to_vec(doc::member(&value, "path")?).map_err(|e| e.to_string())?;
    let path = crate::report::wire::decode_native(&bytes)
        .map(std::path::PathBuf::from)
        .map_err(|e| e.to_string())?;
    Ok(NotesPath {
        path,
        created: state == "created",
    })
}

fn command(runner: &ProcessRunner, request: Request, stop: &AtomicBool) -> doc::Result<String> {
    let captured = runner::capture_until(runner, request, stop)?;
    if let Some(error) = captured.error {
        return Err(error);
    }
    if captured.code != Some(0) {
        return Err(String::from_utf8_lossy(&captured.stderr).trim().into());
    }
    Ok(String::from_utf8_lossy(&captured.stderr).trim().into())
}

fn highlighted(text: &str, pattern: &Pattern, theme: Theme) -> Line<'static> {
    let text = clean(text);
    let matched = pattern.indices(&text);
    Line::from(
        text.chars()
            .enumerate()
            .map(|(i, c)| {
                Span::styled(
                    c.to_string(),
                    if matched.binary_search(&i).is_ok() {
                        theme.accent()
                    } else {
                        theme.text()
                    },
                )
            })
            .collect::<Vec<_>>(),
    )
}
/// Shared fuzzy ranking for task-form choices and the workspace pickers.
pub fn matching(values: impl IntoIterator<Item = (usize, String)>, query: &str) -> Vec<usize> {
    let pattern = Pattern::new(query);
    let mut rows: Vec<_> = values
        .into_iter()
        .filter_map(|(i, value)| {
            pattern
                .score(&Candidate::new(&value))
                .map(|score| (i, score))
        })
        .collect();
    rows.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    rows.into_iter().map(|(i, _)| i).collect()
}

/// Reused by the standalone switch picker and every workspace chooser.
pub struct Rows<'a> {
    pub rows: &'a [Choice],
    pub selected: usize,
    pub query: &'a str,
    pub multi: bool,
    pub target: Target,
}
pub fn draw_rows(frame: &mut Frame<'_>, area: Rect, view: Rows<'_>, hits: &Hits, theme: Theme) {
    let Rows {
        rows,
        selected,
        query,
        multi,
        target,
    } = view;
    let pattern = Pattern::new(query);
    let items = rows.iter().map(|row| {
        Row::new(vec![
            Line::from(if multi {
                if row.checked { "[x]" } else { "[ ]" }
            } else {
                ""
            }),
            highlighted(&row.label, &pattern, theme),
            highlighted(&row.detail, &pattern, theme),
        ])
    });
    let mut selection = TableState::default().with_selected((!rows.is_empty()).then_some(selected));
    frame.render_stateful_widget(
        Table::new(
            items,
            [
                Constraint::Length(if multi { 3 } else { 0 }),
                Constraint::Percentage(48),
                Constraint::Min(1),
            ],
        )
        .column_spacing(2)
        .row_highlight_style(theme.selection())
        .highlight_symbol("> "),
        area,
        &mut selection,
    );
    hits.rows(area, target, selection.offset()..rows.len());
}
pub fn draw(state: &State, frame: &mut Frame<'_>, area: Rect, theme: Theme) {
    let Some(model) = &state.picker else { return };
    let width = area.width.saturating_sub(4).min(110);
    let height = area.height.saturating_sub(2).min(24);
    let popup = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Block::default()
            .title(format!(" {} ", clean(&model.title)))
            .borders(Borders::ALL)
            .border_set(theme.borders())
            .style(theme.text())
            .border_style(theme.border()),
        popup,
    );
    let inner = super::super::mouse::inner(popup);
    // Block the underlying screen even in blank parts of the popup.
    state.mouse.hits.add(area, Target::Picker, None);
    if inner.height == 0 {
        return;
    }
    let filter_area = Rect::new(inner.x, inner.y, inner.width, 1);
    frame.render_widget(
        Paragraph::new(format!("Filter: {}", clean(&model.query))).style(if model.query_focus {
            theme.accent()
        } else {
            theme.text()
        }),
        filter_area,
    );
    state
        .mouse
        .hits
        .add(filter_area, Target::PickerFilter, None);
    let body = Rect::new(
        inner.x,
        inner.y + 1,
        inner.width,
        inner.height.saturating_sub(4),
    );
    let mut rows: Vec<_> = model
        .visible()
        .into_iter()
        .map(|i| model.rows[i].clone())
        .collect();
    if let Some(name) = model.add_name() {
        rows.push(Choice::new(
            name,
            format!("Add tag \"{name}\""),
            "Space or click to stage; Enter applies",
        ));
    }
    if rows.is_empty() || model.loading || model.error.is_some() {
        let message = if model.loading {
            "Loading choices…".into()
        } else {
            model.error.clone().unwrap_or_else(|| model.empty())
        };
        frame.render_widget(Paragraph::new(message).style(theme.dim()), body);
    } else {
        draw_rows(
            frame,
            body,
            Rows {
                rows: &rows,
                selected: model.selected,
                query: &model.query,
                multi: model.multi(),
                target: Target::Picker,
            },
            &state.mouse.hits,
            theme,
        );
    }
    let note = match model.kind {
        Kind::Tags => model.change_line(),
        Kind::Problem => {
            "Enter opens Problem for viewing only; workspace selection stays unchanged".into()
        }
        Kind::RunTests => format!(
            "{} tests selected · choose at least one to run",
            model.rows.iter().filter(|r| r.checked).count()
        ),
        _ => "Moving never acts; choose a row to continue".into(),
    };
    let y = inner.bottom().saturating_sub(2);
    frame.render_widget(
        Paragraph::new(note).style(theme.dim()),
        Rect::new(inner.x, y, inner.width, 1),
    );
    let buttons = if model.multi() {
        "[Enter apply] [Esc cancel] · Space toggles"
    } else {
        "[Enter choose] [Esc cancel]"
    };
    frame.render_widget(
        Paragraph::new(buttons).style(theme.accent()),
        Rect::new(inner.x, y + 1, inner.width, 1),
    );
    state.mouse.hits.add(
        Rect::new(inner.x, y + 1, 14.min(inner.width), 1),
        Target::PickerAccept,
        None,
    );
    state.mouse.hits.add(
        Rect::new(
            inner.x + 15,
            y + 1,
            12.min(inner.width.saturating_sub(15)),
            1,
        ),
        Target::PickerCancel,
        None,
    );
    if model.kind == Kind::Problem {
        let x = inner.x + 30;
        let rect = Rect::new(x, y + 1, inner.width.saturating_sub(30), 1);
        frame.render_widget(
            Paragraph::new("[s switch · Tab list/filter]").style(theme.accent()),
            rect,
        );
        state.mouse.hits.add(rect, Target::PickerSwitch, None);
    }
}
pub fn mouse(state: &mut State, event: MouseEvent) -> Vec<Effect> {
    let Some(hit) = state.mouse.hits.at(event.column, event.row) else {
        return Vec::new();
    };
    if event.kind == MouseEventKind::Down(MouseButton::Left) {
        match hit.target {
            Target::PickerFilter => {
                if let Some(model) = state.picker.as_mut() {
                    model.query_focus = true;
                }
                state.dirty = true;
                return Vec::new();
            }
            Target::PickerCancel => {
                state.picker = None;
                state.dirty = true;
                return Vec::new();
            }
            Target::PickerAccept => return choose(state, false),
            Target::PickerSwitch => return choose(state, true),
            _ => {}
        }
    }
    let Some(model) = state.picker.as_mut() else {
        return Vec::new();
    };
    if hit.target != Target::Picker {
        return Vec::new();
    }
    match event.kind {
        MouseEventKind::ScrollDown => {
            model.navigate(KeyCode::Down, 1);
        }
        MouseEventKind::ScrollUp => {
            model.navigate(KeyCode::Up, 1);
        }
        MouseEventKind::Moved | MouseEventKind::Down(MouseButton::Left) => {
            if let Some(index) = hit.index {
                model.selected = index;
                if event.kind == MouseEventKind::Down(MouseButton::Left) {
                    if model.multi() {
                        model.toggle();
                    } else {
                        return choose(state, false);
                    }
                }
            }
        }
        _ => {}
    }
    state.dirty = true;
    Vec::new()
}

#[cfg(test)]
#[path = "picker_choices_tests.rs"]
mod tests;
