//! Foreground editor fixture: record cwd and argv without touching its inputs.

use std::io::{self, Read, Write};

pub(crate) fn run(args: &[String]) -> i32 {
    match record(args) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("cpf-fixture editor: {error}");
            70
        }
    }
}

fn record(args: &[String]) -> io::Result<i32> {
    let path = std::env::var_os("CPF_EDITOR_RECORD")
        .ok_or_else(|| io::Error::other("missing CPF_EDITOR_RECORD"))?;
    let cwd = std::env::current_dir()?;
    let cwd = cwd
        .to_str()
        .ok_or_else(|| io::Error::other("editor fixture cwd must be UTF-8"))?;
    let mut record = format!("{cwd}\n");
    for arg in args {
        record.push_str(arg);
        record.push('\n');
    }
    std::fs::write(path, record)?;
    if std::env::var_os("CPF_EDITOR_STDIO").is_some() {
        let mut input = [0; 5];
        io::stdin().read_exact(&mut input)?;
        if input != *b"hello" {
            return Err(io::Error::other("editor fixture stdin differed"));
        }
        io::stdout().write_all(b"editor stdout\n")?;
        io::stderr().write_all(b"editor stderr\n")?;
    }
    std::env::var("CPF_EDITOR_EXIT")
        .unwrap_or_else(|_| "0".into())
        .parse()
        .map_err(io::Error::other)
}
