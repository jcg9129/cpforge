//! Informative CPU snapshots for persistent case deltas. The caller owns an
//! unreaped root, so its numeric identity cannot be reused during the read.

#[cfg(target_os = "linux")]
pub(in crate::supervisor) fn cpu_us(pid: i32) -> Option<u64> {
    let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    // SAFETY: sysconf reads a process-independent clock frequency, no pointers.
    let ticks = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok()?;
    linux_cpu_us(&stat, ticks)
}

#[cfg(target_os = "linux")]
fn linux_cpu_us(stat: &[u8], ticks: u64) -> Option<u64> {
    // comm can contain spaces, newlines and parentheses; the last ')' ends it.
    let end = stat.iter().rposition(|b| *b == b')')?;
    let fields = std::str::from_utf8(stat.get(end + 1..)?).ok()?;
    let mut fields = fields.split_ascii_whitespace().skip(11);
    // Fields 14..17: root user/system and waited-child user/system ticks.
    let mut total = 0_u64;
    for _ in 0..4 {
        total = total.checked_add(fields.next()?.parse::<u64>().ok()?)?;
    }
    u64::try_from(
        u128::from(total)
            .checked_mul(1_000_000)?
            .checked_div(u128::from(ticks))?,
    )
    .ok()
}

#[cfg(target_os = "macos")]
pub(in crate::supervisor) fn cpu_us(pid: i32) -> Option<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v4>::uninit();
    // SAFETY: libproc initializes the V4 buffer on success and retains no
    // pointer. Root ownership protects pid from reuse until waited accounting.
    let result =
        unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, usage.as_mut_ptr().cast()) };
    if result != 0 {
        return None;
    }
    // SAFETY: a zero return initialized all V4 fields.
    let usage = unsafe { usage.assume_init() };
    usage
        .ri_user_time
        .checked_add(usage.ri_system_time)?
        .checked_add(usage.ri_child_user_time)?
        .checked_add(usage.ri_child_system_time)?
        .checked_div(1000)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn snapshots_parse_comm_and_sum_root_and_waited_child_ticks() {
        let stat = b"123 (spaces ) and\nparens) S 1 2 3 4 5 6 7 8 9 10 101 202 303 404 999";
        assert_eq!(linux_cpu_us(stat, 100), Some(10_100_000));
        assert_eq!(linux_cpu_us(stat, 0), None);
        assert_eq!(linux_cpu_us(b"123 (bad) S", 100), None);
        assert_eq!(linux_cpu_us(b"no comm", 100), None);
    }

    #[test]
    fn invalid_or_overflowing_counters_are_unavailable() {
        for values in ["1 2 -3 4", "1 2 x 4", "18446744073709551615 1 0 0"] {
            let stat = format!("1 (x) S 1 2 3 4 5 6 7 8 9 10 {values}");
            assert_eq!(linux_cpu_us(stat.as_bytes(), 100), None);
        }
    }
}
