//! RLIMIT_CPU preparation and allocation-free installation.
use crate::supervisor::{
    InstalledLimit, LimitValidation, LocalLimit, NotStarted, OuterRestriction,
};
use std::io;

pub(in crate::supervisor) fn inherited() -> io::Result<libc::rlimit> {
    let mut value = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: writable rlimit; this reads only the current process's limits.
    if unsafe { libc::getrlimit(libc::RLIMIT_CPU, &mut value) } == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(value)
    }
}

pub(in crate::supervisor) fn probe() -> Result<(), String> {
    inherited()
        .map(|_| ())
        .map_err(|_| "accounting_failed".into())
}

pub(in crate::supervisor) fn prepare(seconds: u64) -> Result<InstalledLimit, NotStarted> {
    if !(1..=86_400).contains(&seconds) {
        return Err(NotStarted::InvalidLimit(LimitValidation::OutOfRange));
    }
    let inherited =
        inherited().map_err(|e| NotStarted::Limit(e.raw_os_error().unwrap_or(libc::EIO)))?;
    if inherited.rlim_max != libc::RLIM_INFINITY && inherited.rlim_max < seconds + 1 {
        return Err(NotStarted::Limit(libc::EPERM));
    }
    Ok(InstalledLimit {
        configured: LocalLimit::CpuTime { seconds },
        inherited: Some((inherited.rlim_cur, inherited.rlim_max)),
        normalised: seconds,
        installed: None,
        effective_soft: None,
        effective_hard: None,
        swap: None,
        mechanism: "rlimit_cpu",
        outer: OuterRestriction::None,
    })
}

/// Runs only in pre_exec. Return raw errno for the phase pipe.
pub(super) fn install(seconds: u64, fail: bool) -> Result<(), i32> {
    let requested = libc::rlimit {
        rlim_cur: seconds,
        rlim_max: if fail { 0 } else { seconds + 1 },
    };
    // libc 0.2.191 declares these as extern C calls on Linux and Darwin.
    // Linux glibc/musl implement them as plain prlimit64/getrlimit/setrlimit
    // syscall wrappers; Darwin libSystem uses the getrlimit/setrlimit syscall
    // stubs. They do not allocate, take userspace locks, or invoke callbacks.
    // Both calls are audited here because pre_exec must be async-signal-safe.
    loop {
        // SAFETY: stack-only rlimit; RLIMIT_CPU is supported on these targets.
        if unsafe { libc::setrlimit(libc::RLIMIT_CPU, &requested) } == 0 {
            break;
        }
        let errno = io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO);
        if errno != libc::EINTR {
            return Err(errno);
        }
    }
    let mut actual = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    loop {
        // SAFETY: actual is writable stack storage; no allocation or locks.
        if unsafe { libc::getrlimit(libc::RLIMIT_CPU, &mut actual) } == 0 {
            break;
        }
        let errno = io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO);
        if errno != libc::EINTR {
            return Err(errno);
        }
    }
    if actual.rlim_cur != requested.rlim_cur || actual.rlim_max != requested.rlim_max {
        return Err(libc::EIO);
    }
    Ok(())
}
