//! Connected judge fixtures; profile arguments are checked as received.
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

pub(crate) fn run(args: &[String]) -> i32 {
    match judge(args) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("judge fixture: {error}");
            70
        }
    }
}
fn judge(args: &[String]) -> io::Result<i32> {
    fs::write("argv.txt", format!("{args:?}"))?;
    let argv_seed = args.get(1).is_some_and(|s| {
        matches!(s.as_str(), "seed-argv" | "seed-odd-argv" | "wa-argv")
            || (s == "persistent" && args.len() == 8)
    });
    if argv_seed {
        let seed = args
            .last()
            .ok_or_else(|| io::Error::other("argv seed missing"))?;
        seed.parse::<u64>().map_err(io::Error::other)?;
        fs::write("seed.txt", seed)?;
    }
    let args = if argv_seed {
        &args[..args.len() - 1]
    } else {
        args
    };
    fs::write(
        "environment.txt",
        format!("{:?}", std::env::vars_os().collect::<Vec<_>>()),
    )?;
    if let Ok(seed) = std::env::var("CPF_SEED_INTERACTOR") {
        fs::write("received-seed.txt", seed)?;
    }
    // A simple validator receives only its private input path, including when
    // its outcome is invalid. Step scripts parse every argument as a command.
    if args.first().is_some_and(|s| s == "validator") {
        if args.len() != 3 {
            return Err(io::Error::other("validator profile arguments"));
        }
        let input = Path::new(&args[2]);
        if !input.is_absolute()
            || input.file_name() != Some(std::ffi::OsStr::new("input"))
            || fs::read(input)? != b"input\n"
        {
            return Err(io::Error::other("private validator input"));
        }
        return match args[1].as_str() {
            "accepted" => Ok(0),
            "invalid" => Ok(1),
            "hold" => {
                std::thread::sleep(std::time::Duration::from_secs(30));
                Ok(0)
            }
            _ => Err(io::Error::other("validator scenario")),
        };
    }
    let simple = args.first().is_some_and(|s| s == "simple");
    if args.len() != if simple { 5 } else { 7 } || (!simple && args[6] != "-appes") {
        return Err(io::Error::other("profile arguments"));
    }
    let role = &args[0];
    let persistent = args[1] == "persistent";
    let case_input = persistent
        .then(|| fs::read_to_string(&args[2]))
        .transpose()?;
    let mut case_lines = case_input.as_deref().unwrap_or("").lines();
    let scenario = if persistent {
        case_lines.next().unwrap_or("accepted").to_owned()
    } else {
        args[1].clone()
    };
    let completion_marker = case_lines.next();
    eprintln!("judge fixture: {role} {scenario}");
    let input = Path::new(&args[2]);
    let output = Path::new(&args[3]);
    let answer = Path::new(&args[4]);
    if (!persistent && fs::read(input)? != b"input\n") || fs::read(answer)? != b"answer\n" {
        return Err(io::Error::other("private input or answer"));
    }
    let interactor = role == "interactor";
    if interactor {
        if fs::metadata(output)?.len() != 0
            || output.file_name() != Some(std::ffi::OsStr::new("tout"))
        {
            return Err(io::Error::other("tout must start empty"));
        }
        if scenario == "hold-before-dialogue" {
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
        // Exchange bytes with a real solution before producing judge evidence.
        if scenario != "immediate" {
            io::stdout().write_all(b"hello\n")?;
            io::stdout().flush()?;
            let mut response = [0; 6];
            if let Err(error) = io::stdin().read_exact(&mut response) {
                if scenario == "eof-wa" && error.kind() == io::ErrorKind::UnexpectedEof {
                    fs::write(&args[5], "<result outcome='wrong-answer'/>")?;
                    return Ok(1);
                }
                return Err(error);
            }
            if response != *b"hello\n" {
                return Err(io::Error::other("dialogue"));
            }
            if matches!(scenario.as_str(), "chatty" | "chatty-wa") {
                let mut bytes = [b'x'; 4096];
                if scenario == "chatty" {
                    bytes[4095] = b'\n';
                }
                for _ in 0..512 {
                    io::stdout().write_all(&bytes)?;
                    io::stdout().flush()?;
                    let mut response = [0; 4096];
                    io::stdin().read_exact(&mut response)?;
                    if response != bytes {
                        return Err(io::Error::other("chatty dialogue"));
                    }
                }
            }
        }
        fs::write(output, b"session-output\n")?;
        match scenario.as_str() {
            "deleted" => fs::remove_file(output)?,
            "large" | "overflow" => fs::OpenOptions::new().write(true).open(output)?.set_len(
                if scenario == "overflow" {
                    64 * 1024 * 1024 + 1
                } else {
                    1024 * 1024
                },
            )?,
            #[cfg(unix)]
            "symlink" => {
                fs::remove_file(output)?;
                std::os::unix::fs::symlink(input, output)?;
            }
            #[cfg(unix)]
            "unreadable" => {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(output, fs::Permissions::from_mode(0o000))?;
            }
            "signal" => {
                #[cfg(unix)]
                crate::platform::signal("KILL")?;
                return Ok(70);
            }
            "hold" => {
                std::thread::sleep(std::time::Duration::from_secs(30));
            }
            _ => {}
        }
    } else {
        if output.file_name() != Some(std::ffi::OsStr::new("output")) || !output.is_absolute() {
            return Err(io::Error::other("checker output position"));
        }
        let bytes = fs::read(output)?;
        if bytes != b"session-output\n"
            && !(bytes.len() == 1024 * 1024 && bytes.starts_with(b"session-output\n"))
        {
            return Err(io::Error::other("checker did not receive tout"));
        }
        // Changing the checker's private copy must not change extracted tout.
        fs::write(output, b"checker changed its copy")?;
        if scenario == "hold" {
            std::thread::sleep(std::time::Duration::from_secs(30));
        }
    }
    let rejects = if matches!(scenario.as_str(), "seed-odd-env" | "seed-odd-argv") {
        let seed = if argv_seed {
            fs::read_to_string("seed.txt")?
        } else {
            std::env::var("CPF_SEED_INTERACTOR").map_err(io::Error::other)?
        };
        seed.parse::<u64>().map_err(io::Error::other)? % 2 == 1
    } else if let Some(path) = scenario.strip_prefix("marker:") {
        fs::read_to_string(path)? == "A"
    } else {
        false
    };
    let (outcome, code) = if rejects {
        ("wrong-answer", 1)
    } else {
        match scenario.as_str() {
            "wa" | "wa-argv" | "chatty-wa" => ("wrong-answer", 1),
            "pe" => ("presentation-error", 2),
            "fail" => ("fail", 3),
            "points" => ("points", 7),
            "disagreement" => ("wrong-answer", 0),
            "unsupported" => ("accepted", 42),
            _ => ("accepted", 0),
        }
    };
    if !simple {
        if scenario == "missing-report" {
            return Ok(code);
        }
        let report = if scenario == "malformed" {
            "<result".into()
        } else if outcome == "points" {
            "<result outcome='points' points='0.5'/>".into()
        } else {
            format!("<result outcome='{outcome}'/>")
        };
        fs::write(&args[5], report)?;
    }
    if let Some(marker) = completion_marker {
        fs::write(marker, "interactor report written")?;
    }
    Ok(code)
}
