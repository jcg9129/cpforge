//! Read-only provenance across all valid history records and an open journal.
use super::{PublishedFile, directory, inspect::classification, read_history, read_journal};
use crate::{
    names::ProblemIdentity,
    storage::{self, Record},
    tests_store::{Answer, Catalog},
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    fs,
    path::{Path, PathBuf},
};

/// Returns downloaded paths so status does not also call them untracked. A
/// registered path always wins over a historical role. Hash mismatches never
/// establish ownership; superseded edits are still reported explicitly.
pub(crate) fn downloads(
    root: &Path,
    problem: &ProblemIdentity,
    catalog: Option<&Catalog>,
    registered: &BTreeSet<PathBuf>,
    diagnostics: &mut Vec<String>,
) -> BTreeSet<PathBuf> {
    let mut owned = BTreeSet::new();
    if matches!(problem, ProblemIdentity::Local(_)) {
        return owned;
    }
    let dir = directory(root, problem.name());
    let dir = match storage::checked_path(root, &dir, false) {
        Ok(dir) => dir,
        Err(e) => {
            diagnostics.push(format!("fetch history unreadable: {e}"));
            return owned;
        }
    };
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries.collect::<Vec<_>>(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            diagnostics.push(format!("fetch history unreadable: {e}"));
            return owned;
        }
    };
    let mut files: Vec<(String, PublishedFile)> = Vec::new();
    let asset = super::asset::RootAsset::for_identity(&problem.to_string());
    let mut asset_parents = BTreeSet::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                diagnostics.push(format!("fetch history unreadable: {e}"));
                continue;
            }
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            diagnostics.push("unexpected non-Unicode fetch entry".into());
            continue;
        };
        if name == "status.toml" {
            continue;
        }
        let path = match storage::checked_path(root, &entry.path(), false) {
            Ok(path) => path,
            Err(e) => {
                diagnostics.push(format!("fetch record unreadable: {e}"));
                continue;
            }
        };
        let history = if name == "journal.toml" {
            match read_journal(&path) {
                Record::Valid(journal) => journal.history("committed", &[]).ok(),
                _ => None, // The incomplete reader supplies the journal diagnostic.
            }
        } else if name.starts_with("txn-") && name.ends_with(".toml") {
            match read_history(&path) {
                Record::Valid(history) if name == format!("txn-{}.toml", history.txn) => {
                    Some(history)
                }
                other => {
                    diagnostics.push(format!("fetch {name}: {}", classification(&other)));
                    None
                }
            }
        } else {
            diagnostics.push(format!("unexpected fetch entry: {name}"));
            None
        };
        if let Some(history) = history {
            if history.identity != problem.to_string() {
                diagnostics.push(format!("fetch {name}: identity mismatch"));
                continue;
            }
            if let Some(parent) = history
                .document
                .get(asset.map_or("checker_previous_txn", |a| a.previous()))
                .and_then(toml_edit::Item::as_str)
            {
                asset_parents.insert(parent.to_owned());
            }
            for file in history.files {
                files.push((history.txn.clone(), file));
            }
        }
    }
    // Select precedence only among records matching the current bytes. The
    // transaction id is a string tie-breaker, independent of enumeration order.
    let rank = |role: &str| match role {
        "superseded" => 4,
        "registered" => 3,
        "unregistered-upstream" => 2,
        _ => 1,
    };
    let mut selected = BTreeMap::<String, (u8, String, String)>::new();
    let problem_dir = match crate::workspace::layout::problem(root, problem) {
        Ok(dir) => dir,
        Err(e) => {
            diagnostics.push(e.to_string());
            return owned;
        }
    };
    let mut hashes = BTreeMap::new();
    let mut paths: BTreeSet<_> = files.iter().map(|(_, file)| file.path.clone()).collect();
    if let Some(catalog) = catalog {
        for entry in &catalog.entries {
            if entry.download.is_some() {
                paths.insert(entry.input.clone());
                if let Answer::Named(answer) = &entry.answer {
                    paths.insert(answer.clone());
                }
            }
        }
    }
    for path in paths {
        if let Entry::Vacant(slot) = hashes.entry(path) {
            let hash = crate::workspace_files::relative(slot.key())
                .ok()
                .and_then(|p| storage::checked_path(root, &problem_dir.join(p), false).ok())
                .and_then(|path| crate::tests_store::open_regular(&path).ok())
                .and_then(|mut file| {
                    let mut hash = Sha256::new();
                    use std::io::Read;
                    let mut buffer = [0; 64 * 1024];
                    loop {
                        let n = file.read(&mut buffer).ok()?;
                        if n == 0 {
                            break;
                        }
                        hash.update(&buffer[..n]);
                    }
                    Some(format!("{:x}", hash.finalize()))
                });
            slot.insert(hash);
        }
    }
    let asset_tips: Vec<_> = files
        .iter()
        .filter(|(txn, f)| {
            asset.is_some_and(|a| f.path == a.path()) && !asset_parents.contains(txn)
        })
        .collect();
    if let [(_, downloaded)] = asset_tips.as_slice() {
        if hashes
            .get(asset.expect("asset tip").path())
            .and_then(Option::as_ref)
            != Some(&downloaded.sha256)
        {
            let asset = asset.expect("asset tip");
            diagnostics.push(format!(
                "downloaded {} edited or missing: {}",
                asset.key(),
                asset.path()
            ));
        }
    }
    for (txn, file) in files {
        if hashes.get(&file.path).and_then(Option::as_ref) != Some(&file.sha256) {
            if file.role == "superseded" && hashes.get(&file.path).is_some_and(Option::is_some) {
                diagnostics.push(format!("superseded edited: {} (txn {txn})", file.path));
            }
            continue;
        }
        let candidate = (rank(&file.role), txn, file.role);
        match selected.entry(file.path) {
            Entry::Vacant(slot) => {
                slot.insert(candidate);
            }
            Entry::Occupied(mut slot) if candidate > *slot.get() => {
                slot.insert(candidate);
            }
            Entry::Occupied(_) => {}
        }
    }
    let mut counts = BTreeMap::<String, (usize, String)>::new();
    for (path, (_, txn, role)) in selected {
        if crate::workspace_files::relative(&path).is_ok_and(|p| registered.contains(&p)) {
            let entry = counts.entry("registered".into()).or_default();
            entry.0 += 1;
            if txn > entry.1 {
                entry.1 = txn;
            }
            continue;
        }
        if let Ok(relative) = crate::workspace_files::relative(&path) {
            owned.insert(relative);
        }
        diagnostics.push(format!("downloaded {role}: {path} (txn {txn})"));
        let entry = counts.entry(role).or_default();
        entry.0 += 1;
        if txn > entry.1 {
            entry.1 = txn;
        }
    }
    for (role, (count, txn)) in counts {
        diagnostics.push(format!("downloads {role}: {count} files; latest txn {txn}"));
    }
    if let Some(catalog) = catalog {
        for entry in &catalog.entries {
            if let Some(download) = &entry.download {
                let edited = hashes.get(&entry.input).and_then(Option::as_ref)
                    != Some(&download.input_sha256)
                    || match &entry.answer {
                        Answer::Named(answer) => {
                            hashes.get(answer).and_then(Option::as_ref)
                                != Some(&download.answer_sha256)
                        }
                        Answer::Absent => true,
                    };
                if edited {
                    diagnostics.push(format!("downloaded sample edited: {}", entry.id));
                }
            }
        }
    }
    diagnostics.sort();
    diagnostics.dedup();
    owned
}
