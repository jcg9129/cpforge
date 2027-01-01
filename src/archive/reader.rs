//! Shared no-follow archive discovery and summary-backed organisation readers.
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{EffectiveNode, TypedValue};
use crate::organisation_read::{Contest, Problem};
use crate::search::reader::{Budget, FileBytes, Stop};
use crate::{organisation_read as read, search, storage};

#[derive(Clone, Debug)]
pub(crate) struct Snapshot {
    pub id: String,
    pub kind: &'static str,
    pub root: PathBuf,
    pub path: String,
    pub complete: bool,
}
#[derive(Clone, Debug)]
pub(crate) struct Summary {
    pub score: Option<i64>,
    pub snapshot: Snapshot,
    pub value: serde_json::Value,
}

/// All callers use the same discovery, depth and containment decisions. File
/// reads are supplied by the caller so restore and search retain their budgets.
pub(crate) trait Visitor {
    type Error;
    fn check(&mut self) -> Result<(), Self::Error>;
    fn before_entry(&mut self) -> Result<(), Self::Error> {
        self.check()
    }
    fn action(&mut self, call: &str, path: &Path) -> Result<(), Self::Error>;
    fn finding(&mut self, path: &Path, kind: &'static str, message: String);
    fn snapshot(&mut self, path: &Path) -> Result<(), Self::Error>;
}

pub(crate) fn walk<V: Visitor>(root: &Path, visitor: &mut V) -> Result<(), V::Error> {
    fn key(path: &Path) -> Vec<u8> {
        let mut key = Vec::new();
        for component in path.components() {
            key.extend_from_slice(component.as_os_str().as_encoded_bytes());
            key.push(b'/');
        }
        key
    }
    let mut pending = BTreeMap::from([(key(root), (root.to_owned(), 0))]);
    while let Some((_, (path, depth))) = pending.pop_first() {
        visitor.check()?;
        if path != root
            && path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(super::manifest::snapshot_id)
        {
            visitor.snapshot(&path)?;
            continue;
        }
        // Opening every ancestor as a directory enforces restore's no-follow
        // boundary, including replacement of an inventoried layout component.
        let directory = match storage::StorageDirectory::open(&path) {
            Ok(directory) => directory,
            Err(error) => {
                visitor.finding(&path, "unreadable_directory", error.to_string());
                continue;
            }
        };
        visitor.check()?;
        storage::crash::barrier("archive.reader_readdir");
        let mut listing = match fs::read_dir(directory.path()) {
            Ok(listing) => listing,
            Err(error) => {
                visitor.finding(&path, "unreadable_directory", error.to_string());
                continue;
            }
        };
        loop {
            visitor.before_entry()?;
            let Some(entry) = listing.next() else {
                break;
            };
            visitor.action("entry", &path)?;
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    visitor.finding(&path, "unreadable_directory", error.to_string());
                    continue;
                }
            };
            if entry.file_name() == ".cpforge-archive" {
                continue;
            }
            let child = entry.path();
            visitor.action("symlink_metadata", &child)?;
            match fs::symlink_metadata(&child) {
                Ok(metadata) if storage::is_link(&metadata) => {
                    visitor.finding(&child, "link", "link is never followed".into())
                }
                Ok(metadata) if metadata.is_dir() && depth < 9 => {
                    // At depth nine only snapshot leaves are examined.
                    if depth < 8
                        || entry
                            .file_name()
                            .to_str()
                            .is_some_and(super::manifest::snapshot_id)
                    {
                        pending.insert(key(&child), (child, depth + 1));
                    }
                }
                Ok(_) => {}
                Err(error) => visitor.finding(&child, "unreadable_directory", error.to_string()),
            }
        }
    }
    Ok(())
}

pub(crate) fn roots(
    workspace: &Path,
    explicit: &[PathBuf],
    config: Option<PathBuf>,
    budget: &Budget<'_>,
) -> Vec<PathBuf> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| workspace.to_owned());
    let mut request = crate::workspace_files::request(workspace, &cwd, workspace, config);
    request.problem_file = None;
    let loaded = crate::config::load_config(&request);
    let mut roots = Vec::new();
    if loaded.has_errors() {
        budget.finding(search::source(
            workspace,
            "roots_unavailable",
            loaded
                .diagnostics()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    } else {
        roots.extend(
            loaded
                .merged()
                .at(&["archive", "roots"])
                .and_then(EffectiveNode::array)
                .unwrap_or_default()
                .iter()
                .filter_map(|node| match &node.typed {
                    Some(TypedValue::Path(path)) => Some(path.clone()),
                    _ => None,
                }),
        );
    }
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    for path in explicit {
        match super::settings::root_path(path, home.as_deref()) {
            Ok(path) => roots.push(path),
            Err(error) => {
                // Even a rejected relative root has an absolute finding path
                // (report §6.1); it is never traversed.
                budget.finding(search::source(&cwd.join(path), "root_unavailable", error));
            }
        }
    }
    if roots.is_empty() && !loaded.has_errors() {
        budget.shared.lock().unwrap().no_roots = true;
    }
    roots
}

pub(crate) fn inspect(
    workspace: &Path,
    explicit: &[PathBuf],
    config: Option<PathBuf>,
    args: &crate::cli::SearchArgs,
    contests: Option<bool>,
    budget: &mut Budget<'_>,
    zone: &jiff::tz::TimeZone,
) -> Result<(), Stop> {
    let terms = args
        .terms
        .iter()
        .map(|term| crate::names::collision_key(term))
        .collect::<Vec<_>>();
    for candidate in roots(workspace, explicit, config, budget) {
        budget.stopped()?;
        budget.action("symlink_metadata", &candidate)?;
        let root = match storage::resolve_archive_root(workspace, &candidate) {
            Ok(root) => root,
            Err(error) => {
                budget.finding(search::source(&candidate, "root_unavailable", error));
                continue;
            }
        };
        let marker = root.join(".cpforge-archive").join("root.toml");
        let record = match budget.archive_file(&marker, storage::RECORD_SIZE_LIMIT, false)? {
            FileBytes::Missing => {
                budget.finding(search::source(
                    &marker,
                    "not_an_archive_root",
                    "no archive marker",
                ));
                continue;
            }
            FileBytes::Invalid(finding) => {
                budget.finding(search::source(
                    &marker,
                    "root_record_unreadable",
                    finding.message,
                ));
                continue;
            }
            FileBytes::TooLarge => storage::Record::Malformed(storage::MalformedRecord::TooLarge {
                limit: storage::RECORD_SIZE_LIMIT,
            }),
            FileBytes::Present(bytes) => storage::classify_tool_record(&bytes, 1, |document| {
                if document.iter().any(|(key, _)| key != "schema") {
                    return Err("unknown root field");
                }
                Ok(())
            }),
        };
        let (kind, message) = match record {
            storage::Record::Valid(()) => ("", String::new()),
            storage::Record::TooNew { .. } => (
                "root_record_too_new",
                "unsupported archive marker schema".into(),
            ),
            storage::Record::Malformed(error) => ("root_record_malformed", error.to_string()),
            storage::Record::Unreadable(error) => ("root_record_unreadable", error.to_string()),
            storage::Record::Missing => ("not_an_archive_root", "no archive marker".into()),
        };
        if !kind.is_empty() {
            budget.finding(search::source(&marker, kind, message));
            continue;
        }
        let mut visitor = ArchiveVisitor {
            root: &root,
            args,
            contests,
            budget,
            zone,
            terms: &terms,
        };
        walk(&root, &mut visitor)?;
    }
    Ok(())
}

struct ArchiveVisitor<'a, 'b> {
    root: &'a Path,
    args: &'a crate::cli::SearchArgs,
    contests: Option<bool>,
    budget: &'a mut Budget<'b>,
    zone: &'a jiff::tz::TimeZone,
    terms: &'a [String],
}
impl Visitor for ArchiveVisitor<'_, '_> {
    type Error = Stop;
    fn check(&mut self) -> Result<(), Stop> {
        self.budget.stopped()
    }
    fn before_entry(&mut self) -> Result<(), Stop> {
        self.budget.before()
    }
    fn action(&mut self, call: &str, path: &Path) -> Result<(), Stop> {
        self.budget.action(call, path)
    }
    fn finding(&mut self, path: &Path, kind: &'static str, message: String) {
        self.budget.finding(search::source(path, kind, message));
    }
    fn snapshot(&mut self, path: &Path) -> Result<(), Stop> {
        let mut findings = Vec::new();
        let completed = self.summary(path, &mut findings)?;
        let mut hit = None;
        let mut truncated = false;
        let mut listing = None;
        if let Some(mut summary) = completed {
            if summary.matches(&self.args.filters, self.zone) {
                if self.args.filters.ranked() {
                    summary.score = summary.query_score(&self.args.filters, self.zone);
                }
                if let Some(contests) = self.contests {
                    if contests == (summary.snapshot.kind == "contest") {
                        listing = Some(summary);
                    }
                } else if let Some(problem) = summary.problem() {
                    let notes_path = path.join("problem").join("notes.md");
                    let notes = if self.args.no_notes {
                        None
                    } else {
                        let bytes = self.budget.archive_file(&notes_path, 65_536, true)?;
                        let decoded = search::reader::notes(bytes, &notes_path, &mut findings);
                        truncated = decoded.1;
                        decoded.0
                    };
                    hit = search::match_problem(&problem, notes.as_deref(), truncated, self.terms)
                        .map(|mut hit| {
                            hit.score = summary.score;
                            hit.origin = "snapshot";
                            hit.snapshot = Some(summary.snapshot);
                            hit
                        });
                }
            }
        }
        search::reader::publish(self.budget, hit, findings, truncated, listing);
        Ok(())
    }
}

impl ArchiveVisitor<'_, '_> {
    fn summary(
        &mut self,
        path: &Path,
        findings: &mut Vec<read::Source>,
    ) -> Result<Option<Summary>, Stop> {
        let mut find =
            |path: &Path, kind, message| findings.push(search::source(path, kind, message));
        let sid = path
            .file_name()
            .and_then(|s| s.to_str())
            .expect("snapshot name");
        let summary_path = path.join("summary.json");
        let bytes = self.budget.archive_file(&summary_path, 65_536, false)?;
        let manifest = path.join("manifest.json");
        self.budget.action("symlink_metadata", &manifest)?;
        let complete = match fs::symlink_metadata(&manifest) {
            Ok(metadata) if storage::is_link(&metadata) => {
                find(&manifest, "link", "manifest is a link".into());
                false
            }
            Ok(metadata) if metadata.is_file() => true,
            Ok(_) => {
                find(
                    &manifest,
                    "manifest_missing",
                    "manifest is not regular".into(),
                );
                false
            }
            Err(error) => {
                find(&manifest, "manifest_missing", error.to_string());
                false
            }
        };
        let value = match bytes {
            FileBytes::Present(bytes) => match super::manifest::decode_summary(&bytes, sid) {
                Ok(value) => value,
                Err(kind) => {
                    find(&summary_path, kind, "invalid archive summary".into());
                    return Ok(None);
                }
            },
            FileBytes::TooLarge => {
                find(
                    &summary_path,
                    "summary_too_large",
                    "summary exceeds 64 KiB".into(),
                );
                return Ok(None);
            }
            FileBytes::Invalid(finding) => {
                find(
                    &summary_path,
                    if finding.kind == "link" {
                        "link"
                    } else {
                        "summary_unreadable"
                    },
                    finding.message,
                );
                return Ok(None);
            }
            FileBytes::Missing => {
                find(&summary_path, "summary_malformed", "summary missing".into());
                return Ok(None);
            }
        };
        let relative = path
            .strip_prefix(self.root)
            .expect("below root")
            .components()
            .map(|c| c.as_os_str().to_str())
            .collect::<Option<Vec<_>>>();
        let Some(relative) = relative else {
            find(path, "summary_malformed", "non-UTF-8 layout path".into());
            return Ok(None);
        };
        let relative = relative.join("/");
        if relative.rsplit_once('/').map(|(layout, _)| layout) != value["layout_path"].as_str() {
            find(
                &summary_path,
                "summary_malformed",
                "summary layout does not match snapshot path".into(),
            );
            return Ok(None);
        }
        let summary = Summary {
            score: None,
            snapshot: Snapshot {
                id: sid.into(),
                kind: if sid.starts_with("c-") {
                    "contest"
                } else {
                    "problem"
                },
                root: self.root.into(),
                path: relative,
                complete,
            },
            value,
        };
        Ok(Some(summary))
    }
}

impl Summary {
    pub(crate) fn problem(&self) -> Option<Problem> {
        if self.snapshot.kind != "problem" {
            return None;
        }
        let identity =
            crate::names::ProblemIdentity::parse(self.value["identity"].as_str()?).ok()?;
        let mut document = toml_edit::DocumentMut::new();
        let mut fields = toml_edit::Table::new();
        for name in [
            "title",
            "url",
            "status",
            "created_at",
            "updated_at",
            "solved_at",
            "archived_at",
        ] {
            if let Some(value) = self.value[name].as_str() {
                fields.insert(name, toml_edit::value(value));
            }
        }
        let mut tags = toml_edit::Array::new();
        for tag in self.value["tags"].as_array()? {
            tags.push(tag.as_str()?);
        }
        fields.insert("tags", toml_edit::value(tags));
        document.insert("problem", toml_edit::Item::Table(fields));
        Some(Problem {
            selected: crate::selection::Problem {
                dir: PathBuf::new(),
                identity,
            },
            document,
        })
    }
    pub(crate) fn contests(&self) -> Vec<Contest> {
        self.value["contests"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|value| {
                let mut document = toml_edit::DocumentMut::new();
                let mut members = toml_edit::ArrayOfTables::new();
                let mut member = toml_edit::Table::new();
                member.insert(
                    "id",
                    toml_edit::value(self.value["identity"].as_str().unwrap_or("")),
                );
                members.push(member);
                document.insert("problem", toml_edit::Item::ArrayOfTables(members));
                Contest {
                    name: value["dir"].as_str().expect("validated contest").into(),
                    document,
                }
            })
            .collect()
    }
    fn query_score(&self, filters: &crate::cli::Filters, zone: &jiff::tz::TimeZone) -> Option<i64> {
        if let Some(problem) = self.problem() {
            return crate::query::problem_score(filters, &problem, &self.contests(), zone);
        }
        let Some(query) = &filters.parsed_query else {
            return Some(0);
        };
        let name = self.value["dir"].as_str().unwrap_or("");
        let identity = self.value["identity"].as_str().unwrap_or("local:");
        let mut item = crate::query::Item::new(&format!("{name} {identity}"));
        item.set("name", [name.to_owned(), identity.to_owned()]);
        item.set(
            "site",
            [identity.split(':').next().unwrap_or("local").to_owned()],
        );
        item.set(
            "tag",
            self.value["tags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned)),
        );
        item.set(
            "archived",
            self.value["archived_at"].as_str().map(str::to_owned),
        );
        query.score(&item, zone)
    }
    fn matches(&self, filters: &crate::cli::Filters, zone: &jiff::tz::TimeZone) -> bool {
        if let Some(problem) = self.problem() {
            return read::matches(filters, &problem, &self.contests(), zone);
        }
        if self.query_score(filters, zone).is_none() {
            return false;
        }
        let mut document = toml_edit::DocumentMut::new();
        let mut tags = toml_edit::Array::new();
        for tag in self.value["tags"].as_array().expect("validated tags") {
            tags.push(tag.as_str().expect("validated tag"));
        }
        document.insert("tags", toml_edit::value(tags));
        if let Some(identity) = self.value["identity"].as_str() {
            document["contest"]["id"] = toml_edit::value(identity);
        }
        read::matches_contest(
            filters,
            &Contest {
                name: self.value["dir"]
                    .as_str()
                    .expect("validated directory")
                    .into(),
                document,
            },
        )
    }
}

pub(crate) fn human(results: &search::Results) -> String {
    let mut output = String::new();
    for summary in &results.snapshots {
        let snapshot = &summary.snapshot;
        let _ = write!(
            output,
            "snapshot\t{}\t{}\t{}\t{}\t",
            snapshot.root.display(),
            snapshot.path,
            snapshot.id,
            if snapshot.complete {
                "complete"
            } else {
                "incomplete"
            }
        );
        if let Some(problem) = summary.problem() {
            output.push_str(&crate::list::problem_row(&problem, &summary.contests()));
        } else {
            let value = &summary.value;
            let tags = value["tags"]
                .as_array()
                .expect("validated tags")
                .iter()
                .map(|tag| tag.as_str().expect("validated tag"))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(
                output,
                "{}\t{}\t{}\tmembers={}",
                value["dir"].as_str().expect("validated directory"),
                value["identity"].as_str().unwrap_or("local"),
                tags,
                value["members"]
            );
        }
    }
    if results.no_roots {
        output.push_str(
            "no archive folders are configured; pass --root <dir> or set archive.roots\n",
        );
    } else if results.snapshots.is_empty() {
        output.push_str("no matches\n");
    }
    for finding in &results.findings {
        let _ = writeln!(
            output,
            "{}: {}: {}",
            crate::human::path(&finding.path),
            crate::human::human(finding.kind),
            crate::human::diagnostic_paths(&finding.message)
        );
    }
    output
}
