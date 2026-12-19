//! Pair decisions through synthetic statement bodies and the real dispatcher.
use super::*;
use std::collections::BTreeMap;
use toml_edit::value;

const URL: &str = "https://cses.fi/problemset/task/1";
const PROBLEM: &str = "problems/cses-1";
const CATALOG: &str = "problems/cses-1/tests.toml";
const RECORD: &str = "problems/cses-1/problem.toml";
const HISTORY: &str = ".cpforge/fetch/cses-1";
const ORIGINAL: [(&str, &str); 2] = [("one", "ONE"), ("two", "TWO")];
const CHANGED: [(&str, &str); 2] = [("new one", "NEW ONE"), ("new two", "NEW TWO")];

fn page(pairs: &[(&str, &str)], title: &str, seconds: u32) -> Vec<u8> {
    let mut html = format!(
        "<h1>{title}</h1><ul class='task-constraints'><li>Time limit: {seconds} s</li><li>Memory limit: 1024 MB</li></ul><div class='md'>"
    );
    for (k, (input, answer)) in pairs.iter().enumerate() {
        html.push_str(&format!(
            "<h4>Example {}</h4><p>Input:</p><pre>{input}</pre><p>Output:</p><pre>{answer}</pre>",
            k + 1
        ));
    }
    html.push_str("</div>");
    html.into_bytes()
}

async fn fetch_page(
    root: &Directory,
    pairs: &[(&str, &str)],
    title: &str,
    seconds: u32,
    disable_removed: bool,
) -> fetch::ProblemOutcome {
    let Resolved::Problem(reference) = sites::resolve(URL).unwrap() else {
        panic!("problem reference");
    };
    let replay = Replay::new(vec![Exchange {
        method: reqwest::Method::GET,
        request_body: Vec::new(),
        request_language: None,
        url: URL.into(),
        conditional: false,
        status: 200,
        headers: HeaderMap::new(),
        body: page(pairs, title, seconds),
    }]);
    let mut http = client(root, Transport::replay(replay.clone()).unwrap());
    // Each invocation opens its lock and cache anew, including after a restart.
    let lock = WorkspaceLock::new(&root.0).unwrap();
    let cancel = CancelToken::new();
    let out = fetch::problem_with_options(
        &lock,
        &mut http,
        &reference,
        Language::English,
        TIME,
        &cancel,
        fetch::Options {
            disable_removed,
            config_path: None,
        },
    )
    .await;
    assert!(out.failure.is_none(), "{out:?}");
    assert!(out.cache_warnings.is_empty(), "{out:?}");
    assert!(out.http_warnings.is_empty(), "{out:?}");
    assert!(
        out.storage.warnings.iter().all(|w| {
            matches!(w.as_str(), "zero_samples" | "no_samples")
                || w.starts_with("edited_sample_kept:")
        }),
        "{out:?}"
    );
    replay.assert_finished(http.dispatcher.wire_requests());
    clean(root);
    out
}
async fn refetch(root: &Directory, pairs: &[(&str, &str)]) -> fetch::ProblemOutcome {
    fetch_page(root, pairs, "Problem", 2, false).await
}
async fn seeded(pairs: &[(&str, &str)], disabled: bool) -> Directory {
    let root = Directory::new();
    let out = refetch(&root, pairs).await;
    assert_eq!(out.storage.outcome, "committed", "{out:?}");
    history(&root, &out);
    edit_catalog(&root, |doc| {
        for entry in doc["test"].as_array_of_tables_mut().unwrap().iter_mut() {
            entry["enabled"] = value(!disabled);
            entry["user_key"] = value(42);
        }
    });
    root
}
fn edit_catalog(root: &Directory, edit: impl FnOnce(&mut DocumentMut)) {
    let mut doc = document(root, CATALOG);
    edit(&mut doc);
    write(root, CATALOG, doc.to_string());
}
fn input(root: &Directory, name: &str) -> Vec<u8> {
    fs::read(path(root, &format!("{PROBLEM}/tests/{name}"))).unwrap()
}
fn history(root: &Directory, out: &fetch::ProblemOutcome) -> DocumentMut {
    let txn = out.storage.txn.as_ref().expect("transaction");
    let relative = format!("{HISTORY}/txn-{txn}.toml");
    assert!(matches!(
        crate::storage::fetch::read_history(&path(root, &relative)),
        Record::Valid(_)
    ));
    let history = document(root, &relative);
    assert_eq!(history["outcome"].as_str(), Some("committed"));
    assert_eq!(history["identity"].as_str(), Some("cses:1"));
    for file in history
        .get("file")
        .and_then(Item::as_array_of_tables)
        .into_iter()
        .flatten()
    {
        // Superseded hashes are the recorded download hashes, even if edited later.
        if file["role"].as_str() != Some("superseded") {
            let bytes = fs::read(path(
                root,
                &format!("{PROBLEM}/{}", file["path"].as_str().unwrap()),
            ))
            .unwrap();
            assert_eq!(
                file["sha256"].as_str().unwrap(),
                format!("{:x}", Sha256::digest(bytes))
            );
        }
    }
    history
}
fn pair(history: &DocumentMut, ordinal: i64, outcome: &str) {
    assert!(
        history["pair"]
            .as_array_of_tables()
            .unwrap()
            .iter()
            .any(|p| {
                p["ordinal"].as_integer() == Some(ordinal) && p["outcome"].as_str() == Some(outcome)
            }),
        "{history}"
    );
}
fn files(history: &DocumentMut, role: &str) -> Vec<String> {
    history
        .get("file")
        .and_then(Item::as_array_of_tables)
        .into_iter()
        .flatten()
        .filter(|f| f["role"].as_str() == Some(role))
        .map(|f| f["path"].as_str().unwrap().to_owned())
        .collect()
}
fn snapshot(root: &Directory, relative: &str) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(directory: PathBuf, result: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                visit(entry.path(), result);
            } else {
                result.insert(entry.path(), fs::read(entry.path()).unwrap());
            }
        }
    }
    let mut result = BTreeMap::new();
    visit(path(root, relative), &mut result);
    result
}
fn records(root: &Directory) -> BTreeMap<PathBuf, Vec<u8>> {
    snapshot(root, HISTORY)
        .into_iter()
        .filter(|(p, _)| p.file_name().unwrap().to_str().unwrap().starts_with("txn-"))
        .collect()
}
fn entry(root: &Directory, ordinal: usize) -> toml_edit::Table {
    document(root, CATALOG)["test"]
        .as_array_of_tables()
        .unwrap()
        .get(ordinal - 1)
        .unwrap()
        .clone()
}

fn register(root: &Directory, stem: &str, id: &str) {
    let lock = WorkspaceLock::new(&root.0).unwrap();
    let guard = lock.acquire("register retained pair").unwrap();
    let store = tests_store::TestStore::new(path(root, PROBLEM));
    store
        .register(
            &guard,
            &tests_store::RegisterRequest {
                current_dir: root.0.clone(),
                input: path(root, &format!("{PROBLEM}/tests/{stem}.in")),
                answer: Some(path(root, &format!("{PROBLEM}/tests/{stem}.ans"))),
                no_answer: false,
                id: Some(id.into()),
            },
        )
        .unwrap();
}

#[test]
fn identical_upstream_writes_only_status_even_when_edited_or_disabled() {
    run_test(move || async move {
        for disabled in [false, true] {
            let root = seeded(&ORIGINAL, disabled).await;
            write(
                &root,
                &format!("{PROBLEM}/tests/sample-1.in"),
                b"editor save",
            );
            let before = snapshot(&root, PROBLEM);
            let histories = records(&root);
            let out = refetch(&root, &ORIGINAL).await;
            assert_eq!(out.storage.outcome, "unchanged", "{out:?}");
            assert!(out.storage.txn.is_none());
            assert_eq!(snapshot(&root, PROBLEM), before);
            assert_eq!(records(&root), histories);
        }
    });
}

#[test]
fn added_ordinal_publishes_and_registers_a_whole_pair() {
    run_test(move || async move {
        for disabled in [false, true] {
            let root = seeded(&ORIGINAL[..1], disabled).await;
            let out = refetch(&root, &ORIGINAL).await;
            let h = history(&root, &out);
            pair(&h, 1, "unchanged");
            pair(&h, 2, "added");
            assert_eq!(
                files(&h, "registered"),
                ["tests/sample-2.in", "tests/sample-2.ans"]
            );
            assert_eq!(entry(&root, 1)["enabled"].as_bool(), Some(!disabled));
            assert_eq!(entry(&root, 2)["enabled"].as_bool(), Some(true));
        }
    });
}

#[test]
fn unchanged_ordinal_in_a_changed_set_keeps_its_entry_and_files() {
    run_test(move || async move {
        for disabled in [false, true] {
            let root = seeded(&ORIGINAL, disabled).await;
            let before = entry(&root, 1).to_string();
            let out = refetch(&root, &[ORIGINAL[0], CHANGED[1]]).await;
            pair(&history(&root, &out), 1, "unchanged");
            assert_eq!(entry(&root, 1).to_string(), before);
            assert_eq!(input(&root, "sample-1.in"), b"one\n");
            assert_eq!(input(&root, "sample-1.ans"), b"ONE\n");
        }
    });
}

#[test]
fn unedited_upstream_change_registers_revision_and_supersedes_old_pair() {
    run_test(move || async move {
        for disabled in [false, true] {
            let root = seeded(&ORIGINAL[..1], disabled).await;
            let out = refetch(&root, &CHANGED[..1]).await;
            let h = history(&root, &out);
            pair(&h, 1, "updated");
            assert_eq!(
                files(&h, "registered"),
                ["tests/sample-1.r2.in", "tests/sample-1.r2.ans"]
            );
            assert_eq!(
                files(&h, "superseded"),
                ["tests/sample-1.in", "tests/sample-1.ans"]
            );
            let e = entry(&root, 1);
            assert_eq!(e["id"].as_str(), Some("sample-1"));
            assert_eq!(e["enabled"].as_bool(), Some(!disabled));
            assert_eq!(e["user_key"].as_integer(), Some(42));
            assert_eq!(e["input"].as_str(), Some("tests/sample-1.r2.in"));
            assert_eq!(input(&root, "sample-1.in"), b"one\n");
            assert_eq!(input(&root, "sample-1.ans"), b"ONE\n");
        }
    });
}

async fn edited_change(side: &str, deleted: bool, directory: bool) {
    for disabled in [false, true] {
        let root = seeded(&ORIGINAL, disabled).await;
        let relative = format!("{PROBLEM}/tests/sample-1.{side}");
        if deleted || directory {
            fs::remove_file(path(&root, &relative)).unwrap();
            if directory {
                fs::create_dir(path(&root, &relative)).unwrap();
            }
        } else {
            write(&root, &relative, b"user bytes");
        }
        let before = entry(&root, 1).to_string();
        let out = refetch(&root, &CHANGED).await;
        let h = history(&root, &out);
        pair(&h, 1, "kept_edited");
        assert_eq!(entry(&root, 1).to_string(), before);
        assert_eq!(
            files(&h, "unregistered-upstream"),
            ["tests/sample-1.r2.in", "tests/sample-1.r2.ans"]
        );
        assert!(
            out.storage
                .warnings
                .iter()
                .any(|w| w == "edited_sample_kept:sample-1:sample-1.r2")
        );
        if deleted {
            assert!(!path(&root, &relative).exists());
        } else if directory {
            assert!(path(&root, &relative).is_dir());
        } else {
            assert_eq!(fs::read(path(&root, &relative)).unwrap(), b"user bytes");
        }
        // Replaying the same upstream revision retains the original candidate.
        let before = snapshot(&root, PROBLEM);
        let histories = records(&root);
        for _ in 0..2 {
            let repeated = refetch(&root, &CHANGED).await;
            assert_eq!(repeated.storage.outcome, "unchanged", "{repeated:?}");
            assert_eq!(snapshot(&root, PROBLEM), before);
            assert_eq!(records(&root), histories);
            assert!(
                repeated
                    .storage
                    .warnings
                    .iter()
                    .any(|w| w == "edited_sample_kept:sample-1:sample-1.r2")
            );
        }
    }
}
#[test]
fn input_only_edit_keeps_pair_and_publishes_unregistered_upstream() {
    run_test(move || async move {
        edited_change("in", false, false).await;
    });
}
#[test]
fn answer_only_edit_keeps_pair_and_publishes_unregistered_upstream() {
    run_test(move || async move {
        edited_change("ans", false, false).await;
    });
}
#[test]
fn deleted_input_keeps_pair_and_publishes_unregistered_upstream() {
    run_test(move || async move {
        edited_change("in", true, false).await;
    });
}
#[test]
fn deleted_answer_keeps_pair_and_publishes_unregistered_upstream() {
    run_test(move || async move {
        edited_change("ans", true, false).await;
    });
}
#[test]
fn input_replaced_by_directory_keeps_pair_and_publishes_unregistered_upstream() {
    run_test(move || async move {
        edited_change("in", false, true).await;
    });
}

#[test]
fn edited_entry_with_recorded_upstream_is_kept_without_a_candidate() {
    run_test(move || async move {
        for disabled in [false, true] {
            let root = seeded(&ORIGINAL, disabled).await;
            write(
                &root,
                &format!("{PROBLEM}/tests/sample-1.ans"),
                b"user answer",
            );
            let before = entry(&root, 1).to_string();
            let out = refetch(&root, &[ORIGINAL[0], CHANGED[1]]).await;
            let h = history(&root, &out);
            pair(&h, 1, "kept_edited");
            assert!(files(&h, "unregistered-upstream").is_empty());
            assert_eq!(entry(&root, 1).to_string(), before);
            assert_eq!(input(&root, "sample-1.ans"), b"user answer");
        }
    });
}

#[test]
fn removed_upstream_keeps_files_and_optionally_disables_the_entry() {
    run_test(move || async move {
        for disabled in [false, true] {
            for disable_removed in [false, true] {
                let root = seeded(&ORIGINAL, disabled).await;
                let tests = snapshot(&root, &format!("{PROBLEM}/tests"));
                let out = fetch_page(&root, &ORIGINAL[..1], "Problem", 2, disable_removed).await;
                pair(&history(&root, &out), 2, "removed_upstream");
                assert_eq!(
                    entry(&root, 2)["enabled"].as_bool(),
                    Some(!(disabled || disable_removed))
                );
                assert_eq!(snapshot(&root, &format!("{PROBLEM}/tests")), tests);
                assert_eq!(
                    document(&root, CATALOG)["fetch"]["max_ordinal"].as_integer(),
                    Some(2)
                );
                // A repeated removal is still reported when no write is needed.
                let repeated =
                    fetch_page(&root, &ORIGINAL[..1], "Problem", 2, disable_removed).await;
                assert_eq!(repeated.storage.outcome, "unchanged", "{repeated:?}");
                assert!(
                    repeated
                        .storage
                        .findings
                        .iter()
                        .any(|f| f == "removed_upstream:2:sample-2")
                );
            }
        }
    });
}

#[test]
fn zero_samples_preserve_counts_entries_and_files_with_either_policy() {
    run_test(move || async move {
        for disable_removed in [false, true] {
            let root = seeded(&ORIGINAL, false).await;
            let before = snapshot(&root, PROBLEM);
            let histories = records(&root);
            let out = fetch_page(&root, &[], "Problem", 2, disable_removed).await;
            assert_eq!(out.storage.outcome, "unchanged", "{out:?}");
            assert!(out.storage.warnings.iter().any(|w| w == "zero_samples"));
            assert_eq!(snapshot(&root, PROBLEM), before);
            assert_eq!(records(&root), histories);
        }
    });
}

#[test]
fn zero_samples_with_metadata_diff_preserve_a_hand_lowered_counter() {
    run_test(move || async move {
        let root = seeded(&ORIGINAL, false).await;
        edit_catalog(&root, |d| {
            d["fetch"]["max_ordinal"] = value(0);
        });
        let entries = document(&root, CATALOG)["test"].to_string();
        let tests = snapshot(&root, &format!("{PROBLEM}/tests"));
        let out = fetch_page(&root, &[], "New title", 3, true).await;
        let h = history(&root, &out);
        assert!(h.get("file").is_none());
        assert!(h.get("pair").is_none());
        let catalog = document(&root, CATALOG);
        assert_eq!(catalog["fetch"]["upstream_samples"].as_integer(), Some(2));
        assert_eq!(catalog["fetch"]["max_ordinal"].as_integer(), Some(0));
        assert_eq!(catalog["test"].to_string(), entries);
        assert_eq!(snapshot(&root, &format!("{PROBLEM}/tests")), tests);
        assert_eq!(
            document(&root, RECORD)["problem"]["title"].as_str(),
            Some("New title")
        );
    });
}

#[test]
fn removed_locally_is_never_readded_after_shrink_and_regrowth() {
    run_test(move || async move {
        for disabled in [false, true] {
            let three = [ORIGINAL[0], ORIGINAL[1], ("three", "THREE")];
            let root = seeded(&three, disabled).await;
            edit_catalog(&root, |d| {
                d["test"].as_array_of_tables_mut().unwrap().remove(2);
            });
            for count in [2, 3, 2, 1, 3] {
                let out = refetch(&root, &three[..count]).await;
                let h = history(&root, &out);
                if count == 3 {
                    pair(&h, 3, "removed_locally");
                }
                // With two upstream pairs the remaining entries are identical:
                // §5.8.5 skips the entire outcome table in that case.
                if count == 2 {
                    assert!(h.get("pair").is_none());
                }
                assert!(
                    !h.get("pair")
                        .and_then(Item::as_array_of_tables)
                        .into_iter()
                        .flatten()
                        .any(|p| p["ordinal"].as_integer() == Some(3)
                            && p["outcome"].as_str() != Some("removed_locally"))
                );
                let catalog = document(&root, CATALOG);
                assert_eq!(catalog["fetch"]["max_ordinal"].as_integer(), Some(3));
                assert_eq!(
                    catalog["fetch"]["upstream_samples"].as_integer(),
                    Some(count as i64)
                );
                assert_eq!(catalog["test"].as_array_of_tables().unwrap().len(), 2);
            }
        }
    });
}

#[test]
fn absent_ordinal_without_an_entry_has_no_pair_outcome() {
    run_test(move || async move {
        for disabled in [false, true] {
            let three = [ORIGINAL[0], ORIGINAL[1], ("three", "THREE")];
            let root = seeded(&three, disabled).await;
            edit_catalog(&root, |d| {
                d["test"].as_array_of_tables_mut().unwrap().remove(2);
            });
            let tests = snapshot(&root, &format!("{PROBLEM}/tests"));
            let out = refetch(&root, &ORIGINAL).await;
            let h = history(&root, &out);
            // Every remaining entry matches upstream, so identical-upstream
            // processing emits no outcomes at all (§5.8.5).
            assert!(h.get("pair").is_none());
            assert!(h.get("file").is_none());
            assert_eq!(snapshot(&root, &format!("{PROBLEM}/tests")), tests);

            // Also exercise the no-entry/absent row when the outcome table
            // does run: only the two still-registered ordinals get outcomes.
            let out = refetch(&root, &[ORIGINAL[0], CHANGED[1]]).await;
            let h = history(&root, &out);
            pair(&h, 1, "unchanged");
            pair(&h, 2, "updated");
            assert_eq!(h["pair"].as_array_of_tables().unwrap().len(), 2);
            assert_eq!(input(&root, "sample-3.in"), b"three\n");
            assert_eq!(input(&root, "sample-3.ans"), b"THREE\n");
        }
    });
}

#[test]
fn disabled_entry_matches_on_regrowth_and_raises_hand_lowered_maximum() {
    run_test(move || async move {
        let root = seeded(&ORIGINAL, true).await;
        edit_catalog(&root, |d| {
            d["fetch"]["max_ordinal"] = value(0);
        });
        let shrunk = refetch(&root, &ORIGINAL[..1]).await;
        pair(&history(&root, &shrunk), 2, "removed_upstream");
        assert_eq!(
            document(&root, CATALOG)["fetch"]["max_ordinal"].as_integer(),
            Some(2)
        );
        let regrown = refetch(&root, &CHANGED).await;
        pair(&history(&root, &regrown), 2, "updated");
        assert_eq!(entry(&root, 2)["enabled"].as_bool(), Some(false));
    });
}

async fn ambiguous(kind: &str) {
    for disabled in [false, true] {
        let root = seeded(&ORIGINAL, disabled).await;
        let mut upstream = CHANGED.to_vec();
        match kind {
            "duplicate_ordinal" => edit_catalog(&root, |d| {
                d["test"]
                    .as_array_of_tables_mut()
                    .unwrap()
                    .get_mut(1)
                    .unwrap()["download"]["ordinal"] = value(1);
            }),
            "duplicate_recorded" => edit_catalog(&root, |d| {
                let entries = d["test"].as_array_of_tables_mut().unwrap();
                let original = entries.get(0).unwrap()["download"].clone();
                for key in ["input_sha256", "answer_sha256"] {
                    entries.get_mut(1).unwrap()["download"][key] = original[key].clone();
                }
            }),
            "duplicate_upstream" => upstream[1] = upstream[0],
            "swap" => upstream = vec![ORIGINAL[1], ORIGINAL[0]],
            "insertion" => upstream = vec![CHANGED[0], ORIGINAL[0], ORIGINAL[1]],
            _ => unreachable!(),
        }
        let before = snapshot(&root, PROBLEM);
        let histories = records(&root);
        let out = fetch_page(&root, &upstream, "Metadata must stay", 9, false).await;
        assert_eq!(out.storage.outcome, "conflict", "{out:?}");
        assert!(out.storage.txn.is_none());
        let reason = if matches!(kind, "swap" | "insertion") {
            "moved"
        } else {
            kind
        };
        assert!(out.storage.findings.iter().any(|f| f == reason), "{out:?}");
        assert_eq!(snapshot(&root, PROBLEM), before);
        assert_eq!(records(&root), histories);
    }
}
#[test]
fn duplicate_ordinals_conflict_without_changes() {
    run_test(move || async move {
        ambiguous("duplicate_ordinal").await;
    });
}
#[test]
fn duplicate_recorded_pairs_conflict_without_changes() {
    run_test(move || async move {
        ambiguous("duplicate_recorded").await;
    });
}
#[test]
fn duplicate_upstream_pairs_conflict_without_changes() {
    run_test(move || async move {
        ambiguous("duplicate_upstream").await;
    });
}
#[test]
fn permutation_conflicts_without_changes() {
    run_test(move || async move {
        ambiguous("swap").await;
    });
}
#[test]
fn insertion_at_front_conflicts_without_changes() {
    run_test(move || async move {
        ambiguous("insertion").await;
    });
}

#[test]
fn identical_duplicate_pairs_skip_ambiguity_checks() {
    run_test(move || async move {
        let root = seeded(&ORIGINAL, false).await;
        edit_catalog(&root, |d| {
            let entries = d["test"].as_array_of_tables_mut().unwrap();
            let original = entries.get(0).unwrap()["download"].clone();
            for key in ["input_sha256", "answer_sha256"] {
                entries.get_mut(1).unwrap()["download"][key] = original[key].clone();
            }
        });
        let before = snapshot(&root, PROBLEM);
        let out = refetch(&root, &[ORIGINAL[0], ORIGINAL[0]]).await;
        assert_eq!(out.storage.outcome, "unchanged", "{out:?}");
        assert_eq!(snapshot(&root, PROBLEM), before);
    });
}

#[test]
fn metadata_limits_change_without_touching_override_or_user_fields() {
    run_test(move || async move {
        let root = seeded(&ORIGINAL, false).await;
        let mut doc = document(&root, RECORD);
        let mut tags = toml_edit::Array::new();
        tags.push("mine");
        doc["problem"]["tags"] = value(tags);
        doc["user"]["keep"] = value(42);
        write(&root, RECORD, doc.to_string());
        let contest = b"schema=1\n[[problem]]\nid='cses:1'\nlabel='A'\nlimits={time_ms=7000}\n";
        write(&root, "contests/practice/contest.toml", contest);
        let out = fetch_page(&root, &ORIGINAL, "New title", 3, false).await;
        let h = history(&root, &out);
        assert!(h.get("file").is_none());
        assert!(h.get("pair").is_none());
        let doc = document(&root, RECORD);
        assert_eq!(doc["problem"]["limits"]["time_ms"].as_integer(), Some(3000));
        assert_eq!(
            fs::read(path(&root, "contests/practice/contest.toml")).unwrap(),
            contest
        );
        assert_eq!(
            doc["problem"]["tags"]
                .as_array()
                .unwrap()
                .get(0)
                .unwrap()
                .as_str(),
            Some("mine")
        );
        assert_eq!(doc["user"]["keep"].as_integer(), Some(42));
    });
}

#[test]
fn registered_edited_or_missing_candidate_is_not_already_retained() {
    run_test(move || async move {
        for action in ["registered", "edited", "missing"] {
            let root = seeded(&ORIGINAL[..1], false).await;
            write(
                &root,
                &format!("{PROBLEM}/tests/sample-1.in"),
                b"user input",
            );
            let first = refetch(&root, &CHANGED[..1]).await;
            pair(&history(&root, &first), 1, "kept_edited");
            match action {
                "registered" => register(&root, "sample-1.r2", "retained"),
                "edited" => write(
                    &root,
                    &format!("{PROBLEM}/tests/sample-1.r2.ans"),
                    b"user candidate",
                ),
                "missing" => {
                    for ext in ["in", "ans"] {
                        fs::remove_file(path(&root, &format!("{PROBLEM}/tests/sample-1.r2.{ext}")))
                            .unwrap();
                    }
                }
                _ => unreachable!(),
            }
            let before = records(&root);
            let out = refetch(&root, &CHANGED[..1]).await;
            let h = history(&root, &out);
            pair(&h, 1, "kept_edited");
            assert_eq!(
                files(&h, "unregistered-upstream"),
                ["tests/sample-1.r3.in", "tests/sample-1.r3.ans"]
            );
            for (p, bytes) in before {
                assert_eq!(fs::read(p).unwrap(), bytes);
            }
            assert_eq!(input(&root, "sample-1.in"), b"user input");
            if action == "registered" {
                let custom = entry(&root, 2);
                assert_eq!(custom["origin"].as_str(), Some("custom"));
                assert!(custom.get("download").is_none());
            }
        }
    });
}

#[test]
fn three_replayed_updates_restart_and_registration_preserve_every_history() {
    run_test(move || async move {
        let root = seeded(&ORIGINAL[..1], false).await;
        let mut previous = records(&root);
        for (index, upstream) in [("b", "B"), ("c", "C"), ("d", "D")].into_iter().enumerate() {
            let out = refetch(&root, &[upstream]).await;
            let h = history(&root, &out);
            pair(&h, 1, "updated");
            assert_eq!(files(&h, "registered").len(), 2);
            assert_eq!(files(&h, "superseded").len(), 2);
            let current = records(&root);
            assert_eq!(current.len(), index + 2);
            for (p, bytes) in previous {
                assert_eq!(current.get(&p), Some(&bytes));
            }
            previous = current;
        }
        // New store and lock objects read only durable state after the refetches.
        register(&root, "sample-1", "old-sample");
        assert_eq!(records(&root), previous);
        let custom = entry(&root, 2);
        assert_eq!(custom["origin"].as_str(), Some("custom"));
        assert!(custom.get("download").is_none());
        let out = refetch(&root, &[("d", "D")]).await;
        assert_eq!(out.storage.outcome, "unchanged", "{out:?}");
        assert_eq!(records(&root), previous);
    });
}

#[test]
fn entries_without_download_do_not_match_upstream_ordinals() {
    run_test(move || async move {
        let root = seeded(&ORIGINAL[..1], true).await;
        edit_catalog(&root, |d| {
            let entry = d["test"]
                .as_array_of_tables_mut()
                .unwrap()
                .get_mut(0)
                .unwrap();
            entry.remove("download");
            entry["origin"] = value("custom");
        });
        let before = entry(&root, 1).to_string();
        let out = refetch(&root, &CHANGED).await;
        let h = history(&root, &out);
        pair(&h, 1, "removed_locally");
        pair(&h, 2, "added");
        assert_eq!(entry(&root, 1).to_string(), before);
        assert_eq!(input(&root, "sample-1.in"), b"one\n");
        assert_eq!(input(&root, "sample-1.ans"), b"ONE\n");
    });
}

#[test]
fn missing_catalog_path_reserves_revision_stem() {
    run_test(move || async move {
        let root = seeded(&ORIGINAL[..1], false).await;
        edit_catalog(&root, |doc| {
            let mut custom = toml_edit::Table::new();
            custom["id"] = value("custom");
            custom["input"] = value("tests/sample-1.r2.in");
            custom["answer"] = value("tests/custom.ans");
            custom["origin"] = value("custom");
            custom["enabled"] = value(false);
            doc["test"].as_array_of_tables_mut().unwrap().push(custom);
        });
        write(
            &root,
            &format!("{PROBLEM}/tests/custom.ans"),
            b"custom answer\n",
        );
        let before = document(&root, CATALOG)["test"][1].to_string();
        let out = refetch(&root, &CHANGED[..1]).await;
        let h = history(&root, &out);
        pair(&h, 1, "updated");
        assert_eq!(
            files(&h, "registered"),
            ["tests/sample-1.r3.in", "tests/sample-1.r3.ans"]
        );
        assert!(!path(&root, &format!("{PROBLEM}/tests/sample-1.r2.in")).exists());
        assert!(!path(&root, &format!("{PROBLEM}/tests/sample-1.r2.ans")).exists());
        assert_eq!(document(&root, CATALOG)["test"][1].to_string(), before);
        assert_eq!(input(&root, "sample-1.r3.in"), b"new one\n");
        assert_eq!(input(&root, "sample-1.r3.ans"), b"NEW ONE\n");
    });
}
