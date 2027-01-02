//! Shared read-only argument vocabulary for shell completion and UI suggestions.
use crate::names::ProblemIdentity;
use crate::storage::{self, Record};
use crate::workspace::layout::{self, Layout};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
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
    ConfigKeys,
}

/// One insertion value, with display text independent of the matching policy.
#[derive(Clone, Debug)]
pub(crate) struct Value {
    pub value: String,
    #[cfg_attr(not(feature = "ui"), allow(dead_code))]
    pub description: String,
    // Preserve the established shell protocol, including its help text.
    pub shell_help: Option<String>,
    /// The problem this value names, when it spells one. The shell lists every
    /// spelling; the palette shows one row per problem.
    #[cfg_attr(not(feature = "ui"), allow(dead_code))]
    pub identity: Option<String>,
}

pub(crate) fn kind(path: &str, id: &str) -> Option<Kind> {
    match (path, id) {
        (_, "problem") => Some(Kind::Problems),
        (_, "profile") => Some(Kind::Profiles),
        (_, "cases") | ("debug", "case") => Some(Kind::Cases),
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
        ("config show", "key") => Some(Kind::ConfigKeys),
        _ => None,
    }
}

pub(crate) fn candidates(cwd: Option<&Path>, contests_only: bool, kind: Kind) -> Vec<Value> {
    let fixed: &[&str] = match kind {
        Kind::ConfigKeys => &["ui.keys", "ui.theme"],
        _ => &[],
    };
    if !fixed.is_empty() {
        return fixed
            .iter()
            .map(|value| Value {
                value: (*value).into(),
                description: String::new(),
                shell_help: None,
                identity: None,
            })
            .collect();
    }
    let Some(cwd) = cwd else { return Vec::new() };
    let Ok(root) = crate::workspace::find_root(cwd) else {
        return Vec::new();
    };
    let _scope = layout::Scope::enter();
    let Ok(layout) = Layout::read(&root) else {
        return Vec::new();
    };
    let mut values = BTreeMap::<String, String>::new();
    let mut details = BTreeMap::<String, String>::new();
    let mut identities = BTreeMap::<String, String>::new();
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
                let mut names = BTreeMap::<String, usize>::new();
                for problem in &problems {
                    *names
                        .entry(problem.identity.name().to_string())
                        .or_default() += 1;
                }
                for problem in problems {
                    let identity = problem.identity.to_string();
                    identities.insert(identity.clone(), identity.clone());
                    if names.get(problem.identity.name().as_str()) == Some(&1) {
                        identities.insert(problem.identity.name().to_string(), identity);
                    }
                    let description = format!("{} · {}", problem.title, problem.status);
                    details.insert(problem.identity.name().to_string(), description.clone());
                    details.insert(problem.identity.to_string(), description);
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
                                    let alias = format!("{contest}/{label}");
                                    identities.insert(alias.clone(), id.into());
                                    if let Some(detail) = details.get(id).cloned() {
                                        details.insert(alias.clone(), detail);
                                    }
                                    values.insert(alias, help);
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
        Kind::ConfigKeys => unreachable!("fixed values returned above"),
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
                    let verdicts = test_verdicts(&root, &selected.identity);
                    values.extend(catalog.entries.into_iter().map(|entry| {
                        details.insert(
                            entry.id.to_string(),
                            format!(
                                "{} · {} · {}",
                                entry.input,
                                if entry.enabled { "enabled" } else { "disabled" },
                                verdicts
                                    .get(entry.id.as_str())
                                    .map_or("not run", String::as_str)
                            ),
                        );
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
        .map(|(value, help)| Value {
            description: details.remove(&value).unwrap_or_else(|| help.clone()),
            identity: identities.remove(&value),
            value,
            shell_help: Some(help),
        })
        .collect()
}

// Facts identify the latest completed test report, avoiding an unbounded run
// directory scan on each keystroke. All paths use the no-follow storage reader.
fn test_verdicts(root: &Path, identity: &ProblemIdentity) -> BTreeMap<String, String> {
    let read = || -> Option<BTreeMap<String, String>> {
        let target = crate::names::Identifier::new(storage::facts::SOLUTION_TARGET).ok()?;
        let path = storage::checked_path(
            root,
            &storage::facts::fact_path(identity.name(), &target),
            false,
        )
        .ok()?;
        let Record::Valid(fact) = storage::facts::read_fact(path) else {
            return None;
        };
        let path = storage::checked_path(
            root,
            &Path::new(".cpforge/runs")
                .join(fact.job.as_str())
                .join("report.json"),
            false,
        )
        .ok()?;
        let report = crate::report::wire::read::read_job_report(&path).ok()?;
        if report["problem"]["identity"].as_str() != Some(identity.to_string().as_str()) {
            return None;
        }
        Some(
            report["tests"]
                .as_array()?
                .iter()
                .filter_map(|test| {
                    Some((
                        test["id"].as_str()?.into(),
                        test["verdict"]["kind"].as_str()?.into(),
                    ))
                })
                .collect(),
        )
    };
    read().unwrap_or_default()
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
    status: String,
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
                status: crate::organisation_read::effective_status(document.get("problem"))
                    .unwrap_or("unknown")
                    .to_owned(),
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

/// Clap's value parser is authoritative for enums (including bool-valued options).
#[cfg(any(feature = "ui", test))]
pub(crate) fn argument_values(
    cwd: Option<&Path>,
    contests_only: bool,
    path: &str,
    arg: &clap::Arg,
    reference: Option<&str>,
) -> Vec<Value> {
    if let Some(values) = arg.get_value_parser().possible_values() {
        return values
            .filter(|value| !value.is_hide_set())
            .map(|value| Value {
                value: value.get_name().into(),
                description: value
                    .get_help()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
                shell_help: value.get_help().map(ToString::to_string),
                identity: None,
            })
            .collect();
    }
    let Some(kind) = kind(path, arg.get_id().as_str()) else {
        return Vec::new();
    };
    let target = if matches!(kind, Kind::Profiles | Kind::Cases) {
        cwd.zip(reference).and_then(|(cwd, reference)| {
            let root = crate::workspace::find_root(cwd).ok()?;
            crate::selection::resolve(&root, cwd, Some(reference)).ok()
        })
    } else {
        None
    };
    // An explicit, invalid selector must not suggest another problem's values.
    if reference.is_some() && matches!(kind, Kind::Profiles | Kind::Cases) && target.is_none() {
        return Vec::new();
    }
    candidates(
        target.as_ref().map(|target| target.dir.as_path()).or(cwd),
        contests_only,
        kind,
    )
}

/// Explicit exceptions: user-created text, paths, numbers and opaque selectors
/// have no finite workspace vocabulary. Keep these reviewed as clap grows.
#[cfg(test)]
fn free_text(path: &str, id: &str) -> Option<&'static str> {
    match (path, id) {
        (
            _,
            "config" | "path" | "input" | "answer" | "template" | "from_html" | "root" | "to"
            | "into",
        ) => Some("user supplied filesystem path"),
        (
            _,
            "deadline" | "time" | "shrink_time" | "created" | "updated" | "solved" | "archived_in",
        ) => Some("duration or date expression"),
        (_, "jobs" | "seed" | "iterations" | "shrink_attempts" | "port") => Some("numeric setting"),
        (_, "extra" | "terms" | "query" | "pattern") => Some("literal text or query expression"),
        (
            _,
            "replay" | "replay_binaries" | "replay_transcript" | "rerun" | "from_stress"
            | "selector" | "ids" | "plan" | "resume",
        ) => Some("opaque run, transaction or failure identifier"),
        (_, "site" | "judge") => Some("judge site name"),
        (_, "status") => Some("workflow status names are user-defined"),
        ("add", "name" | "label" | "title")
        | ("test register", "id")
        | ("test add", "group" | "id" | "input_text" | "answer_text") => {
            Some("new user-defined name")
        }
        ("fetch", "extra_references" | "only") => Some("remote references or remote task labels"),
        ("archive", "cleanup" | "on_existing" | "close") => Some("validated archive policy text"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn every_value_argument_has_a_reviewed_source() {
        fn walk(cmd: &clap::Command, path: &str, missing: &mut Vec<String>) {
            for arg in cmd.get_arguments().filter(|arg| {
                arg.get_num_args()
                    .is_some_and(|range| range.max_values() > 0)
            }) {
                if kind(path, arg.get_id().as_str()).is_none()
                    && arg.get_value_parser().possible_values().is_none()
                    && free_text(path, arg.get_id().as_str()).is_none()
                {
                    missing.push(format!("{path}: {}", arg.get_id()));
                }
            }
            for child in cmd.get_subcommands() {
                let path = format!("{path} {}", child.get_name());
                walk(child, path.trim(), missing);
            }
        }
        let mut tree = crate::cli::Cli::command();
        tree.build();
        let mut missing = Vec::new();
        walk(&tree, "", &mut missing);
        assert!(missing.is_empty(), "Missing value sources: {missing:#?}");
    }
    #[test]
    fn argument_kinds_follow_canonical_clap_paths() {
        let mut tree = crate::cli::Cli::command();
        tree.build();
        for (path, id, expected) in [
            ("switch", "reference", Kind::Problems),
            ("status", "reference", Kind::Objects),
            ("fetch", "reference", Kind::Objects),
            ("tag", "target", Kind::Objects),
            ("untag", "tags", Kind::Tags),
            ("add", "contest", Kind::Contests),
            ("test", "profile", Kind::Profiles),
            ("test", "cases", Kind::Cases),
            ("debug", "case", Kind::Cases),
            ("test enable", "id", Kind::Cases),
            ("cmd", "name", Kind::Commands),
            ("add", "language", Kind::Languages),
            ("tabs add", "references", Kind::TabsAdd),
            ("tabs rm", "targets", Kind::TabTargets),
            ("tabs move", "m", Kind::TabNumbers),
            ("archive", "keep_profile", Kind::KeepProfiles),
            ("restore", "snapshot", Kind::Snapshots),
            ("config show", "key", Kind::ConfigKeys),
        ] {
            let mut command = &tree;
            for part in path.split_whitespace() {
                command = command.find_subcommand(part).unwrap();
            }
            let arg = command
                .get_arguments()
                .find(|arg| arg.get_id().as_str() == id)
                .unwrap();
            assert_eq!(
                kind(path, arg.get_id().as_str()),
                Some(expected),
                "{path}: {id}"
            );
        }
    }

    #[test]
    fn enums_and_boolean_values_come_from_clap() {
        let mut tree = crate::cli::Cli::command();
        tree.build();
        let color = tree
            .get_arguments()
            .find(|arg| arg.get_id() == "color")
            .unwrap();
        assert_eq!(
            argument_values(None, false, "", color, None)
                .iter()
                .map(|value| value.value.as_str())
                .collect::<Vec<_>>(),
            ["auto", "always", "never"]
        );
        let arg = clap::Arg::new("enabled").value_parser(clap::value_parser!(bool));
        assert_eq!(
            argument_values(None, false, "", &arg, None)
                .iter()
                .map(|value| value.value.as_str())
                .collect::<Vec<_>>(),
            ["true", "false"]
        );
    }
}
