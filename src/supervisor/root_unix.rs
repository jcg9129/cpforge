//! Unix root lifecycle policy, for Linux and macOS.
//!
//! The cfg-selected `os` module supplies this execution-contract checklist:
//! - Creation/limits (§3.4–3.5, §4.1–4.2, §7.2):
//!   `prepare_limits(&[LocalLimit]) -> Result<Vec<InstalledLimit>, NotStarted>`;
//!   `prepare_spawn(ProgramSpec, &[InstalledLimit], &CreationState, bool)` prepares
//!   stdin and the limit phase pipe; `spawn(PreparedSpawn)` performs creation.
//!   Creation establishes the group before exec, classifies limit-phase failures,
//!   and returns an owned, unreaped root with its creation-completion timestamp.
//! - Observation (§3.1, §4.1–4.2): owned `Observer: Debug + Send`;
//!   `register_observer(&mut Root, i32, &SpawnOptions)`;
//!   `async observe_root(&mut Root, i32) -> io::Result<()>`;
//!   `exit_check(Option<&Observer>, i32) -> io::Result<bool>`;
//!   `observe(i32) -> io::Result<bool>`;
//!   `observe_status(i32) -> io::Result<Option<Termination>>`.
//!   Registration/readiness failures retain ownership and fall back to polling;
//!   successful observation never consumes status. Polling uses 1–10 ms backoff.
//! - Signalling/reaping (§3.1.5–3.1.6, §4.1–4.2):
//!   `kill_group(i32) -> io::Result<()>`, `kill_root(i32) -> io::Result<()>`;
//!   `reap(i32) -> io::Result<Option<(Termination, RawRusage)>>`.
//!   The core authorizes signals and revokes authority before consuming waits;
//!   `RawRusage` is normalized to bytes and durations by the OS (§7.1).
//! - Verification (§4.4): owned `CleanupScan: Debug + Send`;
//!   `cleanup_scan(i32, Option<&Observer>) -> Result<CleanupScan, UnverifiedReason>`;
//!   `CleanupScan::set_entry_delay(&mut self, Duration)` (test injection);
//!   `CleanupScan::poll(&mut self, Instant, Option<Instant>) -> Option<Cleanup>`.
//!   Scans retain progress across transfer; only a completed supported scan confirms.
//! - Startup (§3.5): `init_process() -> io::Result<()>` marks inherited fds ≥3 CLOEXEC.
//!   The caller separately resets SIGCHLD before sanitization and service startup.
//!
//! Linux delegates native operations to `sys` (pidfd/procfs, phase pipe, KiB RSS).
//! Darwin supplies kqueue/waitid observation and byte-based RSS accounting.

use super::*;
use crate::supervisor::capture::{self, Captures};
use crate::supervisor::creation::CreationState;
#[cfg(feature = "storage-test-hooks")]
use crate::supervisor::{Milestone, Milestones};
use std::sync::{Mutex, Weak};

#[cfg(target_os = "linux")]
#[path = "root_linux.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "root_macos.rs"]
mod os;
use os as sys;
pub(super) use os::init_process;
use os::observe_root as observe;

#[derive(Debug)]
struct SignalLease {
    pid: i32,
    capable: Weak<Mutex<bool>>,
}
static SIGNAL_LEASES: Mutex<Vec<SignalLease>> = Mutex::new(Vec::new());

pub(super) fn force_kill_active() {
    #[cfg(target_os = "linux")]
    crate::supervisor::sys::cgroup::force_kill_active();
    let mut leases = SIGNAL_LEASES.lock().unwrap_or_else(|e| e.into_inner());
    leases.retain(|lease| {
        let Some(capable) = lease.capable.upgrade() else {
            return false;
        };
        let capable = capable.lock().unwrap_or_else(|e| e.into_inner());
        if *capable {
            let _ = sys::kill_group(lease.pid);
        }
        true
    });
}

pub(in crate::supervisor) const REAP_DEADLINE: Duration = Duration::from_secs(2);

/// A registry entry moves with its sole owner (root, then cleanup service).
/// The control thread holds only a weak capability for forced termination.
/// Revocation serializes with that thread before identity protection is lost.
/// The admission key distinguishes reused numeric PIDs.
#[derive(Debug)]
struct Lease {
    #[cfg(all(
        feature = "storage-test-hooks",
        any(target_os = "linux", target_os = "macos")
    ))]
    _owned: crate::supervisor::test_hooks::OwnedResource,
    pid: i32,
    key: u64,
    capable: Arc<Mutex<bool>>,
    #[cfg(target_os = "linux")]
    cgroup: Option<Arc<crate::supervisor::sys::cgroup::RunCgroup>>,
    #[cfg(all(test, target_os = "macos"))]
    skip_kill: bool,
}

impl Lease {
    fn kill(&self) -> io::Result<()> {
        #[cfg(all(test, target_os = "macos"))]
        if self.skip_kill {
            return Ok(());
        }
        let capable = self.capable.lock().unwrap_or_else(|e| e.into_inner());
        if *capable {
            sys::kill_group(self.pid)
        } else {
            Ok(())
        }
    }

    #[cfg(test)]
    fn kill_and_revoke(&self) -> io::Result<()> {
        // Revocation and forced signalling share only this short capability lock;
        // no process creation or wait takes place while it is held.
        let mut capable = self.capable.lock().unwrap_or_else(|e| e.into_inner());
        let result = if *capable {
            sys::kill_group(self.pid)
        } else {
            Ok(())
        };
        *capable = false;
        result
    }

    fn revoke(&mut self) {
        *self.capable.lock().unwrap_or_else(|e| e.into_inner()) = false;
    }
}

#[derive(Debug)]
pub(in crate::supervisor) struct Root {
    #[cfg(feature = "storage-test-hooks")]
    milestones: Option<Arc<Milestones>>,
    lease: Option<Lease>,
    #[cfg(target_os = "linux")]
    cgroup: Option<Arc<crate::supervisor::sys::cgroup::RunCgroup>>,
    admission: Option<Admission>,
    observer: Option<sys::Observer>,
    outcome: Option<RootOutcome>,
    opts: SpawnOptions,
    controls: Option<RunControls>,
    scan: Option<sys::CleanupScan>,
    cleanup_started: bool,
    early_usage: Option<crate::supervisor::sys::RawRusage>,
    pub(in crate::supervisor) clipboard_helper: bool,
    // A normal return can still transfer a stalled writer. Only a public
    // drop before finalization adds cancellation to that transferred outcome.
    finalized: bool,
    captures: Option<Captures>,
}

impl Root {
    pub(super) fn pid(&self) -> u32 {
        self.lease.as_ref().expect("root still owned").pid as u32
    }

    pub(super) fn ticket(&self) -> TransferTicket {
        self.admission.as_ref().expect("root still owned").ticket()
    }

    fn outcome(&mut self) -> &mut RootOutcome {
        self.outcome.as_mut().expect("outcome still owned")
    }

    fn record_exit(&mut self, deadline: Option<Duration>) {
        #[cfg(target_os = "linux")]
        freeze_memory(self.cgroup.as_deref(), self.outcome.as_mut().unwrap());
        record_exit(self.outcome(), deadline);
        #[cfg(target_os = "macos")]
        if let Some(memory) = self.captures.as_mut().and_then(|c| c.memory.as_mut()) {
            memory.observed(self.lease.as_ref().expect("owned root").pid);
        }
    }

    fn stop_sampling(&self) {
        #[cfg(target_os = "macos")]
        if let Some(memory) = self.captures.as_ref().and_then(|c| c.memory.as_ref()) {
            memory.stop();
        }
    }

    pub(in crate::supervisor) fn session_memory_sample(&self) -> Option<u64> {
        #[cfg(target_os = "macos")]
        {
            self.captures
                .as_ref()
                .and_then(|c| c.memory.as_ref())
                .and_then(|m| m.pending())
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    pub(in crate::supervisor) fn session_cpu_limit(
        &self,
    ) -> Option<crate::supervisor::CpuLimitEvidence> {
        self.outcome.as_ref().unwrap().cpu_limit
    }

    pub(in crate::supervisor) fn session_cpu_us(&self) -> Option<u64> {
        if let Some(usage) = self.early_usage {
            usage.cpu_us
        } else {
            crate::supervisor::sys::session_usage::cpu_us(self.pid() as i32)
        }
    }

    // Candidate crashes need waited usage before a RootExited fact can be
    // published. Freeze counters at observation, tear down our own containment
    // while identity is protected, revoke numeric signalling, then consume wait4.
    async fn freeze_cpu(&mut self) {
        if self.early_usage.is_some()
            || self.outcome().stop_trigger.is_some()
            || self.outcome().termination.requested_at.is_some()
            || !self
                .outcome()
                .limits
                .iter()
                .any(|l| matches!(l.configured, LocalLimit::CpuTime { .. }))
        {
            return;
        }
        let pid = self.pid() as i32;
        let status = match sys::observe_status(pid) {
            Ok(Some(status)) => status,
            Ok(None) => return,
            Err(error) => {
                self.wait_failed(error);
                return;
            }
        };
        if !matches!(
            status,
            Termination::Signalled {
                signal: libc::SIGXCPU | libc::SIGKILL,
                ..
            }
        ) {
            return;
        }
        let deadline = self.outcome().timing.exit_observed.unwrap() + REAP_DEADLINE;
        request_kill(self.lease.as_ref().unwrap(), self.outcome.as_mut().unwrap());
        self.cleanup_started = true;
        #[cfg(target_os = "linux")]
        let scan = self.cgroup.as_ref().map_or_else(
            || sys::cleanup_scan(pid, self.observer.as_ref()),
            |group| Ok(sys::CleanupScan::Cgroup(group.clone())),
        );
        #[cfg(target_os = "macos")]
        let scan = sys::cleanup_scan(pid, self.observer.as_ref());
        match scan {
            Ok(mut scan) => {
                scan.set_entry_delay(self.opts.cleanup_entry_delay);
                #[cfg(feature = "storage-test-hooks")]
                scan.set_rescan_delay(self.opts.cleanup_rescan_delay);
                self.scan = Some(scan);
            }
            Err(reason) => self.outcome().termination.cleanup = Cleanup::Unverified { reason },
        }
        let cleanup_deadline = Instant::now() + Duration::from_secs(1);
        while let Some(scan) = self.scan.as_mut() {
            if let Some(cleanup) = scan.poll(cleanup_deadline, Some(deadline)) {
                self.outcome().termination.cleanup = cleanup;
                if cleanup
                    == (Cleanup::Unverified {
                        reason: UnverifiedReason::ReapDeadline,
                    })
                {
                    push_error(self.outcome(), SupervisorError::ReapTimeout);
                    return;
                }
                self.scan = None;
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        #[cfg(feature = "storage-test-hooks")]
        if let Some(stamps) = &self.outcome().milestones {
            stamps.mark(Milestone::CleanupResult);
        }
        self.lease.as_mut().unwrap().revoke();
        loop {
            let result = if self.opts.reap_never_ready {
                Ok(None)
            } else {
                sys::reap(pid)
            };
            match result {
                Ok(Some((status, usage))) => {
                    let outcome = self.outcome();
                    outcome.status = status;
                    outcome.cpu_limit = crate::supervisor::cpu_limit_evidence(
                        &outcome.limits,
                        status,
                        false,
                        usage.cpu_us,
                    );
                    crate::supervisor::accounting::record_usage(outcome, usage);
                    self.early_usage = Some(usage);
                    #[cfg(feature = "storage-test-hooks")]
                    if let Some(stamps) = &self.outcome().milestones {
                        stamps.mark(Milestone::RootReaped);
                    }
                    break;
                }
                Ok(None) if Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(1)).await
                }
                Ok(None) => {
                    push_error(self.outcome(), SupervisorError::ReapTimeout);
                    break;
                }
                Err(error) => {
                    self.wait_failed(error);
                    break;
                }
            }
        }
    }

    pub(in crate::supervisor) fn session_memory_limit(&self) -> bool {
        memory_limit(self.outcome.as_ref().unwrap())
    }

    fn wait_failed(&mut self, error: io::Error) {
        self.stop_sampling();
        #[cfg(target_os = "linux")]
        if let Some(group) = &self.cgroup {
            request_cgroup_kill(group, self.outcome.as_mut().unwrap());
        }
        if let Some(mut lease) = self.lease.take() {
            // On every wait error, stop using this PID immediately. Its identity
            // protection may be gone; neither Drop nor the service may retry it.
            lease.revoke();
        }
        wait_failed(self.outcome(), error);
    }
}

fn wait_failed(outcome: &mut RootOutcome, error: io::Error) {
    outcome.status = Termination::Unknown;
    outcome.termination.cleanup = Cleanup::Unverified {
        reason: UnverifiedReason::ObserverFailed,
    };
    outcome
        .errors
        .push(SupervisorError::Wait(error.raw_os_error().unwrap_or(0)));
}

impl Drop for Root {
    fn drop(&mut self) {
        let transfer_at = Instant::now();
        let transfer_cutoff = transfer_at + capture::DRAIN;
        if let Some(captures) = &mut self.captures {
            captures.start_drain(Some(transfer_cutoff));
        }
        // Early CPU accounting already consumed wait4 and revoked this lease.
        // A cancelled session may drop between the exit fact and finalization;
        // transfer captures only, never wait again on a reusable numeric PID.
        if self.early_usage.is_some() {
            self.lease.take();
            #[cfg(target_os = "linux")]
            if let (Some(group), Some(outcome)) = (&self.cgroup, &mut self.outcome) {
                group.finish(outcome);
            }
        }
        if let Some(mut lease) = self.lease.take() {
            let mut outcome = self.outcome.take().expect("full outcome transfers");
            // A public drop is cancellation intent. Internal reap-timeout
            // transfer is not another trigger and must not invent cancellation.
            if outcome.termination.cleanup != Cleanup::Released
                && !outcome.errors.contains(&SupervisorError::ReapTimeout)
            {
                let reconciled =
                    if outcome.timing.exit_observed.is_none() && outcome.stop_trigger.is_none() {
                        let exited = if self.opts.observer_never_ready {
                            Ok(false)
                        } else {
                            sys::exit_check(self.observer.as_ref(), lease.pid)
                        };
                        match exited {
                            Ok(true) => {
                                #[cfg(target_os = "linux")]
                                freeze_memory(self.cgroup.as_deref(), &mut outcome);
                                record_exit(
                                    &mut outcome,
                                    self.controls.as_ref().map(|c| c.wall_deadline),
                                );
                                #[cfg(target_os = "macos")]
                                if let Some(memory) =
                                    self.captures.as_mut().and_then(|c| c.memory.as_mut())
                                {
                                    memory.observed(lease.pid);
                                }
                                true
                            }
                            Ok(false) => true,
                            Err(error) => {
                                lease.revoke();
                                wait_failed(&mut outcome, error);
                                false
                            }
                        }
                    } else {
                        true
                    };
                if reconciled {
                    if outcome.timing.exit_observed.is_none() && outcome.stop_trigger.is_none() {
                        outcome.stop_trigger = Some(StopTrigger::Cancelled);
                    } else if outcome.stop_trigger != Some(StopTrigger::Cancelled) {
                        push_note(&mut outcome, Note::LateTrigger(StopTrigger::Cancelled));
                    }
                }
            }
            if let Some(controls) = &self.controls {
                let deadline = outcome.timing.create_end + controls.wall_deadline;
                note_late_triggers(&mut outcome, controls, deadline);
            }
            if outcome.termination.cleanup != Cleanup::Released {
                request_kill(&lease, &mut outcome);
            }
            push_note(&mut outcome, Note::Transferred);
            #[cfg(feature = "storage-test-hooks")]
            if let Some(stamps) = &outcome.milestones {
                stamps.mark_at(Milestone::Transferred, transfer_at);
            }
            self.admission
                .take()
                .expect("reserved transfer entry")
                .transfer(Transfer {
                    key: lease.key,
                    #[cfg(target_os = "linux")]
                    cgroup: self.cgroup.take(),
                    lease: Some(lease),
                    physical_done: false,
                    logical_published: false,
                    transfer_cutoff,
                    root_gate: self.opts.transfer_root_gate.clone(),
                    captures: self.captures.take(),
                    outcome,
                    observer: self.observer.take(),
                    scan: self.scan.take(),
                    cleanup_started: self.cleanup_started,
                    deadline: self
                        .controls
                        .as_ref()
                        .map(|controls| controls.wall_deadline),
                });
        } else {
            self.observer.take();
            #[cfg(feature = "storage-test-hooks")]
            if self.captures.is_none() {
                self.admission.take();
                if let Some(stamps) = &self.milestones {
                    stamps.mark(Milestone::ResourcesReleased);
                }
            }
            if let (Some(captures), Some(mut outcome), Some(admission)) = (
                self.captures.take(),
                self.outcome.take(),
                self.admission.take(),
            ) {
                if captures.is_empty() && self.early_usage.is_none() {
                    return;
                }
                let key = admission.key();
                if !self.finalized {
                    if outcome.termination.cleanup != Cleanup::Released
                        && outcome.stop_trigger != Some(StopTrigger::Cancelled)
                    {
                        push_note(&mut outcome, Note::LateTrigger(StopTrigger::Cancelled));
                    }
                    push_note(&mut outcome, Note::Transferred);
                }
                #[cfg(feature = "storage-test-hooks")]
                if let Some(stamps) = &outcome.milestones {
                    stamps.mark_at(Milestone::Transferred, transfer_at);
                }
                admission.transfer(Transfer {
                    key,
                    lease: None,
                    #[cfg(target_os = "linux")]
                    cgroup: self.cgroup.take(),
                    outcome,
                    observer: None,
                    scan: None,
                    cleanup_started: true,
                    deadline: None,
                    physical_done: true,
                    logical_published: false,
                    transfer_cutoff,
                    root_gate: self.opts.transfer_root_gate.clone(),
                    captures: Some(captures),
                });
            }
        }
    }
}

fn push_note(outcome: &mut RootOutcome, note: Note) {
    if outcome.notes.len() < 16 && !outcome.notes.contains(&note) {
        outcome.notes.push(note);
    }
}

fn push_error(outcome: &mut RootOutcome, error: SupervisorError) {
    if outcome.errors.len() < 16 && !outcome.errors.contains(&error) {
        outcome.errors.push(error);
    }
}

fn request_kill(lease: &Lease, outcome: &mut RootOutcome) {
    if outcome.stop_trigger == Some(StopTrigger::Cancelled) && outcome.kill_attempts == 0 {
        // Hold an active root before orderly termination so subprocess tests
        // can exercise force exit against the registry, including descendants.
        crate::storage::crash::barrier("supervisor.before_cancel_kill");
    }
    outcome
        .termination
        .requested_at
        .get_or_insert_with(Instant::now);
    outcome.termination.method = Some("killpg(SIGKILL)");
    let result = lease.kill();
    record_kill_attempt(outcome, "killpg(SIGKILL)", &result);
    #[cfg(target_os = "linux")]
    if let Some(group) = &lease.cgroup {
        request_cgroup_kill(group, outcome);
    }
}

#[cfg(target_os = "linux")]
fn request_cgroup_kill(
    group: &crate::supervisor::sys::cgroup::RunCgroup,
    outcome: &mut RootOutcome,
) {
    outcome
        .termination
        .requested_at
        .get_or_insert_with(Instant::now);
    let method = group.method();
    let result = group.kill();
    outcome.termination.method = Some(method);
    if method != "cgroup_recursive_kill"
        || !outcome
            .termination
            .attempts
            .iter()
            .any(|attempt| attempt.method == method)
    {
        record_kill_attempt(outcome, method, &result);
    }
}

fn record_kill_attempt(outcome: &mut RootOutcome, method: &'static str, result: &io::Result<()>) {
    outcome.kill_attempts = outcome.kill_attempts.saturating_add(1);
    let result = result
        .as_ref()
        .copied()
        .map_err(|error| error.raw_os_error().unwrap_or(libc::EIO));
    if outcome.termination.attempts.len() < 8 {
        outcome.termination.attempts.push(super::KillAttempt {
            at: Instant::now().saturating_duration_since(outcome.timing.create_end),
            method,
            result,
        });
    }
    if let Err(errno) = result {
        push_error(outcome, SupervisorError::Kill(errno));
    }
}

fn memory_limit(outcome: &RootOutcome) -> bool {
    outcome
        .notes
        .iter()
        .any(|note| matches!(note, Note::OomKillObserved { count, oom } if *count > 0 && *oom > 0))
}

#[cfg(target_os = "linux")]
fn freeze_memory(
    group: Option<&crate::supervisor::sys::cgroup::RunCgroup>,
    outcome: &mut RootOutcome,
) {
    if outcome.timing.exit_observed.is_some() {
        return;
    }
    let Some(group) = group else {
        return;
    };
    let notes = [group.evidence().note(), group.pids_note()];
    for note in notes.into_iter().flatten() {
        if outcome.notes.len() == 16 {
            outcome.notes.pop();
        }
        // Prepend evidence so a second reserved slot cannot evict the first.
        outcome.notes.insert(0, note);
    }
}

fn record_exit(outcome: &mut RootOutcome, deadline: Option<Duration>) {
    #[cfg(feature = "storage-test-hooks")]
    if let Some(stamps) = &outcome.milestones {
        stamps.observed_exit();
    }
    let observed = *outcome
        .timing
        .exit_observed
        .get_or_insert_with(Instant::now);
    let wall = observed.duration_since(outcome.timing.create_end);
    outcome.timing.wall = Some(wall);
    if let Some(deadline) = deadline {
        if outcome.enforced_at.is_some() || wall > deadline.saturating_add(DEADLINE_GRACE) {
            if !outcome
                .violations
                .iter()
                .any(|v| matches!(v, Violation::WallDeadline { .. }))
            {
                outcome.violations.push(Violation::WallDeadline {
                    observed_by: observed,
                });
            }
        } else if wall > deadline {
            push_note(outcome, Note::DeadlineGrace);
        }
    }
}

pub(super) fn spawn(
    spec: ProgramSpec,
    admission: Admission,
    opts: &SpawnOptions,
) -> Result<Root, NotStarted> {
    spawn_with_state(spec, admission, opts, &CreationState::default())
}

pub(in crate::supervisor) fn spawn_with_state(
    spec: ProgramSpec,
    admission: Admission,
    opts: &SpawnOptions,
    state: &CreationState,
) -> Result<Root, NotStarted> {
    if matches!(spec.stdin, StdinSpec::Connected)
        || matches!(spec.stdout, OutputSpec::Connected)
        || matches!(spec.stderr, OutputSpec::Connected)
    {
        return Err(NotStarted::Unsupported);
    }
    spawn_prepared(prepare(spec, admission, opts, state)?, opts, state)
}

pub(in crate::supervisor) struct Prepared {
    command: sys::PreparedSpawn,
    #[cfg(target_os = "linux")]
    cgroup: Option<Arc<crate::supervisor::sys::cgroup::RunCgroup>>,
    measurements: Vec<Measurement>,
    captures: Captures,
    limits: Vec<InstalledLimit>,
    setup_start: Instant,
}

pub(in crate::supervisor) fn prepare(
    mut spec: ProgramSpec,
    #[allow(unused_mut)] mut admission: Admission,
    opts: &SpawnOptions,
    state: &CreationState,
) -> Result<Prepared, NotStarted> {
    let setup_start = Instant::now();
    state.check()?;
    #[allow(unused_mut)] // Linux installs the cgroup controls after admission.
    let mut limits = sys::prepare_limits(&spec.limits)?;
    #[cfg(target_os = "linux")]
    let cgroup_marker = admission.cgroup_marker.take();
    #[cfg(target_os = "macos")]
    let memory = crate::supervisor::sys::macos::memory::requested(&spec).map(|limit| {
        limit.map(|_| {
            limits
                .iter()
                .find_map(|l| l.installed)
                .expect("prepared sampled limit")
        })
    });
    let captures = Captures::prepare(
        &mut spec.stdin,
        &mut spec.stdout,
        &mut spec.stderr,
        opts,
        admission,
        #[cfg(target_os = "macos")]
        memory,
        state,
    )?;
    state.check()?;
    #[allow(unused_mut)] // Linux records the optional setup fallback reason.
    let mut measurements = crate::supervisor::accounting::measurements(
        &crate::supervisor::requested_metrics(&spec.measure, &spec.limits),
    );
    #[cfg(target_os = "linux")]
    let crate::supervisor::sys::cgroup::PreparedCgroup {
        group: cgroup,
        placement,
        fallback,
    } = crate::supervisor::sys::cgroup::prepare(opts, &mut limits, cgroup_marker)?;
    #[cfg(target_os = "linux")]
    for metric in &mut measurements {
        if metric.kind == MetricKind::PeakMemory {
            metric.reason = Some(fallback.unwrap_or("accounting_failed").into());
        }
    }
    let command = sys::prepare_spawn(
        spec,
        &limits,
        state,
        opts.fail_limit_install,
        #[cfg(target_os = "linux")]
        placement,
        #[cfg(all(target_os = "linux", feature = "storage-test-hooks"))]
        opts.cgroup_placement_error,
        #[cfg(all(target_os = "linux", not(feature = "storage-test-hooks")))]
        None,
    )?;
    Ok(Prepared {
        command,
        #[cfg(target_os = "linux")]
        cgroup,
        measurements,
        captures,
        limits,
        setup_start,
    })
}

pub(in crate::supervisor) fn spawn_prepared(
    prepared: Prepared,
    opts: &SpawnOptions,
    state: &CreationState,
) -> Result<Root, NotStarted> {
    let Prepared {
        command,
        #[cfg(target_os = "linux")]
        cgroup,
        measurements,
        mut captures,
        mut limits,
        setup_start,
    } = prepared;
    let mut notes = Vec::with_capacity(16);
    if limits.iter().any(|limit| {
        limit
            .installed
            .is_some_and(|value| value < limit.normalised)
    }) {
        notes.push(Note::LimitLowered);
    }
    let errors = Vec::with_capacity(16);
    let capable = Arc::new(Mutex::new(true));
    #[cfg(feature = "storage-test-hooks")]
    if let Some(gate) = &opts.creation_gate {
        gate.wait_before_commit();
    }
    if !state.commit() {
        return Err(NotStarted::CancelledBeforeStart);
    }
    #[cfg(feature = "storage-test-hooks")]
    if let Some(gate) = &opts.creation_gate {
        gate.wait_after_commit();
    }
    let (pid, create_end) = sys::spawn(
        command,
        #[cfg(feature = "storage-test-hooks")]
        opts.creation_gate.as_deref(),
    )?;
    // A successful exec handshake includes CPU setrlimit and exact readback.
    // Prepared limits must not claim installation while pre_exec is pending.
    for limit in &mut limits {
        if let LocalLimit::CpuTime { seconds } = limit.configured {
            limit.installed = Some(seconds);
            limit.effective_soft = Some(seconds);
            limit.effective_hard = Some(seconds + 1);
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(memory) = &captures.memory {
        memory.activate(pid);
    }
    {
        let mut leases = SIGNAL_LEASES.lock().unwrap_or_else(|e| e.into_inner());
        leases.retain(|entry| entry.capable.strong_count() != 0);
        leases.push(SignalLease {
            pid,
            capable: Arc::downgrade(&capable),
        });
        if crate::cancel_signals::force_exit_started() {
            let _ = sys::kill_group(pid);
        }
    }
    let admission = captures.take_admission();
    let lease = Lease {
        #[cfg(all(
            feature = "storage-test-hooks",
            any(target_os = "linux", target_os = "macos")
        ))]
        _owned: crate::supervisor::test_hooks::OwnedResource::new(),
        pid,
        key: admission.key(),
        capable,
        #[cfg(target_os = "linux")]
        cgroup: cgroup.clone(),
        #[cfg(all(test, target_os = "macos"))]
        skip_kill: false,
    };
    captures.start_readers();
    let mut root = Root {
        #[cfg(feature = "storage-test-hooks")]
        milestones: opts.milestones.clone(),
        lease: Some(lease),
        #[cfg(target_os = "linux")]
        cgroup,
        admission: Some(admission),
        observer: None,
        opts: opts.clone(),
        controls: None,
        scan: None,
        cleanup_started: false,
        early_usage: None,
        clipboard_helper: false,
        finalized: false,
        captures: Some(captures),
        outcome: Some(RootOutcome {
            transcript: None,
            cpu_limit: None,
            output_file: None,
            #[cfg(feature = "storage-test-hooks")]
            milestones: opts.milestones.clone(),
            kill_attempts: 0,
            stdout: None,
            stderr: None,
            status: Termination::Unknown,
            stop_trigger: None,
            enforced_at: None,
            termination: TerminationEvidence {
                attempts: Vec::with_capacity(8),
                requested_at: None,
                method: None,
                cleanup: Cleanup::Unverified {
                    reason: UnverifiedReason::RootNotObserved,
                },
            },
            violations: Vec::with_capacity(3),
            measurements,
            limits,
            timing: RootTiming {
                setup: create_end.duration_since(setup_start),
                create_end,
                exit_observed: None,
                observer: ObserverKind::Polling,
                wall: None,
                method: WallMethod::Observed,
                grace: DEADLINE_GRACE,
            },
            notes,
            errors,
        }),
    };
    // Darwin reserves its entire enumeration buffer before the root can be
    // transferred. Neither Drop nor the cleanup service needs to allocate it.
    #[cfg(target_os = "macos")]
    match sys::cleanup_scan(pid, None) {
        Ok(mut scan) => {
            scan.set_entry_delay(opts.cleanup_entry_delay);
            #[cfg(feature = "storage-test-hooks")]
            scan.set_rescan_delay(opts.cleanup_rescan_delay);
            root.scan = Some(scan);
        }
        Err(reason) => root.outcome().termination.cleanup = Cleanup::Unverified { reason },
    }
    #[cfg(all(feature = "storage-test-hooks", target_os = "linux"))]
    if let Some(gate) = &opts.pidfd_open_gate {
        gate.before_registration(pid);
    }
    crate::storage::crash::spawn_counter(true);
    sys::register_observer(&mut root, pid, opts);
    #[cfg(feature = "storage-test-hooks")]
    crate::storage::crash::barrier("supervisor.after_registration");
    Ok(root)
}

fn memory_receiver(root: &Root) -> Option<tokio::sync::watch::Receiver<Option<u64>>> {
    if root.session_reap_deadline().is_some() {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        root.captures
            .as_ref()
            .and_then(|c| c.memory.as_ref())
            .map(|m| m.receiver())
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

async fn memory_ready(receiver: &mut Option<tokio::sync::watch::Receiver<Option<u64>>>) -> u64 {
    if let Some(receiver) = receiver {
        loop {
            if let Some(bytes) = *receiver.borrow_and_update() {
                return bytes;
            }
            if receiver.changed().await.is_err() {
                break;
            }
        }
    }
    std::future::pending().await
}

pub(in crate::supervisor) async fn wait(mut root: Box<Root>, controls: RunControls) -> RootOutcome {
    let pid = root.pid() as i32;
    #[cfg(feature = "storage-test-hooks")]
    crate::storage::crash::run_waiting(pid as u32);
    let deadline = root.outcome().timing.create_end + controls.wall_deadline;
    root.controls = Some(controls.clone());
    let mut budget = root.captures.as_ref().unwrap().budget_receiver();
    root.captures
        .as_ref()
        .unwrap()
        .set_events(controls.events.clone());
    if let Some(gate) = root.opts.supervisor_gate.take() {
        gate.cancelled().await;
    }
    // Both selection orders feed the same nonblocking reconciliation. The
    // hidden option exercises both orders with exit and timer already ready.
    let mut memory = memory_receiver(&root);
    let event = if root.opts.timer_first {
        tokio::select! { biased;
            bytes = memory_ready(&mut memory) => Ok(Some(StopTrigger::MemorySampleLimit { bytes })),
            _ = tokio::time::sleep_until(deadline.into()) => Ok(Some(StopTrigger::WallDeadline)),
            result = observe(&mut root, pid) => result.map(|()| None),
            _ = controls.cancel.cancelled() => Ok(Some(StopTrigger::Cancelled)),
            stream = budget.wait_for(|value| value.is_some()) => Ok(stream.ok().and_then(|value| (*value).map(StopTrigger::OutputBudget))),
        }
    } else {
        tokio::select! { biased;
            bytes = memory_ready(&mut memory) => Ok(Some(StopTrigger::MemorySampleLimit { bytes })),
            result = observe(&mut root, pid) => result.map(|()| None),
            _ = tokio::time::sleep_until(deadline.into()) => Ok(Some(StopTrigger::WallDeadline)),
            _ = controls.cancel.cancelled() => Ok(Some(StopTrigger::Cancelled)),
            stream = budget.wait_for(|value| value.is_some()) => Ok(stream.ok().and_then(|value| (*value).map(StopTrigger::OutputBudget))),
        }
    };
    let trigger = match event {
        Err(error) => {
            root.wait_failed(error);
            return finish_capture(&mut root, false).await;
        }
        Ok(trigger) => trigger,
    };
    let exited = if trigger.is_none() {
        Ok(true)
    } else if root.opts.observer_never_ready {
        Ok(false)
    } else {
        sys::exit_check(root.observer.as_ref(), pid)
    };
    let reap_deadline = match exited {
        Err(error) => {
            root.wait_failed(error);
            return finish_capture(&mut root, false).await;
        }
        Ok(true) => {
            root.record_exit(Some(controls.wall_deadline));
            if let Some(trigger) =
                trigger.filter(|trigger| !matches!(trigger, StopTrigger::MemorySampleLimit { .. }))
            {
                push_note(root.outcome(), Note::LateTrigger(trigger));
            }
            root.outcome().timing.exit_observed.unwrap() + REAP_DEADLINE
        }
        Ok(false) => {
            let mut ready = vec![trigger.expect("an unobserved exit has a stop trigger")];
            if controls.cancel.is_cancelled() {
                ready.push(StopTrigger::Cancelled);
            }
            if Instant::now() >= deadline {
                ready.push(StopTrigger::WallDeadline);
            }
            if let Some(stream) = *budget.borrow() {
                ready.push(StopTrigger::OutputBudget(stream));
            }
            if let Some(bytes) = root.session_memory_sample() {
                ready.push(StopTrigger::MemorySampleLimit { bytes });
            }
            let trigger = super::select_trigger(&ready).expect("ready trigger");
            // A session may already have committed this root's first trigger.
            let trigger = *root.outcome().stop_trigger.get_or_insert(trigger);
            if trigger == StopTrigger::WallDeadline && root.outcome().enforced_at.is_none() {
                let committed = Instant::now();
                root.outcome().enforced_at =
                    Some(committed.duration_since(root.outcome().timing.create_end));
                root.outcome().violations.push(Violation::WallDeadline {
                    observed_by: committed,
                });
            }
            root.stop_sampling();
            request_kill(root.lease.as_ref().unwrap(), root.outcome.as_mut().unwrap());
            let reap_deadline = root.outcome().termination.requested_at.unwrap() + REAP_DEADLINE;
            match tokio::time::timeout_at(reap_deadline.into(), observe(&mut root, pid)).await {
                Ok(Ok(())) => root.record_exit(Some(controls.wall_deadline)),
                Ok(Err(error)) => {
                    root.wait_failed(error);
                    return finish_capture(&mut root, false).await;
                }
                Err(_) => return reap_timeout(root).await,
            }
            reap_deadline
        }
    };
    root.freeze_cpu().await;
    note_late_triggers(root.outcome(), &controls, deadline);
    finish_observed(root, reap_deadline, controls).await
}

async fn finish_observed(
    mut root: Box<Root>,
    reap_deadline: Instant,
    controls: RunControls,
) -> RootOutcome {
    if root.lease.is_none() {
        return finish_capture(&mut root, false).await;
    }
    if root.cleanup_started && root.scan.is_some() {
        // Early crash accounting reached its deadline during verification.
        // Transfer the unfinished scan with its still-protected root identity.
        return reap_timeout(root).await;
    }
    let pid = root.pid() as i32;
    let deadline = root.outcome().timing.create_end + controls.wall_deadline;
    if root.clipboard_helper {
        crate::storage::crash::clipboard_trace("helper.before_handoff");
        crate::storage::crash::stderr_barrier("helper.before_handoff");
    }
    let released =
        root.clipboard_helper && commit_clipboard_handoff(&mut root, &controls, deadline);
    if released {
        crate::storage::crash::clipboard_trace("helper.handoff");
        crate::storage::crash::stderr_barrier("helper.handoff");
    } else if !root.cleanup_started {
        // Post-exit containment kill retains the capability throughout verification.
        request_kill(root.lease.as_ref().unwrap(), root.outcome.as_mut().unwrap());
        let cleanup_deadline = Instant::now() + Duration::from_secs(1);
        #[cfg(feature = "storage-test-hooks")]
        {
            if let Some(observed) = &root.opts.cleanup_kill_observed {
                observed.cancel();
            }
            if let Some(gate) = &root.opts.cleanup_scan_gate {
                gate.cancelled().await;
            }
        }
        root.cleanup_started = true;
        #[cfg(target_os = "linux")]
        match root.cgroup.as_ref().map_or_else(
            || sys::cleanup_scan(pid, root.observer.as_ref()),
            |group| Ok(sys::CleanupScan::Cgroup(group.clone())),
        ) {
            Ok(mut scan) => {
                scan.set_entry_delay(root.opts.cleanup_entry_delay);
                #[cfg(feature = "storage-test-hooks")]
                scan.set_rescan_delay(root.opts.cleanup_rescan_delay);
                root.scan = Some(scan);
            }
            Err(reason) => root.outcome().termination.cleanup = Cleanup::Unverified { reason },
        }
        while let Some(scan) = root.scan.as_mut() {
            if let Some(cleanup) = scan.poll(cleanup_deadline, Some(reap_deadline)) {
                root.outcome().termination.cleanup = cleanup;
                if cleanup
                    == (Cleanup::Unverified {
                        reason: UnverifiedReason::ReapDeadline,
                    })
                {
                    // Retain the unfinished scan and signalling capability for the service.
                    return reap_timeout(root).await;
                }
                root.scan = None;
                break;
            }
            tokio::time::sleep_until(
                (Instant::now() + Duration::from_millis(1))
                    .min(reap_deadline)
                    .into(),
            )
            .await;
        }
        #[cfg(feature = "storage-test-hooks")]
        if let Some(stamps) = &root.outcome().milestones {
            stamps.mark(Milestone::CleanupResult);
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(group) = root.cgroup.as_ref() {
        group.finish(root.outcome.as_mut().unwrap());
    }
    #[cfg(target_os = "macos")]
    while !root
        .captures
        .as_mut()
        .unwrap()
        .memory
        .as_mut()
        .is_none_or(crate::supervisor::sys::macos::memory::Sampler::joined)
    {
        if Instant::now() >= reap_deadline {
            return reap_timeout(root).await;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    root.lease.as_mut().unwrap().revoke();
    let mut backoff = 1;
    loop {
        if root.early_usage.is_none() && Instant::now() >= reap_deadline {
            return reap_timeout(root).await;
        }
        #[cfg(feature = "storage-test-hooks")]
        let already_reaped = root.early_usage.is_some();
        let result = if let Some(usage) = root.early_usage.take() {
            Ok(Some((root.outcome().status, usage)))
        } else if root.opts.reap_never_ready {
            Ok(None)
        } else {
            sys::reap(pid)
        };
        match result {
            Ok(Some((status, usage))) => {
                #[cfg(feature = "storage-test-hooks")]
                if !already_reaped {
                    if let Some(stamps) = &root.outcome().milestones {
                        stamps.mark(Milestone::RootReaped);
                    }
                }
                if root.clipboard_helper {
                    crate::storage::crash::clipboard_trace(format_args!("helper.reaped {pid}"));
                    crate::storage::crash::point("helper.reaped");
                }
                root.outcome().status = status;
                crate::supervisor::accounting::record_usage(root.outcome(), usage);
                root.lease.take();
                break;
            }
            Ok(None) => {
                // On macOS a zero `wait4` right after NOTE_EXIT is expected:
                // the kernel posts the event before finishing exit bookkeeping
                // (execution contract §4.2), so it is retried, not an error.
                #[cfg(target_os = "linux")]
                push_error(root.outcome(), SupervisorError::Reap);
                tokio::time::sleep_until(
                    (Instant::now() + Duration::from_millis(backoff))
                        .min(reap_deadline)
                        .into(),
                )
                .await;
                backoff = (backoff * 2).min(10);
            }
            Err(error) => {
                root.wait_failed(error);
                break;
            }
        }
    }
    note_late_triggers(root.outcome(), &controls, deadline);
    finish_capture(&mut root, false).await
}

fn commit_clipboard_handoff(root: &mut Root, controls: &RunControls, deadline: Instant) -> bool {
    // Keep the watch read lock until the decision and capability revocation
    // are committed. CancelToken::cancel publishes under its write lock, so
    // cancellation either wins here or belongs to the caller after handoff.
    // No await, OS wait or cleanup scan occurs while holding this lock.
    let requested = controls.cancel.0.borrow();
    let now = Instant::now();
    if root.outcome().stop_trigger.is_none() {
        if requested.is_some() {
            root.outcome().stop_trigger = Some(StopTrigger::Cancelled);
        } else if now >= deadline {
            // The helper's containment unit remains ours until handoff, even
            // when its root has exited and only a selection server remains.
            root.outcome().stop_trigger = Some(StopTrigger::WallDeadline);
            root.outcome().enforced_at = Some(now - root.outcome().timing.create_end);
            if !root
                .outcome()
                .violations
                .iter()
                .any(|v| matches!(v, Violation::WallDeadline { .. }))
            {
                root.outcome()
                    .violations
                    .push(Violation::WallDeadline { observed_by: now });
            }
        }
    }
    if root.outcome().stop_trigger.is_some() {
        return false;
    }
    // The unreaped root still protects the numeric identity. A winning stop
    // trigger instead retains this capability through kill and verification.
    root.lease.as_mut().unwrap().revoke();
    root.scan.take();
    root.cleanup_started = true;
    root.outcome().termination.cleanup = Cleanup::Released;
    true
}

async fn finish_capture(root: &mut Root, transferred: bool) -> RootOutcome {
    if let Some(captures) = &mut root.captures {
        captures
            .finish(root.outcome.as_mut().unwrap(), transferred)
            .await;
        #[cfg(feature = "storage-test-hooks")]
        if let Some(gate) = &root.opts.frozen_gate {
            gate.cancelled().await;
        }
        if captures.resources_released() {
            root.captures.take();
            #[cfg(target_os = "linux")]
            if let Some(group) = root.cgroup.as_ref() {
                group.finish(root.outcome.as_mut().unwrap());
            }
            root.finalized = true;
            #[cfg(feature = "storage-test-hooks")]
            if let Some(stamps) = &root.outcome().milestones {
                stamps.mark(Milestone::RecordFinalized);
            }
            #[cfg(feature = "storage-test-hooks")]
            if let Some(gate) = &root.opts.finalized_gate {
                gate.cancelled().await;
            }
            return root.outcome.take().expect("final outcome");
        }
        if captures.raw_mode() {
            // Raw mode can exit with a stdin read or console write still owned
            // by cleanup; retain that physical-cleanup fact in the logical record.
            push_note(root.outcome.as_mut().unwrap(), Note::Transferred);
        }
    }
    root.finalized = true;
    root.outcome.as_ref().expect("final outcome").clone()
}

fn note_late_triggers(outcome: &mut RootOutcome, controls: &RunControls, deadline: Instant) {
    if outcome.termination.cleanup == Cleanup::Released {
        return;
    }
    let observed = outcome.timing.exit_observed.unwrap_or_else(Instant::now);
    if controls
        .cancel
        .requested_at()
        .is_some_and(|requested| requested <= observed)
        && outcome.stop_trigger != Some(StopTrigger::Cancelled)
    {
        push_note(outcome, Note::LateTrigger(StopTrigger::Cancelled));
    }
    if observed >= deadline && outcome.stop_trigger != Some(StopTrigger::WallDeadline) {
        push_note(outcome, Note::LateTrigger(StopTrigger::WallDeadline));
    }
}

async fn reap_timeout(mut root: Box<Root>) -> RootOutcome {
    if let Some(controls) = root.controls.clone() {
        let deadline = root.outcome().timing.create_end + controls.wall_deadline;
        note_late_triggers(root.outcome(), &controls, deadline);
    }
    push_error(root.outcome(), SupervisorError::ReapTimeout);
    root.outcome().status = Termination::Unknown;
    if root.outcome().timing.exit_observed.is_none() {
        root.outcome().termination.cleanup = Cleanup::Unverified {
            reason: UnverifiedReason::RootNotObserved,
        };
    }
    push_note(root.outcome(), Note::Transferred);
    #[cfg(target_os = "linux")]
    if let Some(group) = root.cgroup.as_ref() {
        group.finish(root.outcome.as_mut().unwrap());
    }
    // The logical outcome is immutable. Physical ownership and a separate copy
    // of the partial record move to the service, whose result goes to the ticket.
    if let Some(captures) = &mut root.captures {
        captures.finish(root.outcome.as_mut().unwrap(), true).await;
    }
    root.outcome().clone()
}

/// Full partially populated record, moved into its pre-reserved transfer entry.
#[derive(Debug)]
pub(in crate::supervisor) struct Transfer {
    key: u64,
    lease: Option<Lease>,
    #[cfg(target_os = "linux")]
    cgroup: Option<Arc<crate::supervisor::sys::cgroup::RunCgroup>>,
    physical_done: bool,
    logical_published: bool,
    transfer_cutoff: Instant,
    root_gate: Option<CancelToken>,
    captures: Option<Captures>,
    pub(in crate::supervisor) outcome: RootOutcome,
    observer: Option<sys::Observer>,
    scan: Option<sys::CleanupScan>,
    cleanup_started: bool,
    deadline: Option<Duration>,
}

impl Transfer {
    pub(in crate::supervisor) fn key(&self) -> u64 {
        self.key
    }

    pub(in crate::supervisor) fn close_observer(&mut self) {
        self.observer.take();
    }

    /// One bounded, nonblocking poll. True means this record is finalized.
    pub(in crate::supervisor) fn poll(&mut self) -> bool {
        if !self.physical_done {
            self.physical_done = self.poll_root();
        }
        let Some(captures) = &mut self.captures else {
            return self.physical_done;
        };
        if self.physical_done {
            captures.cleanup_result();
        }
        let frozen = captures.poll_freeze(&mut self.outcome);
        self.physical_done && frozen && captures.resources_released()
    }

    pub(in crate::supervisor) fn logical_outcome(&mut self) -> Option<RootOutcome> {
        if self.logical_published {
            return None;
        }
        let frozen = self
            .captures
            .as_mut()
            .is_none_or(|captures| captures.poll_freeze(&mut self.outcome));
        if frozen && (self.physical_done || Instant::now() >= self.transfer_cutoff) {
            self.logical_published = true;
            #[cfg(feature = "storage-test-hooks")]
            if let Some(stamps) = &self.outcome.milestones {
                stamps.mark(Milestone::RecordFinalized);
            }
            return Some(self.outcome.clone());
        }
        None
    }

    fn poll_root(&mut self) -> bool {
        if self
            .root_gate
            .as_ref()
            .is_some_and(|gate| !gate.is_cancelled())
        {
            return false;
        }
        let lease = self.lease.as_mut().expect("physical root owned");
        if self.outcome.termination.cleanup
            == (Cleanup::Unverified {
                reason: UnverifiedReason::ObserverFailed,
            })
        {
            return true;
        }
        if self.outcome.timing.exit_observed.is_none() {
            match sys::observe(lease.pid) {
                Ok(false) => return false,
                Ok(true) => {
                    #[cfg(target_os = "linux")]
                    freeze_memory(self.cgroup.as_deref(), &mut self.outcome);
                    record_exit(&mut self.outcome, self.deadline);
                    #[cfg(target_os = "macos")]
                    if let Some(memory) = self.captures.as_mut().and_then(|c| c.memory.as_mut()) {
                        memory.observed(lease.pid);
                    }
                }
                Err(error) => {
                    lease.revoke();
                    wait_failed(&mut self.outcome, error);
                    return true;
                }
            }
        }
        if !self.cleanup_started {
            record_exit(&mut self.outcome, self.deadline);
            request_kill(lease, &mut self.outcome);
            self.cleanup_started = true;
            #[cfg(target_os = "linux")]
            match self.cgroup.as_ref().map_or_else(
                || sys::cleanup_scan(lease.pid, self.observer.as_ref()),
                |group| Ok(sys::CleanupScan::Cgroup(group.clone())),
            ) {
                Ok(scan) => self.scan = Some(scan),
                Err(reason) => self.outcome.termination.cleanup = Cleanup::Unverified { reason },
            }
        }
        if let Some(scan) = self.scan.as_mut() {
            let deadline = self.outcome.timing.exit_observed.unwrap() + Duration::from_secs(1);
            match scan.poll(deadline, None) {
                Some(cleanup) => {
                    self.outcome.termination.cleanup = cleanup;
                    self.scan = None;
                }
                None => return false,
            }
        }
        #[cfg(target_os = "linux")]
        if let Some(group) = &self.cgroup {
            group.finish(&mut self.outcome);
        }
        #[cfg(target_os = "macos")]
        if !self
            .captures
            .as_mut()
            .and_then(|c| c.memory.as_mut())
            .is_none_or(crate::supervisor::sys::macos::memory::Sampler::joined)
        {
            return false;
        }
        lease.revoke();
        match sys::reap(lease.pid) {
            Ok(Some((status, usage))) => {
                #[cfg(feature = "storage-test-hooks")]
                if let Some(stamps) = &self.outcome.milestones {
                    stamps.mark(Milestone::RootReaped);
                }
                self.outcome.status = status;
                crate::supervisor::accounting::record_usage(&mut self.outcome, usage);
                true
            }
            Ok(None) => false,
            Err(error) => {
                lease.revoke();
                wait_failed(&mut self.outcome, error);
                true
            }
        }
    }
}

impl Root {
    pub(in crate::supervisor) async fn session_ready(&mut self) {
        let pid = self.pid() as i32;
        let mut memory = memory_receiver(self);
        tokio::select! {
            result = observe(self, pid) => if let Err(error) = result { self.wait_failed(error); },
            _ = memory_ready(&mut memory) => {},
        }
    }

    pub(in crate::supervisor) fn session_reap_deadline(&self) -> Option<Instant> {
        let outcome = self.outcome.as_ref().unwrap();
        outcome
            .termination
            .requested_at
            .or(outcome.timing.exit_observed)
            .map(|origin| origin + REAP_DEADLINE)
    }

    pub(in crate::supervisor) fn session_start(&mut self) -> Instant {
        self.captures.as_ref().unwrap().set_events(None);
        self.outcome().timing.create_end
    }

    /// Persistent case accounting ends at observation, before waited CPU
    /// accounting or containment cleanup can suspend the observer.
    pub(in crate::supervisor) fn session_exit_observed(&self) -> Option<Instant> {
        self.outcome.as_ref().unwrap().timing.exit_observed
    }

    pub(in crate::supervisor) fn playback_start(&mut self, events: super::EventSender) -> Instant {
        self.captures.as_ref().unwrap().set_events(Some(events));
        self.outcome().timing.create_end
    }

    pub(in crate::supervisor) fn session_output_budget(&self) -> Option<super::Stream> {
        *self.captures.as_ref().unwrap().budget_receiver().borrow()
    }

    pub(in crate::supervisor) async fn session_observe(
        &mut self,
        wall: Duration,
    ) -> io::Result<Option<Termination>> {
        if self.lease.is_none() || self.outcome().timing.exit_observed.is_some() {
            return Ok(Some(self.outcome().status));
        }
        let ready = if self.opts.observer_never_ready
            || self
                .opts
                .exit_observation_gate
                .as_ref()
                .is_some_and(|gate| !gate.is_cancelled())
        {
            Ok(false)
        } else {
            sys::exit_check(self.observer.as_ref(), self.pid() as i32)
        };
        let status = match ready {
            Ok(true) => sys::observe_status(self.pid() as i32),
            Ok(false) => Ok(None),
            Err(error) => Err(error),
        };
        match status {
            Ok(Some(status)) => {
                self.record_exit(Some(wall));
                self.outcome().status = status;
                self.freeze_cpu().await;
                Ok(Some(self.outcome().status))
            }
            Ok(None) => Ok(None),
            Err(error) => {
                self.wait_failed(error);
                Ok(Some(Termination::Unknown))
            }
        }
    }

    pub(in crate::supervisor) fn session_stop(
        &mut self,
        trigger: Option<StopTrigger>,
        dialogue_offset: u64,
    ) -> io::Result<()> {
        self.stop_sampling();
        if let Some(trigger) = trigger {
            let trigger = *self.outcome().stop_trigger.get_or_insert(trigger);
            if trigger == StopTrigger::WallDeadline {
                let now = Instant::now();
                self.outcome().enforced_at =
                    Some(now.duration_since(self.outcome().timing.create_end));
                self.outcome()
                    .violations
                    .push(Violation::WallDeadline { observed_by: now });
            }
            if let StopTrigger::OutputBudget(stream) = trigger {
                self.outcome().violations.push(Violation::OutputBudget {
                    stream,
                    offset: dialogue_offset,
                });
            }
        }
        if matches!(
            self.outcome().stop_trigger,
            Some(StopTrigger::MemorySampleLimit { .. })
        ) {
            request_kill(self.lease.as_ref().unwrap(), self.outcome.as_mut().unwrap());
            return Ok(());
        }
        // A root-only kill preserves descendant writers until final drain.
        // Numeric signalling is allowed only while this lease retains authority.
        let Some(lease) = self.lease.as_ref() else {
            return Ok(());
        };
        // The force-exit thread may hold the capability briefly; only the
        // owner revokes it, so a blocking read is enough here.
        if !*lease.capable.lock().unwrap_or_else(|e| e.into_inner()) {
            return Ok(());
        }
        let pid = lease.pid;
        self.outcome()
            .termination
            .requested_at
            .get_or_insert_with(Instant::now);
        self.outcome().termination.method = Some("kill(SIGKILL)");
        let result = sys::kill_root(pid);
        record_kill_attempt(self.outcome(), "kill(SIGKILL)", &result);
        result
    }
}

pub(in crate::supervisor) async fn session_finish(
    mut root: Box<Root>,
    wall: Duration,
    cancel: CancelToken,
) -> RootOutcome {
    let controls = RunControls {
        wall_deadline: wall,
        cancel,
        events: None,
    };
    root.controls = Some(controls.clone());
    if root.lease.is_none() {
        return finish_capture(&mut root, false).await;
    }
    // Continue the original kill/reap deadline without inventing a trigger.
    let reap_deadline = root
        .session_reap_deadline()
        .expect("session exited or stopped root");
    if root.outcome().timing.exit_observed.is_none() {
        let pid = root.pid() as i32;
        match tokio::time::timeout_at(reap_deadline.into(), observe(&mut root, pid)).await {
            Ok(Ok(())) => root.record_exit(Some(wall)),
            Ok(Err(error)) => {
                root.wait_failed(error);
                return finish_capture(&mut root, false).await;
            }
            Err(_) => return reap_timeout(root).await,
        }
    }
    finish_observed(root, reap_deadline, controls).await
}

#[cfg(test)]
pub(in crate::supervisor) mod tests {
    use super::*;
    use cpf_fixture::harness::fixture_path;

    pub(in crate::supervisor) static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[cfg(target_os = "linux")]
    fn run_test<F: std::future::Future<Output = ()>>(body: impl FnOnce() -> F + Send + 'static) {
        let (send, receive) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                crate::supervisor::init_process().unwrap();
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(body());
            }));
            let _ = send.send(result);
        });
        match receive.recv_timeout(Duration::from_secs(90)) {
            Ok(Ok(())) => worker.join().unwrap(),
            Ok(Err(error)) => std::panic::resume_unwind(error),
            Err(_) => std::process::abort(),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dropping_after_frozen_cpu_exit_transfers_without_a_second_wait() {
        run_test(move || async move {
            let mut root = Box::new(
                spawn(
                    ProgramSpec {
                        program: fixture_path(),
                        args: vec!["limits".into(), "soft".into()],
                        cwd: std::env::current_dir().unwrap(),
                        env: Vec::new(),
                        stdin: StdinSpec::Null,
                        stdout: OutputSpec::Null,
                        stderr: OutputSpec::Null,
                        limits: vec![LocalLimit::CpuTime { seconds: 1 }],
                        measure: Vec::new(),
                    },
                    crate::supervisor::admit().unwrap(),
                    &SpawnOptions::default(),
                )
                .unwrap(),
            );
            let ticket = root.ticket();
            let wall = Duration::from_secs(20);
            tokio::time::timeout(wall, root.session_ready())
                .await
                .unwrap();
            assert!(root.session_observe(wall).await.unwrap().is_some());
            assert!(root.outcome().cpu_limit.is_some());
            assert!(root.early_usage.is_some());
            drop(root);
            let outcome = tokio::time::timeout(Duration::from_secs(5), ticket.outcome())
                .await
                .unwrap()
                .unwrap();
            assert!(outcome.cpu_limit.is_some());
            assert!(outcome.errors.is_empty(), "{outcome:?}");
            assert_eq!(outcome.termination.cleanup, Cleanup::Confirmed);
        });
    }

    #[test]
    fn helper_handoff_rechecks_controls_after_exit_reconciliation() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::supervisor::init_process().unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(10), async {
                    for trigger in [
                        None,
                        Some(StopTrigger::Cancelled),
                        Some(StopTrigger::WallDeadline),
                    ] {
                        let mut root = Box::new(
                            spawn(
                                ProgramSpec {
                                    program: fixture_path(),
                                    args: vec!["exit:0".into()],
                                    cwd: std::env::current_dir().unwrap(),
                                    env: Vec::new(),
                                    stdin: StdinSpec::Null,
                                    stdout: OutputSpec::Null,
                                    stderr: OutputSpec::Null,
                                    limits: Vec::new(),
                                    measure: Vec::new(),
                                },
                                crate::supervisor::admit().unwrap(),
                                &SpawnOptions::default(),
                            )
                            .unwrap(),
                        );
                        root.clipboard_helper = true;
                        let controls = RunControls {
                            wall_deadline: Duration::from_secs(60),
                            cancel: CancelToken::new(),
                            events: None,
                        };
                        let pid = root.pid() as i32;
                        observe(&mut root, pid).await.unwrap();
                        root.record_exit(Some(controls.wall_deadline));
                        let deadline = root.outcome().timing.create_end + controls.wall_deadline;
                        note_late_triggers(root.outcome(), &controls, deadline);
                        assert!(root.outcome().stop_trigger.is_none());

                        // Model a trigger in the gap after the waiter's final
                        // reconciliation, without relying on scheduler timing.
                        if trigger == Some(StopTrigger::Cancelled) {
                            controls.cancel.cancel();
                        } else if trigger == Some(StopTrigger::WallDeadline) {
                            // Shift the saved creation clock, leaving the reap
                            // deadline real and bounded. The handoff sees an
                            // expired wall deadline after an earlier root exit.
                            let created =
                                Instant::now() - controls.wall_deadline - Duration::from_secs(1);
                            root.outcome().timing.create_end = created;
                            root.outcome().timing.exit_observed = Some(created);
                        }
                        let mut outcome =
                            finish_observed(root, Instant::now() + REAP_DEADLINE, controls.clone())
                                .await;
                        assert_eq!(outcome.status, Termination::Exited { code: 0 });
                        assert_eq!(outcome.stop_trigger, trigger);
                        assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
                        if trigger.is_some() {
                            assert!(outcome.kill_attempts > 0);
                            assert_eq!(outcome.termination.cleanup, Cleanup::Confirmed);
                        } else {
                            assert_eq!(outcome.kill_attempts, 0);
                            assert_eq!(outcome.termination.cleanup, Cleanup::Released);
                            // Even bookkeeping using an earlier observation
                            // must respect a release that has already committed.
                            controls.cancel.cancel();
                            outcome.timing.exit_observed = Some(Instant::now());
                            note_late_triggers(
                                &mut outcome,
                                &controls,
                                Instant::now() - Duration::from_secs(1),
                            );
                            assert!(
                                !outcome
                                    .notes
                                    .iter()
                                    .any(|note| matches!(note, Note::LateTrigger(_)))
                            );
                            assert!(outcome.stop_trigger.is_none());
                        }
                    }
                })
                .await
                .expect("helper handoff test timed out");
            });
    }

    #[test]
    fn observed_wall_judgment_has_exact_grace_boundaries_and_keeps_enforcement() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::supervisor::init_process().unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(5), async {
                    let mut root = spawn(
                        ProgramSpec {
                            program: fixture_path(),
                            args: vec!["exit:0".into()],
                            cwd: std::env::current_dir().unwrap(),
                            env: Vec::new(),
                            stdin: StdinSpec::Null,
                            stdout: OutputSpec::Null,
                            stderr: OutputSpec::Null,
                            limits: Vec::new(),
                            measure: vec![MetricKind::PeakRss, MetricKind::CpuTime],
                        },
                        crate::supervisor::admit().unwrap(),
                        &SpawnOptions::default(),
                    )
                    .unwrap();
                    // Use an independently cloned record for precise clock inputs;
                    // the real root is still observed/reaped by its single owner.
                    let template = root.outcome().clone();
                    let deadline = Duration::from_secs(1);
                    for (wall, enforced, violation, grace) in [
                        (deadline, false, false, false),
                        (deadline + Duration::from_nanos(1), false, false, true),
                        (deadline + DEADLINE_GRACE, false, false, true),
                        (
                            deadline + DEADLINE_GRACE + Duration::from_nanos(1),
                            false,
                            true,
                            false,
                        ),
                        (deadline + Duration::from_millis(1), true, true, false),
                    ] {
                        let mut outcome = template.clone();
                        outcome.timing.exit_observed = Some(outcome.timing.create_end + wall);
                        outcome.enforced_at = enforced.then_some(deadline);
                        record_exit(&mut outcome, Some(deadline));
                        record_exit(&mut outcome, Some(deadline)); // capped and deduplicated
                        assert_eq!(outcome.timing.wall, Some(wall));
                        assert_eq!(outcome.violations.len(), usize::from(violation));
                        assert_eq!(outcome.notes.contains(&Note::DeadlineGrace), grace);
                    }
                    wait(
                        Box::new(root),
                        RunControls {
                            wall_deadline: deadline,
                            cancel: CancelToken::new(),
                            events: None,
                        },
                    )
                    .await;
                })
                .await
                .expect("deadline judgment test timed out");
            });
    }

    #[test]
    fn wait_errors_stop_pid_use_and_transfer_preserves_partial_outcome() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::supervisor::init_process().unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(10), async {
                    for state in 0..5 {
                        let mut root = spawn(
                            ProgramSpec {
                                program: fixture_path(),
                                args: vec!["exit:3".into()],
                                cwd: std::env::current_dir().unwrap(),
                                env: Vec::new(),
                                stdin: StdinSpec::Null,
                                stdout: OutputSpec::Null,
                                stderr: OutputSpec::Null,
                                limits: Vec::new(),
                                measure: vec![MetricKind::PeakRss, MetricKind::CpuTime],
                            },
                            crate::supervisor::admit().unwrap(),
                            &SpawnOptions {
                                force_polling_observer: true,
                                ..SpawnOptions::default()
                            },
                        )
                        .unwrap();
                        let pid = root.pid() as i32;
                        let ticket = root.ticket();
                        while !sys::observe(pid).unwrap() {
                            tokio::time::sleep(Duration::from_millis(1)).await;
                        }
                        let observed = Instant::now();
                        if state >= 2 {
                            root.outcome().timing.exit_observed = Some(observed);
                        }
                        root.lease.as_ref().unwrap().kill_and_revoke().unwrap();
                        if state != 4 {
                            // Model an external reaper, after revocation so this
                            // test cannot signal a reused process-group id.
                            assert!(sys::reap(pid).unwrap().is_some());
                        }
                        if state == 0 {
                            let outcome = wait(
                                Box::new(root),
                                RunControls {
                                    wall_deadline: Duration::from_secs(60),
                                    cancel: CancelToken::new(),
                                    events: None,
                                },
                            )
                            .await;
                            assert_eq!(outcome.status, Termination::Unknown);
                            assert_eq!(outcome.errors, [SupervisorError::Wait(libc::ECHILD)]);
                            assert!(ticket.outcome().await.is_none());
                        } else if state == 3 {
                            root.wait_failed(io::Error::from_raw_os_error(libc::EINVAL));
                            assert!(root.lease.is_none());
                            assert_eq!(root.outcome().status, Termination::Unknown);
                            assert_eq!(
                                root.outcome().errors,
                                [SupervisorError::Wait(libc::EINVAL)]
                            );
                            drop(root);
                            assert!(ticket.outcome().await.is_none());
                        } else {
                            // Retain metadata populated by the original owner.
                            root.outcome()
                                .errors
                                .push(SupervisorError::Register(libc::EIO));
                            drop(root);
                            let outcome = ticket.outcome().await.unwrap();
                            let mut expected_notes = vec![Note::ObserverFallback];
                            if state >= 2 {
                                expected_notes.push(Note::LateTrigger(StopTrigger::Cancelled));
                            }
                            expected_notes.push(Note::Transferred);
                            assert_eq!(outcome.notes, expected_notes);
                            assert_eq!(outcome.errors[0], SupervisorError::Register(libc::EIO));
                            if state == 4 {
                                assert_eq!(outcome.status, Termination::Exited { code: 3 });
                                assert!(outcome.measurements.iter().all(|m| m.value.is_some()));
                                assert_eq!(outcome.errors.len(), 1);
                            } else {
                                assert_eq!(outcome.status, Termination::Unknown);
                                assert!(outcome.measurements.iter().all(|m| m.value.is_none()));
                                assert_eq!(outcome.errors[1], SupervisorError::Wait(libc::ECHILD));
                            }
                            assert_eq!(
                                outcome.timing.exit_observed,
                                (state >= 2).then_some(observed)
                            );
                        }
                        // Logical ticket publication can precede physical slot
                        // release. Resource assertions require quiescence (E §10.2).
                        tokio::time::timeout(Duration::from_secs(1), async {
                            loop {
                                let counters = crate::supervisor::debug_counters();
                                if counters.slots_in_use == 0 && counters.service_pending == 0 {
                                    break;
                                }
                                tokio::time::sleep(Duration::from_millis(1)).await;
                            }
                        })
                        .await
                        .expect("cleanup service did not reach quiescence");
                        let counters = crate::supervisor::debug_counters();
                        assert_eq!(counters.slots_in_use, 0);
                        assert_eq!(counters.service_pending, 0);
                    }
                })
                .await
                .expect("wait error/partial transfer test exceeded 10 seconds");
            });
    }
}
