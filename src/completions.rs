//! Dynamic, read-only shell completion. No command execution or storage admission.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use clap::CommandFactory;
use clap_complete::engine::{ArgValueCompleter, CompletionCandidate};
use clap_complete::env::{Bash, EnvCompleter, Fish, Shells, Zsh};

use crate::completion_values::Kind;

const ENV: &str = "COMPLETE";
const SHELLS: Shells<'static> = Shells(&[&Bash, &Zsh, &Fish]);

/// Supported Unix-style shell registrations (also available on Windows).
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
}
impl Shell {
    fn adapter(self) -> &'static dyn EnvCompleter {
        match self {
            Self::Bash => &Bash,
            Self::Zsh => &Zsh,
            Self::Fish => &Fish,
        }
    }
}

/// Keep clap's enum candidates while adding usage to unknown-shell errors.
#[derive(Clone, Debug)]
pub(crate) struct ShellParser;

impl clap::builder::TypedValueParser for ShellParser {
    type Value = Shell;

    fn parse_ref(
        &self,
        cmd: &clap::Command,
        arg: Option<&clap::Arg>,
        value: &OsStr,
    ) -> Result<Shell, clap::Error> {
        clap::builder::EnumValueParser::<Shell>::new()
            .parse_ref(cmd, arg, value)
            .map_err(|mut error| {
                error.insert(
                    clap::error::ContextKind::Usage,
                    clap::error::ContextValue::StyledStr(cmd.clone().render_usage()),
                );
                error
            })
    }

    fn possible_values(
        &self,
    ) -> Option<Box<dyn Iterator<Item = clap::builder::PossibleValue> + '_>> {
        use clap::ValueEnum;
        Some(Box::new(
            Shell::value_variants()
                .iter()
                .filter_map(|shell| shell.to_possible_value()),
        ))
    }
}

/// Run before color parsing, stream setup, supervisors or workers. A failed
/// completion is empty and successful from the shell's point of view.
pub fn complete_env() -> bool {
    if !std::env::var_os(ENV).is_some_and(|value| !value.is_empty() && value != "0") {
        return false;
    }
    let cwd = std::env::current_dir().ok();
    let contests_only = std::env::args_os().any(|arg| arg == "--contest");
    let _ = clap_complete::CompleteEnv::with_factory(|| command(cwd.clone(), contests_only))
        .shells(SHELLS)
        .bin("cpf")
        .completer("cpf")
        .try_complete(std::env::args_os(), cwd.as_deref());
    true
}

/// Emit exactly the registration used by CompleteEnv, always calling `cpf`.
pub(crate) fn register(shell: Shell) -> Result<(), crate::error::Error> {
    shell
        .adapter()
        .write_registration(ENV, "cpf", "cpf", "cpf", &mut std::io::stdout().lock())
        .map_err(|error| {
            crate::error::Error::Workspace(format!("cannot write completions: {error}"))
        })
}

// Attach only to the dynamic command tree. Ordinary CLI parsing is unchanged.
fn command(cwd: Option<PathBuf>, contests_only: bool) -> clap::Command {
    fn attach(cmd: &mut clap::Command, path: &str, cwd: &Option<PathBuf>, contests_only: bool) {
        // mut_arg removes and appends its argument, which changes implicit
        // positional indices. Map in place to preserve the ordinary CLI order.
        *cmd = std::mem::take(cmd).mut_args(|arg| {
            let kind = crate::completion_values::kind(path, arg.get_id().as_str());
            if let Some(kind) = kind {
                let cwd = cwd.clone();
                arg.add(ArgValueCompleter::new(move |prefix: &OsStr| {
                    candidates(cwd.as_deref(), contests_only, kind, prefix)
                }))
            } else {
                arg
            }
        });
        for child in cmd.get_subcommands_mut() {
            let path = if path.is_empty() {
                child.get_name().to_owned()
            } else {
                format!("{path} {}", child.get_name())
            };
            attach(child, &path, cwd, contests_only);
        }
    }
    let mut cmd = crate::cli::Cli::command();
    attach(&mut cmd, "", &cwd, contests_only);
    cmd
}

fn candidates(
    cwd: Option<&Path>,
    contests_only: bool,
    kind: Kind,
    prefix: &OsStr,
) -> Vec<CompletionCandidate> {
    let Some(prefix) = prefix.to_str() else {
        return Vec::new();
    };
    crate::completion_values::candidates(cwd, contests_only, kind)
        .into_iter()
        .filter(|candidate| candidate.value.starts_with(prefix))
        .map(|candidate| {
            CompletionCandidate::new(candidate.value).help(candidate.shell_help.map(Into::into))
        })
        .collect()
}

#[cfg(test)]
#[path = "../tests/completion_support/mod.rs"]
pub(crate) mod support;

#[cfg(test)]
mod tests {
    use super::*;
    use support::{archived, workspace, write};

    fn complete(dir: &Path, kind: Kind, prefix: &str) -> Vec<String> {
        candidates(Some(dir), false, kind, OsStr::new(prefix))
            .into_iter()
            .map(|candidate| candidate.get_value().to_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn problem_forms_contests_archives_and_prefixes() {
        let dir = workspace();
        let (_archive, archived_path) = archived(&dir);
        let names = complete(&dir.0, Kind::Problems, "");
        for name in [
            "alpha",
            "local:alpha",
            "atcoder-abc300_a",
            "atcoder:abc300_a",
            "round/A",
        ] {
            assert!(names.contains(&name.to_owned()), "{names:?}");
        }
        assert!(!names.iter().any(|name| name.contains("retired")));
        assert_eq!(complete(&dir.0, Kind::Problems, "al"), ["alpha"]);
        assert_eq!(complete(&dir.0, Kind::Contests, ""), ["round"]);
        assert!(complete(&dir.0, Kind::Objects, "contest:").contains(&"contest:round".into()));
        let snapshots = complete(&dir.0, Kind::Snapshots, "");
        assert!(
            snapshots.contains(&support::SNAPSHOT.into()),
            "{snapshots:?}"
        );
        assert!(snapshots.contains(&archived_path), "{snapshots:?}");
        assert_eq!(
            complete(&dir.0, Kind::Snapshots, &archived_path).as_slice(),
            std::slice::from_ref(&archived_path)
        );
        write(
            Path::new(&archived_path),
            "summary.json",
            &" ".repeat(65_537),
        );
        assert!(complete(&dir.0, Kind::Snapshots, "p-").is_empty());
        write(Path::new(&archived_path), "summary.json", "{");
        assert!(complete(&dir.0, Kind::Snapshots, "p-").is_empty());
    }

    #[test]
    fn tags_profiles_cases_and_tabs() {
        let dir = workspace();
        assert_eq!(complete(&dir.0, Kind::Tags, ""), ["dp", "graphs", "math"]);
        let descriptions = candidates(Some(&dir.0), false, Kind::Tags, OsStr::new("dp"));
        assert_eq!(descriptions[0].get_help().unwrap().to_string(), "2 entries");
        // Supply an explicit environment for the unit test rather than mutate
        // the process environment shared with other Rust test threads.
        let selected = crate::selection::resolve(&dir.0, &dir.0, None).unwrap();
        let mut request = crate::workspace_files::request(&dir.0, &dir.0, &selected.dir, None);
        request.environment = crate::config::Environment {
            home: Some(dir.path("user")),
            xdg_config_home: Some(dir.path("user").into_os_string()),
            appdata: Some(dir.path("user").into_os_string()),
        };
        let loaded = crate::config::load_config(&request);
        assert!(!loaded.has_errors(), "{:?}", loaded.diagnostics());
        let profiles = loaded.merged().language("cpp").unwrap().profiles().unwrap();
        for name in ["quick", "user-profile"] {
            assert!(profiles.contains_key(name), "{profiles:?}");
        }
        let names = complete(&dir.0, Kind::Profiles, "");
        assert!(names.contains(&"quick".into()), "{names:?}");
        assert!(!names.contains(&"python-only".into()));
        assert_eq!(complete(&dir.0, Kind::Cases, ""), ["disabled", "sample-1"]);
        assert_eq!(complete(&dir.0, Kind::TabNumbers, ""), ["1", "2"]);
        let targets = complete(&dir.0, Kind::TabTargets, "");
        assert!(
            targets.contains(&"1".into())
                && targets.contains(&"alpha".into())
                && targets.contains(&"contest:round".into())
        );
        let tabs = candidates(Some(&dir.0), true, Kind::TabsAdd, OsStr::new(""));
        let tabs = tabs.iter().map(|c| c.get_value()).collect::<Vec<_>>();
        assert!(tabs.contains(&OsStr::new("round")));
        assert!(!tabs.contains(&OsStr::new("alpha")));
    }

    #[test]
    fn other_configured_objects_and_site_layout() {
        let dir = workspace();
        assert!(complete(&dir.0, Kind::Languages, "c").contains(&"cpp".into()));
        write(
            &dir.0,
            "cpforge.toml",
            "schema=1\n[commands.greet]\nargv=['echo','hello']\n[archive.profiles.mine]\nkeep=['metadata']\n",
        );
        assert_eq!(complete(&dir.0, Kind::Commands, "gr"), ["greet"]);
        assert_eq!(complete(&dir.0, Kind::KeepProfiles, "mi"), ["mine"]);
        write(&dir.0, ".cpforge/layout.toml", "schema=1\nlayout='site'\n");
        std::fs::create_dir_all(dir.path("problems/local")).unwrap();
        std::fs::rename(dir.path("problems/alpha"), dir.path("problems/local/alpha")).unwrap();
        std::fs::create_dir_all(dir.path("problems/atcoder")).unwrap();
        std::fs::rename(
            dir.path("problems/atcoder-abc300_a"),
            dir.path("problems/atcoder/abc300_a"),
        )
        .unwrap();
        std::fs::create_dir_all(dir.path("contests/local")).unwrap();
        std::fs::rename(dir.path("contests/round"), dir.path("contests/local/round")).unwrap();
        assert_eq!(complete(&dir.0, Kind::Problems, "round/"), ["round/A"]);
        assert_eq!(complete(&dir.0, Kind::Problems, "al"), ["alpha"]);
    }

    #[test]
    fn missing_malformed_and_invalid_inputs_are_empty() {
        let outside = support::Directory::new();
        for kind in [
            Kind::Problems,
            Kind::Objects,
            Kind::Contests,
            Kind::TabsAdd,
            Kind::TabTargets,
            Kind::TabNumbers,
            Kind::Tags,
            Kind::Profiles,
            Kind::Cases,
            Kind::Commands,
            Kind::Languages,
            Kind::KeepProfiles,
            Kind::Snapshots,
        ] {
            assert!(complete(&outside.0, kind, "").is_empty(), "{kind:?}");
        }
        let dir = workspace();
        write(&dir.0, "problems/broken/problem.toml", "schema=[");
        assert!(complete(&dir.0, Kind::Problems, "broken").is_empty());
        write(&dir.0, "contests/broken/contest.toml", "schema=[");
        assert!(complete(&dir.0, Kind::Contests, "broken").is_empty());
        write(&dir.0, ".cpforge/tabs.toml", "schema=[");
        assert!(complete(&dir.0, Kind::TabNumbers, "").is_empty());
        write(&dir.0, "problems/alpha/tests.toml", "schema=[");
        assert!(complete(&dir.0, Kind::Cases, "").is_empty());
        write(&dir.0, "cpforge.toml", "schema=[");
        assert!(complete(&dir.0, Kind::Profiles, "").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn linked_directories_are_not_completed() {
        use std::os::unix::fs::symlink;
        let dir = workspace();
        write(
            &dir.0,
            "elsewhere/problem.toml",
            "schema=1\n[problem]\nid='local:linked'\n",
        );
        symlink(dir.path("elsewhere"), dir.path("problems/linked")).unwrap();
        assert!(complete(&dir.0, Kind::Problems, "linked").is_empty());

        std::fs::rename(dir.path("problems"), dir.path("saved-problems")).unwrap();
        symlink(dir.path("saved-problems"), dir.path("problems")).unwrap();
        assert!(complete(&dir.0, Kind::Problems, "").is_empty());

        let dir = workspace();
        write(&dir.0, ".cpforge/layout.toml", "schema=1\nlayout='site'\n");
        std::fs::rename(dir.path("problems"), dir.path("saved-problems")).unwrap();
        std::fs::create_dir(dir.path("problems")).unwrap();
        symlink(dir.path("saved-problems"), dir.path("problems/local")).unwrap();
        assert!(complete(&dir.0, Kind::Problems, "").is_empty());
    }

    #[test]
    fn large_inventory_keeps_all_names_and_tag_counts() {
        let dir = workspace();
        for n in 0..300 {
            write(
                &dir.0,
                &format!("problems/bulk-{n:03}/problem.toml"),
                &format!("schema=1\n[problem]\nid='local:bulk-{n:03}'\ntags=['bulk']\n"),
            );
        }
        write(&dir.0, "problems/bulk-broken/problem.toml", "schema=[");
        let names = complete(&dir.0, Kind::Problems, "bulk-");
        assert_eq!(names.len(), 300);
        assert_eq!(names.first().unwrap(), "bulk-000");
        assert_eq!(names.last().unwrap(), "bulk-299");
        assert_eq!(complete(&dir.0, Kind::Problems, "local:bulk-").len(), 300);
        let tags = candidates(Some(&dir.0), false, Kind::Tags, OsStr::new("bulk"));
        assert_eq!(tags[0].get_help().unwrap().to_string(), "300 entries");
        assert!(!dir.path(".cpforge/lock").exists());
    }

    #[test]
    fn dynamic_tree_keeps_static_config_keys_and_all_arguments_have_help() {
        fn check(cmd: &clap::Command, ordinary: &clap::Command) {
            let positions = |command: &clap::Command| {
                command
                    .get_arguments()
                    .map(|arg| (arg.get_id().to_string(), arg.get_index()))
                    .collect::<Vec<_>>()
            };
            assert_eq!(positions(cmd), positions(ordinary), "{}", cmd.get_name());
            for arg in cmd.get_arguments().filter(|arg| !arg.is_hide_set()) {
                assert!(
                    arg.get_help().is_some() || arg.get_long_help().is_some(),
                    "{}: {}",
                    cmd.get_name(),
                    arg.get_id()
                );
            }
            for child in cmd.get_subcommands().filter(|child| !child.is_hide_set()) {
                assert!(child.get_about().is_some(), "{}", child.get_name());
                check(child, ordinary.find_subcommand(child.get_name()).unwrap());
            }
        }
        let mut cmd = command(None, false);
        cmd.build();
        let mut ordinary = crate::cli::Cli::command();
        ordinary.build();
        check(&cmd, &ordinary);
        let keys = clap_complete::engine::complete(
            &mut cmd,
            ["cpf", "config", "show", "ui."].map(Into::into).to_vec(),
            3,
            None,
        )
        .unwrap();
        assert_eq!(
            keys.iter()
                .map(|key| key.get_value().to_str().unwrap())
                .collect::<Vec<_>>(),
            ["ui.keys", "ui.theme"]
        );
    }
    #[test]
    fn shared_values_add_palette_details_without_changing_shell_help() {
        let dir = workspace();
        let mut report: serde_json::Value =
            serde_json::from_slice(include_bytes!("report/wire/fixtures/passing.json")).unwrap();
        report["problem"]["identity"] = "local:alpha".into();
        report["problem"]["name"] = "alpha".into();
        report["problem"]["dir"] = "problems/alpha".into();
        let job = report["job"]["id"].as_str().unwrap().to_owned();
        write(
            &dir.0,
            &format!(".cpforge/runs/{job}/report.json"),
            &report.to_string(),
        );
        // The existing catalog id is also the test's label. Add a matching
        // entry to check the persisted verdict without changing shell help.
        write(
            &dir.0,
            "problems/alpha/tests.toml",
            "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\norigin='custom'\nenabled=true\n",
        );
        let fact = crate::storage::facts::FactRecord {
            epoch: crate::storage::job::Epoch::parse("0123456789abcdef0123456789abcdef").unwrap(),
            n: 1,
            job: crate::storage::job::JobId::parse(&job).unwrap(),
            finished_at: "2026-01-01T00:00:00.000Z".into(),
            verdict: crate::report::JobVerdict::Passed,
            source: [0; 32],
            tests: [0; 32],
            judge: None,
            capture_check: crate::jobs::CaptureCheck::Checked,
        };
        write(
            &dir.0,
            ".cpforge/facts/alpha/solution.toml",
            std::str::from_utf8(&fact.encode()).unwrap(),
        );
        let problems = crate::completion_values::candidates(Some(&dir.0), false, Kind::Problems);
        let problem = problems
            .iter()
            .find(|value| value.value == "alpha")
            .unwrap();
        assert_eq!(problem.description, "Alpha title · new");
        assert_eq!(problem.shell_help.as_deref(), Some("Alpha title"));
        let cases = crate::completion_values::candidates(Some(&dir.0), false, Kind::Cases);
        assert!(
            cases[0]
                .description
                .contains("tests/a.in · enabled · passed"),
            "{cases:?}"
        );
        assert_eq!(cases[0].shell_help.as_deref(), Some("Test"));
        let shell = candidates(Some(&dir.0), false, Kind::Cases, OsStr::new("a"));
        assert_eq!(shell[0].get_value(), OsStr::new("a"));
        assert_eq!(shell[0].get_help().unwrap().to_string(), "Test");
        write(
            &dir.0,
            "problems/alpha/problem.toml",
            "schema=1\n[problem]\nid='local:alpha'\ntitle=''\n",
        );
        let empty_title = candidates(Some(&dir.0), false, Kind::Problems, OsStr::new("al"));
        assert_eq!(
            empty_title[0].get_help().map(ToString::to_string),
            Some(String::new())
        );
        assert_eq!(
            crate::completion_values::candidates(None, false, Kind::ConfigKeys)
                .iter()
                .map(|value| value.value.as_str())
                .collect::<Vec<_>>(),
            ["ui.keys", "ui.theme"]
        );
    }
}
