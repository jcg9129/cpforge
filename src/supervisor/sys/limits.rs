//! Linux admission sampling and allocation-free child limit installation.
use crate::supervisor::{
    InstalledLimit, LimitValidation, LocalLimit, NotStarted, OuterRestriction,
};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::Command;

fn inherited() -> io::Result<libc::rlimit> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: limit is a writable rlimit and RLIMIT_AS is supported on Linux.
    if unsafe { libc::getrlimit(libc::RLIMIT_AS, &mut limit) } == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(limit)
    }
}

pub(in crate::supervisor) fn prepare_limits(
    limits: &[LocalLimit],
) -> Result<Vec<InstalledLimit>, NotStarted> {
    use LimitValidation::{Duplicate, Zero};
    let mut bytes = None;
    let mut cgroup = None;
    let mut pids = None;
    let mut cpu = None;
    for limit in limits {
        match *limit {
            LocalLimit::JobCommit { .. } | LocalLimit::SampledMemory { .. } => {
                return Err(NotStarted::UnsupportedLimit);
            }
            LocalLimit::CpuTime { seconds } => {
                if cpu.replace(seconds).is_some() {
                    return Err(NotStarted::InvalidLimit(Duplicate));
                }
            }
            LocalLimit::CgroupPids { tasks } => {
                if pids.replace(tasks).is_some() {
                    return Err(NotStarted::InvalidLimit(Duplicate));
                }
            }
            LocalLimit::CgroupMemory { bytes: value } => {
                if cgroup.replace(value).is_some() {
                    return Err(NotStarted::InvalidLimit(Duplicate));
                }
            }
            LocalLimit::AddressSpace { bytes: value } => {
                if bytes.replace(value).is_some() {
                    return Err(NotStarted::InvalidLimit(Duplicate));
                }
            }
        }
    }
    let mut result = Vec::with_capacity(4);
    if bytes == Some(0) || cgroup == Some(0) {
        return Err(NotStarted::InvalidLimit(Zero));
    }
    if let Some(tasks) = pids {
        if !(1..=4_194_304).contains(&tasks) {
            return Err(NotStarted::InvalidLimit(LimitValidation::OutOfRange));
        }
        result.push(InstalledLimit {
            configured: LocalLimit::CgroupPids { tasks },
            inherited: None,
            normalised: tasks,
            installed: None,
            effective_soft: None,
            effective_hard: None,
            swap: None,
            mechanism: "cgroup_pids_max",
            outer: OuterRestriction::Unknown,
        });
    }
    if let Some(seconds) = cpu {
        result.push(super::cpu::prepare(seconds)?);
    }
    // SAFETY: sysconf has no pointer arguments and does not mutate limits.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let page = u64::try_from(page)
        .ok()
        .filter(|page| *page > 0)
        .ok_or_else(|| NotStarted::Setup(io::Error::other("invalid page size")))?;
    if let Some(bytes) = cgroup {
        result.push(InstalledLimit {
            configured: LocalLimit::CgroupMemory { bytes },
            inherited: None,
            effective_soft: None,
            effective_hard: None,
            normalised: crate::supervisor::normalise_limit(bytes, page, u64::MAX)
                .map_err(NotStarted::InvalidLimit)?,
            installed: None,
            swap: None,
            mechanism: "cgroup_memory_max",
            outer: OuterRestriction::Unknown,
        });
    }
    let Some(bytes) = bytes else {
        return Ok(result);
    };
    let normalised = crate::supervisor::normalise_limit(bytes, page, libc::RLIM_INFINITY)
        .map_err(NotStarted::InvalidLimit)?;
    let inherited =
        inherited().map_err(|error| NotStarted::Limit(error.raw_os_error().unwrap_or(0)))?;
    result.push(InstalledLimit {
        swap: None,
        configured: LocalLimit::AddressSpace { bytes },
        inherited: Some((inherited.rlim_cur, inherited.rlim_max)),
        effective_soft: None,
        effective_hard: None,
        normalised,
        installed: Some(normalised.min(inherited.rlim_max)),
        mechanism: "setrlimit RLIMIT_AS",
        outer: OuterRestriction::None,
    });
    Ok(result)
}

const LIMIT_PHASE: u8 = 1;
const PLACEMENT_PHASE: u8 = 2;

#[derive(Debug)]
pub(super) struct PhasePipe {
    read: OwnedFd,
    // Keep the write descriptor alive through spawn; the closure borrows its
    // raw number. CLOEXEC closes the child's copy after successful exec.
    _write: OwnedFd,
}

impl PhasePipe {
    pub(super) fn read_failure(&self) -> Option<i32> {
        let mut record = [0_u8; 5];
        loop {
            // SAFETY: we own the nonblocking read end and record is writable.
            let count = unsafe {
                libc::read(
                    self.read.as_raw_fd(),
                    record.as_mut_ptr().cast(),
                    record.len(),
                )
            };
            if count == record.len() as isize && matches!(record[0], LIMIT_PHASE | PLACEMENT_PHASE)
            {
                return Some(i32::from_ne_bytes(record[1..].try_into().unwrap()));
            }
            if count != -1 || io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
                return None;
            }
        }
    }
}

pub(super) fn install_on_spawn(
    command: &mut Command,
    limits: &[InstalledLimit],
    fail: bool,
    placement: Option<i32>,
    placement_error: Option<i32>,
) -> io::Result<Option<PhasePipe>> {
    let limit = limits
        .iter()
        .find(|limit| matches!(limit.configured, LocalLimit::AddressSpace { .. }))
        .map(|limit| {
            let value = limit.installed.expect("admission prepared limit");
            if fail {
                libc::rlimit {
                    rlim_cur: 1,
                    rlim_max: 0,
                }
            } else {
                libc::rlimit {
                    rlim_cur: value,
                    rlim_max: value,
                }
            }
        });
    let cpu = limits.iter().find_map(|limit| match limit.configured {
        LocalLimit::CpuTime { seconds } => Some(seconds),
        _ => None,
    });
    if limit.is_none() && cpu.is_none() && placement.is_none() {
        return Ok(None);
    }
    let mut fds = [-1; 2];
    // SAFETY: fds is writable for both returned descriptors. Both are CLOEXEC;
    // nonblocking read ensures a spawn error can never hang the parent.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    let pipe = PhasePipe {
        // SAFETY: successful pipe2 returned two uniquely owned descriptors.
        read: unsafe { OwnedFd::from_raw_fd(fds[0]) },
        // SAFETY: the second descriptor is distinct and uniquely owned.
        _write: unsafe { OwnedFd::from_raw_fd(fds[1]) },
    };
    let write = pipe._write.as_raw_fd();
    // SAFETY: all data and descriptors are prepared before fork. The closure
    // calls only setrlimit, errno access and write, with stack-only records and
    // io::Error's allocation-free raw OS error representation. It takes no locks.
    unsafe {
        command.pre_exec(move || {
            let failure = if let Some(fd) = placement {
                loop {
                    // A zero hook models a short write, with EIO and no user code.
                    let count = if placement_error.is_some() {
                        0
                    } else {
                        libc::write(fd, b"0".as_ptr().cast(), 1)
                    };
                    if count == 1 {
                        break None;
                    }
                    let errno = if count >= 0 {
                        placement_error.filter(|e| *e != 0).unwrap_or(libc::EIO)
                    } else {
                        io::Error::last_os_error()
                            .raw_os_error()
                            .unwrap_or(libc::EIO)
                    };
                    if count < 0 && errno == libc::EINTR {
                        continue;
                    }
                    break Some((PLACEMENT_PHASE, errno));
                }
            } else {
                None
            };
            let failure = failure.or_else(|| {
                let limit = limit.as_ref()?;
                loop {
                    if libc::setrlimit(libc::RLIMIT_AS, limit) == 0 {
                        return None;
                    }
                    let errno = io::Error::last_os_error()
                        .raw_os_error()
                        .unwrap_or(libc::EINVAL);
                    if errno != libc::EINTR {
                        return Some((LIMIT_PHASE, errno));
                    }
                }
            });
            let failure = failure.or_else(|| {
                cpu.and_then(|seconds| super::cpu::install(seconds, fail).err())
                    .map(|errno| (LIMIT_PHASE, errno))
            });
            let Some((phase, errno)) = failure else {
                return Ok(());
            };
            let mut record = [phase, 0, 0, 0, 0];
            record[1..].copy_from_slice(&errno.to_ne_bytes());
            loop {
                if libc::write(write, record.as_ptr().cast(), record.len()) != -1
                    || io::Error::last_os_error().raw_os_error() != Some(libc::EINTR)
                {
                    break;
                }
            }
            Err(io::Error::from_raw_os_error(errno))
        });
    }

    Ok(Some(pipe))
}

type Probe = Result<(), String>;

pub(in crate::supervisor) fn probe_capabilities() -> (Probe, Probe, Probe, Probe) {
    // SAFETY: rusage is initialized by getrusage and remains local to this call.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: usage is writable and RUSAGE_SELF does not consume child status.
    let accounting = if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error().to_string())
    };
    let address_space = inherited().map(|_| ()).map_err(|e| e.to_string());
    // SAFETY: getpid and pidfd_open take no pointers, and consume no child state.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, libc::getpid(), 0) };
    if fd == -1 {
        let error = io::Error::last_os_error().to_string();
        return (accounting, address_space, Err(error.clone()), Err(error));
    }
    // SAFETY: pidfd_open returned a uniquely owned CLOEXEC descriptor.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    let procfs = super::CleanupScan::new(std::path::Path::new("/proc"), Some(fd.as_raw_fd()))
        .map(|_| ())
        .map_err(|reason| format!("{reason:?}"));
    (accounting, address_space, Ok(()), procfs)
}
