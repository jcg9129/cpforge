//! Clipboard is a warning-only operation after publication and lock release.
use std::io::{self, Read};
use std::path::Path;

use sha2::{Digest, Sha256};

use super::copy::{Outcome, Warning};
use crate::cancel_signals::CancelSignals;
use crate::exit::ExitCode;
use crate::jobs::engine::CancelState;

#[derive(Clone, Debug, Default)]
pub enum Clipboard {
    #[default]
    NotRequested,
    Copied,
    Skipped(&'static str),
    #[cfg_attr(windows, allow(dead_code))] // Display/tool lookup is Unix-only.
    Unavailable(&'static str),
    Failed {
        reason: &'static str,
        message: String,
    },
}

impl Clipboard {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::NotRequested => "not_requested",
            Self::Copied => "copied",
            Self::Skipped(_) => "skipped",
            Self::Unavailable(_) => "unavailable",
            Self::Failed { .. } => "failed",
        }
    }
    pub fn reason(&self) -> Option<&'static str> {
        match self {
            Self::Skipped(reason) | Self::Unavailable(reason) | Self::Failed { reason, .. } => {
                Some(reason)
            }
            _ => None,
        }
    }
    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Failed { message, .. } => Some(message),
            _ => None,
        }
    }
    pub(crate) fn warning(&self) -> String {
        if matches!(self, Self::Skipped("not_published")) {
            return "clipboard: nothing copied (no version was published)".into();
        }
        let detail = self
            .message()
            .map(crate::human::clipboard_message)
            .unwrap_or_else(|| {
                crate::human::human(self.reason().unwrap_or("clipboard tool unavailable"))
            });
        format!("not copied to the clipboard: {detail}. Open the file above and copy it manually.")
    }

    fn failed(reason: &'static str, error: impl std::fmt::Display) -> Self {
        Self::Failed {
            reason,
            message: error.to_string(),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Attempt {
    signals: Option<CancelSignals>,
    cancel: CancelState,
}

impl Attempt {
    pub fn finish(self, status: ExitCode) -> ExitCode {
        let status = if status == ExitCode::Success && self.cancel.cancellation().is_some() {
            ExitCode::Cancelled
        } else {
            status
        };
        self.signals
            .map_or(status, |signals| signals.finish(status))
    }
}

pub(crate) fn run(outcome: &mut Outcome, workspace: &Path) -> Attempt {
    let cancel = CancelState::new();
    let signals = CancelSignals::install(cancel.clone());
    let (signals, clipboard) = match signals {
        Ok(signals) => {
            crate::storage::crash::clipboard_trace("clipboard.ready");
            crate::storage::crash::stderr_barrier("submit.clipboard");
            #[cfg(windows)]
            let result = copy_windows(outcome, workspace, &cancel);
            #[cfg(unix)]
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(copy(outcome, workspace, &cancel)),
                Err(error) => Clipboard::failed("helper", error),
            };
            (Some(signals), result)
        }
        Err(error) => (None, Clipboard::failed("helper", error)),
    };
    crate::storage::crash::clipboard_trace(format_args!(
        "clipboard {} {:?}",
        clipboard.kind(),
        clipboard.reason()
    ));
    if !matches!(clipboard, Clipboard::Copied) {
        outcome.warnings.push(Warning {
            kind: "clipboard",
            detail: "",
            message: clipboard.warning(),
            paths: 0,
            first: None,
        });
    }
    outcome.clipboard = clipboard;
    Attempt { signals, cancel }
}

#[cfg(windows)]
fn copy_windows(outcome: &Outcome, workspace: &Path, cancel: &CancelState) -> Clipboard {
    let bytes = match prepare(outcome, workspace, cancel) {
        Ok(bytes) => bytes,
        Err(outcome) => return outcome,
    };
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(_) => return Clipboard::Skipped("not_text"),
    };
    if cancel.cancellation().is_some() {
        return Clipboard::Skipped("cancelled");
    }
    match crate::supervisor::copy_text(text, &cancel.token()) {
        Ok(true) => Clipboard::Copied,
        Ok(false) => Clipboard::Skipped("cancelled"),
        Err(error) => Clipboard::failed("win32", error),
    }
}

pub(super) async fn copy(outcome: &Outcome, workspace: &Path, cancel: &CancelState) -> Clipboard {
    #[cfg(windows)]
    {
        copy_windows(outcome, workspace, cancel)
    }
    #[cfg(unix)]
    {
        match prepare(outcome, workspace, cancel) {
            // Unix helpers consume the published file as stdin, including raw bytes.
            Ok(bytes) => drop(bytes),
            Err(outcome) => return outcome,
        }
        unix_copy(&outcome.path, workspace, cancel).await
    }
}

fn prepare(
    outcome: &Outcome,
    workspace: &Path,
    cancel: &CancelState,
) -> Result<Vec<u8>, Clipboard> {
    if cancel.cancellation().is_some() {
        return Err(Clipboard::Skipped("cancelled"));
    }
    let Some(file) = outcome.manifest.primary().and_then(|primary| {
        outcome
            .manifest
            .files
            .iter()
            .find(|file| file.path == primary)
    }) else {
        return Err(Clipboard::Skipped("no_primary"));
    };
    if file.bytes > 4 * 1024 * 1024 {
        return Err(Clipboard::Skipped("too_large"));
    }
    let verified = verified_bytes(workspace, &outcome.path, file);
    if cancel.cancellation().is_some() {
        return Err(Clipboard::Skipped("cancelled"));
    }
    verified.map_err(|error| Clipboard::failed("io", error))
}

fn verified_bytes(
    workspace: &Path,
    path: &Path,
    file: &super::records::File,
) -> io::Result<Vec<u8>> {
    crate::storage::checked_path(workspace, path, false).map_err(io::Error::other)?;
    let input = crate::storage::stress_failures::open_regular(path)?;
    let mut bytes = Vec::new();
    input.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != file.bytes || format!("{:x}", Sha256::digest(&bytes)) != file.sha256 {
        return Err(io::Error::other(
            "published primary file differs from manifest",
        ));
    }
    Ok(bytes)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn unix_copy(path: &Path, workspace: &Path, cancel: &CancelState) -> Clipboard {
    use crate::supervisor::{
        CreationError, NotStarted, OutputSpec, ProgramSpec, StdinSpec, StopTrigger, Termination,
    };
    if cancel.cancellation().is_some() {
        return Clipboard::Skipped("cancelled");
    }
    #[cfg(target_os = "macos")]
    let (name, args) = ("pbcopy", Vec::new());
    #[cfg(target_os = "linux")]
    let (name, args) = {
        let present = |key| std::env::var_os(key).is_some_and(|value| !value.is_empty());
        if present("WAYLAND_DISPLAY") {
            ("wl-copy", Vec::new())
        } else if present("DISPLAY") {
            ("xclip", vec!["-selection".into(), "clipboard".into()])
        } else {
            return Clipboard::Unavailable("no_display");
        }
    };
    let mut env = crate::exec::Baseline::capture().entries().to_vec();
    env.retain(|(name, _)| name != "PWD");
    env.push(("PWD".into(), workspace.as_os_str().to_owned()));
    let Some(program) = crate::exec::helper_program(name.as_ref(), &env) else {
        return Clipboard::Unavailable("tool_missing");
    };
    if cancel.cancellation().is_some() {
        return Clipboard::Skipped("cancelled");
    }
    let token = cancel.token();
    let result = crate::supervisor::handoff_helper(
        crate::supervisor::HelperKind::Clipboard,
        ProgramSpec {
            program,
            args,
            cwd: workspace.to_owned(),
            env,
            stdin: StdinSpec::File(path.to_owned()),
            stdout: OutputSpec::Null,
            stderr: OutputSpec::Null,
            limits: Vec::new(),
            measure: Vec::new(),
        },
        &token,
    )
    .await;
    // These messages are stored in submission reports. Keep their established
    // representation; warnings and UI text translate them through human::clipboard_message.
    match result {
        Err(CreationError::NotStarted(NotStarted::CancelledBeforeStart)) => {
            Clipboard::Skipped("cancelled")
        }
        Err(error) => Clipboard::failed("helper", format_args!("{error:?}")),
        Ok(outcome) => {
            if outcome.stop_trigger == Some(StopTrigger::Cancelled) {
                return Clipboard::Skipped("cancelled");
            }
            if outcome
                .notes
                .contains(&crate::supervisor::Note::Transferred)
                || outcome.status == Termination::Unknown
            {
                return Clipboard::failed(
                    "helper",
                    format_args!(
                        "status {:?}, cleanup {:?}, notes {:?}, errors {:?}",
                        outcome.status, outcome.termination.cleanup, outcome.notes, outcome.errors
                    ),
                );
            }
            if outcome.stop_trigger == Some(StopTrigger::WallDeadline) {
                return Clipboard::failed(
                    "timeout",
                    format_args!("2 s deadline; cleanup {:?}", outcome.termination.cleanup),
                );
            }
            if !outcome.errors.is_empty() {
                return Clipboard::failed("helper", format_args!("{:?}", outcome.errors));
            }
            if outcome.status == (Termination::Exited { code: 0 }) && outcome.stop_trigger.is_none()
            {
                Clipboard::Copied
            } else {
                Clipboard::failed("exit", format_args!("{:?}", outcome.status))
            }
        }
    }
}
