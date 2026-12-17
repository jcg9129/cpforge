use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::report::{InternalFailure, JobVerdict};
use crate::supervisor::CancelToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelSource {
    Console,
    Terminate,
    Api,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelPhase {
    Primary,
    Fact,
    Hooks,
    Settlement,
    Closure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancellation {
    pub requested_at: Duration,
    pub source: CancelSource,
    pub phase: CancelPhase,
}

#[derive(Debug)]
pub(super) struct VerdictState {
    pub intent: Option<Cancellation>,
    pub phase: CancelPhase,
    pub frozen: bool,
    pub primary: Option<JobVerdict>,
    pub internal: Option<InternalFailure>,
    pub internal_plan: Option<std::collections::BTreeMap<String, u32>>,
    pub internal_index: Option<u32>,
    first_notification: Option<Instant>,
    force_exit: bool,
    pub next_run: u32,
}

/// The verdict lock arbitrates run/check admission, derivation, V and F with
/// cancellation. Notifications after F affect only the force-exit state.
#[derive(Clone, Debug)]
pub struct CancelState {
    pub(super) state: Arc<Mutex<VerdictState>>,
    token: CancelToken,
    signals: Arc<AtomicBool>,
    pub(super) start: Instant,
}

impl Default for CancelState {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelState {
    pub fn new() -> Self {
        Self::at(Instant::now())
    }

    /// A new job has its own V/F lock and run numbering, while invocation
    /// cancellation and the signal listener remain live across all jobs.
    pub(crate) fn job_state(&self) -> Self {
        let mut job = Self::new();
        job.token = self.token.clone();
        job.signals = self.signals.clone();
        job
    }

    pub(super) fn at(start: Instant) -> Self {
        Self {
            state: Arc::new(Mutex::new(VerdictState {
                intent: None,
                phase: CancelPhase::Primary,
                frozen: false,
                primary: None,
                internal: None,
                internal_plan: None,
                internal_index: None,
                first_notification: None,
                force_exit: false,
                next_run: 0,
            })),
            token: CancelToken::new(),
            signals: Arc::new(AtomicBool::new(false)),
            start,
        }
    }

    /// The first request wins. A subsequent notification at least 100 ms later
    /// requests force exit, which the caller implements through the supervisor.
    pub fn request_cancel(&self, source: CancelSource) {
        self.request_at(source, Instant::now());
    }

    pub(super) fn request_at(&self, source: CancelSource, now: Instant) {
        let mut state = self.lock();
        if let Some(first) = state.first_notification {
            if now.saturating_duration_since(first) >= Duration::from_millis(100) {
                state.force_exit = true;
            }
        } else {
            state.first_notification = Some(now);
            if !state.frozen {
                state.intent = Some(Cancellation {
                    requested_at: now.saturating_duration_since(self.start),
                    source,
                    phase: state.phase,
                });
                // Keep token publication ordered with intent and admission.
                self.token.cancel();
            }
        }
    }

    pub fn force_exit_requested(&self) -> bool {
        self.lock().force_exit
    }

    pub fn cancellation(&self) -> Option<Cancellation> {
        self.lock().intent
    }

    pub(crate) fn token(&self) -> CancelToken {
        self.token.clone()
    }

    pub(crate) fn bind_signals(&self, bound: bool) {
        self.signals.store(bound, Ordering::Release);
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, VerdictState> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        self.incorporate_signals(&mut state);
        state
    }

    /// The console control thread must remain available for force exit even
    /// while a verdict operation owns the lock. Its owner reads pending intent
    /// on the next acquisition; run admission and F cannot pass that read.
    pub(crate) fn poll_signals(&self) {
        match self.state.try_lock() {
            Ok(mut state) => self.incorporate_signals(&mut state),
            Err(std::sync::TryLockError::Poisoned(error)) => {
                self.incorporate_signals(&mut error.into_inner());
            }
            Err(std::sync::TryLockError::WouldBlock) => {}
        }
    }

    fn incorporate_signals(&self, state: &mut VerdictState) {
        if self.signals.load(Ordering::Acquire) && !state.frozen && state.intent.is_none() {
            if let Some(source) = crate::cancel_signals::pending() {
                state.first_notification = Some(Instant::now());
                state.intent = Some(Cancellation {
                    requested_at: self.start.elapsed(),
                    source,
                    phase: state.phase,
                });
                self.token.cancel();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_debounce_and_first_source_survive_finalization() {
        let cancel = CancelState::new();
        let now = cancel.start;
        cancel.request_at(CancelSource::Console, now);
        cancel.request_at(CancelSource::Terminate, now + Duration::from_millis(99));
        assert!(!cancel.force_exit_requested());
        cancel.lock().frozen = true;
        cancel.request_at(CancelSource::Api, now + Duration::from_millis(100));
        assert!(cancel.force_exit_requested());
        assert_eq!(cancel.cancellation().unwrap().source, CancelSource::Console);
    }

    #[test]
    fn intent_after_f_is_not_recorded_but_notifications_still_force_exit() {
        let cancel = CancelState::new();
        cancel.lock().frozen = true;
        cancel.request_at(CancelSource::Api, cancel.start);
        assert!(cancel.cancellation().is_none());
        assert!(!cancel.token().is_cancelled());
        cancel.request_at(CancelSource::Api, cancel.start + Duration::from_millis(100));
        assert!(cancel.force_exit_requested());
    }

    #[cfg(unix)]
    #[test]
    fn force_exit_with_held_verdict_lock_helper() {
        if std::env::var_os("CPF_HELD_VERDICT_HELPER").is_none() {
            return;
        }
        let cancel = CancelState::new();
        let _signals = crate::cancel_signals::CancelSignals::install(cancel.clone()).unwrap();
        let _locked = cancel.lock();
        // Keep the lock held throughout both real notifications. The control
        // thread must not wait here before servicing force exit.
        unsafe {
            libc::raise(libc::SIGTERM);
        }
        let until = Instant::now() + Duration::from_millis(120);
        while Instant::now() < until {
            std::thread::yield_now();
        }
        unsafe {
            libc::raise(libc::SIGINT);
        }
        loop {
            std::thread::park();
        }
    }

    #[cfg(unix)]
    #[test]
    fn force_exit_does_not_wait_for_the_verdict_lock() {
        use std::os::unix::process::ExitStatusExt;
        use std::process::{Command, Stdio};
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "jobs::engine::cancel::tests::force_exit_with_held_verdict_lock_helper",
                "--nocapture",
            ])
            .env("CPF_HELD_VERDICT_HELPER", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                panic!("force exit blocked on the verdict lock");
            }
            std::thread::yield_now();
        };
        assert_eq!(status.signal(), Some(libc::SIGINT));
    }
}
