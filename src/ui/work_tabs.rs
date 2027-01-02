//! The work-tab shell owns lifetimes and routing; each tab retains the ordinary
//! state machine, child boundary and metadata workers.
#[cfg(test)]
use ratatui::crossterm::event::KeyCode;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};

use ratatui::{
    Frame,
    crossterm::event::{KeyEventKind, MouseButton, MouseEventKind},
    layout::Rect,
    text::Span,
    widgets::{Clear, Paragraph},
};

use super::actions::Action;
use super::runner::{JobRunner, ProcessRunner, Request, RunnerEvent, RunningJob};
use super::state::{self, Effect, Loaded, Msg, Screen, State};
use super::{Workers, documents, theme::Theme};
use crate::storage::tabs::{self, Entry, Kind, Tabs, Target};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct TabId(u64);
#[cfg(test)]
impl TabId {
    /// Lets tests of other UI modules tag watch controls with a tab.
    pub(super) fn for_test(id: u64) -> Self {
        Self(id)
    }
}

/// None is reserved for the single shared workspace load. Every other reply
/// carries an owner, including notices from polling and suspended foregrounds.
pub(super) type Delivery = (Option<TabId>, Msg);

#[derive(Debug)]
pub(super) struct Tab {
    pub id: TabId,
    pub target: Option<Entry>,
    transient: Option<Entry>,
    pub state: State,
    pub job: Option<RunningJob>,
    pub events: Sender<RunnerEvent>,
    pub inbox: Receiver<RunnerEvent>,
    pub workers: Workers,
    pub queued: bool,
    foreground_ready: bool,
    console_return: bool,
    last_console: bool,
    finished: Option<String>,
    job_problem: Option<String>,
    last_stress: bool,
    missing: bool,
}
impl Tab {
    fn new(id: TabId, target: Option<Entry>, state: State) -> Self {
        let (events, inbox) = mpsc::channel();
        Self {
            id,
            target,
            transient: None,
            state,
            job: None,
            events,
            inbox,
            workers: Workers::new(),
            queued: false,
            foreground_ready: false,
            console_return: false,
            last_console: false,
            finished: None,
            job_problem: None,
            last_stress: false,
            missing: false,
        }
    }
    fn shown_target(&self) -> Option<&Entry> {
        self.transient.as_ref().or(self.target.as_ref())
    }
    fn name(&self) -> String {
        self.shown_target().map_or_else(
            || "workspace".into(),
            |entry| {
                if entry.kind == Kind::Contest {
                    format!("contest:{}", entry.reference)
                } else {
                    super::format::name(&entry.reference)
                }
            },
        )
    }
    fn occupied(&self) -> bool {
        self.job.is_some()
            || self.queued
            || self.foreground_ready
            || self.state.active
            || self.state.stress.running
    }
    fn badge(&self) -> String {
        if self.missing {
            return "missing".into();
        }
        if self
            .target
            .as_ref()
            .is_some_and(|entry| entry.kind == Kind::Contest)
            && let Some(members) = &self.state.contest_members
        {
            let solved = self
                .state
                .problems
                .iter()
                .filter(|problem| members.contains(&problem.id) && problem.workflow == "solved")
                .count();
            let mark = if self.state.ascii { "OK" } else { "✓" };
            let mut summary = format!("{solved}/{} {mark}", members.len());
            if self.occupied()
                && let Some(problem) = self.job_problem.as_ref().filter(|id| members.contains(*id))
            {
                let separator = if self.state.ascii { " | " } else { " · " };
                summary.push_str(&format!(
                    "{separator}{} {}",
                    super::format::name(problem),
                    self.job_badge()
                ));
            }
            return summary;
        }
        self.job_badge()
    }
    fn job_badge(&self) -> String {
        if self.queued {
            return "queued".into();
        }
        if self.state.stress.running {
            let live = &self.state.stress.live;
            return match live.budget {
                Some((iterations, _)) if iterations > 0 => format!(
                    "stress {}%",
                    (live.retired.saturating_mul(100) / iterations).min(100)
                ),
                _ => format!("stress {}", live.retired),
            };
        }
        if self.job.is_some() || self.state.active {
            return if self.state.ascii {
                "* running"
            } else {
                "● running"
            }
            .into();
        }
        let outcome = self.finished.as_deref().or_else(|| {
            self.shown_target()
                .and_then(|entry| self.state.reports.get(&entry.reference))
                .map(|report| report.verdict.as_str())
        });
        match outcome {
            Some("passed") => if self.state.ascii { "OK" } else { "✓" }.into(),
            Some("counterexample") => "counterexample".into(),
            Some(_) => if self.state.ascii { "FAIL" } else { "✗" }.into(),
            None => String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Confirmation {
    Close(TabId),
    Quit,
}

#[derive(Debug)]
enum PendingJob {
    Process(Request),
    Console(Request),
}

#[derive(Debug)]
pub(super) struct Shell {
    pub tabs: Vec<Tab>,
    pub current: TabId,
    next_id: u64,
    pub effects: VecDeque<(TabId, Effect)>,
    queue: VecDeque<(TabId, PendingJob)>,
    pub messages: Sender<Delivery>,
    pub inbox: Receiver<Delivery>,
    pub max_running: usize,
    pub bell: bool,
    bells: usize,
    pub notice: Option<String>,
    notice_owner: Option<TabId>,
    confirm: Option<Confirmation>,
    confirm_jobs: String,
    pub quit: bool,
    pub root: Option<PathBuf>,
    recorded: bool,
    pub workspace_loading: bool,
    workspace_again: bool,
    hits: Vec<(Rect, TabId)>,
    /// A single FIFO worker publishes snapshots and executes switch children.
    /// This also orders rapid switches and keeps hooks outside the UI process.
    publications: VecDeque<Publication>,
}

#[derive(Debug)]
struct Publication {
    id: TabId,
    record: Option<Tabs>,
    problem: Option<String>,
}

impl Shell {
    pub fn new(state: State, root: Option<PathBuf>, record: Tabs, recorded: bool) -> Self {
        let (messages, inbox) = mpsc::channel();
        let mut shell = Self {
            tabs: vec![Tab::new(TabId(0), None, state)],
            current: TabId(0),
            next_id: 1,
            effects: VecDeque::new(),
            queue: VecDeque::new(),
            messages,
            inbox,
            max_running: 2,
            bell: false,
            bells: 0,
            notice: None,
            notice_owner: None,
            confirm: None,
            confirm_jobs: String::new(),
            quit: false,
            root,
            recorded,
            workspace_loading: false,
            workspace_again: false,
            hits: Vec::new(),
            publications: VecDeque::new(),
        };
        let selected = record
            .current()
            .and_then(|n| record.entries().get(n - 1))
            .cloned();
        let mut dropped = Vec::new();
        for entry in record.entries() {
            let resolved = shell.root.as_ref().map(|root| tabs::resolve(root, entry));
            if matches!(resolved, Some(Target::Missing)) {
                dropped.push(entry.reference.clone());
                continue;
            }
            let id = shell.insert(entry.clone(), resolved);
            if selected.as_ref() == Some(entry) {
                shell.current = id;
            }
        }
        if shell.tabs.len() > 1 {
            shell.tabs.remove(0);
            if shell.current == TabId(0) {
                shell.current = shell.tabs[0].id;
            }
        }
        if !dropped.is_empty() {
            shell.notice = Some(format!("Dropped missing tabs: {}", dropped.join(", ")));
        }
        shell
            .effects
            .push_back((shell.current, Effect::LoadWorkspace));
        shell
    }
    pub fn current_index(&self) -> usize {
        self.tabs
            .iter()
            .position(|tab| tab.id == self.current)
            .expect("current tab")
    }
    pub fn current_state(&mut self) -> &mut State {
        let index = self.current_index();
        let count = self.tabs.len();
        let state = &mut self.tabs[index].state;
        state.work_tab_count = count;
        state.work_tab_index = index;
        state
    }
    pub fn tab(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }
    fn copied_state(&self) -> State {
        let source = &self.tabs[self.current_index()].state;
        let mut state = State::with_theme(source.theme);
        state.bindings = super::bindings::Bindings::new(source.bindings.user.clone());
        state.ascii = source.ascii;
        state.hyperlinks = source.hyperlinks;
        state.truecolor = source.truecolor;
        state.size = source.size;
        state.palette.config.clone_from(&source.palette.config);
        state.palette.cwd.clone_from(&source.palette.cwd);
        state.problems.clone_from(&source.problems);
        state
            .workspace_selection
            .clone_from(&source.workspace_selection);
        #[cfg(any(test, feature = "http-test-hooks"))]
        {
            state.capture_live = source.capture_live;
        }
        state
    }
    fn insert(&mut self, entry: Entry, resolved: Option<Target>) -> TabId {
        let id = TabId(self.next_id);
        self.next_id += 1;
        let state = self.copied_state();
        self.tabs.push(Tab::new(id, Some(entry.clone()), state));
        self.open_target(id, entry, resolved);
        id
    }
    fn open_target(&mut self, id: TabId, entry: Entry, resolved: Option<Target>) {
        let Some(tab) = self.tab(id) else { return };
        match resolved {
            Some(Target::Contest { members, .. }) => {
                tab.state.contest_members = Some(members.into_iter().collect());
                tab.state.problem = None;
                tab.state.screen = Screen::Workspace;
                tab.state.selected = tab
                    .state
                    .rows()
                    .iter()
                    .position(|row| matches!(row, state::WorkspaceRow::Problem(_)))
                    .unwrap_or(0);
                let effects = tab.state.preview();
                self.effects
                    .extend(effects.into_iter().map(|effect| (id, effect)));
            }
            _ if entry.kind == Kind::Problem => {
                tab.state.problem = Some(entry.reference.clone());
                tab.state.screen = Screen::Problem;
                self.effects.push_back((
                    id,
                    Effect::LoadReport {
                        problem: entry.reference,
                        job: None,
                    },
                ));
            }
            _ => {}
        }
    }
    /// Initial explicit selection is resolved canonically before duplicate checks.
    pub fn open_initial(&mut self, entry: Entry) {
        if let Some(tab) = self
            .tabs
            .iter()
            .find(|tab| tab.target.as_ref() == Some(&entry))
        {
            self.select(tab.id);
            return;
        }
        if self.tabs.len() == 1 && self.tabs[0].target.is_none() {
            self.tabs[0].target = Some(entry.clone());
            let state = &mut self.tabs[0].state;
            state.problem = Some(entry.reference.clone());
            state.screen = Screen::Problem;
            self.effects.push_back((
                self.current,
                Effect::LoadReport {
                    problem: entry.reference,
                    job: None,
                },
            ));
            self.publish();
        } else if self.tabs.len() < tabs::LIMIT {
            let resolved = self.root.as_ref().map(|root| tabs::resolve(root, &entry));
            let id = self.insert(entry, resolved);
            self.select(id);
        } else {
            // Keep the durable target: the explicit problem is a transient view
            // in the current tab, just as opening a contest member is transient.
            let index = self.current_index();
            self.tabs[index].transient = Some(entry.clone());
            let state = self.current_state();
            state.problem = Some(entry.reference.clone());
            state.screen = Screen::Problem;
            self.effects.push_back((
                self.current,
                Effect::LoadReport {
                    problem: entry.reference,
                    job: None,
                },
            ));
            self.publish();
            self.notice = Some("Tab limit is 9; opened problem in the current tab".into());
        }
    }
    pub fn implicit_target(&mut self, entry: Entry) {
        self.tabs[0].target = Some(entry);
    }
    fn record(&self) -> Result<Tabs, crate::error::Error> {
        let mut record = Tabs::default();
        for tab in &self.tabs {
            if let Some(entry) = &tab.target {
                record.add(entry.clone())?;
            }
        }
        if let Some(entry) = &self.tabs[self.current_index()].target
            && let Some(index) = record.entries().iter().position(|old| old == entry)
        {
            record.set_current(index + 1)?;
        }
        Ok(record)
    }
    fn publish(&mut self) {
        let record = if self.recorded {
            match self.record() {
                Ok(record) => Some(record),
                Err(error) => {
                    self.notice = Some(error.to_string());
                    return;
                }
            }
        } else {
            None
        };
        self.publications.push_back(Publication {
            id: self.current,
            record,
            problem: None,
        });
    }
    pub fn switch(&mut self, id: TabId, problem: String) {
        self.publications.push_back(Publication {
            id,
            record: None,
            problem: Some(problem),
        });
    }
    fn select(&mut self, id: TabId) {
        if !self.tabs.iter().any(|tab| tab.id == id) {
            return;
        }
        // The previous tab may just have been closed.
        let previous = self.current;
        if let Some(tab) = self.tab(previous) {
            tab.state.bindings.clear_pending();
        }
        self.current = id;
        self.current_state().dirty = true;
        self.hits.clear();
        self.publish();
    }
    pub fn action(&mut self, action: Action) {
        let index = self.current_index();
        match action {
            Action::TabNext => self.select(self.tabs[(index + 1) % self.tabs.len()].id),
            Action::TabPrev => {
                self.select(self.tabs[(index + self.tabs.len() - 1) % self.tabs.len()].id)
            }
            Action::TabGo { n } => {
                if let Some(tab) = self.tabs.get(usize::from(n).saturating_sub(1)) {
                    self.select(tab.id);
                }
            }
            Action::TabMoveLeft | Action::TabMoveRight => {
                let other = if action == Action::TabMoveLeft {
                    index.saturating_sub(1)
                } else {
                    (index + 1).min(self.tabs.len() - 1)
                };
                self.tabs.swap(index, other);
                self.hits.clear();
                self.current_state().dirty = true;
                self.publish();
            }
            Action::TabAdd => {
                let state = &self.tabs[index].state;
                let entry = if state.screen == Screen::Workspace {
                    state.rows().get(state.selected).map(|row| match row {
                        state::WorkspaceRow::Contest(name) => Entry {
                            kind: Kind::Contest,
                            reference: name.clone(),
                        },
                        state::WorkspaceRow::Problem(i) => Entry {
                            kind: Kind::Problem,
                            reference: state.problems[*i].id.clone(),
                        },
                    })
                } else {
                    state.problem.clone().map(|reference| Entry {
                        kind: Kind::Problem,
                        reference,
                    })
                };
                let Some(entry) = entry else {
                    self.notice = Some("Select a problem or contest to add a tab".into());
                    return;
                };
                let resolved = self.root.as_ref().map(|root| tabs::resolve(root, &entry));
                if entry.kind == Kind::Contest && !matches!(resolved, Some(Target::Contest { .. }))
                {
                    self.notice = Some("Select a saved contest or a problem to add a tab".into());
                    return;
                }
                if let Some(tab) = self
                    .tabs
                    .iter()
                    .find(|tab| tab.id != self.current && tab.target.as_ref() == Some(&entry))
                {
                    self.select(tab.id);
                    return;
                }
                // The first explicit add promotes the implicit tab when it is
                // already showing this target, or replaces an empty workspace.
                if self.tabs.len() == 1
                    && (self.tabs[0].target.is_none()
                        || self.tabs[0].target.as_ref() == Some(&entry))
                {
                    if self.tabs[0].target.is_none() {
                        self.tabs[0].target = Some(entry.clone());
                        self.open_target(self.current, entry, resolved);
                    }
                    self.recorded = true;
                    self.publish();
                } else if self
                    .tabs
                    .iter()
                    .any(|tab| tab.target.as_ref() == Some(&entry))
                {
                    self.recorded = true;
                    self.publish();
                } else if self.tabs.len() < tabs::LIMIT {
                    self.recorded = true;
                    let id = self.insert(entry, resolved);
                    self.select(id);
                } else {
                    self.notice = Some("Tab limit is 9".into());
                }
            }
            Action::TabClose => {
                if self.tabs[index].occupied() {
                    self.show_confirmation(Confirmation::Close(self.current));
                } else {
                    self.close(self.current);
                }
            }
            _ => {}
        }
    }
    fn cancel(&mut self, id: TabId) {
        let console = self
            .queue
            .iter()
            .any(|(owner, work)| *owner == id && matches!(work, PendingJob::Console(_)))
            || self
                .tabs
                .iter()
                .any(|tab| tab.id == id && tab.foreground_ready);
        self.queue.retain(|(owner, _)| *owner != id);
        if console {
            self.effects.retain(|(owner, effect)| {
                *owner != id
                    || !matches!(
                        effect,
                        Effect::Suspend(
                            super::runner::Foreground::Console(_)
                                | super::runner::Foreground::Debugger(_)
                        )
                    )
            });
        }
        if let Some(tab) = self.tab(id) {
            if let Some(job) = &tab.job {
                job.cancel();
            }
            let effects = if console {
                tab.foreground_ready = false;
                tab.queued = false;
                tab.state.active = false;
                state::update(
                    &mut tab.state,
                    Msg::Returned {
                        result: Err("Queued console run cancelled".into()),
                        note: "Console run cancelled",
                    },
                )
            } else if tab.queued {
                tab.queued = false;
                // Follow normal completion without ever spawning the request.
                state::update(
                    &mut tab.state,
                    Msg::Runner(RunnerEvent::Exited {
                        code: None,
                        stderr: Default::default(),
                    }),
                )
            } else {
                Vec::new()
            };
            self.effects
                .extend(effects.into_iter().map(|effect| (id, effect)));
        }
    }
    fn close(&mut self, id: TabId) {
        self.cancel(id);
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        self.effects.retain(|(owner, _)| *owner != id);
        // Built while a source tab still exists: copied_state reads the current one.
        let replacement = (self.tabs.len() == 1).then(|| self.copied_state());
        self.tabs.remove(index); // Drop kills/reaps an already cancelled child.
        if let Some(state) = replacement {
            // Closing the last tab returns to the implicit workspace view;
            // only quit leaves the UI (and stops jobs).
            let implicit = TabId(self.next_id);
            self.next_id += 1;
            self.tabs.push(Tab::new(implicit, None, state));
            self.current = implicit;
            self.effects.push_back((implicit, Effect::LoadWorkspace));
            if self.recorded {
                self.publications.push_back(Publication {
                    id,
                    record: Some(Tabs::default()),
                    problem: None,
                });
            }
            return;
        }
        let next = if self.current == id {
            self.tabs[index.min(self.tabs.len() - 1)].id
        } else {
            self.current
        };
        self.select(next);
    }
    fn ask_quit(&mut self) {
        if self.tabs.iter().any(Tab::occupied) {
            self.show_confirmation(Confirmation::Quit);
        } else {
            self.quit = true;
        }
    }
    fn jobs_signature(&self) -> String {
        self.tabs
            .iter()
            .filter(|t| t.occupied())
            .map(|t| {
                format!(
                    "{:?}:{:?}:{:?}:{:?}:{:?}:{}:{}",
                    t.id,
                    t.state.live.job,
                    t.state.live.started,
                    t.state.stress.live.started,
                    t.state.stress.live.job,
                    t.queued,
                    t.state.active
                )
            })
            .collect::<Vec<_>>()
            .join("|")
    }
    fn show_confirmation(&mut self, confirm: Confirmation) {
        use super::confirmation::{Class, Pending};
        let lines = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| match confirm {
                Confirmation::Close(id) => t.id == id,
                Confirmation::Quit => t.occupied(),
            })
            .map(|(i, t)| {
                format!(
                    "Cancel job in tab {} {} ({}) and retain partial .cpforge/runs/ output",
                    i + 1,
                    t.name(),
                    if t.state.stress.running {
                        &t.state.stress.live.job
                    } else {
                        &t.state.live.job
                    }
                )
            })
            .collect();
        let title = match confirm {
            Confirmation::Close(id) => {
                let tab = self.tabs.iter().find(|t| t.id == id).expect("captured tab");
                format!("Close running work tab {}", tab.name())
            }
            Confirmation::Quit => "Quit UI with running jobs".into(),
        };
        self.confirm_jobs = self.jobs_signature();
        self.confirm = Some(confirm);
        let state = self.current_state();
        state.flows.archive = Some(super::confirmation::Confirmation::new(
            state,
            title,
            lines,
            "Undo: open the tab and run the job again".into(),
            Class::Recoverable,
            Pending::Shell,
        ));
        state.dirty = true;
    }
    pub fn input(&mut self, msg: Msg) {
        if let Some(confirm) = self.confirm
            && matches!(msg, Msg::Key(_) | Msg::Mouse(_))
        {
            if self.confirm_jobs != self.jobs_signature() {
                super::confirmation::cancel(self.current_state());
                self.current_state().note =
                    "Running jobs changed; nothing changed. Open the action again".into();
                self.confirm = None;
                return;
            }
            let state = self.current_state();
            let _ = state::update(state, msg);
            if state.flows.archive.is_none() {
                let approved = std::mem::take(&mut state.confirmation_answered);
                self.confirm = None;
                if approved {
                    match confirm {
                        Confirmation::Close(id) => self.close(id),
                        Confirmation::Quit => {
                            let ids: Vec<_> = self.tabs.iter().map(|t| t.id).collect();
                            for id in ids {
                                self.cancel(id);
                            }
                            self.effects.clear();
                            self.quit = true;
                        }
                    }
                }
            }
            return;
        }
        if let Msg::Key(key) = &msg {
            if key.kind == KeyEventKind::Release {
                return;
            }
            self.notice_owner = None;
            if self.notice.take().is_some() && !self.tabs.is_empty() {
                self.current_state().dirty = true;
            }
        }
        if self.current_state().flows.archive.is_some() && matches!(msg, Msg::Mouse(_)) {
            self.deliver(Some(self.current), msg);
            return;
        }
        if let Msg::Mouse(event) = &msg
            && matches!(
                event.kind,
                MouseEventKind::Down(MouseButton::Left | MouseButton::Right)
            )
            && let Some((_, id)) = self.hits.iter().find(|(area, _)| {
                area.contains(ratatui::layout::Position {
                    x: event.column,
                    y: event.row,
                })
            })
        {
            self.select(*id);
            if event.kind == MouseEventKind::Down(MouseButton::Right) {
                super::menu::open(self.current_state(), false);
            }
            return;
        }
        match msg {
            Msg::Resize(w, h) => {
                let ids: Vec<_> = self.tabs.iter().map(|tab| tab.id).collect();
                for id in ids {
                    self.deliver(
                        Some(id),
                        Msg::Resize(w, h.saturating_sub(u16::from(self.tabs.len() > 1))),
                    );
                }
                self.hits.clear();
            }
            other => self.deliver(Some(self.current), other),
        }
    }
    pub fn deliver(&mut self, owner: Option<TabId>, msg: Msg) {
        let (owner, msg) = if let Msg::SwitchFinished(note) = msg {
            self.effects
                .push_back((self.current, Effect::LoadWorkspace));
            (
                Some(
                    owner
                        .filter(|id| self.tabs.iter().any(|tab| tab.id == *id))
                        .unwrap_or(self.current),
                ),
                Msg::TabNotice(note),
            )
        } else {
            (owner, msg)
        };
        let Some(id) = owner else {
            if let Msg::DocumentLoaded(loaded) = msg
                && let Loaded::Workspace(result) = *loaded
            {
                self.workspace_loading = false;
                if let Ok(workspace) = &result {
                    for tab in &mut self.tabs {
                        if let Some(entry) = &tab.target {
                            match entry.kind {
                                Kind::Problem => {
                                    tab.missing = !workspace
                                        .problems
                                        .iter()
                                        .any(|problem| problem.id == entry.reference)
                                }
                                Kind::Contest => {
                                    if let Some(root) = &self.root {
                                        match tabs::resolve(root, entry) {
                                            Target::Contest { members, .. } => {
                                                tab.missing = false;
                                                tab.state.contest_members =
                                                    Some(members.into_iter().collect());
                                            }
                                            _ => tab.missing = true,
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                let ids: Vec<_> = self.tabs.iter().map(|tab| tab.id).collect();
                for id in ids {
                    self.deliver(
                        Some(id),
                        Msg::DocumentLoaded(Box::new(Loaded::Workspace(result.clone()))),
                    );
                }
                if std::mem::take(&mut self.workspace_again) {
                    self.effects
                        .push_back((self.current, Effect::LoadWorkspace));
                }
            }
            return;
        };
        let current = self.current;
        let loaded = matches!(&msg, Msg::DocumentLoaded(_));
        let notice = match &msg {
            Msg::TabNotice(note) => Some(note.clone()),
            _ => None,
        };
        let Some(tab) = self.tab(id) else {
            return;
        };
        let console = tab.console_return && matches!(&msg, Msg::Returned { .. });
        let finished = console || matches!(&msg, Msg::Runner(RunnerEvent::Exited { .. }));
        let code = match &msg {
            Msg::Runner(RunnerEvent::Exited { code, .. }) => *code,
            Msg::Returned { result, .. } if console => Some(i32::from(result.is_err())),
            _ => None,
        };
        let was_running =
            tab.job.is_some() || tab.state.active || tab.state.stress.running || tab.console_return;
        let was_stress = tab.state.stress.running;
        let effects = state::update(&mut tab.state, msg);
        let wants_quit = std::mem::take(&mut tab.state.quit);
        if finished {
            tab.job.take();
            tab.console_return = false;
            tab.last_console = console;
            tab.last_stress = was_stress;
            tab.finished = Some(if code == Some(0) { "passed" } else { "failed" }.into());
        }
        if tab.finished.is_some()
            && tab.last_stress
            && tab
                .state
                .stress
                .live
                .classes
                .get("candidate_failure")
                .is_some_and(|count| *count > 0)
        {
            tab.finished = Some("counterexample".into());
        }
        let background_finished = finished && was_running && id != current;
        if background_finished {
            self.notice_owner = Some(id);
        }
        if self.notice_owner == Some(id) && (background_finished || loaded) {
            self.completion_notice(id);
        }
        if background_finished && self.bell {
            self.bells += 1;
        }
        self.effects
            .extend(effects.into_iter().map(|effect| (id, effect)));
        if let Some(notice) = notice {
            self.notice_owner = None;
            self.notice = Some(notice);
            self.current_state().dirty = true;
        }
        if wants_quit {
            self.ask_quit();
        }
    }
    fn completion_notice(&mut self, id: TabId) {
        let Some((index, tab)) = self.tabs.iter().enumerate().find(|(_, tab)| tab.id == id) else {
            return;
        };
        let outcome = tab.finished.as_deref().unwrap_or("finished");
        let report = tab
            .state
            .reports
            .get(&tab.state.live.problem)
            .filter(|report| {
                !tab.last_console
                    && !report.tests.is_empty()
                    && !tab.state.live.job.is_empty()
                    && report.job == tab.state.live.job
            });
        let summary = if outcome == "counterexample" {
            "counterexample found".into()
        } else if let Some(report) = report {
            let passed = report
                .tests
                .iter()
                .filter(|test| test.verdict == "passed")
                .count();
            format!("{passed}/{} {outcome}", report.tests.len())
        } else {
            outcome.into()
        };
        self.notice = Some(format!("tab {} {}: {summary}", index + 1, tab.name()));
        self.current_state().dirty = true;
    }
    pub fn begin_workspace_load(&mut self) -> bool {
        if self.workspace_loading {
            self.workspace_again = true;
            false
        } else {
            self.workspace_loading = true;
            true
        }
    }
    fn running_count(&self) -> usize {
        self.tabs
            .iter()
            .filter(|tab| tab.job.is_some() || tab.foreground_ready)
            .count()
    }
    fn enqueue(&mut self, id: TabId, work: PendingJob) {
        if self.queue.iter().any(|(owner, _)| *owner == id) {
            return;
        }
        let console = matches!(&work, PendingJob::Console(_));
        if let Some(tab) = self.tab(id) {
            tab.job_problem = match &work {
                PendingJob::Process(request) | PendingJob::Console(request) => {
                    request.problem.clone()
                }
            };
            tab.queued = true;
            tab.finished = None;
            tab.state.active |= console; // normal Ctrl-C/x also cancels queued console runs
            tab.state.note = "queued".into();
            tab.state.dirty = true;
        }
        self.queue.push_back((id, work));
    }
    pub fn request(&mut self, id: TabId, request: Request, runner: &impl JobRunner) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        if tab.job.is_some() || tab.queued || tab.foreground_ready {
            return;
        }
        if self.running_count() >= self.max_running || !self.queue.is_empty() {
            self.enqueue(id, PendingJob::Process(request));
        } else {
            self.start(id, request, runner);
        }
    }
    /// A console child shares admission, but once admitted suspends the whole
    /// terminal. A reservation prevents a later request taking its FIFO slot.
    pub fn console_ready(&mut self, id: TabId, request: Request) -> bool {
        if self.tab(id).is_none() {
            return false;
        }
        if self
            .tabs
            .iter()
            .any(|tab| tab.id == id && tab.foreground_ready)
        {
            return true;
        }
        if self.running_count() >= self.max_running || !self.queue.is_empty() {
            self.enqueue(id, PendingJob::Console(request));
            false
        } else {
            if let Some(tab) = self.tab(id) {
                tab.job_problem.clone_from(&request.problem);
                tab.foreground_ready = true;
            }
            true
        }
    }
    pub fn begin_foreground(&mut self, id: TabId) {
        if let Some(tab) = self.tab(id) {
            tab.console_return = true;
            tab.queued = false;
            tab.state.active = false;
        }
    }
    pub fn end_foreground(&mut self, id: TabId) {
        if let Some(tab) = self.tab(id) {
            tab.foreground_ready = false;
        }
    }
    fn start(&mut self, id: TabId, request: Request, runner: &impl JobRunner) {
        let Some(tab) = self.tab(id) else {
            return;
        };
        if tab.job.is_some() {
            return;
        }
        tab.job_problem.clone_from(&request.problem);
        tab.queued = false;
        tab.finished = None;
        tab.last_stress = tab.state.stress.running;
        tab.state.note.clear();
        match runner.start(request, tab.events.clone()) {
            Ok(job) => tab.job = Some(job),
            Err(error) => {
                let _ = tab.events.send(RunnerEvent::Error(error.to_string()));
                let _ = tab.events.send(RunnerEvent::Exited {
                    code: None,
                    stderr: Default::default(),
                });
            }
        }
    }
    pub fn admit(&mut self, runner: &impl JobRunner) {
        while self.running_count() < self.max_running {
            let Some((id, work)) = self.queue.pop_front() else {
                break;
            };
            match work {
                PendingJob::Process(request) => self.start(id, request, runner),
                PendingJob::Console(request) => {
                    if let Some(tab) = self.tab(id) {
                        tab.foreground_ready = true;
                        tab.queued = false;
                        tab.state.note.clear();
                        self.effects.push_front((
                            id,
                            Effect::Suspend(super::runner::Foreground::command(request)),
                        ));
                    }
                    // A console run suspends the whole UI. Admit nothing behind
                    // it until it has run, so the queue stays first in, first out.
                    break;
                }
            }
        }
    }
    pub fn cancel_effect(&mut self, id: TabId) {
        self.cancel(id);
    }
    pub fn take_bells(&mut self) -> usize {
        std::mem::take(&mut self.bells)
    }
    pub fn tick(&mut self) {
        let ids: Vec<_> = self.tabs.iter().map(|tab| tab.id).collect();
        for id in ids {
            self.deliver(Some(id), Msg::Tick);
        }
    }
    pub fn drain_events(&mut self) {
        let mut batch = Vec::new();
        for tab in &mut self.tabs {
            for _ in 0..128 {
                let Ok(event) = tab.inbox.try_recv() else {
                    break;
                };
                batch.push((tab.id, event));
            }
        }
        for (id, event) in batch {
            self.deliver(Some(id), Msg::Runner(event));
        }
        for _ in 0..32 {
            let Ok((id, msg)) = self.inbox.try_recv() else {
                break;
            };
            self.deliver(id, msg);
        }
    }
    pub fn draw(&mut self, frame: &mut Frame<'_>) {
        let count = self.tabs.len();
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            tab.state.work_tab_count = count;
            tab.state.work_tab_index = index;
            super::menu::refresh(&mut tab.state);
        }
        let area = frame.area();
        let bar_height = u16::from(self.tabs.len() > 1).min(area.height);
        let body = Rect::new(
            area.x,
            area.y + bar_height,
            area.width,
            area.height.saturating_sub(bar_height),
        );
        let index = self.current_index();
        let state = &mut self.tabs[index].state;
        let theme = Theme {
            ascii: state.ascii,
            truecolor: state.truecolor,
            no_color: state.no_color,
            ..state.theme
        };
        if bar_height == 0 {
            super::view::view(state, frame);
        } else {
            super::view::view_in(state, frame, body);
        }
        // Every tab uses the same content size, including hidden tabs and the
        // frame in which adding/removing a tab changes the bar's height.
        for tab in &mut self.tabs {
            if tab.state.size != (body.width, body.height) {
                tab.state.size = (body.width, body.height);
                tab.state.mouse.screen = None;
                tab.state.mouse.dragging = None;
            }
        }
        self.hits.clear();
        if bar_height > 0 {
            // Start with the current label, then include neighbours while they
            // fit. This makes the selected tab visible at every terminal width.
            let labels: Vec<_> = self
                .tabs
                .iter()
                .enumerate()
                .map(|(i, tab)| {
                    format!(
                        "{} {} {} ",
                        i + 1,
                        documents::clean(&tab.name()),
                        tab.badge()
                    )
                })
                .collect();
            let widths: Vec<_> = labels
                .iter()
                .map(|label| Span::raw(label.as_str()).width())
                .collect();
            let mut first = index;
            let mut used = widths[index].min(usize::from(area.width));
            while first > 0 && used + widths[first - 1] <= usize::from(area.width) {
                first -= 1;
                used += widths[first];
            }
            let mut x = area.x;
            for (i, label) in labels.iter().enumerate().skip(first) {
                let width = widths[i].min(usize::from(area.right().saturating_sub(x))) as u16;
                if width == 0 {
                    break;
                }
                let rect = Rect::new(x, area.y, width, 1);
                frame.render_widget(
                    Paragraph::new(label.as_str()).style(if i == index {
                        theme.selection()
                    } else {
                        theme.dim()
                    }),
                    rect,
                );
                self.hits.push((rect, self.tabs[i].id));
                x += width;
            }
        }
        if let Some(notice) = &self.notice
            && area.height > 0
        {
            let rect = Rect::new(area.x, area.bottom() - 1, area.width, 1);
            frame.render_widget(Clear, rect);
            frame.render_widget(
                Paragraph::new(documents::clean(notice)).style(theme.warning()),
                rect,
            );
        }
        for tab in &mut self.tabs {
            tab.state.dirty = false;
        }
    }
    pub fn flush_publications(&mut self, publisher: &Publisher) {
        for publication in self.publications.drain(..) {
            if let Some(commands) = &publisher.commands {
                let _ = commands.send(publication);
            }
        }
    }
}

/// The CLI deliberately exits zero for ordinary hook failures. Its identity
/// output acknowledges publication; the hook verdict is reported separately.
fn switch_note(problem: &str, captured: &super::runner::Captured) -> String {
    let identity = std::str::from_utf8(&captured.stdout)
        .ok()
        .map(str::trim)
        .filter(|identity| crate::names::ProblemIdentity::parse(identity).is_ok());
    let name = super::format::name(identity.unwrap_or(problem));
    let stderr = String::from_utf8_lossy(&captured.stderr);
    let published = identity.is_some();
    let hook_error = stderr.lines().find_map(|line| {
        line.strip_prefix("cpf: switch hooks: ")
            .filter(|verdict| *verdict != "passed")
            .or_else(|| line.strip_prefix("cpf: warning: switch hook job: "))
    });
    let failure = hook_error.or(captured.error.as_deref()).or_else(|| {
        (captured.code != Some(0))
            .then(|| stderr.trim())
            .filter(|error| !error.is_empty())
    });
    if published {
        match failure {
            Some(error) => format!("Switched to {name}; on_switch hook failed: {error}"),
            None => format!("Switched to {name}"),
        }
    } else {
        format!(
            "Switch to {name} failed: {}",
            failure.unwrap_or("selection was not published")
        )
    }
}

/// Separate from per-tab workers so closing the source tab cannot undo an
/// already requested selection. The serial queue preserves the latest switch.
#[derive(Debug)]
pub(super) struct Publisher {
    commands: Option<Sender<Publication>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}
/// Seconds a normal exit waits for queued switches and their hooks before
/// stopping the one still running.
const PUBLISH_DRAIN: std::time::Duration = std::time::Duration::from_secs(5);
impl Drop for Publisher {
    fn drop(&mut self) {
        // Disconnecting lets the worker finish every queued publication,
        // including its switch and on_switch hook, then leave on its own.
        self.commands.take();
        let Some(worker) = self.worker.take() else {
            return;
        };
        let deadline = std::time::Instant::now() + PUBLISH_DRAIN;
        while !worker.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = worker.join();
    }
}
impl Publisher {
    pub fn start(runner: ProcessRunner, root: Option<PathBuf>, messages: Sender<Delivery>) -> Self {
        let (commands, inbox) = mpsc::channel::<Publication>();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = std::sync::Arc::clone(&stop);
        let worker = std::thread::spawn(move || {
            let stop = stopped;
            loop {
                let publication = match inbox.recv_timeout(std::time::Duration::from_millis(20)) {
                    Ok(work) => work,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if stop.load(std::sync::atomic::Ordering::Acquire) {
                            break;
                        }
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                let switching = publication.problem.is_some();
                let result = (|| {
                    if let Some(record) = &publication.record {
                        let root = root
                            .as_ref()
                            .ok_or_else(|| "No workspace for tabs".to_owned())?;
                        let lock =
                            crate::storage::WorkspaceLock::new(root).map_err(|e| e.to_string())?;
                        let guard = lock.acquire("ui tabs").map_err(|e| e.to_string())?;
                        tabs::save(&guard, record).map_err(|e| e.to_string())?;
                    }
                    if let Some(problem) = publication.problem
                        && !stop.load(std::sync::atomic::Ordering::Acquire)
                    {
                        // Explicit switches alone publish selection and run hooks.
                        let captured = super::runner::capture_until(
                            &runner,
                            Request {
                                problem: None,
                                args: vec!["switch".into(), problem.clone().into()],
                            },
                            &stop,
                        )?;
                        return Ok(Some(switch_note(&problem, &captured)));
                    }
                    Ok::<_, String>(None)
                })();
                let note = match result {
                    Ok(note) => note,
                    Err(error) => Some(error),
                };
                if let Some(note) = note {
                    let msg = if switching {
                        Msg::SwitchFinished(note)
                    } else {
                        Msg::TabNotice(note)
                    };
                    let _ = messages.send((Some(publication.id), msg));
                }
            }
        });
        Self {
            commands: Some(commands),
            stop,
            worker: Some(worker),
        }
    }
}

#[cfg(test)]
#[path = "work_tabs_tests.rs"]
mod tests;
