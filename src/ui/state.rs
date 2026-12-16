//! Pure Elm-style state transitions; all I/O is described by Effects.
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::details::Detail;

use super::documents::{self as doc, Problem, Report, Run};
use super::events::{Event, Reader};
use super::runner::{Request, RunnerEvent};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Screen {
    #[default]
    Workspace,
    Problem,
    Live,
}
#[derive(Clone, Debug)]
pub enum WorkspaceRow {
    Contest(String),
    Problem(usize),
}
#[derive(Debug, Default)]
pub struct LiveRow {
    pub phase: String,
    pub role: String,
    pub summary: Option<Run>,
}
#[derive(Debug, Default)]
pub struct Live {
    pub reader: Reader,
    pub job: String,
    pub problem: String,
    pub rows: BTreeMap<String, LiveRow>,
    pub runs: BTreeMap<String, (String, String)>,
    pub done: u32,
    pub total: u32,
    pub cancels: u32,
}
#[derive(Debug)]
pub struct State {
    pub screen: Screen,
    pub problems: Vec<Problem>,
    pub reports: BTreeMap<String, Box<Report>>,
    pub notes: BTreeMap<String, String>,
    pub pending: BTreeSet<String>,
    pub collapsed: BTreeSet<String>,
    pub selected: usize,
    pub test_selected: usize,
    pub problem: Option<String>,
    pub filter: String,
    pub filtering: bool,
    pub help: bool,
    pub live: Box<Live>,
    pub active: bool,
    pub quit: bool,
    pub dirty: bool,
    pub note: String,
    pub size: (u16, u16),
    pub no_color: bool,
    pub tab: usize,
    pub unified: bool,
    pub whitespace: bool,
    pub detail_scroll: usize,
    pub detail: Option<(String, Box<Detail>)>,
    pub detail_pending: Option<String>,
    pub keep_test: Option<String>,
    pub stderr: VecDeque<String>,
    pub logs: bool,
    pub submission: Option<String>,
    pub busy: bool,
}
impl State {
    pub fn new(no_color: bool) -> Self {
        Self {
            screen: Screen::Workspace,
            problems: Vec::new(),
            reports: BTreeMap::new(),
            notes: BTreeMap::new(),
            pending: BTreeSet::new(),
            collapsed: BTreeSet::new(),
            selected: 0,
            test_selected: 0,
            problem: None,
            filter: String::new(),
            filtering: false,
            help: false,
            live: Box::default(),
            active: false,
            quit: false,
            dirty: true,
            note: "Loading workspace…".into(),
            size: (80, 24),
            no_color,
            tab: 0,
            unified: false,
            whitespace: false,
            detail_scroll: 0,
            detail: None,
            detail_pending: None,
            keep_test: None,
            stderr: VecDeque::new(),
            logs: false,
            submission: None,
            busy: false,
        }
    }
    pub fn rows(&self) -> Vec<WorkspaceRow> {
        let filter = self.filter.to_lowercase();
        let mut contests: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, p) in self.problems.iter().enumerate() {
            if !format!("{} {} {}", p.name, p.id, p.tags.join(" "))
                .to_lowercase()
                .contains(&filter)
            {
                continue;
            }
            let names = if p.contests.is_empty() {
                vec!["Ungrouped".into()]
            } else {
                p.contests.clone()
            };
            for name in names {
                contests.entry(name).or_default().push(i);
            }
        }
        let mut rows = Vec::new();
        for (contest, problems) in contests {
            let collapsed = self.collapsed.contains(&contest);
            rows.push(WorkspaceRow::Contest(contest));
            if !collapsed {
                rows.extend(problems.into_iter().map(WorkspaceRow::Problem));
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
        self.note = format!(
            "{} · {:.3} ms",
            report.summary,
            report.elapsed_us as f64 / 1000.0
        );
    }
    pub fn detail_key(&self) -> Option<String> {
        let report = self.report()?;
        let test = report.tests.get(self.test_selected)?;
        Some(format!("{}:{}:{}", report.job, test.id, self.tab))
    }
    fn load_detail(&mut self) -> Option<Effect> {
        if self.screen != Screen::Problem {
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
    fn start_tests(&mut self, request: Request, cases: &[String]) -> Vec<Effect> {
        self.remember_test();
        self.problem.clone_from(&request.problem);
        self.active = true;
        self.screen = Screen::Live;
        *self.live = Live::default();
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
    fn preview(&mut self) -> Vec<Effect> {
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
    Detail {
        key: String,
        detail: Box<Detail>,
    },
    Submission(doc::Result<String>),
    Workspace(doc::Result<Vec<Problem>>),
    Report {
        problem: String,
        report: doc::Result<Option<Box<Report>>>,
        notes: String,
    },
}
#[derive(Debug)]
pub enum Msg {
    Key(KeyEvent),
    Resize(u16, u16),
    Tick,
    Runner(RunnerEvent),
    DocumentLoaded(Box<Loaded>),
    Edited(doc::Result<()>),
}
#[derive(Debug)]
pub enum Effect {
    Edit(String),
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
    let mut effects = update_inner(state, msg);
    if let Some(effect) = state.load_detail() {
        effects.push(effect);
    }
    effects
}
fn update_inner(state: &mut State, msg: Msg) -> Vec<Effect> {
    match msg {
        Msg::Edited(result) => {
            state.busy = false;
            state.dirty = true;
            state.note = result
                .err()
                .unwrap_or_else(|| "Editor returned; reloading status…".into());
            let mut effects = vec![Effect::LoadWorkspace];
            if let Some(problem) = state.problem.clone() {
                effects.push(state.reload_report(problem, None));
            }
            effects
        }
        Msg::Tick => Vec::new(),
        Msg::Resize(w, h) => {
            state.dirty |= state.size != (w, h);
            state.size = (w, h);
            Vec::new()
        }
        Msg::Key(key) if key.kind != KeyEventKind::Release => key_update(state, key),
        Msg::Key(_) => Vec::new(),
        Msg::DocumentLoaded(loaded) => {
            state.dirty = true;
            match *loaded {
                Loaded::Detail { key, detail } => {
                    if state.detail_key().as_ref() == Some(&key) {
                        state.detail_scroll = if state.tab == 0 {
                            detail.focus.saturating_sub(1)
                        } else {
                            0
                        };
                        state.detail = Some((key.clone(), detail));
                    }
                    if state.detail_pending.as_ref() == Some(&key) {
                        state.detail_pending = None;
                    }
                    Vec::new()
                }
                Loaded::Submission(result) => {
                    state.busy = false;
                    state.submission = Some(result.unwrap_or_else(|e| format!("Refused: {e}")));
                    Vec::new()
                }
                Loaded::Workspace(Ok(problems)) => {
                    let selected = state.selected_problem().map(|p| p.id.clone());
                    state.problems = problems;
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
                    if state.note == "Loading workspace…" {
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
                            if state.problem.as_deref() == Some(problem.as_str()) {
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
                    "Cut stream (exit {code:?}); looking for report.json{}",
                    stderr.back().map(|s| format!(": {s}")).unwrap_or_default()
                );
            }
            if !state.live.problem.is_empty() {
                let job = (!state.live.job.is_empty()).then(|| state.live.job.clone());
                effects.push(state.reload_report(state.live.problem.clone(), job));
            }
            effects
        }
    }
}

fn apply_event(state: &mut State, event: Event) -> Vec<Effect> {
    state.dirty = true;
    match event {
        Event::Header { newer: true } => {
            state.note = "Newer stream; waiting for a schema-1 final report".into()
        }
        Event::Header { newer: false } => {}
        Event::JobStarted(job) => state.live.job = job,
        Event::RunStarted { run, test, role } => {
            let id = test.unwrap_or_else(|| format!("[{role}]"));
            state.live.runs.insert(run, (id.clone(), role.clone()));
            let row = state.live.rows.entry(id).or_default();
            row.phase = if role == "checker" {
                "checking"
            } else {
                "running"
            }
            .into();
            row.role = role;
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
                state.note = format!("{dropped} events dropped; final report is authoritative");
            }
        }
        Event::Report(report) => {
            let id = if report.problem.is_empty() {
                state.live.problem.clone()
            } else {
                report.problem.clone()
            };
            if let Some(p) = state.problems.iter_mut().find(|p| p.id == id) {
                p.verdict.clone_from(&report.verdict);
            }
            state.select_report(&report);
            state.finish_note(&report);
            state.reports.remove(&state.live.problem);
            state.notes.remove(&state.live.problem);
            state.notes.remove(&id);
            state.live.problem.clone_from(&id);
            state.reports.insert(id.clone(), report);
            state.problem = Some(id);
            state.screen = Screen::Problem;
        }
        Event::NewerReport => state.note = "Newer report schema; cannot display its tests".into(),
        Event::Ignored => {}
    }
    Vec::new()
}

fn key_update(state: &mut State, key: KeyEvent) -> Vec<Effect> {
    let code = key.code;
    let ctrl_c = code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);
    if state.active && (ctrl_c || (code == KeyCode::Char('x') && !state.filtering)) {
        state.live.cancels += 1;
        state.dirty = true;
        state.note = if state.live.cancels == 1 {
            "Cancellation requested; x again forces termination"
        } else {
            "Force termination requested"
        }
        .into();
        return vec![Effect::Cancel];
    }
    if state.submission.is_some() {
        if matches!(code, KeyCode::Esc | KeyCode::Char('q' | 's')) {
            state.submission = None;
            state.dirty = true;
        }
        return Vec::new();
    }
    if state.help {
        if matches!(code, KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q')) {
            state.help = false;
            state.dirty = true;
        }
        return Vec::new();
    }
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
        state.selected = state
            .rows()
            .iter()
            .position(|r| matches!(r, WorkspaceRow::Problem(_)))
            .unwrap_or(0);
        state.dirty = true;
        return state.preview();
    }
    match code {
        KeyCode::Char('L') => {
            state.logs = !state.logs;
        }
        KeyCode::Tab | KeyCode::BackTab if state.screen == Screen::Problem => {
            state.tab = (state.tab + if code == KeyCode::Tab { 1 } else { 3 }) % 4;
            state.detail_scroll = 0;
        }
        KeyCode::PageDown | KeyCode::PageUp if state.screen == Screen::Problem => {
            state.detail_scroll = if code == KeyCode::PageDown {
                state.detail_scroll.saturating_add(8)
            } else {
                state.detail_scroll.saturating_sub(8)
            };
        }
        KeyCode::Char('d') if state.screen == Screen::Problem => {
            state.unified = !state.unified;
        }
        KeyCode::Char('w') if state.screen == Screen::Problem => {
            state.whitespace = !state.whitespace;
        }
        KeyCode::Char('e') if !state.active && !state.busy && state.screen != Screen::Live => {
            let problem = if state.screen == Screen::Workspace {
                state.selected_problem().map(|p| p.id.clone())
            } else {
                state.problem.clone()
            };
            if let Some(problem) = problem {
                state.problem = Some(problem.clone());
                state.busy = true;
                return vec![Effect::Edit(problem)];
            }
        }
        KeyCode::Char('s') if state.screen == Screen::Problem && !state.active && !state.busy => {
            if let Some(problem) = state.problem.clone() {
                state.busy = true;
                state.note = "Preparing source-copy submission…".into();
                state.dirty = true;
                return vec![Effect::Submit(problem)];
            }
        }
        KeyCode::Enter if state.screen == Screen::Problem && !state.active && !state.busy => {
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
        KeyCode::Char('R') if state.screen == Screen::Problem && !state.active && !state.busy => {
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
        KeyCode::Char('?') => {
            state.help = true;
        }
        KeyCode::Char('q') => {
            state.quit = true;
        }
        _ if ctrl_c => {
            state.quit = true;
        }
        KeyCode::Char('/') if state.screen == Screen::Workspace => {
            state.filtering = true;
        }
        KeyCode::Esc => {
            state.screen = Screen::Workspace;
            state.filter.clear();
        }
        KeyCode::Down | KeyCode::Char('j') | KeyCode::Up | KeyCode::Char('k') => {
            let down = matches!(code, KeyCode::Down | KeyCode::Char('j'));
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
            state.detail_scroll = 0;
            state.test_selected = if down {
                state
                    .test_selected
                    .saturating_add(1)
                    .min(len.saturating_sub(1))
            } else {
                state.test_selected.saturating_sub(1)
            };
        }
        KeyCode::Enter | KeyCode::Right | KeyCode::Left | KeyCode::Char('h' | 'l' | ' ')
            if state.screen == Screen::Workspace =>
        {
            if let Some(row) = state.rows().get(state.selected).cloned() {
                match row {
                    WorkspaceRow::Contest(name) => {
                        if !state.collapsed.remove(&name) {
                            state.collapsed.insert(name);
                        }
                    }
                    WorkspaceRow::Problem(i)
                        if matches!(code, KeyCode::Enter | KeyCode::Right | KeyCode::Char('l')) =>
                    {
                        state.problem = Some(state.problems[i].id.clone());
                        state.screen = Screen::Problem;
                        state.test_selected = 0;
                        state.keep_test = None;
                    }
                    _ => {}
                }
            }
        }
        KeyCode::Char('t' | 'T') if !state.active && !state.busy => {
            let id = if state.screen == Screen::Workspace {
                state.selected_problem().map(|p| p.id.clone())
            } else {
                state.problem.clone()
            };
            if let Some(id) = id {
                let cases = if code == KeyCode::Char('T') {
                    state
                        .reports
                        .get(&id)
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
                if code == KeyCode::Char('T') && cases.is_empty() {
                    state.note = "No failed tests in the latest report".into();
                    state.dirty = true;
                    return Vec::new();
                }
                return state.start_tests(Request::tests(id, &cases), &cases);
            }
        }
        KeyCode::Char('r') if !state.active && !state.busy => {
            state.remember_test();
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
            Msg::DocumentLoaded(Box::new(Loaded::Workspace(Ok(problems)))),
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
        let report = Box::new(Report::parse(&value).unwrap());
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
                .map(|arg| std::ffi::OsString::from(*arg))
                .collect::<Vec<_>>()
        );
        assert_eq!(request.problem.as_deref(), Some("local:p"));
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
        assert!(state.note.contains("SCORE"));
        assert!(state.note.contains("0.010 ms"));
        key(&mut state, KeyCode::Char('L'));
        assert!(state.logs);
        assert_eq!(state.stderr.back().unwrap(), "last diagnostic");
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
            key(&mut state, KeyCode::Tab).as_slice(),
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
            KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE),
        );
        let key = state.detail_key().unwrap();
        update(
            &mut state,
            Msg::DocumentLoaded(Box::new(Loaded::Detail {
                key,
                detail: Box::new(Detail {
                    focus: 20,
                    ..Detail::default()
                }),
            })),
        );
        assert_eq!(state.detail_scroll, 19);
    }

    #[test]
    fn edit_submit_and_pane_controls_are_effects() {
        let mut state = scored_problem();
        assert!(
            key(&mut state, KeyCode::Char('e'))
                .iter()
                .any(|e| matches!(e, Effect::Edit(id) if id == "local:p"))
        );
        let effects = update(&mut state, Msg::Edited(Ok(())));
        assert!(effects.iter().any(|e| matches!(e, Effect::LoadWorkspace)));
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::LoadReport { .. }))
        );
        assert!(
            key(&mut state, KeyCode::Char('s'))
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
                run: "r00000".into(),
                test: Some("a".into()),
                role: "test".into(),
            },
        );
        apply_event(
            &mut s,
            Event::RunStarted {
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
            ["test", "--events", "--case", "a"].map(|arg| std::ffi::OsString::from(*arg))
        );
        assert_eq!(s.live.rows["a"].phase, "queued");
    }
}
