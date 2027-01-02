//! Context menus capture identity, never a row number. The reducer remains the
//! only dispatcher; menu, keyboard and footer all submit the same actions.
use super::{
    actions::{self, Action, Context, Descriptor, Key, Section, TargetKind},
    state::{Effect, Screen, State, WorkspaceRow},
};
use crate::query::fuzzy::{Candidate, Pattern};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

#[derive(Clone, Debug)]
pub struct Captured {
    pub context: Context,
    pub problem: Option<String>,
    pub contest: Option<String>,
    pub test: Option<String>,
    pub job: Option<String>,
    pub started: Option<std::time::Instant>,
    pub running: bool,
    pub failure: Option<String>,
    pub title: String,
}
impl Captured {
    pub fn new(state: &State) -> Self {
        let context = super::state::binding_context(state);
        let contest = if state.screen == Screen::Workspace {
            match state.rows().get(state.selected) {
                Some(WorkspaceRow::Contest(name)) => Some(name.clone()),
                _ => None,
            }
        } else {
            None
        };
        let problem = if state.screen == Screen::Workspace {
            state.selected_problem().map(|p| p.id.clone())
        } else if state.screen == Screen::Live || super::browser::stage_result(state) {
            Some(state.live.problem.clone()).filter(|p| !p.is_empty())
        } else if state.screen == Screen::Comparison {
            state
                .history
                .compared
                .as_ref()
                .map(|pair| pair.comparison.problem.clone())
        } else {
            state.problem.clone()
        };
        let test = if state.screen == Screen::Comparison {
            state.history.compared.as_ref().and_then(|pair| {
                pair.comparison
                    .rows
                    .get(pair.comparison.selected)
                    .map(|row| row.id.clone())
            })
        } else if matches!(state.screen, Screen::Problem | Screen::Transcript) {
            state
                .report()
                .and_then(|r| r.tests.get(state.test_selected))
                .map(|t| t.id.clone())
        } else {
            None
        };
        let job = if state.screen == Screen::History {
            state
                .history
                .visible()
                .get(state.history.selected)
                .and_then(|i| state.history.entries.get(*i))
                .map(|e| e.job.clone())
        } else if state.screen == Screen::Comparison {
            state
                .history
                .compared
                .as_ref()
                .map(|pair| format!("{}/{}", pair.comparison.older, pair.comparison.newer))
        } else if state.stress.running {
            Some(state.stress.live.job.clone())
        } else if state.active {
            Some(state.live.job.clone())
        } else {
            None
        };
        let started = if state.stress.running {
            state.stress.live.started
        } else if state.active {
            state.live.started
        } else {
            None
        };
        let failure = if state.screen == Screen::Stress {
            state
                .stress
                .listing
                .failures
                .get(state.stress.selected)
                .and_then(|f| f.id.clone())
        } else {
            None
        };
        let title = if state.submission.is_some() {
            format!(
                "Submission of {}",
                super::format::name(problem.as_deref().unwrap_or_default())
            )
        } else if let Some(contest) = &contest {
            format!("Contest {contest}")
        } else if let Some(test) = &test {
            format!(
                "Test {test} of {}",
                super::format::name(problem.as_deref().unwrap_or_default())
            )
        } else if let Some(job) = &job {
            format!("Job {}", super::format::short_id(job))
        } else if let Some(failure) = &failure {
            format!("Stress failure {}", super::format::short_id(failure))
        } else if let Some(problem) = &problem {
            format!("Problem {}", super::format::name(problem))
        } else {
            "Workspace".into()
        };
        Self {
            context,
            problem,
            contest,
            test,
            job,
            started,
            running: state.active || state.stress.running,
            failure,
            title,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Entry {
    pub descriptor: Descriptor,
    pub key: String,
    pub availability: Result<(), String>,
}
#[derive(Debug)]
pub struct Menu {
    pub target: Captured,
    pub entries: Vec<Entry>,
    pub query: String,
    pub selected: usize,
    pub help: bool,
    pub filtering: bool,
}
impl Menu {
    pub fn visible(&self) -> Vec<usize> {
        let pattern = Pattern::new(&self.query);
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(i, entry)| {
                let text = format!(
                    "{} {} {} {}",
                    entry.descriptor.label,
                    entry.descriptor.id,
                    entry.descriptor.description,
                    entry.key
                );
                pattern.score(&Candidate::new(&text)).map(|_| i)
            })
            .collect()
    }
    pub fn move_selection(&mut self, down: bool) {
        self.selected = if down {
            self.selected
                .saturating_add(1)
                .min(self.visible().len().saturating_sub(1))
        } else {
            self.selected.saturating_sub(1)
        };
    }
}

fn workspace_action(action: Action) -> bool {
    !matches!(action, Action::Actions | Action::Workspace)
        && actions::descriptors().iter().any(|descriptor| {
            descriptor.action == action && descriptor.section == Section::Workspace
        })
}
fn applicable(descriptor: Descriptor, context: Context) -> bool {
    descriptor.applies(context)
        || (context == Context::Screen(Screen::Stress)
            && descriptor.bound_in(Context::StressControl))
}
fn key_for(state: &State, context: Context, action: Action) -> Option<String> {
    state.bindings.hint_for(context, action).or_else(|| {
        (context == Context::Screen(Screen::Stress))
            .then(|| state.bindings.hint_for(Context::StressControl, action))
            .flatten()
    })
}
pub fn entries(state: &State, target: &Captured) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut descriptors = actions::descriptors().to_vec();
    descriptors.sort_by_key(|descriptor| descriptor.context_rank(target.context));
    for descriptor in descriptors {
        if actions::pure_navigation(descriptor.action)
            || !applicable(descriptor, target.context)
            || entries
                .iter()
                .any(|e| e.descriptor.action == descriptor.action)
        {
            continue;
        }
        let mut descriptor = descriptor;
        if descriptor.target == TargetKind::Problem && target.test.is_some() {
            descriptor.section = Section::Screen;
        }
        if target.contest.is_some() && matches!(descriptor.action, Action::Archive | Action::Open) {
            descriptor.target = TargetKind::Contest;
        }
        let key = key_for(state, target.context, descriptor.action).unwrap_or_default();
        entries.push(Entry {
            key,
            availability: descriptor.available(state, target),
            descriptor,
        });
    }
    if state.flows.task.is_some() && target.context == Context::Form {
        entries.retain(|entry| {
            matches!(
                entry.descriptor.action,
                Action::Actions
                    | Action::Palette
                    | Action::Help
                    | Action::Accept
                    | Action::Back
                    | Action::Quit
            )
        });
        for entry in &mut entries {
            if entry.descriptor.action == Action::Accept {
                entry.descriptor.label = "Activate focused control";
            }
            if entry.descriptor.action == Action::Back {
                entry.descriptor.label = "Cancel form";
            }
        }
    }
    entries.sort_by_key(|e| e.descriptor.section);
    entries
}
pub fn open(state: &mut State, help: bool) {
    state.help = false;
    let target = Captured::new(state);
    let entries = entries(state, &target);
    state.bindings.clear_pending();
    state.help = help;
    state.menu = Some(Box::new(Menu {
        target,
        entries,
        query: String::new(),
        selected: 0,
        help,
        filtering: false,
    }));
    state.dirty = true;
}
pub fn refresh(state: &mut State) {
    let Some(menu) = &state.menu else { return };
    let availability: Vec<_> = menu
        .entries
        .iter()
        .map(|entry| availability(state, &menu.target, entry.descriptor.action))
        .collect();
    let menu = state.menu.as_mut().unwrap();
    for (entry, availability) in menu.entries.iter_mut().zip(availability) {
        if entry.availability != availability {
            entry.availability = availability;
            state.dirty = true;
        }
    }
}
pub fn availability(state: &State, target: &Captured, action: Action) -> Result<(), String> {
    let require = |condition, reason: &str| {
        if condition {
            Ok(())
        } else {
            Err(reason.to_string())
        }
    };
    if matches!(action, Action::Playback { .. })
        && (state.active || state.busy || state.timeline.saved_report.is_some())
    {
        return Err("A playback or job is already running".into());
    }
    let report = target.problem.as_ref().and_then(|id| {
        state
            .history
            .shown
            .as_deref()
            .filter(|r| &r.problem == id)
            .or_else(|| state.reports.get(id).map(Box::as_ref))
    });
    let descriptor = actions::descriptors()
        .iter()
        .copied()
        .find(|d| d.action == action && applicable(*d, target.context));
    if let Some(d) = descriptor {
        match d.target {
            TargetKind::Problem
                if !matches!(action, Action::OpenUrl | Action::Open | Action::Archive) =>
            {
                require(
                    target
                        .problem
                        .as_ref()
                        .is_some_and(|id| state.problems.iter().any(|p| &p.id == id)),
                    "No problem selected",
                )?;
            }
            TargetKind::Contest => {
                require(target.contest.is_some(), "Select a contest header")?;
                require(
                    state.rows().iter().any(|row| {
                        matches!(row,
                    WorkspaceRow::Contest(name) if Some(name) == target.contest.as_ref())
                    }),
                    "The captured contest is no longer available",
                )?;
            }
            TargetKind::Test => {
                require(target.test.is_some(), "No test selected")?;
                let present = if target.context == Context::Screen(Screen::Comparison) {
                    state.history.compared.as_ref().is_some_and(|pair| {
                        Some(format!(
                            "{}/{}",
                            pair.comparison.older, pair.comparison.newer
                        )) == target.job
                            && pair
                                .comparison
                                .rows
                                .iter()
                                .any(|row| Some(&row.id) == target.test.as_ref())
                    })
                } else {
                    report.is_some_and(|report| {
                        report
                            .tests
                            .iter()
                            .any(|test| Some(&test.id) == target.test.as_ref())
                    })
                };
                require(present, "The captured test is no longer available")?;
            }
            TargetKind::StressFailure => {
                require(target.failure.is_some(), "No saved stress failure selected")?;
                require(
                    state
                        .stress
                        .listing
                        .failures
                        .iter()
                        .any(|failure| failure.id == target.failure),
                    "The captured stress failure is no longer available",
                )?;
            }
            _ => {}
        }
    }
    if matches!(
        action,
        Action::RunTests { .. }
            | Action::AddTest
            | Action::RunOptions
            | Action::ChooseTests
            | Action::SetStatus
            | Action::Tags
            | Action::Notes
            | Action::DebugTests
            | Action::Debugger
            | Action::DebuggerSubmission
            | Action::DebuggerFailure
            | Action::Edit
            | Action::CopySource
            | Action::StageSubmit
            | Action::SubmitForm
            | Action::DebugSubmission
            | Action::OpenSubmission
            | Action::Rerun
            | Action::RunSelectedTest
            | Action::Refresh
            | Action::Fetch
            | Action::Archive
            | Action::Doctor
            | Action::Add
            | Action::Contests
            | Action::NewSearch
            | Action::Replay { .. }
            | Action::Promote
    ) {
        require(
            !(state.active || state.busy || state.flows.running || state.palette.running),
            "A job or operation is already running",
        )?;
    }
    match action {
        Action::OpenSubmission | Action::DebuggerSubmission => require(
            state
                .problems
                .iter()
                .any(|problem| Some(&problem.id) == target.problem.as_ref() && problem.prepared),
            "no submission yet; prepare one first",
        ),
        Action::Edit if target.context == Context::Screen(Screen::Guided) => require(
            state.flows.stage_summary && state.flows.artifact.is_some(),
            "No prepared file is available",
        ),
        Action::TabGo { n } => require(
            usize::from(n) <= state.work_tab_count,
            "No work tab at this position",
        ),
        Action::TabNext | Action::TabPrev => require(state.work_tab_count > 1, "Only one work tab"),
        Action::TabMoveLeft => require(state.work_tab_index > 0, "Already the first work tab"),
        Action::TabMoveRight => require(
            state.work_tab_index + 1 < state.work_tab_count,
            "Already the last work tab",
        ),
        Action::TabAdd => require(
            state.work_tab_count < 9 && (target.problem.is_some() || target.contest.is_some()),
            "Select a problem or contest; at most nine tabs",
        ),
        Action::Open if target.context == Context::Screen(Screen::Workspace) => require(
            target.problem.is_some() || target.contest.is_some(),
            "No item selected",
        ),
        Action::Playback { mode } => {
            let Some(session) = state.timeline.session.as_ref() else {
                return Err("No interactive transcript selected".into());
            };
            if mode == actions::Playback::Preserved && session.persistent {
                return Err("Persistent cases support current-program playback only".into());
            }
            require(session.dir.is_some(), "Retained transcript unavailable")
        }
        Action::Accept if target.context == Context::StressConfirm => {
            require(false, "Promotion is applied directly")
        }
        Action::Accept
            if target.context == Context::FormReview && state.flows.archive.is_some() =>
        {
            require(
                state
                    .flows
                    .archive
                    .as_ref()
                    .is_some_and(|review| review.enabled()),
                "Apply is disabled until the review is complete",
            )
        }
        Action::Palette => require(!state.palette.running, "Palette command is still running"),
        Action::Complete => require(!state.palette.choices.is_empty(), "No completion selected"),
        Action::Recall { .. } => require(!state.palette.history.is_empty(), "No command history"),
        Action::Accept if target.context == Context::PaletteConfirm => {
            require(state.flows.archive.is_some(), "No successful plan is ready")
        }
        Action::RunTests { failed: true } => require(
            report.is_some_and(|r| r.tests.iter().any(|t| t.failed())),
            "No failed tests in the latest report",
        ),
        Action::Rerun => require(
            report.is_some_and(|r| r.tests.iter().any(|t| t.rerunnable)),
            "No failed interactive sessions in the shown report",
        ),
        Action::CancelJob | Action::Interrupt if target.running => {
            require(state.active || state.stress.running, "No running job")?;
            let (job, started) = if state.stress.running {
                (&state.stress.live.job, state.stress.live.started)
            } else {
                (&state.live.job, state.live.started)
            };
            let same = if target.started.is_some() {
                target.started == started
            } else {
                target.job.as_ref().is_some_and(|captured| captured == job)
            };
            require(same, "The captured job has finished or been replaced")
        }
        Action::CancelJob => require(
            false,
            if state.active || state.stress.running {
                "No running job was targeted"
            } else {
                "No running job"
            },
        ),
        Action::Interrupt => require(
            !(state.active || state.stress.running),
            "A job started; choose Cancel or Quit explicitly",
        ),
        Action::Open if target.context == Context::Screen(Screen::History) => {
            let entry = state
                .history
                .entries
                .iter()
                .find(|entry| Some(&entry.job) == target.job.as_ref())
                .ok_or("No job selected")?;
            match &entry.loaded {
                Some(Ok(_)) => Ok(()),
                Some(Err(reason)) => Err(super::documents::clean(reason)),
                None => Err("Job report is loading".into()),
            }
        }
        Action::Mark => {
            require(target.job.is_some(), "No job selected")?;
            require(
                state
                    .history
                    .entries
                    .iter()
                    .any(|entry| Some(&entry.job) == target.job.as_ref()),
                "The captured job is no longer available",
            )
        }
        Action::Compare => {
            require(target.job.is_some(), "No job selected")?;
            require(
                state
                    .history
                    .entries
                    .iter()
                    .any(|entry| Some(&entry.job) == target.job.as_ref()),
                "The captured job is no longer available",
            )?;
            require(!state.history.comparing, "Comparison is loading")?;
            require(state.history.entries.len() > 1, "No other job to compare")
        }
        Action::Timeline => require(
            report
                .and_then(|r| r.tests.iter().find(|t| Some(&t.id) == target.test.as_ref()))
                .is_some_and(|t| {
                    t.session
                        .as_ref()
                        .is_some_and(|session| session.dir.is_some())
                }),
            "No retained transcript for this test",
        ),
        Action::Replay { preserved: true } => require(
            state
                .stress
                .listing
                .failures
                .iter()
                .find(|f| f.id == target.failure)
                .is_some_and(|f| f.binaries == "all"),
            "Retained programs unavailable",
        ),
        Action::OpenUrl => state
            .submission
            .as_ref()
            .and_then(|s| s.url.as_deref())
            .filter(|_| target.context == Context::Submission)
            .or_else(|| {
                super::browser::stage_result(state)
                    .then_some(state.flows.submit_url.as_deref())
                    .flatten()
            })
            .or_else(|| {
                state
                    .problems
                    .iter()
                    .find(|p| Some(&p.id) == target.problem.as_ref())
                    .and_then(|p| p.url.as_deref())
            })
            .map(|_| ())
            .ok_or_else(|| "No page URL for this target".into()),
        _ => Ok(()),
    }
}
pub fn run(state: &mut State, index: usize) -> Vec<Effect> {
    let Some(menu) = state.menu.as_ref() else {
        return Vec::new();
    };
    let Some(entry) = menu.entries.get(index) else {
        return Vec::new();
    };
    let action = entry.descriptor.action;
    let needs_workspace_row = (matches!(
        entry.descriptor.target,
        TargetKind::Problem | TargetKind::Contest
    ) && (menu.target.problem.is_some()
        || menu.target.contest.is_some()))
        || action == Action::TabAdd;
    let target = menu.target.clone();
    if let Err(reason) = availability(state, &target, action) {
        state.note = reason;
        state.dirty = true;
        return Vec::new();
    }
    // Resolve the captured identities after refresh, and refuse vanished targets.
    if target.context == Context::Screen(Screen::Workspace) {
        let position = state.rows().iter().position(|row| match row {
            WorkspaceRow::Problem(i) => Some(&state.problems[*i].id) == target.problem.as_ref(),
            WorkspaceRow::Contest(name) => Some(name) == target.contest.as_ref(),
        });
        if let Some(position) = position {
            state.selected = position;
        } else if needs_workspace_row {
            state.note = "The captured item is no longer available".into();
            return Vec::new();
        }
    } else if let Some(problem) = &target.problem {
        state.problem = Some(problem.clone());
    }
    if let Some(test) = &target.test
        && target.context == Context::Screen(Screen::Comparison)
    {
        let position = state
            .history
            .compared
            .as_ref()
            .filter(|pair| {
                Some(format!(
                    "{}/{}",
                    pair.comparison.older, pair.comparison.newer
                )) == target.job
            })
            .and_then(|pair| pair.comparison.rows.iter().position(|row| &row.id == test));
        if let Some(position) = position {
            state.history.compared.as_mut().unwrap().comparison.selected = position;
        } else if action == Action::Open {
            state.note = "The captured comparison test is no longer available".into();
            return Vec::new();
        }
    } else if let Some(test) = &target.test {
        if let Some(position) = state
            .report()
            .and_then(|r| r.tests.iter().position(|t| &t.id == test))
        {
            state.test_selected = position;
        } else if matches!(action, Action::RunSelectedTest | Action::Timeline) {
            state.note = "The captured test is no longer available".into();
            return Vec::new();
        }
    }
    if let Some(job) = &target.job
        && matches!(action, Action::Open | Action::Mark | Action::Compare)
    {
        if target.context == Context::Screen(Screen::History) {
            if let Some(position) = state
                .history
                .visible()
                .iter()
                .position(|i| state.history.entries[*i].job == *job)
            {
                state.history.selected = position;
            } else {
                state.note = "The captured job is no longer available".into();
                return Vec::new();
            }
        }
    }
    if let Some(failure) = &target.failure
        && matches!(
            action,
            Action::Replay { .. } | Action::Promote | Action::OpenInput
        )
    {
        if let Some(position) = state
            .stress
            .listing
            .failures
            .iter()
            .position(|f| f.id.as_ref() == Some(failure))
        {
            state.stress.selected = position;
        } else {
            state.note = "The captured failure is no longer available".into();
            return Vec::new();
        }
    }
    state.menu = None;
    state.help = false;
    dispatch(state, action)
}
pub fn dispatch(state: &mut State, action: Action) -> Vec<Effect> {
    if !matches!(action, Action::Actions | Action::Help) {
        let target = Captured::new(state);
        if let Err(reason) = availability(state, &target, action) {
            state.note = reason;
            state.dirty = true;
            return Vec::new();
        }
    }
    if !matches!(action, Action::Actions | Action::Help) {
        state.filtering = false;
    }
    if workspace_action(action)
        && !matches!(action, Action::Help | Action::Palette)
        && !(action == Action::Quit && state.submission.is_some())
    {
        state.palette.open = false;
        state.submission = None;
        state.logs = false;
    }
    match action {
        Action::Fetch => super::flows::open(state, "fetch"),
        Action::Add => super::flows::open(state, "add"),
        Action::Doctor => super::flows::inspect(state),
        Action::History => {
            let previous = (state.screen == Screen::History).then_some(state.history.previous);
            let effects = super::history::open(state);
            if let Some(previous) = previous {
                state.history.previous = previous;
            }
            effects
        }
        Action::Contests => super::flows::open(state, "contests"),
        Action::SetStatus => {
            super::picker::choices::open(state, super::picker::choices::Kind::Status)
        }
        Action::Tags => super::picker::choices::open(state, super::picker::choices::Kind::Tags),
        Action::Notes => super::picker::choices::notes(state),
        Action::GoProblem => {
            super::picker::choices::open(state, super::picker::choices::Kind::Problem)
        }
        Action::FindTest => super::picker::choices::open(state, super::picker::choices::Kind::Test),
        Action::FindFailure => {
            super::picker::choices::open(state, super::picker::choices::Kind::Failure)
        }
        Action::AddTest => super::flows::open(state, "test-add"),
        Action::RunOptions => super::flows::open(state, "test"),
        Action::ChooseTests => {
            super::picker::choices::open(state, super::picker::choices::Kind::RunTests)
        }
        _ => super::state::apply(state, action),
    }
}
pub enum Input {
    Run(usize),
    Close,
    None,
}
pub fn input(menu: &mut Menu, bindings: &mut super::bindings::Bindings, key: KeyEvent) -> Input {
    match key.code {
        KeyCode::Esc => return Input::Close,
        KeyCode::Up => menu.move_selection(false),
        KeyCode::Down => menu.move_selection(true),
        KeyCode::Enter => {
            if let Some(index) = menu.visible().get(menu.selected).copied() {
                return Input::Run(index);
            }
        }
        KeyCode::Backspace => {
            menu.query.pop();
            menu.selected = 0;
        }
        KeyCode::Char('/') if !menu.filtering => {
            menu.filtering = true;
            bindings.clear_pending();
        }
        _ => {
            if !menu.filtering {
                let targets = bindings.press(
                    menu.target.context,
                    Key::from(key),
                    std::time::Instant::now(),
                );
                if let Some(index) = targets.iter().find_map(|target| {
                    if let crate::config::keys::Target::Action(action) = target {
                        menu.entries
                            .iter()
                            .position(|entry| entry.descriptor.action == *action)
                    } else {
                        None
                    }
                }) {
                    return Input::Run(index);
                }
            }
            if let KeyCode::Char(c) = key.code
                && !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                && bindings.hint().is_none()
            {
                menu.filtering = true;
                menu.query.push(c);
                menu.selected = 0;
            }
        }
    }
    Input::None
}
pub fn key(state: &mut State, key: KeyEvent) -> Vec<Effect> {
    let Some(menu) = state.menu.as_mut() else {
        return Vec::new();
    };
    state.dirty = true;
    match input(menu, &mut state.bindings, key) {
        Input::Run(index) => run(state, index),
        Input::Close => {
            state.menu = None;
            state.help = false;
            Vec::new()
        }
        Input::None => Vec::new(),
    }
}

pub fn draw(state: &State, frame: &mut Frame<'_>, area: Rect, theme: super::theme::Theme) {
    let Some(menu) = &state.menu else { return };
    draw_menu(menu, &state.mouse.hits, frame, area, theme);
}
pub fn draw_menu(
    menu: &Menu,
    hits: &super::mouse::Hits,
    frame: &mut Frame<'_>,
    area: Rect,
    theme: super::theme::Theme,
) {
    let width = area.width.saturating_sub(4).min(94);
    let height = area.height.saturating_sub(4);
    let popup = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    let separator = if theme.ascii { " | " } else { " — " };
    let title = format!(
        " {}{separator}{} ",
        if menu.help { "Help" } else { "Actions" },
        super::documents::clean(&menu.target.title)
    );
    frame.render_widget(
        Block::default()
            .border_set(theme.rounded_borders())
            .borders(Borders::ALL)
            .title(title)
            .style(theme.text()),
        popup,
    );
    hits.add(popup, super::mouse::Target::Menu, None);
    let inner = super::mouse::inner(popup);
    frame.render_widget(
        Paragraph::new(format!(
            "Filter: {}  | {}",
            super::documents::clean(&menu.query),
            if theme.ascii {
                "Up/Down select | Enter run | Esc close"
            } else {
                "↑/↓ select · Enter run · Esc close"
            }
        ))
        .style(theme.dim()),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let visible = menu.visible();
    // Section headings count as real lines, while selection and hit indices
    // always refer to action rows.
    let mut lines = Vec::new();
    let mut section = None;
    let mut selected_line = 0;
    for (position, index) in visible.iter().enumerate() {
        let entry = &menu.entries[*index];
        if section != Some(entry.descriptor.section) {
            section = Some(entry.descriptor.section);
            lines.push((
                None,
                Line::styled(entry.descriptor.section.label(), theme.accent()),
            ));
        }
        if position == menu.selected {
            selected_line = lines.len();
        }
        let reason = entry
            .availability
            .as_ref()
            .err()
            .map_or(String::new(), |reason| format!("{separator}{reason}"));
        let text = format!(
            "{} {:<46} {}{}",
            if position == menu.selected {
                if theme.ascii { ">" } else { "›" }
            } else {
                " "
            },
            ui_text(entry.descriptor.label, theme.ascii),
            entry.key,
            reason
        );
        let style = if entry.availability.is_err() {
            theme.dim()
        } else if position == menu.selected {
            theme.accent()
        } else {
            theme.text()
        };
        lines.push((Some(position), Line::styled(text, style)));
    }
    let capacity = usize::from(inner.height.saturating_sub(3));
    let start = selected_line.saturating_sub(capacity.saturating_sub(1));
    for (line, (index, text)) in lines.into_iter().skip(start).take(capacity).enumerate() {
        let rect = Rect::new(inner.x, inner.y + 1 + line as u16, inner.width, 1);
        frame.render_widget(Paragraph::new(text), rect);
        if let Some(index) = index {
            hits.add(rect, super::mouse::Target::Menu, Some(index));
        }
    }
    if let Some(entry) = visible.get(menu.selected).map(|i| &menu.entries[*i]) {
        let description = entry
            .availability
            .as_ref()
            .err()
            .map_or(entry.descriptor.description, String::as_str);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                ui_text(description, theme.ascii),
                theme.dim(),
            ))),
            Rect::new(inner.x, inner.bottom().saturating_sub(1), inner.width, 1),
        );
    }
}

pub fn footer(state: &State, frame: &mut Frame<'_>, area: Rect, theme: super::theme::Theme) {
    let target = Captured::new(state);
    let mut rows = entries(state, &target);
    if state.flows.task.is_some() {
        rows.retain(|entry| {
            matches!(
                entry.descriptor.action,
                Action::Actions | Action::Palette | Action::Help
            )
        });
    }
    footer_entries(
        &rows,
        &state.bindings,
        (target.context, Context::Screen(state.screen)),
        &state.mouse.hits,
        frame,
        area,
        theme,
    );
}

/// Every terminal frontend uses the same descriptor labels and button layout.
/// The fallback context supplies the advertised Commands/Help shortcut while a
/// text field owns printable input; clicking remains available in that field.
pub(super) fn footer_entries(
    entries: &[Entry],
    bindings: &super::bindings::Bindings,
    (context, fallback): (Context, Context),
    hits: &super::mouse::Hits,
    frame: &mut Frame<'_>,
    area: Rect,
    theme: super::theme::Theme,
) {
    let mut actions = vec![Action::Actions, Action::Palette, Action::Help];
    actions.extend(
        entries
            .iter()
            .map(|e| e.descriptor.action)
            .filter(|a| !matches!(a, Action::Actions | Action::Palette | Action::Help)),
    );
    let mut x = area.x;
    for action in actions {
        let Some(entry) = entries.iter().find(|e| e.descriptor.action == action) else {
            continue;
        };
        let label = match action {
            Action::Actions => "Actions",
            Action::Palette => "Commands",
            Action::Help => "Help",
            _ => entry.descriptor.label,
        };
        let key = (!entry.key.is_empty())
            .then(|| entry.key.clone())
            .or_else(|| bindings.hint_for(context, action))
            .or_else(|| {
                matches!(action, Action::Palette | Action::Help)
                    .then(|| bindings.hint_for(fallback, action))
                    .flatten()
            })
            .unwrap_or_default();
        if key.is_empty() && !matches!(action, Action::Actions | Action::Palette | Action::Help) {
            continue;
        }
        let text = format!(" {key} {} ", ui_text(label, theme.ascii));
        let width = Line::from(text.clone()).width() as u16;
        if width > area.right().saturating_sub(x) {
            if action == Action::Actions {
                let width = area.width.min(7);
                let rect = Rect::new(x, area.y, width, 1);
                frame.render_widget(Paragraph::new("Actions").style(theme.accent()), rect);
                hits.add(rect, super::mouse::Target::Footer(action), None);
                x += width;
            }
            continue;
        }
        let rect = Rect::new(x, area.y, width, 1);
        let style = if entry.availability.is_err() {
            theme.dim()
        } else {
            theme.accent()
        };
        frame.render_widget(Paragraph::new(text).style(style), rect);
        hits.add(rect, super::mouse::Target::Footer(action), None);
        x += width;
        if action == Action::Help
            && let Some(hint) = bindings.hint()
        {
            frame.render_widget(
                Paragraph::new(hint).style(theme.dim()),
                Rect::new(x, area.y, area.right().saturating_sub(x), 1),
            );
            break;
        }
        if action == Action::Help {
            for (index, binding) in bindings.effective(context).into_iter().enumerate() {
                if !matches!(
                    binding.target,
                    crate::config::keys::Target::Command(_) | crate::config::keys::Target::Mode(_)
                ) {
                    continue;
                }
                let text = format!(
                    " {} {} ",
                    binding.text(),
                    super::documents::clean(&binding.target.label())
                );
                let width = Line::from(text.clone()).width() as u16;
                if width > area.right().saturating_sub(x) {
                    continue;
                }
                let rect = Rect::new(x, area.y, width, 1);
                frame.render_widget(Paragraph::new(text).style(theme.accent()), rect);
                hits.add(rect, super::mouse::Target::BoundFooter, Some(index));
                x += width;
            }
        }
    }
}
fn ui_text(text: &str, ascii: bool) -> String {
    if ascii {
        text.replace('…', "...")
    } else {
        text.into()
    }
}
