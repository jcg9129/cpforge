//! Locked, same-filesystem layout migration. A durable plan always rolls forward.
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

use super::layout::{self, Layout};
use crate::error::Error;
use crate::exit::ExitCode;
use crate::names::{self, Identifier, ProblemIdentity};
use crate::storage::{self, Record, WorkspaceGuard, WorkspaceLock};

#[derive(Debug)]
struct Move {
    tree: String,
    identity: ProblemIdentity,
    from: PathBuf,
    to: PathBuf,
    object: String,
}

#[derive(Debug)]
struct Plan {
    from: Layout,
    to: Layout,
    moves: Vec<Move>,
    active: Option<ProblemIdentity>,
}

fn failure(path: &Path, reason: impl std::fmt::Display) -> Error {
    Error::Workspace(format!("{}: {reason}", path.display()))
}

fn parse_layout(text: &str) -> Result<Layout, String> {
    match text {
        "flat" => Ok(Layout::Flat),
        "site" => Ok(Layout::Site),
        _ => Err("invalid layout".into()),
    }
}

fn location(root: &Path, tree: &str, layout: Layout, id: &ProblemIdentity) -> PathBuf {
    match tree {
        "problems" => layout::problem_dir(root, layout, id),
        "contests" => layout::contest_dir(root, layout, id),
        _ => unreachable!("validated move tree"),
    }
}

fn list(root: &Path, path: &Path) -> Result<Vec<PathBuf>, Error> {
    storage::checked_path(root, path, false)?;
    match fs::read_dir(path) {
        Ok(entries) => {
            let mut paths = entries
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| failure(path, e))?;
            paths.sort();
            Ok(paths)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(failure(path, e)),
    }
}

fn identity(root: &Path, tree: &str, path: &Path) -> Result<ProblemIdentity, Error> {
    storage::checked_path(root, path, false)?;
    let metadata = fs::symlink_metadata(path).map_err(|e| failure(path, e))?;
    if !metadata.is_dir() || storage::is_link(&metadata) {
        return Err(failure(path, "entry must be a real directory"));
    }
    let record = path.join(if tree == "problems" {
        "problem.toml"
    } else {
        "contest.toml"
    });
    storage::checked_path(root, &record, false)?;
    match storage::read_user_record(&record, 1, |doc| {
        if tree == "problems" {
            crate::selection::problem_identity(doc)
                .and_then(|id| ProblemIdentity::parse(&id).map_err(|e| e.to_string()))
        } else {
            crate::add::contest_members(doc)?;
            if let Some(id) = doc
                .get("contest")
                .and_then(|c| c.get("id"))
                .and_then(Item::as_str)
            {
                names::ContestIdentity::parse(id).map_err(|e| e.to_string())?;
                ProblemIdentity::parse(id).map_err(|e| e.to_string())
            } else {
                Identifier::from_os_str(path.file_name().ok_or("missing contest name")?)
                    .map(ProblemIdentity::local)
                    .map_err(|e| e.to_string())
            }
        }
    }) {
        Record::Valid(id) => Ok(id),
        other => Err(failure(&record, format!("unbound: {other:?}"))),
    }
}

fn transaction_refusals(root: &Path, refusals: &mut Vec<String>) {
    for (tree, reason) in [
        (
            "archive",
            "archive_incomplete (archive or restore transaction)",
        ),
        ("layout", "layout_incomplete"),
        ("downloads", "fetch_incomplete"),
        ("fetch", "fetch_incomplete"),
        ("runs", "lease_held"),
    ] {
        let parent = root.join(".cpforge").join(tree);
        let entries = match list(root, &parent) {
            Ok(entries) => entries,
            Err(e) => {
                refusals.push(e.to_string());
                continue;
            }
        };
        for path in entries {
            let result = (|| {
                storage::checked_path(root, &path, false)?;
                if tree == "runs" {
                    match storage::job::probe(&path) {
                        storage::job::ProbeOutcome::Held => {}
                        storage::job::ProbeOutcome::Failed(e) => {
                            return Err(failure(&path, format!("lease probe failed: {e}")));
                        }
                        _ => return Ok(()),
                    }
                } else if tree == "fetch" {
                    match fs::symlink_metadata(path.join("journal.toml")) {
                        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                        Err(e) => return Err(failure(&path, e)),
                        Ok(_) => {}
                    }
                }
                Err(failure(&path, reason))
            })();
            if let Err(e) = result {
                refusals.push(e.to_string());
            }
        }
    }
}

fn preflight(root: &Path, from: Layout, to: Layout) -> (Plan, Vec<String>) {
    let mut plan = Plan {
        from,
        to,
        moves: Vec::new(),
        active: None,
    };
    let mut refusals = Vec::new();
    transaction_refusals(root, &mut refusals);
    for tree in ["problems", "contests"] {
        let inventory = layout::entries(root, tree, from);
        for (_, error) in inventory.findings {
            refusals.push(error.to_string());
        }
        for path in &inventory.paths {
            let result = (|| {
                if from == Layout::Site
                    && path
                        .strip_prefix(root.join(tree))
                        .ok()
                        .and_then(|p| layout::problem_at(from, p))
                        .is_none()
                {
                    return Err(failure(path, "stray entry in site layout"));
                }
                let id = identity(root, tree, path)?;
                if location(root, tree, from, &id) != *path {
                    return Err(failure(path, format!("IdentityMismatch: {id} is unbound")));
                }
                if let ProblemIdentity::Local(name) = &id
                    && to == Layout::Site
                    && name.as_str().len() > 60
                {
                    refusals.push(format!(
                        "{}: site layout local names allow at most 60 bytes",
                        path.display()
                    ));
                }
                let component = path.file_name().expect("inventory entry");
                if let Some(name) = component.to_str()
                    && inventory
                        .paths
                        .iter()
                        .filter(|other| {
                            other.parent() == path.parent()
                                && names::collides_with_native(
                                    name,
                                    other.file_name().expect("entry"),
                                )
                        })
                        .count()
                        > 1
                {
                    refusals.push(format!("{}: spelling collision", path.display()));
                }
                let object = storage::source_object(root, path)
                    .map_err(|e| failure(path, e))?
                    .ok_or_else(|| failure(path, "source disappeared"))?;
                let target = location(root, tree, to, &id);
                plan.moves.push(Move {
                    tree: tree.into(),
                    identity: id,
                    from: path.strip_prefix(root).expect("inventory path").into(),
                    to: target.strip_prefix(root).expect("mapped path").into(),
                    object,
                });
                Ok(())
            })();
            if let Err(e) = result {
                refusals.push(e.to_string());
            }
        }
    }
    plan.moves.sort_by(|a, b| {
        // Problems precede contests, each in durable-key order.
        (a.tree == "contests", a.identity.name().as_str())
            .cmp(&(b.tree == "contests", b.identity.name().as_str()))
    });
    for entry in &plan.moves {
        let target = root.join(&entry.to);
        let result = (|| {
            if to == Layout::Site {
                layout::check_group(root, &target)?;
            }
            storage::checked_path(root, &target, false)?;
            if plan
                .moves
                .iter()
                .any(|other| entry.to.starts_with(&other.from))
            {
                return Err(failure(&target, "occupied target inside a source entry"));
            }
            let parent = target.parent().expect("mapped parent");
            let name = target
                .file_name()
                .and_then(|n| n.to_str())
                .expect("mapped name");
            for other in list(root, parent)? {
                if names::collides_with_native(name, other.file_name().expect("entry")) {
                    return Err(failure(
                        &target,
                        format!(
                            "occupied target (spelling collision with {})",
                            other.display()
                        ),
                    ));
                }
            }
            if plan.moves.iter().any(|other| {
                other.from != entry.from
                    && other.to.parent() == entry.to.parent()
                    && names::collides_with_native(name, other.to.file_name().expect("mapped name"))
            }) {
                return Err(failure(&target, "planned target spelling collision"));
            }
            // A site workspace may contain distinct owners with the same key.
            if plan.moves.iter().any(|other| {
                other.from != entry.from
                    && other.tree == entry.tree
                    && names::collision_key(other.identity.name().as_str())
                        == names::collision_key(entry.identity.name().as_str())
            }) {
                return Err(failure(&target, "workspace key collision"));
            }
            Ok(())
        })();
        if let Err(e) = result {
            refusals.push(e.to_string());
        }
    }
    plan.active = plan
        .moves
        .iter()
        .find(|entry| {
            entry.tree == "problems" && crate::active_link::targets(root, &root.join(&entry.from))
        })
        .map(|entry| entry.identity.clone());
    if encode(&plan).len() > storage::RECORD_SIZE_LIMIT {
        refusals.push(format!(
            "layout plan exceeds the {}-byte record limit",
            storage::RECORD_SIZE_LIMIT
        ));
    }
    (plan, refusals)
}

fn encode(plan: &Plan) -> String {
    let mut doc = DocumentMut::new();
    doc["schema"] = value(1);
    doc["from"] = value(plan.from.as_str());
    doc["to"] = value(plan.to.as_str());
    if let Some(active) = &plan.active {
        doc["active"] = value(active.to_string());
    }
    let mut moves = ArrayOfTables::new();
    for entry in &plan.moves {
        let mut table = Table::new();
        table["tree"] = value(&entry.tree);
        table["identity"] = value(entry.identity.to_string());
        table["from"] = value(layout::display_relative(&entry.from));
        table["to"] = value(layout::display_relative(&entry.to));
        table["object"] = value(&entry.object);
        moves.push(table);
    }
    doc["move"] = Item::ArrayOfTables(moves);
    doc.to_string()
}

fn decode(doc: &DocumentMut) -> Result<Plan, String> {
    let string = |item: Option<&Item>| {
        item.and_then(Item::as_str)
            .ok_or("missing string")
            .map(str::to_owned)
    };
    if doc
        .iter()
        .any(|(key, _)| !["schema", "from", "to", "active", "move"].contains(&key))
    {
        return Err("unknown plan key".into());
    }
    let from = parse_layout(&string(doc.get("from"))?)?;
    let to = parse_layout(&string(doc.get("to"))?)?;
    if from == to {
        return Err("plan layouts must differ".into());
    }
    let active = doc
        .get("active")
        .map(|item| ProblemIdentity::parse(&string(Some(item))?).map_err(|e| e.to_string()))
        .transpose()?;
    let mut moves = Vec::new();
    let mut sources = BTreeSet::new();
    let mut targets = BTreeSet::new();
    // TOML has no empty array-of-tables spelling; an empty plan omits it.
    if let Some(item) = doc.get("move") {
        for table in item.as_array_of_tables().ok_or("invalid moves")? {
            if table
                .iter()
                .any(|(key, _)| !["tree", "identity", "from", "to", "object"].contains(&key))
            {
                return Err("unknown move key".into());
            }
            let tree = string(table.get("tree"))?;
            if !["problems", "contests"].contains(&tree.as_str()) {
                return Err("invalid tree".into());
            }
            let identity = ProblemIdentity::parse(&string(table.get("identity"))?)
                .map_err(|e| e.to_string())?;
            let source = location(Path::new(""), &tree, from, &identity);
            let target = location(Path::new(""), &tree, to, &identity);
            if string(table.get("from"))? != layout::display_relative(&source)
                || string(table.get("to"))? != layout::display_relative(&target)
                || !sources.insert(source.clone())
                || !targets.insert(target.clone())
            {
                return Err("invalid or repeated move path".into());
            }
            let object = string(table.get("object"))?;
            let parts = object.split(':').collect::<Vec<_>>();
            if parts.len() != 3
                || !matches!(parts[0], "unix" | "windows")
                || !parts[1..]
                    .iter()
                    .all(|part| part.parse::<u64>().is_ok_and(|n| n.to_string() == *part))
            {
                return Err("invalid source object".into());
            }
            moves.push(Move {
                tree,
                identity,
                from: source,
                to: target,
                object,
            });
        }
    }
    if !moves.windows(2).all(|pair| {
        (pair[0].tree == "contests", pair[0].identity.name().as_str())
            < (pair[1].tree == "contests", pair[1].identity.name().as_str())
    }) {
        return Err("unordered moves".into());
    }
    if active.as_ref().is_some_and(|active| {
        !moves
            .iter()
            .any(|m| m.tree == "problems" && m.identity == *active)
    }) {
        return Err("active identity is not moved".into());
    }
    Ok(Plan {
        from,
        to,
        moves,
        active,
    })
}

fn publication(path: &Path, published: &storage::Published) {
    let mut report = super::Report::default();
    super::publication_warnings(&mut report, path, published);
    for warning in report.warnings {
        crate::stderrln!("cpf: warning: {warning}");
    }
}

fn replace(guard: &WorkspaceGuard<'_>, path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let published = storage::atomic_replace(guard, path, bytes, || Ok(()))?;
    publication(path, &published);
    Ok(())
}

fn object(root: &Path, path: &Path) -> Result<Option<String>, Error> {
    storage::source_object(root, path).map_err(|e| failure(path, e))
}

fn target_clear(root: &Path, target: &Path) -> Result<(), Error> {
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .expect("mapped name");
    for other in list(root, target.parent().expect("mapped parent"))? {
        if names::collides_with_native(name, other.file_name().expect("entry")) {
            return Err(failure(
                target,
                format!("occupied target: {}", other.display()),
            ));
        }
    }
    Ok(())
}

fn sync_parents(source: &Path, target: &Path) -> Result<(), Error> {
    storage::sync_retirement(target.parent().expect("mapped parent"))
        .map_err(|e| failure(target, e))?;
    // A finished flat migration may already have removed an empty source group.
    let parent = source.parent().expect("mapped parent");
    match fs::symlink_metadata(parent) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => storage::sync_retirement(parent).map_err(|e| failure(source, e)),
    }
}

fn complete(guard: &WorkspaceGuard<'_>, journal: &Path, plan: &Plan) -> Result<(), Error> {
    let root = guard.root();
    for (index, entry) in plan.moves.iter().enumerate() {
        let source = guard.check_path(&entry.from)?;
        let target = guard.check_path(&entry.to)?;
        let before = object(root, &source)?;
        let after = object(root, &target)?;
        if before.is_none() && after.as_deref() == Some(entry.object.as_str()) {
            if identity(root, &entry.tree, &target)? != entry.identity {
                return Err(failure(&target, "moved identity changed"));
            }
            // The rename may have died before its directory syncs; make it
            // durable before recording progress or publishing the layout.
            sync_parents(&source, &target)?;
        } else {
            if before.as_deref() != Some(entry.object.as_str()) {
                return Err(failure(&source, "source changed or missing"));
            }
            if identity(root, &entry.tree, &source)? != entry.identity {
                return Err(failure(&source, "source identity changed"));
            }
            if plan.to == Layout::Site {
                layout::check_group(root, &target)?;
            }
            target_clear(root, &target)?;
            let parent = guard.create_dir_all(target.parent().expect("mapped parent"))?;
            storage::sync_retirement(parent.parent().expect("tree parent"))
                .map_err(|e| failure(&parent, e))?;
            #[cfg(unix)]
            storage::rename_noclobber(&source, &target).map_err(|e| failure(&target, e))?;
            #[cfg(not(unix))]
            fs::rename(&source, &target).map_err(|e| failure(&target, e))?;
            if index == 0 {
                storage::crash::point("layout.renamed");
            }
            if object(root, &target)?.as_deref() != Some(entry.object.as_str())
                || identity(root, &entry.tree, &target)? != entry.identity
            {
                return Err(failure(
                    &target,
                    "source changed during rename; journal kept",
                ));
            }
            sync_parents(&source, &target)?;
        }
        // Replace a monotonic count after each move; object identities close the
        // rename-to-progress crash gap. Recovery validates both locations.
        if index == 0 {
            storage::crash::point("layout.first_move");
        }
        replace(
            guard,
            &journal.join("done.toml"),
            format!("schema = 1\ndone = {}\n", index + 1).as_bytes(),
        )?;
    }
    let published = plan.to.write(guard)?;
    publication(&root.join(".cpforge").join("layout.toml"), &published);
    storage::crash::point("layout.record");
    if let Some(active) = &plan.active {
        crate::active_link::migrate(guard, active, plan.from).map_err(|e| failure(journal, e))?;
    }
    if plan.to == Layout::Flat {
        for tree in ["problems", "contests"] {
            for name in [
                "local",
                "atcoder",
                "cses",
                "codeforces",
                "kattis",
                "yukicoder",
                "dmoj",
                "timus",
                "librarychecker",
                "projecteuler",
                "qoj",
                "ucup",
                "uoj",
                "usaco",
                "aoj",
                "loj",
                "luogu",
                "szkopul",
                "boj",
                "spoj",
                "eolymp",
                "ojuz",
            ] {
                let path = guard.check_path(Path::new(tree).join(name))?;
                if fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && !storage::is_link(&m))
                    && list(root, &path)?.is_empty()
                {
                    fs::remove_dir(&path).map_err(|e| failure(&path, e))?;
                    storage::sync_retirement(path.parent().expect("group parent"))
                        .map_err(|e| failure(&path, e))?;
                }
            }
        }
    }
    storage::crash::point("layout.before_remove");
    remove_journal(guard, journal)
}

fn remove_journal(guard: &WorkspaceGuard<'_>, journal: &Path) -> Result<(), Error> {
    // Keep unknown contents. Never recursively delete a journal or user files.
    let paths = list(guard.root(), journal)?;
    for path in &paths {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if !matches!(name, "plan.toml" | "done.toml") && !storage::exact_temp_name(name)
            || !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && !storage::is_link(&m))
        {
            return Err(failure(path, "unexpected journal entry; kept"));
        }
    }
    // Keep the valid plan until progress and temporary records are gone.
    for path in paths
        .iter()
        .filter(|p| p.file_name().and_then(|s| s.to_str()) != Some("plan.toml"))
    {
        fs::remove_file(path).map_err(|e| failure(path, e))?;
    }
    let plan = journal.join("plan.toml");
    match fs::remove_file(&plan) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(failure(&plan, e)),
    }
    fs::remove_dir(journal).map_err(|e| failure(journal, e))?;
    storage::sync_retirement(journal.parent().expect("journal parent"))
        .map_err(|e| failure(journal, e))
}

pub(crate) fn recover(guard: &WorkspaceGuard<'_>, warning: &mut storage::RecoveryIncomplete) {
    let parent = guard.root().join(".cpforge").join("layout");
    let mut journals = storage::recovery::entries(guard, &parent, warning);
    journals.sort();
    for journal in journals {
        let result = (|| {
            guard.check_path(&journal)?;
            let named = journal
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| storage::job::JobId::parse(name).is_ok());
            if !named {
                return Err(failure(
                    &journal,
                    "unexpected layout transaction name; kept",
                ));
            }
            if !fs::symlink_metadata(&journal).is_ok_and(|m| m.is_dir() && !storage::is_link(&m)) {
                return Err(failure(&journal, "layout journal must be a real directory"));
            }
            let path = guard.check_path(journal.join("plan.toml"))?;
            match storage::read_tool_record(&path, 1, decode) {
                Record::Valid(plan) => complete(guard, &journal, &plan),
                // Publication is atomic: only a missing plan means the crash
                // came first. A malformed plan may follow moves; keep it.
                Record::Missing => remove_journal(guard, &journal),
                other => Err(failure(&path, format!("layout plan: {other:?}"))),
            }
        })();
        if let Err(error) = result {
            warning.push(journal, io::Error::other(error));
        }
    }
}

pub(crate) fn run(destination: Option<&str>, apply: bool) -> Result<ExitCode, Error> {
    let root = crate::workspace_commands::root()?;
    // Acquisition runs leftover recovery before the layout is sampled.
    let lock = apply.then(|| WorkspaceLock::new(&root)).transpose()?;
    let guard = lock
        .as_ref()
        .map(|lock| lock.acquire("layout"))
        .transpose()?;
    if let Some(guard) = &guard {
        crate::workspace_commands::recovery_warnings(guard);
    }
    let current = Layout::read(&root)?;
    let Some(destination) = destination else {
        println!("layout: {}", current.as_str());
        return Ok(ExitCode::Success);
    };
    let to = parse_layout(destination).map_err(Error::Workspace)?;
    if current == to {
        if let Some(warning) = guard.as_ref().and_then(|g| g.recovery_warning()) {
            let layouts = root.join(".cpforge").join("layout");
            if let Some(path) = warning.paths.iter().find(|path| path.starts_with(&layouts)) {
                return Err(failure(
                    path,
                    "RecoveryIncomplete: unfinished layout transaction",
                ));
            }
        }
        println!("layout: {} (nothing to do)", current.as_str());
        return Ok(ExitCode::Success);
    }
    let (plan, mut refusals) = preflight(&root, current, to);
    if let Some(warning) = guard.as_ref().and_then(|g| g.recovery_warning()) {
        refusals.extend(
            warning
                .paths
                .iter()
                .zip(&warning.errors)
                .map(|(path, error)| format!("RecoveryIncomplete: {}: {error}", path.display())),
        );
    }
    if !apply {
        print_moves(&plan);
    }
    if !refusals.is_empty() {
        return Err(Error::Workspace(refusals.join("\n")));
    }
    if let Some(guard) = guard {
        let parent = guard.create_dir_all(Path::new(".cpforge").join("layout"))?;
        let journal = loop {
            let id = storage::job::JobId::generate(SystemTime::now())
                .map_err(|e| failure(&parent, e))?;
            let journal = parent.join(id.as_str());
            match fs::create_dir(&journal) {
                Ok(()) => break journal,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(failure(&journal, e)),
            }
        };
        storage::sync_retirement(&parent).map_err(|e| failure(&parent, e))?;
        let path = journal.join("plan.toml");
        let published = storage::publish_file_noclobber(&guard, &path, encode(&plan).as_bytes())?;
        publication(&path, &published);
        storage::crash::point("layout.plan");
        complete(&guard, &journal, &plan)?;
        print_moves(&plan);
        println!("layout: {}", to.as_str());
    }
    Ok(ExitCode::Success)
}

fn print_moves(plan: &Plan) {
    for entry in &plan.moves {
        println!(
            "{} -> {}",
            layout::display_relative(&entry.from),
            layout::display_relative(&entry.to)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(from: Layout, to: Layout, identities: &[(&str, &str)]) -> Plan {
        Plan {
            from,
            to,
            active: None,
            moves: identities
                .iter()
                .map(|(tree, id)| {
                    let identity = ProblemIdentity::parse(id).unwrap();
                    Move {
                        tree: (*tree).into(),
                        from: location(Path::new(""), tree, from, &identity),
                        to: location(Path::new(""), tree, to, &identity),
                        identity,
                        object: "unix:1:2".into(),
                    }
                })
                .collect(),
        }
    }

    #[test]
    fn plans_round_trip_including_empty_workspaces_and_both_layouts() {
        for (from, to) in [(Layout::Flat, Layout::Site), (Layout::Site, Layout::Flat)] {
            for identities in [
                [].as_slice(),
                [
                    ("problems", "atcoder:abc086_a"),
                    ("problems", "local:z"),
                    ("contests", "local:round"),
                ]
                .as_slice(),
            ] {
                let mut original = plan(from, to, identities);
                original.active = original.moves.first().map(|m| m.identity.clone());
                let doc = encode(&original).parse::<DocumentMut>().unwrap();
                let decoded = decode(&doc).unwrap();
                assert_eq!(decoded.from, from);
                assert_eq!(decoded.to, to);
                assert_eq!(decoded.active, original.active);
                assert_eq!(decoded.moves.len(), original.moves.len());
                for (actual, expected) in decoded.moves.iter().zip(&original.moves) {
                    assert_eq!(actual.from, expected.from);
                    assert_eq!(actual.to, expected.to);
                    assert_eq!(actual.identity, expected.identity);
                    assert_eq!(actual.object, expected.object);
                }
            }
        }
    }

    #[test]
    fn plan_validation_rejects_unmapped_paths_objects_duplicates_order_and_unknown_fields() {
        let mut original = plan(Layout::Flat, Layout::Site, &[("problems", "local:p")]);
        for (key, invalid) in [
            ("from", "../p"),
            ("to", "problems/local/q"),
            ("tree", "facts"),
            ("object", "unix:01:2"),
            ("identity", "local:../p"),
            ("unknown", "value"),
        ] {
            let mut doc = encode(&original).parse::<DocumentMut>().unwrap();
            doc["move"]
                .as_array_of_tables_mut()
                .unwrap()
                .get_mut(0)
                .unwrap()[key] = value(invalid);
            assert!(decode(&doc).is_err(), "{key}: {invalid}");
        }
        for (key, invalid) in [
            ("from", "site"),
            ("to", "other"),
            ("active", "local:q"),
            ("unknown", "value"),
        ] {
            let mut doc = encode(&original).parse::<DocumentMut>().unwrap();
            doc[key] = value(invalid);
            assert!(decode(&doc).is_err(), "{key}: {invalid}");
        }
        original.moves.push(
            plan(Layout::Flat, Layout::Site, &[("problems", "local:p")])
                .moves
                .remove(0),
        );
        assert!(decode(&encode(&original).parse::<DocumentMut>().unwrap()).is_err());
        let unordered = plan(
            Layout::Flat,
            Layout::Site,
            &[("contests", "local:round"), ("problems", "local:p")],
        );
        assert!(decode(&encode(&unordered).parse::<DocumentMut>().unwrap()).is_err());
    }
}
