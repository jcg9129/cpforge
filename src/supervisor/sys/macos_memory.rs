//! Identity-bracketed Darwin physical footprint accounting and sampled limits.
//! Spikes shorter than the target interval may be missed; no timing guarantee
//! or simultaneous tree peak is inferred from these sequential observations.
//! libc 0.2.191 supplies rusage_info_v4, RUSAGE_INFO_V4 and proc_pid_rusage
//! (including its pointer-to-rusage_info_t ABI); no compatibility FFI is needed.
use super::cleanup::{list_pids, pid_info, validate_list};
use crate::supervisor::{Completeness, Credits, MetricKind, NotStarted, RootOutcome, Sampling};
use std::mem::MaybeUninit;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::watch;

const INTERVAL: Duration = Duration::from_millis(10);
const PID_CAP: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    pid: u32,
    group: u32,
    seconds: u64,
    micros: u64,
}

trait Processes {
    fn identity(&mut self, pid: i32) -> Option<Identity>;
    fn footprint(&mut self, pid: i32, lifetime: bool) -> Option<u64>;
}

struct Native;
impl Processes for Native {
    fn identity(&mut self, pid: i32) -> Option<Identity> {
        let info = pid_info(pid).ok()??;
        Some(Identity {
            pid: info.pbi_pid,
            group: info.pbi_pgid,
            seconds: info.pbi_start_tvsec,
            micros: info.pbi_start_tvusec,
        })
    }

    fn footprint(&mut self, pid: i32, lifetime: bool) -> Option<u64> {
        let mut usage = MaybeUninit::<libc::rusage_info_v4>::uninit();
        // SAFETY: libproc takes the address of a rusage_info_v4 buffer, cast to
        // its opaque rusage_info_t* parameter. It writes the V4 size, retains no
        // pointer, and fields are examined only after a zero success return.
        let result =
            unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, usage.as_mut_ptr().cast()) };
        if result != 0 {
            return None;
        }
        // SAFETY: the successful V4 call initialized the entire output.
        let usage = unsafe { usage.assume_init() };
        Some(if lifetime {
            usage.ri_lifetime_max_phys_footprint
        } else {
            usage.ri_phys_footprint
        })
    }
}

fn bracket(api: &mut impl Processes, pid: i32, group: i32, lifetime: bool) -> Option<u64> {
    let before = api.identity(pid)?;
    if before.pid != pid as u32 || before.group != group as u32 {
        return None;
    }
    let bytes = api.footprint(pid, lifetime)?;
    let after = api.identity(pid)?;
    (before == after).then_some(bytes)
}

pub(in crate::supervisor) fn lifetime_footprint(pid: i32) -> Option<u64> {
    bracket(&mut Native, pid, pid, true)
}

#[derive(Clone, Copy, Debug, Default)]
struct Aggregate {
    samples: u64,
    incomplete: u64,
    root_max: Option<u64>,
}

impl Aggregate {
    fn sample(
        &mut self,
        api: &mut impl Processes,
        root: i32,
        pids: &mut [i32],
        mut complete: bool,
        limit: Option<u64>,
    ) -> Option<u64> {
        self.samples = self.samples.saturating_add(1);
        pids.sort_unstable();
        let mut previous = 0;
        let mut sum = Some(0_u64);
        for &pid in pids.iter() {
            if pid == 0 || pid == previous {
                continue;
            }
            previous = pid;
            if pid < 0 {
                complete = false;
                continue;
            }
            match bracket(api, pid, root, false) {
                Some(bytes) => {
                    if pid == root {
                        self.root_max = Some(self.root_max.map_or(bytes, |old| old.max(bytes)));
                    }
                    sum = sum.and_then(|sum| sum.checked_add(bytes));
                }
                None => complete = false,
            }
        }
        complete &= sum.is_some();
        if !complete {
            self.incomplete = self.incomplete.saturating_add(1);
            return None;
        }
        sum.filter(|sum| limit.is_some_and(|limit| *sum > limit))
    }
}

#[derive(Debug, Default)]
struct Control {
    pid: Option<i32>,
    stop: bool,
    #[cfg(test)]
    gate: Option<Arc<crate::supervisor::SinkGate>>,
}

#[derive(Debug)]
pub(in crate::supervisor) struct Sampler {
    control: Arc<(Mutex<Control>, Condvar)>,
    aggregate: Arc<Mutex<Aggregate>>,
    worker: Option<JoinHandle<()>>,
    pending: watch::Receiver<Option<u64>>,
    lifetime: Option<u64>,
    final_attempted: bool,
}

impl Sampler {
    /// Create the parked worker before process creation, with its reserved credit.
    pub(in crate::supervisor) fn prepare(
        credit: Credits,
        limit: Option<u64>,
    ) -> Result<Self, NotStarted> {
        let control = Arc::new((Mutex::new(Control::default()), Condvar::new()));
        let aggregate = Arc::new(Mutex::new(Aggregate::default()));
        let (send, pending) = watch::channel(None);
        let worker_control = control.clone();
        let worker_aggregate = aggregate.clone();
        let mut pids = Vec::new();
        pids.try_reserve_exact(PID_CAP)
            .map_err(|_| NotStarted::Worker)?;
        pids.resize(PID_CAP, 0);
        let worker = std::thread::Builder::new()
            .name("cpf-memory".into())
            .spawn(move || {
                let _credit = credit;
                let (lock, wake) = &*worker_control;
                let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                while state.pid.is_none() && !state.stop {
                    state = wake.wait(state).unwrap_or_else(|e| e.into_inner());
                }
                if state.stop {
                    return;
                }
                let pid = state.pid.expect("activated sampler");
                drop(state);
                let mut aggregate = Aggregate::default();
                let mut next = Instant::now();
                loop {
                    // No aggregate/control lock is held across a native read.
                    if lock.lock().unwrap_or_else(|e| e.into_inner()).stop {
                        break;
                    }
                    #[cfg(test)]
                    {
                        let gate = lock.lock().unwrap_or_else(|e| e.into_inner()).gate.clone();
                        if let Some(gate) = gate {
                            gate.wait();
                        }
                    }
                    let (count, complete) = enumerate(pid, &mut pids);
                    let trigger =
                        aggregate.sample(&mut Native, pid, &mut pids[..count], complete, limit);
                    *worker_aggregate.lock().unwrap_or_else(|e| e.into_inner()) = aggregate;
                    if let Some(bytes) = trigger {
                        send.send_if_modified(|pending| {
                            if pending.is_some() {
                                return false;
                            }
                            *pending = Some(bytes);
                            true
                        });
                    }
                    next = next_sample(next, Instant::now());
                    let state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    let (state, _) = wake
                        .wait_timeout_while(
                            state,
                            next.saturating_duration_since(Instant::now()),
                            |state| !state.stop,
                        )
                        .unwrap_or_else(|e| e.into_inner());
                    if state.stop {
                        break;
                    }
                }
            })
            .map_err(|_| NotStarted::Worker)?;
        Ok(Self {
            control,
            aggregate,
            worker: Some(worker),
            pending,
            lifetime: None,
            final_attempted: false,
        })
    }

    #[cfg(test)]
    pub(in crate::supervisor) fn hold_samples(&self, gate: Arc<crate::supervisor::SinkGate>) {
        self.control
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .gate = Some(gate);
    }

    #[cfg(test)]
    pub(in crate::supervisor) fn fail_final_read(&mut self) {
        self.final_attempted = true;
    }

    #[cfg(test)]
    pub(in crate::supervisor) fn snapshot(&self) -> (u64, u64, Option<u64>) {
        let aggregate = *self.aggregate.lock().unwrap_or_else(|e| e.into_inner());
        (aggregate.samples, aggregate.incomplete, aggregate.root_max)
    }

    pub(in crate::supervisor) fn activate(&self, pid: i32) {
        let (lock, wake) = &*self.control;
        lock.lock().unwrap_or_else(|e| e.into_inner()).pid = Some(pid);
        wake.notify_one();
    }

    pub(in crate::supervisor) fn stop(&self) {
        let (lock, wake) = &*self.control;
        lock.lock().unwrap_or_else(|e| e.into_inner()).stop = true;
        wake.notify_one();
    }

    pub(in crate::supervisor) fn observed(&mut self, pid: i32) {
        self.stop();
        if !self.final_attempted {
            self.final_attempted = true;
            self.lifetime = lifetime_footprint(pid);
        }
    }

    pub(in crate::supervisor) fn pending(&self) -> Option<u64> {
        *self.pending.borrow()
    }

    pub(in crate::supervisor) fn receiver(&self) -> watch::Receiver<Option<u64>> {
        self.pending.clone()
    }

    /// Never block an observer, timer or cleanup poller on a native call.
    pub(in crate::supervisor) fn joined(&mut self) -> bool {
        if self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            let _ = self.worker.take().unwrap().join();
        }
        self.worker.is_none()
    }

    pub(in crate::supervisor) fn record(&self, outcome: &mut RootOutcome) {
        let aggregate = *self.aggregate.lock().unwrap_or_else(|e| e.into_inner());
        let Some(metric) = outcome
            .measurements
            .iter_mut()
            .find(|m| m.kind == MetricKind::PeakMemory)
        else {
            return;
        };
        aggregate.record(metric, self.lifetime);
    }
}

impl Aggregate {
    fn record(&self, metric: &mut crate::supervisor::Measurement, lifetime: Option<u64>) {
        metric.sampling = Some(Sampling {
            interval_us: 10_000,
            samples: self.samples,
            incomplete_samples: self.incomplete,
        });
        metric.value = lifetime.or(self.root_max);
        metric.method = if lifetime.is_some() {
            "rusage_lifetime_max_phys_footprint"
        } else {
            "sampled_phys_footprint"
        };
        metric.completeness = if lifetime.is_some() {
            Completeness::Final
        } else {
            Completeness::Partial
        };
        metric.reason = if lifetime.is_some() {
            None
        } else {
            Some(
                if self.root_max.is_some() {
                    "sampled"
                } else {
                    "accounting_failed"
                }
                .into(),
            )
        };
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.stop();
        // All normal owners retain us until joined; even on unwind the worker
        // retains its credit and owns only its buffers, never a signalling right.
        self.joined();
    }
}

fn next_sample(previous: Instant, now: Instant) -> Instant {
    let target = previous + INTERVAL;
    if target <= now {
        now + INTERVAL
    } else {
        target
    }
}

fn enumerate(group: i32, buffer: &mut [i32]) -> (usize, bool) {
    let mut window = 512.min(buffer.len());
    loop {
        let (bytes, errno) = list_pids(group as u32, &mut buffer[..window]);
        let Ok(count) = validate_list(bytes, errno, window) else {
            return (0, false);
        };
        if count < window {
            return (count, true);
        }
        let Some(next) = window.checked_mul(2).filter(|next| *next <= buffer.len()) else {
            return (count, false);
        };
        window = next;
    }
}

/// Some(None) requests accounting; Some(Some(bytes)) also installs a limit.
pub(in crate::supervisor) fn requested(
    spec: &crate::supervisor::ProgramSpec,
) -> Option<Option<u64>> {
    let limit = spec.limits.iter().find_map(|limit| match limit {
        crate::supervisor::LocalLimit::SampledMemory { bytes } => Some(*bytes),
        _ => None,
    });
    (limit.is_some() || spec.measure.contains(&MetricKind::PeakMemory)).then_some(limit)
}

/// Informative live-child probe. It deliberately makes no claim about zombies.
/// The child is always killed and reaped before this function returns.
pub(in crate::supervisor) fn probe() -> (Result<(), String>, Result<(), String>) {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let child = {
        let _creation = super::creation_lock();
        Command::new("/bin/sleep")
            .arg("30")
            .env_clear()
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    let Ok(mut child) = child else {
        return (
            Err("accounting_failed".into()),
            Err("accounting_failed".into()),
        );
    };
    let pid = child.id() as i32;
    let footprint = bracket(&mut Native, pid, pid, false)
        .map(|_| ())
        .ok_or_else(|| {
            match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::ENOSYS | libc::ENOTSUP | libc::EINVAL) => "interface_unavailable",
                _ => "accounting_failed",
            }
            .to_owned()
        });
    let mut buffer = vec![0; PID_CAP];
    let (count, complete) = enumerate(pid, &mut buffer);
    let limit = if complete && buffer[..count].contains(&pid) {
        footprint.clone()
    } else {
        Err("interface_unavailable".into())
    };
    let _ = child.kill();
    let _ = child.wait();
    (footprint, limit)
}

#[cfg(test)]
#[path = "macos_memory_tests.rs"]
mod tests;
