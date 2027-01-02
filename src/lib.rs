//! CLI foundation for cpforge.

/// Write a diagnostic line without letting stderr failures affect the command.
#[macro_export]
macro_rules! stderrln {
    ($($arg:tt)*) => {{
        use ::std::io::Write as _;
        let text = ::std::format!($($arg)*);
        let _ = ::std::writeln!(::std::io::stderr().lock(), "{}", $crate::color::diagnostic(&text));
    }};
}

// Share integration fixtures with portable library tests.
#[cfg(test)]
extern crate self as cpforge;

mod active_link;
mod add;
pub mod archive;
pub mod build;
mod cache_commands;
pub mod cancel_signals;
pub mod cli;
pub mod color;
pub mod compare;
mod completion_values;
pub mod completions;
pub mod config;
mod config_commands;
pub mod contests;
mod debug_doctor;
pub mod debugger;
mod edit;
mod editor;
pub mod error;
pub mod exec;
pub mod exit;
pub mod fetch;
mod fetch_command;
mod fsck;
mod hooks;
pub mod http;
pub mod human;
pub mod job_command;
pub mod jobs;
pub mod judge_limits;
mod list;
mod listen;
pub mod names;
mod notes;
mod organisation;
mod organisation_dates;
mod organisation_read;
pub mod process;
pub mod progress;
pub mod query;
pub mod report;
mod search;
pub mod selection;
pub mod sites;
mod status;
pub mod storage;
mod stress_list;
mod submit;
pub mod supervisor;
mod tabs;
mod test_commands;
pub mod tests_store;
pub mod transport;
#[cfg(feature = "ui")]
pub mod ui;
pub mod watch;
mod watch_command;
mod watch_inputs;
mod workspace;
mod workspace_commands;
mod workspace_files;

use clap::error::ErrorKind;

use crate::{
    cli::{Cli, Command},
    error::Error,
};

/// Run the parsed CLI.
pub fn run(mut cli: Cli) -> Result<exit::ExitCode, Error> {
    let _layout = workspace::layout::Scope::enter();
    cli.resolve_debug();
    cli.validate_surfaces()?;
    if cli.problem.is_some() && matches!(&cli.command, Some(Command::Switch { .. })) {
        return Err(crate::cli::usage_error(
            ErrorKind::ArgumentConflict,
            "--problem cannot be used with switch",
        )
        .into());
    }
    // Restore refuses invalid roots as configuration errors (§3.1). The
    // archive readers report root findings and continue instead (§8).
    if let Some(Command::Restore { root, .. }) = cli.command.as_ref() {
        for path in root {
            archive::validate_root(path)?;
        }
    }
    match cli.command {
        Some(Command::Completions { shell }) => {
            return completions::register(shell).map(|()| exit::ExitCode::Success);
        }
        #[cfg(feature = "ui")]
        Some(Command::Ui {
            ascii,
            reference,
            judge,
        }) => {
            return ui::run(reference.or(cli.problem), cli.config, ascii, judge);
        }
        Some(Command::Fetch(args)) => return fetch_command::run(args, cli.config),
        Some(Command::Listen(args)) => return listen::run(args, cli.config),
        Some(Command::Contests(args)) => return contests::run(args, cli.config),
        Some(Command::Tabs(args)) => return tabs::run(args, cli.config),
        Some(Command::Archive(args)) => return archive::run(args, cli.config),
        Some(Command::Restore {
            snapshot,
            into,
            partial,
            root,
            json,
        }) => {
            return archive::restore::run(snapshot, into, partial, root, json, cli.config);
        }
        Some(Command::Quarantine { command }) => {
            return archive::quarantine::run(command, cli.config);
        }
        Some(Command::SubmitPrep(mut args)) => {
            args.cache.judge = args.judge_policy;
            return submit::run(args, cli.problem.as_deref(), cli.config);
        }
        Some(Command::Ls(args)) => return list::run(args, cli.config),
        Some(Command::Search(args)) => return search::run(args, cli.config),
        Some(Command::Tag(args)) => {
            return organisation::run(&args.target, organisation::Operation::Tag(&args.tags), None)
                .map(|()| exit::ExitCode::Success);
        }
        Some(Command::Untag(args)) => {
            return organisation::run(
                &args.target,
                organisation::Operation::Untag(&args.tags),
                None,
            )
            .map(|()| exit::ExitCode::Success);
        }
        Some(Command::Mark { target, status }) => {
            return organisation::run(&target, organisation::Operation::Mark(&status), cli.config)
                .map(|()| exit::ExitCode::Success);
        }
        Some(Command::Notes {
            reference,
            path,
            json,
        }) => return notes::run(reference.as_deref(), cli.problem.as_deref(), path, json),
        Some(Command::Config { command }) => {
            return config_commands::run(command, cli.problem.as_deref(), cli.config);
        }
        Some(Command::Edit { reference, path }) => {
            return edit::run(
                reference.as_deref(),
                cli.problem.as_deref(),
                path,
                cli.config,
            );
        }
        Some(Command::Cache {
            command: cli::CacheCommand::Clear { json },
        }) => {
            return cache_commands::clear(json, cli.config);
        }
        Some(Command::Prune) => return cache_commands::prune(cli.config),
        Some(Command::Debug(args)) => {
            return debugger::run(args, cli.problem.as_deref(), cli.config).map(|status| {
                if status == 0 {
                    exit::ExitCode::Success
                } else {
                    exit::ExitCode::Failed
                }
            });
        }
        Some(Command::Doctor) => {
            return config_commands::doctor(cli.problem.as_deref(), cli.config);
        }

        Some(Command::Cmd {
            debug: _,
            cache,
            name,
            profile,
            machine,
            extra,
        }) => {
            return job_command::run_with_cache_config(
                &job_command::NamedCommand { name, extra },
                cli.problem.as_deref(),
                profile,
                machine,
                cli.config,
                cache,
            );
        }
        Some(Command::Build {
            debug: _,
            profile,
            machine,
            cache,
        }) => {
            return job_command::run_with_cache_config(
                &job_command::BuildCommand,
                cli.problem.as_deref(),
                profile,
                machine,
                cli.config,
                cache,
            );
        }
        Some(Command::Run {
            debug: _,
            profile,
            deadline,
            mut cache,
            judge_policy,
        }) => {
            cache.judge = judge_policy;
            // Raw mode does not flatten machine options: clap rejects them (2).
            return job_command::run_with_cache_config(
                &job_command::RunCommand { deadline },
                cli.problem.as_deref(),
                profile,
                transport::MachineArgs::default(),
                cli.config,
                cache,
            );
        }
        Some(Command::Stress(mut args)) => {
            args.cache.judge = args.judge_policy;
            args.validate_playback()?;
            if let Some(cli::StressCommand::Ls { json }) = &args.command {
                return stress_list::run(cli.problem.as_deref(), *json);
            }
            let command = job_command::StressSearch::new(&args);
            return job_command::run_with_cache_config(
                &command,
                cli.problem.as_deref(),
                args.profile,
                args.machine,
                cli.config,
                args.cache,
            );
        }
        Some(Command::InteractorTest {
            debug: _,
            mut cache,
            judge_policy,
            cases,
            profile,
            deadline,
            replay_transcript,
            eager,
            machine,
        }) => {
            cache.judge = judge_policy;
            if let Some(selector) = replay_transcript {
                return job_command::interactor_playback(
                    selector,
                    eager,
                    deadline,
                    cli.problem.as_deref(),
                    profile,
                    cli.config,
                    cache,
                    machine,
                );
            }
            return job_command::interactor_test(
                cases,
                deadline,
                cli.problem.as_deref(),
                profile,
                cli.config,
                cache,
            );
        }
        Some(Command::Test {
            debug: _,
            jobs,
            mut cache,
            judge_policy,
            playback,
            command,
            rerun,
            watch,
            cases,
            profile,
            deadline,
            machine,
        }) => {
            cache.judge = judge_policy;
            if jobs.unwrap_or(1) > 1 && playback.replay_transcript.is_some() {
                return Err(crate::cli::usage_error(
                    ErrorKind::ArgumentConflict,
                    "--jobs greater than 1 conflicts with --replay-transcript",
                )
                .into());
            }
            if let Some(command) = command {
                if judge_policy != crate::config::judge_limits::Overrides::default()
                    || jobs.is_some()
                    || watch
                    || rerun.is_some()
                    || !cases.is_empty()
                    || profile.is_some()
                    || deadline.is_some()
                    || playback.request().is_some()
                {
                    return Err(crate::cli::usage_error(
                        ErrorKind::ArgumentConflict,
                        "test job flags, including transcript playback, conflict with catalog subcommands",
                    )
                    .into());
                }
                return test_commands::run(cli.problem.as_deref(), command, machine, cli.config)
                    .map(|()| exit::ExitCode::Success);
            }
            let command = job_command::TestRunCommand::with_rerun(cases, deadline, rerun)?
                .with_playback(playback.request())
                .with_jobs(jobs.unwrap_or(1));
            if watch {
                return watch_command::run(
                    &command,
                    cli.problem.as_deref(),
                    profile,
                    cli.config,
                    cache,
                );
            }
            return job_command::run_with_cache_config(
                &command,
                cli.problem.as_deref(),
                profile,
                machine,
                cli.config,
                cache,
            );
        }
        Some(Command::Status {
            reference,
            all,
            json,
            filters,
        }) => {
            if cli.problem.is_some() && (reference.is_some() || all) {
                return Err(crate::cli::usage_error(
                    ErrorKind::ArgumentConflict,
                    "--problem cannot be combined with a status reference or --all",
                )
                .into());
            }
            return status::run(
                reference.as_deref(),
                all,
                json,
                cli.problem.as_deref(),
                cli.config,
                &filters,
            );
        }
        Some(Command::Adopt { path }) => {
            return workspace_commands::adopt(&path, cli.problem.as_deref(), cli.config);
        }
        Some(Command::Ignore { pattern }) => {
            return workspace_commands::ignore(&pattern);
        }
        Some(Command::Fsck { apply }) => {
            return fsck::run(apply, cli.config);
        }
        Some(Command::Clean { apply }) => {
            return workspace_commands::clean(apply);
        }
        Some(Command::Gitignore { write }) => {
            return workspace_commands::gitignore(write);
        }
        Some(Command::Current { path }) => {
            return selection::current(cli.problem.as_deref(), path)
                .map(|()| exit::ExitCode::Success);
        }
        Some(Command::Switch { reference }) => {
            return selection::switch_command(reference.as_deref(), cli.config);
        }
        Some(Command::Layout { layout, apply }) => {
            return workspace::migration::run(layout.as_deref(), apply);
        }
        Some(Command::Init { path }) => {
            return workspace::init(&path).map(|()| exit::ExitCode::Success);
        }
        Some(Command::Add {
            name,
            contest,
            label,
            language,
            title,
            template,
            no_template,
        }) => {
            return add::add(
                &name,
                contest.as_deref(),
                label.as_deref(),
                language.as_deref(),
                &add::Options {
                    title,
                    template,
                    no_template,
                    config_path: cli.config,
                },
            )
            .map(|()| exit::ExitCode::Success);
        }
        None => {}
    }
    let help = color::missing_command_help();
    Err(crate::cli::usage_error(ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand, help).into())
}
