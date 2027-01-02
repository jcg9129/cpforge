//! Add-style problem publication and replayable contest membership.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

use crate::config::{ConfigRequest, Environment, Operation, Severity, load_config};
use crate::error::Error;
use crate::names::{self, Identifier, ProblemIdentity, Resolution};
use crate::selection::record_result;
use crate::storage::{
    self, Cleanup, ErrorKind, Record, StorageError, WorkspaceGuard, WorkspaceLock, crash,
};
use crate::workspace::{Report, cleanup_warning, find_root, publication_warnings};

#[derive(Debug, Default)]
pub(crate) struct Options {
    pub title: Option<String>,
    pub template: Option<PathBuf>,
    pub no_template: bool,
    pub config_path: Option<PathBuf>,
}

pub(crate) fn add(
    name: &str,
    contest: Option<&str>,
    label: Option<&str>,
    language: Option<&str>,
    options: &Options,
) -> Result<(), Error> {
    let name = Identifier::new(name)
        .map_err(|error| Error::Workspace(format!("invalid problem name: {error}; use ASCII letters, digits, hyphens, underscores or dots (start with a letter or digit)")))?;
    let contest = contest
        .map(Identifier::new)
        .transpose()
        .map_err(|error| Error::Workspace(format!("invalid contest id: {error}")))?;
    if let Some(label) = label {
        validate_label(label).map_err(Error::Workspace)?;
    }
    let now = crate::organisation::now()?;
    let current = std::env::current_dir()
        .map_err(|error| Error::Workspace(format!("cannot read current directory: {error}")))?;
    let root = find_root(&current)?;
    let lock = WorkspaceLock::new(root)?;
    let guard = lock.acquire("add")?;
    let mut report = Report::default();
    if let Some(warning) = guard.recovery_warning() {
        for (path, error) in warning.paths.iter().zip(&warning.errors) {
            report.warnings.push(format!(
                "leftover recovery incomplete at {}: {error}",
                crate::human::path(path)
            ));
        }
    }
    let result = add_locked(
        &guard,
        &name,
        contest.as_ref(),
        label,
        language,
        options,
        &now,
        &mut report,
    );
    for line in report.lines {
        println!("{line}");
    }
    for warning in report.warnings {
        crate::stderrln!("cpf: warning: {warning}");
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn add_locked(
    guard: &WorkspaceGuard<'_>,
    name: &Identifier,
    contest: Option<&Identifier>,
    label: Option<&str>,
    language: Option<&str>,
    options: &Options,
    now: &str,
    report: &mut Report,
) -> Result<(), Error> {
    crate::workspace::layout::validate_local(guard.root(), &ProblemIdentity::local(name.clone()))
        .map_err(Error::Workspace)?;
    if let Some(contest) = contest {
        let identity = ProblemIdentity::local(contest.clone());
        crate::workspace::layout::validate_local(guard.root(), &identity)
            .map_err(Error::Workspace)?;
        crate::workspace::layout::check_creation_key(guard.root(), "contests", &identity)?;
    }
    crash::point("add.locked");
    crate::workspace::layout::check_creation_key(
        guard.root(),
        "problems",
        &ProblemIdentity::local(name.clone()),
    )?;
    let created = if problem_exists(guard, name)? {
        false
    } else {
        create_problem(guard, name, language, options, now, report)?
    };
    let directory =
        crate::workspace::layout::problem(guard.root(), &ProblemIdentity::local(name.clone()))?;
    let relative = crate::human::workspace_path(guard.root(), &directory);
    let separator = std::path::MAIN_SEPARATOR;
    if created {
        report
            .lines
            .insert(0, format!("created {relative}{separator}"));
    } else {
        report
            .lines
            .push(format!("kept existing {relative}{separator}"));
    }
    if let Some(contest) = contest {
        let identity = ProblemIdentity::local(name.clone()).to_string();
        if let Err(error) = add_membership(guard, contest, &identity, label, report) {
            // Partial only when this invocation committed the problem (S §5.2
            // step 5); an existing problem leaves nothing committed.
            let message = format!(
                "problem {}; contest membership failed: {error}",
                if created { "created" } else { "already exists" }
            );
            return Err(if created {
                Error::Partial(message)
            } else {
                Error::Workspace(message)
            });
        }
    }
    Ok(())
}

fn problem_exists(guard: &WorkspaceGuard<'_>, name: &Identifier) -> Result<bool, Error> {
    let (resolution, detail) = crate::selection::inspect_problem(guard.root(), name)?;
    match resolution {
        Resolution::Create => Ok(false),
        Resolution::Exists => Ok(true),
        Resolution::NameCollision { reason, entries } => {
            let directory = crate::workspace::layout::problem(
                guard.root(),
                &ProblemIdentity::local(name.clone()),
            )?;
            let parent = directory.parent().expect("mapped parent");
            let entries = entries
                .iter()
                .map(|entry| crate::human::workspace_path(guard.root(), &parent.join(entry)))
                .collect::<Vec<String>>()
                .join(", ");
            Err(Error::Workspace(format!(
                "name collision with {entries}: {}; {detail}",
                crate::human::collision_reason(reason)
            )))
        }
    }
}

fn configuration_error(diagnostics: &[crate::config::Diagnostic]) -> Error {
    // Each diagnostic already names its origin and severity.
    let mut message = String::from("configuration failed");
    for diagnostic in diagnostics {
        message.push_str("\n  ");
        message.push_str(&crate::human::diagnostic(diagnostic));
    }
    Error::Config(message)
}

fn create_problem(
    guard: &WorkspaceGuard<'_>,
    name: &Identifier,
    language: Option<&str>,
    options: &Options,
    now: &str,
    report: &mut Report,
) -> Result<bool, Error> {
    let loaded = load_config(&ConfigRequest {
        environment: Environment {
            home: std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(PathBuf::from),
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
            appdata: std::env::var_os("APPDATA"),
        },
        current_dir: guard.root().to_path_buf(),
        config_path: options.config_path.clone(),
        workspace_root: Some(guard.root().to_path_buf()),
        problem_file: Some(
            crate::workspace::layout::problem(guard.root(), &ProblemIdentity::local(name.clone()))?
                .join("problem.toml"),
        ),
        prospective_problem: Some(problem_record(name, language, None)),
        operation: Operation::Other,
        ..ConfigRequest::default()
    });
    materialize_problem(guard, name, language, &loaded, options, now, report)
}

type ProblemMaterial = (DocumentMut, Option<(String, Vec<u8>)>);

/// Fetch shares add's configuration and template rules, but stages its catalog
/// and samples before the single directory publication.
pub(crate) fn fetch_material(
    guard: &WorkspaceGuard<'_>,
    name: &Identifier,
    identity: &str,
    now: &str,
    config_path: Option<PathBuf>,
) -> Result<ProblemMaterial, Error> {
    let mut document = problem_record(name, None, None)
        .parse::<DocumentMut>()
        .expect("problem record");
    document["problem"]["id"] = value(identity);
    let loaded = load_config(&ConfigRequest {
        environment: Environment {
            home: std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(PathBuf::from),
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
            appdata: std::env::var_os("APPDATA"),
        },
        current_dir: guard.root().into(),
        config_path,
        workspace_root: Some(guard.root().into()),
        problem_file: Some(
            crate::workspace::layout::problem(
                guard.root(),
                &ProblemIdentity::parse(identity).map_err(|e| Error::Workspace(e.to_string()))?,
            )?
            .join("problem.toml"),
        ),
        prospective_problem: Some(document.to_string()),
        operation: Operation::Other,
        ..ConfigRequest::default()
    });
    if loaded.has_errors() {
        return Err(configuration_error(loaded.diagnostics()));
    }
    let template = if loaded.merged().default_language().is_some() {
        loaded
            .target()
            .map_err(|e| configuration_error(&e.diagnostics))?
            .template_destination()
            .map_err(|e| Error::Config(e.to_string()))?
            .map(|(template, destination)| {
                Ok::<_, Error>((
                    solution_destination(destination.value.components())?,
                    read_template(&template.value)?,
                ))
            })
            .transpose()?
    } else {
        None
    };
    document = problem_record(name, None, template.as_ref().map(|(p, _)| p.as_str()))
        .parse::<DocumentMut>()
        .expect("problem record");
    document["problem"]["id"] = value(identity);
    document["problem"]["created_at"] = value(now);
    if let Some(created) = document
        .get_mut("files")
        .and_then(|f| f.get_mut("created"))
        .and_then(Item::as_array_mut)
    {
        for entry in created.iter_mut() {
            entry
                .as_inline_table_mut()
                .expect("created file")
                .insert("command", "fetch".into());
        }
    }
    Ok((document, template))
}

/// Resolve the prospective record before staging or publishing any files.
#[allow(clippy::too_many_arguments)]
fn materialize_problem(
    guard: &WorkspaceGuard<'_>,
    name: &Identifier,
    language: Option<&str>,
    loaded: &crate::config::LoadedConfig,
    options: &Options,
    now: &str,
    report: &mut Report,
) -> Result<bool, Error> {
    if loaded.has_errors() {
        return Err(configuration_error(loaded.diagnostics()));
    }
    let unresolved = language.is_none() && loaded.merged().default_language().is_none();
    let target = if unresolved {
        None
    } else {
        Some(
            loaded
                .target()
                .map_err(|error| configuration_error(&error.diagnostics))?,
        )
    };
    for diagnostic in loaded
        .diagnostics()
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Warning)
    {
        report.warnings.push(diagnostic.to_string());
    }
    let template = if options.no_template {
        None
    } else if let Some(path) = &options.template {
        let target = target.ok_or_else(|| {
            Error::Config("a template override requires a resolved language".into())
        })?;
        let [destination] = target.solution_files.as_slice() else {
            return Err(Error::Config(
                "a template requires exactly one solution file".into(),
            ));
        };
        Some((
            solution_destination(destination.value.components())?,
            read_template(path)?,
        ))
    } else if let Some(target) = target {
        target
            .template_destination()
            .map_err(|error| Error::Config(error.to_string()))?
            .map(|(template, destination)| {
                let destination = solution_destination(destination.value.components())?;
                let bytes = read_template(&template.value)?;
                Ok::<_, Error>((destination, bytes))
            })
            .transpose()?
    } else {
        None
    };
    let mut document = problem_record(
        name,
        language,
        template.as_ref().map(|(path, _)| path.as_str()),
    )
    .parse::<DocumentMut>()
    .expect("generated problem");
    document["problem"]["created_at"] = value(now);
    if let Some(title) = &options.title {
        document["problem"]["title"] = value(title);
    }
    let created = publish_problem(
        guard,
        name,
        document.to_string().as_bytes(),
        template.as_ref(),
        report,
    )?;
    if let (true, Some((destination, _))) = (created, &template) {
        let dir =
            crate::workspace::layout::problem(guard.root(), &ProblemIdentity::local(name.clone()))?;
        report.lines.push(format!(
            "created {}",
            crate::human::workspace_path(guard.root(), &dir.join(destination))
        ));
    }
    if created && template.is_none() {
        report.lines.push(if unresolved {
            "language unresolved; created problem without a solution file".into()
        } else {
            "no template; created problem without a solution file".into()
        });
    }
    Ok(created)
}

/// The copied solution is a tool-written path: every component must be a
/// portable component (storage §2, §2.1), and it may not replace the record.
fn solution_destination(components: &[String]) -> Result<String, Error> {
    let path = components.join("/");
    for component in components {
        names::PortableComponent::new(component.as_str()).map_err(|error| {
            Error::Config(format!(
                "template destination {path} is not portable: {component:?}: {error}"
            ))
        })?;
    }
    if components.len() == 1
        && names::collides_with_native("problem.toml", std::ffi::OsStr::new(&components[0]))
    {
        return Err(Error::Config(format!(
            "template destination {path} would replace problem.toml"
        )));
    }
    Ok(path)
}

/// Render the staged `problem.toml` with standard (non-inline) tables.
fn problem_record(name: &Identifier, language: Option<&str>, solution: Option<&str>) -> String {
    // Indexing a missing key with toml_edit creates an inline table, so every
    // section is built as an explicit table with a blank line before its header.
    fn section(document: &mut DocumentMut, key: &str, fill: impl FnOnce(&mut Table)) {
        let mut table = Table::new();
        table.decor_mut().set_prefix("\n");
        fill(&mut table);
        document.insert(key, Item::Table(table));
    }
    let mut document = DocumentMut::new();
    document.insert("schema", value(1));
    section(&mut document, "problem", |table| {
        table.insert(
            "id",
            value(ProblemIdentity::local(name.clone()).to_string()),
        );
    });
    if let Some(language) = language {
        section(&mut document, "config", |table| {
            table.insert("language", value(language));
        });
    }
    if let Some(path) = solution {
        let mut entry = toml_edit::InlineTable::new();
        entry.insert("path", path.into());
        entry.insert("command", "add".into());
        let mut created = toml_edit::Array::new();
        created.push(entry);
        section(&mut document, "files", |table| {
            table.insert("created", value(created));
        });
    }
    document.to_string()
}

fn publish_problem(
    guard: &WorkspaceGuard<'_>,
    name: &Identifier,
    metadata: &[u8],
    template: Option<&(String, Vec<u8>)>,
    report: &mut Report,
) -> Result<bool, Error> {
    let identity = ProblemIdentity::local(name.clone());
    crate::workspace::layout::validate_local(guard.root(), &identity).map_err(Error::Workspace)?;
    crate::workspace::layout::check_creation_key(guard.root(), "problems", &identity)?;
    let target = crate::workspace::layout::problem(guard.root(), &identity)?;
    stage_and_publish(guard, &target, &identity, metadata, template, report)
}

pub(crate) fn stage_and_publish(
    guard: &WorkspaceGuard<'_>,
    target: &Path,
    identity: &ProblemIdentity,
    metadata: &[u8],
    template: Option<&(String, Vec<u8>)>,
    report: &mut Report,
) -> Result<bool, Error> {
    let name = identity.name();
    let placeholder = matches!(identity, ProblemIdentity::Remote(_));
    guard.create_dir_all(".cpforge/staging")?;
    let stage = loop {
        let mut bits = [0_u8; 16];
        getrandom::fill(&mut bits)
            .map_err(|error| Error::Workspace(format!("cannot generate staging id: {error}")))?;
        let path = guard.check_path(format!(
            ".cpforge/staging/{:032x}",
            u128::from_le_bytes(bits)
        ))?;
        match fs::create_dir(&path) {
            Ok(()) => break path,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(StorageError::io(path, error).into()),
        }
    };
    let mut publication_attempted = false;
    let result: Result<bool, Error> = (|| {
        write_staged(guard, &stage.join("problem.toml"), metadata)?;
        if let Some((destination, bytes)) = template {
            write_staged(guard, &stage.join(destination), bytes)?;
        }
        crash::point(if placeholder {
            "fetch.placeholder_staged"
        } else {
            "add.staged"
        });
        crate::workspace::layout::check_creation_key(guard.root(), "problems", identity)?;
        guard.create_dir_all(target.parent().expect("problem parent"))?;
        let target = guard.check_path(target)?;
        publication_attempted = true;
        match storage::publish_dir_noclobber(guard, &stage, &target) {
            Ok(published) => {
                publication_warnings(report, &target, &published);
                if placeholder && fs::symlink_metadata(&stage).is_ok() {
                    clean_stage(guard, &stage, report);
                }
                crash::point(if placeholder {
                    "fetch.placeholder_published"
                } else {
                    "add.published"
                });
                Ok(true)
            }
            Err(mut error) => {
                // This command owns the staged tree and removes it on every
                // pre-commit failure, rather than waiting for the next recovery.
                clean_stage(guard, &stage, report);
                // Cleanup failures are already retained in the command report.
                error.cleanup = Cleanup::Done;
                if matches!(&error.kind, ErrorKind::Exists { .. }) {
                    if placeholder {
                        // The caller repeats the full locked classification.
                        return Ok(false);
                    }
                    if problem_exists(guard, name)? {
                        return Ok(false);
                    }
                    return Err(Error::Workspace(format!(
                        "name collision: native destination exists for {}: {error}",
                        name.as_str()
                    )));
                }
                Err(error.into())
            }
        }
    })();
    if result.is_err() && !publication_attempted {
        clean_stage(guard, &stage, report);
    }
    result
}

fn write_staged(guard: &WorkspaceGuard<'_>, path: &Path, bytes: &[u8]) -> Result<(), Error> {
    guard.create_dir_all(path.parent().expect("staged file parent"))?;
    let path = guard.check_path(path)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| StorageError::io(&path, error))?;
    file.write_all(bytes)
        .map_err(|error| StorageError::io(path, error))?;
    Ok(())
}

fn clean_stage(guard: &WorkspaceGuard<'_>, stage: &Path, report: &mut Report) {
    match storage::remove_tree(guard, stage) {
        Ok(walk) if walk.errors.is_empty() && walk.skipped.is_empty() => {}
        Ok(walk) => {
            for (path, error) in walk.errors {
                report.warnings.push(format!(
                    "cleanup pending: {}: {error}",
                    crate::human::path(&path)
                ));
            }
            for skipped in walk.skipped {
                report.warnings.push(format!(
                    "cleanup pending: {}: {}",
                    crate::human::path(&skipped.path),
                    crate::human::skip_reason(skipped.reason)
                ));
            }
        }
        Err(error) => {
            report.warnings.push(format!("cleanup pending: {error}"));
        }
    }
}

/// The template lives outside the workspace and is only read, so links are
/// followed (storage contract §2); it must resolve to a regular file.
fn read_template(path: &Path) -> Result<Vec<u8>, Error> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Never block on a FIFO named as the template.
        options.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let mut file = options.open(path).map_err(|error| {
        Error::Config(format!("template {}: {error}", crate::human::path(path)))
    })?;
    let metadata = file.metadata().map_err(|error| {
        Error::Config(format!("template {}: {error}", crate::human::path(path)))
    })?;
    if !metadata.is_file() {
        return Err(Error::Config(format!(
            "template {} is not a regular file",
            crate::human::path(path)
        )));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|error| {
        Error::Config(format!("template {}: {error}", crate::human::path(path)))
    })?;
    Ok(bytes)
}

pub(crate) fn validate_label(label: &str) -> Result<(), String> {
    let valid = (1..=16).contains(&label.len())
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if valid {
        Ok(())
    } else {
        Err("label must be 1-16 ASCII letters, digits, `-` or `_`".into())
    }
}

pub(crate) fn contest_members(document: &DocumentMut) -> Result<(), String> {
    if let Some(contest) = document.get("contest") {
        if !contest.is_table_like() {
            return Err("contest must be a table ([contest])".into());
        }
        let id = contest
            .get("id")
            .and_then(Item::as_str)
            .ok_or("[contest] id must be a string")?;
        names::ContestIdentity::parse(id).map_err(|error| error.to_string())?;
    }
    let Some(item) = document.get("problem") else {
        return Ok(());
    };
    let records = item
        .as_array_of_tables()
        .ok_or("problem must be an array of records ([[problem]])")?;
    let mut ids: BTreeSet<String> = BTreeSet::new();
    let mut labels: BTreeSet<String> = BTreeSet::new();
    for record in records {
        let id = record
            .get("id")
            .and_then(Item::as_str)
            .ok_or("member id must be a string")?;
        ProblemIdentity::parse(id).map_err(|error| error.to_string())?;
        if !ids.insert(id.to_owned()) {
            return Err(format!("duplicate member id {id:?}"));
        }
        if let Some(label) = record.get("label") {
            let label = label.as_str().ok_or("member label must be a string")?;
            validate_label(label)?;
            if !labels.insert(label.to_owned()) {
                return Err(format!("duplicate member label {label:?}"));
            }
        }
    }
    Ok(())
}

pub(crate) fn check_contest(document: &DocumentMut, root: &Path, dir: &Path) -> Result<(), String> {
    // The edit primitive has already bounded and parsed this fresh baseline.
    // Check the schema directly so rendering cannot change the byte-size check.
    if let Some(item) = document.get("schema") {
        let schema = item
            .as_integer()
            .ok_or("malformed: `schema` is not an integer")?;
        if schema > 1 {
            return Err(format!("too_new: schema {schema}, supported 1"));
        }
        if schema < 1 {
            return Err(format!(
                "malformed: schema {schema} is older than supported 1"
            ));
        }
    }
    contest_members(document).map_err(|reason| format!("malformed: {reason}"))?;
    crate::selection::contest_binding_at(root, dir, document)
}

fn append_member(document: &mut DocumentMut, id: &str, label: Option<&str>) -> Result<(), String> {
    if let Some(records) = document.get("problem").and_then(Item::as_array_of_tables) {
        if let Some(record) = records
            .iter()
            .find(|record| record.get("id").and_then(Item::as_str) == Some(id))
        {
            let existing = record.get("label").and_then(Item::as_str);
            if label.is_some() && existing != label {
                return Err(format!(
                    "label conflict for {id}: existing {existing:?}, requested {label:?}"
                ));
            }
            return Ok(());
        }
        if let Some(label) = label {
            if records
                .iter()
                .any(|record| record.get("label").and_then(Item::as_str) == Some(label))
            {
                return Err(format!(
                    "label conflict: {label:?} already belongs to another problem"
                ));
            }
        }
    } else {
        document["problem"] = Item::ArrayOfTables(ArrayOfTables::new());
    }
    let mut record = Table::new();
    record.decor_mut().set_prefix("\n");
    record["id"] = value(id);
    if let Some(label) = label {
        record["label"] = value(label);
    }
    document["problem"]
        .as_array_of_tables_mut()
        .expect("checked contest members")
        .push(record);
    Ok(())
}

fn add_membership(
    guard: &WorkspaceGuard<'_>,
    contest: &Identifier,
    id: &str,
    label: Option<&str>,
    report: &mut Report,
) -> Result<(), Error> {
    crate::workspace::layout::check_creation_key(
        guard.root(),
        "contests",
        &ProblemIdentity::local(contest.clone()),
    )?;
    let target =
        crate::workspace::layout::contest(guard.root(), &ProblemIdentity::local(contest.clone()))?;
    let contests = guard.create_dir_all(target.parent().expect("contest parent"))?;
    for entry in fs::read_dir(&contests).map_err(|error| StorageError::io(&contests, error))? {
        let entry = entry.map_err(|error| StorageError::io(&contests, error))?;
        if names::collides_with_native(contest.as_str(), &entry.file_name())
            && entry.file_name() != std::ffi::OsStr::new(contest.as_str())
        {
            return Err(Error::Workspace(format!(
                "contest name collision with {}",
                crate::human::path(&entry.path())
            )));
        }
    }
    let directory = guard.create_dir_all(contests.join(contest.as_str()))?;
    let path = guard.check_path(directory.join("contest.toml"))?;
    let mut record = storage::read_user_record(&path, 1, contest_members);
    if matches!(record, Record::Missing) {
        match storage::publish_file_noclobber(guard, &path, b"schema = 1\n") {
            Ok(published) => {
                publication_warnings(report, &path, &published);
                report.lines.push(format!(
                    "created {}",
                    crate::human::workspace_path(guard.root(), &path)
                ));
                crash::point("add.contest_created");
            }
            Err(error) if matches!(&error.kind, ErrorKind::Exists { .. }) => {
                cleanup_warning(report, &error.cleanup);
            }
            Err(error) => return Err(error.into()),
        }
        guard.check_path(&path)?;
        record = storage::read_user_record(&path, 1, contest_members);
    }
    record_result(record)
        .map_err(|reason| Error::Workspace(format!("{} is {reason}", crate::human::path(&path))))?;
    let published = storage::edit_toml_replay(
        guard,
        &path,
        |document| check_contest(document, guard.root(), &directory),
        |document| append_member(document, id, label),
    )
    .map_err(|error| Error::Workspace(format!("{}: {error}", crate::human::path(&path))))?;
    publication_warnings(report, &path, &published);
    crash::point("add.member_added");
    report.lines.push(format!(
        "{} {id} in contest {}",
        if published.committed { "added" } else { "kept" },
        contest.as_str()
    ));
    Ok(())
}

#[cfg(all(test, feature = "storage-test-hooks"))]
mod tests {
    use super::*;
    use crate::storage::{LockOptions, TestHooks};

    #[derive(Debug)]
    struct Directory(PathBuf);

    impl Directory {
        fn new() -> Self {
            let mut bits = [0_u8; 16];
            getrandom::fill(&mut bits).unwrap();
            let path = std::env::temp_dir().join(format!(
                "cpforge-add-storage-{:032x}",
                u128::from_le_bytes(bits)
            ));
            fs::create_dir(&path).unwrap();
            Self(crate::storage::paths::plain(
                &fs::canonicalize(path).unwrap(),
            ))
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const METADATA: &[u8] = b"schema = 1\n\n[problem]\nid = \"local:one\"\n";

    #[test]
    fn prospective_solution_files_control_template_materialization_before_publication() {
        for (solutions, count) in [
            ("['solution.cpp']", 1),
            ("[]", 0),
            ("['solution.cpp', 'grader.cpp']", 2),
        ] {
            let dir = Directory::new();
            fs::write(dir.0.join("cpforge.toml"), "schema = 1\n").unwrap();
            fs::write(
                dir.0.join("user.toml"),
                "schema = 1\n[languages.cpp]\ntemplate = { path = 'template.cpp' }\n",
            )
            .unwrap();
            let template = b"// contestant template\n";
            fs::write(dir.0.join("template.cpp"), template).unwrap();
            let lock = WorkspaceLock::new(&dir.0).unwrap();
            let guard = lock.acquire("materialize prospective problem").unwrap();
            guard.create_dir_all(".cpforge/staging").unwrap();
            let name = Identifier::new("one").unwrap();
            let loaded = load_config(&ConfigRequest {
                current_dir: dir.0.clone(),
                workspace_root: Some(dir.0.clone()),
                config_path: Some(dir.0.join("user.toml")),
                problem_file: Some(dir.0.join("problems").join("one").join("problem.toml")),
                prospective_problem: Some(format!(
                    "schema = 1\n[problem]\nid = 'local:one'\n[config]\nlanguage = 'cpp'\nsources = ['solution.cpp', 'grader.cpp']\nsolution_files = {solutions}\n"
                )),
                ..ConfigRequest::default()
            });
            assert!(!loaded.has_errors(), "{:?}", loaded.diagnostics());
            let mut report = Report::default();
            let result = materialize_problem(
                &guard,
                &name,
                Some("cpp"),
                &loaded,
                &Options::default(),
                "2026-11-24T10:00:00.000Z",
                &mut report,
            );
            let problem = dir.0.join("problems").join("one");
            if count == 1 {
                assert!(result.unwrap());
                assert_eq!(fs::read(problem.join("solution.cpp")).unwrap(), template);
                assert!(!problem.join("main.cpp").exists());
                assert!(!problem.join("grader.cpp").exists());
                let metadata = fs::read_to_string(problem.join("problem.toml")).unwrap();
                let metadata: DocumentMut = metadata.parse().unwrap();
                let created = metadata["files"]["created"].as_array().unwrap();
                assert_eq!(created.len(), 1);
                assert_eq!(
                    created
                        .get(0)
                        .unwrap()
                        .as_inline_table()
                        .unwrap()
                        .get("path")
                        .unwrap()
                        .as_str(),
                    Some("solution.cpp")
                );
            } else {
                let error = result.unwrap_err();
                assert_eq!(error.exit_code(), crate::exit::ExitCode::Config);
                assert!(
                    error
                        .to_string()
                        .contains(&format!("found {count} solution files"))
                );
                assert!(!problem.exists());
                assert!(report.lines.is_empty());
            }
            assert_eq!(
                fs::read_dir(dir.0.join(".cpforge").join("staging"))
                    .unwrap()
                    .count(),
                0
            );
        }
    }

    #[test]
    fn failed_directory_publications_remove_staging_without_publishing() {
        for hooks in [
            TestHooks {
                fail_pre_commit_sync: true,
                ..TestHooks::default()
            },
            TestHooks {
                force_directory_unsupported: true,
                ..TestHooks::default()
            },
            TestHooks {
                force_cross_filesystem: true,
                ..TestHooks::default()
            },
            TestHooks {
                fail_publish_permission_denied: true,
                ..TestHooks::default()
            },
        ] {
            let dir = Directory::new();
            let lock = WorkspaceLock::new(&dir.0).unwrap();
            let guard = lock
                .acquire_with_options(
                    "add",
                    LockOptions {
                        test_hooks: hooks,
                        ..LockOptions::default()
                    },
                )
                .unwrap();
            let mut report = Report::default();
            let name = Identifier::new("one").unwrap();
            publish_problem(&guard, &name, METADATA, None, &mut report).unwrap_err();
            assert!(!dir.0.join("problems/one").exists());
            assert_eq!(
                fs::read_dir(dir.0.join(".cpforge/staging"))
                    .unwrap()
                    .count(),
                0
            );
            assert!(report.warnings.is_empty());
        }
    }

    #[test]
    fn committed_publication_warns_once_and_membership_still_completes() {
        let dir = Directory::new();
        let lock = WorkspaceLock::new(&dir.0).unwrap();
        let guard = lock
            .acquire_with_options(
                "add",
                LockOptions {
                    test_hooks: TestHooks {
                        post_commit_sync_failure: true,
                        ..TestHooks::default()
                    },
                    ..LockOptions::default()
                },
            )
            .unwrap();
        let mut report = Report::default();
        assert!(
            publish_problem(
                &guard,
                &Identifier::new("one").unwrap(),
                METADATA,
                None,
                &mut report
            )
            .unwrap()
        );
        assert_eq!(report.warnings.len(), 1);
        add_membership(
            &guard,
            &Identifier::new("round").unwrap(),
            "local:one",
            Some("A"),
            &mut report,
        )
        .unwrap();
        assert_eq!(report.warnings.len(), 3);
        assert!(
            report
                .warnings
                .iter()
                .all(|warning| warning.contains("durability uncertain"))
        );
        assert_eq!(
            fs::read(dir.0.join("problems/one/problem.toml")).unwrap(),
            METADATA
        );
        let bytes = fs::read(dir.0.join("contests/round/contest.toml")).unwrap();
        add_membership(
            &guard,
            &Identifier::new("round").unwrap(),
            "local:one",
            Some("A"),
            &mut report,
        )
        .unwrap();
        assert_eq!(report.warnings.len(), 3);
        assert_eq!(
            fs::read(dir.0.join("contests/round/contest.toml")).unwrap(),
            bytes
        );
    }

    #[test]
    fn directory_publication_exists_is_reclassified_before_reuse() {
        for (bytes, message) in [
            (METADATA, None),
            (
                b"schema = 99\n".as_slice(),
                Some("problem.toml was written by a newer cpf"),
            ),
            (b"schema = [".as_slice(), Some("malformed")),
            (
                b"[problem]\nid = 'local:other'\n".as_slice(),
                Some("the problem identity does not match its folder"),
            ),
        ] {
            let dir = Directory::new();
            let lock = WorkspaceLock::new(&dir.0).unwrap();
            let guard = lock.acquire("add").unwrap();
            let name = Identifier::new("one").unwrap();
            assert!(!problem_exists(&guard, &name).unwrap());
            // An outside creator publishes between the lexical check and rename.
            guard.create_dir_all("problems/one").unwrap();
            fs::write(dir.0.join("problems/one/problem.toml"), bytes).unwrap();
            fs::write(dir.0.join("problems/one/keep"), b"protected").unwrap();
            let mut report = Report::default();
            let result = publish_problem(&guard, &name, METADATA, None, &mut report);
            if let Some(message) = message {
                assert!(result.unwrap_err().to_string().contains(message));
            } else {
                assert!(!result.unwrap());
            }
            assert_eq!(
                fs::read(dir.0.join("problems/one/problem.toml")).unwrap(),
                bytes
            );
            assert_eq!(
                fs::read(dir.0.join("problems/one/keep")).unwrap(),
                b"protected"
            );
            assert_eq!(
                fs::read_dir(dir.0.join(".cpforge/staging"))
                    .unwrap()
                    .count(),
                0
            );
        }
    }
}
