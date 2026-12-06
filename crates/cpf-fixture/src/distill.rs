//! Deterministic submission tool; ordinary invocations use only their inputs.
use std::fs;
use std::io::{self, Write};
use std::path::Path;

pub(crate) fn run(args: &[String]) -> i32 {
    if args == ["--version"] {
        let bytes = match std::env::var("CPF_DISTILL_PROBE").as_deref() {
            Ok("empty") => Vec::new(),
            Ok("long") => vec![b'x'; 300],
            Ok("invalid") => vec![0xff, b'\n'],
            Ok("exit") => return 1,
            _ => std::env::var("CPF_DISTILL_VERSION")
                .unwrap_or_else(|_| "distill 1.4.2\n".into())
                .into_bytes(),
        };
        return if io::stdout().write_all(&bytes).is_ok() {
            0
        } else {
            70
        };
    }
    if args.len() < 3 || args[0] != "-o" {
        return 64;
    }
    if std::env::var("CPF_DISTILL_MODE").as_deref() == Ok("exit") {
        return 2;
    }
    if std::env::var("CPF_DISTILL_MODE").as_deref() == Ok("sleep") {
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
    match artifact(Path::new(&args[1]), &args[2..]) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("distill: {error}");
            2
        }
    }
}

fn artifact(output: &Path, inputs: &[String]) -> io::Result<()> {
    let parent = output
        .parent()
        .ok_or_else(|| io::Error::other("output parent"))?;
    match std::env::var("CPF_DISTILL_MODE").as_deref() {
        Ok("empty") => return Ok(()),
        Ok("remove_out") => {
            fs::remove_dir(parent)?;
            return Err(io::Error::other("output directory removed"));
        }
        #[cfg(target_os = "linux")]
        Ok("badbytes") => {
            use std::os::unix::ffi::OsStrExt;
            return fs::write(parent.join(std::ffi::OsStr::from_bytes(b"a\xff")), "x");
        }
        Ok("renamed") => return fs::write(parent.join("sol.cpp"), "int main() {}\n"),
        Ok("many") => {
            for index in 0..257 {
                fs::write(parent.join(format!("f{index:03}")), "x")?;
            }
            return Ok(());
        }
        Ok("badname") => return fs::write(parent.join("a\u{1}"), "x"),
        #[cfg(unix)]
        Ok("link") => return std::os::unix::fs::symlink(&inputs[0], output),
        _ => {}
    }
    let inline = std::env::var("CPF_DISTILL_MODE").as_deref() != Ok("leaky");
    let mut bytes = Vec::new();
    for input in inputs {
        bytes.extend(source(Path::new(input), inline, 0)?);
    }
    fs::write(output, bytes)
}

fn source(path: &Path, inline: bool, depth: usize) -> io::Result<Vec<u8>> {
    if depth > 32 {
        return Err(io::Error::other("include depth"));
    }
    let bytes = fs::read(path)?;
    if !inline {
        return Ok(bytes);
    }
    let text = std::str::from_utf8(&bytes).map_err(io::Error::other)?;
    let mut out = Vec::new();
    for line in text.split_inclusive('\n') {
        if let Some(name) = line
            .trim()
            .strip_prefix("#include \"")
            .and_then(|s| s.strip_suffix('"'))
        {
            let included = Path::new(name)
                .components()
                .fold(path.parent().expect("source parent").to_owned(), |p, c| {
                    p.join(c)
                });
            out.extend(source(&included, true, depth + 1)?);
        } else {
            out.extend_from_slice(line.as_bytes());
        }
    }
    Ok(out)
}
