//! Workspace locations are independent of durable problem and contest keys.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::names::{Identifier, ProblemIdentity};
use crate::storage::{self, StorageError};

thread_local! {
    static SNAPSHOT: RefCell<(usize, BTreeMap<PathBuf, Layout>)> = const { RefCell::new((0, BTreeMap::new())) };
}

/// One immutable layout snapshot per command thread, including nested lookup
/// and storage operations. Worker entry points establish their own scope.
#[derive(Debug)]
pub(crate) struct Scope(std::marker::PhantomData<std::rc::Rc<()>>);
impl Scope {
    pub(crate) fn enter() -> Self {
        SNAPSHOT.with(|state| state.borrow_mut().0 += 1);
        Self(std::marker::PhantomData)
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        SNAPSHOT.with(|state| {
            let mut state = state.borrow_mut();
            state.0 -= 1;
            if state.0 == 0 {
                state.1.clear();
            }
        });
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Layout {
    #[default]
    Flat,
    Site,
}

impl Layout {
    /// Read the tool-owned layout independently of user configuration.
    /// Workspaces without the record retain their flat locations.
    pub(crate) fn read(root: &Path) -> Result<Self, StorageError> {
        if let Some(layout) = SNAPSHOT.with(|state| state.borrow().1.get(root).copied()) {
            return Ok(layout);
        }
        let layout = Self::read_uncached(root)?;
        SNAPSHOT.with(|state| {
            let mut state = state.borrow_mut();
            if state.0 != 0 {
                state.1.insert(root.to_path_buf(), layout);
            }
        });
        Ok(layout)
    }

    fn read_uncached(root: &Path) -> Result<Self, StorageError> {
        let path = storage::checked_path(root, &Path::new(".cpforge").join("layout.toml"), false)?;
        let invalid = |reason: String| {
            StorageError::io(&path, io::Error::new(io::ErrorKind::InvalidData, reason))
        };
        match storage::read_tool_record(&path, 1, |document| {
            if document
                .iter()
                .any(|(key, _)| !matches!(key, "schema" | "layout"))
            {
                return Err("unknown layout record key");
            }
            match document.get("layout").and_then(toml_edit::Item::as_str) {
                Some("flat") => Ok(Self::Flat),
                Some("site") => Ok(Self::Site),
                _ => Err(r#"layout must be "flat" or "site""#),
            }
        }) {
            storage::Record::Missing => Ok(Self::Flat),
            storage::Record::Valid(layout) => Ok(layout),
            storage::Record::Unreadable(error) => Err(StorageError::io(&path, error)),
            storage::Record::Malformed(error) => Err(invalid(error.to_string())),
            storage::Record::TooNew { schema, supported } => Err(invalid(format!(
                "too_new: schema {schema}, supported {supported}"
            ))),
        }
    }

    fn remember(self, root: &Path) {
        SNAPSHOT.with(|state| {
            let mut state = state.borrow_mut();
            if state.0 != 0 {
                state.1.insert(root.to_path_buf(), self);
            }
        });
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::Site => "site",
        }
    }

    pub(crate) fn write(
        self,
        guard: &storage::WorkspaceGuard<'_>,
    ) -> Result<storage::Published, StorageError> {
        let path = guard.check_path(Path::new(".cpforge").join("layout.toml"))?;
        let bytes = format!("schema = 1\nlayout = \"{}\"\n", self.as_str());
        let published = storage::atomic_replace(guard, path, bytes.as_bytes(), || Ok(()))?;
        self.remember(guard.root());
        Ok(published)
    }
}

/// Human workspace-relative paths use portable separators on every platform.
pub(crate) fn display_relative(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn group(name: &str) -> bool {
    matches!(
        name,
        "local"
            | "atcoder"
            | "cses"
            | "codeforces"
            | "kattis"
            | "yukicoder"
            | "dmoj"
            | "timus"
            | "librarychecker"
            | "projecteuler"
            | "qoj"
            | "ucup"
            | "uoj"
            | "usaco"
            | "aoj"
            | "loj"
            | "luogu"
            | "szkopul"
            | "boj"
            | "spoj"
            | "eolymp"
            | "ojuz"
    )
}

/// Interpret a bare remote key as readers have always done. Explicit local
/// references retain their identity even if their name resembles a remote key.
pub(crate) fn key_identity(key: &str) -> Result<ProblemIdentity, String> {
    for site in [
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
        if let Some(native) = key.strip_prefix(site).and_then(|s| s.strip_prefix('-')) {
            if let Ok(identity) = ProblemIdentity::parse(&format!("{site}:{native}")) {
                return Ok(identity);
            }
        }
    }
    Identifier::new(key)
        .map(ProblemIdentity::local)
        .map_err(|e| e.to_string())
}

fn location(root: &Path, tree: &str, layout: Layout, identity: &ProblemIdentity) -> PathBuf {
    let parent = root.join(tree);
    match (layout, identity) {
        (Layout::Flat, _) => parent.join(identity.name().as_str()),
        (Layout::Site, ProblemIdentity::Local(name)) => parent.join("local").join(name.as_str()),
        (Layout::Site, ProblemIdentity::Remote(remote)) => {
            parent.join(remote.site().as_str()).join(remote.native())
        }
    }
}

pub(crate) fn problem_dir(root: &Path, layout: Layout, identity: &ProblemIdentity) -> PathBuf {
    location(root, "problems", layout, identity)
}

/// Contests use the same grouping; local contests are represented by their
/// local key and remote contests by their validated identity.
pub(crate) fn contest_dir(root: &Path, layout: Layout, identity: &ProblemIdentity) -> PathBuf {
    location(root, "contests", layout, identity)
}

/// Invert a path relative to `problems/`. Flat paths alone cannot distinguish
/// local names resembling remote keys; metadata supplies the final binding.
pub(crate) fn problem_at(layout: Layout, relative: &Path) -> Option<ProblemIdentity> {
    let parts = relative.components().collect::<Vec<_>>();
    if parts.iter().any(|p| !matches!(p, Component::Normal(_))) {
        return None;
    }
    match (layout, parts.as_slice()) {
        (Layout::Flat, [name]) => key_identity(name.as_os_str().to_str()?).ok(),
        (Layout::Site, [site, native]) => {
            let site = site.as_os_str().to_str()?;
            if !group(site) {
                return None;
            }
            ProblemIdentity::parse(&format!("{site}:{}", native.as_os_str().to_str()?)).ok()
        }
        _ => None,
    }
}

/// Check the spelling and type of a structural group before reading or
/// creating it. Collision keys belong to the group's parent directory.
pub(crate) fn check_group(root: &Path, target: &Path) -> Result<(), StorageError> {
    let parent = target.parent().expect("mapped location parent");
    let tree = parent.parent().expect("mapped tree");
    if !matches!(
        tree.file_name().and_then(|n| n.to_str()),
        Some("problems" | "contests")
    ) || tree.parent() != Some(root)
    {
        return Ok(());
    }
    storage::checked_path(root, tree, false)?;
    let group = parent
        .file_name()
        .and_then(|n| n.to_str())
        .expect("mapped group");
    let listing = match fs::read_dir(tree) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(StorageError::io(tree, e)),
    };
    let mut matches = Vec::new();
    for entry in listing {
        let entry = entry.map_err(|e| StorageError::io(tree, e))?;
        if crate::names::collides_with_native(group, &entry.file_name()) {
            matches.push(entry.file_name());
        }
    }
    if matches.len() > 1 || matches.first().is_some_and(|name| name != group) {
        return Err(StorageError::io(
            parent,
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("group spelling collision: {matches:?}"),
            ),
        ));
    }
    storage::checked_path(root, parent, false)?;
    match fs::symlink_metadata(parent) {
        Ok(m) if !m.is_dir() => Err(StorageError::io(
            parent,
            io::Error::new(
                io::ErrorKind::NotADirectory,
                "group must be a real directory",
            ),
        )),
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(StorageError::io(parent, e)),
        _ => Ok(()),
    }
}

pub(crate) fn contest(root: &Path, identity: &ProblemIdentity) -> Result<PathBuf, StorageError> {
    let dir = contest_dir(root, Layout::read(root)?, identity);
    check_group(root, &dir)?;
    Ok(dir)
}

pub(crate) fn problem(root: &Path, identity: &ProblemIdentity) -> Result<PathBuf, StorageError> {
    let dir = problem_dir(root, Layout::read(root)?, identity);
    check_group(root, &dir)?;
    Ok(dir)
}

pub(crate) fn by_key(root: &Path, tree: &str, key: &str) -> Result<PathBuf, StorageError> {
    let identity = key_identity(key).map_err(|e| {
        StorageError::io(
            root.join(tree),
            io::Error::new(io::ErrorKind::InvalidData, e),
        )
    })?;
    match tree {
        "problems" => problem(root, &identity),
        "contests" => contest(root, &identity),
        _ => unreachable!("workspace location tree"),
    }
}

pub(crate) fn bound(root: &Path, layout: Layout, dir: &Path, identity: &ProblemIdentity) -> bool {
    problem_dir(root, layout, identity) == dir
}

/// Validate a prospective local name without narrowing the durable Identifier
/// grammar: existing flat names remain readable in either layout.
pub(crate) fn validate_local(root: &Path, identity: &ProblemIdentity) -> Result<(), String> {
    if Layout::read(root).map_err(|e| e.to_string())? == Layout::Site
        && let ProblemIdentity::Local(name) = identity
        && name.as_str().len() > 60
    {
        return Err("invalid local name: site layout allows at most 60 bytes".into());
    }
    Ok(())
}

/// Reserve durable keys across local and remote identities. Inspect each
/// possible location with the same native spelling rules as ordinary lookup.
pub(crate) fn check_key(
    root: &Path,
    tree: &str,
    identity: &ProblemIdentity,
) -> Result<(), StorageError> {
    let layout = Layout::read(root)?;
    if layout == Layout::Flat {
        return Ok(());
    }
    let local = ProblemIdentity::local(identity.name().clone());
    let mut candidates = vec![local];
    if let Ok(remote @ ProblemIdentity::Remote(_)) =
        key_identity(&crate::names::collision_key(identity.name().as_str()))
    {
        // Case-sensitive natives (AOJ `ITP1_2_A`, Luogu `CF1A`, …) fold to a
        // lowercase spelling of the same identity: that is this identity's
        // own location, not another identity sharing its key.
        if !remote
            .to_string()
            .eq_ignore_ascii_case(&identity.to_string())
        {
            candidates.push(remote);
        }
    }
    let target = location(root, tree, layout, identity);
    for candidate in candidates {
        let path = location(root, tree, layout, &candidate);
        // Ordinary target validation owns its classification, including a
        // target that appeared while fetch was downloading or staging.
        if path == target {
            continue;
        }
        check_group(root, &path)?;
        let parent = path.parent().expect("mapped parent");
        storage::checked_path(root, parent, false)?;
        let listing = match fs::read_dir(parent) {
            Ok(listing) => listing,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(StorageError::io(parent, e)),
        };
        let component = path
            .file_name()
            .and_then(|n| n.to_str())
            .expect("mapped name");
        for entry in listing {
            let entry = entry.map_err(|e| StorageError::io(parent, e))?;
            if !crate::names::collides_with_native(component, &entry.file_name()) {
                continue;
            }
            let other = if matches!(candidate, ProblemIdentity::Local(_)) {
                Identifier::from_os_str(&entry.file_name())
                    .map(ProblemIdentity::local)
                    .unwrap_or_else(|_| candidate.clone())
            } else {
                candidate.clone()
            };
            return Err(StorageError::io(
                entry.path(),
                io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!(
                        "workspace key collision (IdentityMismatch): {identity} and {other} share key {}",
                        identity.name()
                    ),
                ),
            ));
        }
    }
    Ok(())
}

/// Add and restore preflight also refuse a valid, different owner at the
/// target. Fetch retains its ordinary target validation and conflict paths.
pub(crate) fn check_creation_key(
    root: &Path,
    tree: &str,
    identity: &ProblemIdentity,
) -> Result<(), StorageError> {
    check_key(root, tree, identity)?;
    let path = location(root, tree, Layout::read(root)?, identity);
    // Ordinary lookup owns link/type and invalid-record diagnostics. In
    // particular, add may commit its problem before refusing a linked contest.
    if storage::checked_path(root, &path, false).is_err()
        || !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir() && !storage::is_link(&m))
    {
        return Ok(());
    }
    let record = storage::read_user_record(
        path.join(if tree == "problems" {
            "problem.toml"
        } else {
            "contest.toml"
        }),
        1,
        |doc| {
            if tree == "problems" {
                crate::selection::problem_identity(doc)
                    .and_then(|id| ProblemIdentity::parse(&id).map_err(|e| e.to_string()))
            } else if let Some(id) = doc
                .get("contest")
                .and_then(|c| c.get("id"))
                .and_then(toml_edit::Item::as_str)
            {
                ProblemIdentity::parse(id).map_err(|e| e.to_string())
            } else {
                Identifier::from_os_str(path.file_name().expect("mapped name"))
                    .map(ProblemIdentity::local)
                    .map_err(|e| e.to_string())
            }
        },
    );
    if let storage::Record::Valid(other) = record
        && other != *identity
        && other.name() == identity.name()
    {
        return Err(StorageError::io(
            &path,
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "workspace key collision (IdentityMismatch): {identity} and {other} share key {}",
                    identity.name()
                ),
            ),
        ));
    }
    Ok(())
}

/// A partial inventory keeps enumeration failures at their own paths.
#[derive(Debug, Default)]
pub(crate) struct Entries {
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) findings: Vec<(PathBuf, StorageError)>,
}

/// Enumerate parents, leaving stray groups in the result for callers to report.
/// Links and non-directories are never descended into.
pub(crate) fn entries(root: &Path, tree: &str, layout: Layout) -> Entries {
    fn children(
        root: &Path,
        parent: &Path,
        findings: &mut Vec<(PathBuf, StorageError)>,
    ) -> Vec<PathBuf> {
        if let Err(error) = storage::checked_path(root, parent, false) {
            findings.push((parent.to_owned(), error));
            return Vec::new();
        }
        let listing = match fs::read_dir(parent) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
            Err(e) => {
                findings.push((parent.to_owned(), StorageError::io(parent, e)));
                return Vec::new();
            }
        };
        let mut paths = Vec::new();
        for entry in listing {
            match entry {
                Ok(entry) => paths.push(entry.path()),
                Err(e) => findings.push((parent.to_owned(), StorageError::io(parent, e))),
            }
        }
        paths
    }
    let parent = root.join(tree);
    let mut result = Entries::default();
    let paths = children(root, &parent, &mut result.findings);
    let mut keys = BTreeMap::<String, usize>::new();
    for path in &paths {
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            *keys.entry(crate::names::collision_key(name)).or_default() += 1;
        }
    }
    for path in paths {
        if layout == Layout::Site
            && path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| keys.get(&crate::names::collision_key(s)) == Some(&1))
            && path.file_name().and_then(|s| s.to_str()).is_some_and(group)
        {
            match storage::checked_path(root, &path, false) {
                Err(error) => result.findings.push((path, error)),
                Ok(_) => match fs::symlink_metadata(&path) {
                    Ok(metadata) if metadata.is_dir() && !storage::is_link(&metadata) => {
                        result
                            .paths
                            .extend(children(root, &path, &mut result.findings));
                    }
                    Ok(_) => {
                        let error = StorageError::io(
                            &path,
                            io::Error::new(
                                io::ErrorKind::NotADirectory,
                                "group must be a real directory",
                            ),
                        );
                        result.findings.push((path, error));
                    }
                    Err(error) => {
                        let error = StorageError::io(&path, error);
                        result.findings.push((path, error));
                    }
                },
            }
        } else {
            result.paths.push(path);
        }
    }
    result.paths.sort();
    result
}

#[cfg(test)]
mod tests;
