//! Cleanup recovery is command-specific; rule R remains part of every lock.
use super::*;
use storage::job;

fn outcome(journal: &retire::Journal, report: &cleanup::Report) -> Value {
    obj([
        ("problem", s(&journal.identity)),
        // Recovery does not re-publish or claim to reverify a snapshot payload.
        ("snapshot", Null),
        ("reused", b(false)),
        (
            "retirement",
            s(if journal.phase == "retired" {
                "retired"
            } else {
                "snapshot_only"
            }),
        ),
        (
            "reason",
            if journal.phase == "retired" {
                Null
            } else {
                s("retirement_incomplete")
            },
        ),
        ("txn", s(&journal.txn)),
        ("selection_cleared", b(false)),
        ("cleanup", report.value()),
    ])
}

pub(super) fn run(
    selected: Option<&str>,
    apply: bool,
    resume_contests: bool,
) -> Result<(Vec<Value>, ExitCode), Error> {
    if let Some(txn) = selected {
        job::JobId::parse(txn)
            .map_err(|_| Error::Workspace("invalid archive transaction id".into()))?;
    }
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let workspace = crate::workspace::find_root(&cwd)?;
    if let Some(txn) = selected {
        let path = workspace.join(".cpforge").join("archive").join(txn);
        fs::symlink_metadata(&path).map_err(|e| io(&path, e))?;
    }
    let lock = storage::WorkspaceLock::new(&workspace)?;
    let paths = {
        let guard = if apply {
            lock.acquire("archive recovery inventory")?
        } else {
            lock.inspect("archive recovery inventory")?
        };
        crate::workspace_commands::recovery_warnings(&guard);
        let parent = guard.check_path(workspace.join(".cpforge").join("archive"))?;
        if let Some(txn) = selected {
            vec![parent.join(txn)]
        } else {
            list(&parent)?
        }
    };
    let mut outcomes = Vec::new();
    let mut incomplete = false;
    let mut readable = false;
    for path in paths {
        let guard = if apply {
            lock.acquire("archive recovery lease")?
        } else {
            lock.inspect("archive recovery lease")?
        };
        guard.check_path(&path)?;
        let Some(name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| job::JobId::parse(n).is_ok())
        else {
            eprintln!("cpf: unexpected archive entry: {}", path.display());
            incomplete = true;
            continue;
        };
        // Rule R may just have finished this transaction.
        if !path.try_exists().map_err(|e| io(&path, e))? {
            continue;
        }
        if path
            .join("closing")
            .try_exists()
            .map_err(|e| io(&path, e))?
        {
            let owner = match job::probe(&path) {
                job::ProbeOutcome::Held => {
                    eprintln!("cpf: archive {name}: lease_held; skipped");
                    continue;
                }
                job::ProbeOutcome::Failed(e) => return Err(io(&path, e)),
                job::ProbeOutcome::Acquired(probe) => Some(probe.into_archive_owner()),
                job::ProbeOutcome::Absent => None,
            };
            readable = true;
            if apply {
                match cleanup::close::continue_close(&guard, &path, owner) {
                    Ok(complete) => incomplete |= !complete,
                    Err(e) => {
                        eprintln!("cpf: {e}");
                        incomplete = true;
                    }
                }
            } else {
                eprintln!("cpf: archive {name}: closing; pending");
                incomplete = true;
            }
            continue;
        }
        let journal = match retire::read(&path.join("journal.toml")) {
            Record::Valid(journal) => journal,
            record => {
                eprintln!("cpf: archive {name}: {record:?}");
                incomplete = true;
                continue;
            }
        };
        if journal.kind == "contest_run" && !resume_contests {
            continue;
        }
        readable = true;
        let owner = match job::probe(&path) {
            job::ProbeOutcome::Held => {
                eprintln!("cpf: archive {name}: lease_held; skipped");
                continue;
            }
            job::ProbeOutcome::Failed(error) => {
                eprintln!("cpf: archive {name}: lease failed: {error}");
                incomplete = true;
                continue;
            }
            job::ProbeOutcome::Acquired(probe) => Some(probe.into_archive_owner()),
            job::ProbeOutcome::Absent => None,
        };
        if journal.kind == "contest_run" {
            if !apply {
                eprintln!("cpf: archive {name}: contest_run; pending");
                incomplete = true;
                continue;
            }
            let owner = match owner {
                Some(owner) => owner,
                None => contest::retirement::acquire(&guard, &path)?,
            };
            drop(guard);
            match contest::retirement::continue_run(
                &path,
                &journal,
                owner,
                BTreeMap::new(),
                Vec::new(),
            ) {
                Ok((Value::Object(fields), exit)) => {
                    incomplete |= exit != ExitCode::Success;
                    for (key, value) in fields {
                        if key == "problems" {
                            if let Value::Array(items) = value {
                                outcomes.extend(items);
                            }
                        }
                    }
                }
                Ok(_) => return Err(Error::Internal("contest run report".into())),
                Err(e) => {
                    eprintln!("cpf: contest run incomplete: {e}");
                    incomplete = true;
                }
            }
            continue;
        }
        if !apply || journal.phase != "retired" {
            let report = cleanup::inspect_report(&workspace, &path, &journal);
            outcomes.push(outcome(&journal, &report));
            incomplete = true;
            continue;
        }
        // A lease missing outside teardown is interrupted admission, not proof
        // that cleanup can safely be owned. Do not manufacture a second owner.
        let Some(owner) = owner else {
            eprintln!("cpf: archive {name}: lease absent");
            incomplete = true;
            continue;
        };
        drop(guard);
        let report = cleanup::recover(&workspace, &path, &journal, owner);
        incomplete |= !report.complete;
        outcomes.push(outcome(&journal, &report));
    }
    let exit = if incomplete && !readable {
        ExitCode::Workspace
    } else if incomplete {
        ExitCode::Partial
    } else {
        ExitCode::Success
    };
    Ok((outcomes, exit))
}

pub(super) fn document(resumed: Vec<Value>) -> Result<Value, Error> {
    wire::value::document(
        "archive",
        transport::platform(),
        vec![
            ("plan", Null),
            ("problems", Value::Array(Vec::new())),
            ("contest", Null),
            ("resumed", Value::Array(resumed)),
        ],
    )
    .map_err(|e| Error::Internal(e.to_string()))
}
