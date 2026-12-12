//! Small deterministic resource-limit workloads, run as separate processes.
use std::io;
use std::time::Duration;

fn cpu_us() -> io::Result<u64> {
    // SAFETY: getrusage writes the local initialized record.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(
        (usage.ru_utime.tv_sec as u64 + usage.ru_stime.tv_sec as u64) * 1_000_000
            + usage.ru_utime.tv_usec as u64
            + usage.ru_stime.tv_usec as u64,
    )
}
fn burn(until: Option<u64>) -> io::Result<()> {
    let start = cpu_us()?;
    loop {
        for value in 0..10_000 {
            std::hint::black_box(value);
        }
        if until.is_some_and(|us| cpu_us().is_ok_and(|now| now - start >= us)) {
            return Ok(());
        }
    }
}
fn work(mode: &str) -> io::Result<()> {
    match mode {
        "probe-soft" | "probe-hard" => {
            let value = libc::rlimit {
                rlim_cur: 1,
                rlim_max: 2,
            };
            // SAFETY: this standalone fixture changes only its own CPU allowance.
            if unsafe { libc::setrlimit(libc::RLIMIT_CPU, &value) } != 0 {
                return Err(io::Error::last_os_error());
            }
            work(if mode == "probe-soft" { "soft" } else { "hard" })
        }
        "soft" => burn(None),
        "threads-cpu" => {
            let worker = std::thread::spawn(|| burn(None));
            let result = burn(None);
            worker
                .join()
                .map_err(|_| io::Error::other("CPU worker panic"))??;
            result
        }
        "hard" => {
            // SAFETY: set an ignored disposition in this standalone process.
            if unsafe { libc::signal(libc::SIGXCPU, libc::SIG_IGN) } == libc::SIG_ERR {
                return Err(io::Error::last_os_error());
            }
            burn(None)
        }
        "self-signal" => {
            // SAFETY: raise targets this process, below its configured CPU limit.
            unsafe {
                libc::raise(libc::SIGXCPU);
            }
            Err(io::Error::other("SIGXCPU unexpectedly returned"))
        }
        "slice" => burn(Some(650_000)),
        "children" => {
            for _ in 0..2 {
                let status = std::process::Command::new(std::env::current_exe()?)
                    .args(["limits", "slice"])
                    .status()?;
                if !status.success() {
                    return Err(io::Error::other("child did not receive its own allowance"));
                }
            }
            Ok(())
        }
        "unwaited" => {
            for _ in 0..2 {
                // SAFETY: the fixture is single-threaded at fork. Children
                // only sample/burn their own CPU and pause until containment
                // cleanup; the root intentionally does not wait for them.
                match unsafe { libc::fork() } {
                    -1 => return Err(io::Error::last_os_error()),
                    0 => {
                        let _ = burn(Some(650_000));
                        loop {
                            unsafe {
                                libc::pause();
                            }
                        }
                    }
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_secs(2));
            work("self-signal")
        }
        "forks" => {
            let mut children = Vec::new();
            let error = loop {
                // SAFETY: this mode is single-threaded. Children call only pause
                // and _exit; parent retains every PID until consuming its wait.
                let pid = unsafe { libc::fork() };
                if pid == 0 {
                    loop {
                        unsafe {
                            libc::pause();
                        }
                    }
                }
                if pid < 0 {
                    break io::Error::last_os_error();
                }
                children.push(pid);
                if children.len() == 32 {
                    break io::Error::other("pids limit was not installed");
                }
            };
            for pid in children {
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                    libc::waitpid(pid, std::ptr::null_mut(), 0);
                }
            }
            if error.raw_os_error() != Some(libc::EAGAIN) {
                return Err(error);
            }
            Ok(())
        }
        "threads" => {
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let mut threads = Vec::new();
            let error = loop {
                let flag = stop.clone();
                match std::thread::Builder::new().spawn(move || {
                    while !flag.load(std::sync::atomic::Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }) {
                    Ok(thread) => threads.push(thread),
                    Err(error) => break error,
                }
                if threads.len() == 32 {
                    break io::Error::other("pids limit did not count threads");
                }
            };
            stop.store(true, std::sync::atomic::Ordering::Release);
            for thread in threads {
                thread
                    .join()
                    .map_err(|_| io::Error::other("thread panic"))?;
            }
            if error.raw_os_error() != Some(libc::EAGAIN) {
                return Err(error);
            }
            Ok(())
        }
        _ => Err(io::Error::other("unknown limit workload")),
    }
}
pub(crate) fn run(args: &[String]) -> i32 {
    match args
        .first()
        .ok_or_else(|| io::Error::other("missing limit workload"))
        .and_then(|mode| work(mode))
    {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("limit fixture: {error}");
            70
        }
    }
}
