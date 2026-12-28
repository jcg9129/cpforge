//! All native process/pipe operations and unsafe code belong under this private
//! module. Tokio owns reactor registration and overlapped-operation lifetimes.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub(super) use unix::{Reader, Writer, into_stdio, pipe, read, reset_sigchld};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use windows::{Reader, Writer, into_stdio, into_stdio_for_tests, pipe, read};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(super) use linux::{
    CleanupScan, Observer, PreparedSpawn, cleanup_scan, exit_check, init_process, kill_group,
    kill_root, observe, observe_status, observer, prepare_spawn, reap, spawn,
};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) use unix::clone_writer;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) use unix::direct_pipe;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) use unix::{InputEnd, console_write, input_pipe};
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(in crate::supervisor) use unix::{drain_retained_input, retained_input_pipe};

mod capture_file;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(in crate::supervisor) mod session_usage;
pub(super) use capture_file::CaptureFile;

#[cfg(target_os = "linux")]
pub(in crate::supervisor) mod cgroup;

#[cfg(target_os = "linux")]
mod limits;

#[cfg(target_os = "linux")]
pub(in crate::supervisor) mod cpu;
#[cfg(target_os = "linux")]
pub(super) use limits::{prepare_limits, probe_capabilities};

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod transcript_file;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) use transcript_file::TranscriptFiles;

#[cfg(all(target_os = "linux", debug_assertions))]
pub(super) use unix::resize_pipe;

#[cfg(target_os = "macos")]
pub(in crate::supervisor) mod macos;

#[cfg(any(target_os = "linux", target_os = "macos"))]
/// Root plus waited descendants: max RSS in bytes, summed CPU durations.
#[derive(Clone, Copy, Debug)]
pub(in crate::supervisor) struct RawRusage {
    pub maxrss_bytes: u64,
    pub cpu_us: Option<u64>,
}

#[cfg(all(
    feature = "storage-test-hooks",
    any(target_os = "linux", target_os = "macos")
))]
mod creation_pause;
#[cfg(all(
    feature = "storage-test-hooks",
    any(target_os = "linux", target_os = "macos")
))]
pub(in crate::supervisor) use creation_pause::CreationPause;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) mod file_io;

// A process-free filesystem adapter; production Windows still refuses io.
#[cfg(all(test, feature = "storage-test-hooks", windows))]
#[path = "file_io_stub.rs"]
pub(crate) mod file_io;

#[cfg(windows)]
mod clipboard_windows;
#[cfg(windows)]
pub(crate) use clipboard_windows::copy_text;

#[cfg(test)]
mod process_sample;
#[cfg(test)]
pub(crate) use process_sample::{ProcessSample, process_sample, thread_report};

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn checked_cpu_us(user: libc::timeval, system: libc::timeval) -> Option<u64> {
    let convert = |time: libc::timeval| {
        let sec = u128::try_from(time.tv_sec).ok()?;
        let us = u128::try_from(time.tv_usec)
            .ok()
            .filter(|us| *us < 1_000_000)?;
        sec.checked_mul(1_000_000)?.checked_add(us)
    };
    u64::try_from(convert(user)?.checked_add(convert(system)?)?).ok()
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod accounting_tests {
    #[test]
    fn cpu_conversion_checks_both_timevals_and_the_sum() {
        let time = |tv_sec, tv_usec| libc::timeval { tv_sec, tv_usec };
        assert_eq!(
            super::checked_cpu_us(time(1, 999_999), time(2, 1)),
            Some(4_000_000)
        );
        for invalid in [
            time(-1, 0),
            time(0, -1),
            time(0, 1_000_000),
            time(i64::MAX, 0),
        ] {
            assert_eq!(super::checked_cpu_us(invalid, time(0, 0)), None);
            assert_eq!(super::checked_cpu_us(time(0, 0), invalid), None);
        }
        // Each operand fits u64 on its own, but their checked sum does not.
        let large = time(10_000_000_000_000, 0);
        assert!(super::checked_cpu_us(large, time(0, 0)).is_some());
        assert_eq!(super::checked_cpu_us(large, large), None);
    }
}
