//! Replayable step-8 edit. Disk state, rather than attempt success, admits members.
use crate::{
    names::{self, ContestIdentity, ProblemIdentity, Resolution},
    sites::{Member, ParsedContest},
    storage::{self, Published, Record, WorkspaceGuard, WorkspaceLock},
};
use std::{cell::RefCell, collections::BTreeMap, ffi::OsStr, fs};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

#[derive(Debug, Default)]
pub(super) struct Membership {
    pub error: Option<String>,
    pub findings: Vec<String>,
    pub warnings: Vec<String>,
}
impl Membership {
    fn publication(&mut self, published: Published) {
        if let storage::Durability::Uncertain(error) = published.durability {
            self.warnings.push(error.to_string());
        }
        if let storage::Cleanup::Pending(path) = published.cleanup {
            self.warnings
                .push(format!("cleanup pending: {}", path.display()));
        }
    }
}

pub(super) fn edit(
    lock: &WorkspaceLock,
    contest: &ParsedContest,
    selected: &[&Member],
) -> Membership {
    let mut out = Membership::default();
    if let Err(error) = apply(lock, contest, selected, &mut out) {
        out.error = Some(error);
    }
    out
}

fn check(
    doc: &DocumentMut,
    identity: &ContestIdentity,
    root: &std::path::Path,
) -> Result<(), String> {
    let dir = crate::workspace::layout::by_key(root, "contests", identity.directory().as_str())
        .map_err(|e| e.to_string())?;
    crate::add::check_contest(doc, root, &dir)?;
    if doc
        .get("contest")
        .and_then(|t| t.get("id"))
        .and_then(Item::as_str)
        != Some(identity.to_string().as_str())
    {
        return Err("IdentityMismatch".into());
    }
    Ok(())
}

fn committed(guard: &WorkspaceGuard<'_>, member: &Member) -> Result<bool, String> {
    let remote = &member.problem.identity;
    let identity = ProblemIdentity::parse(&remote.to_string()).map_err(|e| e.to_string())?;
    let (resolution, _, _) =
        crate::selection::inspect_problem_for(guard.root(), remote.directory(), Some(&identity))
            .map_err(|e| e.to_string())?;
    if resolution != Resolution::Exists {
        return Ok(false);
    }
    let path = crate::workspace::layout::problem(guard.root(), &identity)
        .map_err(|e| e.to_string())?
        .join("problem.toml");
    Ok(matches!(storage::read_user_record(&path, 1, |doc| {
        crate::workspace_files::check_problem(doc)?;
        crate::selection::problem_identity(doc)
    }), Record::Valid(id) if id == remote.to_string()))
}

fn apply(
    lock: &WorkspaceLock,
    contest: &ParsedContest,
    selected: &[&Member],
    out: &mut Membership,
) -> Result<(), String> {
    let identity = ContestIdentity::parse(&contest.identity).map_err(|e| e.to_string())?;
    let guard = lock
        .acquire("fetch membership")
        .map_err(|e| e.to_string())?;
    let parsed = ProblemIdentity::parse(&contest.identity).map_err(|e| e.to_string())?;
    crate::workspace::layout::check_key(guard.root(), "contests", &parsed)
        .map_err(|e| e.to_string())?;
    let mut admitted = Vec::new();
    for member in selected {
        if committed(&guard, member)? {
            admitted.push(*member);
        }
    }
    let target =
        crate::workspace::layout::by_key(guard.root(), "contests", identity.directory().as_str())
            .map_err(|e| e.to_string())?;
    let contests = guard
        .create_dir_all(target.parent().expect("contest parent"))
        .map_err(|e| e.to_string())?;
    let component =
        crate::names::Identifier::from_os_str(target.file_name().expect("contest name"))
            .map_err(|e| e.to_string())?;
    let name = &component;
    for entry in fs::read_dir(&contests).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if names::collides_with_native(name.as_str(), &entry.file_name())
            && entry.file_name() != OsStr::new(name.as_str())
        {
            return Err("contest name collision".into());
        }
    }
    let directory = guard
        .create_dir_all(contests.join(name.as_str()))
        .map_err(|e| e.to_string())?;
    let path = guard
        .check_path(directory.join("contest.toml"))
        .map_err(|e| e.to_string())?;
    let record = storage::read_user_record(&path, 1, |doc| check(doc, &identity, guard.root()));
    if matches!(record, Record::Missing) {
        let mut doc = DocumentMut::new();
        doc["schema"] = value(1);
        doc["contest"] = Item::Table(Table::new());
        doc["contest"]["id"] = value(&contest.identity);
        doc["contest"]["url"] = value(&contest.url);
        if let Some(title) = &contest.title {
            doc["contest"]["title"] = value(title);
        }
        match storage::publish_file_noclobber(&guard, &path, doc.to_string().as_bytes()) {
            Ok(published) => {
                out.publication(published);
                storage::crash::point("fetch.contest_created");
            }
            Err(error) if matches!(error.kind, storage::ErrorKind::Exists { .. }) => {
                if let storage::Cleanup::Pending(path) = error.cleanup {
                    out.warnings
                        .push(format!("cleanup pending: {}", path.display()));
                }
            }
            Err(error) => return Err(error.to_string()),
        }
    } else {
        crate::selection::record_result(record)?;
    }
    let findings = RefCell::new(Vec::new());
    let published = storage::edit_toml_replay(
        &guard,
        &path,
        |doc| check(doc, &identity, guard.root()),
        |doc| {
            // Replay replaces findings from the earlier baseline.
            let mut notes = findings.borrow_mut();
            notes.clear();
            insert(doc, contest, &admitted, &mut notes)?;
            check(doc, &identity, guard.root())
        },
    )
    .map_err(|e| e.to_string())?;
    out.findings = findings.into_inner();
    out.publication(published);
    storage::crash::point("fetch.membership_edited");
    Ok(())
}

fn insert(
    doc: &mut DocumentMut,
    contest: &ParsedContest,
    admitted: &[&Member],
    findings: &mut Vec<String>,
) -> Result<(), String> {
    doc["contest"]["url"] = value(&contest.url);
    if let Some(title) = &contest.title {
        doc["contest"]["title"] = value(title);
    }
    let mut records: Vec<Table> = doc
        .get("problem")
        .and_then(Item::as_array_of_tables)
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let ranks: BTreeMap<_, _> = contest
        .members
        .iter()
        .enumerate()
        .map(|(index, member)| (member.problem.identity.to_string(), index))
        .collect();
    let rank = |id: &str| ranks.get(id).copied();
    for member in admitted {
        let id = member.problem.identity.to_string();
        if let Some(record) = records
            .iter()
            .find(|r| r["id"].as_str() == Some(id.as_str()))
        {
            if record.get("label").and_then(Item::as_str) != Some(member.label.as_str()) {
                findings.push(format!("label_changed:{id}:{}", member.label));
            }
            continue;
        }
        let mut record = Table::new();
        record.decor_mut().set_prefix("\n");
        record["id"] = value(&id);
        if records
            .iter()
            .any(|r| r.get("label").and_then(Item::as_str) == Some(member.label.as_str()))
        {
            findings.push(format!("label_conflict:{id}:{}", member.label));
        } else {
            record["label"] = value(&member.label);
        }
        let order = rank(&id).expect("enumerated member");
        let at = records
            .iter()
            .position(|r| {
                rank(r["id"].as_str().expect("checked member")).is_some_and(|n| n > order)
            })
            .unwrap_or(records.len());
        records.insert(at, record);
    }
    if !records.is_empty() {
        let mut entries = ArrayOfTables::new();
        for record in records {
            entries.push(record);
        }
        doc["problem"] = Item::ArrayOfTables(entries);
        // Parsed positions otherwise serialize an inserted record after older
        // records, regardless of its position in the array. Reindex nested
        // tables too so user override tables remain beneath their member.
        positions(doc.as_table_mut(), &mut 0);
    }
    Ok(())
}

fn positions(table: &mut Table, next: &mut usize) {
    table.set_position(*next);
    *next += 1;
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(child) => positions(child, next),
            Item::ArrayOfTables(entries) => {
                for child in entries.iter_mut() {
                    positions(child, next);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod placeholder_tests {
    use super::*;
    use crate::storage::fetch::placeholder_tests::Directory;

    /// SG-87: admission reads the published directory, without a successful attempt.
    #[test]
    fn a_placeholder_is_committed_now() {
        let root = Directory::new();
        fs::write(root.0.join("cpforge.toml"), "schema=1\n").unwrap();
        let config = root.0.join("user.toml");
        fs::write(&config, "schema=1\n").unwrap();
        let lock = WorkspaceLock::new(&root.0).unwrap();
        let crate::sites::Resolved::Problem(problem) =
            crate::sites::resolve("https://cses.fi/510/task/A").unwrap()
        else {
            panic!()
        };
        let member = Member {
            title: None,
            label: "A".into(),
            problem,
        };
        assert!(!committed(&lock.acquire("inspect").unwrap(), &member).unwrap());
        assert_eq!(
            crate::storage::fetch::placeholder::create(
                &lock,
                &member.problem.identity.to_string(),
                &member.problem.url,
                Some(config)
            )
            .state,
            crate::fetch::PlaceholderState::Created
        );
        assert!(committed(&lock.acquire("inspect").unwrap(), &member).unwrap());
    }
}
