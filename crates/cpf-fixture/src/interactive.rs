//! Solutions for real connected CLI tests.
use std::fs;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::time::Duration;

pub(crate) fn run(args: &[String]) -> i32 {
    match solution(args) {
        Ok(())
            if args
                .first()
                .is_some_and(|s| s == "persistent-final-nonzero") =>
        {
            9
        }
        Ok(()) => 0,
        Err(error) => {
            eprintln!("solution fixture: {error}");
            70
        }
    }
}
fn solution(args: &[String]) -> io::Result<()> {
    let mode = args.first().map_or("echo", String::as_str);
    #[cfg(unix)]
    if matches!(mode, "cancel-parent-int" | "cancel-parent-term") {
        let signal = if mode == "cancel-parent-int" {
            libc::SIGINT
        } else {
            libc::SIGTERM
        };
        // Send from the running solution, without scheduling the test driver
        // between a readiness marker and the signal. The parent installed its
        // listener before starting any declared solution (E §8.2).
        // SAFETY: getppid has no preconditions. Reject a reparented fixture.
        let parent = unsafe { libc::getppid() };
        if parent <= 1 {
            return Err(io::Error::other("solution fixture lost its parent"));
        }
        // SAFETY: a positive pid targets only the supervising parent process.
        if unsafe { libc::kill(parent, signal) } != 0 {
            return Err(io::Error::last_os_error());
        }
        std::thread::sleep(Duration::from_secs(30));
        return Ok(());
    }
    fs::write(
        "argv.txt",
        format!("{:?}", std::env::args_os().collect::<Vec<_>>()),
    )?;
    let mut environment: Vec<_> = std::env::vars_os().collect();
    environment.sort();
    fs::write("environment.txt", format!("{environment:?}"))?;
    fs::write(
        "terminals.txt",
        format!(
            "{:?}",
            [
                io::stdin().is_terminal(),
                io::stdout().is_terminal(),
                io::stderr().is_terminal()
            ]
        ),
    )?;
    if let Ok(seed) = std::env::var("CPF_SEED_SOLUTION") {
        fs::write("received-seed.txt", seed)?;
    }
    #[cfg(unix)]
    {
        let mut kinds = Vec::new();
        for descriptor in [0, 1] {
            let mut status = std::mem::MaybeUninit::<libc::stat>::uninit();
            // SAFETY: the kernel initializes a valid stat on success.
            if unsafe { libc::fstat(descriptor, status.as_mut_ptr()) } != 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: fstat succeeded.
            let status = unsafe { status.assume_init() };
            kinds.push(status.st_mode & libc::S_IFMT == libc::S_IFIFO);
        }
        fs::write("descriptors.txt", format!("{kinds:?}"))?;
    }
    match mode {
        "pwd" => {
            let pwd = std::env::var_os("PWD").unwrap_or_else(|| "<unset>".into());
            io::stdout().write_all(pwd.as_encoded_bytes())?;
            io::stdout().write_all(b"\n")?;
        }
        "persistent"
        | "persistent-extra"
        | "persistent-crash-between"
        | "persistent-final-nonzero"
        | "persistent-crash-validator"
        | "persistent-cancel" => {
            let mut input = io::stdin().lock();
            let mut line = Vec::new();
            let mut position = 0;
            loop {
                line.clear();
                if input.read_until(b'\n', &mut line)? == 0 {
                    break;
                }
                position += 1;
                eprintln!("persistent pid={} case={position}", std::process::id());
                io::stdout().write_all(&line)?;
                io::stdout().flush()?;
                #[cfg(unix)]
                if mode == "persistent-cancel" && position == 2 {
                    // SAFETY: target the supervising parent, as in cancel-parent-int.
                    let parent = unsafe { libc::getppid() };
                    if parent <= 1 || unsafe { libc::kill(parent, libc::SIGINT) } != 0 {
                        return Err(io::Error::other("persistent cancellation failed"));
                    }
                    std::thread::sleep(Duration::from_secs(30));
                }
                if mode == "persistent" && position == 2 {
                    if let Some(marker) = args.get(1) {
                        // Seeing I2's bytes proves the relay committed its
                        // admission, unlike a marker written during spawn.
                        fs::write(marker, "second case admitted")?;
                    }
                }
                if position == 1
                    && matches!(
                        mode,
                        "persistent-extra"
                            | "persistent-crash-between"
                            | "persistent-crash-validator"
                    )
                {
                    // The marker is I's APPES report, written after it read
                    // the reply. A sleep alone could let buffered stdin
                    // prefetch the extra bytes before that read on a slow CI.
                    let marker = args
                        .get(1)
                        .ok_or_else(|| io::Error::other("boundary marker missing"))?;
                    let deadline = std::time::Instant::now() + Duration::from_secs(10);
                    while !std::path::Path::new(marker).exists() {
                        if std::time::Instant::now() >= deadline {
                            return Err(io::Error::other("boundary marker timed out"));
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
                if position == 1 && mode == "persistent-extra" {
                    io::stdout().write_all(b"tail")?;
                    io::stdout().flush()?;
                }
                if position == 1
                    && matches!(
                        mode,
                        "persistent-crash-between" | "persistent-crash-validator"
                    )
                {
                    return Err(io::Error::other("persistent boundary failure"));
                }
            }
        }
        "hold" => std::thread::sleep(Duration::from_secs(30)),
        "exchange-exit" | "exchange-hold" | "sigpipe" => {
            let mut bytes = [0; 6];
            io::stdin().read_exact(&mut bytes)?;
            io::stdout().write_all(&bytes)?;
            io::stdout().flush()?;
            if mode == "exchange-hold" {
                std::thread::sleep(Duration::from_secs(30));
            }
            if mode == "sigpipe" {
                std::thread::sleep(Duration::from_millis(300));
                #[cfg(unix)]
                crate::platform::default_sigpipe()?;
                loop {
                    io::stdout().write_all(&[b'x'; 4096])?;
                    io::stdout().flush()?;
                }
            }
        }
        "guess" => {
            let mut input = io::stdin().lock();
            let (mut low, mut high) = (1, 100);
            loop {
                let guess = (low + high) / 2;
                writeln!(io::stdout(), "{guess}")?;
                io::stdout().flush()?;
                let mut response = String::new();
                input.read_line(&mut response)?;
                match response.trim() {
                    "<" => high = guess - 1,
                    ">" => low = guess + 1,
                    "=" => break,
                    _ => return Err(io::Error::other("guess response")),
                }
            }
        }
        _ => {
            io::copy(&mut io::stdin(), &mut io::stdout())?;
        }
    }
    Ok(())
}
