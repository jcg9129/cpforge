//! Terminal application. The UI process never starts the job supervisor.
mod documents;
mod events;
mod runner;
mod state;
mod theme;
mod view;

use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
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
        event::{self, Event},
        terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
    },
};
use runner::{JobRunner, ProcessRunner, Request, RunningJob};
use state::{Effect, Loaded, Msg, State};

/// Ratatui 0.30.2's convenience lifecycle functions write to stdout. Mirror
/// their raw/alternate-screen lifecycle on stderr, including panic restoration.
struct Restore;
fn restore() {
    let _ = disable_raw_mode();
    let _ = crossterm::execute!(
        io::stderr(),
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

pub fn run(
    problem: Option<String>,
    config: Option<PathBuf>,
    no_color: bool,
) -> Result<ExitCode, Error> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err(clap::Error::raw(
            clap::error::ErrorKind::InvalidValue,
            "cpf ui requires terminals on stdin and stderr",
        )
        .into());
    }
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        hook(info);
    }));
    let _restore = Restore;
    enable_raw_mode().map_err(ui_error)?;
    crossterm::execute!(io::stderr(), EnterAlternateScreen, Hide).map_err(ui_error)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stderr())).map_err(ui_error)?;
    app(
        &mut terminal,
        ProcessRunner { cwd, config },
        problem,
        no_color,
    )
    .map_err(ui_error)?;
    Ok(ExitCode::Success)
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
    fn spawn(&mut self, work: impl FnOnce(Arc<AtomicBool>) + Send + 'static) {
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
    no_color: bool,
) -> io::Result<()> {
    let mut state =
        State::new(no_color || std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()));
    let (messages, inbox) = mpsc::channel();
    let (job_events, job_inbox) = mpsc::channel();
    let mut workers = Workers::new();
    let mut job: Option<RunningJob> = None;
    let mut effects = vec![Effect::LoadWorkspace];
    let mut last_draw = Instant::now() - Duration::from_secs(1);
    if let Some(id) = initial {
        state.problem = Some(id.clone());
        state.screen = state::Screen::Problem;
        effects.push(Effect::LoadReport {
            problem: id,
            job: None,
        });
    }
    while !state.quit {
        for effect in effects.drain(..) {
            match effect {
                Effect::Start(request) => {
                    if job.is_none() {
                        match runner.start(request, job_events.clone()) {
                            Ok(handle) => job = Some(handle),
                            Err(error) => {
                                let _ =
                                    job_events.send(runner::RunnerEvent::Error(error.to_string()));
                                let _ = job_events.send(runner::RunnerEvent::Exited {
                                    code: None,
                                    stderr: Default::default(),
                                });
                            }
                        }
                    }
                }
                Effect::Cancel => {
                    if let Some(job) = &job {
                        job.cancel();
                    }
                }
                effect => {
                    let runner = runner.clone();
                    let messages = messages.clone();
                    workers.spawn(move |stop| {
                        let loaded = match effect {
                            Effect::LoadWorkspace => {
                                Loaded::Workspace(load_workspace(&runner, &stop))
                            }
                            Effect::LoadReport { problem, job } => {
                                let report = load_report(&runner, &problem, job.as_deref(), &stop);
                                let notes =
                                    load_notes(&runner, &problem, &stop).unwrap_or_else(|e| e);
                                Loaded::Report {
                                    problem,
                                    report,
                                    notes,
                                }
                            }
                            _ => return,
                        };
                        let _ = messages.send(Msg::DocumentLoaded(Box::new(loaded)));
                    });
                }
            }
        }
        // Bound each batch so a busy event stream cannot starve keyboard input.
        for _ in 0..128 {
            let Ok(event) = job_inbox.try_recv() else {
                break;
            };
            let exited = matches!(&event, runner::RunnerEvent::Exited { .. });
            effects.extend(state::update(&mut state, Msg::Runner(event)));
            if exited {
                job.take();
            }
        }
        for _ in 0..16 {
            let Ok(msg) = inbox.try_recv() else {
                break;
            };
            effects.extend(state::update(&mut state, msg));
        }
        if state.dirty && last_draw.elapsed() >= Duration::from_millis(34) {
            terminal.draw(|frame| view::view(&state, frame))?;
            state.dirty = false;
            last_draw = Instant::now();
        }
        if event::poll(Duration::from_millis(10))? {
            let msg = match event::read()? {
                Event::Key(key) => Some(Msg::Key(key)),
                Event::Resize(w, h) => Some(Msg::Resize(w, h)),
                _ => None,
            };
            if let Some(msg) = msg {
                effects.extend(state::update(&mut state, msg));
            }
        }
        effects.extend(state::update(&mut state, Msg::Tick));
    }
    // Owned handles kill/reap children and stop metadata before leaving raw mode.
    drop(job);
    Ok(())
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
) -> documents::Result<Vec<documents::Problem>> {
    let mut problems = documents::listing(&document(runner, Request::document("ls", None), stop)?)?;
    let mut request = Request::document("status", None);
    request.args.push("--all".into());
    let statuses = documents::status(&document(runner, request, stop)?)?;
    for p in &mut problems {
        if let Some(status) = statuses.get(&p.id) {
            p.verdict.clone_from(&status.verdict);
            p.comparison.clone_from(&status.comparison);
            p.finished.clone_from(&status.finished);
        }
    }
    Ok(problems)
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
        if !name
            .to_str()
            .is_some_and(|name| crate::storage::job::JobId::parse(name).is_ok())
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
    Ok(String::from_utf8_lossy(&bytes)
        .lines()
        .take(3)
        .collect::<Vec<_>>()
        .join("\n"))
}
