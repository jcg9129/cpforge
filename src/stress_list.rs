//! Lock-free saved-failure listing, independent of job and configuration setup.
use std::fmt::Write as _;
use std::io::{self, Write as _};

use crate::error::Error;
use crate::exit::ExitCode;
use crate::report::wire;
use crate::storage::stress_failures as failures;
use crate::transport;

pub(crate) fn run(problem: Option<&str>, json: bool) -> Result<ExitCode, Error> {
    if !json {
        return deliver(problem, false);
    }
    match std::panic::catch_unwind(|| deliver(problem, true)) {
        Ok(result) => result,
        Err(payload) => {
            let _ = transport::Delivery::stdout().escaped_panic("stress");
            std::panic::resume_unwind(payload)
        }
    }
}

fn deliver(problem: Option<&str>, json: bool) -> Result<ExitCode, Error> {
    let mut delivery = transport::Delivery::stdout();
    if json {
        delivery.preflight()?;
    }
    let result = inspect(problem, json);
    match result {
        Ok((bytes, human)) => {
            crate::stderrln!("file hashes are not verified (verified at use)");
            if json {
                delivery.document(&bytes)?;
            } else {
                let mut stdout = io::stdout().lock();
                stdout
                    .write_all(human.as_bytes())
                    .and_then(|()| stdout.flush())
                    .map_err(|e| Error::Workspace(format!("cannot write listing: {e}")))?;
            }
            Ok(ExitCode::Success)
        }
        Err(error) if json => {
            let exit = error.exit_code();
            let class = error.class();
            let bytes = wire::encode_error(&wire::ErrorDocument {
                platform: transport::platform(),
                command: "stress".into(),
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
            .map_err(|e| Error::Internal(e.to_string()))?;
            crate::stderrln!("cpf: error: {error}");
            delivery.document(&bytes)?;
            Ok(exit)
        }
        Err(error) => Err(error),
    }
}

fn inspect(problem: Option<&str>, json: bool) -> Result<(Vec<u8>, String), Error> {
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let root = crate::workspace::find_root(&cwd)?;
    let selected = crate::selection::resolve(&root, &cwd, problem)?;
    if crate::job_command::problem_metadata(&selected)?.problem_kind == "output_only" {
        return Err(Error::Config("the problem is output-only".into()));
    }
    let identity = selected.identity.to_string();
    let paths = failures::entries(&selected.dir)
        .map_err(|(path, e)| Error::Workspace(format!("{}: {e}", path.display())))?;
    let mut entries = Vec::new();
    let mut dropped = 0u32;
    let mut human = String::new();
    for path in paths {
        // Human output classifies every entry. JSON keeps its fixed first 10 000.
        if json && entries.len() == 10_000 {
            dropped = dropped.saturating_add(1);
            continue;
        }
        let entry = failures::classify(&path, &identity);
        if json {
            entries.push(entry);
            continue;
        }
        // Debug native names escape control bytes and cannot inject extra lines.
        let _ = write!(human, "{:?}: {}", entry.name, entry.state);
        if let Some(f) = &entry.failure {
            let _ = write!(
                human,
                " {} class={} reason={} role={} iteration={} seed={} shape={} created_at={} binaries={}",
                f.id,
                f.class,
                f.reason,
                f.role,
                f.iteration,
                f.seed,
                f.shape,
                f.created_at,
                f.binaries
            );
        } else if let Some(detail) = &entry.detail {
            let _ = write!(human, " ({detail:?})");
        }
        human.push('\n');
    }
    let bytes = if json {
        wire::encode_stress_failures(transport::platform(), &identity, &entries, dropped)
    } else {
        Vec::new()
    };
    Ok((bytes, human))
}
