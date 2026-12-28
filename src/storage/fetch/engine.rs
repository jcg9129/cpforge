//! One prepared adapter response, with no network or command-line dependency.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

use super::asset::RootAsset;
use super::download::DownloadArea;
use super::journal::{Journal, classify_journal};
use super::status::Status;
use crate::names::{Identifier, ProblemIdentity, Resolution, collision_key};
use crate::storage::{
    self, Conflict, EditError, ErrorKind, Published, Record, WorkspaceGuard, WorkspaceLock,
};
use crate::tests_store::{self, Answer, Catalog};

mod plan;
mod reconcile;
pub(crate) use reconcile::{reconcile, recover};

/// Unavailable metadata is represented by None; canonical sample sides always exist.
#[derive(Debug)]
pub struct ParsedProblem {
    /// None only when no page supplied a description.
    pub io: Option<crate::report::FileIo>,
    pub identity: String,
    pub url: String,
    pub title: Option<String>,
    pub kind: Option<String>,
    pub time_ms: Option<i64>,
    pub memory_bytes: Option<i64>,
    pub samples: Vec<[Vec<u8>; 2]>,
    pub checker: Option<Vec<u8>>,
    pub attachment: Option<Vec<u8>>,
    pub fetched_at: String,
}

impl ParsedProblem {
    fn downloaded_asset(&self) -> Option<(RootAsset, &[u8])> {
        match RootAsset::for_identity(&self.identity)? {
            RootAsset::Checker => self.checker.as_deref().map(|b| (RootAsset::Checker, b)),
            RootAsset::Attachment => self
                .attachment
                .as_deref()
                .map(|b| (RootAsset::Attachment, b)),
        }
    }
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub outcome: String,
    /// Present once this attempt has published its journal.
    pub txn: Option<String>,
    pub findings: Vec<String>,
    pub warnings: Vec<String>,
    /// A successful attempt published or kept the fixed checker.cpp path.
    pub checker: bool,
    /// A successful attempt published or kept attachments.zip.
    pub attachment: bool,
    status_attempted: bool,
}

impl Outcome {
    pub(crate) fn new(outcome: &str) -> Self {
        Self {
            outcome: outcome.into(),
            ..Self::default()
        }
    }
    /// The shared fetch/listen partial-publication classification.
    pub(crate) fn partial(&self) -> bool {
        self.outcome == "conflict"
            || (self.outcome == "committed"
                && self.findings.iter().any(|finding| {
                    matches!(
                        finding.split(':').next().unwrap_or(finding),
                        "metadata_conflict"
                            | "metadata_not_applied"
                            | "metadata_pending"
                            | "history_pending"
                            | "history_blocked"
                            | "journal_pending"
                    )
                }))
    }
    fn publication(&mut self, result: Published) {
        if let storage::Durability::Uncertain(error) = result.durability {
            self.warnings.push(format!("durability_uncertain:{error}"));
        }
        if let storage::Cleanup::Pending(path) = result.cleanup {
            self.warnings
                .push(format!("cleanup_pending:{}", path.display()));
        }
    }
}

#[derive(Debug)]
pub(crate) struct Failure {
    reason: String,
    conflict: bool,
}
impl From<String> for Failure {
    fn from(reason: String) -> Self {
        Self {
            reason,
            conflict: false,
        }
    }
}
impl From<storage::StorageError> for Failure {
    fn from(error: storage::StorageError) -> Self {
        Self {
            reason: if matches!(error.kind, ErrorKind::Exists { .. }) {
                "name_taken".into()
            } else {
                error.to_string()
            },
            conflict: matches!(error.kind, ErrorKind::Conflict(_)),
        }
    }
}
impl From<EditError<String>> for Failure {
    fn from(error: EditError<String>) -> Self {
        Self {
            conflict: matches!(
                &error,
                EditError::Conflict { .. } | EditError::Check(_) | EditError::Operations(_)
            ),
            reason: error.to_string(),
        }
    }
}
pub(crate) type Result<T> = std::result::Result<T, Failure>;

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn file_state(path: &Path) -> String {
    let Ok(mut file) = tests_store::open_regular(path) else {
        return "missing".into();
    };
    let mut hash = Sha256::new();
    let mut buffer = [0; 16384];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return format!("{:x}", hash.finalize()),
            Ok(n) => hash.update(&buffer[..n]),
            Err(_) => return "missing".into(),
        }
    }
}
fn test_path(problem: &Path, path: &str) -> PathBuf {
    if RootAsset::ALL.into_iter().any(|a| a.path() == path) {
        return problem.join(path);
    }
    problem
        .join("tests")
        .join(path.strip_prefix("tests/").expect("checked test path"))
}
fn asset_state(path: &Path) -> String {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => "missing".into(),
        _ => {
            let state = file_state(path);
            if state == "missing" {
                "occupied".into()
            } else {
                state
            }
        }
    }
}
fn doc(bytes: &[u8]) -> Result<DocumentMut> {
    std::str::from_utf8(bytes)
        .map_err(|e| e.to_string())?
        .parse::<DocumentMut>()
        .map_err(|e| e.to_string().into())
}
fn record_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    match storage::read_record_bytes(path) {
        storage::RecordBytes::Missing => Ok(None),
        storage::RecordBytes::Present(bytes) => Ok(Some(bytes)),
        other => Err(format!("record unavailable: {other:?}").into()),
    }
}
/// Keep the explicit identity: a local slug can resemble a remote durable key.
fn problem_directory(root: &Path, identity: &str) -> Result<PathBuf> {
    let identity = ProblemIdentity::parse(identity).map_err(|e| e.to_string())?;
    crate::workspace::layout::problem(root, &identity).map_err(Failure::from)
}
fn check_problem(doc: &DocumentMut, identity: &str) -> std::result::Result<(), String> {
    crate::workspace_files::check_problem(doc)?;
    if crate::selection::problem_identity(doc)? != identity {
        return Err("unbound".into());
    }
    Ok(())
}
fn catalog(bytes: &[u8], path: &Path) -> Result<Catalog> {
    match tests_store::classify_catalog(bytes, path) {
        Record::Valid(catalog) => Ok(catalog),
        _ => Err("invalid catalog".to_owned().into()),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Bases {
    create: bool,
    problem: String,
    catalog: String,
    entries: BTreeMap<String, [String; 2]>,
    asset: Option<(RootAsset, String)>,
}
impl Bases {
    fn read(guard: &WorkspaceGuard<'_>, name: &Identifier, identity: &str) -> Result<Self> {
        let directory = guard.check_path(problem_directory(guard.root(), identity)?)?;
        let expected = ProblemIdentity::parse(identity).map_err(|e| e.to_string())?;
        let (resolution, _, _) =
            crate::selection::inspect_problem_for(guard.root(), name, Some(&expected))
                .map_err(|e| e.to_string())?;
        let create = match resolution {
            Resolution::Create => true,
            Resolution::Exists => false,
            _ => return Err("problem name collision".to_owned().into()),
        };
        let problem = record_bytes(&guard.check_path(directory.join("problem.toml"))?)?;
        if let Some(bytes) = &problem {
            check_problem(&doc(bytes)?, identity)?;
        } else if !create {
            return Err("problem record missing".to_owned().into());
        }
        let path = guard.check_path(directory.join("tests.toml"))?;
        let bytes = record_bytes(&path)?;
        let mut entries = BTreeMap::new();
        if let Some(bytes) = &bytes {
            for entry in catalog(bytes, &path)?.entries {
                if entry.download.is_some() {
                    let Answer::Named(answer) = &entry.answer else {
                        unreachable!("checked download")
                    };
                    entries.insert(
                        entry.id.to_string(),
                        [
                            file_state(&test_path(&directory, &entry.input)),
                            file_state(&test_path(&directory, answer)),
                        ],
                    );
                }
            }
        }
        Ok(Self {
            create,
            problem: problem.as_deref().map_or_else(|| "absent".into(), digest),
            catalog: bytes.as_deref().map_or_else(|| "absent".into(), digest),
            entries,
            asset: RootAsset::for_identity(identity)
                .map(|asset| (asset, asset_state(&directory.join(asset.path())))),
        })
    }
    fn table(&self) -> Table {
        let mut base = Table::new();
        base["problem"] = value(&self.problem);
        base["catalog"] = value(&self.catalog);
        if let Some((asset, state)) = &self.asset {
            base[asset.key()] = value(state);
        }
        let mut entries = ArrayOfTables::new();
        for (id, [input, answer]) in &self.entries {
            let mut entry = Table::new();
            entry["id"] = value(id);
            entry["input"] = value(input);
            entry["answer"] = value(answer);
            entries.push(entry);
        }
        if !entries.is_empty() {
            base["entry"] = Item::ArrayOfTables(entries);
        }
        base
    }
}

/// Owns the sole download lease while the caller supplies its adapter response.
#[derive(Debug)]
pub struct Attempt {
    identity: String,
    name: Identifier,
    bases: Bases,
    root: PathBuf,
    area: DownloadArea,
    disable_removed: bool,
    config_path: Option<PathBuf>,
    provenance: Option<Table>,
    companion_group: Option<String>,
}
impl Attempt {
    pub(crate) fn creates(&self) -> bool {
        self.bases.create
    }

    #[allow(dead_code)] // Compatibility seam for existing storage consumers and test hooks.
    pub fn prepare(
        lock: &WorkspaceLock,
        identity: &str,
        attempted_at: &str,
    ) -> std::result::Result<Self, String> {
        Self::prepare_report(lock, identity, attempted_at).map_err(|out| out.findings.join("; "))
    }

    pub(crate) fn prepare_report(
        lock: &WorkspaceLock,
        identity: &str,
        attempted_at: &str,
    ) -> std::result::Result<Self, Outcome> {
        Self::prepare_report_with_expectation(lock, identity, attempted_at, false)
    }

    /// A locally allocated name must never turn into a refetch target. The
    /// create base is also revalidated by commit before publishing any files.
    pub(crate) fn prepare_create_report(
        lock: &WorkspaceLock,
        identity: &str,
        attempted_at: &str,
    ) -> std::result::Result<Self, Outcome> {
        Self::prepare_report_with_expectation(lock, identity, attempted_at, true)
    }

    fn prepare_report_with_expectation(
        lock: &WorkspaceLock,
        identity: &str,
        attempted_at: &str,
        create_only: bool,
    ) -> std::result::Result<Self, Outcome> {
        let mut refusal = Outcome::new("refused");
        match Self::prepare_inner(lock, identity, attempted_at, create_only, &mut refusal) {
            Ok(attempt) => Ok(attempt),
            Err(reason) => {
                if refusal.findings.is_empty() {
                    refusal.findings.push(reason);
                }
                Err(refusal)
            }
        }
    }

    fn prepare_inner(
        lock: &WorkspaceLock,
        identity: &str,
        attempted_at: &str,
        create_only: bool,
        outcome: &mut Outcome,
    ) -> std::result::Result<Self, String> {
        if !super::time(attempted_at) {
            return Err("invalid attempt time".into());
        }
        ProblemIdentity::parse(identity).map_err(|e| e.to_string())?;
        let name = ProblemIdentity::parse(identity)
            .map_err(|e| e.to_string())?
            .name()
            .clone();
        let guard = lock.acquire("fetch prepare").map_err(|e| e.to_string())?;
        let expected = ProblemIdentity::parse(identity).map_err(|e| e.to_string())?;
        crate::workspace::layout::check_key(guard.root(), "problems", &expected)
            .map_err(|e| e.to_string())?;
        if create_only {
            let (resolution, _, _) =
                crate::selection::inspect_problem_for(guard.root(), &name, Some(&expected))
                    .map_err(|e| e.to_string())?;
            if !matches!(resolution, Resolution::Create) {
                // No reconciliation or status writes against somebody else's problem.
                return Err("name_taken".into());
            }
        }
        let result: Result<Self> = (|| {
            reconcile(&guard, &name)?;
            storage::crash::barrier("fetch.after_reconcile");
            if super::incomplete(guard.root(), &name).is_some() {
                return Err("fetch_incomplete".to_owned().into());
            }
            let bases = Bases::read(&guard, &name, identity)?;
            if create_only && !bases.create {
                return Err("name_taken".to_owned().into());
            }
            let area = DownloadArea::create(&guard)?;
            Ok(Self {
                identity: identity.into(),
                name: name.clone(),
                bases,
                root: guard.root().into(),
                area,
                disable_removed: false,
                config_path: None,
                provenance: None,
                companion_group: None,
            })
        })();
        result.map_err(|error: Failure| {
            outcome.findings.push(error.reason.clone());
            if !(create_only && error.reason == "name_taken")
                && super::incomplete(guard.root(), &name).is_none()
            {
                status(&guard, &name, attempted_at, None, false, outcome);
            }
            error.reason
        })
    }

    /// Disable entries removed upstream, while preserving their files and ids.
    /// Zero-sample responses never disable entries.
    pub fn with_disable_removed(mut self, disable: bool) -> Self {
        self.disable_removed = disable;
        self
    }

    /// Carry the invocation's user configuration into creating transactions.
    pub(crate) fn with_config_path(mut self, config_path: Option<PathBuf>) -> Self {
        self.config_path = config_path;
        self
    }

    /// Retain saved-page or Companion provenance in the recoverable publication plan.
    pub(crate) fn with_provenance(mut self, provenance: &crate::sites::Provenance) -> Self {
        if matches!(provenance.source, Some("file" | "companion")) {
            let mut table = Table::new();
            table["source"] = value(provenance.source.expect("source"));
            table["url"] = value(&provenance.url);
            table["final_url"] = value(&provenance.final_url);
            table["fetched_at"] = value(&provenance.fetched_at);
            table["body_sha256"] = value(&provenance.body_sha256);
            table["from_cache"] = value(false);
            self.provenance = Some(table);
        }
        self
    }

    /// Companion metadata travels through the same recoverable metadata plan.
    pub(crate) fn with_companion_group(mut self, group: Option<String>) -> Self {
        self.companion_group = group;
        self
    }

    /// Network and scratch writes happen before the second acquisition. The
    /// guard below remains borrowed continuously through finish and owner release.
    pub fn finish(
        mut self,
        lock: &WorkspaceLock,
        parsed: std::result::Result<Box<ParsedProblem>, String>,
        attempted_at: &str,
    ) -> Outcome {
        let downloaded = parsed.map_err(Failure::from).and_then(|parsed| {
            self.validate(&parsed)?;
            let mut hashes = Vec::new();
            for [input, answer] in &parsed.samples {
                hashes.push(
                    self.area
                        .write_pair(&mut input.as_slice(), &mut answer.as_slice())
                        .map_err(|e| e.to_string())?,
                );
            }
            if let Some((asset, bytes)) = parsed.downloaded_asset() {
                self.area
                    .write_asset(asset.path(), bytes)
                    .map_err(|e| e.to_string())?;
            }
            storage::crash::point("fetch.downloaded");
            storage::crash::barrier("fetch.downloaded");
            Ok((parsed, hashes))
        });
        storage::crash::barrier("fetch.network");
        let guard = match lock.acquire("fetch commit") {
            Ok(guard) => guard,
            Err(error) => {
                let mut out = Outcome::new("failed");
                out.warnings.push(format!("status_not_written:{error}"));
                return out;
            }
        };
        if guard.root() != self.root {
            let mut out = Outcome::new("failed");
            out.warnings
                .push("download belongs to another workspace".into());
            return out;
        }
        let key_check = ProblemIdentity::parse(&self.identity)
            .map_err(|e| e.to_string())
            .and_then(|identity| {
                crate::workspace::layout::check_key(guard.root(), "problems", &identity)
                    .map_err(|e| e.to_string())
            });
        let key_conflict = key_check.is_err();
        let mut outcome = if let Err(error) = key_check {
            let mut out = Outcome::new("refused");
            out.findings.push(error);
            out
        } else {
            match downloaded {
                Ok((parsed, hashes)) => self.commit(&guard, &parsed, &hashes),
                Err(error) => {
                    let mut out = Outcome::new("failed");
                    out.findings.push(error.reason);
                    out
                }
            }
        };
        if let Some(warning) = guard.recovery_warning() {
            outcome
                .warnings
                .extend(warning.errors.iter().map(ToString::to_string));
        }
        if !key_conflict
            && !outcome.status_attempted
            && super::incomplete(guard.root(), &self.name).is_none()
        {
            status(&guard, &self.name, attempted_at, None, false, &mut outcome);
        }
        let released = self.area.release(&guard);
        if !matches!(outcome.outcome.as_str(), "committed" | "unchanged") {
            outcome.checker = false;
            outcome.attachment = false;
        }
        drop(guard);
        match released {
            Ok(area) => match area.remove() {
                Ok(report) => {
                    for (path, error) in report.errors {
                        outcome
                            .warnings
                            .push(format!("{}: {error}", path.display()));
                    }
                    for skipped in report.skipped {
                        outcome
                            .warnings
                            .push(format!("cleanup skipped: {}", skipped.path.display()));
                    }
                }
                Err(error) => outcome.warnings.push(error.to_string()),
            },
            Err(error) => outcome.warnings.push(error.to_string()),
        }
        outcome
    }

    fn validate(&self, parsed: &ParsedProblem) -> Result<()> {
        if parsed.identity != self.identity
            || parsed.io.as_ref().is_some_and(|io| {
                crate::config::file_io::description(
                    io.input.as_ref().map(|name| name.as_str()),
                    io.output.as_ref().map(|name| name.as_str()),
                )
                .is_err()
            })
            || parsed.samples.len() > 64
            || parsed.checker.as_ref().is_some_and(|bytes| {
                !parsed.identity.starts_with("librarychecker:")
                    || bytes.len() > 1 << 20
                    || std::str::from_utf8(bytes).is_err()
            })
            || parsed
                .attachment
                .as_ref()
                .is_some_and(|bytes| !parsed.identity.starts_with("ojuz:") || bytes.len() > 8 << 20)
            || (parsed.url.is_empty() && !parsed.identity.starts_with("local:"))
            || parsed.url.len() > 2048
            || !super::time(&parsed.fetched_at)
            || parsed.title.as_ref().is_some_and(|s| s.len() > 1024)
            || parsed.kind.as_ref().is_some_and(|s| s.len() > 64)
            || [parsed.time_ms, parsed.memory_bytes]
                .into_iter()
                .flatten()
                .any(|n| !(1..=9_007_199_254_740_992).contains(&n))
        {
            return Err("invalid adapter result".to_owned().into());
        }
        Ok(())
    }

    fn commit(
        &self,
        guard: &WorkspaceGuard<'_>,
        parsed: &ParsedProblem,
        hashes: &[[String; 2]],
    ) -> Outcome {
        let mut out = Outcome::new("failed");
        let before: Result<Option<plan::Plan>> = (|| {
            reconcile(guard, &self.name)?;
            if super::incomplete(guard.root(), &self.name).is_some() {
                return Err("fetch_incomplete".to_owned().into());
            }
            if Bases::read(guard, &self.name, &self.identity).ok().as_ref() != Some(&self.bases) {
                return Err(Failure {
                    reason: "base_changed".into(),
                    conflict: true,
                });
            }
            let journal = plan::build(self, guard, parsed, hashes, &mut out)?;
            storage::crash::point("fetch.revalidated");
            storage::crash::barrier("fetch.revalidated");
            Ok(journal)
        })();
        let plan = match before {
            Ok(Some(plan)) => plan,
            Ok(None) => {
                out.outcome = "unchanged".into();
                return out;
            }
            Err(error) => {
                out.outcome = if error.conflict {
                    "conflict"
                } else {
                    "refused"
                }
                .into();
                out.findings.push(error.reason);
                return out;
            }
        };
        let journal = plan.journal;
        match journal.publish(guard, &self.name) {
            Ok(published) => out.publication(published),
            Err(error) => {
                out.findings.push(error.to_string());
                return out;
            }
        }
        storage::crash::point("fetch.journal_published");
        storage::crash::barrier("fetch.journal_published");
        out.txn = Some(journal.txn.clone());
        let mut published = Vec::new();
        let result: Result<()> = (|| {
            if journal.create {
                return publish_creation(
                    guard,
                    &self.name,
                    &journal,
                    &self.area,
                    plan.creation.as_deref().expect("creation preflight"),
                    &mut out,
                );
            }
            for (index, file) in journal.planned.iter().enumerate() {
                self.publish_sample(guard, &journal, index, &mut out)?;
                published.push(file.clone());
                storage::crash::point("fetch.file_published");
                storage::crash::barrier(&format!("fetch.file_published#{}", index + 1));
            }
            storage::crash::point("fetch.files_published");
            storage::crash::barrier("fetch.files_published");
            commit_catalog(guard, &self.name, &journal, false, &mut out)?;
            Ok(())
        })();
        if let Err(error) = result {
            out.outcome = if error.conflict { "conflict" } else { "failed" }.into();
            out.findings.push(error.reason);
            settle(
                guard, &self.name, &journal, &published, false, false, &mut out,
            );
        } else {
            out.outcome = "committed".into();
            if metadata(guard, &self.name, &journal, false, &mut out) {
                settle(guard, &self.name, &journal, &[], false, true, &mut out);
            } else {
                status(
                    guard,
                    &self.name,
                    &parsed.fetched_at,
                    Some(&journal.txn),
                    false,
                    &mut out,
                );
            }
        }
        out
    }

    fn publish_sample(
        &self,
        guard: &WorkspaceGuard<'_>,
        journal: &Journal,
        index: usize,
        out: &mut Outcome,
    ) -> Result<()> {
        let planned = &journal.planned[index];
        if RootAsset::ALL.into_iter().any(|a| a.path() == planned.path) {
            #[cfg(feature = "storage-test-hooks")]
            let test_guard = guard.fetch_test_step(&format!("publish#{}", index + 1));
            #[cfg(feature = "storage-test-hooks")]
            let guard = &test_guard;
            return self.publish_asset(guard, journal, index, out);
        }
        let table = journal.document["planned"]
            .as_array_of_tables()
            .expect("checked plan")
            .get(index)
            .expect("planned file");
        let ordinal = table["ordinal"].as_integer().expect("checked ordinal");
        let extension = if table["side"].as_str() == Some("input") {
            "in"
        } else {
            "ans"
        };
        let source = self.area.path().join(format!("{ordinal}.{extension}"));
        let mut source = tests_store::open_regular(&source).map_err(|e| e.to_string())?;
        let hash = RefCell::new(Sha256::new());
        struct Reader<'a> {
            source: &'a mut fs::File,
            hash: &'a RefCell<Sha256>,
        }
        impl Read for Reader<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let n = self.source.read(buffer)?;
                self.hash.borrow_mut().update(&buffer[..n]);
                Ok(n)
            }
        }
        let problem = problem_directory(guard.root(), &self.identity)?;
        let tests = guard.create_dir_all(problem.join("tests"))?;
        let target = test_path(&problem, &planned.path);
        #[cfg(feature = "storage-test-hooks")]
        let test_guard = guard.fetch_test_step(&format!("publish#{}", index + 1));
        #[cfg(feature = "storage-test-hooks")]
        let guard = &test_guard;
        let mut hash_mismatch = false;
        let published = storage::publish::publish_reader_checked(
            guard,
            &target,
            &mut Reader {
                source: &mut source,
                hash: &hash,
            },
            false,
            None,
            || {
                if format!("{:x}", hash.borrow().clone().finalize()) != planned.sha256 {
                    hash_mismatch = true;
                    return Err(storage::StorageError::io(
                        &target,
                        io::Error::other("hash mismatch"),
                    ));
                }
                storage::crash::barrier(&format!("fetch.before_publish#{}", index + 1));
                storage::crash::point("fetch.before_publish");
                for entry in
                    fs::read_dir(&tests).map_err(|e| storage::StorageError::io(&tests, e))?
                {
                    let entry = entry.map_err(|e| storage::StorageError::io(&tests, e))?;
                    if crate::names::collides_with_native(
                        target
                            .file_name()
                            .expect("name")
                            .to_str()
                            .expect("portable"),
                        &entry.file_name(),
                    ) {
                        return Err(storage::StorageError::new(ErrorKind::Exists {
                            path: target.clone(),
                        }));
                    }
                }
                Ok(())
            },
        )
        .map_err(|error| {
            if hash_mismatch {
                // Match creation's semantic finding, independent of the path
                // attached by the publication primitive to its I/O error.
                Failure::from("hash mismatch".to_owned())
            } else {
                Failure::from(error)
            }
        })?;
        out.publication(published);
        Ok(())
    }

    fn publish_asset(
        &self,
        guard: &WorkspaceGuard<'_>,
        journal: &Journal,
        index: usize,
        out: &mut Outcome,
    ) -> Result<()> {
        let asset = RootAsset::for_identity(&journal.identity).expect("asset identity");
        let target = problem_directory(guard.root(), &self.identity)?.join(asset.path());
        let bytes = fs::read(self.area.path().join(asset.path())).map_err(|e| e.to_string())?;
        let intent = &journal.document[asset.key()];
        if digest(&bytes) != intent["sha256"].as_str().expect("checked asset digest") {
            return Err("hash mismatch".to_owned().into());
        }
        let base = intent["base"].as_str().expect("asset base");
        let result = if base == "missing" {
            storage::publish::publish_reader_checked(
                guard,
                &target,
                &mut bytes.as_slice(),
                false,
                None,
                || {
                    storage::crash::barrier(&format!("fetch.before_publish#{}", index + 1));
                    storage::crash::point("fetch.before_publish");
                    // Like sample publication, check collision keys after the
                    // temporary file is written, immediately before rename.
                    let parent = target.parent().expect("problem directory");
                    for entry in
                        fs::read_dir(parent).map_err(|e| storage::StorageError::io(parent, e))?
                    {
                        let entry = entry.map_err(|e| storage::StorageError::io(parent, e))?;
                        if crate::names::collides_with_native(asset.path(), &entry.file_name()) {
                            return Err(storage::StorageError::new(ErrorKind::Exists {
                                path: target.clone(),
                            }));
                        }
                    }
                    Ok(())
                },
            )?
        } else {
            storage::atomic_replace(guard, &target, &bytes, || {
                storage::crash::barrier(&format!("fetch.before_publish#{}", index + 1));
                storage::crash::point("fetch.before_publish");
                if file_state(&target) == base {
                    Ok(())
                } else {
                    Err(Conflict {
                        path: target.clone(),
                    })
                }
            })?
        };
        out.publication(result);
        Ok(())
    }
}

fn status(
    guard: &WorkspaceGuard<'_>,
    name: &Identifier,
    at: &str,
    txn: Option<&str>,
    recovered: bool,
    out: &mut Outcome,
) {
    out.status_attempted = true;
    let mut doc = DocumentMut::new();
    doc["schema"] = value(1);
    doc["attempted_at"] = value(at);
    doc["outcome"] = value(&out.outcome);
    doc["recovered"] = value(recovered);
    doc["reason"] = value(out.findings.first().map_or("", String::as_str));
    if let Some(txn) = txn {
        doc["txn"] = value(txn);
    }
    let mut findings = ArrayOfTables::new();
    for kind in out.findings.iter().take(128) {
        let mut finding = Table::new();
        finding["kind"] = value(kind);
        findings.push(finding);
    }
    if !findings.is_empty() {
        doc["finding"] = Item::ArrayOfTables(findings);
    }
    match Status::from_bytes(doc.to_string().as_bytes())
        .and_then(|s| s.replace(guard, name).map_err(|e| e.to_string()))
    {
        Ok(published) => out.publication(published),
        Err(error) => out.warnings.push(format!("status_not_written:{error}")),
    }
}

fn check_catalog(doc: &DocumentMut, path: &Path) -> std::result::Result<(), String> {
    match tests_store::classify_catalog(doc.to_string().as_bytes(), path) {
        Record::Valid(_) => Ok(()),
        _ => Err("invalid catalog".into()),
    }
}

type CreationMaterial = (DocumentMut, Option<(String, Vec<u8>)>);

fn creation_material(
    guard: &WorkspaceGuard<'_>,
    name: &Identifier,
    journal: &Journal,
    config_path: Option<PathBuf>,
    io: Option<&crate::report::FileIo>,
) -> Result<CreationMaterial> {
    let now = crate::organisation::now().map_err(|e| e.to_string())?;
    let (mut document, template) =
        crate::add::fetch_material(guard, name, &journal.identity, &now, config_path)
            .map_err(|e| e.to_string())?;
    if let Some(io) = io.filter(|io| io.uses_files()) {
        let mut table = toml_edit::InlineTable::new();
        for (side, name) in [("input", &io.input), ("output", &io.output)] {
            if let Some(name) = name {
                table.insert(side, name.as_str().into());
            }
        }
        if document.get("config").is_none() {
            document["config"] = Item::Table(Table::new());
        }
        document["config"]["io"] = value(table);
    }
    apply_metadata(&mut document, journal, &mut Vec::new())?;
    check_problem(&document, &journal.identity)?;
    if let Some((path, _)) = &template {
        let key = collision_key(path);
        if key == "tests.toml"
            || key.starts_with("tests.toml/")
            || key.starts_with("problem.toml/")
            || key == "tests"
            || journal.planned.iter().any(|file| {
                let file = collision_key(&file.path);
                key == file || key.starts_with(&format!("{file}/"))
            })
        {
            return Err("template destination collides with fetch files"
                .to_owned()
                .into());
        }
    }
    super::encoded(&document)?;
    Ok((document, template))
}

fn publish_creation(
    guard: &WorkspaceGuard<'_>,
    name: &Identifier,
    journal: &Journal,
    area: &DownloadArea,
    material: &CreationMaterial,
    out: &mut Outcome,
) -> Result<()> {
    let (document, template) = material;
    let stage = guard.create_dir_all(
        guard
            .root()
            .join(".cpforge")
            .join("staging")
            .join(&journal.txn),
    )?;
    let result: Result<()> = (|| {
        let write = |path: &Path, bytes: &[u8]| -> Result<()> {
            use std::io::Write;
            guard.create_dir_all(path.parent().expect("staged parent"))?;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .map_err(|e| e.to_string())?;
            file.write_all(bytes).map_err(|e| e.to_string())?;
            Ok(())
        };
        write(&stage.join("problem.toml"), document.to_string().as_bytes())?;
        let mut catalog = doc(b"schema = 1\n")?;
        apply_catalog(&mut catalog, journal)?;
        write(&stage.join("tests.toml"), catalog.to_string().as_bytes())?;
        if let Some((path, bytes)) = template {
            let path = path.split('/').fold(stage.clone(), |p, c| p.join(c));
            write(&path, bytes)?;
        }
        guard.create_dir_all(stage.join("tests"))?;
        if let Some(asset) = RootAsset::for_identity(&journal.identity)
            .filter(|a| journal.document.get(a.key()).is_some())
        {
            let bytes = fs::read(area.path().join(asset.path())).map_err(|e| e.to_string())?;
            if digest(&bytes)
                != journal.document[asset.key()]["sha256"]
                    .as_str()
                    .expect("asset digest")
            {
                return Err("hash mismatch".to_owned().into());
            }
            write(&stage.join(asset.path()), &bytes)?;
        }
        for planned in journal
            .document
            .get("planned")
            .and_then(Item::as_array_of_tables)
            .into_iter()
            .flatten()
        {
            let ordinal = planned["ordinal"].as_integer().expect("ordinal");
            let ext = if planned["side"].as_str() == Some("input") {
                "in"
            } else {
                "ans"
            };
            let source = area.path().join(format!("{ordinal}.{ext}"));
            let target = test_path(&stage, planned["path"].as_str().expect("path"));
            let mut input = tests_store::open_regular(&source).map_err(|e| e.to_string())?;
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)
                .map_err(|e| e.to_string())?;
            storage::copy_stream(&mut input, &mut output).map_err(|e| e.to_string())?;
            drop(output);
            if file_state(&target) != planned["sha256"].as_str().expect("digest") {
                return Err("hash mismatch".to_owned().into());
            }
        }
        storage::crash::point("fetch.staged");
        storage::crash::barrier("fetch.before_problem_publish");
        let expected = ProblemIdentity::parse(&journal.identity).map_err(|e| e.to_string())?;
        if !matches!(
            crate::selection::inspect_problem_for(guard.root(), name, Some(&expected))?.0,
            Resolution::Create
        ) {
            return Err("name_taken".to_owned().into());
        }
        let target = problem_directory(guard.root(), &journal.identity)?;
        guard.create_dir_all(target.parent().expect("problem parent"))?;
        match storage::publish_dir_noclobber(guard, &stage, &target) {
            Ok(published) => out.publication(published),
            Err(error) => {
                // A competing creator may have occupied the destination after
                // the check above. Reclassify before settling the empty abort.
                let resolution =
                    crate::selection::inspect_problem_for(guard.root(), name, Some(&expected))?;
                return Err(if resolution.0 == Resolution::Create {
                    error.into()
                } else {
                    "name_taken".to_owned().into()
                });
            }
        }
        if let Some(io) = document.get("config").and_then(|c| c.get("io")) {
            let description = crate::config::file_io::description(
                io.get("input").and_then(Item::as_str),
                io.get("output").and_then(Item::as_str),
            )
            .expect("validated staged file-I/O names");
            out.warnings.push(format!(
                "file_io_recorded:{} (recorded in problem.toml)",
                description.description()
            ));
        }
        storage::crash::point("fetch.problem_published");
        Ok(())
    })();
    if result.is_err() {
        let _ = storage::remove_tree(guard, &stage);
    }
    result
}

fn apply_catalog(doc: &mut DocumentMut, journal: &Journal) -> std::result::Result<(), String> {
    let ops = journal.document["catalog"]
        .get("op")
        .and_then(Item::as_array_of_tables);
    for op in ops.into_iter().flatten() {
        let kind = op["kind"].as_str().expect("checked operation");
        let id = op["id"].as_str().expect("checked id");
        if doc.get("test").is_none() {
            doc["test"] = Item::ArrayOfTables(ArrayOfTables::new());
        }
        let entries = doc["test"]
            .as_array_of_tables_mut()
            .ok_or("invalid tests")?;
        let index = entries
            .iter()
            .position(|entry| entry["id"].as_str() == Some(id));
        if kind == "add" {
            if index.is_some()
                || entries.iter().any(|entry| {
                    ["input", "answer"].iter().any(|key| {
                        entry.get(key).and_then(Item::as_str).is_some_and(|p| {
                            ["input", "answer"].iter().any(|k| {
                                collision_key(p)
                                    == collision_key(op[*k].as_str().expect("checked path"))
                            })
                        })
                    })
                })
            {
                return Err("base_changed".into());
            }
            let mut entry = Table::new();
            for key in ["id", "input", "answer", "download"] {
                entry[key] = op[key].clone();
            }
            entry["origin"] = value("sample");
            entry["enabled"] = value(true);
            entries.push(entry);
        } else {
            let entry = entries
                .get_mut(index.ok_or("base_changed")?)
                .expect("found entry");
            if tests_store::download(&entry["download"])?
                != tests_store::download(&op["expect_download"])?
            {
                return Err("base_changed".into());
            }
            if kind == "disable" {
                entry["enabled"] = value(false);
            } else {
                if ["input", "answer"].iter().any(|key| {
                    entry[*key].as_str() != op[format!("expect_{key}").as_str()].as_str()
                }) {
                    return Err("base_changed".into());
                }
                for key in ["input", "answer", "download"] {
                    entry[key] = op[key].clone();
                }
            }
        }
    }
    if doc.get("fetch").is_none() {
        doc["fetch"] = Item::Table(Table::new());
    }
    doc["fetch"]["txn"] = value(&journal.txn);
    for key in ["upstream_samples", "max_ordinal"] {
        doc["fetch"][key] = journal.document["catalog"][key].clone();
    }
    Ok(())
}

fn point(recovered: bool, live: &'static str, recovery: &'static str) {
    let name = if recovered { recovery } else { live };
    storage::crash::barrier(name);
    storage::crash::point(name);
}

fn commit_catalog(
    guard: &WorkspaceGuard<'_>,
    _name: &Identifier,
    journal: &Journal,
    recovered: bool,
    out: &mut Outcome,
) -> Result<()> {
    #[cfg(feature = "storage-test-hooks")]
    let test_guard = guard.fetch_test_step("catalog");
    #[cfg(feature = "storage-test-hooks")]
    let guard = &test_guard;
    let directory = problem_directory(guard.root(), &journal.identity)?;
    let path = directory.join("tests.toml");
    let base = journal.document["base"]["catalog"]
        .as_str()
        .expect("checked base");
    storage::crash::barrier("fetch.before_catalog_read");
    let expected = if base == "absent" {
        if !(recovered && record_bytes(&path)?.as_deref() == Some(b"schema = 1\n")) {
            out.publication(
                storage::publish_file_noclobber(guard, &path, b"schema = 1\n").map_err(
                    |error| {
                        if matches!(error.kind, ErrorKind::Exists { .. }) {
                            Failure {
                                reason: "base_changed".into(),
                                conflict: true,
                            }
                        } else {
                            error.into()
                        }
                    },
                )?,
            );
            point(
                recovered,
                "fetch.catalog_created",
                "fetch_reconcile.catalog_created",
            );
        }
        digest(b"schema = 1\n")
    } else {
        base.into()
    };
    let prepared = storage::edit::prepare_toml(
        guard,
        &path,
        Some(&expected),
        |doc| check_catalog(doc, &path),
        |doc| {
            apply_catalog(doc, journal)?;
            check_catalog(doc, &path)
        },
    )
    .map_err(|error| {
        let mut failure = Failure::from(error);
        if failure.conflict {
            failure.reason = "base_changed".into();
        }
        failure
    })?;
    let sample_changed = std::cell::Cell::new(false);
    let published = prepared
        .publish::<String>(guard, || {
            storage::crash::barrier("fetch.before_validation");
            let fail = || {
                sample_changed.set(true);
                Conflict { path: path.clone() }
            };
            for op in journal.document["catalog"]
                .get("op")
                .and_then(Item::as_array_of_tables)
                .into_iter()
                .flatten()
            {
                if op["kind"].as_str() == Some("replace") {
                    let id = op["id"].as_str();
                    let entry = journal.document["base"]
                        .get("entry")
                        .and_then(Item::as_array_of_tables)
                        .into_iter()
                        .flatten()
                        .find(|e| e["id"].as_str() == id)
                        .ok_or_else(fail)?;
                    for key in ["input", "answer"] {
                        if file_state(&test_path(
                            &directory,
                            op[format!("expect_{key}").as_str()]
                                .as_str()
                                .expect("checked path"),
                        )) != entry[key].as_str().expect("checked hash")
                        {
                            return Err(fail());
                        }
                    }
                }
            }
            for file in &journal.planned {
                if matches!(file.role.as_str(), "registered" | "checker" | "attachment")
                    && file_state(&test_path(&directory, &file.path)) != file.sha256
                {
                    return Err(fail());
                }
            }
            storage::crash::barrier("fetch.after_rehash");
            point(
                recovered,
                "fetch.catalog_validated",
                "fetch_reconcile.catalog_validated",
            );
            Ok(())
        })
        .map_err(|error| {
            let mut failure = Failure::from(error);
            if failure.conflict {
                failure.reason = if sample_changed.get() {
                    "edited_during_commit"
                } else {
                    "base_changed"
                }
                .into();
            }
            failure
        })?;
    out.publication(published);
    point(
        recovered,
        "fetch.catalog_committed",
        "fetch_reconcile.catalog_committed",
    );
    Ok(())
}

fn metadata_value<'a>(doc: &'a DocumentMut, field: &str) -> Option<&'a Item> {
    field
        .split('.')
        .try_fold(doc.get("problem")?, |item, key| item.get(key))
}
fn apply_metadata(
    doc: &mut DocumentMut,
    journal: &Journal,
    findings: &mut Vec<String>,
) -> std::result::Result<(), String> {
    for diff in journal
        .document
        .get("metadata")
        .and_then(Item::as_array_of_tables)
        .into_iter()
        .flatten()
    {
        let field = diff["field"].as_str().expect("checked field");
        let equal = |a: Option<&Item>, b: Option<&Item>| {
            a.map(ToString::to_string) == b.map(ToString::to_string)
        };
        let current = metadata_value(doc, field);
        // Compare values, not their quotes or comments.
        let same = |a: Option<&Item>, b: Option<&Item>| match (a, b) {
            (Some(a), Some(b)) if a.as_str().is_some() && b.as_str().is_some() => {
                a.as_str() == b.as_str()
            }
            (Some(a), Some(b)) if a.as_integer().is_some() && b.as_integer().is_some() => {
                a.as_integer() == b.as_integer()
            }
            _ => equal(a, b),
        };
        if same(current, Some(&diff["new"])) {
            continue;
        }
        if !same(current, diff.get("old")) {
            findings.push(format!("metadata_conflict:{field}"));
            continue;
        }
        let mut parts = field.split('.');
        let first = parts.next().expect("field");
        if let Some(second) = parts.next() {
            if doc["problem"].get(first).is_none() {
                doc["problem"][first] = Item::Table(Table::new());
            }
            if doc["problem"][first].as_table_like().is_none() {
                return Err("invalid limits table".into());
            }
            doc["problem"][first][second] = diff["new"].clone();
        } else {
            doc["problem"][first] = diff["new"].clone();
        }
    }
    Ok(())
}

/// false means retryable metadata_pending: preserve the undecided journal.
fn metadata(
    guard: &WorkspaceGuard<'_>,
    name: &Identifier,
    journal: &Journal,
    recovered: bool,
    out: &mut Outcome,
) -> bool {
    if journal.create || journal.document.get("metadata").is_none() {
        return true;
    }
    storage::crash::barrier("fetch.before_metadata");
    #[cfg(feature = "storage-test-hooks")]
    let test_guard = guard.fetch_test_step("metadata");
    #[cfg(feature = "storage-test-hooks")]
    let guard = &test_guard;
    let directory = match problem_directory(guard.root(), &journal.identity) {
        Ok(directory) => directory,
        Err(error) => {
            out.findings.push(error.reason);
            return false;
        }
    };
    let path = directory.join("problem.toml");
    if recovered && journal.document["phase"].as_str() == Some("metadata") {
        if file_state(&path)
            != journal.document["metadata_step"]["after_sha256"]
                .as_str()
                .expect("checked digest")
        {
            out.findings.push("metadata_not_applied:interrupted".into());
        }
        return true;
    }
    match storage::read_user_record(&path, 1, |doc| {
        crate::workspace_files::check_problem(doc)?;
        crate::selection::problem_identity(doc)
    }) {
        Record::Valid(identity) if identity == journal.identity => {}
        record => {
            out.findings.push(
                if matches!(record, Record::Valid(_)) {
                    "metadata_not_applied:unbound"
                } else {
                    "metadata_not_applied:invalid"
                }
                .into(),
            );
            return true;
        }
    }
    for attempt in 0..2 {
        let mut findings = Vec::new();
        let prepared = storage::edit::prepare_toml(
            guard,
            &path,
            None,
            |doc| check_problem(doc, &journal.identity),
            |doc| apply_metadata(doc, journal, &mut findings),
        );
        let prepared = match prepared {
            Ok(edit) => edit,
            Err(error) => return metadata_error(error, out),
        };
        out.findings.extend(findings);
        if record_bytes(&path).ok().flatten().as_deref() == Some(prepared.bytes()) {
            return true;
        }
        match journal.replace_metadata(guard, name, &digest(prepared.bytes())) {
            Ok(published) => out.publication(published),
            Err(error) => {
                out.warnings.push(error.to_string());
                out.findings.push("metadata_pending".into());
                return false;
            }
        }
        point(
            recovered,
            "fetch.metadata_prepared",
            "fetch_reconcile.metadata_prepared",
        );
        match prepared.publish::<String>(guard, || {
            point(
                recovered,
                "fetch.metadata_validated",
                "fetch_reconcile.metadata_validated",
            );
            Ok(())
        }) {
            Ok(published) => {
                out.publication(published);
                point(
                    recovered,
                    "fetch.metadata_committed",
                    "fetch_reconcile.metadata_committed",
                );
                return true;
            }
            Err(EditError::Conflict { .. }) if attempt == 0 => continue,
            Err(error) => return metadata_error(error, out),
        }
    }
    unreachable!("two metadata attempts")
}
fn metadata_error(error: EditError<String>, out: &mut Outcome) -> bool {
    let reason = match &error {
        EditError::Conflict { .. } => None,
        EditError::Storage(storage::StorageError {
            kind: ErrorKind::Io { .. },
            ..
        }) => None,
        EditError::NotSingleRegularFile { .. } => Some("not_single_file"),
        EditError::TooLarge { .. } => Some("too_large"),
        EditError::Operations(_) => Some("unbound"),
        EditError::Check(reason) if reason == "unbound" => Some("unbound"),
        _ => Some("invalid"),
    };
    out.warnings.push(error.to_string());
    if let Some(reason) = reason {
        out.findings.push(format!("metadata_not_applied:{reason}"));
        true
    } else {
        out.findings.push("metadata_pending".into());
        false
    }
}

#[allow(clippy::too_many_arguments)] // One settlement shares the journal, decision and publication set.
fn settle(
    guard: &WorkspaceGuard<'_>,
    name: &Identifier,
    journal: &Journal,
    present: &[super::PublishedFile],
    recovered: bool,
    committed: bool,
    out: &mut Outcome,
) {
    if committed || !present.is_empty() {
        storage::crash::barrier("fetch.before_history");
        let result = journal
            .history(if committed { "committed" } else { &out.outcome }, present)
            .map_err(Failure::from)
            .and_then(|h| h.publish(guard, name).map_err(Failure::from));
        match result {
            Ok(published) => out.publication(published),
            Err(error) => {
                out.findings.push(
                    if error.reason == "name_taken" {
                        "history_blocked"
                    } else if committed {
                        "history_pending"
                    } else {
                        "abort_unrecorded"
                    }
                    .into(),
                );
                out.warnings.push(error.reason);
                status(
                    guard,
                    name,
                    journal.document["history"]["fetched_at"]
                        .as_str()
                        .expect("time"),
                    Some(&journal.txn),
                    recovered,
                    out,
                );
                return;
            }
        }
        if committed {
            point(
                recovered,
                "fetch.history_published",
                "fetch_reconcile.history_published",
            );
        } else {
            point(
                recovered,
                "fetch.abort_recorded",
                "fetch_reconcile.rolled_back_recorded",
            );
        }
    }
    finish_decided(guard, name, journal, recovered, out);
}
fn finish_decided(
    guard: &WorkspaceGuard<'_>,
    name: &Identifier,
    journal: &Journal,
    recovered: bool,
    out: &mut Outcome,
) {
    status(
        guard,
        name,
        journal.document["history"]["fetched_at"]
            .as_str()
            .expect("time"),
        Some(&journal.txn),
        recovered,
        out,
    );
    point(
        recovered,
        "fetch.status_replaced",
        "fetch_reconcile.status_replaced",
    );
    if let Err(error) = unlink_journal(guard, name) {
        out.findings.push("journal_pending".into());
        out.warnings.push(error.to_string());
        status(
            guard,
            name,
            journal.document["history"]["fetched_at"]
                .as_str()
                .expect("time"),
            Some(&journal.txn),
            recovered,
            out,
        );
    }
}
fn unlink_journal(guard: &WorkspaceGuard<'_>, name: &Identifier) -> io::Result<()> {
    let path = super::directory(guard.root(), name).join("journal.toml");
    guard.check_path(&path).map_err(io::Error::other)?;
    storage::crash::barrier("fetch.before_unlink");
    #[cfg(feature = "storage-test-hooks")]
    if guard
        .fetch_test_step("unlink")
        .test_hooks
        .fail_publish_permission_denied
    {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    storage::publish::publication_attempts(|| fs::remove_file(&path))?;
    storage::crash::fsync_trace("unlink", &path);
    storage::crash::point("fetch.journal_unlinked");
    storage::crash::barrier("fetch.journal_unlinked");
    storage::sys::sync_dir(path.parent().expect("journal parent"))?;
    storage::crash::point("fetch.journal_removed");
    storage::crash::barrier("fetch.journal_removed");
    Ok(())
}
