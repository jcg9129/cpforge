//! UI-owned polling and watch transitions. Jobs still cross runner's child boundary.
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use ratatui::{Frame, layout::Rect, text::Line, widgets::Paragraph};

use super::runner::{ProcessRunner, Request, RunnerEvent};
use super::state::{Effect, Loaded, Msg, Screen, State};
use super::theme::Theme;
use super::work_tabs::{Delivery, TabId};
use crate::watch::{POLL_INTERVAL, Watcher};

#[derive(Clone, Debug)]
pub struct Trigger(String);
impl Trigger {
    fn now(change: Option<&crate::watch::Change>, root: &std::path::Path) -> Self {
        let zone = jiff::tz::TimeZone::try_system().unwrap_or(jiff::tz::TimeZone::UTC);
        let local = zone.to_datetime(jiff::Timestamp::now());
        let description = change.map_or_else(
            || "manual run".into(),
            |change| {
                let path = change.paths.first().map_or_else(String::new, |path| {
                    let path = path.strip_prefix(root).unwrap_or(path);
                    super::details::escape(path.as_os_str().as_encoded_bytes(), false)
                });
                format!("{path} (+{} more)", change.total.saturating_sub(1))
            },
        );
        Self(format!("{description} | {}", local.time()))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Selection {
    #[default]
    All,
    DebugAll,
    Failed,
    Cases(Vec<String>),
}
#[derive(Debug)]
struct Target {
    problem: String,
    generation: u64,
    files: Option<usize>,
}
#[derive(Clone, Debug)]
struct Label {
    problem: String,
    trigger: Trigger,
    revision: u64,
    stale: bool,
}
#[derive(Debug)]
struct Running {
    label: Label,
    job: String,
    cancelled: bool,
}
#[derive(Debug, Default)]
pub struct Model {
    target: Option<Target>,
    generation: u64,
    revisions: BTreeMap<String, u64>,
    error: Option<String>,
    zone: Option<jiff::tz::TimeZone>,
    cancel_on_change: bool,
    pending: Option<Trigger>,
    selections: BTreeMap<String, Selection>,
    running: Option<Running>,
    recovering: Option<Running>,
    labels: BTreeMap<String, Label>,
    unadmitted: BTreeMap<String, Label>,
    stale: BTreeSet<String>,
}

#[derive(Debug)]
pub enum Control {
    Start { generation: u64, problem: String },
    Refresh { generation: u64 },
    Stop,
}
#[derive(Debug)]
pub enum Notice {
    Ready {
        generation: u64,
        files: usize,
        problem: String,
        zone: jiff::tz::TimeZone,
    },
    Updated {
        generation: u64,
        files: usize,
    },
    Changed {
        generation: u64,
        files: usize,
        trigger: Trigger,
    },
    Failed {
        generation: u64,
        error: String,
    },
}

/// The command channel wakes the poller immediately on stop. No filesystem work
/// or joins happen in the update loop; Drop joins once the app has quit.
#[derive(Debug)]
pub(super) struct Polling {
    commands: Sender<Option<(TabId, Control)>>,
    worker: Option<JoinHandle<()>>,
}
impl Polling {
    pub(super) fn start(runner: ProcessRunner, messages: Sender<Delivery>) -> io::Result<Self> {
        let (commands, inbox) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("cpf-ui-watch".into())
            .spawn(move || poll_loop(runner, inbox, messages))?;
        Ok(Self {
            commands,
            worker: Some(worker),
        })
    }
    pub(super) fn send(&self, id: TabId, command: Control) {
        let _ = self.commands.send(Some((id, command)));
    }
}
impl Drop for Polling {
    fn drop(&mut self) {
        let _ = self.commands.send(None);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Inputs {
    root: PathBuf,
    problem: crate::selection::Problem,
    set: crate::watch_inputs::WatchSet,
    watcher: Watcher,
    generation: u64,
}
impl Inputs {
    fn load(runner: &ProcessRunner, generation: u64, problem: &str) -> Result<Self, String> {
        let root = crate::workspace::find_root(&runner.cwd).map_err(|e| e.to_string())?;
        let selected = crate::selection::resolve(&root, &runner.cwd, Some(problem))
            .map_err(|e| e.to_string())?;
        let problem = crate::selection::Problem {
            dir: selected.dir,
            identity: selected.identity,
        };
        // Audited read-only declarations: config/catalog and stored judge-selection
        // evidence; no workspace guard, recovery, writes, engine or subprocesses.
        let set = crate::watch_inputs::load_ui(&root, &runner.cwd, &problem, runner.config.clone())
            .map_err(|e| e.to_string())?;
        let watcher = Watcher::new(set.paths.iter().cloned(), set.exclude.clone())
            .map_err(|e| e.to_string())?;
        Ok(Self {
            root,
            problem,
            set,
            watcher,
            generation,
        })
    }
    fn refresh(&mut self, runner: &ProcessRunner) -> Result<(), String> {
        let mut updated = crate::watch_inputs::load_ui(
            &self.root,
            &runner.cwd,
            &self.problem,
            runner.config.clone(),
        )
        .map_err(|e| e.to_string())?;
        // Invalid intermediate edits must not discard declarations needed to
        // observe their repair, matching the command-line watcher.
        if !updated.complete {
            updated.paths.extend(self.set.paths.iter().cloned());
        }
        self.watcher
            .set_paths(updated.paths.iter().cloned(), updated.exclude.clone())
            .map_err(|e| e.to_string())?;
        self.set = updated;
        Ok(())
    }
    fn poll(&mut self, runner: &ProcessRunner) -> Result<Option<Trigger>, String> {
        let Some(change) = self.watcher.poll().map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        self.refresh(runner)?;
        Ok(Some(Trigger::now(Some(&change), &self.root)))
    }
}
fn poll_loop(
    runner: ProcessRunner,
    commands: Receiver<Option<(TabId, Control)>>,
    messages: Sender<Delivery>,
) {
    let mut inputs: BTreeMap<TabId, Inputs> = BTreeMap::new();
    let mut last_poll = std::time::Instant::now();
    loop {
        let timeout = if inputs.is_empty() {
            POLL_INTERVAL
        } else {
            POLL_INTERVAL.saturating_sub(last_poll.elapsed())
        };
        match commands.recv_timeout(timeout) {
            Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(Some((id, control))) => match control {
                Control::Stop => {
                    inputs.remove(&id);
                }
                Control::Refresh { generation } => {
                    if let Some(current) = inputs.get_mut(&id)
                        && current.generation == generation
                    {
                        let notice = match current.refresh(&runner) {
                            Ok(()) => Notice::Updated {
                                generation,
                                files: current.watcher.file_count(),
                            },
                            Err(error) => Notice::Failed { generation, error },
                        };
                        let failed = matches!(notice, Notice::Failed { .. });
                        if messages.send((Some(id), Msg::Watch(notice))).is_err() {
                            break;
                        }
                        if failed {
                            inputs.remove(&id);
                        }
                    }
                }
                Control::Start {
                    generation,
                    problem,
                } => {
                    inputs.remove(&id);
                    let notice = match Inputs::load(&runner, generation, &problem) {
                        Ok(loaded) => {
                            let notice = Notice::Ready {
                                generation,
                                files: loaded.watcher.file_count(),
                                problem: loaded.problem.identity.to_string(),
                                zone: jiff::tz::TimeZone::try_system()
                                    .unwrap_or(jiff::tz::TimeZone::UTC),
                            };
                            inputs.insert(id, loaded);
                            notice
                        }
                        Err(error) => Notice::Failed { generation, error },
                    };
                    if messages.send((Some(id), Msg::Watch(notice))).is_err() {
                        break;
                    }
                }
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        // Commands cannot starve polling, even while several tabs refresh.
        if last_poll.elapsed() < POLL_INTERVAL {
            continue;
        }
        last_poll = std::time::Instant::now();
        let mut failed = Vec::new();
        for (id, current) in &mut inputs {
            let generation = current.generation;
            let notice = match current.poll(&runner) {
                Ok(Some(trigger)) => Some(Notice::Changed {
                    generation,
                    files: current.watcher.file_count(),
                    trigger,
                }),
                Ok(None) => None,
                Err(error) => Some(Notice::Failed { generation, error }),
            };
            if let Some(notice) = notice {
                if matches!(notice, Notice::Failed { .. }) {
                    failed.push(*id);
                }
                if messages.send((Some(*id), Msg::Watch(notice))).is_err() {
                    return;
                }
            }
        }
        for id in failed {
            inputs.remove(&id);
        }
    }
}

pub(super) fn toggle(state: &mut State) -> Vec<Effect> {
    let problem = selected(state);
    let Some(problem) = problem else {
        return Vec::new();
    };
    state.watch.generation += 1;
    state.watch.pending = None;
    state.watch.error = None;
    state.dirty = true;
    if state
        .watch
        .target
        .as_ref()
        .is_some_and(|target| target.problem == problem)
    {
        state.watch.target = None;
        state.note = "Watch stopped".into();
        vec![Effect::Watch(Control::Stop)]
    } else {
        let generation = state.watch.generation;
        state.watch.target = Some(Target {
            problem: problem.clone(),
            generation,
            files: None,
        });
        state.note = "Starting watch...".into();
        vec![Effect::Watch(Control::Start {
            generation,
            problem,
        })]
    }
}
fn selected(state: &State) -> Option<String> {
    if state.screen == Screen::Workspace {
        state.selected_problem().map(|p| p.id.clone())
    } else {
        state.problem.clone()
    }
}
pub(super) fn setting(state: &mut State) -> Vec<Effect> {
    if state.watch.target.is_some() {
        state.watch.cancel_on_change = !state.watch.cancel_on_change;
        state.dirty = true;
        return cancel_pending(state);
    }
    Vec::new()
}
fn cancel_pending(state: &mut State) -> Vec<Effect> {
    if state.active && state.watch.cancel_on_change && state.watch.pending.is_some() {
        if state.live.cancels > 0 {
            return Vec::new();
        }
        if let Some(running) = &mut state.watch.running {
            if running.cancelled {
                return Vec::new();
            }
            running.cancelled = true;
        }
        // Share the cancellation counter with x, so a later explicit x can
        // force termination, but another edit never escalates to a kill.
        state.live.cancels += 1;
        return vec![Effect::Cancel];
    }
    Vec::new()
}
pub(super) fn notice(state: &mut State, notice: Notice) -> Vec<Effect> {
    let generation = match &notice {
        Notice::Ready { generation, .. }
        | Notice::Updated { generation, .. }
        | Notice::Changed { generation, .. }
        | Notice::Failed { generation, .. } => *generation,
    };
    let model = state.watch.as_mut();
    let Some(target) = &mut model.target else {
        return Vec::new();
    };
    if target.generation != generation {
        return Vec::new();
    }
    state.dirty = true;
    match notice {
        Notice::Ready {
            files,
            problem,
            zone,
            ..
        } => {
            target.files = Some(files);
            model.zone = Some(zone);
            let previous = std::mem::replace(&mut target.problem, problem.clone());
            if previous != problem {
                if let Some(selection) = model.selections.remove(&previous) {
                    model.selections.insert(problem.clone(), selection);
                }
                if state.problem.as_ref() == Some(&previous) {
                    state.problem = Some(problem.clone());
                }
                if state.live.problem == previous {
                    state.live.problem.clone_from(&problem);
                }
                if let Some(report) = state.reports.remove(&previous) {
                    state.reports.insert(problem.clone(), report);
                }
                for running in [&mut model.running, &mut model.recovering]
                    .into_iter()
                    .flatten()
                {
                    if running.label.problem == previous {
                        running.label.problem.clone_from(&problem);
                    }
                }
                if model.stale.remove(&previous) {
                    model.stale.insert(problem.clone());
                }
                if let Some(revision) = model.revisions.remove(&previous) {
                    model.revisions.insert(problem, revision);
                }
            }
            state.note = "Watch enabled".into();
        }
        Notice::Updated { files, .. } => target.files = Some(files),
        Notice::Changed { files, trigger, .. } => {
            target.files = Some(files);
            let problem = target.problem.clone();
            *model.revisions.entry(problem.clone()).or_default() += 1;
            model.stale.insert(problem.clone());
            for label in model
                .labels
                .values_mut()
                .chain(model.unadmitted.values_mut())
                .filter(|l| l.problem == problem)
            {
                label.stale = true;
            }
            if let Some(running) = &mut model.running
                && running.label.problem == problem
            {
                running.label.stale = true;
            }
            if model.pending.is_none() {
                model.pending = Some(trigger);
            }
            return cancel_pending(state);
        }
        Notice::Failed { error, .. } => {
            model.target = None;
            model.pending = None;
            state.note = format!("Watch stopped: {}", super::documents::clean(&error));
            model.error = Some(state.note.clone());
            return vec![Effect::Watch(Control::Stop)];
        }
    }
    Vec::new()
}

#[derive(Debug, Default)]
pub(super) struct Observation {
    selection: Option<Selection>,
    exited: bool,
    recovered: Option<(String, Option<String>)>,
}
pub(super) fn observe(state: &State, msg: &Msg) -> Observation {
    use ratatui::crossterm::event::{KeyCode, KeyEventKind};
    let mut observation = Observation::default();
    match msg {
        Msg::Key(key)
            if key.kind != KeyEventKind::Release
                && !state.filtering
                && !state.help
                && !state.palette.open =>
        {
            observation.selection = match key.code {
                KeyCode::Char('t') => Some(Selection::All),
                KeyCode::Char('T') => Some(Selection::Failed),
                _ => None,
            };
        }
        Msg::Runner(RunnerEvent::Exited { .. }) => observation.exited = true,
        Msg::DocumentLoaded(loaded) => {
            if let Loaded::Report {
                problem, report, ..
            } = loaded.as_ref()
            {
                observation.recovered = Some((
                    problem.clone(),
                    report
                        .as_ref()
                        .ok()
                        .and_then(|r| r.as_ref())
                        .map(|r| r.job.clone()),
                ));
            }
        }
        _ => {}
    }
    observation
}
fn started(
    state: &mut State,
    request: &Request,
    selection: Option<Selection>,
    trigger: Option<Trigger>,
) {
    let Some(problem) = &request.problem else {
        return;
    };
    if request.args.first().is_none_or(|arg| arg != "test") {
        return;
    }
    if !request.args.iter().any(|arg| arg == "--rerun") {
        let cases: Vec<_> = request
            .args
            .windows(2)
            .filter(|pair| pair[0] == "--case")
            .map(|pair| pair[1].to_string_lossy().into_owned())
            .collect();
        let selection = selection.unwrap_or(if request.args.iter().any(|arg| arg == "--debug") {
            Selection::DebugAll
        } else if cases.is_empty() {
            Selection::All
        } else {
            Selection::Cases(cases)
        });
        state.watch.selections.insert(problem.clone(), selection);
    }
    if state.watch.stale.contains(problem)
        || state
            .watch
            .target
            .as_ref()
            .is_some_and(|target| &target.problem == problem)
    {
        let manual = || {
            let local = state
                .watch
                .zone
                .as_ref()
                .unwrap_or(&jiff::tz::TimeZone::UTC)
                .to_datetime(jiff::Timestamp::now());
            Trigger(format!("manual run | {}", local.time()))
        };
        state.watch.running = Some(Running {
            label: Label {
                problem: problem.clone(),
                trigger: trigger.unwrap_or_else(manual),
                revision: state.watch.revisions.get(problem).copied().unwrap_or(0),
                stale: false,
            },
            job: String::new(),
            cancelled: false,
        });
    }
}
/// A preview/recovery worker from an earlier job can finish after a watch
/// rerun. Keep that delivery from replacing the newer (or currently running)
/// result. Explicit refresh removes the cached report before requesting it.
pub(super) fn skip_report(state: &mut State, msg: &Msg) -> bool {
    let Msg::DocumentLoaded(loaded) = msg else {
        return false;
    };
    let Loaded::Report {
        problem, report, ..
    } = loaded.as_ref()
    else {
        return false;
    };
    let incoming = report.as_ref().ok().and_then(|report| report.as_ref());
    let skip = if state.active
        && state
            .watch
            .running
            .as_ref()
            .is_some_and(|running| &running.label.problem == problem)
    {
        true
    } else if let Some(recovering) = state
        .watch
        .recovering
        .as_ref()
        .filter(|running| &running.label.problem == problem)
    {
        incoming.is_some_and(|report| report.job != recovering.job)
    } else {
        state.reports.get(problem).is_some_and(|current| {
            (state.watch.labels.contains_key(&current.job)
                || (current.job.is_empty() && state.watch.unadmitted.contains_key(problem)))
                && incoming.is_none_or(|report| report.job != current.job)
        })
    };
    if skip {
        state.pending.remove(problem);
    }
    skip
}

pub(super) fn after_update(
    state: &mut State,
    observation: Observation,
    effects: &[Effect],
) -> Vec<Effect> {
    for effect in effects {
        if let Effect::Start(request) = effect {
            started(state, request, observation.selection.clone(), None);
        }
    }
    let model = state.watch.as_mut();
    if let Some(running) = &mut model.running {
        if !state.live.job.is_empty() && state.live.problem == running.label.problem {
            running.job.clone_from(&state.live.job);
            model
                .labels
                .insert(running.job.clone(), running.label.clone());
        }
    }
    let mut extra = Vec::new();
    if observation.exited {
        if state.live.refusal_seen && state.live.job.is_empty() {
            if let Some(running) = state.watch.running.take() {
                let mut label = running.label;
                label.stale |= label.revision
                    != state
                        .watch
                        .revisions
                        .get(&label.problem)
                        .copied()
                        .unwrap_or(0);
                if !label.stale {
                    state.watch.stale.remove(&label.problem);
                }
                state.watch.unadmitted.insert(label.problem.clone(), label);
            }
        } else {
            state.watch.recovering = state.watch.running.take();
        }
        if let Some(target) = &state.watch.target {
            extra.push(Effect::Watch(Control::Refresh {
                generation: target.generation,
            }));
        }
    }
    if let Some((problem, Some(job))) = observation.recovered
        && state
            .watch
            .recovering
            .as_ref()
            .is_some_and(|r| r.label.problem == problem && !r.job.is_empty() && r.job == job)
    {
        let recovered = state.watch.recovering.take().expect("matching recovery");
        let mut label = recovered.label;
        label.stale |= label.revision != state.watch.revisions.get(&problem).copied().unwrap_or(0);
        if !label.stale {
            state.watch.stale.remove(&problem);
        }
        state.watch.labels.insert(job, label);
    }
    if state.quit || state.active || state.busy || state.watch.recovering.is_some() {
        return extra;
    }
    let Some(target) = &state.watch.target else {
        return extra;
    };
    if target.files.is_none() || state.watch.pending.is_none() {
        return extra;
    }
    let problem = target.problem.clone();
    let selection = state
        .watch
        .selections
        .get(&problem)
        .cloned()
        .unwrap_or_default();
    let cases = match &selection {
        Selection::All | Selection::DebugAll => Vec::new(),
        Selection::Cases(cases) => cases.clone(),
        Selection::Failed => state
            .reports
            .get(&problem)
            .map(|report| {
                report
                    .tests
                    .iter()
                    .filter(|test| test.failed())
                    .map(|test| test.id.clone())
                    .collect()
            })
            .unwrap_or_default(),
    };
    if selection == Selection::Failed && cases.is_empty() {
        state.watch.pending = None;
        state.note = "Watch: no failed tests in the latest report; result remains stale".into();
        state.dirty = true;
        return extra;
    }
    let trigger = state.watch.pending.take();
    let mut request = Request::tests(problem, &cases);
    if selection == Selection::DebugAll {
        request.args.push("--debug".into());
    }
    extra.extend(state.start_tests(request.clone(), &cases));
    started(state, &request, Some(selection), trigger);
    extra
}

pub(super) fn error(state: &State) -> Option<&str> {
    state.watch.error.as_deref()
}
pub(super) fn status(state: &State) -> Option<String> {
    if state.history.shown.is_some() {
        return None;
    }
    let problem = if state.screen == Screen::Workspace {
        return None;
    } else if state.screen == Screen::Live {
        &state.live.problem
    } else {
        state.problem.as_ref()?
    };
    let stale = state.watch.stale.contains(problem)
        || state
            .report()
            .and_then(|r| state.watch.labels.get(&r.job))
            .is_some_and(|label| label.stale);
    let watch = state
        .watch
        .target
        .as_ref()
        .filter(|t| &t.problem == problem);
    if let Some(target) = watch {
        Some(format!(
            "{}watching {} files",
            if stale { "stale | " } else { "" },
            target.files.map_or_else(|| "...".into(), |n| n.to_string())
        ))
    } else if stale {
        Some("stale".into())
    } else {
        None
    }
}
fn clipped(text: &str, width: usize, theme: Theme) -> String {
    if Line::from(text).width() <= width {
        return text.into();
    }
    if width == 0 {
        return String::new();
    }
    let mut result = String::new();
    let mut used = 0;
    for character in text.chars() {
        let cells = Line::from(character.to_string()).width();
        if used + cells >= width {
            break;
        }
        result.push(character);
        used += cells;
    }
    result.push_str(theme.glyphs().ellipsis);
    result
}
fn change_line(label: &Label, width: usize, theme: Theme) -> String {
    let prefix = if label.stale {
        "stale | change: "
    } else {
        "change: "
    };
    let (description, time) = label
        .trigger
        .0
        .rsplit_once(" | ")
        .unwrap_or((&label.trigger.0, ""));
    let (path, more) = description
        .rsplit_once(" (+")
        .map_or((description, String::new()), |(path, more)| {
            (path, format!(" (+{more}"))
        });
    let suffix = format!("{more} | {time}");
    let width =
        width.saturating_sub(Line::from(prefix).width() + Line::from(suffix.as_str()).width());
    format!("{prefix}{}{suffix}", clipped(path, width, theme))
}
/// Reserve two lines only when there is watch information to present. Paragraph
/// clipping bounds long escaped paths without inserting terminal controls.
pub(super) fn view(state: &State, frame: &mut Frame<'_>, area: Rect, theme: Theme) -> Rect {
    if !matches!(
        state.screen,
        Screen::Workspace | Screen::Problem | Screen::Live
    ) {
        return area;
    }
    let job = if state.screen == Screen::Workspace {
        state
            .selected_problem()
            .and_then(|p| state.reports.get(&p.id))
            .map(|r| r.job.as_str())
    } else if state.screen == Screen::Live {
        Some(state.live.job.as_str())
    } else {
        state.report().map(|report| report.job.as_str())
    };
    let problem = if state.screen == Screen::Live {
        Some(state.live.problem.clone())
    } else {
        selected(state)
    };
    let label = job.and_then(|job| {
        if job.is_empty() {
            problem
                .as_ref()
                .and_then(|problem| state.watch.unadmitted.get(problem))
        } else {
            state.watch.labels.get(job)
        }
    });
    let stale = problem
        .as_ref()
        .is_some_and(|p| state.watch.stale.contains(p));
    if state.watch.target.is_none() && label.is_none() && !stale {
        return area;
    }
    let settings = state
        .watch
        .target
        .as_ref()
        .map_or_else(String::new, |target| {
            format!(
                "[A] cancel on change: {} | watching {} files{} | {}",
                if state.watch.cancel_on_change {
                    "on"
                } else {
                    "off"
                },
                target
                    .files
                    .map_or_else(|| "...".into(), |files| files.to_string()),
                if state.watch.pending.is_some() {
                    " | rerun queued"
                } else {
                    ""
                },
                super::format::name(&target.problem),
            )
        });
    let label = label.or_else(|| {
        state
            .watch
            .running
            .as_ref()
            .map(|r| &r.label)
            .filter(|running| {
                state.screen == Screen::Live
                    || (job == Some("") && problem.as_ref() == Some(&running.problem))
            })
    });
    let lines = vec![
        Line::from(settings),
        Line::from(label.map_or_else(
            || {
                if stale {
                    "stale | inputs changed; awaiting rerun result".into()
                } else {
                    String::new()
                }
            },
            |label| change_line(label, usize::from(area.width), theme),
        )),
    ];
    let height = area.height.min(2);
    frame.render_widget(
        Paragraph::new(lines).style(theme.warning()),
        Rect::new(area.x, area.y, area.width, height),
    );
    Rect::new(
        area.x,
        area.y + height,
        area.width,
        area.height.saturating_sub(height),
    )
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
