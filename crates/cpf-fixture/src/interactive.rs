//! Solutions for real connected CLI tests.
use std::fs;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::time::Duration;

pub(crate) fn run(args: &[String]) -> i32 {
    match solution(args) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("solution fixture: {error}");
            70
        }
    }
}
fn solution(args: &[String]) -> io::Result<()> {
    let mode = args.first().map_or("echo", String::as_str);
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
