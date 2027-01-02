//! Archive plans and verified snapshot publication.
pub use crate::storage::{ArchiveRootGuard, ArchiveRootLock, resolve_archive_root};
mod cleanup;
pub(crate) mod contest;
mod documents;
pub(crate) mod maintenance;
pub mod manifest;
mod payload;
mod publish;
pub(crate) mod quarantine;
pub(crate) mod reader;
mod recover;
#[cfg(feature = "ui")]
pub(crate) use recover::omitted_submissions;
pub(crate) mod restore;
pub(crate) mod retire;
mod settings;
pub(crate) mod snapshots;
use crate::config::{self, ConfigRequest, Environment};
use crate::error::Error;
use crate::exit::ExitCode;
use crate::report::wire::{
    self,
    value::{Value, Value::Null, array, b, document, encode, n, obj, opt, s, u},
};
use crate::storage::{self, Record};
use crate::{selection, tests_store, transport};
use settings::Settings;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

// Archive class spellings are retained, including the colons in test classes.
const CLASSES: [&str; 10] = [
    "metadata",
    "notes",
    "tests:sample",
    "tests:stress",
    "tests:custom",
    "stress",
    "sources",
    "other",
    "fetch",
    "submit",
];
const DELETE_WARNING: &str = "delete removes files permanently after their last check; bytes written after that check through a file handle opened before retirement are lost.";
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn io(path: &Path, error: std::io::Error) -> Error {
    Error::Workspace(format!("{}: {error}", path.display()))
}
fn native(path: &Path) -> Value {
    Value::Verbatim(wire::encode_native(path.as_os_str()))
}

/// Validate restore's CLI roots as configuration paths (archive §3.1).
pub(crate) fn validate_root(path: &Path) -> Result<(), Error> {
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    settings::root_path(path, home.as_deref()).map(|_| ())
}

#[derive(Debug)]
struct Entry {
    tree: &'static str,
    data: storage::InventoryEntry,
    class: Option<&'static str>,
    decision: &'static str,
}
impl Entry {
    fn binding(&self) -> Value {
        obj([
            ("tree", s(self.tree)),
            ("path", s(&self.data.path)),
            ("kind", s(if self.data.directory { "dir" } else { "file" })),
            ("size", u(self.data.size)),
            ("sha256", opt(self.data.sha256.as_deref(), s)),
            ("exec", b(self.data.exec)),
            ("class", opt(self.class, s)),
            ("decision", s(self.decision)),
        ])
    }
}

#[derive(Default)]
struct History {
    roles: BTreeMap<(String, String), String>,
    records: BTreeMap<String, String>,
}

fn history(root: &Path, dir: &str, identity: &str) -> Result<History, Error> {
    let directory = root.join(".cpforge").join("fetch").join(dir);
    let directory = storage::checked_path(root, &directory, false)?;
    let names = match fs::read_dir(&directory) {
        Ok(names) => names,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(History::default()),
        Err(e) => return Err(io(&directory, e)),
    };
    let mut history = History::default();
    let rank = |r: &str| match r {
        "superseded" => 4,
        "registered" => 3,
        "unregistered-upstream" => 2,
        _ => 1,
    };
    for name in names {
        let name = name.map_err(|e| io(&directory, e))?;
        let filename = name.file_name();
        let Some(filename) = filename.to_str() else {
            continue;
        };
        let Some(txn) = history_transaction(filename) else {
            continue;
        };
        let record_path = name.path();
        let (sha256, bytes) = storage::inventory_record(root, &record_path)
            .map_err(|e| io(&record_path, e))?
            .ok_or_else(|| {
                Error::Workspace(format!("source_changed: {}", record_path.display()))
            })?;
        // Bind even malformed and too-new histories: they cannot establish
        // provenance, but additions/removals and edits still change the source.
        history.records.insert(filename.to_owned(), sha256);
        let record = match bytes {
            storage::RecordBytes::Present(bytes) => storage::fetch::classify_history(&bytes),
            _ => continue,
        };
        let Record::Valid(record) = record else {
            continue;
        };
        if record.identity != identity || record.txn != txn {
            continue;
        }
        for file in record.files {
            let role = history
                .roles
                .entry((file.path, file.sha256))
                .or_insert_with(|| file.role.clone());
            if rank(&file.role) > rank(role) {
                *role = file.role;
            }
        }
    }
    Ok(history)
}

fn history_transaction(filename: &str) -> Option<&str> {
    if filename.contains('/') {
        return None;
    }
    filename.strip_prefix("txn-")?.strip_suffix(".toml")
}

fn check_classification_sources(
    entries: &[Entry],
    catalog_hash: Option<&str>,
    history: &History,
) -> Result<(), Error> {
    let current_catalog = entries
        .iter()
        .find(|e| e.tree == "problem" && e.data.path == "tests.toml");
    if current_catalog.and_then(|e| e.data.sha256.as_deref()) != catalog_hash
        || current_catalog.is_some_and(|e| e.data.directory)
    {
        return Err(Error::Workspace("source_changed: tests.toml".into()));
    }
    let current_history: BTreeMap<_, _> = entries
        .iter()
        .filter(|e| e.tree == "fetch" && history_transaction(&e.data.path).is_some())
        .map(|e| (e.data.path.as_str(), e.data.sha256.as_deref()))
        .collect();
    if current_history.len() != history.records.len()
        || history
            .records
            .iter()
            .any(|(path, hash)| current_history.get(path.as_str()) != Some(&Some(hash.as_str())))
    {
        return Err(Error::Workspace("source_changed: fetch history".into()));
    }
    Ok(())
}

fn classify(
    entries: &mut [Entry],
    catalog: &tests_store::Catalog,
    roles: &BTreeMap<(String, String), String>,
    loaded: &config::LoadedConfig,
    settings: &Settings,
) -> Result<(), Error> {
    let hashes: BTreeMap<_, _> = entries
        .iter()
        .filter(|e| e.tree == "problem")
        .filter_map(|e| {
            e.data
                .sha256
                .as_ref()
                .map(|h| (e.data.path.clone(), h.clone()))
        })
        .collect();
    let mut tests = BTreeMap::new();
    for entry in &catalog.entries {
        let answer = match &entry.answer {
            tests_store::Answer::Named(path) => Some(path.as_str()),
            tests_store::Answer::Absent => None,
        };
        let class = if entry.download.as_ref().is_some_and(|d| {
            hashes.get(&entry.input) == Some(&d.input_sha256)
                && answer.and_then(|a| hashes.get(a)) == Some(&d.answer_sha256)
        }) {
            "tests:sample"
        } else if entry.origin == tests_store::Origin::Stress {
            "tests:stress"
        } else {
            "tests:custom"
        };
        tests.insert(entry.input.as_str(), class);
        if let Some(answer) = answer {
            tests.insert(answer, class);
        }
    }
    let target = loaded.target().map_err(|e| Error::Config(e.to_string()))?;
    let sources: BTreeSet<_> = target
        .sources
        .iter()
        .chain(&target.support_files)
        .chain(&target.solution_files)
        .map(|s| s.value.components().join("/"))
        .collect();
    let extensions: BTreeSet<_> = loaded
        .merged()
        .languages()
        .into_iter()
        .flat_map(|m| m.values())
        .filter_map(|n| n.get("extensions"))
        .filter_map(config::EffectiveNode::array)
        .flatten()
        .filter_map(config::EffectiveNode::string)
        .map(str::to_ascii_lowercase)
        .collect();
    for entry in entries {
        if entry.data.directory {
            continue;
        }
        let path = entry.data.path.as_str();
        let class = match entry.tree {
            "fetch" => "fetch",
            "submit" => "submit",
            _ if matches!(path, "problem.toml" | "tests.toml") => "metadata",
            _ if path == "notes.md" => "notes",
            _ if tests.contains_key(path) => tests[path],
            _ if path.starts_with("tests/") => {
                match entry
                    .data
                    .sha256
                    .as_ref()
                    .and_then(|h| roles.get(&(path.to_owned(), h.clone())))
                    .map(String::as_str)
                {
                    Some("superseded" | "unreferenced") => "tests:sample",
                    _ => "tests:custom",
                }
            }
            _ if path.starts_with("stress/") => "stress",
            _ if sources.contains(path)
                || path
                    .rsplit_once('.')
                    .is_some_and(|(_, ext)| extensions.contains(&ext.to_ascii_lowercase())) =>
            {
                "sources"
            }
            _ => "other",
        };
        entry.class = Some(class);
        entry.decision = settings.decision(class);
    }
    Ok(())
}

fn list(path: &Path) -> Result<Vec<PathBuf>, Error> {
    match fs::read_dir(path) {
        Ok(entries) => {
            let mut paths = entries
                .map(|e| e.map(|e| e.path()))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| io(path, e))?;
            paths.sort();
            Ok(paths)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(io(path, e)),
    }
}

struct Planned {
    document: Value,
    snapshot_findings: Vec<String>,
    snapshot: publish::SnapshotPlan,
}

fn plan(
    args: &crate::cli::ArchiveArgs,
    config_path: Option<PathBuf>,
    context: Option<&contest::Context>,
) -> Result<Planned, Error> {
    let cwd = std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?;
    let root = crate::workspace::find_root(&cwd)?;
    let lock = storage::WorkspaceLock::new(&root)?;
    let guard = if args.apply {
        lock.acquire("archive plan")?
    } else {
        lock.inspect("archive plan")?
    };
    crate::workspace_commands::recovery_warnings(&guard);
    let root = guard.root().to_path_buf();
    let selected = selection::resolve_argument(
        &root,
        &cwd,
        args.target.as_deref().filter(|t| *t != "."),
    )
    .map_err(|error| {
        if error.is_not_found() {
            if let Some(target) = args.target.as_deref().filter(|t| !t.contains([':', '/'])) {
                return Error::Workspace(format!(
                    "no problem {target:?} (see cpf ls); to archive a contest use contest:{target}"
                ));
            }
        }
        error.into()
    })?;
    let identity = selected.identity.to_string();
    if identity.len() > 256 {
        return Err(Error::Workspace("identity_too_long".into()));
    }
    let dir = selected.identity.name().as_str();
    if context.is_none() {
        contest::check_jobs(&guard)?;
    }
    let fetch = root.join(".cpforge").join("fetch").join(dir);
    guard.check_path(&fetch)?;
    match fs::symlink_metadata(fetch.join("journal.toml")) {
        Ok(_) => return Err(Error::Workspace("fetch_incomplete".into())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(Error::Workspace("fetch_incomplete".into())),
    }
    for transaction in list(&root.join(".cpforge").join("archive"))? {
        guard.check_path(&transaction)?;
        match retire::read(&guard.check_path(transaction.join("journal.toml"))?) {
            Record::Valid(journal) if journal.phase == "retiring" && journal.dir == dir => {
                return Err(Error::Workspace(format!(
                    "archive_incomplete: {}",
                    transaction.display()
                )));
            }
            Record::Valid(_) => {}
            other if args.apply => {
                return Err(Error::Workspace(format!(
                    "archive_incomplete: {}: {other:?}",
                    transaction.display()
                )));
            }
            _ => {}
        }
    }
    let catalog_path = selected.dir.join("tests.toml");
    let (catalog_hash, catalog) = match storage::read_record_bytes(&catalog_path) {
        storage::RecordBytes::Present(bytes) => (
            Some(hash(&bytes)),
            tests_store::classify_catalog(&bytes, &catalog_path),
        ),
        storage::RecordBytes::TooLarge => (
            None,
            Record::Malformed(storage::MalformedRecord::TooLarge {
                limit: storage::RECORD_SIZE_LIMIT,
            }),
        ),
        storage::RecordBytes::Missing => (None, Record::Missing),
        storage::RecordBytes::Unreadable(e) => (None, Record::Unreadable(e)),
    };
    let catalog = match catalog {
        Record::Missing => tests_store::Catalog::default(),
        Record::Valid(catalog) => catalog,
        Record::Unreadable(e) => {
            return Err(Error::Workspace(format!("tests.toml: unreadable: {e}")));
        }
        Record::Malformed(e) => {
            return Err(Error::Workspace(format!("tests.toml: malformed: {e}")));
        }
        Record::TooNew { .. } => return Err(Error::Workspace("tests.toml: too_new".into())),
    };
    let environment = Environment {
        home: std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(PathBuf::from),
        xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
        appdata: std::env::var_os("APPDATA"),
    };
    let loaded = config::load_config(&selected.config_request(ConfigRequest {
        environment: environment.clone(),
        current_dir: cwd,
        config_path,
        operation: config::Operation::Inspect,
        ..ConfigRequest::default()
    }));
    let mut settings = Settings::load(&loaded, args, environment.home.as_deref())?;
    if let Some(context) = context {
        settings.values = context.values();
    }
    let selection = matches!(selection::read_state(root.join(".cpforge").join("state.toml")), Record::Valid(state) if state.current_problem.as_ref() == Some(&selected.identity));
    let (contests, invalid) = crate::organisation_read::contests(&root)?;
    let mut references: Vec<String> = contests
        .iter()
        .filter(|c| c.members().contains(&identity.as_str()))
        .map(|c| c.name.clone())
        .collect();
    for invalid in invalid {
        if let Some(name) = invalid
            .path
            .components()
            .nth(1)
            .and_then(|c| c.as_os_str().to_str())
        {
            references.push(name.to_owned());
        }
    }
    references.sort();
    references.dedup();
    let contest_details: Vec<_> = references
        .iter()
        .take(64)
        .map(|name| {
            let contest = contests.iter().find(|c| &c.name == name);
            let label = contest
                .and_then(|c| c.document.get("problem"))
                .and_then(toml_edit::Item::as_array_of_tables)
                .and_then(|items| {
                    items.iter().find(|t| {
                        t.get("id").and_then(toml_edit::Item::as_str) == Some(identity.as_str())
                    })
                })
                .and_then(|t| t.get("label"))
                .and_then(toml_edit::Item::as_str);
            obj([
                ("dir", s(name)),
                (
                    "identity",
                    opt(
                        contest
                            .and_then(|c| c.identity())
                            .filter(|id| id.len() <= 256),
                        s,
                    ),
                ),
                ("label", opt(label, s)),
            ])
        })
        .collect();
    let history = history(&root, dir, &identity)?;
    let sources = [
        ("problem", selected.dir.clone()),
        ("fetch", fetch),
        ("submit", root.join(".cpforge").join("submit").join(dir)),
    ];
    let mut source_objects = sources
        .iter()
        .map(|(_, path)| storage::source_object(&root, path).map_err(|e| io(path, e)))
        .collect::<Result<Vec<_>, _>>()?;
    let facts = root.join(".cpforge").join("facts").join(dir);
    source_objects.push(storage::source_object(&root, &facts).map_err(|e| io(&facts, e))?);
    drop(guard);
    storage::crash::barrier("archive.plan_unlocked");
    let (destination_root, layout) =
        settings::destination(&root, &settings, &identity, args.apply)?;
    let mut entries = Vec::new();
    let mut objects = Vec::new();
    let mut source_object = String::new();
    let mut readers = BTreeMap::new();
    let mut refusals = Vec::new();
    let mut remaining = 20_000;
    for ((tree, source), expected_object) in sources.into_iter().zip(&source_objects) {
        if expected_object.is_none() {
            match fs::symlink_metadata(&source) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                _ => {
                    return Err(Error::Workspace(format!(
                        "source_changed: {}",
                        source.display()
                    )));
                }
            }
        }
        let inventory =
            storage::inventory(&root, &source, &mut remaining).map_err(|e| io(&source, e))?;
        if expected_object.as_deref() != Some(inventory.source_object.as_str()) {
            return Err(Error::Workspace(format!(
                "source_changed: {}",
                source.display()
            )));
        }
        if tree == "problem" {
            source_object = inventory.source_object.clone();
        }
        if let Some(reader) = inventory.reader {
            readers.insert(tree, reader);
        }
        objects.push(obj([
            ("tree", s(tree)),
            ("object", s(inventory.source_object)),
        ]));
        refusals.extend(inventory.refusals);
        entries.extend(inventory.entries.into_iter().map(|data| Entry {
            tree,
            data,
            class: None,
            decision: if tree == "submit" && settings.decision("submit") != "keep" {
                "omit"
            } else {
                "keep"
            },
        }));
    }
    if !refusals.is_empty() {
        return Err(Error::Workspace(refusals.join("\n")));
    }
    check_classification_sources(&entries, catalog_hash.as_deref(), &history)?;
    classify(&mut entries, &catalog, &history.roles, &loaded, &settings)?;
    let config = crate::config_commands::archive_config_document(&loaded)?;
    let config_sha256 = hash(&config);
    let destination = obj([("root", native(&destination_root)), ("path", s(&layout))]);
    let target = obj([
        ("kind", s("problem")),
        ("identity", s(&identity)),
        ("dir", s(dir)),
    ]);
    let archive_config = obj([
        ("keep", array(&settings.keep, s)),
        ("discard", array(&settings.discard, s)),
        ("profile", opt(settings.profile.as_deref(), s)),
        ("cleanup", s(&settings.cleanup)),
        ("on_existing", s(&settings.on_existing)),
        ("layout", s(&settings.layout)),
    ]);
    if let Some(object) = &source_objects[3] {
        objects.push(obj([("tree", s("facts")), ("object", s(object))]));
    }
    let reference = obj([
        ("selection", b(selection)),
        ("contests", array(&references, s)),
        ("side_objects", Value::Array(objects)),
        (
            "fetch_records",
            array(entries.iter().filter(|e| e.tree == "fetch"), Entry::binding),
        ),
    ]);
    let binding = obj([
        ("cpf_version", s(env!("CARGO_PKG_VERSION"))),
        ("target", target.clone()),
        (
            "problems",
            array(
                [obj([
                    ("problem", s(&identity)),
                    ("dir", s(dir)),
                    ("source_object", s(&source_object)),
                    ("entries", array(&entries, Entry::binding)),
                    ("config_sha256", s(&config_sha256)),
                    ("references", reference),
                ])],
                |v| v,
            ),
        ),
        ("archive_config", archive_config),
        ("destination", destination.clone()),
    ]);
    let plan_hash = hash(&encode(&binding));
    let mut classes = Vec::new();
    let mut omissions = Vec::new();
    for class in CLASSES {
        let files: Vec<_> = entries.iter().filter(|e| e.class == Some(class)).collect();
        let size = files.iter().map(|e| e.data.size).sum();
        let kept = settings.decision(class) == "keep";
        classes.push(obj([
            ("class", s(class)),
            ("files", n(files.len() as u32)),
            ("bytes", u(size)),
            ("kept", b(kept)),
        ]));
        if !kept && !files.is_empty() {
            omissions.push(obj([
                ("what", s(class)),
                ("count", n(files.len() as u32)),
                ("bytes", u(size)),
            ]));
        }
    }
    if config.len() > 1_048_576 {
        omissions.push(obj([
            ("what", s("config_too_large")),
            ("count", n(1)),
            ("bytes", u(config.len() as u64)),
        ]));
    }
    let (externals, externals_dropped) = payload::externals(&loaded, &selected.dir);
    let documents = payload::check(
        &entries,
        readers
            .get("problem")
            .ok_or_else(|| Error::Workspace("source_changed: problem directory".into()))?,
        &selected,
        &settings,
        &layout,
        &references,
        &contest_details,
        &config,
        &externals,
        &omissions,
        &plan_hash,
        &source_object,
        externals_dropped,
    )?;
    let mut warnings = Vec::new();
    if storage::archive_network_root(&destination_root)? {
        warnings.push(s("network_root"));
    }
    if args.to.is_some()
        && !settings.roots.iter().any(|r| {
            fs::canonicalize(r).is_ok_and(|r| storage::paths::plain(&r) == destination_root)
        })
    {
        warnings.push(s("root_not_in_roots"));
    }
    let snapshot_findings =
        snapshots::report(&destination_root, &layout, &identity, &settings.on_existing)?;
    let other_contests = references
        .iter()
        .any(|name| context.is_none_or(|c| c.name != *name));
    let decision = if settings.cleanup == "keep" {
        "export"
    } else if !other_contests {
        "retire"
    } else {
        "snapshot_only"
    };
    let problem = obj([
        ("problem", s(&identity)),
        ("dir", s(dir)),
        ("decision", s(decision)),
        (
            "reason",
            if settings.cleanup != "keep" && other_contests {
                s("member_of_active_contest")
            } else {
                Null
            },
        ),
        ("destination", destination),
        ("cleanup", s(&settings.cleanup)),
        ("classes", Value::Array(classes)),
        (
            "other_files",
            array(entries.iter().filter(|e| e.class == Some("other")), |e| {
                s(&e.data.path)
            }),
        ),
        ("omissions", Value::Array(omissions)),
        ("externals", Value::Array(externals)),
        ("selection", b(selection)),
        ("contests", array(references, s)),
        (
            "delete_warning",
            if settings.cleanup == "delete" {
                s(DELETE_WARNING)
            } else {
                Null
            },
        ),
    ]);
    let document = crate::archive::documents::plan(
        transport::platform(),
        s(&plan_hash),
        target,
        Value::Array(vec![problem]),
        Value::Array(warnings),
    )
    .map_err(|e| Error::Internal(e.to_string()))?;
    Ok(Planned {
        document,
        snapshot_findings,
        snapshot: publish::SnapshotPlan {
            source_objects,
            cleanup: settings.cleanup,
            workspace: root,
            root: destination_root,
            layout,
            entries,
            readers,
            documents,
            config,
            identity,
            plan: plan_hash,
            decision,
            on_existing: settings.on_existing,
        },
    })
}

pub(crate) fn run(
    mut args: crate::cli::ArchiveArgs,
    config: Option<PathBuf>,
) -> Result<ExitCode, Error> {
    if let Some(txn) = &args.close {
        return cleanup::close::run(txn, args.apply);
    }
    let mut delivery = transport::Delivery::stdout();
    if args.json {
        delivery.preflight()?;
    }
    let result = (|| {
        let (resumed, recovery_exit) = if args.resume.is_some() || args.apply {
            recover::run(
                args.resume.as_ref().and_then(|txn| txn.as_deref()),
                args.apply,
                args.resume.is_some(),
            )?
        } else {
            (Vec::new(), ExitCode::Success)
        };
        let resumed_only = args.resume.is_some();
        let (value, exit) = if resumed_only {
            (recover::document(resumed)?, recovery_exit)
        } else {
            if let Some(target) = args.target.as_deref() {
                if let Some(key) = selection::contest_url_key(target) {
                    let root = crate::workspace_commands::root()?;
                    selection::lookup_contest(&root, target)?;
                    args.target = Some(format!("contest:{key}"));
                }
            }
            if args
                .target
                .as_deref()
                .is_some_and(|target| target.starts_with("contest:"))
            {
                return contest::run(&args, config, &mut delivery, resumed, recovery_exit);
            }
            let mut planned = plan(&args, config.clone(), None)?;
            for finding in &planned.snapshot_findings {
                eprintln!("cpf: {}", crate::human::finding(finding));
            }
            if args.apply
                && args
                    .plan
                    .as_ref()
                    .is_some_and(|hash| hash != &planned.snapshot.plan)
            {
                eprint!(
                    "{}",
                    String::from_utf8_lossy(&human_plan(
                        &planned.document,
                        &args,
                        config.as_deref()
                    ))
                );
                return Err(Error::Workspace(crate::human::human("plan_changed")));
            }
            let (value, exit) = if args.apply {
                for warning in publish::warnings(&planned.document) {
                    eprintln!("cpf: {}", crate::human::finding(warning));
                }
                publish::apply(&mut planned.snapshot)?
            } else {
                (planned.document, ExitCode::Success)
            };
            let mut value = value;
            if let Value::Object(fields) = &mut value {
                if let Some((_, value)) = fields.iter_mut().find(|(key, _)| *key == "resumed") {
                    *value = Value::Array(resumed);
                }
            }
            (
                value,
                if recovery_exit == ExitCode::Success {
                    exit
                } else {
                    recovery_exit
                },
            )
        };
        let bytes = if args.json {
            encode(&value)
        } else {
            human_plan(&value, &args, config.as_deref())
        };
        if args.json {
            delivery.document(&bytes)?;
        } else {
            use std::io::Write;
            let mut stdout = std::io::stdout().lock();
            stdout
                .write_all(&bytes)
                .and_then(|()| stdout.flush())
                .map_err(|e| Error::Workspace(format!("cannot write archive report: {e}")))?;
        }
        Ok(exit)
    })();
    match result {
        Ok(exit) => Ok(exit),
        Err(error) if args.json && !matches!(&error, Error::Delivery(_)) => {
            // Keep the complete human diagnostic: the wire message is bounded
            // and may truncate a source or staging path.
            crate::stderrln!("cpf: error: {error}");
            let exit = error.exit_code();
            let bytes = wire::encode_error(&wire::ErrorDocument {
                platform: transport::platform(),
                command: "archive".into(),
                class: error.class(),
                exit: i64::from(exit as u8),
                error: wire::DocumentError {
                    kind: error.class().token(),
                    message: error.to_string(),
                    path: None,
                },
                diagnostics: Vec::new(),
                diagnostics_dropped: 0,
            })
            .map_err(|e| Error::Internal(e.to_string()))?;
            delivery.document(&bytes)?;
            Ok(exit)
        }
        Err(error) => Err(error),
    }
}
fn human_plan(document: &Value, args: &crate::cli::ArchiveArgs, config: Option<&Path>) -> Vec<u8> {
    let mut out = human(document);
    let v: serde_json::Value = serde_json::from_slice(&encode(document)).expect("archive document");
    if v["document"] != "archive_plan" {
        return out;
    }
    // A runnable hint must preserve the plan's command-line overrides. In particular,
    // contest identities are not accepted as contest operands without `contest:`.
    let target = if v["target"]["kind"] == "contest" {
        format!("contest:{}", v["target"]["dir"].as_str().unwrap_or("?"))
    } else {
        v["target"]["identity"].as_str().unwrap_or("?").to_owned()
    };
    let quote = |word: &str| {
        if !word.is_empty()
            && word
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
        {
            word.to_owned()
        } else {
            format!("'{}'", word.replace('\'', "'\"'\"'"))
        }
    };
    let mut command = String::from("Apply with: cpf");
    if let Some(config) = config {
        command.push_str(&format!(
            " --config {}",
            quote(&config.display().to_string())
        ));
    }
    command.push_str(&format!(" archive {}", quote(&target)));
    for (flag, value) in [
        ("to", args.to.as_ref().map(|p| p.display().to_string())),
        ("keep-profile", args.keep_profile.clone()),
        ("cleanup", args.cleanup.clone()),
        ("on-existing", args.on_existing.clone()),
    ] {
        if let Some(value) = value {
            command.push_str(&format!(" --{flag} {}", quote(&value)));
        }
    }
    command.push_str(&format!(
        " --apply --plan {}\n",
        v["plan"].as_str().unwrap_or("?")
    ));
    out.extend(command.as_bytes());
    out
}

fn human(document: &Value) -> Vec<u8> {
    use std::fmt::Write as _;
    let v: serde_json::Value = serde_json::from_slice(&encode(document)).expect("archive document");
    let text = |v: &serde_json::Value| v.as_str().unwrap_or("?").to_owned();
    let native_path = |v: &serde_json::Value| {
        wire::decode_native(&serde_json::to_vec(v).expect("native path"))
            .map(PathBuf::from)
            .ok()
    };
    let snapshot_line = |out: &mut String, snapshot: &serde_json::Value| {
        if let Some(id) = snapshot["id"].as_str() {
            let state = if snapshot["complete"] == true {
                "complete"
            } else {
                "incomplete"
            };
            let snapshot = native_path(&snapshot["root"])
                .map(|root| root.join(snapshot["path"].as_str().unwrap_or(id)));
            let _ = writeln!(
                out,
                "  snapshot: {} ({state})",
                snapshot
                    .as_deref()
                    .map(crate::human::path)
                    .unwrap_or_else(|| id.into())
            );
        }
    };
    let mut out = String::new();
    match v["document"].as_str().unwrap_or("") {
        "archive_plan" => {
            let _ = writeln!(
                out,
                "Archive plan for {} (dry run; nothing changed)",
                text(&v["target"]["identity"])
            );
            for problem in v["problems"].as_array().into_iter().flatten() {
                let _ = writeln!(out, "  problem: {}", text(&problem["problem"]));
                let root = native_path(&problem["destination"]["root"]);
                if let Some(root) = &root {
                    let destination =
                        root.join(problem["destination"]["path"].as_str().unwrap_or(""));
                    let _ = writeln!(out, "  to: {}", crate::human::path(&destination));
                }
                for kept in [true, false] {
                    let classes = problem["classes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|c| c["kept"] == kept)
                        .filter(|c| c["files"].as_u64().unwrap_or(0) != 0)
                        .map(|c| {
                            let name = match c["class"].as_str().unwrap_or("") {
                                "sources" => "source",
                                "submit" => "submission",
                                "tests:sample" => "sample test",
                                "tests:custom" => "custom test",
                                "tests:stress" => "stress test",
                                "notes" => "notes",
                                "metadata" => "metadata",
                                "stress" => "stress",
                                "fetch" => "download",
                                _ => "other",
                            };
                            let size = c["bytes"]
                                .as_str()
                                .and_then(|s| s.parse().ok())
                                .unwrap_or(0);
                            format!("{} {name} files ({})", c["files"], crate::human::size(size))
                        })
                        .collect::<Vec<_>>();
                    let _ = writeln!(
                        out,
                        "  {}: {}",
                        if kept { "keeps" } else { "drops" },
                        if classes.is_empty() {
                            "nothing".into()
                        } else {
                            classes.join(", ")
                        }
                    );
                }
                let action = match problem["decision"].as_str() {
                    Some("export") => "keep the problem directory",
                    Some("snapshot_only") => {
                        "keep the problem directory (still used by an active contest)"
                    }
                    _ => match problem["cleanup"].as_str() {
                        Some("delete") => "delete the problem directory permanently",
                        Some("quarantine") => "move the problem directory to quarantine",
                        _ => "move the problem directory to the trash",
                    },
                };
                let _ = writeln!(out, "  then: {action}");
                out.push_str("  cleanup: changed files go to quarantine; discarded files go to quarantine when deleting.\n");
                if let Some(warning) = problem["delete_warning"].as_str() {
                    let _ = writeln!(out, "  warning: {warning}");
                }
            }
        }
        "archive" => {
            for problem in v["problems"].as_array().into_iter().flatten() {
                let _ = writeln!(out, "Archived {}", text(&problem["problem"]));
                snapshot_line(&mut out, &problem["snapshot"]);
                for key in ["retirement", "reason"] {
                    if let Some(value) = problem[key].as_str() {
                        let _ = writeln!(out, "  {}", crate::human::human(value));
                    }
                }
                let cleanup = &problem["cleanup"];
                if let Some(state) = cleanup["state"].as_str() {
                    let counts = ["trashed", "quarantined", "deleted", "snapshot_only"]
                        .into_iter()
                        .filter_map(|key| {
                            let count = cleanup[key].as_u64().unwrap_or(0);
                            (count != 0).then(|| format!("{count} {}", crate::human::human(key)))
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    let _ = writeln!(
                        out,
                        "  cleanup: {}{}{}",
                        crate::human::human(state),
                        if counts.is_empty() { "" } else { "; " },
                        counts
                    );
                    for pending in cleanup["unsettled"].as_array().into_iter().flatten() {
                        let _ = writeln!(
                            out,
                            "  kept {}: {}",
                            text(&pending["path"]),
                            crate::human::human(&text(&pending["reason"]))
                        );
                    }
                    if state == "incomplete" {
                        out.push_str("  continue with: cpf archive --resume --apply\n");
                    }
                }
            }
            if let Some(contest) = v["contest"]["contest"].as_str() {
                let _ = writeln!(out, "Archived contest {contest}");
                snapshot_line(&mut out, &v["contest"]["snapshot"]);
                let _ = writeln!(
                    out,
                    "  contest directory: {}",
                    if v["contest"]["retired"] == true {
                        "retired"
                    } else {
                        "kept"
                    }
                );
            }
            if out.is_empty() {
                out.push_str("Archive recovery finished.\n");
            }
        }
        "restore" => {
            for problem in v["restored"].as_array().into_iter().flatten() {
                let _ = writeln!(
                    out,
                    "Restored {} from snapshot {}",
                    text(&problem["problem"]),
                    text(&v["snapshot"]["id"])
                );
                let _ = writeln!(
                    out,
                    "  history: {}",
                    crate::human::human(&text(&problem["history"]))
                );
            }
            if let Some(contest) = v["contest"].as_str() {
                let _ = writeln!(out, "Restored contest {contest}");
            }
            for omission in v["omissions"].as_array().into_iter().flatten() {
                let _ = writeln!(
                    out,
                    "  omitted: {} {} files",
                    omission["count"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| omission["count"].to_string()),
                    crate::human::human(&text(&omission["what"]))
                );
            }
            for external in v["externals"].as_array().into_iter().flatten() {
                if let Some(path) = native_path(&external["value"]["head"]) {
                    let _ = writeln!(
                        out,
                        "  external {}: {} (not restored)",
                        text(&external["kind"]),
                        crate::human::path(&path)
                    );
                }
            }
        }
        _ => out.push_str("Archive operation finished.\n"),
    }
    for key in ["warnings", "findings"] {
        for warning in v[key].as_array().into_iter().flatten() {
            if let Some(warning) = warning.as_str() {
                let _ = writeln!(out, "  note: {}", crate::human::finding(warning));
            }
        }
    }
    out.into_bytes()
}
