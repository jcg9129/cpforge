//! CLI adapter for the workspace tab record.
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::cli::{TabsArgs, TabsCommand};
use crate::error::Error;
use crate::exit::ExitCode;
use crate::report::{DocumentKind, wire};
use crate::storage::tabs::{self, Entry, Kind, Tabs, Target};
use crate::storage::{WorkspaceGuard, WorkspaceLock};
use crate::{selection, transport};

fn usage(message: impl Into<String>) -> Error {
    crate::cli::usage_error(clap::error::ErrorKind::InvalidValue, message).into()
}

pub(crate) fn reference(
    root: &Path,
    cwd: &Path,
    reference: &str,
    contest: bool,
) -> Result<Entry, Error> {
    if reference == "." && !contest {
        let selected = selection::resolve(root, cwd, None)?;
        return Ok(Entry {
            kind: Kind::Problem,
            reference: selected.identity.to_string(),
        });
    }
    let explicit = reference.strip_prefix("contest:");
    let contest_result = selection::lookup_contest(root, explicit.unwrap_or(reference));
    if contest || explicit.is_some() {
        return Ok(contest_entry(contest_result?));
    }
    let problem = selection::lookup(root, reference);
    match (problem, contest_result) {
        (Ok(_), Ok(_)) => Err(usage(format!(
            "{reference:?} names both a problem and a contest; use --contest for the contest or a canonical problem identity"
        ))),
        (Ok(problem), Err(_)) => Ok(Entry {
            kind: Kind::Problem,
            reference: problem.identity.to_string(),
        }),
        (Err(error), Ok(_)) if error.is_ambiguous() => Err(usage(format!(
            "{reference:?} is ambiguous between problems and a contest; use --contest for the contest or a canonical problem identity"
        ))),
        (Err(error @ selection::SelectionError::Collision { .. }), Ok(_)) => Err(error.into()),
        (Err(_), Ok(contest)) => Ok(contest_entry(contest)),
        (Err(error), Err(_)) => Err(error.into()),
    }
}

fn contest_entry((path, document): (PathBuf, toml_edit::DocumentMut)) -> Entry {
    let name = document
        .get("contest")
        .and_then(|v| v.get("id"))
        .and_then(|v| v.as_str())
        .and_then(|id| crate::names::ContestIdentity::parse(id).ok())
        .map_or_else(
            || {
                path.file_name()
                    .expect("contest directory")
                    .to_string_lossy()
                    .into_owned()
            },
            |id| id.directory().to_string(),
        );
    Entry {
        kind: Kind::Contest,
        reference: name,
    }
}

fn publish(guard: &WorkspaceGuard<'_>, record: &Tabs) -> Result<(), Error> {
    let published = tabs::save(guard, record)?;
    let mut report = crate::workspace::Report::default();
    crate::workspace::publication_warnings(&mut report, &guard.root().join(tabs::PATH), &published);
    for warning in report.warnings {
        crate::stderrln!("cpf: warning: {warning}");
    }
    Ok(())
}

pub(crate) fn run(args: TabsArgs, config: Option<PathBuf>) -> Result<ExitCode, Error> {
    if args.command.is_none() {
        if !args.json {
            return list(false);
        }
        return match std::panic::catch_unwind(|| list(true)) {
            Ok(result) => result,
            Err(payload) => {
                let _ = transport::Delivery::stdout().escaped_panic("tabs");
                std::panic::resume_unwind(payload)
            }
        };
    }
    let root = crate::workspace_commands::root()?;
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let lock = WorkspaceLock::new(&root)?;
    let guard = lock.acquire("tabs")?;
    crate::workspace_commands::recovery_warnings(&guard);
    guard.check_path(tabs::PATH)?;
    let command = args.command.expect("checked subcommand");
    let mut record = if matches!(command, TabsCommand::Clear) {
        Tabs::default()
    } else {
        tabs::load(&root)?
    };
    let before = record.clone();
    let mut output = String::new();
    match command {
        TabsCommand::Add {
            mut references,
            contest,
        } => {
            if references.is_empty() {
                if contest {
                    return Err(usage("--contest needs a workspace contest reference"));
                }
                references.push(".".into());
            }
            for text in references {
                let entry = reference(&root, &cwd, &text, contest)?;
                let (n, added) = record.add(entry.clone())?;
                if added {
                    let row = row(&root, n, &entry);
                    output.push_str(&format!("tab {n}: {} {}\n", entry.kind.token(), row.name));
                } else {
                    output.push_str(&format!("already tab {n}\n"));
                }
            }
        }
        TabsCommand::Rm { targets } => {
            // All numbers refer to the original listing, before any removal.
            let mut numbers = BTreeSet::new();
            for target in targets {
                let n = if let Ok(n) = target.parse::<usize>() {
                    record.entry(n)?;
                    n
                } else {
                    let direct = record.entries().iter().position(|entry| {
                        (entry.kind == Kind::Problem && entry.reference == target)
                            || (entry.kind == Kind::Contest
                                && target.strip_prefix("contest:")
                                    == Some(entry.reference.as_str()))
                            || (entry.reference == target
                                && tabs::resolve(&root, entry) == Target::Missing)
                    });
                    match direct {
                        Some(index) => index + 1,
                        None => {
                            let entry = reference(&root, &cwd, &target, false)?;
                            record
                                .entries()
                                .iter()
                                .position(|old| old == &entry)
                                .map(|i| i + 1)
                                .ok_or_else(|| usage(format!("{target:?} is not a tab")))?
                        }
                    }
                };
                numbers.insert(n);
            }
            for n in numbers.into_iter().rev() {
                record.remove(n)?;
            }
        }
        TabsCommand::Move { n, m } => record.move_tab(n, m)?,
        TabsCommand::Go { n } => {
            let entry = record.entry(n)?.clone();
            match tabs::resolve(&root, &entry) {
                Target::Missing => {
                    return Err(Error::Workspace(format!(
                        "tab {n}: missing {} {}; use cpf tabs rm {n}",
                        entry.kind.token(),
                        entry.reference
                    )));
                }
                Target::Problem(_) => {
                    record.set_current(n)?;
                    if record != before {
                        publish(&guard, &record)?;
                    }
                    write_output(&format!("{}\n", entry.reference))?;
                    return Ok(ExitCode::Success);
                }
                Target::Contest { .. } => {
                    record.set_current(n)?;
                    if record != before {
                        publish(&guard, &record)?;
                    }
                    drop(guard);
                    return crate::list::run(
                        crate::cli::ListArgs {
                            filters: crate::cli::Filters {
                                contest: vec![entry.reference],
                                ..crate::cli::Filters::default()
                            },
                            contests: false,
                            archived: false,
                            root: Vec::new(),
                            json: false,
                        },
                        config,
                    );
                }
            }
        }
        TabsCommand::Clear => {
            publish(&guard, &record)?;
            write_output("tabs cleared\n")?;
            return Ok(ExitCode::Success);
        }
    }
    if record != before {
        publish(&guard, &record)?;
    }
    drop(guard);
    write_output(&output)?;
    Ok(ExitCode::Success)
}

fn row(root: &Path, n: usize, entry: &Entry) -> wire::TabEntry {
    let (name, missing, status) = match tabs::resolve(root, entry) {
        Target::Problem(problem) => {
            let status =
                match crate::storage::read_user_record(problem.dir.join("problem.toml"), 1, |doc| {
                    Ok::<_, String>(
                        doc.get("problem")
                            .and_then(|v| v.get("status"))
                            .and_then(|v| v.as_str())
                            .map(str::to_owned),
                    )
                }) {
                    crate::storage::Record::Valid(status) => status,
                    _ => None,
                };
            (problem.identity.name().to_string(), false, status)
        }
        Target::Contest { name, .. } => (name, false, None),
        Target::Missing => (entry.reference.clone(), true, None),
    };
    wire::TabEntry {
        n,
        kind: entry.kind,
        reference: entry.reference.clone(),
        name,
        missing,
        status,
    }
}

fn list(json: bool) -> Result<ExitCode, Error> {
    let mut delivery = transport::Delivery::stdout();
    if json {
        delivery.preflight()?;
    }
    let result = (|| {
        let root = crate::workspace_commands::root()?;
        let record = tabs::load(&root)?;
        let rows = record
            .entries()
            .iter()
            .enumerate()
            .map(|(i, entry)| row(&root, i + 1, entry))
            .collect();
        Ok::<_, Error>(wire::TabsDocument {
            schema: 1,
            document: DocumentKind::Tabs,
            platform: transport::platform().into(),
            current: record.current(),
            tabs: rows,
        })
    })();
    let document = match result {
        Ok(document) => document,
        Err(error) if json => {
            let exit = error.exit_code();
            let class = error.class();
            let bytes = wire::encode_error(&wire::ErrorDocument {
                platform: transport::platform(),
                command: "tabs".into(),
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
            return Ok(exit);
        }
        Err(error) => return Err(error),
    };
    if json {
        let bytes = wire::encode_tabs(&document).map_err(|e| Error::Internal(e.to_string()))?;
        delivery.document(&bytes)?;
    } else {
        let mut output = String::new();
        for row in &document.tabs {
            let marker = if document.current == Some(row.n) {
                '*'
            } else {
                ' '
            };
            let status = if row.missing {
                "missing"
            } else if row.kind == Kind::Contest {
                "-"
            } else {
                row.status.as_deref().unwrap_or("new")
            };
            output.push_str(&format!(
                "{} {marker} {} {} {status}\n",
                row.n,
                row.kind.token(),
                row.name
            ));
        }
        if document.tabs.is_empty() {
            output.push_str("no tabs (cpf tabs add)\n");
        }
        write_output(&output)?;
    }
    Ok(ExitCode::Success)
}

fn write_output(output: &str) -> Result<(), Error> {
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(output.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|e| Error::Workspace(format!("cannot write tabs: {e}")))
}
