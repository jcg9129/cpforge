//! Read-only solution selection followed by an optional foreground editor.

use std::io::{self, Write};
use std::path::PathBuf;

use crate::config::{self, ConfigRequest};
use crate::error::Error;
use crate::exit::ExitCode;
use crate::{config_commands, editor, selection, workspace};

pub(crate) fn run(
    reference: Option<&str>,
    problem: Option<&str>,
    path_only: bool,
    config_path: Option<PathBuf>,
) -> Result<ExitCode, Error> {
    let cwd = std::env::current_dir().map_err(|error| Error::Workspace(error.to_string()))?;
    let root = workspace::find_root(&cwd)?;
    let selected = if reference.is_some() {
        selection::resolve_argument(&root, &cwd, reference)?
    } else {
        selection::resolve(&root, &cwd, problem)?
    };
    let request = selected.config_request(ConfigRequest {
        environment: config::Environment {
            home: std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(PathBuf::from),
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
            appdata: std::env::var_os("APPDATA"),
        },
        current_dir: cwd,
        config_path,
        operation: config::Operation::Inspect,
        ..ConfigRequest::default()
    });
    let loaded = config::load_config(&request);
    let diagnostics = config_commands::report_diagnostics(&loaded, &request, None);
    if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == config::Severity::Error)
    {
        return Ok(ExitCode::Config);
    }
    let target = loaded
        .target()
        .map_err(|error| Error::Config(error.to_string()))?;
    let explicit = loaded
        .merged()
        .problem()
        .and_then(|problem| problem.solution_files())
        .is_some();
    // The shared default includes captured support files (config §6.2).
    // Editing without an explicit list selects only the solution tool inputs.
    let files: Vec<PathBuf> = target
        .solution_files
        .iter()
        .filter(|file| {
            explicit
                || target
                    .sources
                    .iter()
                    .any(|source| source.value == file.value)
        })
        .map(|file| {
            file.value
                .components()
                .iter()
                .fold(selected.dir.clone(), |path, component| path.join(component))
        })
        .collect();
    if files.is_empty() {
        return Err(Error::Config("no solution files to edit".into()));
    }
    if path_only {
        let mut stdout = io::stdout().lock();
        for path in files {
            writeln!(stdout, "{}", crate::human::workspace_path(&root, &path))
                .map_err(|error| Error::Workspace(format!("stdout: {error}")))?;
        }
        return Ok(ExitCode::Success);
    }
    let status =
        editor::run(&files, None).map_err(|error| Error::Infrastructure(error.to_string()))?;
    if !status.success() {
        return Err(Error::Infrastructure(format!("editor failed: {status}")));
    }
    Ok(ExitCode::Success)
}
