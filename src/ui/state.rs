//! Pure Elm-style state transitions; all I/O is described by Effects.
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::collections::{BTreeMap, BTreeSet};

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
        self.reports.remove(&problem);
        self.notes.remove(&problem);
        self.pending.insert(problem.clone());
        Effect::LoadReport { problem, job }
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
}
#[derive(Debug)]
pub enum Effect {
    LoadWorkspace,
    LoadReport {
        problem: String,
        job: Option<String>,
    },
    Start(Request),
    Cancel,
}

pub fn update(state: &mut State, msg: Msg) -> Vec<Effect> {
    match msg {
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
                    if state.live.job.is_empty() {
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
                                state.test_selected = 0;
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
            state.reports.remove(&state.live.problem);
            state.notes.remove(&state.live.problem);
            state.notes.remove(&id);
            state.live.problem.clone_from(&id);
            state.reports.insert(id.clone(), report);
            state.problem = Some(id);
            state.screen = Screen::Problem;
            state.test_selected = 0;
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
                    }
                    _ => {}
                }
            }
        }
        KeyCode::Char('t' | 'T') if !state.active => {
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
                state.problem = Some(id.clone());
                state.active = true;
                state.screen = Screen::Live;
                *state.live = Live::default();
                state.live.problem = id.clone();
                state.note.clear();
                state.test_selected = 0;
                for case in &cases {
                    state.live.rows.insert(
                        case.clone(),
                        LiveRow {
                            phase: "queued".into(),
                            ..LiveRow::default()
                        },
                    );
                }
                state.dirty = true;
                return vec![Effect::Start(Request::tests(id, &cases))];
            }
        }
        KeyCode::Char('r') if !state.active => {
            let problem = if state.screen == Screen::Workspace {
                state.selected_problem().map(|p| p.id.clone())
            } else {
                state.problem.clone()
            };
            state.reports.clear();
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
            ["test", "--events", "--case", "a"].map(std::ffi::OsString::from)
        );
        assert_eq!(s.live.rows["a"].phase, "queued");
    }
}
