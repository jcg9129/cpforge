//! Fixed-path notes creation; existing user content is never opened for writing.
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::exit::ExitCode;
use crate::report::wire;
use crate::storage::{self, ErrorKind, WorkspaceLock};
use crate::{selection, transport};

/// Inspect only metadata: even a FIFO must never be opened to classify notes.
pub(crate) fn state(path: &Path) -> Result<&'static str, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !storage::is_link(&metadata) && metadata.is_file() => Ok("existing"),
        Ok(_) => Ok("not_regular"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok("absent"),
        Err(error) => Err(Error::Workspace(format!(
            "{}: {error}",
            crate::human::path(path)
        ))),
    }
}

fn locate(
    reference: Option<&str>,
    problem: Option<&str>,
    path_only: bool,
) -> Result<(String, PathBuf, &'static str), Error> {
    let cwd = std::env::current_dir().map_err(|error| Error::Workspace(error.to_string()))?;
    let root = crate::workspace::find_root(&cwd)?;
    let selected = if reference.is_some() {
        selection::resolve_argument(&root, &cwd, reference.filter(|r| *r != "."))?
    } else {
        selection::resolve(&root, &cwd, problem.filter(|r| *r != "."))?
    };
    let path = selected.dir.join("notes.md");
    if path_only {
        return Ok((selected.identity.to_string(), path.clone(), state(&path)?));
    }
    let lock = WorkspaceLock::new(&root)?;
    let guard = lock.acquire("notes")?;
    crate::workspace_commands::recovery_warnings(&guard);
    // Resolution precedes the lock by contract. Re-check the parent path after
    // recovery so a replacement with a link cannot redirect publication.
    guard.check_path(&selected.dir)?;
    let mut current = state(&path)?;
    if current == "absent" {
        match storage::publish_notes(&guard, &path) {
            Ok(published) => {
                crate::workspace_commands::publication_warnings(&path, &published);
                current = "created";
            }
            Err(error) if matches!(error.kind, ErrorKind::Exists { .. }) => {
                if error.cleanup != storage::Cleanup::Done {
                    crate::stderrln!(
                        "cpf: warning: notes temporary file cleanup is incomplete; run cpf fsck"
                    );
                }
                current = state(&path)?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    if !matches!(current, "created" | "existing") {
        return Err(Error::Workspace(format!(
            "{}: not a regular file",
            crate::human::path(&path)
        )));
    }
    Ok((selected.identity.to_string(), path, current))
}

pub(crate) fn run(
    reference: Option<&str>,
    problem: Option<&str>,
    path_only: bool,
    json: bool,
) -> Result<ExitCode, Error> {
    let mut delivery = transport::Delivery::stdout();
    if json {
        delivery.preflight()?;
    }
    let result = locate(reference, problem, path_only);
    let (identity, path, state) = match result {
        Ok(result) => result,
        Err(error) if json => {
            let exit = error.exit_code();
            let class = error.class();
            let bytes = wire::encode_error(&wire::ErrorDocument {
                platform: transport::platform(),
                command: "notes".into(),
                class,
                exit: i64::from(exit as u8),
                error: wire::DocumentError {
                    kind: class.token(),
                    message: error.to_string(),
                    path: None,
                },
                diagnostics: Vec::new(),
                diagnostics_dropped: 0,
            })
            .map_err(|error| Error::Internal(error.to_string()))?;
            crate::stderrln!("cpf: error: {error}");
            delivery.document(&bytes)?;
            return Ok(exit);
        }
        Err(error) => return Err(error),
    };
    if json {
        let bytes = wire::encode_notes(transport::platform(), &identity, &path, state)
            .map_err(|error| Error::Internal(error.to_string()))?;
        delivery.document(&bytes)?;
    } else {
        let mut bytes = if path_only {
            crate::human::path(&path).into_bytes()
        } else {
            format!(
                "{} {}",
                if state == "existing" { "exists" } else { state },
                crate::human::path(&path)
            )
            .into_bytes()
        };
        bytes.push(b'\n');
        let mut output = io::stdout().lock();
        output
            .write_all(&bytes)
            .and_then(|()| output.flush())
            .map_err(|error| Error::Workspace(format!("cannot write notes path: {error}")))?;
    }
    Ok(ExitCode::Success)
}
