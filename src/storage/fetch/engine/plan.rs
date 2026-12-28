use std::collections::BTreeSet;

use super::*;

pub(super) struct Plan {
    pub(super) journal: Journal,
    pub(super) creation: Option<Box<CreationMaterial>>,
}

fn download(pair: &[String; 2], ordinal: usize, fetched_at: &str, txn: &str) -> Item {
    // Inline tool fields carry no table positions from the intent document.
    let mut table = toml_edit::InlineTable::new();
    table.insert("input_sha256", pair[0].as_str().into());
    table.insert("answer_sha256", pair[1].as_str().into());
    table.insert("ordinal", (ordinal as i64).into());
    table.insert("fetched_at", fetched_at.into());
    table.insert("txn", txn.into());
    value(table)
}

fn file(path: &str, hash: &str, side: &str, ordinal: usize, role: &str) -> Table {
    let mut file = Table::new();
    file["path"] = value(path);
    file["sha256"] = value(hash);
    file["side"] = value(side);
    file["ordinal"] = value(ordinal as i64);
    file["role"] = value(role);
    file
}

pub(super) fn build(
    attempt: &Attempt,
    guard: &WorkspaceGuard<'_>,
    parsed: &ParsedProblem,
    hashes: &[[String; 2]],
    out: &mut Outcome,
) -> Result<Option<Plan>> {
    let directory = problem_directory(guard.root(), &attempt.identity)?;
    let path = directory.join("tests.toml");
    let bytes = record_bytes(&path)?;
    require_base(bytes.as_deref(), &attempt.bases.catalog)?;
    let bytes = bytes.unwrap_or_else(|| b"schema = 1\n".to_vec());
    let catalog = catalog(&bytes, &path)?;
    let old = doc(&bytes)?;
    let mut max = old
        .get("fetch")
        .and_then(|f| f.get("max_ordinal"))
        .and_then(Item::as_integer)
        .unwrap_or(0) as usize;
    let downloads: Vec<_> = catalog
        .entries
        .iter()
        .filter_map(|entry| entry.download.as_ref().map(|d| (entry, d)))
        .collect();
    for (_, d) in &downloads {
        max = max.max(usize::from(d.ordinal));
    }
    let n = hashes.len();
    let identical = downloads.iter().all(|(_, d)| {
        hashes
            .get(usize::from(d.ordinal) - 1)
            .is_some_and(|h| h[0] == d.input_sha256 && h[1] == d.answer_sha256)
    }) && (1..=n)
        .all(|k| downloads.iter().any(|(_, d)| usize::from(d.ordinal) == k));
    let zero = n == 0 && !downloads.is_empty();
    if !identical && !zero {
        let mut ordinals = BTreeSet::new();
        let mut recorded = BTreeSet::new();
        let mut upstream = BTreeSet::new();
        for (_, d) in &downloads {
            if !ordinals.insert(d.ordinal) {
                out.findings.push("duplicate_ordinal".into());
            }
            if !recorded.insert((&d.input_sha256, &d.answer_sha256)) {
                out.findings.push("duplicate_recorded".into());
            }
        }
        for (i, h) in hashes.iter().enumerate() {
            if !upstream.insert(h) {
                out.findings.push("duplicate_upstream".into());
            }
            if downloads
                .iter()
                .any(|(_, d)| usize::from(d.ordinal) != i + 1 && d.input_sha256 == h[0])
            {
                let own = downloads
                    .iter()
                    .find(|(_, d)| usize::from(d.ordinal) == i + 1);
                if own.is_none_or(|(_, d)| h[0] != d.input_sha256 || h[1] != d.answer_sha256) {
                    out.findings.push("moved".into());
                }
            }
        }
        if !out.findings.is_empty() {
            out.findings.sort();
            out.findings.dedup();
            return Err(Failure {
                reason: "ambiguous samples".into(),
                conflict: true,
            });
        }
    }
    if zero {
        out.findings.push("zero_samples".into());
        out.warnings.push("zero_samples".into());
    } else if n == 0 {
        out.findings.push("no_samples".into());
        out.warnings.push("no_samples".into());
    }
    let mut occupied = BTreeSet::new();
    match fs::read_dir(directory.join("tests")) {
        Ok(entries) => {
            for entry in entries {
                let name = entry.map_err(|e| e.to_string())?.file_name();
                // Invalid UTF-8 names cannot collide with an ASCII sample stem.
                if let Some(name) = name.to_str() {
                    occupied.insert(collision_key(&format!("tests/{name}")));
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string().into()),
    }
    let mut ids = BTreeSet::new();
    for entry in &catalog.entries {
        ids.insert(collision_key(entry.id.as_str()));
        occupied.insert(collision_key(&entry.input));
        if let Answer::Named(answer) = &entry.answer {
            occupied.insert(collision_key(answer));
        }
    }
    let mut histories = Vec::new();
    let history_dir = super::super::directory(guard.root(), &attempt.name);
    match fs::read_dir(&history_dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|e| e.to_string())?;
                if !entry
                    .path()
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.starts_with("txn-") && s.ends_with(".toml"))
                {
                    continue;
                }
                let Ok(path) = guard.check_path(entry.path()) else {
                    continue;
                };
                match super::super::read_history(&path) {
                    Record::Valid(history)
                        if history.identity == attempt.identity
                            && entry.file_name().to_str()
                                == Some(format!("txn-{}.toml", history.txn).as_str()) =>
                    {
                        for file in &history.files {
                            occupied.insert(collision_key(&file.path));
                        }
                        histories.push(history);
                    }
                    _ => {}
                }
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string().into()),
    }
    let mut journal = DocumentMut::new();
    journal["schema"] = value(1);
    journal["txn"] = value(attempt.area.id().as_str());
    journal["identity"] = value(&attempt.identity);
    journal["create"] = value(attempt.bases.create);
    journal["phase"] = value("files");
    journal["base"] = Item::Table(attempt.bases.table());
    let mut planned = ArrayOfTables::new();
    let mut files = ArrayOfTables::new();
    let mut pairs = ArrayOfTables::new();
    let mut ops = ArrayOfTables::new();
    if !identical && !zero {
        for k in 1..=n.max(max) {
            let entry = downloads.iter().find(|(_, d)| usize::from(d.ordinal) == k);
            let upstream = hashes.get(k - 1);
            let edited = entry.is_some_and(|(e, d)| {
                attempt.bases.entries[e.id.as_str()]
                    != [d.input_sha256.clone(), d.answer_sha256.clone()]
            });
            let same = entry
                .zip(upstream)
                .is_some_and(|((_, d), h)| h[0] == d.input_sha256 && h[1] == d.answer_sha256);
            let outcome = match (entry, upstream) {
                (None, None) => continue,
                (None, Some(_)) if k <= max => "removed_locally",
                (None, Some(_)) => "added",
                (Some(_), None) => "removed_upstream",
                (Some(_), Some(_)) if edited => "kept_edited",
                (Some(_), Some(_)) if same => "unchanged",
                _ => "updated",
            };
            let mut pair = Table::new();
            pair["ordinal"] = value(k as i64);
            pair["outcome"] = value(outcome);
            pairs.push(pair);
            if outcome != "unchanged" && outcome != "added" {
                let test = entry.map_or("", |(e, _)| e.id.as_str());
                out.findings.push(format!("{outcome}:{k}:{test}"));
            }
            if outcome == "removed_upstream" {
                let (entry, d) = entry.expect("removed entry");
                if attempt.disable_removed && entry.enabled {
                    let mut op = Table::new();
                    op["kind"] = value("disable");
                    op["id"] = value(entry.id.as_str());
                    op["expect_download"] = download(
                        &[d.input_sha256.clone(), d.answer_sha256.clone()],
                        k,
                        &d.fetched_at,
                        &d.txn,
                    );
                    ops.push(op);
                }
            }
            if !(matches!(outcome, "added" | "updated") || (edited && upstream.is_some() && !same))
            {
                continue;
            }
            let hashes = upstream.expect("publishing upstream");
            if edited {
                if let Some(stem) = retained(&histories, &catalog, &directory, k, hashes) {
                    kept_warning(out, entry.expect("edited entry").0.id.as_str(), &stem);
                    continue;
                }
            }
            let added = outcome == "added";
            let stem = (if added { 1_u64 } else { 2 }..)
                .map(|revision| {
                    if revision == 1 {
                        format!("sample-{k}")
                    } else {
                        format!("sample-{k}.r{revision}")
                    }
                })
                .find(|stem| {
                    (!added || !ids.contains(&collision_key(stem)))
                        && ["in", "ans"].iter().all(|ext| {
                            !occupied.contains(&collision_key(&format!("tests/{stem}.{ext}")))
                        })
                })
                .expect("unbounded names");
            if added {
                out.findings.push(format!("added:{k}:{stem}"));
            }
            let role = if edited {
                "unregistered-upstream"
            } else {
                "registered"
            };
            let input = format!("tests/{stem}.in");
            let answer = format!("tests/{stem}.ans");
            for (side, name, hash) in [
                ("input", &input, &hashes[0]),
                ("answer", &answer, &hashes[1]),
            ] {
                occupied.insert(collision_key(name));
                let file = file(name, hash, side, k, role);
                planned.push(file.clone());
                files.push(file);
            }
            if edited {
                kept_warning(out, entry.expect("edited entry").0.id.as_str(), &stem);
                continue;
            }
            let mut op = Table::new();
            op["kind"] = value(if added { "add" } else { "replace" });
            op["id"] = value(if added {
                stem.as_str()
            } else {
                entry.expect("updated entry").0.id.as_str()
            });
            op["input"] = value(&input);
            op["answer"] = value(&answer);
            op["download"] = download(hashes, k, &parsed.fetched_at, attempt.area.id().as_str());
            if let Some((entry, d)) = entry {
                op["expect_input"] = value(&entry.input);
                let Answer::Named(answer) = &entry.answer else {
                    unreachable!("download answer")
                };
                op["expect_answer"] = value(answer);
                op["expect_download"] = download(
                    &[d.input_sha256.clone(), d.answer_sha256.clone()],
                    k,
                    &d.fetched_at,
                    &d.txn,
                );
                files.push(file(
                    &entry.input,
                    &d.input_sha256,
                    "input",
                    k,
                    "superseded",
                ));
                files.push(file(answer, &d.answer_sha256, "answer", k, "superseded"));
            }
            ops.push(op);
        }
    }
    let mut new_catalog = Table::new();
    let count = if zero {
        old.get("fetch")
            .and_then(|f| f.get("upstream_samples"))
            .and_then(Item::as_integer)
            .unwrap_or(0)
    } else {
        n as i64
    };
    new_catalog["upstream_samples"] = value(count);
    new_catalog["max_ordinal"] = value(if zero {
        old.get("fetch")
            .and_then(|f| f.get("max_ordinal"))
            .and_then(Item::as_integer)
            .unwrap_or(0)
    } else {
        max.max(n) as i64
    });
    if !ops.is_empty() {
        new_catalog["op"] = Item::ArrayOfTables(ops);
    }
    journal["catalog"] = Item::Table(new_catalog);
    if !planned.is_empty() {
        journal["planned"] = Item::ArrayOfTables(planned);
    }
    let mut metadata = ArrayOfTables::new();
    let problem_bytes = record_bytes(&directory.join("problem.toml"))?;
    require_base(problem_bytes.as_deref(), &attempt.bases.problem)?;
    let problem_doc = problem_bytes
        .as_deref()
        .map(doc)
        .transpose()?
        .unwrap_or_default();
    if !attempt.bases.create {
        if let Some(site) = &parsed.io {
            // io is problem-only and has no overlays: its effective value is
            // exactly the declaration in this checked record snapshot.
            let current = problem_doc.get("config").and_then(|c| c.get("io"));
            let configured = (|| -> std::result::Result<crate::report::FileIo, String> {
                if current.is_some_and(|io| io.as_table_like().is_none()) {
                    return Err("io must be a table".into());
                }
                let side = |key| {
                    current
                        .and_then(|io| io.get(key))
                        .map(|name| {
                            name.as_str()
                                .ok_or_else(|| "io name must be a string".to_owned())
                        })
                        .transpose()
                };
                crate::config::file_io::description(side("input")?, side("output")?)
            })();
            if configured.as_ref().ok() != Some(site) {
                let detail = configured
                    .map(|io| io.description())
                    .unwrap_or_else(|_| format!("invalid declaration {current:?}"));
                out.warnings.push(format!(
                    "file_io_changed:site {}, problem.toml {}; set [config] io in problem.toml",
                    site.description(),
                    detail
                ));
            }
        }
    }
    for (field, new) in [
        ("url", (!parsed.url.is_empty()).then(|| value(&parsed.url))),
        ("group", attempt.companion_group.as_ref().map(value)),
        ("title", parsed.title.as_ref().map(value)),
        ("kind", parsed.kind.as_ref().map(value)),
        ("limits.time_ms", parsed.time_ms.map(value)),
        ("limits.memory_bytes", parsed.memory_bytes.map(value)),
    ] {
        let Some(new) = new else {
            continue;
        };
        let old = metadata_value(&problem_doc, field);
        if old.is_some_and(|old| {
            (old.as_str().is_some() && old.as_str() == new.as_str())
                || (old.as_integer().is_some() && old.as_integer() == new.as_integer())
        }) {
            continue;
        }
        let mut diff = Table::new();
        diff["field"] = value(field);
        if let Some(old) = old {
            diff["old"] = old.clone();
        }
        diff["new"] = new;
        metadata.push(diff);
    }
    if !metadata.is_empty() {
        journal["metadata"] = Item::ArrayOfTables(metadata);
    }
    let mut history = Table::new();
    history["fetched_at"] = value(&parsed.fetched_at);
    history["url"] = value(&parsed.url);
    if let Some(provenance) = &attempt.provenance {
        journal["schema"] = value(2);
        history["provenance"] = Item::Table(provenance.clone());
    }
    if !pairs.is_empty() {
        history["pair"] = Item::ArrayOfTables(pairs);
    }
    if !files.is_empty() {
        history["file"] = Item::ArrayOfTables(files);
    }
    if let Some((asset, bytes)) = parsed.downloaded_asset() {
        let upstream = digest(bytes);
        let (_, current) = attempt.bases.asset.as_ref().expect("downloaded asset base");
        let current = current.as_str();
        // Follow explicit history links: transaction timestamps are not an
        // ordering guarantee, and an edit back to an older source is an edit.
        let asset_histories: Vec<_> = histories
            .iter()
            .filter(|h| h.files.iter().any(|f| f.path == asset.path()))
            .collect();
        let parents: BTreeSet<_> = asset_histories
            .iter()
            .filter_map(|h| h.document.get(asset.previous()).and_then(Item::as_str))
            .collect();
        let tips: Vec<_> = asset_histories
            .iter()
            .filter(|h| !parents.contains(h.txn.as_str()))
            .collect();
        let previous = if tips.len() == 1 {
            Some(*tips[0])
        } else {
            None
        };
        let owned = previous.is_some_and(|h| {
            h.files
                .iter()
                .any(|f| f.path == asset.path() && f.sha256 == current)
        });
        match asset {
            RootAsset::Checker => out.checker = true,
            RootAsset::Attachment => out.attachment = true,
        }
        if current != "missing" && !owned {
            out.warnings.push(asset.kept().into());
        } else if current != upstream {
            if let Some(previous) = previous {
                history[asset.previous()] = value(&previous.txn);
            }
            let mut intent = Table::new();
            intent["base"] = value(current);
            intent["sha256"] = value(&upstream);
            journal[asset.key()] = Item::Table(intent);
            let mut file = Table::new();
            file["path"] = value(asset.path());
            file["sha256"] = value(&upstream);
            file["side"] = value(asset.key());
            file["role"] = value(asset.key());
            if history.get("file").is_none() {
                history["file"] = Item::ArrayOfTables(ArrayOfTables::new());
            }
            history["file"]
                .as_array_of_tables_mut()
                .expect("history files")
                .push(file);
        }
    }
    journal["history"] = Item::Table(history);
    let no_ops = journal["catalog"].get("op").is_none();
    let same_counts = ["upstream_samples", "max_ordinal"].iter().all(|key| {
        old.get("fetch")
            .and_then(|f| f.get(key))
            .and_then(Item::as_integer)
            == journal["catalog"][*key].as_integer()
    });
    if journal.get("planned").is_none()
        && RootAsset::ALL
            .into_iter()
            .all(|a| journal.get(a.key()).is_none())
        && no_ops
        && same_counts
        && journal.get("metadata").is_none()
    {
        return Ok(None);
    }
    let journal_bytes = journal.to_string().into_bytes();
    if journal_bytes.len() > storage::RECORD_SIZE_LIMIT {
        return Err("record_too_large".to_owned().into());
    }
    let journal = match classify_journal(&journal_bytes) {
        Record::Valid(journal) => journal,
        other => return Err(format!("invalid plan: {other:?}").into()),
    };
    let history = journal.history("committed", &[])?;
    if history.document.to_string().len() > storage::RECORD_SIZE_LIMIT {
        return Err("record_too_large".to_owned().into());
    }
    let mut rendered_catalog = doc(&bytes)?;
    apply_catalog(&mut rendered_catalog, &journal)?;
    if storage::render_edited_toml(
        std::str::from_utf8(&bytes).map_err(|e| e.to_string())?,
        &rendered_catalog,
    )
    .len()
        > storage::RECORD_SIZE_LIMIT
    {
        return Err("record_too_large".to_owned().into());
    }
    let creation = if attempt.bases.create {
        Some(Box::new(creation_material(
            guard,
            &attempt.name,
            &journal,
            attempt.config_path.clone(),
            parsed.io.as_ref(),
        )?))
    } else {
        None
    };
    if let (false, Some(bytes)) = (attempt.bases.create, problem_bytes) {
        let mut document = doc(&bytes)?;
        apply_metadata(&mut document, &journal, &mut Vec::new())?;
        if storage::render_edited_toml(
            std::str::from_utf8(&bytes).map_err(|e| e.to_string())?,
            &document,
        )
        .len()
            > storage::RECORD_SIZE_LIMIT
        {
            return Err("record_too_large".to_owned().into());
        }
    }
    Ok(Some(Plan { journal, creation }))
}

fn require_base(bytes: Option<&[u8]>, expected: &str) -> Result<()> {
    if bytes.map_or_else(|| "absent".into(), digest) == expected {
        Ok(())
    } else {
        Err(Failure {
            reason: "base_changed".into(),
            conflict: true,
        })
    }
}

fn kept_warning(out: &mut Outcome, test: &str, stem: &str) {
    let warning = format!("edited_sample_kept:{test}:{stem}");
    out.findings.push(warning.clone());
    out.warnings.push(warning);
}

fn retained(
    histories: &[super::super::History],
    catalog: &Catalog,
    directory: &Path,
    ordinal: usize,
    hashes: &[String; 2],
) -> Option<String> {
    histories.iter().filter_map(|history| {
        let files = history
            .document
            .get("file")
            .and_then(Item::as_array_of_tables);
        let input = files.into_iter().flatten().find(|f| {
            f["role"].as_str() == Some("unregistered-upstream")
                && f["ordinal"].as_integer() == Some(ordinal as i64)
                && f["side"].as_str() == Some("input")
                && f["sha256"].as_str() == Some(hashes[0].as_str())
        })?;
        let input = input["path"].as_str().expect("history path");
        let stem = input.strip_suffix(".in")?;
        let answer = format!("{stem}.ans");
        let retained = files.into_iter().flatten().any(|f| {
            f["path"].as_str() == Some(answer.as_str())
                && f["side"].as_str() == Some("answer")
                && f["role"].as_str() == Some("unregistered-upstream")
                && f["ordinal"].as_integer() == Some(ordinal as i64)
                && f["sha256"].as_str() == Some(hashes[1].as_str())
        }) && !catalog.entries.iter().any(|e| {
            e.input == input
                || e.input == answer
                || matches!(&e.answer, Answer::Named(p) if p.as_str() == input || p.as_str() == answer.as_str())
        }) && file_state(&test_path(directory, input)) == hashes[0]
            && file_state(&test_path(directory, &answer)) == hashes[1];
        if !retained {
            return None;
        }
        Some(stem.strip_prefix("tests/").expect("history test path").to_owned())
    }).min()
}

#[cfg(test)]
mod placeholder_tests {
    use super::*;
    use crate::storage::fetch::placeholder_tests::Directory;

    /// SG-84/85: an absent fetch table differs even with no samples or metadata diff.
    #[test]
    fn first_fetch_always_plans_additions_and_respects_user_reservations() {
        for catalog in [false, true] {
            for count in [0, 3] {
                for reserved in [false, true] {
                    let root = Directory::new();
                    let directory = root.0.join("problems/cses-1");
                    fs::create_dir_all(&directory).unwrap();
                    fs::write(root.0.join("cpforge.toml"), "schema=1\n").unwrap();
                    fs::write(directory.join("problem.toml"), "schema=1\n[problem]\nid='cses:1'\nurl='https://cses.fi/problemset/task/1'\n").unwrap();
                    if catalog {
                        fs::create_dir(directory.join("tests")).unwrap();
                        fs::write(directory.join("tests/custom-1.in"), b"user\r\n").unwrap();
                        fs::write(directory.join("tests.toml"), "schema=1\n[[test]]\nid='custom-1'\ninput='tests/custom-1.in'\norigin='custom'\nenabled=true\n").unwrap();
                    }
                    if reserved {
                        fs::create_dir_all(directory.join("tests")).unwrap();
                        fs::write(directory.join("tests/sample-1.in"), b"reserved").unwrap();
                    }
                    let lock = WorkspaceLock::new(&root.0).unwrap();
                    let attempt =
                        Attempt::prepare(&lock, "cses:1", "2026-11-23T10:15:00Z").unwrap();
                    assert!(!attempt.creates());
                    let guard = lock.acquire("placeholder plan test").unwrap();
                    let parsed = ParsedProblem {
                        io: Some(crate::report::FileIo::default()),
                        identity: "cses:1".into(),
                        url: "https://cses.fi/problemset/task/1".into(),
                        title: None,
                        kind: None,
                        time_ms: None,
                        memory_bytes: None,
                        checker: None,
                        attachment: None,
                        fetched_at: "2026-11-23T10:15:00Z".into(),
                        samples: (0..count).map(|k| [vec![k], vec![k + 1]]).collect(),
                    };
                    let hashes: Vec<_> = parsed
                        .samples
                        .iter()
                        .map(|s| [digest(&s[0]), digest(&s[1])])
                        .collect();
                    let plan = build(
                        &attempt,
                        &guard,
                        &parsed,
                        &hashes,
                        &mut Outcome::new("failed"),
                    )
                    .unwrap()
                    .expect("first fetch commits");
                    let ops = plan.journal.document["catalog"]
                        .get("op")
                        .and_then(Item::as_array_of_tables);
                    assert_eq!(ops.map_or(0, |ops| ops.len()), count as usize);
                    for (i, op) in ops.into_iter().flatten().enumerate() {
                        assert_eq!(op["kind"].as_str(), Some("add"));
                        let expected = format!(
                            "sample-{}{}",
                            i + 1,
                            if reserved && i == 0 { ".r2" } else { "" }
                        );
                        assert_eq!(op["id"].as_str(), Some(expected.as_str()));
                    }
                    if catalog {
                        assert_eq!(
                            fs::read(directory.join("tests/custom-1.in")).unwrap(),
                            b"user\r\n"
                        );
                    }
                    attempt.area.release(&guard).unwrap().remove().unwrap();
                }
            }
        }
    }
}
