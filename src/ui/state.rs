//! Pure Elm-style state transitions; all I/O is described by Effects.
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::time::Instant;

use super::actions::{Action, Context, KeyMap};
use super::details::Detail;

use super::documents::{self as doc, Problem, Report, Run};
use super::events::{Event, Reader};
use super::runner::{Foreground, Request, RunnerEvent};

pub use crate::config::key_context::Screen;

/// Sidebar group for problems in no workspace contest. Contest names are
/// lowercase without spaces, so it cannot collide with a contest.
pub(crate) const UNGROUPED: &str = "No contest";

#[derive(Clone, Debug)]
pub enum WorkspaceRow {
    Contest(String),
    Problem(usize),
}
#[derive(Debug, Default)]
pub struct LiveRow {
    pub position: Option<String>,
    pub started: Option<Instant>,
    pub phase: String,
    pub role: String,
    pub summary: Option<Run>,
}
#[derive(Debug, Default)]
pub struct Live {
    pub started: Option<Instant>,
    pub reader: Reader,
    pub job: String,
    pub problem: String,
    // Only this child's stream can associate a refusal with its request.
    pub refusal_seen: bool,
    pub rows: BTreeMap<String, LiveRow>,
    pub runs: BTreeMap<String, (String, String)>,
    pub done: u32,
    pub total: u32,
    pub cancels: u32,
}
#[derive(Debug)]
pub struct State {
    pub judge_limits: crate::config::judge_limits::Overrides,
    pub bindings: super::bindings::Bindings,
    pub mouse: super::mouse::Mouse,
    pub ascii: bool,
    pub hyperlinks: bool,
    pub links: super::hyperlinks::Links,
    pub truecolor: bool,
    pub theme: super::theme::Theme,
    pub timeline: Box<super::transcript_state::Timeline>,
    pub watch: Box<super::watch::Model>,
    pub screen: Screen,
    pub problems: Vec<Problem>,
    pub contest_members: Option<BTreeSet<String>>,
    pub reports: BTreeMap<String, Box<Report>>,
    pub notes: BTreeMap<String, String>,
    pub pending: BTreeSet<String>,
    pub collapsed: BTreeSet<String>,
    /// Highlighted workspace row; independent of viewing and workspace selection.
    pub selected: usize,
    pub test_selected: usize,
    pub problem: Option<String>,
    pub workspace_selection: Option<String>,
    pub filter: String,
    pub filtering: bool,
    accepted_filter: String,
    pub help: bool,
    pub menu: Option<Box<super::menu::Menu>>,
    pub picker: Option<Box<super::picker::choices::Model>>,
    pub picker_epoch: u64,
    pub work_tab_count: usize,
    pub work_tab_index: usize,
    pub live: Box<Live>,
    /// Freeze display-only live timing for guide captures in fixture builds.
    #[cfg(any(test, feature = "http-test-hooks"))]
    pub capture_live: bool,
    pub stress: Box<super::stress::Model>,
    pub active: bool,
    pub quit: bool,
    pub confirmation_answered: bool,
    pub dirty: bool,
    pub note: String,
    pub size: (u16, u16),
    pub no_color: bool,
    pub tab: usize,
    pub unified: bool,
    pub whitespace: bool,
    pub detail_scroll: usize,
    // Vertical offsets count displayed lines, including both halves of a
    // changed unified row. The view records the usable viewport each render.
    pub detail_height: usize,
    pub detail_width: usize,
    pub detail_horizontal: usize,
    pub detail_reveal: bool,
    pub detail_focused: bool,
    pub detail: Option<(String, Box<Detail>)>,
    pub detail_pending: Option<String>,
    pub keep_test: Option<String>,
    pub stderr: VecDeque<String>,
    pub logs: bool,
    pub submission: Option<doc::Submission>,
    pub busy: bool,
    pub editor_pending: bool,
    pub editor_note: Option<String>,
    pub history: Box<super::history::History>,
    pub palette: Box<super::palette::Palette>,
    pub flows: Box<super::flows::Model>,
}
impl State {
    pub fn live_elapsed(&self, start: Instant) -> std::time::Duration {
        #[cfg(any(test, feature = "http-test-hooks"))]
        if self.capture_live {
            return std::time::Duration::from_millis(125);
        }
        start.elapsed()
    }

    #[cfg(test)]
    pub fn new(no_color: bool) -> Self {
        Self::with_theme(super::theme::Theme::new(no_color))
    }

    pub fn with_theme(theme: super::theme::Theme) -> Self {
        let no_color = theme.no_color;
        Self {
            judge_limits: Default::default(),
            bindings: super::bindings::Bindings::default(),
            mouse: super::mouse::Mouse::default(),
            ascii: theme.ascii,
            hyperlinks: true,
            links: Default::default(),
            truecolor: theme.truecolor,
            theme,
            timeline: Box::default(),
            watch: Box::default(),
            screen: Screen::Workspace,
            problems: Vec::new(),
            contest_members: None,
            reports: BTreeMap::new(),
            notes: BTreeMap::new(),
            pending: BTreeSet::new(),
            collapsed: BTreeSet::new(),
            selected: 0,
            test_selected: 0,
            problem: None,
            workspace_selection: None,
            filter: String::new(),
            filtering: false,
            accepted_filter: String::new(),
            help: false,
            menu: None,
            picker: None,
            picker_epoch: 0,
            work_tab_count: 1,
            work_tab_index: 0,
            live: Box::default(),
            #[cfg(any(test, feature = "http-test-hooks"))]
            capture_live: false,
            stress: Box::default(),
            active: false,
            quit: false,
            confirmation_answered: false,
            dirty: true,
            note: "Loading workspace...".into(),
            size: (80, 24),
            no_color,
            tab: 0,
            unified: false,
            whitespace: false,
            detail_scroll: 0,
            detail_height: 0,
            detail_width: 0,
            detail_horizontal: 0,
            detail_reveal: false,
            detail_focused: false,
            detail: None,
            detail_pending: None,
            keep_test: None,
            stderr: VecDeque::new(),
            logs: false,
            submission: None,
            busy: false,
            editor_pending: false,
            editor_note: None,
            history: Box::default(),
            palette: Box::default(),
            flows: Box::default(),
        }
    }
    pub fn filter_error(&self) -> Option<crate::query::Error> {
        crate::query::Query::problems(&self.filter).err()
    }
    fn accept_filter(&mut self) {
        if self.filter_error().is_none() {
            self.accepted_filter.clone_from(&self.filter);
        }
    }
    pub fn rows(&self) -> Vec<WorkspaceRow> {
        let query = crate::query::Query::problems(&self.filter).unwrap_or_else(|_| {
            crate::query::Query::problems(&self.accepted_filter).expect("accepted query")
        });
        let zone = crate::organisation_dates::zone_for_dates(query.has_dates);
        let mut contests: BTreeMap<String, Vec<(usize, i64)>> = BTreeMap::new();
        for (i, p) in self.problems.iter().enumerate() {
            if self
                .contest_members
                .as_ref()
                .is_some_and(|members| !members.contains(&p.id))
            {
                continue;
            }
            let score = query.score(&p.query_item(), &zone);
            let names = if p.contests.is_empty() {
                vec![UNGROUPED.into()]
            } else {
                p.contests.clone()
            };
            for name in names {
                if let Some(score) = score.or_else(|| query.plain_score(&name)) {
                    contests.entry(name).or_default().push((i, score));
                }
            }
        }
        let mut groups = contests.into_iter().collect::<Vec<_>>();
        // Problems in no workspace contest follow the contests.
        if let Some(at) = groups.iter().position(|(name, _)| name == UNGROUPED) {
            let ungrouped = groups.remove(at);
            groups.push(ungrouped);
        }
        if query.has_words {
            for (_, members) in &mut groups {
                members.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
            }
            groups.sort_by_key(|(_, members)| {
                std::cmp::Reverse(members.iter().map(|(_, score)| *score).max().unwrap_or(0))
            });
        }
        let mut rows = Vec::new();
        for (contest, problems) in groups {
            let collapsed = self.collapsed.contains(&contest);
            rows.push(WorkspaceRow::Contest(contest));
            if !collapsed {
                rows.extend(
                    problems
                        .into_iter()
                        .map(|(index, _)| WorkspaceRow::Problem(index)),
                );
            }
        }
        rows
    }
    pub fn selected_problem(&self) -> Option<&Problem> {
        match self.rows().get(self.selected)? {
            WorkspaceRow::Problem(i) => self.problems.get(*i),
            _ => None,
        }
    }
    pub fn report(&self) -> Option<&Report> {
        if let Some(report) = &self.history.shown {
            return Some(report);
        }
        self.problem
            .as_ref()
            .and_then(|p| self.reports.get(p))
            .map(Box::as_ref)
    }
    fn reload_report(&mut self, problem: String, job: Option<String>) -> Effect {
        self.remember_test();
        self.reports.remove(&problem);
        self.notes.remove(&problem);
        self.pending.insert(problem.clone());
        Effect::LoadReport { problem, job }
    }
    fn remember_test(&mut self) {
        if self.screen == Screen::Problem && self.report().is_some() {
            self.keep_test = self
                .report()
                .and_then(|r| r.tests.get(self.test_selected))
                .map(|t| t.id.clone());
        }
    }
    fn select_report(&mut self, report: &Report) {
        self.test_selected = self
            .keep_test
            .as_ref()
            .and_then(|id| report.tests.iter().position(|t| &t.id == id))
            .unwrap_or(0);
    }
    fn finish_note(&mut self, report: &Report) {
        if report.job.is_empty() {
            self.note.clone_from(&report.summary);
            return;
        }
        self.note = format!(
            "{} | {} tests | {}",
            super::format::human(&report.verdict),
            report.tests.len(),
            super::format::duration(Some(report.elapsed_us))
        );
    }
    pub fn detail_key(&self) -> Option<String> {
        let report = self.report()?;
        let test = report.tests.get(self.test_selected)?;
        Some(format!("{}:{}:{}", report.job, test.id, self.tab))
    }
    pub fn current_detail(&self) -> Option<&Detail> {
        let (key, detail) = self.detail.as_ref()?;
        (self.detail_key().as_ref() == Some(key)).then_some(detail)
    }
    pub fn record_detail_viewport(&mut self, height: usize, width: usize) {
        self.detail_height = height;
        self.detail_width = width;
        if self.detail_reveal && width > 0 && self.current_detail().is_some() {
            let column = self
                .report()
                .and_then(|report| report.tests.get(self.test_selected))
                .and_then(|test| {
                    self.current_detail()?
                        .difference_column(&test.first_difference, self.whitespace)
                })
                .unwrap_or(0)
                .saturating_add(if self.unified { 6 } else { 5 });
            self.detail_horizontal =
                if self.tab == 0 && column >= self.detail_width.saturating_sub(1) {
                    column.saturating_sub(4)
                } else {
                    0
                };
            self.detail_reveal = false;
        }
    }
    pub(super) fn scroll_detail(&mut self, down: bool, step: usize) {
        let len = self.current_detail().map_or(0, |detail| {
            if self.tab == 0 {
                detail.display_rows(self.unified).count()
            } else {
                detail.expected.lines.len()
            }
        });
        self.detail_scroll = if down {
            self.detail_scroll
                .saturating_add(step)
                .min(len.saturating_sub(1))
        } else {
            self.detail_scroll.saturating_sub(step)
        };
    }
    fn load_detail(&mut self) -> Option<Effect> {
        if self.quit || self.screen != Screen::Problem || self.tab == 4 {
            return None;
        }
        let key = self.detail_key()?;
        if self
            .detail
            .as_ref()
            .is_some_and(|(loaded, _)| loaded == &key)
            || self.detail_pending.as_ref() == Some(&key)
        {
            return None;
        }
        let report = self.report()?;
        let test = Box::new(report.tests.get(self.test_selected)?.clone());
        let job = report.job.clone();
        self.detail_pending = Some(key.clone());
        Some(Effect::LoadDetail {
            key,
            job,
            test,
            tab: self.tab,
        })
    }
    pub(super) fn start_tests(&mut self, request: Request, cases: &[String]) -> Vec<Effect> {
        self.remember_test();
        self.history.shown = None;
        self.problem.clone_from(&request.problem);
        self.active = true;
        self.screen = Screen::Live;
        *self.live = Live::default();
        self.live.started = Some(Instant::now());
        self.live.problem = request.problem.clone().unwrap_or_default();
        self.note.clear();
        self.test_selected = 0;
        self.detail = None;
        self.detail_pending = None;
        for case in cases {
            self.live.rows.insert(
                case.clone(),
                LiveRow {
                    phase: "queued".into(),
                    ..LiveRow::default()
                },
            );
        }
        self.dirty = true;
        vec![Effect::Start(request)]
    }
    pub(super) fn preview(&mut self) -> Vec<Effect> {
        if let Some(id) = self.selected_problem().map(|p| p.id.clone())
            && !self.notes.contains_key(&id)
            && self.pending.insert(id.clone())
        {
            return vec![Effect::LoadReport {
                problem: id,
                job: None,
            }];
        }
        Vec::new()
    }
}

#[derive(Debug)]
pub enum Loaded {
    Picker(Box<super::picker::choices::Loaded>),
    Browser(String),
    History(Box<super::history::Loaded>),
    Palette(Box<super::palette::Loaded>),
    Flows(Box<super::flows::Loaded>),
    Stress(Box<super::stress::Loaded>),
    Transcript {
        key: String,
        data: Box<super::transcript::Data>,
    },
    EditorPath(doc::Result<PathBuf>),
    PreparedPath(doc::Result<PathBuf>),
    Detail {
        key: String,
        detail: Box<Detail>,
    },
    Submission(doc::Result<doc::Submission>),
    Workspace(doc::Result<doc::Workspace>),
    Report {
        problem: String,
        report: doc::Result<Option<Box<Report>>>,
        notes: String,
    },
}
#[derive(Debug)]
pub enum Msg {
    TabNotice(String),
    SwitchFinished(String),
    Watch(super::watch::Notice),
    Key(KeyEvent),
    Paste(String),
    Mouse(MouseEvent),
    Resize(u16, u16),
    Tick,
    Runner(RunnerEvent),
    DocumentLoaded(Box<Loaded>),
    Returned {
        result: doc::Result<()>,
        note: &'static str,
    },
}
#[derive(Debug)]
pub enum Effect {
    Picker(Box<super::picker::choices::Work>),
    OpenUrl(String),
    Switch(String),
    Tab(Action),
    Watch(super::watch::Control),
    History(super::history::Work),
    Palette(super::palette::Work),
    Flows(Box<super::flows::Work>),
    Stress(Box<super::stress::Work>),
    LoadTranscript {
        key: String,
        job: String,
        session: Box<super::transcript::Session>,
    },
    LoadEditorPath(String),
    LoadSubmissionPath(String),
    LoadPreparedPath(PathBuf),
    Suspend(Foreground),
    Submit(String),
    LoadDetail {
        key: String,
        job: String,
        test: Box<doc::Test>,
        tab: usize,
    },
    LoadWorkspace,
    LoadReport {
        problem: String,
        job: Option<String>,
    },
    Start(Request),
    Cancel,
}

pub fn update(state: &mut State, msg: Msg) -> Vec<Effect> {
    let observation = super::watch::observe(state, &msg);
    let mut effects = if super::watch::skip_report(state, &msg) {
        Vec::new()
    } else {
        update_inner(state, msg)
    };
    let watch_effects = super::watch::after_update(state, observation, &effects);
    effects.extend(watch_effects);
    effects.extend(super::history::effects(state));
    if let Some(effect) = super::transcript_state::after_update(state) {
        effects.push(effect);
    }
    if let Some(effect) = state.load_detail() {
        effects.push(effect);
    }
    super::menu::refresh(state);
    super::palette::refresh_availability(state);
    effects
}
fn update_inner(state: &mut State, msg: Msg) -> Vec<Effect> {
    match msg {
        Msg::TabNotice(note) | Msg::SwitchFinished(note) => {
            state.note = note;
            state.dirty = true;
            Vec::new()
        }
        Msg::Mouse(event) => super::mouse::update(state, event),
        Msg::Watch(notice) => super::watch::notice(state, notice),
        Msg::Returned { result, note } => {
            state.busy = false;
            state.dirty = true;
            let editor_note = state.editor_note.take();
            state.note = result
                .err()
                .unwrap_or_else(|| editor_note.unwrap_or_else(|| note.into()));
            let mut effects = vec![Effect::LoadWorkspace];
            if let Some(problem) = state.problem.clone() {
                effects.push(state.reload_report(problem, None));
            }
            effects
        }
        Msg::Tick => {
            state.bindings.screen = state.screen;
            super::stress::tick(state);
            state.dirty |= state.active;
            let context = binding_context(state);
            let popup = state.bindings.popup_visible();
            let pending = state.bindings.hint().is_some();
            let targets = state.bindings.timeout(context, Instant::now());
            state.dirty |= (pending && state.bindings.hint().is_none())
                || popup != state.bindings.popup_visible();
            apply_targets(state, targets)
        }
        Msg::Resize(w, h) => {
            state.dirty |= state.size != (w, h);
            state.size = (w, h);
            state.mouse.screen = None;
            state.mouse.dragging = None;
            Vec::new()
        }
        Msg::Paste(text) => {
            if !state.palette.open
                && state.picker.is_none()
                && state.screen == Screen::Guided
                && let Some(form) = state.flows.task.as_mut()
            {
                form.paste(&text);
                state.dirty = true;
            } else if !super::confirmation::shown(state)
                && (state.palette.open
                    || state.filtering
                    || (state.screen == Screen::Guided
                        && state
                            .flows
                            .form
                            .as_ref()
                            .is_some_and(|form| !form.reviewing)))
            {
                // A paste is literal text, including newlines, never Enter or a shortcut.
                for character in text.chars() {
                    default_key_update(
                        state,
                        KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE),
                    );
                }
            } else if let Some(picker) = state.picker.as_mut() {
                picker.query.push_str(&text);
                picker.selected = 0;
                state.dirty = true;
            } else if state.screen == Screen::Stress
                && let Some(form) = state.stress.form.as_mut()
            {
                form.values[form.selected].extend(text.chars().take(128));
                state.dirty = true;
            }
            Vec::new()
        }
        Msg::Key(key) if key.kind != KeyEventKind::Release => key_update(state, key),
        Msg::Key(_) => Vec::new(),
        Msg::DocumentLoaded(loaded) => {
            state.dirty = true;
            match *loaded {
                Loaded::Picker(loaded) => super::picker::choices::loaded(state, *loaded),
                Loaded::History(loaded) => super::history::loaded(state, *loaded),
                Loaded::Palette(loaded) => super::palette::loaded(state, *loaded),
                Loaded::Flows(loaded) => super::flows::loaded(state, *loaded),
                Loaded::Stress(loaded) => super::stress::loaded(state, *loaded),
                Loaded::Transcript { key, data } => {
                    state.timeline.accept(key, data);
                    Vec::new()
                }
                Loaded::PreparedPath(result) => match result {
                    Ok(path) => vec![Effect::Suspend(Foreground::Editor(path))],
                    Err(error) => {
                        state.note = error;
                        Vec::new()
                    }
                },
                Loaded::EditorPath(result) => {
                    if !state.editor_pending || state.quit {
                        return Vec::new();
                    }
                    state.editor_pending = false;
                    match result {
                        Ok(path) => vec![Effect::Suspend(Foreground::Editor(path))],
                        Err(error) => {
                            state.busy = false;
                            state.note = error;
                            Vec::new()
                        }
                    }
                }
                Loaded::Detail { key, detail } => {
                    if state.detail_key().as_ref() == Some(&key) {
                        state.detail_scroll = if state.tab == 0 {
                            detail.display_offset(detail.focus.saturating_sub(2), state.unified)
                        } else {
                            0
                        };
                        state.detail = Some((key.clone(), detail));
                        state.detail_horizontal = 0;
                        state.detail_reveal = true;
                    }
                    if state.detail_pending.as_ref() == Some(&key) {
                        state.detail_pending = None;
                    }
                    Vec::new()
                }
                Loaded::Browser(note) => {
                    state.note = note;
                    Vec::new()
                }
                Loaded::Submission(result) => {
                    state.busy = false;
                    state.submission =
                        Some(result.unwrap_or_else(|e| format!("Refused: {e}").into()));
                    Vec::new()
                }
                Loaded::Workspace(Ok(workspace)) => {
                    let selected = state.selected_problem().map(|p| p.id.clone());
                    state.problems = workspace.problems;
                    state.workspace_selection = workspace.selection;
                    let rows = state.rows();
                    state.selected = selected
                        .and_then(|id| {
                            rows.iter().position(|row| match row {
                                WorkspaceRow::Problem(i) => state.problems[*i].id == id,
                                WorkspaceRow::Contest(_) => false,
                            })
                        })
                        .unwrap_or_else(|| {
                            state
                                .rows()
                                .iter()
                                .position(|r| matches!(r, WorkspaceRow::Problem(_)))
                                .unwrap_or(0)
                        });
                    if state.note == "Loading workspace..." {
                        state.note.clear();
                    }
                    state.preview()
                }
                Loaded::Workspace(Err(error)) => {
                    state.note = error;
                    Vec::new()
                }
                Loaded::Report {
                    problem,
                    report,
                    notes,
                } => {
                    state.pending.remove(&problem);
                    state.notes.insert(problem.clone(), notes);
                    state.reports.remove(&problem);
                    match report {
                        Ok(Some(report)) => {
                            if !state.active
                                && state.screen == Screen::Live
                                && state.problem.as_deref() == Some(problem.as_str())
                            {
                                state.screen = Screen::Problem;
                            }
                            if state.history.shown.is_none()
                                && state.problem.as_deref() == Some(problem.as_str())
                            {
                                state.select_report(&report);
                            }
                            if report.job == state.live.job {
                                state.finish_note(&report);
                            }
                            state.reports.insert(problem, report);
                        }
                        Ok(None) => {}
                        Err(error) => state.note = error,
                    }
                    Vec::new()
                }
            }
        }
        Msg::Runner(event) if state.flows.stage => super::flows::runner(state, event),
        Msg::Runner(event) if state.stress.running => super::stress::runner(state, event),
        Msg::Runner(RunnerEvent::Line(bytes)) => match state.live.reader.line(&bytes) {
            Ok(Event::Ignored) => Vec::new(),
            Ok(event) => apply_event(state, event),
            Err(error) => {
                state.note = format!("Stream error: {error}");
                state.dirty = true;
                Vec::new()
            }
        },
        Msg::Runner(RunnerEvent::Error(error)) => {
            state.note = error;
            state.dirty = true;
            Vec::new()
        }
        Msg::Runner(RunnerEvent::Exited { code, stderr }) => {
            state.active = false;
            state.stderr = stderr.clone();
            state.dirty = true;
            let mut effects = vec![Effect::LoadWorkspace];
            if state.live.reader.cut() {
                state.note = format!(
                    "Run ended{}; loading final report...",
                    code.map(|code| format!(" (exit {code})"))
                        .unwrap_or_default()
                );
            }
            if !state.live.problem.is_empty()
                && (!state.live.refusal_seen || !state.live.job.is_empty())
            {
                let job = (!state.live.job.is_empty()).then(|| state.live.job.clone());
                effects.push(state.reload_report(state.live.problem.clone(), job));
            }
            effects
        }
    }
}

pub(super) fn apply_event(state: &mut State, event: Event) -> Vec<Effect> {
    state.dirty = true;
    match event {
        Event::Header { newer: true } => state.note =
            "This run uses a newer report format; update cpf to view it; waiting for final report"
                .into(),
        Event::Header { newer: false } => {}
        Event::JobStarted(job) => state.live.job = job,
        Event::RunStarted {
            run,
            test,
            role,
            position,
        } => {
            let id = test.unwrap_or_else(|| format!("[{role}]"));
            state.live.runs.insert(run, (id.clone(), role.clone()));
            let row = state.live.rows.entry(id).or_default();
            row.phase = if role == "checker" {
                "checking"
            } else {
                "running"
            }
            .into();
            if role == "test" || row.started.is_none() {
                row.started = Some(Instant::now());
            }
            row.role = role;
            if position.is_some() {
                row.position = position;
            }
        }
        Event::RunFinished { run, summary } => {
            if let Some((id, role)) = state.live.runs.get(&run)
                && let Some(row) = state.live.rows.get_mut(id)
            {
                row.phase = if role == "test" && summary.class == "exited_zero" {
                    "checking"
                } else {
                    "awaiting decision"
                }
                .into();
                if role == "test" || row.summary.is_none() {
                    row.summary = Some(*summary);
                }
            }
        }
        Event::Progress { done, total } => {
            state.live.done = done;
            state.live.total = total;
        }
        Event::Finished { dropped } => {
            if dropped > 0 {
                state.note = format!("{dropped} updates missed; waiting for final report");
            }
        }
        Event::Report(report) => {
            state.live.refusal_seen = report.verdict == "refused";
            let id = if report.problem.is_empty() {
                state.live.problem.clone()
            } else {
                report.problem.clone()
            };
            if let Some(p) = state.problems.iter_mut().find(|p| p.id == id) {
                p.verdict.clone_from(&report.verdict);
            }
            if state.history.shown.is_none() {
                state.select_report(&report);
                state.problem = Some(id.clone());
                state.screen = Screen::Problem;
            }
            state.finish_note(&report);
            state.reports.remove(&state.live.problem);
            state.notes.remove(&state.live.problem);
            state.notes.remove(&id);
            state.live.problem.clone_from(&id);
            state.reports.insert(id, report);
        }
        Event::NewerReport => {
            state.note = "This report uses a newer format; update cpf to view it".into()
        }
        Event::Ignored => {}
    }
    Vec::new()
}

pub(super) fn binding_context(state: &State) -> Context {
    if state.picker.is_some() {
        return Context::Picker;
    }
    if let Some(menu) = &state.menu {
        return menu.target.context;
    }
    if state.palette.open {
        return if state.palette.pending.is_some() {
            Context::PaletteConfirm
        } else {
            Context::Palette
        };
    }
    if state.submission.is_some() {
        return Context::Submission;
    }
    if state.help {
        return Context::Help;
    }
    if super::flows::confirmation_shown(state) {
        return Context::FormReview;
    }
    if state.screen == Screen::Guided && state.flows.task.is_some() {
        return Context::Form;
    }
    if state.screen == Screen::Guided
        && let Some(form) = &state.flows.form
    {
        return if form.reviewing {
            Context::FormReview
        } else {
            Context::Form
        };
    }
    if state.screen == Screen::Stress && state.stress.form.is_some() {
        return Context::StressForm;
    }
    Context::Screen(state.screen)
}
pub(super) fn apply_targets(
    state: &mut State,
    targets: Vec<crate::config::keys::Target>,
) -> Vec<Effect> {
    let mut effects = Vec::new();
    for target in targets {
        state.dirty = true;
        match target {
            crate::config::keys::Target::Action(action) => {
                if let Some(menu) = &state.menu {
                    if let Some(index) = menu
                        .entries
                        .iter()
                        .position(|entry| entry.descriptor.action == action)
                    {
                        return super::menu::run(state, index);
                    }
                    continue;
                }
                let action = if state.active && action == Action::Interrupt {
                    Action::CancelJob
                } else {
                    action
                };
                effects.extend(apply(state, action));
            }
            crate::config::keys::Target::Command(name) if state.menu.is_none() => {
                effects.extend(super::palette::command(state, &name))
            }
            crate::config::keys::Target::Mode(name) if state.menu.is_none() => {
                state.bindings.enter_mode(name)
            }
            crate::config::keys::Target::Command(_) | crate::config::keys::Target::Mode(_) => {}
            crate::config::keys::Target::None => {}
        }
    }
    effects
}
pub(super) fn key_update(state: &mut State, key: KeyEvent) -> Vec<Effect> {
    if super::confirmation::shown(state) {
        return super::confirmation::key(state, key);
    }
    state.bindings.screen = state.screen;
    if state.bindings.popup_visible() {
        let context = binding_context(state);
        let targets = state.bindings.press(context, key.into(), Instant::now());
        state.dirty = true;
        return apply_targets(state, targets);
    }
    if state.picker.is_some() {
        return super::picker::choices::key(state, key);
    }
    if state.menu.is_some() {
        return super::menu::key(state, key);
    }
    // Preserve legacy default dispatch for screen controls and text editors.
    // Only the new tab keys and sequence prefix need the sequence resolver.
    let tab_key = KeyMap::defaults()
        .resolve(state.screen, key.into())
        .is_some_and(Action::is_tab);
    let tab_prefix = key.code == KeyCode::Char('z') && key.modifiers.is_empty();
    if state.bindings.user.bindings.is_empty()
        && state.bindings.mode.is_none()
        && state.bindings.hint().is_none()
        && !tab_key
        && !tab_prefix
    {
        return default_key_update(state, key);
    }
    if key.code == KeyCode::Esc && state.bindings.mode.is_some() {
        state.bindings.leave_mode();
        state.dirty = true;
        return Vec::new();
    }
    let text_focused = state.filtering
        || state.palette.open
        || super::flows::text_focused(state)
        || (state.screen == Screen::Stress && state.stress.form.is_some());
    let protected = matches!(key.code, KeyCode::Backspace | KeyCode::Enter | KeyCode::Esc)
        || matches!(key.code, KeyCode::Char(_) if !key.modifiers.contains(KeyModifiers::CONTROL));
    if text_focused && protected {
        state.bindings.clear_pending();
        // Stress's historical q/? shortcuts remain when no user map is set;
        // configured bindings cannot take printable characters from its fields.
        if state.screen == Screen::Stress
            && !state.palette.open
            && !state.filtering
            && let Some(form) = state.stress.form.as_mut()
            && let KeyCode::Char(c) = key.code
        {
            if form.values[form.selected].len() < 128 {
                form.values[form.selected].push(c);
            }
            state.dirty = true;
            return Vec::new();
        }
        return default_key_update(state, key);
    }
    let context = binding_context(state);
    let targets = state.bindings.press(context, key.into(), Instant::now());
    state.dirty = true;
    apply_targets(state, targets)
}
fn default_key_update(state: &mut State, key: KeyEvent) -> Vec<Effect> {
    if state.palette.open {
        return super::palette::key(state, key).unwrap_or_default();
    }
    let action = KeyMap::defaults().resolve(state.screen, key.into());
    if !state.filtering && !super::flows::text_focused(state) && action == Some(Action::Palette) {
        return apply(state, Action::Palette);
    }
    let action = action.filter(|action| *action != Action::Palette);
    if state.active
        && (action == Some(Action::Interrupt)
            || (action == Some(Action::CancelJob) && !state.filtering))
    {
        return apply(state, Action::CancelJob);
    }
    if state.submission.is_some() {
        let action = KeyMap::defaults()
            .resolve_context(Context::Submission, key.into())
            .or(action);
        return action.map_or_else(Vec::new, |action| apply(state, action));
    }
    if state.help {
        return KeyMap::defaults()
            .resolve_context(Context::Help, key.into())
            .filter(|action| *action != Action::Palette)
            .map_or_else(Vec::new, |action| apply(state, action));
    }
    let code = key.code;
    if state.filtering {
        match code {
            KeyCode::Esc => {
                state.filter.clear();
                state.filtering = false;
            }
            KeyCode::Enter => state.filtering = false,
            KeyCode::Backspace => {
                state.filter.pop();
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.filter.push(c)
            }
            _ => return Vec::new(),
        }
        state.accept_filter();
        if state.filter_error().is_some() {
            state.dirty = true;
            return Vec::new();
        }
        state.selected = state
            .rows()
            .iter()
            .position(|r| matches!(r, WorkspaceRow::Problem(_)))
            .unwrap_or(0);
        state.dirty = true;
        return state.preview();
    }
    // These functions consume text before consulting their contextual bindings.
    if let Some(effects) = super::flows::key(state, key) {
        return effects;
    }
    if state.screen == Screen::Stress
        && let Some(effects) = super::stress::input(state, key)
    {
        return effects;
    }
    if let Some(action) = action {
        return apply(state, action);
    }
    if matches!(
        state.screen,
        Screen::History | Screen::Comparison | Screen::PaletteResult | Screen::Stress
    ) {
        state.dirty = true;
    }
    Vec::new()
}

/// The sole application-level action dispatcher. Screen modules implement
/// transitions in terms of actions, without knowing their configured keys.
pub(super) fn apply(state: &mut State, action: Action) -> Vec<Effect> {
    if super::confirmation::shown(state) {
        return match action {
            Action::Accept => {
                let apply = !state.flows.archive.as_ref().unwrap().cancel;
                super::confirmation::answer(state, apply)
            }
            Action::Back => super::confirmation::cancel(state),
            _ => Vec::new(),
        };
    }
    if state.active
        && (matches!(action, Action::Interrupt | Action::CancelJob) && state.live.cancels > 0)
    {
        return super::confirmation::action(state, action);
    }

    if action == Action::Actions {
        super::menu::open(state, false);
        return Vec::new();
    }
    if action == Action::Help && !state.help {
        super::menu::open(state, true);
        return Vec::new();
    }
    if matches!(
        action,
        Action::Add
            | Action::Contests
            | Action::SetStatus
            | Action::Tags
            | Action::Notes
            | Action::GoProblem
            | Action::FindTest
            | Action::FindFailure
            | Action::AddTest
            | Action::RunOptions
            | Action::ChooseTests
    ) {
        return super::menu::dispatch(state, action);
    }
    if action.is_tab() {
        return vec![Effect::Tab(action)];
    }
    if state.palette.open {
        return super::palette::apply(state, action).unwrap_or_default();
    }
    if action == Action::Palette {
        state.help = false;
        state.filtering = false;
        super::palette::open(state);
        return Vec::new();
    }
    if state.active && matches!(action, Action::Interrupt | Action::CancelJob) {
        state.live.cancels += 1;
        state.dirty = true;
        state.note = if state.live.cancels == 1 {
            if state.bindings.user.bindings.is_empty() {
                "Cancellation requested; x again reviews force termination".into()
            } else {
                let context = Context::Screen(state.screen);
                let key = state
                    .bindings
                    .hint_for(context, Action::CancelJob)
                    .or_else(|| state.bindings.hint_for(context, Action::Interrupt));
                key.map_or_else(
                    || {
                        "Cancellation requested; repeat cancellation to review force termination"
                            .into()
                    },
                    |key| format!("Cancellation requested; {key} again reviews force termination"),
                )
            }
        } else {
            "Force termination requested".into()
        };
        return vec![Effect::Cancel];
    }
    if action == Action::OpenUrl && !state.help {
        return super::browser::effect(state);
    }
    if state.submission.is_some() {
        if matches!(action, Action::Back | Action::Quit | Action::CopySource) {
            state.submission = None;
            state.dirty = true;
        }
        return Vec::new();
    }
    if state.help {
        if matches!(action, Action::Back | Action::Help | Action::Quit) {
            state.help = false;
            state.dirty = true;
        }
        return Vec::new();
    }
    if action == Action::Quit {
        state.quit = true;
        state.dirty = true;
        return Vec::new();
    }
    if let Some(effects) = super::flows::apply(state, action) {
        return effects;
    }
    if action == Action::History && matches!(state.screen, Screen::Workspace | Screen::Problem) {
        return super::history::open(state);
    }
    if action != Action::Interrupt {
        if let Some(effects) = super::history::apply(state, action) {
            return effects;
        }
        if let Some(effects) = super::palette::apply(state, action) {
            return effects;
        }
    }
    if state.screen == Screen::Stress
        && let Some(effects) = super::stress::apply(state, action)
    {
        return effects;
    }
    if state.screen == Screen::Transcript
        && let Some(effects) = super::transcript_state::apply(state, action)
    {
        return effects;
    }
    match action {
        Action::Switch if matches!(state.screen, Screen::Workspace | Screen::Problem) => {
            let problem = if state.screen == Screen::Workspace {
                state.selected_problem().map(|problem| problem.id.clone())
            } else {
                state.problem.clone()
            };
            if let Some(problem) = problem {
                return vec![Effect::Switch(problem)];
            }
        }
        Action::Watch if matches!(state.screen, Screen::Workspace | Screen::Problem) => {
            return super::watch::toggle(state);
        }
        Action::CancelOnChange
            if matches!(
                state.screen,
                Screen::Workspace | Screen::Problem | Screen::Live
            ) =>
        {
            return super::watch::setting(state);
        }
        Action::Fetch if state.screen == Screen::Workspace => {
            return super::flows::open(state, "fetch");
        }
        Action::Archive if state.screen == Screen::Workspace => {
            return super::flows::open(state, "archive");
        }
        Action::Doctor if state.screen == Screen::Workspace => {
            return super::flows::inspect(state);
        }
        Action::StageSubmit if state.screen == Screen::Problem => {
            return super::flows::submit(state);
        }
        Action::SubmitForm if state.screen == Screen::Problem => {
            return super::flows::open(state, "submit-prep");
        }
        Action::Debugger | Action::DebuggerSubmission
            if state.screen == Screen::Problem && !state.active && !state.busy =>
        {
            if let Some(problem) = state.problem.clone() {
                let case = state
                    .report()
                    .and_then(|r| r.tests.get(state.test_selected))
                    .map(|t| t.id.clone());
                return vec![Effect::Suspend(Foreground::Debugger(Request::debugger(
                    problem,
                    case,
                    action == Action::DebuggerSubmission,
                )))];
            }
        }
        Action::DebugSubmission if state.screen == Screen::Problem => {
            return super::flows::debug_submission(state);
        }
        Action::OpenSubmission if state.screen == Screen::Problem => {
            let target = super::menu::Captured::new(state);
            if let Err(reason) = super::menu::availability(state, &target, action) {
                state.note = reason;
            } else if let Some(problem) = state.problem.clone() {
                state.busy = true;
                state.editor_pending = true;
                return vec![Effect::LoadSubmissionPath(problem)];
            }
        }
        Action::Stress if state.screen == Screen::Problem => return super::stress::open(state),
        Action::Timeline if state.screen == Screen::Problem => {
            return super::transcript_state::open(state);
        }
        Action::Back if state.screen == Screen::Live && state.timeline.awaiting_playback => {
            state.screen = Screen::Transcript;
        }
        Action::LastStderr => {
            state.logs = !state.logs;
        }
        Action::Focus if state.screen == Screen::Problem => {
            state.detail_focused = !state.detail_focused;
        }
        Action::DetailTab { next } if state.screen == Screen::Problem => {
            let count = super::transcript_state::tab_count(state);
            state.tab = (state.tab + if next { 1 } else { count - 1 }) % count;
            state.detail_scroll = 0;
            state.detail_horizontal = 0;
        }
        Action::Page { down } if state.screen == Screen::Problem => {
            state.scroll_detail(down, state.detail_height);
        }
        Action::Horizontal { .. } | Action::LeftEdge
            if state.screen == Screen::Problem && state.detail_focused =>
        {
            state.detail_horizontal = match action {
                Action::Horizontal { columns } if columns < 0 => state
                    .detail_horizontal
                    .saturating_sub(columns.unsigned_abs() as usize),
                Action::LeftEdge => 0,
                Action::Horizontal { columns } => {
                    state.detail_horizontal.saturating_add(columns as usize)
                }
                _ => state.detail_horizontal,
            };
            state.detail_reveal = false;
        }
        Action::Diff if state.screen == Screen::Problem => {
            let row = state.current_detail().and_then(|detail| {
                detail
                    .display_rows(state.unified)
                    .nth(state.detail_scroll)
                    .map(|(row, _)| row)
            });
            state.unified = !state.unified;
            state.detail_scroll = row
                .and_then(|row| {
                    state
                        .current_detail()
                        .map(|detail| detail.display_offset(row, state.unified))
                })
                .unwrap_or(0);
        }
        Action::Whitespace if state.screen == Screen::Problem => {
            state.whitespace = !state.whitespace;
        }
        Action::Edit if !state.active && !state.busy && state.screen != Screen::Live => {
            let problem = if state.screen == Screen::Workspace {
                state.selected_problem().map(|p| p.id.clone())
            } else {
                state.problem.clone()
            };
            if let Some(problem) = problem {
                state.problem = Some(problem.clone());
                state.busy = true;
                state.editor_pending = true;
                state.dirty = true;
                return vec![Effect::LoadEditorPath(problem)];
            }
        }
        Action::CopySource if state.screen == Screen::Problem && !state.active && !state.busy => {
            if let Some(problem) = state.problem.clone() {
                state.busy = true;
                state.note = "Preparing source-copy submission...".into();
                state.dirty = true;
                return vec![Effect::Submit(problem)];
            }
        }
        Action::RunSelectedTest
            if state.screen == Screen::Problem && !state.active && !state.busy =>
        {
            if let Some(report) = state.report()
                && let Some(test) = report.tests.get(state.test_selected)
            {
                let cases = vec![test.id.clone()];
                return state.start_tests(
                    Request::tests(state.problem.clone().unwrap_or_default(), &cases),
                    &cases,
                );
            }
        }
        Action::Rerun if state.screen == Screen::Problem && !state.active && !state.busy => {
            if let Some(report) = state.report()
                && report.tests.iter().any(|t| t.rerunnable)
            {
                return state.start_tests(
                    Request::rerun(
                        state.problem.clone().unwrap_or_default(),
                        report.job.clone(),
                    ),
                    &[],
                );
            }
            state.note = "No failed interactive sessions in the shown report".into();
        }
        Action::Help => {
            state.help = true;
            state.mouse.help_scroll = 0;
        }
        Action::Interrupt => {
            state.quit = true;
        }
        Action::Filter if state.screen == Screen::Workspace => {
            state.filtering = true;
        }
        Action::Back | Action::Workspace => {
            let keep_members = state.screen == Screen::Problem && state.contest_members.is_some();
            state.screen = Screen::Workspace;
            if !keep_members {
                state.filter.clear();
                state.accept_filter();
            }
        }
        Action::Move { down } | Action::SelectTest { down } => {
            if state.screen == Screen::Problem && state.detail_focused {
                state.scroll_detail(down, 1);
                state.dirty = true;
                return Vec::new();
            }
            if state.screen == Screen::Workspace {
                let len = state.rows().len();
                state.selected = if down {
                    state.selected.saturating_add(1).min(len.saturating_sub(1))
                } else {
                    state.selected.saturating_sub(1)
                };
                state.dirty = true;
                return state.preview();
            }
            let len = if state.screen == Screen::Live {
                state.live.rows.len()
            } else {
                state.report().map_or(0, |r| r.tests.len())
            };
            let selected = if down {
                state
                    .test_selected
                    .saturating_add(1)
                    .min(len.saturating_sub(1))
            } else {
                state.test_selected.saturating_sub(1)
            };
            if selected != state.test_selected {
                state.detail_scroll = 0;
                state.detail_horizontal = 0;
                state.detail_reveal = true;
                state.test_selected = selected;
            }
        }
        Action::Open | Action::Fold | Action::Unfold if state.screen == Screen::Workspace => {
            if let Some(row) = state.rows().get(state.selected).cloned() {
                match row {
                    WorkspaceRow::Contest(name) => {
                        if action == Action::Unfold {
                            state.collapsed.remove(&name);
                        } else if action == Action::Fold || !state.collapsed.remove(&name) {
                            state.collapsed.insert(name);
                        }
                    }
                    WorkspaceRow::Problem(i) if action == Action::Open => {
                        state.problem = Some(state.problems[i].id.clone());
                        state.screen = Screen::Problem;
                        state.test_selected = 0;
                        state.keep_test = None;
                    }
                    _ => {}
                }
            }
        }
        Action::DebugTests if state.screen == Screen::Problem && !state.active && !state.busy => {
            if let Some(id) = state.problem.clone() {
                let mut request = Request::tests(id, &[]);
                request.args.push("--debug".into());
                return state.start_tests(request, &[]);
            }
        }
        Action::RunTests { failed } if !state.active && !state.busy => {
            let id = if state.screen == Screen::Workspace {
                state.selected_problem().map(|p| p.id.clone())
            } else {
                state.problem.clone()
            };
            if let Some(id) = id {
                let cases = if failed {
                    state
                        .history
                        .shown
                        .as_deref()
                        .or_else(|| state.reports.get(&id).map(Box::as_ref))
                        .map(|r| {
                            r.tests
                                .iter()
                                .filter(|t| t.failed())
                                .map(|t| t.id.clone())
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                if failed && cases.is_empty() {
                    state.note = "No failed tests in the latest report".into();
                    state.dirty = true;
                    return Vec::new();
                }
                return state.start_tests(Request::tests(id, &cases), &cases);
            }
        }
        Action::Refresh if !state.active && !state.busy => {
            state.remember_test();
            state.history.shown = None;
            let problem = if state.screen == Screen::Workspace {
                state.selected_problem().map(|p| p.id.clone())
            } else {
                state.problem.clone()
            };
            state.reports.clear();
            state.detail = None;
            state.detail_pending = None;
            state.notes.clear();
            state.pending.clear();
            state.dirty = true;
            let mut effects = vec![Effect::LoadWorkspace];
            if let Some(problem) = problem {
                effects.push(state.reload_report(problem, None));
            }
            return effects;
        }
        _ => return Vec::new(),
    }
    state.dirty = true;
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(state: &mut State, c: KeyCode) -> Vec<Effect> {
        update(state, Msg::Key(KeyEvent::new(c, KeyModifiers::NONE)))
    }
    fn workspace() -> State {
        let mut state = State::new(false);
        let problems = doc::listing(include_bytes!("../report/wire/fixtures/ls.json")).unwrap();
        update(
            &mut state,
            Msg::DocumentLoaded(Box::new(Loaded::Workspace(Ok(problems.into())))),
        );
        state
    }
    fn cached_report(state: &mut State) -> String {
        let problem = state.selected_problem().unwrap().id.clone();
        let value = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/passing.json"
        ))
        .unwrap();
        let mut report = Box::new(Report::parse(&value).unwrap());
        report.summary = "old report".into();
        state.reports.insert(problem.clone(), report);
        state.notes.insert(problem.clone(), "old notes".into());
        problem
    }

    fn scored_problem() -> State {
        let mut state = workspace();
        let value = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/batch_scored_report.json"
        ))
        .unwrap();
        let mut report = Box::new(Report::parse(&value).unwrap());
        // The shared fixture belongs to `local:a`; these tests select `local:p`.
        report.problem = "local:p".into();
        state.problem = Some(report.problem.clone());
        state.reports.insert(report.problem.clone(), report);
        state.screen = Screen::Problem;
        state
    }
    fn assert_request(effects: &[Effect], expected: &[&str]) {
        let request = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Start(request) => Some(request),
                _ => None,
            })
            .expect("test request");
        assert_eq!(
            request.args,
            expected
                .iter()
                .copied()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        );
        assert_eq!(request.problem.as_deref(), Some("local:p"));
    }

    #[test]
    fn debugger_actions_select_input_and_suspend_without_machine_flags() {
        for (action, submission) in [
            (Action::Debugger, false),
            (Action::DebuggerSubmission, true),
        ] {
            let mut state = scored_problem();
            let effects = apply(&mut state, action);
            let [Effect::Suspend(Foreground::Debugger(request))] = effects.as_slice() else {
                panic!("expected foreground debugger: {effects:?}")
            };
            let mut expected = vec!["debug", "--case", "a"];
            if submission {
                expected.push("--submission");
            }
            assert_eq!(
                request.args,
                expected
                    .iter()
                    .map(std::ffi::OsString::from)
                    .collect::<Vec<_>>()
            );
            assert_eq!(request.problem.as_deref(), Some("local:p"));
        }
        let mut state = scored_problem();
        state.active = true;
        assert!(apply(&mut state, Action::Debugger).is_empty());
    }

    #[test]
    fn debug_tests_action_uses_solution_debug_profile() {
        let mut state = scored_problem();
        assert_request(
            &key(&mut state, KeyCode::Char('D')),
            &["test", "--events", "--debug"],
        );
    }

    #[test]
    fn all_one_and_interactive_rerun_argv_from_fixture_models() {
        let mut state = scored_problem();
        assert_request(&key(&mut state, KeyCode::Char('t')), &["test", "--events"]);
        let mut state = scored_problem();
        assert_request(
            &key(&mut state, KeyCode::Enter),
            &["test", "--events", "--case", "a"],
        );
        let mut state = scored_problem();
        let effects = key(&mut state, KeyCode::Char('R'));
        assert!(!effects.iter().any(|e| matches!(e, Effect::Start(_))));
        assert!(state.note.contains("No failed interactive sessions"));
        let sessions = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/session_vectors.json"
        ))
        .unwrap();
        let report = state.reports.get_mut("local:p").unwrap();
        report.tests[0].rerunnable = doc::failed_session(&sessions[1]);
        let job = report.job.clone();
        assert_request(
            &key(&mut state, KeyCode::Char('R')),
            &["test", "--events", "--rerun", &job],
        );
    }

    #[test]
    fn final_report_and_persisted_reload_keep_test_by_id_after_reordering() {
        let mut state = scored_problem();
        let report = state.reports.get_mut("local:p").unwrap();
        let mut second = report.tests[0].clone();
        second.id = "second".into();
        report.tests.push(second);
        let mut replacement = report.clone();
        replacement.tests.swap(0, 1);
        state.test_selected = 1;
        key(&mut state, KeyCode::Char('t'));
        apply_event(&mut state, Event::Report(replacement.clone()));
        assert_eq!(
            state.report().unwrap().tests[state.test_selected].id,
            "second"
        );
        state.live.job = replacement.job.clone();
        state.live.reader.final_seen = true;
        update(
            &mut state,
            Msg::Runner(RunnerEvent::Exited {
                code: Some(0),
                stderr: VecDeque::from(["last diagnostic".into()]),
            }),
        );
        update(
            &mut state,
            Msg::DocumentLoaded(Box::new(Loaded::Report {
                problem: "local:p".into(),
                report: Ok(Some(replacement)),
                notes: "No notes".into(),
            })),
        );
        assert_eq!(state.screen, Screen::Problem);
        assert_eq!(
            state.report().unwrap().tests[state.test_selected].id,
            "second"
        );
        assert!(state.note.contains("scored"));
        assert!(state.note.contains("<1 ms"));
        key(&mut state, KeyCode::Char('L'));
        assert!(state.logs);
        assert_eq!(state.stderr.back().unwrap(), "last diagnostic");
    }

    #[test]
    fn background_completion_preserves_historical_report_and_selection() {
        for other_problem in [false, true] {
            let mut state = scored_problem();
            let final_report = state.reports["local:p"].clone();
            let mut historical = final_report.clone();
            historical.job = "20260101000000000-0000000000000000".into();
            if other_problem {
                historical.problem = "local:other".into();
            }
            let mut second = historical.tests[0].clone();
            second.id = "historical second".into();
            historical.tests.push(second);
            key(&mut state, KeyCode::Char('t'));
            state.live.job.clone_from(&final_report.job);
            state.screen = Screen::Problem;
            state.problem = Some(historical.problem.clone());
            state.history.shown = Some(historical);
            state.test_selected = 1;
            let detail_key = state.detail_key();

            apply_event(&mut state, Event::Report(final_report.clone()));
            assert!(state.history.shown.is_some());
            assert_eq!(state.screen, Screen::Problem);
            assert_eq!(state.detail_key(), detail_key);
            assert!(state.note.contains("scored"));
            assert_eq!(state.reports["local:p"].job, final_report.job);

            state.live.reader.final_seen = true;
            update(
                &mut state,
                Msg::Runner(RunnerEvent::Exited {
                    code: Some(0),
                    stderr: VecDeque::new(),
                }),
            );
            update(
                &mut state,
                Msg::DocumentLoaded(Box::new(Loaded::Report {
                    problem: "local:p".into(),
                    report: Ok(Some(final_report)),
                    notes: String::new(),
                })),
            );
            assert!(state.history.shown.is_some());
            assert_eq!(state.detail_key(), detail_key);
            assert!(state.note.contains("scored"));
            assert!(!state.active);

            key(&mut state, KeyCode::Char('t'));
            assert!(state.history.shown.is_none());
        }
    }

    #[test]
    fn details_load_lazily_ignore_stale_reads_and_focus_the_diagnostic() {
        let mut state = scored_problem();
        let effects = update(&mut state, Msg::Tick);
        assert!(matches!(
            effects.as_slice(),
            [Effect::LoadDetail { tab: 0, .. }]
        ));
        assert!(update(&mut state, Msg::Tick).is_empty());
        let old = state.detail_key().unwrap();
        assert!(matches!(
            key(&mut state, KeyCode::Char(']')).as_slice(),
            [Effect::LoadDetail { tab: 1, .. }]
        ));
        update(
            &mut state,
            Msg::DocumentLoaded(Box::new(Loaded::Detail {
                key: old,
                detail: Box::default(),
            })),
        );
        assert!(state.detail.is_none());
        let key = state.detail_key().unwrap();
        update(
            &mut state,
            Msg::DocumentLoaded(Box::new(Loaded::Detail {
                key,
                detail: Box::default(),
            })),
        );
        assert!(state.detail.is_some());
        key_update(
            &mut state,
            KeyEvent::new(KeyCode::Char('['), KeyModifiers::NONE),
        );
        let key = state.detail_key().unwrap();
        update(
            &mut state,
            Msg::DocumentLoaded(Box::new(Loaded::Detail {
                key,
                detail: Box::new(Detail {
                    focus: 20,
                    expected: super::super::details::Capture::bytes(&b"line\n".repeat(21), 0),
                    received: super::super::details::Capture::bytes(&b"line\n".repeat(21), 0),
                    rows: (0..21)
                        .map(|i| super::super::details::Row {
                            expected: Some(i),
                            received: Some(i),
                        })
                        .collect(),
                }),
            })),
        );
        assert_eq!(state.detail_scroll, 18);
    }

    #[test]
    fn edit_submit_and_pane_controls_are_effects() {
        let mut state = scored_problem();
        assert!(
            key(&mut state, KeyCode::Char('e'))
                .iter()
                .any(|e| matches!(e, Effect::LoadEditorPath(id) if id == "local:p"))
        );
        assert!(state.busy && state.editor_pending);
        assert!(key(&mut state, KeyCode::Char('e')).is_empty());
        let path = PathBuf::from("src").join("solve.cpp");
        let effects = update(
            &mut state,
            Msg::DocumentLoaded(Box::new(Loaded::EditorPath(Ok(path.clone())))),
        );
        assert!(
            matches!(effects.as_slice(), [Effect::Suspend(Foreground::Editor(loaded))] if loaded == &path)
        );
        assert!(!state.editor_pending && state.busy);
        assert!(key(&mut state, KeyCode::Char('e')).is_empty());
        let effects = update(
            &mut state,
            Msg::Returned {
                result: Ok(()),
                note: "Editor returned; reloading status...",
            },
        );
        assert!(effects.iter().any(|e| matches!(e, Effect::LoadWorkspace)));
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::LoadReport { .. }))
        );
        assert!(
            key(&mut state, KeyCode::Char('y'))
                .iter()
                .any(|e| matches!(e, Effect::Submit(id) if id == "local:p"))
        );
        assert!(key(&mut state, KeyCode::Char('t')).is_empty());
        update(
            &mut state,
            Msg::DocumentLoaded(Box::new(Loaded::Submission(Ok("Version: v1".into())))),
        );
        assert_eq!(state.submission.as_deref(), Some("Version: v1"));
        key(&mut state, KeyCode::Esc);
        assert!(state.submission.is_none());
        key(&mut state, KeyCode::Char('d'));
        key(&mut state, KeyCode::Char('w'));
        assert!(state.unified && state.whitespace);
    }

    #[test]
    fn editor_path_failure_allows_retry_and_exit_ignores_delivery() {
        let mut state = scored_problem();
        key(&mut state, KeyCode::Char('e'));
        let effects = update(
            &mut state,
            Msg::DocumentLoaded(Box::new(Loaded::EditorPath(Err(
                "configuration unavailable".into(),
            )))),
        );
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::Suspend(Foreground::Editor(_))))
        );
        assert!(!state.busy && !state.editor_pending);
        assert_eq!(state.note, "configuration unavailable");
        assert!(
            key(&mut state, KeyCode::Char('e'))
                .iter()
                .any(|effect| matches!(effect, Effect::LoadEditorPath(_)))
        );
        key(&mut state, KeyCode::Char('q'));
        assert!(state.quit);
        assert!(
            update(
                &mut state,
                Msg::DocumentLoaded(Box::new(Loaded::EditorPath(Ok(PathBuf::from("solve.cpp")))))
            )
            .is_empty()
        );
    }

    #[test]
    fn refresh_invalidates_and_replaces_cached_report_and_notes() {
        let mut state = workspace();
        let problem = cached_report(&mut state);
        let mut replacement = state.reports[&problem].clone();
        replacement.summary = "new report".into();
        let effects = key(&mut state, KeyCode::Char('r'));
        assert!(!state.reports.contains_key(&problem));
        assert!(!state.notes.contains_key(&problem));
        assert!(effects.iter().any(|effect| matches!(
            effect, Effect::LoadReport { problem: id, job: None } if id == &problem
        )));
        // Even an existing entry must be replaced when the load completes.
        cached_report(&mut state);
        update(
            &mut state,
            Msg::DocumentLoaded(Box::new(Loaded::Report {
                problem: problem.clone(),
                report: Ok(Some(replacement)),
                notes: "new notes".into(),
            })),
        );
        assert_eq!(state.reports[&problem].summary, "new report");
        assert_eq!(state.notes[&problem], "new notes");
        update(
            &mut state,
            Msg::DocumentLoaded(Box::new(Loaded::Report {
                problem: problem.clone(),
                report: Ok(None),
                notes: "No notes".into(),
            })),
        );
        assert!(!state.reports.contains_key(&problem));
        assert_eq!(state.notes[&problem], "No notes");
    }

    #[test]
    fn completed_job_reloads_both_caches_even_with_a_final_report() {
        let mut state = workspace();
        let problem = cached_report(&mut state);
        state.live.problem = problem.clone();
        state.live.job = "20260101000000000-0123456789abcdef".into();
        state.live.reader.final_seen = true;
        state.active = true;
        let effects = update(
            &mut state,
            Msg::Runner(RunnerEvent::Exited {
                code: Some(0),
                stderr: Default::default(),
            }),
        );
        assert!(!state.active);
        assert!(!state.reports.contains_key(&problem));
        assert!(!state.notes.contains_key(&problem));
        assert!(effects.iter().any(|effect| matches!(
            effect, Effect::LoadReport { problem: id, job: Some(_) } if id == &problem
        )));
    }

    #[test]
    fn problems_in_no_contest_follow_the_contests_under_their_own_heading() {
        let mut state = workspace();
        state.problems.push(doc::Problem {
            id: "codeforces:1-a".into(),
            name: "1-a".into(),
            site: "codeforces".into(),
            contests: vec!["round".into()],
            ..doc::Problem::default()
        });
        state.problems.push(doc::Problem {
            id: "codeforces:2-a".into(),
            name: "2-a".into(),
            site: "codeforces".into(),
            ..doc::Problem::default()
        });
        let headings: Vec<_> = state
            .rows()
            .into_iter()
            .filter_map(|row| match row {
                WorkspaceRow::Contest(name) => Some(name),
                WorkspaceRow::Problem(_) => None,
            })
            .collect();
        assert_eq!(headings.last().map(String::as_str), Some(UNGROUPED));
        assert!(headings.iter().any(|name| name == "round"));
        assert!(!headings.iter().any(|name| name == "Local"));
    }

    #[test]
    fn workspace_query_filters_rank_contests_and_keep_previous_rows_on_error() {
        let mut state = workspace();
        state.problems.push(doc::Problem {
            id: "local:other".into(),
            name: "deep".into(),
            title: Some("deep".into()),
            site: "local".into(),
            workflow: "solved".into(),
            tags: vec!["graphs".into()],
            contests: vec!["Other".into()],
            ..doc::Problem::default()
        });
        key(&mut state, KeyCode::Char('/'));
        for ch in "tag:dp -status:solved".chars() {
            key(&mut state, KeyCode::Char(ch));
        }
        assert!(state.filter_error().is_none());
        assert_eq!(state.rows().len(), 2);
        assert_eq!(state.selected_problem().unwrap().id, "local:p");
        let before = format!("{:?}", state.rows());
        for ch in " |".chars() {
            key(&mut state, KeyCode::Char(ch));
        }
        let failure = state.filter_error().unwrap();
        assert_eq!(failure.column, 23);
        assert_eq!(format!("{:?}", state.rows()), before);
        key(&mut state, KeyCode::Esc);
        assert_eq!(state.rows().len(), 4);
        state.filter = "Other".into();
        assert_eq!(state.rows().len(), 2);
        assert!(matches!(&state.rows()[0], WorkspaceRow::Contest(name) if name == "Other"));
        state.filter = "(tag:dp | tag:graphs) site:local".into();
        assert_eq!(state.rows().len(), 4);
        state.filter = "title:deep".into();
        assert_eq!(state.rows().len(), 2);
    }

    #[test]
    fn filter_open_back_collapse_and_help() {
        let mut s = workspace();
        assert!(s.selected_problem().is_some());
        key(&mut s, KeyCode::Char('/'));
        key(&mut s, KeyCode::Char('d'));
        key(&mut s, KeyCode::Char('p'));
        assert_eq!(s.filter, "dp");
        assert!(s.selected_problem().is_some());
        key(&mut s, KeyCode::Enter);
        key(&mut s, KeyCode::Enter);
        assert_eq!(s.screen, Screen::Problem);
        key(&mut s, KeyCode::Esc);
        assert_eq!(s.screen, Screen::Workspace);
        key(&mut s, KeyCode::Char('k'));
        key(&mut s, KeyCode::Enter);
        assert_eq!(s.rows().len(), 1);
        key(&mut s, KeyCode::Char('?'));
        assert!(s.help);
        key(&mut s, KeyCode::Esc);
        assert!(!s.help);
    }
    #[test]
    fn one_job_cancel_escalation_and_report_replaces_live() {
        let mut s = workspace();
        assert!(matches!(
            key(&mut s, KeyCode::Char('t')).as_slice(),
            [Effect::Start(_)]
        ));
        assert!(key(&mut s, KeyCode::Char('t')).is_empty());
        assert!(matches!(
            key(&mut s, KeyCode::Char('x')).as_slice(),
            [Effect::Cancel]
        ));
        key(&mut s, KeyCode::Char('x'));
        assert_eq!(s.live.cancels, 1);
        assert!(s.flows.archive.is_some());
        assert!(matches!(
            key(&mut s, KeyCode::Enter).as_slice(),
            [Effect::Cancel]
        ));
        assert_eq!(s.live.cancels, 2);
        for bytes in [
            include_bytes!("../report/wire/fixtures/header.json").as_slice(),
            include_bytes!("../report/wire/fixtures/job_started.json").as_slice(),
            include_bytes!("../report/wire/fixtures/run_started.json").as_slice(),
            include_bytes!("../report/wire/fixtures/run_finished.json").as_slice(),
        ] {
            update(&mut s, Msg::Runner(RunnerEvent::Line(bytes.to_vec())));
        }
        assert_eq!(s.live.rows["a"].phase, "checking");
        let mut finish = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/job_finished.json"
        ))
        .unwrap();
        finish["dropped"] = "2".into(); // omitted output and progress events
        update(
            &mut s,
            Msg::Runner(RunnerEvent::Line(serde_json::to_vec(&finish).unwrap())),
        );
        let report = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/passing.json"
        ))
        .unwrap();
        let final_line =
            serde_json::to_vec(&serde_json::json!({"event":"report","report":report})).unwrap();
        update(&mut s, Msg::Runner(RunnerEvent::Line(final_line)));
        assert_eq!(s.screen, Screen::Problem);
        assert_eq!(s.report().unwrap().verdict, "passed");
    }
    #[test]
    fn cut_stream_loads_persisted_report_and_tick_does_not_redraw() {
        let mut s = workspace();
        key(&mut s, KeyCode::Char('t'));
        s.live.job = "20260101000000000-0123456789abcdef".into();
        let effects = update(
            &mut s,
            Msg::Runner(RunnerEvent::Exited {
                code: None,
                stderr: Default::default(),
            }),
        );
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::LoadReport { job: Some(_), .. }))
        );
        s.dirty = false;
        update(&mut s, Msg::Tick);
        assert!(!s.dirty);
    }
    #[test]
    fn failed_only_never_falls_back_to_all() {
        let mut s = workspace();
        assert!(key(&mut s, KeyCode::Char('T')).is_empty());
        assert!(!s.active);
    }
    #[test]
    fn navigation_does_not_reassign_the_running_jobs_report() {
        let mut s = workspace();
        key(&mut s, KeyCode::Char('t'));
        s.problem = Some("local:another".into());
        let v = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/passing.json"
        ))
        .unwrap();
        apply_event(
            &mut s,
            Event::Report(Box::new(doc::Report::parse(&v).unwrap())),
        );
        assert_eq!(s.problem.as_deref(), Some("local:a"));
        assert!(s.reports.contains_key("local:a"));
        assert!(!s.reports.contains_key("local:another"));
    }

    #[test]
    fn concurrent_interactor_does_not_replace_solution_timing() {
        let mut s = workspace();
        apply_event(
            &mut s,
            Event::RunStarted {
                position: None,
                run: "r00000".into(),
                test: Some("a".into()),
                role: "test".into(),
            },
        );
        apply_event(
            &mut s,
            Event::RunStarted {
                position: None,
                run: "r00001".into(),
                test: Some("a".into()),
                role: "interactor".into(),
            },
        );
        apply_event(
            &mut s,
            Event::RunFinished {
                run: "r00000".into(),
                summary: Box::new(Run {
                    class: "exited_zero".into(),
                    wall_us: Some(10),
                    ..Run::default()
                }),
            },
        );
        assert_eq!(s.live.rows["a"].phase, "checking");
        apply_event(
            &mut s,
            Event::RunFinished {
                run: "r00001".into(),
                summary: Box::new(Run {
                    class: "exited_zero".into(),
                    wall_us: Some(50),
                    ..Run::default()
                }),
            },
        );
        assert_eq!(s.live.rows["a"].summary.as_ref().unwrap().wall_us, Some(10));
    }

    #[test]
    fn failed_only_passes_exact_case_arguments() {
        let mut s = workspace();
        let v = crate::report::wire::read::read_json(include_bytes!(
            "../report/wire/fixtures/batch_scored_report.json"
        ))
        .unwrap();
        s.reports
            .insert("local:p".into(), Box::new(doc::Report::parse(&v).unwrap()));
        let effects = key(&mut s, KeyCode::Char('T'));
        let [Effect::Start(request)] = effects.as_slice() else {
            panic!("expected a test job")
        };
        assert_eq!(
            request.args,
            ["test", "--events", "--case", "a"].map(std::ffi::OsString::from)
        );
        assert_eq!(s.live.rows["a"].phase, "queued");
    }
}
