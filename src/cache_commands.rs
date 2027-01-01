//! Build-cache and explicit retention maintenance; neither admits a job.
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::config::{self, ConfigRequest, Environment};
use crate::error::Error;
use crate::exit::ExitCode;
use crate::storage::{WorkspaceLock, build_cache as cache, prune as jobs};

fn config(root: &Path, config_path: Option<PathBuf>) -> Result<config::LoadedConfig, Error> {
    let loaded = config::load_config(&ConfigRequest {
        current_dir: std::env::current_dir()
            .map_err(|error| Error::Workspace(error.to_string()))?,
        workspace_root: Some(root.into()),
        config_path,
        environment: Environment {
            home: std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(PathBuf::from),
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
            appdata: std::env::var_os("APPDATA"),
        },
        platform: config::Platform::host(),
        ..ConfigRequest::default()
    });
    if loaded.has_errors() {
        return Err(Error::Config(
            loaded
                .diagnostics()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }
    Ok(loaded)
}

fn diagnostics(report: &cache::MaintenanceReport) {
    for finding in &report.findings {
        crate::stderrln!("build cache: {finding}");
    }
}

pub(crate) fn clear(json: bool, config_path: Option<PathBuf>) -> Result<ExitCode, Error> {
    if !json {
        return clear_command(false, config_path);
    }
    match std::panic::catch_unwind(|| clear_command(true, config_path)) {
        Ok(result) => result,
        Err(payload) => {
            let _ = crate::transport::Delivery::stdout().escaped_panic("cache_clear");
            std::panic::resume_unwind(payload)
        }
    }
}

fn clear_command(json: bool, config_path: Option<PathBuf>) -> Result<ExitCode, Error> {
    let mut delivery = crate::transport::Delivery::stdout();
    if json {
        delivery.preflight()?;
    }
    let setup = (|| {
        let root = crate::workspace_commands::root()?;
        let loaded = config(&root, config_path)?;
        let policy = config::cache::Policy::from_config(loaded.merged());
        cache::Store::new(&root, policy.bytes).map_err(|error| Error::Workspace(error.to_string()))
    })();
    let store = match setup {
        Ok(store) => store,
        Err(error) if json => {
            let status = error.exit_code();
            let class = error.class();
            let bytes = crate::report::wire::encode_error(&crate::report::wire::ErrorDocument {
                platform: crate::transport::platform(),
                command: "cache_clear".into(),
                class,
                exit: i64::from(status as u8),
                error: crate::report::wire::DocumentError {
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
            return Ok(status);
        }
        Err(error) => return Err(error),
    };
    let cancel = crate::jobs::engine::CancelState::new();
    let signals = crate::cancel_signals::CancelSignals::install(cancel.clone())
        .map_err(|error| Error::Workspace(error.to_string()))?;
    let report = store.maintain(cache::Maintenance::Clear, &cancel.token());
    diagnostics(&report);
    let status = if report.cancelled || cancel.cancellation().is_some() {
        ExitCode::Cancelled
    } else if report.busy != 0 || report.errors != 0 {
        ExitCode::Workspace
    } else {
        ExitCode::Success
    };
    let result = if json {
        let bytes = crate::report::wire::encode_cache_clear(
            if cfg!(windows) { "windows" } else { "unix" },
            crate::report::wire::CacheClear {
                removed: report.removed,
                bytes: report.bytes,
                busy: report.busy,
                errors: report.errors,
                exit: status as u32,
            },
        )
        .map_err(|error| Error::Internal(error.to_string()))?;
        delivery.document(&bytes)
    } else {
        let mut output = format!(
            "build cache: cleared {} entries ({} bytes)\n",
            report.removed, report.bytes
        );
        if report.busy != 0 {
            output.push_str(&format!("build cache: busy {} entries\n", report.busy));
        }
        io::stdout()
            .lock()
            .write_all(output.as_bytes())
            .and_then(|()| io::stdout().flush())
            .map_err(|error| Error::Delivery(error.to_string()))
    };
    match result {
        Ok(()) => Ok(signals.finish(status)),
        Err(error) => {
            let status = crate::exit::exit_status(&crate::exit::ExitInputs {
                failure: Some(error.class()),
                machine_output: json,
                cancellation: report.cancelled || cancel.cancellation().is_some(),
                ..Default::default()
            });
            let status = signals.finish(status);
            if status == error.exit_code() {
                Err(error)
            } else {
                Ok(status)
            }
        }
    }
}

pub(crate) fn prune(config_path: Option<PathBuf>) -> Result<ExitCode, Error> {
    let root = crate::workspace_commands::root()?;
    let loaded = config(&root, config_path)?;
    let retention = loaded
        .retention()
        .map_err(|error| Error::Config(error.to_string()))?;
    let policy = config::cache::Policy::from_config(loaded.merged());
    let cancel = crate::jobs::engine::CancelState::new();
    let signals = crate::cancel_signals::CancelSignals::install(cancel.clone())
        .map_err(|error| Error::Workspace(error.to_string()))?;
    let lock = WorkspaceLock::new(&root)?;
    let guard = match lock.acquire("prune") {
        Ok(guard) => guard,
        Err(_) if cancel.cancellation().is_some() => return Ok(signals.finish(ExitCode::Cancelled)),
        Err(error) => return Err(error.into()),
    };
    if cancel.cancellation().is_some() {
        drop(guard);
        return Ok(signals.finish(ExitCode::Cancelled));
    }
    crate::workspace_commands::recovery_warnings(&guard);
    let selected = jobs::select_and_rename(
        &guard,
        jobs::PrunePolicy::new(retention.keep_jobs.value, retention.workspace_bytes.value),
    );
    drop(guard);
    let report = &selected.report;
    for id in &report.skipped_active {
        crate::stderrln!("kept .cpforge/runs/{id}/: active");
    }
    for protected in &report.protected {
        crate::stderrln!(
            "kept {}: newer schema {}",
            protected.path.display(),
            protected.schema
        );
    }
    for error in &report.errors {
        crate::stderrln!("cpf: warning: {error}");
    }
    for error in &report.unreadable_metadata {
        crate::stderrln!("cpf: warning: {error}");
    }
    for (path, error) in &report.failed_probes {
        crate::stderrln!("cpf: warning: {}: {error}", path.display());
    }
    for failure in &report.failed_renames {
        crate::stderrln!(
            "cpf: warning: {}: {}",
            failure.source.display(),
            failure.error
        );
    }
    for (path, error) in &report.usage.errors {
        crate::stderrln!("cpf: warning: {}: {error}", path.display());
    }
    for skipped in &report.usage.skipped {
        crate::stderrln!(
            "cpf: warning: kept {}: {}",
            skipped.path.display(),
            crate::human::skip_reason(skipped.reason)
        );
    }
    for path in &report.non_job_entries {
        crate::stderrln!("cpf: warning: unexpected entry kept: {}", path.display());
    }
    let reclaimed = jobs::reclaim(&selected.runs_dir);
    for error in &reclaimed.errors {
        crate::stderrln!("cpf: warning: {error}");
    }
    for (path, error) in &reclaimed.walk.errors {
        crate::stderrln!("cpf: warning: {}: {error}", path.display());
    }
    for skipped in &reclaimed.walk.skipped {
        crate::stderrln!(
            "cpf: warning: kept {}: {}",
            skipped.path.display(),
            crate::human::skip_reason(skipped.reason)
        );
    }
    for (path, detail) in &reclaimed.external {
        crate::stderrln!("{}: {detail}", path.display());
    }
    let failed = report.incomplete_measurement
        || !report.errors.is_empty()
        || !report.unreadable_metadata.is_empty()
        || !report.failed_probes.is_empty()
        || !report.failed_renames.is_empty()
        || !report.usage.errors.is_empty()
        || !report.usage.skipped.is_empty()
        || !reclaimed.errors.is_empty()
        || !reclaimed.walk.errors.is_empty()
        || !reclaimed.walk.skipped.is_empty();
    let store = cache::Store::new(&root, policy.bytes)
        .map_err(|error| Error::Workspace(error.to_string()))?;
    let report = store.maintain(cache::Maintenance::Evict, &cancel.token());
    diagnostics(&report);
    let status = if report.cancelled || cancel.cancellation().is_some() {
        ExitCode::Cancelled
    } else if failed || report.errors != 0 {
        ExitCode::Workspace
    } else {
        ExitCode::Success
    };
    crate::stderrln!("prune: finished");
    Ok(signals.finish(status))
}
