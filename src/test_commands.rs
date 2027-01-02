//! Human-readable catalog commands.

use crate::cli::TestCommand;
use crate::error::Error;
use crate::selection;
use crate::storage::WorkspaceLock;
use crate::tests_store::{
    Answer, CapturedFile, Health, Mutation, Origin, RegisterRequest, StoreError, TestStore,
};
use crate::workspace::find_root;

fn finish<T>(result: Result<Mutation<T>, StoreError>) -> Result<T, Error> {
    match result {
        Ok(outcome) => {
            for warning in outcome.warnings {
                crate::stderrln!("cpf: warning: {warning}");
            }
            Ok(outcome.value)
        }
        Err(error) => Err(store_error(error)),
    }
}

fn store_error(error: StoreError) -> Error {
    for warning in error.warnings {
        crate::stderrln!("cpf: warning: {warning}");
    }
    Error::Workspace(error.message)
}

pub(crate) fn run(
    problem: Option<&str>,
    command: TestCommand,
    machine: crate::cli::MachineArgs,
    config_path: Option<std::path::PathBuf>,
) -> Result<(), Error> {
    if machine.mode().requested() {
        return Err(crate::cli::usage_error(
            clap::error::ErrorKind::ArgumentConflict,
            "machine output is available for test jobs, not catalog subcommands",
        )
        .into());
    }
    if let TestCommand::Add {
        input: Some(input),
        answer: Some(answer),
        ..
    } = &command
    {
        if input == std::path::Path::new("-") && answer == std::path::Path::new("-") {
            return Err(crate::cli::usage_error(
                clap::error::ErrorKind::ArgumentConflict,
                "--input and --answer cannot both read stdin (-)",
            )
            .into());
        }
    }
    let cwd = std::env::current_dir()
        .map_err(|error| Error::Workspace(format!("cannot read current directory: {error}")))?;
    let root = find_root(&cwd)?;
    let selected = selection::resolve(&root, &cwd, problem)?;
    let store = TestStore::new(selected.dir.clone());
    if matches!(command, TestCommand::Ls) {
        if let Some(incomplete) = crate::storage::fetch::incomplete(&root, selected.identity.name())
        {
            crate::stderrln!("cpf: {}", incomplete.message());
        }
        let listing = store.list()?;
        let healthy = matches!(
            &listing.catalog,
            crate::storage::Record::Missing | crate::storage::Record::Valid(_)
        );
        let loaded = crate::config::load_config(&crate::workspace_files::request(
            &root,
            &cwd,
            &selected.dir,
            config_path.clone(),
        ));
        let assignments = loaded.judging().ok().flatten().map(|c| &c.assignments);
        if listing.registered.is_empty()
            && listing.candidates.is_empty()
            && listing.strays.is_empty()
        {
            println!("no tests; add one with cpf test add --input <file> --answer <file>");
        }
        for entry in &listing.registered {
            print!(
                "{} {} answer {}",
                entry.entry.id,
                if entry.entry.enabled {
                    "enabled"
                } else {
                    "disabled"
                },
                entry.answer_state()
            );
            if !matches!(entry.input, Health::Ok { .. }) {
                print!("; {}: {}", entry.entry.input, entry.input);
            }
            if let (Some(health), Answer::Named(path)) = (&entry.answer, &entry.entry.answer) {
                if !matches!(health, Health::Ok { .. }) {
                    print!("; {path}: {health}");
                }
            }
            let group = entry.entry.group.as_deref().or_else(|| {
                assignments.and_then(|a| {
                    a.iter()
                        .find(|(id, _)| id == entry.entry.id.as_str())
                        .map(|(_, group)| group.as_str())
                })
            });
            if let Some(group) = group {
                print!(" group {group}");
            }
            if let Some(check) = &entry.entry.check_value {
                print!(" check {}", check.trim());
            }
            println!();
        }
        for candidate in listing.candidates {
            print!("candidate {}", candidate.input);
            if let Answer::Named(answer) = candidate.answer {
                print!(" answer {answer}");
            }
            println!();
        }
        for stray in listing.strays {
            println!("stray {stray}");
        }
        for diagnostic in listing.diagnostics {
            crate::stderrln!("cpf: {diagnostic}");
        }
        return if healthy {
            Ok(())
        } else {
            Err(Error::Workspace("test catalog is unhealthy".into()))
        };
    }
    // Capture both streams before creating or acquiring a workspace lock.
    // A failure drops any earlier capture and has published nothing.
    let captures = if let TestCommand::Add {
        input_text: Some(input),
        answer_text,
        answer,
        ..
    } = &command
    {
        let capture = |text: &str| {
            CapturedFile::from_reader(&mut text.as_bytes())
                .map_err(|e| Error::Workspace(format!("cannot capture text: {e}")))
        };
        Some((
            capture(input)?,
            match answer_text {
                Some(text) => Some(capture(text)?),
                None => answer
                    .as_deref()
                    .map(CapturedFile::from_source)
                    .transpose()
                    .map_err(|e| Error::Workspace(format!("cannot capture answer: {e}")))?,
            },
        ))
    } else if let TestCommand::Add {
        input: Some(input),
        answer,
        answer_text,
        ..
    } = &command
    {
        let capture = |path: &std::path::Path| {
            CapturedFile::from_source(path).map_err(|error| {
                Error::Workspace(format!("cannot capture {}: {error}", path.display()))
            })
        };
        Some((
            capture(input)?,
            if let Some(text) = answer_text {
                Some(
                    CapturedFile::from_reader(&mut text.as_bytes())
                        .map_err(|e| Error::Workspace(e.to_string()))?,
                )
            } else {
                answer.as_deref().map(capture).transpose()?
            },
        ))
    } else if let TestCommand::Add {
        from_stress: Some(id),
        ..
    } = &command
    {
        let (directory, failure) = crate::storage::stress_failures::load(
            &selected.dir,
            &selected.identity.to_string(),
            id,
        )
        .map_err(Error::Workspace)?;
        let capture = |name: &str| {
            failure
                .copy_verified(&directory, name, |mut reader| {
                    CapturedFile::from_reader(&mut reader)
                })
                .map_err(|e| Error::Workspace(format!("{name}: {e}")))
        };
        Some((
            capture("input")?,
            failure.answer.as_deref().map(capture).transpose()?,
        ))
    } else {
        None
    };
    // Register paths are lexical from the physical current directory (§5.7).
    let cwd = std::fs::canonicalize(&cwd)
        .map(|path| crate::storage::paths::plain(&path))
        .map_err(|error| Error::Workspace(format!("cannot resolve current directory: {error}")))?;
    let lock = WorkspaceLock::new(&selected.root)?;
    let guard = lock.acquire("test catalog")?;
    if let Some(warning) = guard.recovery_warning() {
        for (path, error) in warning.paths.iter().zip(&warning.errors) {
            crate::stderrln!(
                "cpf: warning: leftover recovery incomplete at {}: {error}",
                path.display()
            );
        }
    }
    match command {
        TestCommand::Add {
            from_stress,
            group,
            id,
            replace,
            disabled,
            ..
        } => {
            let (input, answer) = captures.as_ref().expect("pre-lock captures");
            if let Some(failure) = &from_stress {
                if let Some(id) = store
                    .promoted_stress_test(&guard, failure, input, answer.as_ref())
                    .map_err(Error::Workspace)?
                {
                    println!("{id}");
                    crate::stderrln!("already added as test {id}; nothing added");
                    return Ok(());
                }
            }
            let config_error = std::cell::Cell::new(false);
            let outcome = store
                .add_with_options(
                    &guard,
                    input,
                    answer.as_ref(),
                    if from_stress.is_some() {
                        Origin::Stress
                    } else {
                        Origin::Custom
                    },
                    group.as_deref(),
                    from_stress.as_deref(),
                    &crate::tests_store::AddOptions {
                        id,
                        replace,
                        disabled,
                    },
                    |entry| {
                        let Some(name) = entry.group.as_deref() else {
                            return Ok(());
                        };
                        let mut request = crate::workspace_files::request(
                            &root,
                            &cwd,
                            &selected.dir,
                            config_path.clone(),
                        );
                        // The proposed entry may fill a previously empty group.
                        // Validate definitions here and its assignment on every replay.
                        request.operation = crate::config::Operation::Other;
                        let loaded = crate::config::load_config(&request);
                        let result =
                            loaded
                                .judging()
                                .map_err(|e| e.to_string())
                                .and_then(|check| {
                                    check
                                        .ok_or_else(|| "--group requires group scoring".to_owned())?
                                        .validate_new_group(entry.id.as_str(), name)
                                });
                        if result.is_err() {
                            config_error.set(true);
                        }
                        result
                    },
                )
                .map_err(|error| {
                    if config_error.get() {
                        Error::Config(error.to_string())
                    } else {
                        store_error(error)
                    }
                })?;
            for warning in outcome.warnings {
                crate::stderrln!("cpf: warning: {warning}");
            }
            if let Some(failure) = outcome.failure {
                let paths = if outcome.published.is_empty() {
                    "none".to_owned()
                } else {
                    outcome
                        .published
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let message = format!(
                    "published: {paths}; not registered; {} failed: {}",
                    failure.step, failure.cause,
                );
                return Err(if outcome.published.is_empty() {
                    Error::Workspace(message)
                } else {
                    Error::Partial(message)
                });
            }
            println!("{}", outcome.id);
        }
        TestCommand::Register {
            input,
            answer,
            no_answer,
            id,
        } => {
            let registration = finish(store.register(
                &guard,
                &RegisterRequest {
                    current_dir: cwd,
                    input,
                    answer,
                    no_answer,
                    id,
                },
            ))?;
            if let Some(answer) = registration.inferred_answer {
                crate::stderrln!("cpf: using sibling answer {answer}");
            }
            println!("{}", registration.id);
        }
        TestCommand::Enable { id } => {
            finish(store.set_enabled(&guard, &id, true))?;
            println!("test {id}: enabled");
        }
        TestCommand::Disable { id } => {
            finish(store.set_enabled(&guard, &id, false))?;
            println!("test {id}: disabled");
        }
        TestCommand::Ls => unreachable!("listing returned before lock acquisition"),
    }
    Ok(())
}
