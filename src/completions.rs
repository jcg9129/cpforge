//! Dynamic, read-only shell completion. No command execution or storage admission.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use clap::CommandFactory;
use clap_complete::engine::{ArgValueCompleter, CompletionCandidate};
use clap_complete::env::{Bash, EnvCompleter, Fish, Shells, Zsh};
use toml_edit::{DocumentMut, Item};

use crate::names::ProblemIdentity;
use crate::storage::{self, Record};
use crate::workspace::layout::{self, Layout};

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

#[derive(Clone, Copy, Debug)]
enum Kind {
    Problems,
    Objects,
    Contests,
    TabsAdd,
    TabTargets,
    TabNumbers,
    Tags,
    Profiles,
    Cases,
    Commands,
    Languages,
    KeepProfiles,
    Snapshots,
}

// Attach only to the dynamic command tree. Ordinary CLI parsing is unchanged.
fn command(cwd: Option<PathBuf>, contests_only: bool) -> clap::Command {
    fn attach(cmd: &mut clap::Command, path: &str, cwd: &Option<PathBuf>, contests_only: bool) {
        // mut_arg removes and appends its argument, which changes implicit
        // positional indices. Map in place to preserve the ordinary CLI order.
        *cmd = std::mem::take(cmd).mut_args(|arg| {
            let kind = match (path, arg.get_id().as_str()) {
                (_, "problem") => Some(Kind::Problems),
                (_, "profile") => Some(Kind::Profiles),
                (_, "cases") => Some(Kind::Cases),
                (_, "tag" | "tags") => Some(Kind::Tags),
                (_, "contest") if path != "tabs add" => Some(Kind::Contests),
                ("switch" | "ui" | "notes" | "edit", "reference") => Some(Kind::Problems),
                ("status" | "fetch", "reference") => Some(Kind::Objects),
                ("tag" | "untag" | "archive", "target") => Some(Kind::Objects),
                ("mark", "target") => Some(Kind::Problems),
                ("tabs add", "references") => Some(Kind::TabsAdd),
                ("tabs rm", "targets") => Some(Kind::TabTargets),
                ("tabs move" | "tabs go", "n" | "m") => Some(Kind::TabNumbers),
                ("test enable" | "test disable", "id") => Some(Kind::Cases),
                ("cmd", "name") => Some(Kind::Commands),
                ("add", "language") => Some(Kind::Languages),
                ("archive", "keep_profile") => Some(Kind::KeepProfiles),
                ("restore", "snapshot") => Some(Kind::Snapshots),
                _ => None,
            };
            if let Some(kind) = kind {
                let cwd = cwd.clone();
                arg.add(ArgValueCompleter::new(move |prefix: &OsStr| {
                    candidates(cwd.as_deref(), contests_only, kind, prefix)
                }))
            } else if path == "config show" && arg.get_id().as_str() == "key" {
                arg.add(ArgValueCompleter::new(|prefix: &OsStr| {
                    let prefix = prefix.to_string_lossy();
                    ["ui.keys", "ui.theme"]
                        .into_iter()
                        .filter(|key| key.starts_with(prefix.as_ref()))
                        .map(CompletionCandidate::new)
                        .collect::<Vec<_>>()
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
    let Some(cwd) = cwd else { return Vec::new() };
    let Ok(root) = crate::workspace::find_root(cwd) else {
        return Vec::new();
    };
    let _scope = layout::Scope::enter();
    let Ok(layout) = Layout::read(&root) else {
        return Vec::new();
    };
    let mut values = BTreeMap::<String, String>::new();
    match kind {
        Kind::Problems | Kind::Objects | Kind::TabsAdd | Kind::TabTargets | Kind::Tags => {
            let problems = if matches!(kind, Kind::TabsAdd) && contests_only {
                Vec::new()
            } else {
                problems(&root, layout)
            };
            if matches!(kind, Kind::Tags) {
                let mut counts = BTreeMap::<String, usize>::new();
                for problem in problems {
                    for tag in problem.tags {
                        *counts.entry(tag).or_default() += 1;
                    }
                }
                for (_, doc) in contests(&root, layout) {
                    count_tags(doc.get("tags"), &mut counts);
                }
                values.extend(
                    counts
                        .into_iter()
                        .map(|(tag, count)| (tag, format!("{count} entries"))),
                );
            } else {
                let ids = problems
                    .iter()
                    .map(|p| p.identity.to_string())
                    .collect::<BTreeSet<_>>();
                for problem in problems {
                    values.insert(problem.identity.name().to_string(), problem.title.clone());
                    values.insert(problem.identity.to_string(), problem.title);
                }
                for (contest, doc) in contests(&root, layout) {
                    if let Some(members) = doc.get("problem").and_then(Item::as_array_of_tables) {
                        for member in members {
                            if let (Some(id), Some(label)) = (
                                member.get("id").and_then(Item::as_str),
                                member.get("label").and_then(Item::as_str),
                            ) {
                                if ids.contains(id) {
                                    let help = values.get(id).cloned().unwrap_or_else(|| id.into());
                                    values.insert(format!("{contest}/{label}"), help);
                                }
                            }
                        }
                    }
                    if !matches!(kind, Kind::Problems) {
                        let help = title(doc.get("contest"), "Workspace contest");
                        values.insert(format!("contest:{contest}"), help.clone());
                        if matches!(kind, Kind::TabsAdd) {
                            values.insert(contest, help);
                        }
                    }
                }
                if matches!(kind, Kind::TabTargets) {
                    tab_numbers(&root, &mut values);
                }
            }
        }
        Kind::Contests => {
            for (name, doc) in contests(&root, layout) {
                values.insert(name, title(doc.get("contest"), "Workspace contest"));
            }
        }
        Kind::TabNumbers => tab_numbers(&root, &mut values),
        Kind::Cases => {
            if let Ok(selected) = crate::selection::resolve(&root, cwd, None) {
                if let Record::Valid(catalog) =
                    crate::tests_store::read_catalog(&selected.dir.join("tests.toml"))
                {
                    values.extend(catalog.entries.into_iter().map(|entry| {
                        (
                            entry.id.to_string(),
                            if entry.enabled {
                                "Test"
                            } else {
                                "Disabled test"
                            }
                            .into(),
                        )
                    }));
                }
            }
        }
        Kind::Profiles
        | Kind::Commands
        | Kind::Languages
        | Kind::KeepProfiles
        | Kind::Snapshots => {
            let mut request = crate::workspace_files::request(&root, cwd, &root, None);
            request.problem_file = None;
            if let Ok(selected) = crate::selection::resolve(&root, cwd, None) {
                request = selected.config_request(request);
            } else if matches!(kind, Kind::Profiles) {
                return Vec::new();
            }
            let loaded = crate::config::load_config(&request);
            if loaded.has_errors() {
                return Vec::new();
            }
            match kind {
                Kind::Profiles => {
                    if let Ok(target) = loaded.target() {
                        if let Some(profiles) = loaded
                            .merged()
                            .language(&target.language.value)
                            .and_then(|lang| lang.profiles())
                        {
                            values.extend(profiles.keys().map(|name| {
                                (name.clone(), format!("{} profile", target.language.value))
                            }));
                        }
                    }
                }
                Kind::Commands => {
                    if let Some(commands) = loaded.merged().commands() {
                        values.extend(
                            commands
                                .keys()
                                .map(|name| (name.clone(), "Configured command".into())),
                        );
                    }
                }
                Kind::Languages => {
                    if let Some(languages) = loaded.merged().languages() {
                        values.extend(
                            languages
                                .keys()
                                .map(|name| (name.clone(), "Language".into())),
                        );
                    }
                }
                Kind::KeepProfiles => {
                    if let Some(profiles) = loaded
                        .merged()
                        .at(&["archive", "profiles"])
                        .and_then(|node| node.table())
                    {
                        values.extend(
                            profiles
                                .keys()
                                .map(|name| (name.clone(), "Archive keep profile".into())),
                        );
                    }
                }
                Kind::Snapshots => snapshots(&root, &loaded, &mut values),
                _ => {}
            }
        }
    }
    values
        .into_iter()
        .filter(|(value, _)| value.starts_with(prefix))
        .map(|(value, help)| CompletionCandidate::new(value).help(Some(help.into())))
        .collect()
}

fn title(fields: Option<&Item>, fallback: &str) -> String {
    fields
        .and_then(|fields| fields.get("title"))
        .and_then(Item::as_str)
        .unwrap_or(fallback)
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned()
}

struct Problem {
    identity: ProblemIdentity,
    title: String,
    tags: Vec<String>,
}

// Layout enumeration is linear; the ordinary organisation reader additionally
// checks every sibling against every name. Completion needs just bound records.
fn records<T: Send>(
    root: &Path,
    tree: &str,
    layout: Layout,
    file: &str,
    decode: impl Fn(&Path, &DocumentMut) -> Option<T> + Sync,
) -> Vec<T> {
    // Native strings compare directly; Path's Ord repeatedly walks the shared
    // workspace ancestors. Compute each collision key just once, too.
    let mut keys = BTreeMap::<(OsString, String), usize>::new();
    let paths = layout::unordered_entries(root, tree, layout)
        .paths
        .into_iter()
        .filter_map(|path| {
            let key = (
                path.parent()?.as_os_str().to_owned(),
                crate::names::collision_key(path.file_name()?.to_str()?),
            );
            *keys.entry(key.clone()).or_default() += 1;
            Some((path, key))
        })
        .collect::<Vec<_>>();
    let paths = paths
        .into_iter()
        .filter(|(_, key)| keys.get(key) == Some(&1))
        .map(|(path, _)| path)
        .collect::<Vec<_>>();
    let read = |paths: &[PathBuf]| {
        let _scope = layout::Scope::enter();
        let mut result = Vec::new();
        for path in paths {
            // entries already checks the tree and each structural group.
            // Inspect the child once instead of repeating ancestor checks.
            if !std::fs::symlink_metadata(path)
                .is_ok_and(|meta| meta.is_dir() && !storage::is_link(&meta))
            {
                continue;
            }
            if let Record::Valid(Some(value)) =
                storage::read_user_record(path.join(file), 1, |doc| {
                    Ok::<_, String>(decode(path, doc))
                })
            {
                result.push(value);
            }
        }
        result
    };
    if paths.len() < 256 {
        return read(&paths);
    }
    // Metadata syscalls dominate on mounted workspaces. One temporary reader
    // overlaps that I/O with the calling thread, with no child process or
    // workspace lock. Small inventories stay serial; thread creation failures
    // fall back silently. Candidate strings are sorted after both readers join.
    std::thread::scope(|scope| {
        let (left, right) = paths.split_at(paths.len() / 2);
        match std::thread::Builder::new()
            .name("cpf-completion".into())
            .spawn_scoped(scope, || read(left))
        {
            Ok(worker) => {
                let mut values = read(right);
                values.extend(worker.join().unwrap_or_default());
                values
            }
            Err(_) => read(&paths),
        }
    })
}

fn problems(root: &Path, layout: Layout) -> Vec<Problem> {
    records(
        root,
        "problems",
        layout,
        "problem.toml",
        |path, document| {
            let identity =
                ProblemIdentity::parse(&crate::selection::problem_identity(document).ok()?).ok()?;
            if !layout::bound(root, layout, path, &identity) {
                return None;
            }
            // Retain only the fields completion uses, not a cloned TOML tree.
            let title = title(document.get("problem"), &identity.to_string());
            let tags =
                crate::organisation::tags(document.get("problem").and_then(|p| p.get("tags")))
                    .unwrap_or_default();
            Some(Problem {
                identity,
                title,
                tags,
            })
        },
    )
}

fn contests(root: &Path, layout: Layout) -> Vec<(String, DocumentMut)> {
    records(
        root,
        "contests",
        layout,
        "contest.toml",
        |path, document| {
            crate::add::contest_members(document).ok()?;
            crate::selection::contest_binding_at(root, path, document).ok()?;
            let name = document
                .get("contest")
                .and_then(|c| c.get("id"))
                .and_then(Item::as_str)
                .and_then(|id| crate::names::ContestIdentity::parse(id).ok())
                .map(|id| id.directory().to_string())
                .or_else(|| path.file_name()?.to_str().map(str::to_owned))?;
            Some((name, document.clone()))
        },
    )
}

fn count_tags(item: Option<&Item>, counts: &mut BTreeMap<String, usize>) {
    if let Ok(tags) = crate::organisation::tags(item) {
        for tag in tags {
            *counts.entry(tag).or_default() += 1;
        }
    }
}

fn tab_numbers(root: &Path, values: &mut BTreeMap<String, String>) {
    if let Ok(tabs) = storage::tabs::load(root) {
        for (index, entry) in tabs.entries().iter().enumerate() {
            values.insert((index + 1).to_string(), entry.reference.clone());
        }
    }
}

fn snapshots(
    root: &Path,
    loaded: &crate::config::LoadedConfig,
    values: &mut BTreeMap<String, String>,
) {
    use crate::archive::reader::{Visitor, walk};
    struct Snapshots<'a> {
        values: &'a mut BTreeMap<String, String>,
        remaining: usize,
    }
    impl Visitor for Snapshots<'_> {
        type Error = ();
        fn check(&mut self) -> Result<(), ()> {
            Ok(())
        }
        fn action(&mut self, _: &str, _: &Path) -> Result<(), ()> {
            self.remaining = self.remaining.checked_sub(1).ok_or(())?;
            Ok(())
        }
        fn finding(&mut self, _: &Path, _: &'static str, _: String) {}
        fn snapshot(&mut self, path: &Path) -> Result<(), ()> {
            self.action("snapshot", path)?;
            let Some(sid) = path.file_name().and_then(OsStr::to_str) else {
                return Ok(());
            };
            // Summaries, never payloads, supply the title/identity. inventory_record
            // is bounded, no-follow and requires a regular file.
            if !std::fs::symlink_metadata(path.join("manifest.json"))
                .is_ok_and(|meta| meta.is_file() && !storage::is_link(&meta))
            {
                return Ok(());
            }
            if !std::fs::symlink_metadata(path.join("summary.json")).is_ok_and(|meta| {
                meta.is_file() && !storage::is_link(&meta) && meta.len() <= 65_536
            }) {
                return Ok(());
            }
            if let Ok(Some((_, storage::RecordBytes::Present(bytes)))) =
                storage::inventory_record(path, &path.join("summary.json"))
            {
                if bytes.len() <= 65_536 {
                    if let Ok(summary) = crate::archive::manifest::decode_summary(&bytes, sid) {
                        let help = summary["identity"]
                            .as_str()
                            .unwrap_or("Archive snapshot")
                            .to_owned();
                        self.values.insert(sid.into(), help.clone());
                        if let Some(path) = path.to_str() {
                            self.values.insert(path.into(), help);
                        }
                    }
                }
            }
            Ok(())
        }
    }
    let Some(roots) = loaded
        .merged()
        .at(&["archive", "roots"])
        .and_then(|node| node.array())
    else {
        return;
    };
    let mut visitor = Snapshots {
        values,
        remaining: 16_384,
    };
    for node in roots {
        if let Some(crate::config::TypedValue::Path(path)) = &node.typed {
            if let Ok(path) = storage::resolve_archive_root(root, path) {
                if storage::validate_archive_marker(&path, false).unwrap_or(false) {
                    let _ = walk(&path, &mut visitor);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/completion_support/mod.rs"]
mod support;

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
}
