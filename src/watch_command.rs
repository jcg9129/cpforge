//! Human CLI watch orchestration. Each iteration is an ordinary admitted job.
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::cancel_signals::CancelSignals;
use crate::cli::CacheArgs;
use crate::error::Error;
use crate::exit::ExitCode;
use crate::job_command::TestRunCommand;
use crate::jobs::engine::CancelState;
use crate::watch::{Change, POLL_INTERVAL, Watcher};

struct Observed {
    watcher: Watcher,
    pending: Option<Change>,
    error: Option<io::Error>,
}
struct Polling {
    state: Arc<Mutex<Observed>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl Polling {
    fn start(watcher: Watcher) -> io::Result<Self> {
        let state = Arc::new(Mutex::new(Observed {
            watcher,
            pending: None,
            error: None,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::clone(&state);
        let stopping = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name("cpf-watch".into())
            .spawn(move || {
                while !stopping.load(Ordering::Acquire) {
                    {
                        let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                        match state.watcher.poll() {
                            Ok(Some(change)) => {
                                // Retain the first trigger until the next job. All
                                // later stable edits are covered by that one rerun.
                                if state.pending.is_none() {
                                    state.pending = Some(change);
                                }
                            }
                            Ok(None) => {}
                            Err(error) => {
                                state.error = Some(error);
                                break;
                            }
                        }
                    }
                    thread::park_timeout(POLL_INTERVAL);
                }
            })?;
        Ok(Self {
            state,
            stop,
            worker: Some(worker),
        })
    }
}
impl Drop for Polling {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}
fn watch_error(error: io::Error) -> Error {
    Error::Workspace(format!("watch: {error}"))
}

fn display_path(path: &std::path::Path) -> String {
    // Path's Debug formatter preserves non-UTF-8 bytes. For valid UTF-8 keep
    // Unicode readable and escape controls, including terminal escape bytes.
    if let Some(path) = path.to_str() {
        let mut display = String::new();
        for character in path.chars() {
            if character.is_control() {
                display.extend(character.escape_default());
            } else {
                display.push(character);
            }
        }
        display
    } else {
        format!("{path:?}")
    }
}

fn watch_marker() -> &'static str {
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|value| !value.is_empty());
    marker_for_locale(locale.as_deref().and_then(std::ffi::OsStr::to_str))
}

fn marker_for_locale(locale: Option<&str>) -> &'static str {
    if locale.is_some_and(|s| s.to_ascii_lowercase().replace('-', "").contains("utf8")) {
        "──"
    } else {
        "--"
    }
}

pub(crate) fn run(
    command: &TestRunCommand,
    problem: Option<&str>,
    profile: Option<String>,
    config_path: Option<PathBuf>,
    cache: CacheArgs,
) -> Result<ExitCode, Error> {
    // Preserve the ordinary pre-admission platform refusal, including its
    // configuration precedence, before constructing any watcher or listener.
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return crate::job_command::run_with_cache_config(
            command,
            problem,
            profile,
            Default::default(),
            config_path,
            cache,
        );
    }
    let cancel = CancelState::new();
    let signals = CancelSignals::install(cancel.clone())
        .map_err(|e| Error::Infrastructure(format!("signal listener: {e}")))?;
    let result = watch_jobs(command, problem, profile, config_path, cache, &cancel);
    // watch_jobs drops and joins the poller before orderly signal re-raising.
    match result {
        Ok(status) => Ok(signals.finish(status)),
        Err(error) if cancel.cancellation().is_some() => {
            let status = error.exit_code();
            Ok(signals.finish(
                if matches!(status, ExitCode::Delivery | ExitCode::Internal) {
                    status
                } else {
                    ExitCode::Cancelled
                },
            ))
        }
        Err(error) => Err(error),
    }
}

fn refresh(
    polling: &Polling,
    inputs: &mut crate::watch_inputs::WatchSet,
    updated: Result<crate::watch_inputs::WatchSet, Error>,
) -> Result<(), Error> {
    match updated {
        Ok(mut updated) => {
            // Keep old declarations through invalid edits so repairs are seen.
            if !updated.complete {
                updated.paths.extend(inputs.paths.iter().cloned());
            }
            let mut observed = polling.state.lock().unwrap_or_else(|e| e.into_inner());
            observed
                .watcher
                .set_paths(updated.paths.iter().cloned(), updated.exclude.clone())
                .map_err(watch_error)?;
            *inputs = updated;
        }
        Err(error) => crate::stderrln!("cpf: watch: {error}"),
    }
    Ok(())
}

fn watch_jobs(
    command: &TestRunCommand,
    problem: Option<&str>,
    profile: Option<String>,
    config_path: Option<PathBuf>,
    cache: CacheArgs,
    cancel: &CancelState,
) -> Result<ExitCode, Error> {
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let root = crate::workspace::find_root(&cwd)?;
    let resolved = crate::selection::resolve(&root, &cwd, problem)?;
    let selected = crate::selection::Problem {
        dir: resolved.dir,
        identity: resolved.identity,
    };
    let mut inputs =
        crate::watch_inputs::load(&root, &cwd, &selected, profile.clone(), config_path.clone())?;
    let polling = Polling::start(
        Watcher::new(inputs.paths.iter().cloned(), inputs.exclude.clone()).map_err(watch_error)?,
    )
    .map_err(watch_error)?;
    let marker = watch_marker();
    loop {
        if cancel.cancellation().is_some() {
            return Ok(ExitCode::Cancelled);
        }
        // Baseline newly configured files before freezing the next job. A
        // post-report edit must never disappear into a newly added baseline.
        refresh(
            &polling,
            &mut inputs,
            crate::watch_inputs::load(&root, &cwd, &selected, profile.clone(), config_path.clone()),
        )?;
        // The invocation token/listener is shared; the verdict lock, freeze
        // state and run numbering must be fresh for each independent job.
        let result = crate::job_command::run_watch_iteration(
            command,
            Some(&selected.identity.to_string()),
            profile.clone(),
            config_path.clone(),
            cache,
            cancel.job_state(),
        );
        if cancel.cancellation().is_some() {
            let status = result.as_ref().copied().unwrap_or_else(|e| e.exit_code());
            return Ok(
                if matches!(status, ExitCode::Delivery | ExitCode::Internal) {
                    status
                } else {
                    ExitCode::Cancelled
                },
            );
        }
        if let Err(error) = result {
            if error.exit_code() == ExitCode::Usage {
                return Err(error);
            }
            crate::stderrln!("cpf: error: {error}");
        }
        refresh(
            &polling,
            &mut inputs,
            crate::watch_inputs::load(&root, &cwd, &selected, profile.clone(), config_path.clone()),
        )?;
        let files = polling
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .watcher
            .file_count();
        crate::stderrln!(
            "{marker} watching {files} files for {} | Ctrl-C to stop {marker}",
            selected.identity.name()
        );
        let change = loop {
            if cancel.cancellation().is_some() {
                return Ok(ExitCode::Cancelled);
            }
            {
                let mut observed = polling.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(error) = observed.error.take() {
                    return Err(watch_error(error));
                }
                if let Some(change) = observed.pending.take() {
                    // The rerun reads current inputs, including edits that
                    // have not finished debouncing. Consume those edits under
                    // the poller's lock so they cannot queue another rerun.
                    observed.watcher.acknowledge().map_err(watch_error)?;
                    break change;
                }
            }
            thread::sleep(Duration::from_millis(10));
        };
        if cancel.cancellation().is_some() {
            return Ok(ExitCode::Cancelled);
        }
        let first = change.paths.first().expect("a change has paths");
        let first = first.strip_prefix(&root).unwrap_or(first);
        let path = display_path(first);
        let zone = jiff::tz::TimeZone::try_system().unwrap_or(jiff::tz::TimeZone::UTC);
        let local = zone.to_datetime(jiff::Timestamp::now());
        crate::stderrln!(
            "{marker} change: {path} (+{} more) {marker} {}",
            change.total.saturating_sub(1),
            local.time()
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn watch_markers_follow_console_locale() {
        for locale in [Some("en_US.UTF-8"), Some("C.utf8")] {
            assert_eq!(super::marker_for_locale(locale), "──");
        }
        for locale in [None, Some("C"), Some("en_US.ISO-8859-1")] {
            assert_eq!(super::marker_for_locale(locale), "--");
        }
    }
}
