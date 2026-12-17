use super::*;

/// Applying fsck visits every journal. Ordinary lock recovery must not call this.
pub(crate) fn recover(guard: &WorkspaceGuard<'_>, warning: &mut storage::RecoveryIncomplete) {
    let parent = guard.root().join(".cpforge").join("fetch");
    for path in storage::recovery::entries(guard, &parent, warning) {
        let Some(name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|s| Identifier::new(s).ok())
        else {
            continue;
        };
        if let Err(error) = reconcile(guard, &name) {
            warning.push(path, io::Error::other(error.reason));
        }
    }
}

/// Decisions never read scratch or delete a sample, including wrong-hash names.
pub(crate) fn reconcile(guard: &WorkspaceGuard<'_>, name: &Identifier) -> Result<()> {
    let path =
        guard.check_path(super::super::directory(guard.root(), name).join("journal.toml"))?;
    let journal = match super::super::read_journal(&path) {
        Record::Missing => return Ok(()),
        Record::Valid(journal) => journal,
        other => {
            return Err(
                format!("journal {}", super::super::inspect::classification(&other)).into(),
            );
        }
    };
    super::super::binding(&journal.identity, name)?;
    let history_path =
        guard.check_path(path.with_file_name(format!("txn-{}.toml", journal.txn)))?;
    let marker = super::super::inspect::marker(guard.root(), name, &journal);
    match super::super::read_history(&history_path) {
        Record::Valid(history)
            if history.txn == journal.txn && history.identity == journal.identity =>
        {
            if history.outcome != "committed" && marker == Some(true) {
                return Err("fetch_inconsistent".to_owned().into());
            }
            let mut out = Outcome::new(if history.outcome == "committed" {
                "committed"
            } else {
                "rolled_back"
            });
            finish_decided(guard, name, &journal, true, &mut out);
            return if path.exists() {
                Err("journal_pending".to_owned().into())
            } else {
                Ok(())
            };
        }
        Record::Missing => {}
        other => {
            return Err(format!(
                "history_blocked:{}",
                super::super::inspect::classification(&other)
            )
            .into());
        }
    }
    let committed =
        marker.ok_or_else(|| Failure::from("fetch_incomplete:undetermined".to_owned()))?;
    let present = journal.present(&crate::workspace::layout::by_key(
        guard.root(),
        "problems",
        name.as_str(),
    )?);
    let mut out = Outcome::new("committed");
    let committed = committed
        || (!journal.create
            && present.len() == journal.planned.len()
            && bases_match(guard, name, &journal)
            && commit_catalog(guard, name, &journal, true, &mut out).is_ok());
    if committed {
        if metadata(guard, name, &journal, true, &mut out) {
            settle(guard, name, &journal, &[], true, true, &mut out);
        } else {
            status(
                guard,
                name,
                journal.document["history"]["fetched_at"]
                    .as_str()
                    .expect("time"),
                Some(&journal.txn),
                true,
                &mut out,
            );
        }
    } else {
        out.outcome = "rolled_back".into();
        settle(
            guard,
            name,
            &journal,
            if journal.create { &[] } else { &present },
            true,
            false,
            &mut out,
        );
    }
    if path.exists() {
        return Err(format!("fetch_incomplete:{}", out.findings.join(",")).into());
    }
    if out.warnings.is_empty() {
        Ok(())
    } else {
        Err(out.warnings.join("; ").into())
    }
}

fn bases_match(guard: &WorkspaceGuard<'_>, name: &Identifier, journal: &Journal) -> bool {
    let Ok(mut current) = Bases::read(guard, name, &journal.identity) else {
        return false;
    };
    let base = &journal.document["base"];
    if base["catalog"].as_str() == Some("absent") && current.catalog == digest(b"schema = 1\n") {
        current.catalog = "absent".into();
    }
    let mut entries = BTreeMap::new();
    for entry in base
        .get("entry")
        .and_then(Item::as_array_of_tables)
        .into_iter()
        .flatten()
    {
        entries.insert(
            entry["id"].as_str().expect("id").to_owned(),
            [
                entry["input"].as_str().expect("hash").to_owned(),
                entry["answer"].as_str().expect("hash").to_owned(),
            ],
        );
    }
    !current.create
        && current.problem == base["problem"].as_str().expect("base")
        && current.catalog == base["catalog"].as_str().expect("base")
        && current.entries == entries
}
