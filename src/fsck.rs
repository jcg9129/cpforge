//! Locked inspection and conservative repair of workspace records.
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item};

use crate::error::Error;
use crate::exit::ExitCode;
use crate::names::{self, Identifier, ProblemIdentity};
use crate::storage::job::{self, ProbeOutcome};
use crate::storage::{self, Record, WorkspaceGuard, WorkspaceLock, facts, job_seq};
use crate::workspace_files as files;

pub(crate) fn run(apply: bool, config_path: Option<PathBuf>) -> Result<ExitCode, Error> {
    let root = crate::workspace_commands::root()?;
    // Capture purge leftovers before the lock's recovery can remove them.
    let purge_leftovers = crate::archive::maintenance::purge_leftovers(&root);
    let lock = WorkspaceLock::new(&root)?;
    let guard = if apply {
        lock.acquire("fsck")?
    } else {
        lock.inspect("fsck plan")?
    };
    crate::workspace_commands::recovery_warnings(&guard);
    let mut inspection = Inspection {
        guard: &guard,
        output: purge_leftovers,
        contests: Vec::new(),
        orphan_facts: Vec::new(),
    };
    inspection.inspect(config_path.clone())?;
    let result = if apply { inspection.apply() } else { Ok(()) };
    inspection
        .output
        .push_str(&crate::active_link::fsck(&guard, apply && result.is_ok()));
    inspection.output.push_str(&crate::submit::link::fsck(
        &guard,
        apply && result.is_ok(),
        config_path,
    ));
    let mut output = std::mem::take(&mut inspection.output);
    drop(inspection);
    drop(guard);
    let store = storage::build_cache::Store::new(&root, u64::MAX)
        .map_err(|error| Error::Workspace(error.to_string()))?;
    let cache = store.maintain(
        if apply {
            storage::build_cache::Maintenance::Repair
        } else {
            storage::build_cache::Maintenance::Inspect
        },
        &crate::supervisor::CancelToken::new(),
    );
    for finding in &cache.findings {
        let _ = writeln!(output, "build cache: {finding}");
    }
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(output.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|e| Error::Workspace(format!("cannot write output: {e}")))?;
    result?;
    Ok(if cache.errors != 0 {
        ExitCode::Workspace
    } else {
        ExitCode::Success
    })
}

struct Inspection<'a, 'g> {
    guard: &'a WorkspaceGuard<'g>,
    output: String,
    contests: Vec<PathBuf>,
    orphan_facts: Vec<(PathBuf, Identifier)>,
}

impl Inspection<'_, '_> {
    fn note(&mut self, path: &Path, message: impl std::fmt::Display) {
        let path = path.strip_prefix(self.guard.root()).unwrap_or(path);
        let _ = writeln!(self.output, "{}: {message}", path.display());
    }

    /// Schema-first classification is displayed even for records we cannot use.
    fn record<T, E: std::fmt::Display>(&mut self, path: &Path, record: Record<T, E>) -> Option<T> {
        match record {
            Record::Valid(value) => {
                self.note(path, "valid (schema 1)");
                Some(value)
            }
            Record::Missing => {
                self.note(path, "missing");
                None
            }
            Record::Unreadable(error) => {
                self.note(path, format!("unreadable: {error}"));
                None
            }
            Record::Malformed(error) => {
                self.note(path, format!("malformed: {error}"));
                None
            }
            Record::TooNew { schema, supported } => {
                self.note(
                    path,
                    format!("too_new: schema {schema}, supported {supported}; kept"),
                );
                None
            }
        }
    }

    fn entries(&mut self, dir: &Path) -> Vec<PathBuf> {
        match entries(self.guard, dir) {
            Ok(entries) => entries,
            Err(error) => {
                self.note(dir, format!("unreadable: {error}"));
                Vec::new()
            }
        }
    }

    fn directory(&mut self, path: &Path) -> bool {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_dir() && !storage::is_link(&metadata) => true,
            Ok(_) => {
                self.note(
                    path,
                    "unexpected entry (expected directory, no links); kept",
                );
                false
            }
            Err(error) => {
                self.note(path, format!("unreadable: {error}"));
                false
            }
        }
    }

    fn inspect(&mut self, config_path: Option<PathBuf>) -> Result<(), Error> {
        let root = self.guard.root();
        let marker = root.join("cpforge.toml");
        self.record(
            &marker,
            storage::read_user_record(&marker, 1, |_| Ok::<_, String>(())),
        );
        let metadata = root.join(".cpforge");
        for path in self.entries(&metadata) {
            let name = path.file_name().and_then(|s| s.to_str());
            match name {
                Some(
                    "runs" | "cache" | "staging" | "facts" | "submit" | "archive" | "quarantine"
                    | "fetch" | "downloads" | "layout",
                ) => {
                    self.directory(&path);
                }
                Some("lock") => {} // Never open, read, replace or remove the lock file.
                Some("state.toml" | "layout.toml" | "job-seq" | "tabs.toml") => {}
                _ => self.note(&path, "unexpected entry in reserved tree; kept"),
            }
        }
        let state = metadata.join("state.toml");
        match self.guard.check_path(&state) {
            Ok(_) => {
                self.record(&state, crate::selection::read_state(&state));
            }
            Err(error) => self.note(&state, format!("unreadable: {error}")),
        }
        let tabs_path = metadata.join("tabs.toml");
        match self
            .guard
            .check_path(&tabs_path)
            .map_err(Error::from)
            .and_then(|_| crate::storage::tabs::load(root))
        {
            Ok(tabs) => {
                for (index, entry) in tabs.entries().iter().enumerate() {
                    if crate::storage::tabs::resolve(root, entry)
                        == crate::storage::tabs::Target::Missing
                    {
                        let n = index + 1;
                        self.note(
                            &tabs_path,
                            format!(
                                "warning: tab {n}: missing {} {}; use cpf tabs rm {n}",
                                entry.kind.token(),
                                entry.reference
                            ),
                        );
                    }
                }
            }
            Err(error) => self.note(
                &tabs_path,
                format!("warning: {error}; kept (cpf tabs clear to replace)"),
            ),
        }
        let sequence = metadata.join("job-seq");
        match self.guard.check_path(&sequence) {
            Ok(path) => {
                self.record(&path, job_seq::read_job_sequence(&path));
            }
            Err(error) => self.note(&sequence, format!("unreadable: {error}")),
        }
        self.problems(config_path.clone())?;
        self.contests()?;
        self.facts()?;
        self.runs();
        self.fetch_storage();
        let layouts = root.join(".cpforge").join("layout");
        for path in self.entries(&layouts) {
            self.note(
                &path,
                "layout_incomplete: unfinished layout transaction; kept",
            );
        }
        self.output
            .push_str(&crate::archive::maintenance::inspect(root, config_path));
        self.output
            .push_str(&crate::submit::inspect::inspect(self.guard, None).0);
        Ok(())
    }

    fn fetch_storage(&mut self) {
        let parent = self.guard.root().join(".cpforge").join("downloads");
        for path in self.entries(&parent) {
            if !self.directory(&path) {
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if job::JobId::parse(name).is_err() {
                self.note(&path, "unexpected download entry; kept");
                continue;
            }
            match job::probe(&path) {
                ProbeOutcome::Held => self.note(&path, "download lease held; kept"),
                ProbeOutcome::Failed(e) => {
                    self.note(&path, format!("download lease unprobeable: {e}; kept"))
                }
                _ => self.note(&path, "download reclamation pending"),
            }
        }
        let parent = self.guard.root().join(".cpforge").join("fetch");
        for directory in self.entries(&parent) {
            if !self.directory(&directory) {
                continue;
            }
            let Some(problem) = directory
                .file_name()
                .and_then(|n| Identifier::from_os_str(n).ok())
            else {
                self.note(&directory, "unexpected fetch problem name; kept");
                continue;
            };
            for path in self.entries(&directory) {
                if let Err(e) = self.guard.check_path(&path) {
                    self.note(&path, format!("unreadable: {e}; kept"));
                    continue;
                }
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                match name {
                    "journal.toml" => {
                        self.record(&path, storage::fetch::read_journal(&path));
                    }
                    "status.toml" => {
                        self.record(&path, storage::fetch::read_status(&path));
                    }
                    _ if name
                        .strip_prefix("txn-")
                        .and_then(|n| n.strip_suffix(".toml"))
                        .is_some_and(storage::fetch::txn) =>
                    {
                        self.record(&path, storage::fetch::read_history(&path));
                    }
                    _ => self.note(&path, "unexpected fetch entry; kept"),
                }
            }
            if let Some(incomplete) = storage::fetch::incomplete(self.guard.root(), &problem) {
                self.note(&directory, incomplete.message());
            }
        }
    }

    fn problem_deleted(&mut self, path: &Path, name: &Identifier) -> Result<bool, Error> {
        match deleted(self.guard, name) {
            Ok(deleted) => Ok(deleted),
            Err(error)
                if crate::workspace::layout::Layout::read(self.guard.root())?
                    == crate::workspace::layout::Layout::Site =>
            {
                self.note(path, format!("problem presence unavailable: {error}; kept"));
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    fn key_finding(
        &mut self,
        identities: &mut BTreeMap<String, Vec<(ProblemIdentity, PathBuf)>>,
        identity: &ProblemIdentity,
        dir: &Path,
    ) {
        let key = names::collision_key(identity.name().as_str());
        let previous = identities.entry(key).or_default();
        for (other, path) in previous.iter() {
            if other != identity {
                self.note(
                    dir,
                    format!(
                        "workspace key collision: {identity} and {other} share key {}; other at {}",
                        identity.name(),
                        path.display()
                    ),
                );
            }
        }
        previous.push((identity.clone(), dir.to_owned()));
    }

    fn layout_entries(
        &mut self,
        tree: &str,
        layout: crate::workspace::layout::Layout,
    ) -> Vec<PathBuf> {
        let root = self.guard.root();
        // Preserve the flat inspection helper's path checks and findings exactly.
        if layout == crate::workspace::layout::Layout::Flat {
            return self.entries(&root.join(tree));
        }
        let inventory = crate::workspace::layout::entries(root, tree, layout);
        for (path, error) in inventory.findings {
            self.note(&path, format!("unreadable: {error}"));
        }
        inventory.paths
    }

    fn problems(&mut self, config_path: Option<PathBuf>) -> Result<(), Error> {
        let root = self.guard.root();
        let layout = crate::workspace::layout::Layout::read(root)?;
        let mut spellings = BTreeMap::<_, PathBuf>::new();
        let mut identities = BTreeMap::<String, Vec<(ProblemIdentity, PathBuf)>>::new();
        for dir in self.layout_entries("problems", layout) {
            if layout == crate::workspace::layout::Layout::Site
                && crate::workspace::layout::problem_at(
                    layout,
                    dir.strip_prefix(root.join("problems"))
                        .expect("entry under tree"),
                )
                .is_none()
            {
                self.note(&dir, "invalid group or native name for site layout; kept");
                continue;
            }
            if !self.directory(&dir) {
                continue;
            }
            if let Some(name) = dir.file_name().and_then(|n| n.to_str()) {
                if let Some(previous) = spellings.insert(
                    (
                        dir.parent().map(Path::to_path_buf),
                        names::collision_key(name),
                    ),
                    dir.clone(),
                ) {
                    self.note(
                        &dir,
                        format!("spelling collision with {}", previous.display()),
                    );
                }
            }
            let notes = dir.join("notes.md");
            match crate::notes::state(&notes) {
                Ok("not_regular") => self.note(&notes, "not a regular file; kept"),
                Ok(_) => {}
                Err(error) => self.note(&notes, format!("unreadable: {error}; kept")),
            }
            let path = dir.join("problem.toml");
            let record = storage::read_user_record(&path, 1, |document| {
                files::check_problem(document)?;
                Ok::<_, String>(document.clone())
            });
            if matches!(&record, Record::Missing) {
                self.note(&dir, "problem directory without problem.toml; kept");
            }
            let catalog = dir.join("tests.toml");
            self.record(&catalog, crate::tests_store::read_catalog(&catalog));
            let Some(document) = self.record(&path, record) else {
                continue;
            };
            for finding in crate::organisation::findings(document.get("problem")) {
                self.note(
                    &path,
                    format!("invalid {}: {}; kept", finding.field, finding.reason),
                );
            }
            if let Some(id) = document["problem"]["id"].as_str() {
                self.stress_failures(&dir, id);
                let identity = ProblemIdentity::parse(id).expect("validated identity");
                self.key_finding(&mut identities, &identity, &dir);
                if !crate::workspace::layout::bound(root, layout, &dir, &identity) {
                    self.note(
                        &path,
                        "IdentityMismatch: problem identity does not match directory; kept",
                    );
                }
            }
            if document
                .get("problem")
                .and_then(|p| p.get("origin"))
                .is_some_and(|origin| {
                    origin
                        .as_str()
                        .is_none_or(|s| ProblemIdentity::parse(s).is_err())
                })
            {
                self.note(&path, "invalid origin: expected a problem identity; kept");
            }
            let loaded =
                crate::config::load_config(&files::request(root, root, &dir, config_path.clone()));
            let target = loaded.target().ok();
            let registered = match files::registered(&dir, &document, target.as_ref()) {
                Ok(paths) => paths,
                Err(error) => {
                    self.note(&path, format!("registered paths unavailable: {error}"));
                    files::declarations(&document, target.as_ref()).unwrap_or_default()
                }
            };
            let mut diagnostics = Vec::new();
            files::provenance(&dir, &document, &registered, &mut diagnostics);
            for diagnostic in diagnostics {
                self.note(&path, diagnostic);
            }
        }
        Ok(())
    }

    fn stress_failures(&mut self, dir: &Path, identity: &str) {
        match storage::stress_failures::entries(dir) {
            Ok(entries) => {
                for path in entries {
                    let entry = storage::stress_failures::classify(&path, identity);
                    if entry.state != "valid" {
                        self.note(
                            &path,
                            format!(
                                "{}: {}; kept",
                                entry.state,
                                entry.detail.as_deref().unwrap_or("unknown reason")
                            ),
                        );
                    }
                }
            }
            Err((path, error)) => self.note(&path, format!("unreadable: {error}; kept")),
        }
    }

    fn contests(&mut self) -> Result<(), Error> {
        let root = self.guard.root();
        let layout = crate::workspace::layout::Layout::read(root)?;
        let mut spellings = BTreeMap::<_, PathBuf>::new();
        let mut identities = BTreeMap::<String, Vec<(ProblemIdentity, PathBuf)>>::new();
        for dir in self.layout_entries("contests", layout) {
            if layout == crate::workspace::layout::Layout::Site
                && crate::workspace::layout::problem_at(
                    layout,
                    dir.strip_prefix(root.join("contests"))
                        .expect("entry under tree"),
                )
                .is_none()
            {
                self.note(&dir, "invalid group or native name for site layout; kept");
                continue;
            }
            if !self.directory(&dir) {
                continue;
            }
            if let Some(name) = dir.file_name().and_then(|name| name.to_str()) {
                if let Some(previous) = spellings.insert(
                    (
                        dir.parent().map(Path::to_path_buf),
                        names::collision_key(name),
                    ),
                    dir.clone(),
                ) {
                    self.note(
                        &dir,
                        format!("spelling collision with {}", previous.display()),
                    );
                }
            }
            let path = dir.join("contest.toml");
            let record = storage::read_user_record(&path, 1, |document| {
                crate::add::contest_members(document)?;
                Ok::<_, String>(document.clone())
            });
            let Some(document) = self.record(&path, record) else {
                continue;
            };
            if let Err(reason) = crate::organisation::tags(document.get("tags")) {
                self.note(&path, format!("invalid tags: {reason}; kept"));
            }
            if dir
                .file_name()
                .is_some_and(|name| Identifier::from_os_str(name).is_ok())
            {
                if let Err(error) = crate::selection::contest_binding_at(root, &dir, &document) {
                    self.note(&path, format!("{error}; kept"));
                    continue;
                }
            } else {
                self.note(&dir, "invalid contest directory name; kept");
                continue;
            }
            let identity = document
                .get("contest")
                .and_then(|c| c.get("id"))
                .and_then(Item::as_str)
                .and_then(|id| ProblemIdentity::parse(id).ok())
                .unwrap_or_else(|| {
                    ProblemIdentity::local(
                        Identifier::from_os_str(dir.file_name().expect("validated name"))
                            .expect("validated name"),
                    )
                });
            self.key_finding(&mut identities, &identity, &dir);
            let mut dangling = false;
            if let Some(members) = document.get("problem").and_then(Item::as_array_of_tables) {
                for member in members {
                    let id = member["id"].as_str().expect("validated member");
                    let identity = ProblemIdentity::parse(id).expect("validated identity");
                    if self.problem_deleted(&path, identity.name())? {
                        self.note(&path, format!("dangling contest reference: {id}"));
                        dangling = true;
                    }
                }
            }
            if dangling {
                self.contests.push(path);
            }
        }
        Ok(())
    }

    fn facts(&mut self) -> Result<(), Error> {
        let parent = self.guard.root().join(".cpforge").join("facts");
        for dir in self.entries(&parent) {
            if !self.directory(&dir) {
                continue;
            }
            let Some(problem) = dir
                .file_name()
                .and_then(|s| s.to_str())
                .and_then(|s| Identifier::new(s).ok())
            else {
                self.note(&dir, "unexpected fact problem name; kept");
                continue;
            };
            let orphan = self.problem_deleted(&dir, &problem)?;
            for path in self.entries(&dir) {
                let target = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| Identifier::new(s).ok());
                if path.extension() != Some(std::ffi::OsStr::new("toml")) || target.is_none() {
                    self.note(&path, "unexpected entry in facts tree; kept");
                    continue;
                }
                let record = match self.guard.check_path(&path) {
                    Ok(_) => facts::read_fact(&path),
                    Err(error) => Record::Unreadable(io::Error::other(error.to_string())),
                };
                let removable = matches!(&record, Record::Valid(_) | Record::Malformed(_));
                self.record(&path, record);
                if orphan {
                    self.note(&path, "fact for deleted problem");
                    if removable {
                        self.orphan_facts.push((path.clone(), problem.clone()));
                    }
                } else if target
                    .as_ref()
                    .is_some_and(|t| t.as_str() != facts::SOLUTION_TARGET)
                {
                    self.note(&path, "fact for unknown target; kept");
                }
            }
        }
        Ok(())
    }

    fn runs(&mut self) {
        let parent = self.guard.root().join(".cpforge").join("runs");
        for dir in self.entries(&parent) {
            if !self.directory(&dir) {
                continue;
            }
            let name = dir.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name.starts_with(".reclaim-") {
                continue; // Interrupted reclamation is owned by clean/prune.
            }
            if job::JobId::parse(name).is_err() {
                self.note(&dir, "unexpected entry in runs tree; kept");
                continue;
            }
            let path = dir.join("job.toml");
            match self.guard.check_path(&path) {
                Ok(_) => {
                    self.record(&path, job::read_job_record(&path));
                }
                Err(error) => self.note(&path, format!("unreadable: {error}")),
            }
            for path in self.entries(&dir) {
                let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                match name {
                    "lease" | "job.toml" => {
                        if fs::symlink_metadata(&path)
                            .is_ok_and(|m| storage::is_link(&m) || !m.is_file())
                        {
                            self.note(&path, "unexpected entry (expected regular file); kept");
                        }
                    }
                    "report.json" => self.json_schema(&path),
                    "inputs" => self.inputs(&path),
                    "submit" => {
                        let record = crate::storage::submit_external::read(&dir);
                        if !matches!(record, Record::Missing) {
                            if let Some(external) = self.record(&path.join("external.toml"), record)
                            {
                                self.note(&external.path(), external.state());
                            }
                        }
                    }
                    "build" | "run" | "role" | "failures" => {
                        self.directory(&path);
                    }
                    "iterations" | "shrink" => self.iteration_runs(&path),
                    "builds" => {
                        if !self.directory(&path) {
                            continue;
                        }
                        for build in self.entries(&path) {
                            if !build
                                .file_name()
                                .and_then(|s| s.to_str())
                                .is_some_and(build_name)
                            {
                                self.note(&build, "unexpected entry in builds directory; kept");
                            } else {
                                self.directory(&build);
                            }
                        }
                    }
                    name if run_name(name) => {
                        if !self.directory(&path) {
                            continue;
                        }
                        self.run_entries(&path);
                    }
                    _ => self.note(&path, "unexpected entry in job directory; kept"),
                }
            }
        }
    }

    fn run_entries(&mut self, dir: &Path) {
        for entry in self.entries(dir) {
            match entry.file_name().and_then(|s| s.to_str()) {
                Some("spec.json" | "record.json") => self.json_schema(&entry),
                Some("cleanup.log" | "out" | "cwd" | "judge" | "transcript") => {}
                _ => self.note(&entry, "unexpected entry in run directory; kept"),
            }
        }
    }

    fn iteration_runs(&mut self, dir: &Path) {
        if !self.directory(dir) {
            return;
        }
        for entry in self.entries(dir) {
            let summary = entry
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                && entry.extension().is_some_and(|ext| ext == "json");
            if summary && dir.file_name().is_some_and(|name| name == "shrink") {
                self.json_schema(&entry);
                continue;
            }
            let recognized = entry
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|name| {
                    name.split_once('.').is_some_and(|(number, role)| {
                        !number.is_empty()
                            && number.bytes().all(|b| b.is_ascii_digit())
                            && crate::jobs::engine::stress::BatchRole::ORDER
                                .iter()
                                .any(|r| r.token() == role)
                    })
                });
            if recognized && self.directory(&entry) {
                self.run_entries(&entry);
            } else if !recognized {
                self.note(&entry, "unexpected entry in iteration directory; kept");
            }
        }
    }

    fn inputs(&mut self, dir: &Path) {
        if !self.directory(dir) {
            return;
        }
        for path in self.entries(dir) {
            match path.file_name().and_then(|s| s.to_str()) {
                Some("src" | "roles" | "replay" | "bin" | "outputs" | "transcript") => {
                    self.directory(&path);
                }
                Some("capture.json") => self.json_schema(&path),
                _ => {
                    let test_file = matches!(
                        path.extension().and_then(|s| s.to_str()),
                        Some("in" | "ans")
                    ) && path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| Identifier::new(s).is_ok());
                    let regular = fs::symlink_metadata(&path)
                        .is_ok_and(|m| m.is_file() && !storage::is_link(&m));
                    if !(test_file && regular) {
                        self.note(&path, "unexpected entry in inputs directory; kept");
                    }
                }
            }
        }
    }

    fn json_schema(&mut self, path: &Path) {
        if let Err(error) = self.guard.check_path(path) {
            self.note(path, format!("unreadable: {error}"));
            return;
        }
        match storage::read_record_bytes(path) {
            storage::RecordBytes::Missing => self.note(path, "missing"),
            storage::RecordBytes::Unreadable(error) => {
                self.note(path, format!("unreadable: {error}"))
            }
            storage::RecordBytes::TooLarge => {
                self.note(path, "malformed: record exceeds size limit")
            }
            storage::RecordBytes::Present(bytes) => {
                let value = serde_json::from_slice::<serde_json::Value>(&bytes);
                match value {
                    Ok(value) => match value.get("schema").and_then(serde_json::Value::as_u64) {
                        Some(schema @ (1..=4))
                            if path.file_name().is_some_and(|name| name == "report.json") =>
                        {
                            let result =
                                crate::report::wire::read::read_json(&bytes).and_then(|report| {
                                    if report["outcome"] == "finished" {
                                        crate::report::wire::read::validate_job_source(
                                            &report,
                                            bytes.len(),
                                        )
                                    } else if report["document"] == "job_report"
                                        && report["outcome"] == "refused"
                                    {
                                        crate::report::wire::read::read_document_kind(&bytes)
                                            .map(|_| ())
                                    } else {
                                        Err(crate::report::wire::Error(
                                            "invalid job report envelope",
                                        ))
                                    }
                                });
                            match result {
                                Ok(()) => self.note(path, format!("valid schema {schema}")),
                                Err(e) => self.note(path, format!("malformed: {e}")),
                            }
                        }
                        Some(2) if path.file_name().is_some_and(|name| name == "spec.json") => {
                            self.note(path, "valid schema 2");
                        }
                        Some(1) => self.note(path, "valid schema 1"),
                        Some(schema) if schema > 1 => {
                            self.note(path, format!("too_new: schema {schema}; kept"))
                        }
                        _ => self.note(path, "malformed schema"),
                    },
                    Err(error) => self.note(path, format!("malformed: {error}")),
                }
            }
        }
    }

    fn apply(&mut self) -> Result<(), Error> {
        // Fetch journals are reconciled only here and by fetch of that problem;
        // ordinary lock recovery reclaims scratch but must not decide intent.
        let mut warning = storage::RecoveryIncomplete::default();
        storage::fetch::engine::recover(self.guard, &mut warning);
        for (path, error) in warning.paths.iter().zip(&warning.errors) {
            self.note(path, error);
        }
        let fetch = self.guard.root().join(".cpforge").join("fetch");
        for directory in self.entries(&fetch) {
            let path = directory.join("journal.toml");
            if self.guard.check_path(&path).is_ok()
                && matches!(storage::fetch::read_journal(&path), Record::Malformed(_))
            {
                // A malformed intent grants no provenance or authority over files.
                fs::remove_file(&path).map_err(|e| storage::StorageError::io(&path, e))?;
                storage::sync_retirement(&directory)
                    .map_err(|e| storage::StorageError::io(&directory, e))?;
                self.note(&path, "removed malformed fetch journal; samples kept");
            }
        }
        // Preflight sequence repair before any other repair; a live or
        // unprobeable job refuses it without partially repairing other records.
        let sequence = self.guard.root().join(".cpforge").join("job-seq");
        let repair_sequence = self.guard.check_path(&sequence).is_ok()
            && matches!(
                job_seq::read_job_sequence(&sequence),
                Record::Missing | Record::Malformed(_)
            );
        if repair_sequence {
            let runs = self.guard.root().join(".cpforge").join("runs");
            let mut blockers = Vec::new();
            for dir in entries(self.guard, &runs)? {
                let metadata =
                    fs::symlink_metadata(&dir).map_err(|e| storage::StorageError::io(&dir, e))?;
                if storage::is_link(&metadata) {
                    blockers.push(format!("{}: link cannot be probed", dir.display()));
                } else if metadata.is_dir() {
                    match job::probe(&dir) {
                        ProbeOutcome::Held => {
                            blockers.push(format!("{}: lease held", dir.display()))
                        }
                        ProbeOutcome::Failed(error) => blockers.push(format!(
                            "{}: lease cannot be probed: {error}",
                            dir.display()
                        )),
                        // The probe lock is released as soon as the arm ends.
                        ProbeOutcome::Acquired(_) | ProbeOutcome::Absent => {}
                    }
                }
            }
            if !blockers.is_empty() {
                return Err(Error::Workspace(format!(
                    "cannot repair job-seq; jobs may be live: {}",
                    blockers.join("; ")
                )));
            }
        }
        let mut failures = Vec::new();
        for path in self.contests.clone() {
            let check = |document: &DocumentMut| {
                files::check_schema(document)?;
                crate::add::contest_members(document)?;
                let directory = path.parent().ok_or("invalid contest directory name")?;
                crate::selection::contest_binding_at(self.guard.root(), directory, document)
            };
            let result = storage::edit_toml(self.guard, &path, check, |document| {
                if let Some(members) = document
                    .get_mut("problem")
                    .and_then(Item::as_array_of_tables_mut)
                {
                    // Check deletion again against the fresh record, preserving
                    // membership order and all untouched labels/unknown fields.
                    let mut remove = Vec::new();
                    for (index, member) in members.iter().enumerate() {
                        let identity = ProblemIdentity::parse(
                            member["id"].as_str().expect("validated member"),
                        )
                        .map_err(|e| e.to_string())?;
                        if deleted(self.guard, identity.name()).map_err(|e| e.to_string())? {
                            remove.push(index);
                        }
                    }
                    for index in remove.into_iter().rev() {
                        members.remove(index);
                    }
                }
                Ok::<_, String>(())
            });
            match result {
                Ok(published) => {
                    crate::workspace_commands::publication_warnings(&path, &published);
                    self.note(&path, "removed dangling contest references");
                }
                Err(error) => failures.push(format!("{}: {error}", path.display())),
            }
        }
        for (path, problem) in self.orphan_facts.clone() {
            if let Err(error) = self.remove_orphan_fact(&path, &problem) {
                failures.push(error.to_string());
            }
        }
        if repair_sequence {
            let mut random = [0; 16];
            getrandom::fill(&mut random).map_err(|e| Error::Workspace(e.to_string()))?;
            let epoch = format!("{:032x}", u128::from_le_bytes(random));
            let bytes = format!("schema = 1\nepoch = \"{epoch}\"\nnext = \"0\"\n");
            match storage::atomic_replace(self.guard, &sequence, bytes.as_bytes(), || Ok(())) {
                Ok(published) => {
                    storage::crash::point("fsck.sequence_replaced");
                    crate::workspace_commands::publication_warnings(&sequence, &published);
                    self.note(&sequence, "repaired with fresh epoch, next = 0");
                }
                Err(error) => failures.push(error.to_string()),
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(Error::Workspace(failures.join("; ")))
        }
    }

    /// Recheck deletion and classification under the lock before removing.
    fn remove_orphan_fact(&mut self, path: &Path, problem: &Identifier) -> Result<(), Error> {
        self.guard.check_path(path)?;
        if deleted(self.guard, problem)?
            && matches!(
                facts::read_fact(path),
                Record::Valid(_) | Record::Malformed(_)
            )
        {
            fs::remove_file(path).map_err(|e| storage::StorageError::io(path, e))?;
            storage::crash::point("fsck.fact_removed");
            self.note(path, "removed orphan fact");
        }
        Ok(())
    }
}

fn entries(guard: &WorkspaceGuard<'_>, dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let active = crate::active_link::scan_path(guard.root());
    if active.as_deref() == Some(dir) {
        return Ok(Vec::new());
    }
    guard.check_path(dir)?;
    let listing = match fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(storage::StorageError::io(dir, error).into()),
    };
    let mut paths = Vec::new();
    for entry in listing {
        let path = entry.map_err(|e| storage::StorageError::io(dir, e))?.path();
        if active.as_ref() != Some(&path) {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

/// Only absence establishes deletion. Broken metadata, links, spelling
/// collisions and newer schemas cannot authorize deleting references or facts.
fn deleted(guard: &WorkspaceGuard<'_>, name: &Identifier) -> Result<bool, Error> {
    let (resolution, _, _) = crate::selection::inspect_problem_for(guard.root(), name, None)?;
    Ok(matches!(resolution, names::Resolution::Create))
}

fn run_name(name: &str) -> bool {
    name.len() == 6 && name.starts_with('r') && name.as_bytes()[1..].iter().all(u8::is_ascii_digit)
}

fn build_name(name: &str) -> bool {
    name.len() == 6 && name.starts_with('b') && name.as_bytes()[1..].iter().all(u8::is_ascii_digit)
}
