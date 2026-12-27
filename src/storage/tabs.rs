//! Workspace work tabs. Mutations are prepared in memory and published once under
//! the caller's workspace guard; target resolution never changes the record.
use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use toml_edit::{ArrayOfTables, DocumentMut, Table, value};

use super::{Published, RecordBytes, WorkspaceGuard};
use crate::{error::Error, names::ProblemIdentity, selection};

pub const PATH: &str = ".cpforge/tabs.toml";
pub const LIMIT: usize = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Problem,
    Contest,
}
impl Kind {
    pub const fn token(self) -> &'static str {
        match self {
            Self::Problem => "problem",
            Self::Contest => "contest",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    pub reference: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tabs {
    entries: Vec<Entry>,
    current: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Problem(selection::Problem),
    Contest { name: String, members: Vec<String> },
    Missing,
}

fn usage(message: impl Into<String>) -> Error {
    crate::cli::usage_error(clap::error::ErrorKind::InvalidValue, message).into()
}

impl Tabs {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
    /// A one-based position, matching the CLI and wire format.
    pub fn current(&self) -> Option<usize> {
        self.current
    }
    pub fn entry(&self, n: usize) -> Result<&Entry, Error> {
        n.checked_sub(1)
            .and_then(|index| self.entries.get(index))
            .ok_or_else(|| usage(format!("unknown tab {n}; use cpf tabs")))
    }
    /// Returns the one-based position and whether a new tab was inserted.
    pub fn add(&mut self, entry: Entry) -> Result<(usize, bool), Error> {
        validate_entry(&entry).map_err(usage)?;
        if let Some(index) = self.entries.iter().position(|old| old == &entry) {
            return Ok((index + 1, false));
        }
        if self.entries.len() == LIMIT {
            return Err(usage("the tab limit is 9"));
        }
        self.entries.push(entry);
        let n = self.entries.len();
        if self.current.is_none() {
            self.current = Some(n);
        }
        Ok((n, true))
    }
    pub fn remove(&mut self, n: usize) -> Result<Entry, Error> {
        self.entry(n)?;
        let removed = self.entries.remove(n - 1);
        self.current = match self.current {
            _ if self.entries.is_empty() => None,
            Some(current) if current > n => Some(current - 1),
            Some(current) if current == n => Some(n.min(self.entries.len())),
            other => other,
        };
        Ok(removed)
    }
    pub fn move_tab(&mut self, n: usize, m: usize) -> Result<(), Error> {
        self.entry(n)?;
        self.entry(m)?;
        let current = self.current.map(|i| self.entries[i - 1].clone());
        let entry = self.entries.remove(n - 1);
        self.entries.insert(m - 1, entry);
        self.current = current.and_then(|entry| {
            self.entries
                .iter()
                .position(|candidate| candidate == &entry)
                .map(|i| i + 1)
        });
        Ok(())
    }
    pub fn set_current(&mut self, n: usize) -> Result<(), Error> {
        self.entry(n)?;
        self.current = Some(n);
        Ok(())
    }
}

fn validate_entry(entry: &Entry) -> Result<(), String> {
    match entry.kind {
        Kind::Problem => {
            let id = ProblemIdentity::parse(&entry.reference).map_err(|e| e.to_string())?;
            if id.to_string() != entry.reference {
                return Err("problem ref must be a canonical identity".into());
            }
        }
        Kind::Contest => {
            crate::names::Identifier::new(entry.reference.as_str()).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn decode(bytes: &[u8]) -> Result<Tabs, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let doc = text.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    match doc.get("version").and_then(|v| v.as_integer()) {
        Some(1) => {}
        Some(version) => return Err(format!("unknown version {version}; supported version is 1")),
        None => return Err("version must be the integer 1".into()),
    }
    let mut entries = Vec::new();
    let mut seen = BTreeSet::new();
    if let Some(tabs) = doc.get("tab") {
        for tab in tabs
            .as_array_of_tables()
            .ok_or("tab must be an array of tables")?
        {
            let kind = match tab.get("kind").and_then(|v| v.as_str()) {
                Some("problem") => Kind::Problem,
                Some("contest") => Kind::Contest,
                _ => return Err("tab kind must be problem or contest".into()),
            };
            let reference = tab
                .get("ref")
                .and_then(|v| v.as_str())
                .ok_or("tab ref must be a string")?
                .to_owned();
            let entry = Entry { kind, reference };
            validate_entry(&entry)?;
            if !seen.insert((entry.kind, entry.reference.clone())) {
                return Err("duplicate tab".into());
            }
            entries.push(entry);
        }
    }
    if entries.len() > LIMIT {
        return Err("the tab limit is 9".into());
    }
    let current = doc
        .get("current")
        .map(|v| {
            v.as_integer()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| n > 0 && n <= entries.len())
                .ok_or_else(|| "current must name an existing tab (1-based)".to_owned())
        })
        .transpose()?;
    Ok(Tabs { entries, current })
}

pub fn load(root: &Path) -> Result<Tabs, Error> {
    let path = root.join(PATH);
    let result = match super::read_record_bytes(&path) {
        RecordBytes::Missing => return Ok(Tabs::default()),
        RecordBytes::Present(bytes) => decode(&bytes),
        RecordBytes::Unreadable(error) => Err(format!("unreadable: {error}")),
        RecordBytes::TooLarge => Err("record exceeds size limit".into()),
    };
    result.map_err(|reason| Error::Workspace(format!("{}: {reason}", path.display())))
}

pub fn save(guard: &WorkspaceGuard<'_>, tabs: &Tabs) -> Result<Published, Error> {
    guard.check_path(PATH)?;
    guard.create_dir_all(".cpforge")?;
    let mut doc = DocumentMut::new();
    doc["version"] = value(1);
    if let Some(current) = tabs.current {
        doc["current"] = value(current as i64);
    }
    if !tabs.entries.is_empty() {
        let mut array = ArrayOfTables::new();
        for entry in &tabs.entries {
            let mut table = Table::new();
            table["kind"] = value(entry.kind.token());
            table["ref"] = value(&entry.reference);
            array.push(table);
        }
        doc["tab"] = toml_edit::Item::ArrayOfTables(array);
    }
    Ok(super::atomic_replace(
        guard,
        PATH,
        doc.to_string().as_bytes(),
        || Ok(()),
    )?)
}

/// Resolve stored identities only. Removed, archived or invalid targets stay in
/// the record and cannot make an unrelated tab unusable.
pub fn resolve(root: &Path, entry: &Entry) -> Target {
    match entry.kind {
        Kind::Problem => selection::lookup(root, &entry.reference)
            .map(Target::Problem)
            .unwrap_or(Target::Missing),
        Kind::Contest => selection::read_contest(root, &entry.reference)
            .map(|doc| Target::Contest {
                name: entry.reference.clone(),
                members: doc
                    .get("problem")
                    .and_then(|v| v.as_array_of_tables())
                    .into_iter()
                    .flatten()
                    .filter_map(|tab| tab.get("id")?.as_str().map(str::to_owned))
                    .collect(),
            })
            .unwrap_or(Target::Missing),
    }
}

#[cfg(test)]
mod tests;
