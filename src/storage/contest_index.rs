//! Long-lived user contest index. Atomic replacement, no lock: last writer wins.
use crate::contests::{ContestEntry, Phase};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};

const MAX_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Index {
    pub schema: u32,
    pub refreshed_at: Option<String>,
    pub archive_pages_done: BTreeSet<u32>,
    /// A successful empty archive page has been observed. Refresh rechecks page 1.
    #[serde(default)]
    pub archive_complete: bool,
    pub entries: Vec<ContestEntry>,
}
impl Default for Index {
    fn default() -> Self {
        Self {
            schema: 1,
            refreshed_at: None,
            archive_pages_done: BTreeSet::new(),
            archive_complete: false,
            entries: Vec::new(),
        }
    }
}
impl Index {
    pub fn load(path: &Path, site: &str, kind: &str) -> io::Result<Self> {
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(io::Error::other("contest index too large"));
        }
        let value = crate::report::wire::read::read_json(&bytes).map_err(io::Error::other)?;
        let index: Self = serde_json::from_value(value).map_err(io::Error::other)?;
        let mut identities = BTreeSet::new();
        if index.schema != 1
            || index
                .refreshed_at
                .as_ref()
                .is_some_and(|value| !crate::contests::utc_timestamp(value))
            || index.archive_pages_done.contains(&0)
            || index.entries.iter().any(|entry| {
                !entry.validate(site, kind)
                    || entry.score.is_some()
                    || !identities.insert(&entry.identity)
            })
        {
            return Err(io::Error::other("invalid contest index"));
        }
        Ok(index)
    }
    /// `now` is injected so age and future-clock behavior are deterministic.
    pub fn needs_refresh(
        &self,
        now: jiff::Timestamp,
        hours: f64,
        force: bool,
        offline: bool,
    ) -> bool {
        if offline {
            return false;
        }
        if force {
            return true;
        }
        if hours == 0.0 {
            return false;
        }
        self.refreshed_at
            .as_ref()
            .and_then(|value| value.parse::<jiff::Timestamp>().ok())
            .is_none_or(|last| {
                (now.as_millisecond() as f64 - last.as_millisecond() as f64) > hours * 3_600_000.0
            })
    }
    /// Immutable ended entries survive every future refresh, including corrections.
    pub fn merge(&mut self, fresh: Vec<ContestEntry>) -> usize {
        let mut positions: BTreeMap<String, usize> = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, entry)| (entry.identity.clone(), i))
            .collect();
        let mut added = 0;
        for mut entry in fresh {
            entry.score = None;
            if let Some(&i) = positions.get(&entry.identity) {
                if self.entries[i].phase != Phase::Ended {
                    self.entries[i] = entry;
                }
            } else {
                positions.insert(entry.identity.clone(), self.entries.len());
                self.entries.push(entry);
                added += 1;
            }
        }
        added
    }
    pub fn first_archive_page(&self) -> u32 {
        (1..=u32::MAX)
            .find(|page| !self.archive_pages_done.contains(page))
            .unwrap_or(u32::MAX)
    }
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(io::Error::other("contest index too large"));
        }
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("contest index path"))?;
        fs::create_dir_all(parent)?;
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
        let temp = parent.join(format!(".cpf-tmp-{:032x}", u128::from_le_bytes(random)));
        // Open before installing cleanup: a name collision belongs to another writer.
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)?;
        let result = (|| {
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            super::sys::replace(&temp, path)
        })();
        let _ = fs::remove_file(temp);
        result
    }
}

#[cfg(test)]
mod tests;
