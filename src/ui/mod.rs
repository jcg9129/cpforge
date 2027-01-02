//! Terminal application. Jobs run in CLI children; browser helpers use supervision.
#[cfg(test)]
mod action_tests;
pub(crate) mod actions;
#[cfg(test)]
mod binding_tests;
pub(crate) mod bindings;
mod browser;
mod compare;
mod confirmation;
pub(crate) mod contests;
mod default_keys;
mod details;
mod doctor;
mod documents;
mod events;
mod file_browser;
mod flows;
mod format;
mod forms;
mod history;
mod hyperlinks;
#[cfg(test)]
mod judge_limits_tests;
mod keys;
mod menu;
#[cfg(test)]
mod menu_tests;
mod mouse;
mod palette;
mod picker;
#[cfg(test)]
mod polish_tests;
mod runner;
mod state;
mod stress;
mod task_forms;
#[cfg(test)]
mod test_support;
mod theme;
mod transcript;
mod transcript_state;
mod transcript_view;
mod view;
mod watch;
mod work_tabs;

use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;
#[cfg(test)]
use std::sync::mpsc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::{error::Error, exit::ExitCode};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    crossterm::{
        self,
        cursor::{Hide, Show},
        event::{
            self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste,
            EnableMouseCapture, Event,
        },
        terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
    },
};
use runner::{ProcessRunner, Request};
use state::{Effect, Loaded, Msg, State};

/// Ratatui 0.30.2's convenience lifecycle functions write to stdout. Mirror
/// their raw/alternate-screen lifecycle on stderr, including panic restoration.
struct Restore;
fn restore() {
    let _ = disable_raw_mode();
    let _ = crossterm::execute!(
        io::stderr(),
        DisableMouseCapture,
        DisableBracketedPaste,
        Show,
        LeaveAlternateScreen,
        crossterm::style::ResetColor
    );
}
impl Drop for Restore {
    fn drop(&mut self) {
        restore();
    }
}

#[cfg(unix)]
#[derive(Default)]
struct SignalFlags {
    interrupt: AtomicBool,
    terminate: AtomicBool,
    hangup: AtomicBool,
}
#[cfg(unix)]
static SIGNALS: SignalFlags = SignalFlags {
    interrupt: AtomicBool::new(false),
    terminate: AtomicBool::new(false),
    hangup: AtomicBool::new(false),
};
#[cfg(unix)]
extern "C" fn signal_handler(signal: libc::c_int) {
    let flag = match signal {
        libc::SIGINT => &SIGNALS.interrupt,
        libc::SIGTERM => &SIGNALS.terminate,
        libc::SIGHUP => &SIGNALS.hangup,
        _ => return,
    };
    flag.store(true, Ordering::Relaxed);
}

#[cfg(unix)]
struct SignalHandlers {
    previous: Vec<(libc::c_int, libc::sigaction)>,
}
#[cfg(unix)]
impl SignalHandlers {
    fn install() -> io::Result<Self> {
        SIGNALS.interrupt.store(false, Ordering::Relaxed);
        SIGNALS.terminate.store(false, Ordering::Relaxed);
        SIGNALS.hangup.store(false, Ordering::Relaxed);
        let mut handlers = Self {
            previous: Vec::with_capacity(4),
        };
        // SAFETY: zero is valid initial storage, and sigemptyset initializes
        // the mask before sigaction reads it.
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_flags = libc::SA_RESTART;
        if unsafe { libc::sigemptyset(&mut action.sa_mask) } == -1 {
            return Err(io::Error::last_os_error());
        }
        for signal in [libc::SIGCHLD, libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            // UI children use Child waits and must retain normal zombie ownership.
            action.sa_sigaction = if signal == libc::SIGCHLD {
                libc::SIG_DFL
            } else {
                signal_handler as *const () as usize
            };
            // SAFETY: sigaction writes the prior disposition to valid storage.
            let mut previous = unsafe { std::mem::zeroed() };
            if unsafe { libc::sigaction(signal, &action, &mut previous) } == -1 {
                return Err(io::Error::last_os_error());
            }
            handlers.previous.push((signal, previous));
        }
        Ok(handlers)
    }
}
#[cfg(unix)]
impl Drop for SignalHandlers {
    fn drop(&mut self) {
        for (signal, previous) in self.previous.iter().rev() {
            // SAFETY: these are the dispositions saved by successful installs.
            unsafe { libc::sigaction(*signal, previous, std::ptr::null_mut()) };
        }
    }
}

#[cfg(unix)]
impl SignalFlags {
    fn exit_code(&self) -> Option<ExitCode> {
        if self.interrupt.load(Ordering::Relaxed) {
            Some(ExitCode::UiInterrupted)
        } else if self.terminate.load(Ordering::Relaxed) {
            Some(ExitCode::UiTerminated)
        } else if self.hangup.load(Ordering::Relaxed) {
            Some(ExitCode::UiHangup)
        } else {
            None
        }
    }
}

#[cfg(unix)]
fn check_shutdown(state: &mut State, flags: &SignalFlags) -> Option<ExitCode> {
    let code = flags.exit_code()?;
    state.quit = true;
    Some(code)
}

pub fn run(
    problem: Option<String>,
    config: Option<PathBuf>,
    ascii: bool,
    judge: crate::config::judge_limits::Overrides,
) -> Result<ExitCode, Error> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err(crate::cli::usage_error(
            clap::error::ErrorKind::InvalidValue,
            "cpf ui requires terminals on stdin and stderr",
        )
        .into());
    }
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let settings = bindings::load_settings(&cwd, config.clone())?;
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        hook(info);
    }));
    #[cfg(unix)]
    let _signals = SignalHandlers::install().map_err(ui_error)?;
    let _restore = Restore;
    enable_raw_mode().map_err(ui_error)?;
    crossterm::execute!(
        io::stderr(),
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste,
        Hide
    )
    .map_err(ui_error)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stderr())).map_err(ui_error)?;
    let result = app(
        &mut terminal,
        ProcessRunner { cwd, config, judge },
        problem,
        ascii,
        settings,
    );
    // poll/read may return EINTR before the next loop check. Owned handles have
    // already followed the same cleanup path when app returns an I/O error.
    #[cfg(unix)]
    if let Some(code) = SIGNALS.exit_code() {
        return Ok(code);
    }
    result.map_err(ui_error)
}
fn ui_error(error: io::Error) -> Error {
    Error::Infrastructure(format!("terminal interface: {error}"))
}

#[derive(Debug)]
struct Workers {
    stop: Arc<AtomicBool>,
    handles: Vec<JoinHandle<()>>,
}
impl Workers {
    fn new() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            handles: Vec::new(),
        }
    }
    fn start(&mut self, work: impl FnOnce(Arc<AtomicBool>) + Send + 'static) {
        let stop = Arc::clone(&self.stop);
        self.handles.push(thread::spawn(move || work(stop)));
        let mut i = 0;
        while i < self.handles.len() {
            if self.handles[i].is_finished() {
                let _ = self.handles.swap_remove(i).join();
            } else {
                i += 1;
            }
        }
    }
}
impl Drop for Workers {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

fn app(
    terminal: &mut Terminal<CrosstermBackend<io::Stderr>>,
    runner: ProcessRunner,
    initial: Option<String>,
    ascii: bool,
    settings: bindings::Settings,
) -> io::Result<ExitCode> {
    let mut state = State::with_theme(settings.theme);
    state.judge_limits = runner.judge;
    state.bindings = bindings::Bindings::new(settings.keys);
    state.ascii = theme::ascii_mode(ascii);
    state.hyperlinks = hyperlinks::enabled(
        settings.hyperlinks,
        state.ascii,
        std::env::var("TERM").ok().as_deref(),
    );
    // Docs already use the HTTP fixture build. Freeze only presentation time;
    // the job, events, cancellation and supervisor deadlines remain live.
    #[cfg(feature = "http-test-hooks")]
    {
        state.capture_live = std::env::var("CPF_UI_CAPTURE").ok().as_deref() == Some("1");
    }
    state.palette.config.clone_from(&runner.config);
    state.palette.cwd = Some(runner.cwd.clone());
    let root = crate::workspace::find_optional_root(&runner.cwd)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let recorded = root
        .as_ref()
        .is_some_and(|root| root.join(crate::storage::tabs::PATH).exists());
    let record = root
        .as_ref()
        .map(|root| crate::storage::tabs::load(root))
        .transpose()
        .map_err(|error| io::Error::other(error.to_string()))?
        .unwrap_or_default();
    let mut shell = work_tabs::Shell::new(state, root.clone(), record, recorded);
    shell.max_running = settings.max_running;
    shell.bell = settings.bell;
    if let Some(reference) = initial {
        let entry = root
            .as_ref()
            .ok_or_else(|| io::Error::other("No workspace"))
            .and_then(|root| {
                crate::selection::resolve(root, &runner.cwd, Some(&reference))
                    .map_err(|error| io::Error::other(error.to_string()))
            })?;
        shell.open_initial(crate::storage::tabs::Entry {
            kind: crate::storage::tabs::Kind::Problem,
            reference: entry.identity.to_string(),
        });
    } else if !recorded
        && let Some(root) = &root
        && let Ok(selected) = crate::selection::resolve(root, &runner.cwd, None)
    {
        shell.implicit_target(crate::storage::tabs::Entry {
            kind: crate::storage::tabs::Kind::Problem,
            reference: selected.identity.to_string(),
        });
    }
    let polling = watch::Polling::start(runner.clone(), shell.messages.clone())?;
    let publisher = work_tabs::Publisher::start(runner.clone(), root, shell.messages.clone());
    let mut workspace_workers = Workers::new();
    let mut link_painter = hyperlinks::Painter::default();
    let mut last_draw = Instant::now() - Duration::from_secs(1);
    #[cfg(unix)]
    let mut exit = ExitCode::Success;
    #[cfg(not(unix))]
    let exit = ExitCode::Success;
    while !shell.quit {
        #[cfg(unix)]
        if let Some(code) = check_shutdown(shell.current_state(), &SIGNALS) {
            exit = code;
            break;
        }
        while let Some((id, effect)) = shell.effects.pop_front() {
            if shell.tab(id).is_none() {
                continue;
            }
            match effect {
                Effect::Switch(problem) => shell.switch(id, problem),
                Effect::Tab(action) => {
                    let before: Vec<_> = shell.tabs.iter().map(|tab| tab.id).collect();
                    shell.action(action);
                    for owner in before {
                        if shell.tab(owner).is_none() {
                            polling.send(owner, watch::Control::Stop);
                        }
                    }
                }
                Effect::Watch(command) => polling.send(id, command),
                Effect::Start(request) => shell.request(id, request, &runner),
                Effect::Cancel => shell.cancel_effect(id),
                Effect::Suspend(foreground) => {
                    if let runner::Foreground::Console(request)
                    | runner::Foreground::Debugger(request) = &foreground
                    {
                        if !shell.console_ready(id, request.clone()) {
                            continue;
                        }
                        shell.begin_foreground(id);
                    }
                    restore();
                    let (result, note) = match foreground {
                        runner::Foreground::Editor(path) => (
                            runner
                                .edit(&path)
                                .map_err(|e| e.to_string())
                                .and_then(|status| {
                                    if status.success() {
                                        Ok(())
                                    } else {
                                        Err(format!("Editor exited {status}"))
                                    }
                                }),
                            "Editor returned; reloading status...",
                        ),
                        runner::Foreground::Debugger(request) => (
                            runner.debugger(request).map_err(|e| e.to_string()),
                            "Debugger returned; reloading status...",
                        ),
                        runner::Foreground::Console(request) => (
                            runner.console(request).map_err(|e| e.to_string()),
                            "Console run returned; reloading status...",
                        ),
                    };
                    #[cfg(unix)]
                    SIGNALS.interrupt.store(false, Ordering::Relaxed);
                    enable_raw_mode()?;
                    crossterm::execute!(
                        io::stderr(),
                        EnterAlternateScreen,
                        EnableMouseCapture,
                        EnableBracketedPaste,
                        Hide
                    )?;
                    terminal.clear()?;
                    shell.end_foreground(id);
                    let _ = shell
                        .messages
                        .send((Some(id), Msg::Returned { result, note }));
                }
                Effect::LoadWorkspace => {
                    if shell.begin_workspace_load() {
                        let runner = runner.clone();
                        let messages = shell.messages.clone();
                        workspace_workers.start(move |stop| {
                            let loaded = Loaded::Workspace(load_workspace(&runner, &stop));
                            let _ = messages.send((None, Msg::DocumentLoaded(Box::new(loaded))));
                        });
                    }
                }
                effect => {
                    let runner = runner.clone();
                    let messages = shell.messages.clone();
                    if let Some(tab) = shell.tab(id) {
                        tab.workers.start(move |stop| {
                            let loaded = load_effect(&runner, effect, &stop);
                            let _ =
                                messages.send((Some(id), Msg::DocumentLoaded(Box::new(loaded))));
                        });
                    }
                }
            }
        }
        shell.flush_publications(&publisher);
        if shell.quit {
            break;
        }
        shell.drain_events();
        shell.admit(&runner);
        for _ in 0..shell.take_bells() {
            use std::io::Write;
            io::stderr().write_all(b"\x07")?;
            io::stderr().flush()?;
        }
        if shell.tabs.iter().any(|tab| tab.state.dirty)
            && last_draw.elapsed() >= Duration::from_millis(34)
        {
            let buffer = terminal.draw(|frame| shell.draw(frame))?.buffer.clone();
            let state = shell.current_state();
            link_painter.paint(
                terminal.backend_mut(),
                &buffer,
                &state.links,
                state.hyperlinks && !state.ascii,
            )?;
            last_draw = Instant::now();
        }
        if event::poll(Duration::from_millis(10))? {
            let msg = match event::read()? {
                Event::Key(key) => Some(Msg::Key(key)),
                Event::Paste(text) => Some(Msg::Paste(text)),
                Event::Mouse(mouse) => Some(Msg::Mouse(mouse)),
                Event::Resize(w, h) => Some(Msg::Resize(w, h)),
                _ => None,
            };
            if let Some(msg) = msg {
                let before: Vec<_> = shell.tabs.iter().map(|tab| tab.id).collect();
                shell.input(msg);
                for id in before {
                    if shell.tab(id).is_none() {
                        polling.send(id, watch::Control::Stop);
                    }
                }
            }
        }
        if !shell.quit {
            shell.tick();
        }
    }
    shell.flush_publications(&publisher);
    // Owned handles kill/reap every tab's children and metadata workers.
    drop(shell);
    drop(polling);
    drop(publisher);
    Ok(exit)
}

fn load_effect(runner: &ProcessRunner, effect: Effect, stop: &AtomicBool) -> Loaded {
    match effect {
        Effect::Picker(work) => {
            Loaded::Picker(Box::new(picker::choices::work(runner, *work, stop)))
        }
        Effect::OpenUrl(url) => Loaded::Browser(browser::open(&runner.cwd, &url, stop)),
        Effect::History(work) => Loaded::History(Box::new(history::load(runner, work, stop))),
        Effect::Palette(work) => Loaded::Palette(Box::new(palette::work(runner, work, stop))),
        Effect::Flows(work) => Loaded::Flows(Box::new(flows::work(runner, *work, stop))),
        Effect::Stress(work) => Loaded::Stress(Box::new(stress::execute(runner, *work, stop))),
        Effect::LoadTranscript { key, job, session } => Loaded::Transcript {
            key,
            data: Box::new(transcript::Data::load(&runner.cwd, &job, &session)),
        },
        Effect::LoadPreparedPath(path) => Loaded::PreparedPath((|| {
            let root = crate::workspace::find_root(&runner.cwd).map_err(|e| e.to_string())?;
            let checked =
                crate::storage::checked_path(&root, &path, false).map_err(|e| e.to_string())?;
            crate::tests_store::open_regular(&checked).map_err(|e| e.to_string())?;
            Ok(checked)
        })()),
        Effect::LoadEditorPath(problem) => Loaded::EditorPath(editor_path(runner, &problem, stop)),
        Effect::LoadSubmissionPath(problem) => {
            Loaded::EditorPath(submission_path(&runner.cwd, &problem))
        }
        Effect::Submit(problem) => Loaded::Submission(
            document(runner, Request::submit(problem), stop)
                .and_then(|bytes| documents::submission(&bytes)),
        ),
        Effect::LoadDetail {
            key,
            job,
            test,
            tab,
        } => {
            let detail = crate::workspace::find_root(&runner.cwd)
                .ok()
                .filter(|_| crate::storage::job::JobId::parse(&job).is_ok())
                .map(|root| {
                    details::Detail::load(&root.join(".cpforge").join("runs").join(job), &test, tab)
                })
                .unwrap_or_default();
            Loaded::Detail {
                key,
                detail: Box::new(detail),
            }
        }
        Effect::LoadWorkspace => Loaded::Workspace(load_workspace(runner, stop)),
        Effect::LoadReport { problem, job } => {
            let report = load_report(runner, &problem, job.as_deref(), stop);
            let notes = load_notes(runner, &problem, stop).unwrap_or_else(|e| e);
            Loaded::Report {
                problem,
                report,
                notes,
            }
        }
        _ => unreachable!("shell effect sent to document worker"),
    }
}

fn submission_path(cwd: &std::path::Path, problem: &str) -> documents::Result<PathBuf> {
    let root = crate::workspace::find_root(cwd).map_err(|e| e.to_string())?;
    let selected =
        crate::selection::resolve(&root, cwd, Some(problem)).map_err(|e| e.to_string())?;
    crate::submit::inspect::current_path(&selected).map_err(|e| e.to_string())
}

fn editor_path(
    runner: &ProcessRunner,
    problem: &str,
    stop: &AtomicBool,
) -> documents::Result<PathBuf> {
    let mut request = Request::document("config", Some(problem.into()));
    request.args.insert(1, "show".into());
    let source = documents::solution_source(&document(runner, request, stop)?)?;
    let root = crate::workspace::find_root(&runner.cwd).map_err(|e| e.to_string())?;
    let selected =
        crate::selection::resolve(&root, &runner.cwd, Some(problem)).map_err(|e| e.to_string())?;
    let mut path = selected.dir;
    for component in source.components() {
        path.push(component);
    }
    Ok(path)
}

fn document(
    runner: &ProcessRunner,
    request: Request,
    stop: &AtomicBool,
) -> documents::Result<Vec<u8>> {
    runner::document_until(runner, request, stop)
}
fn load_workspace(
    runner: &ProcessRunner,
    stop: &AtomicBool,
) -> documents::Result<documents::Workspace> {
    let mut problems = documents::listing(&document(runner, Request::document("ls", None), stop)?)?;
    let mut request = Request::document("status", None);
    request.args.push("--all".into());
    let statuses = documents::status(&document(runner, request, stop)?)?;
    let root = crate::workspace::find_root(&runner.cwd).map_err(|e| e.to_string())?;
    let (metadata, _) = crate::organisation_read::problems(&root).map_err(|e| e.to_string())?;
    let capabilities = crate::supervisor::capabilities();
    for record in metadata {
        if let Some(problem) = problems
            .iter_mut()
            .find(|p| p.id == record.selected.identity.to_string())
        {
            problem.prepared = submission_path(&runner.cwd, &problem.id).is_ok();
            let loaded = crate::config::load_config(&crate::workspace_files::request(
                &root,
                &runner.cwd,
                &record.selected.dir,
                runner.config.clone(),
            ));
            problem.judge = loaded.target().ok().and_then(|target| target.judge_limits);
            if let Some(policy) = &mut problem.judge {
                policy.override_modes(runner.judge);
                policy.time_ms = record
                    .fields()
                    .and_then(|f| f.get("limits"))
                    .and_then(|l| l.get("time_ms"))
                    .and_then(toml_edit::Item::as_integer)
                    .and_then(|n| u64::try_from(n).ok());
                policy.memory_bytes = record
                    .fields()
                    .and_then(|f| f.get("limits"))
                    .and_then(|l| l.get("memory_bytes"))
                    .and_then(toml_edit::Item::as_integer)
                    .and_then(|n| u64::try_from(n).ok());
            }
            if let (Ok(mut target), Some(policy)) = (loaded.target(), problem.judge.as_ref()) {
                let published = Some((
                    policy.time_ms.and_then(|n| u32::try_from(n).ok()),
                    policy.memory_bytes,
                ));
                crate::judge_limits::plan(
                    &mut target,
                    published,
                    runner.judge,
                    crate::config::Platform::host(),
                    &capabilities,
                );
                problem.judge = target.judge_limits;
            }
            problem.url = record
                .fields()
                .and_then(|fields| fields.get("url"))
                .and_then(toml_edit::Item::as_str)
                .map(str::to_owned);
        }
    }
    for p in &mut problems {
        if let Some(status) = statuses.get(&p.id) {
            p.verdict.clone_from(&status.verdict);
            p.comparison.clone_from(&status.comparison);
            p.finished.clone_from(&status.finished);
        }
    }
    let selection = crate::selection::resolve(&root, &root, None)
        .ok()
        .map(|selected| selected.identity.to_string());
    Ok(documents::Workspace {
        problems,
        selection,
    })
}

fn load_report(
    runner: &ProcessRunner,
    problem: &str,
    job: Option<&str>,
    stop: &AtomicBool,
) -> documents::Result<Option<Box<documents::Report>>> {
    let root = crate::workspace::find_root(&runner.cwd).map_err(|e| e.to_string())?;
    let identity = if problem.contains(':') {
        problem.to_owned()
    } else {
        let bytes = document(
            runner,
            Request::document("status", Some(problem.into())),
            stop,
        )?;
        documents::status(&bytes)?
            .into_keys()
            .next()
            .ok_or("problem missing from status document")?
    };
    let runs = root.join(".cpforge").join("runs");
    if let Some(job) = job {
        crate::storage::job::JobId::parse(job).map_err(|e| e.to_string())?;
        let value =
            crate::report::wire::read::read_job_report(&runs.join(job).join("report.json"))?;
        let report = documents::Report::parse(&value)?;
        if report.problem != identity {
            return Err("recovered report belongs to another problem".into());
        }
        return Ok(Some(Box::new(report)));
    }
    let entries = match std::fs::read_dir(&runs) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut latest: Option<(String, u64, serde_json::Value)> = None;
    for entry in entries {
        if stop.load(Ordering::Acquire) {
            return Err("loading cancelled".into());
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        if name
            .to_str()
            .is_none_or(|name| crate::storage::job::JobId::parse(name).is_err())
            || !entry.file_type().map_err(|e| e.to_string())?.is_dir()
        {
            continue;
        }
        let Ok(value) =
            crate::report::wire::read::read_job_report(&entry.path().join("report.json"))
        else {
            continue;
        };
        if value["command"] != "test" || value["problem"]["identity"] != identity {
            continue;
        }
        let finished = value["timing"]["finished_at"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let sequence =
            crate::report::wire::read::read_u64(&value["job"]["sequence"]["n"]).unwrap_or(0);
        if latest
            .as_ref()
            .is_none_or(|(date, n, _)| (&finished, sequence) > (date, *n))
        {
            latest = Some((finished, sequence, value));
        }
    }
    latest
        .map(|(_, _, v)| documents::Report::parse(&v).map(Box::new))
        .transpose()
}

fn load_notes(
    runner: &ProcessRunner,
    problem: &str,
    stop: &AtomicBool,
) -> documents::Result<String> {
    let mut request = Request::document("notes", Some(problem.into()));
    request.args.push("--path".into());
    let bytes = document(runner, request, stop)?;
    let value = crate::report::wire::read::read_json(&bytes).map_err(|e| e.to_string())?;
    documents::envelope(&value, "notes")?;
    let state = documents::text(documents::member(&value, "state")?)?;
    if state == "absent" {
        return Ok("No notes".into());
    }
    if state != "existing" {
        return Ok(format!("Notes: {state}"));
    }
    let path = serde_json::to_vec(documents::member(&value, "path")?).map_err(|e| e.to_string())?;
    let path = PathBuf::from(crate::report::wire::decode_native(&path).map_err(|e| e.to_string())?);
    let root = crate::workspace::find_root(&runner.cwd).map_err(|e| e.to_string())?;
    let file = crate::storage::http_cache::read(&root, &path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(4096)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    Ok(bytes
        .split(|byte| *byte == b'\n')
        .take(3)
        .map(|line| details::escape(line, false))
        .collect::<Vec<_>>()
        .join("\n"))
}

pub(crate) fn pick_problem(
    root: &std::path::Path,
    config: Option<PathBuf>,
) -> Result<Option<String>, Error> {
    picker::run(root, config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_path_follows_current_version_and_handles_files_and_directories() {
        struct Directory(PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let directory = Directory(std::env::temp_dir().join(format!(
            "cpf-ui-submission-{:032x}",
            u128::from_le_bytes(random)
        )));
        std::fs::create_dir_all(directory.0.join("problems/p")).unwrap();
        let root = crate::storage::paths::plain(&std::fs::canonicalize(&directory.0).unwrap());
        std::fs::write(root.join("cpforge.toml"), "schema=1\n").unwrap();
        std::fs::write(
            root.join("problems/p/problem.toml"),
            "schema=1\n[problem]\nid='local:p'\n",
        )
        .unwrap();
        assert!(
            submission_path(&root, "local:p")
                .unwrap_err()
                .contains("no submission yet")
        );
        let parent = root.join(".cpforge/submit/p");
        for (id, names) in [
            ("v-20261124T153012345Z-1a2b3c4d", vec!["prepared.cpp"]),
            ("v-20261124T153012345Z-1a2b3c4e", vec!["one.cpp", "two.cpp"]),
        ] {
            let files = parent.join(id).join("files");
            std::fs::create_dir_all(&files).unwrap();
            for name in &names {
                std::fs::write(files.join(name), "int main() {}\n").unwrap();
            }
            let manifest = crate::submit::records::Manifest {
                files_pattern: None,
                mapping: Vec::new(),
                mapping_cap: 0,
                id: id.into(),
                problem: "local:p".into(),
                created_at: "2026-11-24T15:30:12.345Z".into(),
                language: "cpp".into(),
                files: names
                    .iter()
                    .map(|name| crate::submit::records::File {
                        path: (*name).into(),
                        bytes: 14,
                        sha256: "0".repeat(64),
                    })
                    .collect(),
                stage: None,
            };
            std::fs::write(parent.join(id).join("manifest.toml"), manifest.render()).unwrap();
            std::fs::write(
                parent.join("current"),
                format!("schema=1\nversion='{id}'\n"),
            )
            .unwrap();
            let expected = if names.len() == 1 {
                files.join(names[0])
            } else {
                files
            };
            assert_eq!(submission_path(&root, "local:p").unwrap(), expected);
            let mut state = State::new(true);
            state.screen = state::Screen::Problem;
            state.problem = Some("local:p".into());
            state.problems.push(documents::Problem {
                id: "local:p".into(),
                prepared: submission_path(&root, "local:p").is_ok(),
                ..Default::default()
            });
            let target = menu::Captured::new(&state);
            assert!(menu::availability(&state, &target, actions::Action::OpenSubmission).is_ok());
        }
        std::fs::remove_file(parent.join("current")).unwrap();
        assert!(submission_path(&root, "local:p").is_err());
    }

    #[test]
    fn exiting_stops_and_joins_pending_document_workers() {
        let (started, ready) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        let mut workers = Workers::new();
        workers.start(move |stop| {
            started.send(()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            finished.send(stop.load(Ordering::Acquire)).unwrap();
        });
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(workers);
        assert!(done.recv_timeout(Duration::from_secs(2)).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn signal_flags_request_the_normal_loop_exit_with_signal_status() {
        for (signal, expected) in [
            (libc::SIGINT, 130),
            (libc::SIGTERM, 143),
            (libc::SIGHUP, 129),
        ] {
            let flags = SignalFlags::default();
            let mut state = State::new(false);
            state.active = true;
            assert_eq!(check_shutdown(&mut state, &flags), None);
            let flag = match signal {
                libc::SIGINT => &flags.interrupt,
                libc::SIGTERM => &flags.terminate,
                _ => &flags.hangup,
            };
            flag.store(true, Ordering::Relaxed);
            assert_eq!(check_shutdown(&mut state, &flags).unwrap() as u8, expected);
            assert!(state.quit); // loop exits through owned job/terminal cleanup
        }
    }
}
