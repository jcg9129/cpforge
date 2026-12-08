use super::*;

fn release(root: &Directory, barrier: &str) {
    fs::write(root.path(format!("{barrier}.release")), b"release").unwrap();
}
fn conflict(root: &Directory, barrier: &str, reason: &str) -> Child {
    spawn(
        root,
        command(root, true, TXN)
            .env("CPF_FETCH_EXPECT_CONFLICT", "1")
            .env("CPF_FETCH_EXPECT_REASON", reason)
            .env("CPF_STORAGE_PAUSE_AT", barrier),
    )
}
fn assert_aborted(root: &Directory, reason: &str) {
    let status = document(root, &fetch("status.toml"));
    assert_eq!(status["outcome"].as_str(), Some("conflict"));
    assert!(
        status["finding"]
            .as_array_of_tables()
            .unwrap()
            .iter()
            .any(|f| f["kind"].as_str() == Some(reason))
    );
    let history = document(root, &fetch(&format!("txn-{TXN}.toml")));
    assert_eq!(history["outcome"].as_str(), Some("conflict"));
    let files = history["file"].as_array_of_tables().unwrap();
    assert_eq!(files.len(), PLANNED.len());
    assert!(
        files
            .iter()
            .all(|f| f["role"].as_str() == Some("unreferenced"))
    );
    assert_clean(root);
}

#[test]
fn editor_save_before_step_two_conflicts_without_publication() {
    let root = fixture();
    let before = bytes(&root, &problem("tests.toml")).unwrap();
    let mut child = conflict(&root, "fetch.network", "base_changed");
    paused(&root, &mut child, "CPF-PAUSED fetch.network");
    write(
        &root,
        &problem("tests/sample-1.in"),
        b"editor save before revalidation",
    );
    let expected = tree(&root.path("problems"));
    release(&root, "fetch.network");
    wait(&root, child, true);
    assert_eq!(tree(&root.path("problems")), expected);
    assert_eq!(bytes(&root, &problem("tests.toml")).unwrap(), before);
    assert!(histories(&root).is_empty());
    assert_clean(&root);
}

#[test]
fn editor_save_before_step_five_rehash_keeps_catalog_and_records_candidates() {
    for side in ["in", "ans"] {
        let root = fixture();
        let catalog = bytes(&root, &problem("tests.toml")).unwrap();
        let metadata = bytes(&root, &problem("problem.toml")).unwrap();
        let mut child = conflict(&root, "fetch.before_validation", "edited_during_commit");
        paused(&root, &mut child, "CPF-PAUSED fetch.before_validation");
        let relative = problem(&format!("tests/sample-1.{side}"));
        write(&root, &relative, b"editor save before final rehash");
        release(&root, "fetch.before_validation");
        wait(&root, child, true);
        assert_eq!(
            bytes(&root, &relative).unwrap(),
            b"editor save before final rehash"
        );
        assert_eq!(bytes(&root, &problem("tests.toml")).unwrap(), catalog);
        assert_eq!(bytes(&root, &problem("problem.toml")).unwrap(), metadata);
        assert_aborted(&root, "edited_during_commit");
    }
}

#[test]
fn every_catalog_edit_at_step_five_conflicts_against_the_raw_base() {
    for action in ["delete", "path", "disable", "custom"] {
        let root = fixture();
        if action == "disable" {
            let mut catalog = document(&root, &problem("tests.toml"));
            catalog["test"]
                .as_array_of_tables_mut()
                .unwrap()
                .get_mut(0)
                .unwrap()["enabled"] = value(true);
            write(&root, &problem("tests.toml"), catalog.to_string());
        }
        let mut child = conflict(&root, "fetch.before_catalog_read", "base_changed");
        paused(&root, &mut child, "CPF-PAUSED fetch.before_catalog_read");
        let mut catalog = document(&root, &problem("tests.toml"));
        let entries = catalog["test"].as_array_of_tables_mut().unwrap();
        match action {
            "delete" => {
                entries.remove(0);
            }
            "path" => entries.get_mut(0).unwrap()["input"] = value("tests/editor.in"),
            "disable" => entries.get_mut(0).unwrap()["enabled"] = value(false),
            "custom" => {
                let entry = entries.get_mut(0).unwrap();
                entry.remove("download");
                entry["origin"] = value("custom");
            }
            _ => unreachable!(),
        }
        let editor_bytes = catalog.to_string().into_bytes();
        write(&root, &problem("tests.toml"), &editor_bytes);
        release(&root, "fetch.before_catalog_read");
        wait(&root, child, true);
        assert_eq!(bytes(&root, &problem("tests.toml")).unwrap(), editor_bytes);
        assert_aborted(&root, "base_changed");
    }
}

#[test]
fn user_catalog_creation_at_step_five_is_not_overwritten() {
    let root = Scenario::A.fixture();
    let mut child = conflict(&root, "fetch.before_catalog_read", "base_changed");
    paused(&root, &mut child, "CPF-PAUSED fetch.before_catalog_read");
    let editor = b"schema=1\n# editor created catalog\n";
    write(&root, &problem("tests.toml"), editor);
    release(&root, "fetch.before_catalog_read");
    wait(&root, child, true);
    assert_eq!(bytes(&root, &problem("tests.toml")).unwrap(), editor);
    assert_aborted(&root, "base_changed");
}

#[test]
fn planned_registered_file_is_rehashed_before_catalog_publication() {
    let root = fixture();
    let catalog = bytes(&root, &problem("tests.toml")).unwrap();
    let mut child = conflict(&root, "fetch.before_validation", "edited_during_commit");
    paused(&root, &mut child, "CPF-PAUSED fetch.before_validation");
    write(
        &root,
        &problem("tests/sample-1.r2.ans"),
        b"editor changed revision",
    );
    release(&root, "fetch.before_validation");
    wait(&root, child, true);
    assert_eq!(bytes(&root, &problem("tests.toml")).unwrap(), catalog);
    assert_eq!(
        bytes(&root, &problem("tests/sample-1.r2.ans")).unwrap(),
        b"editor changed revision"
    );
    // History retains the published hash; the editor's new bytes do not match it.
    let h = document(&root, &fetch(&format!("txn-{TXN}.toml")));
    let file = h["file"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .find(|f| f["path"].as_str() == Some("tests/sample-1.r2.ans"))
        .unwrap();
    assert_eq!(
        file["sha256"].as_str(),
        Some(hash(b"new answer 1\n").as_str())
    );
    assert_clean(&root);
}

#[test]
fn status_reports_edited_superseded_pair_after_rehash_race() {
    let root = fixture();
    let mut child = spawn(
        &root,
        command(&root, true, TXN).env("CPF_STORAGE_PAUSE_AT", "fetch.after_rehash"),
    );
    paused(&root, &mut child, "CPF-PAUSED fetch.after_rehash");
    write(&root, &problem("tests/sample-1.in"), b"editor after rehash");
    release(&root, "fetch.after_rehash");
    wait(&root, child, true);
    assert_eq!(
        document(&root, &problem("tests.toml"))["test"]
            .as_array_of_tables()
            .unwrap()
            .get(0)
            .unwrap()["input"]
            .as_str(),
        Some("tests/sample-1.r2.in")
    );
    assert_eq!(
        bytes(&root, &problem("tests/sample-1.in")).unwrap(),
        b"editor after rehash"
    );
    let history = document(&root, &fetch(&format!("txn-{TXN}.toml")));
    let old = history["file"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .find(|f| f["path"].as_str() == Some("tests/sample-1.in"))
        .unwrap();
    assert_eq!(old["role"].as_str(), Some("superseded"));
    assert_eq!(
        old["sha256"].as_str(),
        Some(hash(b"old input 1\n").as_str())
    );
    assert_clean(&root);
    let output = command(&root, false, NEXT)
        .args(["--config", "user.toml", "status", ID, "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let diagnostics = doc["problems"][0]["diagnostics"].as_array().unwrap();
    assert!(diagnostics.contains(&serde_json::Value::String(format!(
        "superseded edited: tests/sample-1.in (txn {TXN})"
    ))));
    assert!(
        !diagnostics
            .iter()
            .filter_map(serde_json::Value::as_str)
            .any(|s| s.starts_with("downloaded ") && s.contains(": tests/sample-1.in ("))
    );
    assert!(
        doc["problems"][0]["untracked"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!({"utf8":"tests/sample-1.in"})),
        "{doc}"
    );
}

#[test]
fn metadata_editor_save_uses_per_field_conflicts_after_catalog_commit() {
    let root = fixture();
    let mut child = spawn(
        &root,
        command(&root, true, TXN).env("CPF_STORAGE_PAUSE_AT", "fetch.before_metadata"),
    );
    paused(&root, &mut child, "CPF-PAUSED fetch.before_metadata");
    let mut metadata = document(&root, &problem("problem.toml"));
    metadata["problem"]["title"] = value("Editor title");
    metadata["user"]["later"] = value(43);
    let editor_bytes = metadata.to_string().into_bytes();
    write(&root, &problem("problem.toml"), &editor_bytes);
    release(&root, "fetch.before_metadata");
    wait(&root, child, true);
    assert_eq!(
        bytes(&root, &problem("problem.toml")).unwrap(),
        editor_bytes
    );
    let status = document(&root, &fetch("status.toml"));
    assert!(
        status["finding"]
            .as_array_of_tables()
            .unwrap()
            .iter()
            .any(|f| f["kind"].as_str() == Some("metadata_conflict:title"))
    );
    assert_eq!(status["outcome"].as_str(), Some("committed"));
    assert_clean(&root);
}

#[test]
fn two_concurrent_fetches_revalidate_independent_download_bases() {
    let root = fixture();
    let mut first = spawn_logged(
        &root,
        command(&root, true, TXN).env("CPF_STORAGE_PAUSE_AT", "fetch.downloaded"),
        "first.log",
    );
    paused_logged(
        &root,
        &mut first,
        "CPF-PAUSED fetch.downloaded",
        "first.log",
    );
    let mut second = spawn_logged(
        &root,
        command(&root, true, NEXT)
            .env("CPF_STORAGE_PAUSE_AT", "fetch.network")
            .env("CPF_FETCH_EXPECT_CONFLICT", "1")
            .env("CPF_FETCH_EXPECT_REASON", "base_changed"),
        "second.log",
    );
    paused_logged(&root, &mut second, "CPF-PAUSED fetch.network", "second.log");
    release(&root, "fetch.downloaded");
    wait_logged(&root, first, true, "first.log");
    let problem_before = tree(&root.path("problems"));
    release(&root, "fetch.network");
    wait_logged(&root, second, true, "second.log");
    assert_eq!(tree(&root.path("problems")), problem_before);
    assert_eq!(histories(&root).len(), 1);
    assert!(root.path(fetch(&format!("txn-{TXN}.toml"))).exists());
    assert!(!root.path(fetch(&format!("txn-{NEXT}.toml"))).exists());
    assert_clean(&root);
}

#[cfg(windows)]
#[test]
fn windows_catalog_retry_rehashes_samples_after_an_editor_save() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    let root = fixture();
    let catalog = bytes(&root, &problem("tests.toml")).unwrap();
    let blocker = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(root.path(problem("tests.toml")))
        .unwrap();
    let mut child = conflict(&root, "atomic_replace.failed", "edited_during_commit");
    paused(&root, &mut child, "CPF-PAUSED atomic_replace.failed");
    write(
        &root,
        &problem("tests/sample-1.in"),
        b"editor between Windows retries",
    );
    drop(blocker);
    release(&root, "atomic_replace.failed");
    wait(&root, child, true);
    assert_eq!(bytes(&root, &problem("tests.toml")).unwrap(), catalog);
    assert_aborted(&root, "edited_during_commit");
}

#[test]
fn changed_refetch_preserves_existing_solution() {
    let root = fixture();
    let before = bytes(&root, &problem("src/main.cpp")).unwrap();
    run(&root);
    assert_eq!(
        document(&root, &fetch("status.toml"))["outcome"].as_str(),
        Some("committed")
    );
    assert_eq!(
        document(&root, &problem("problem.toml"))["problem"]["title"].as_str(),
        Some("New")
    );
    assert_eq!(
        bytes(&root, &problem("tests/sample-1.r2.in")).unwrap(),
        b"new input 1\n"
    );
    assert_eq!(bytes(&root, &problem("src/main.cpp")).unwrap(), before);
}

fn reconcile_selected(root: &Directory) {
    let mut child = spawn(
        root,
        command(root, true, NEXT).env("CPF_STORAGE_PAUSE_AT", "fetch.after_reconcile"),
    );
    paused(root, &mut child, "CPF-PAUSED fetch.after_reconcile");
    // Observe recovery before this selected fetch can create its own area.
    child.kill().unwrap();
    wait(root, child, false);
}

fn recover_edited(root: &Directory, via_fetch: bool) {
    if via_fetch {
        reconcile_selected(root);
    } else {
        recover_via_fsck(root);
    }
}

#[test]
fn recovery_requires_unchanged_catalog_and_problem_bases() {
    for edit in ["enabled", "title", "register", "add"] {
        for via_fetch in [false, true] {
            let root = fixture();
            let cell = cells()
                .into_iter()
                .find(|c| c.point == "fetch.files_published")
                .unwrap();
            killed(&root, &cell);
            match edit {
                "enabled" => {
                    let mut doc = document(&root, &problem("tests.toml"));
                    doc["test"][0]["enabled"] = value(true);
                    write(&root, &problem("tests.toml"), doc.to_string());
                }
                "title" => {
                    let mut doc = document(&root, &problem("problem.toml"));
                    doc["problem"]["title"] = value("Editor after crash");
                    write(&root, &problem("problem.toml"), doc.to_string());
                }
                "register" => maintenance(
                    &root,
                    &[
                        "--problem",
                        ID,
                        "test",
                        "register",
                        &problem("tests/sample-1.r2.in"),
                        "--answer",
                        &problem("tests/sample-1.r2.ans"),
                    ],
                ),
                "add" => {
                    write(&root, "added.in", b"added input");
                    write(&root, "added.ans", b"added answer");
                    maintenance(
                        &root,
                        &[
                            "--problem",
                            ID,
                            "test",
                            "add",
                            "--input",
                            "added.in",
                            "--answer",
                            "added.ans",
                        ],
                    );
                }
                _ => unreachable!(),
            }
            let before = tree(&root.path("problems"));
            recover_edited(&root, via_fetch);
            assert_eq!(tree(&root.path("problems")), before);
            let history = document(&root, &fetch(&format!("txn-{TXN}.toml")));
            assert_eq!(history["outcome"].as_str(), Some("rolled_back"));
            let files = history["file"].as_array_of_tables().unwrap();
            assert_eq!(files.len(), 6);
            for (file, name) in files.iter().zip(PLANNED) {
                assert_eq!(file["role"].as_str(), Some("unreferenced"));
                assert_eq!(
                    file["path"].as_str(),
                    Some(format!("tests/{name}").as_str())
                );
                assert_eq!(
                    file["sha256"].as_str(),
                    Some(hash(&bytes(&root, &problem(&format!("tests/{name}"))).unwrap()).as_str())
                );
            }
            let status = document(&root, &fetch("status.toml"));
            assert_eq!(status["outcome"].as_str(), Some("rolled_back"));
            assert_eq!(status["recovered"].as_bool(), Some(true));
            assert_eq!(
                document(&root, &problem("tests.toml"))["fetch"]["txn"].as_str(),
                Some(OLD)
            );
            assert_clean(&root);
            assert_idempotent_fsck(&root);
        }
    }
}

#[test]
fn post_crash_refetch_edits_follow_restart_rules() {
    for point in [
        "fetch.catalog_committed",
        "fetch.metadata_prepared",
        "fetch.metadata_committed",
        "fetch.history_published",
    ] {
        for edit in ["old", "third", "alone", "enabled"] {
            if edit == "enabled" && point != "fetch.catalog_committed" {
                continue;
            }
            for via_fetch in [false, true] {
                let root = fixture();
                let initial = bytes(&root, &problem("problem.toml")).unwrap();
                let cell = cells().into_iter().find(|c| c.point == point).unwrap();
                killed(&root, &cell);
                match edit {
                    "old" => write(&root, &problem("problem.toml"), &initial),
                    "third" => {
                        let mut doc = document(&root, &problem("problem.toml"));
                        doc["problem"]["title"] = value("Third title");
                        write(&root, &problem("problem.toml"), doc.to_string());
                    }
                    "enabled" => {
                        let mut doc = document(&root, &problem("tests.toml"));
                        doc["test"][0]["enabled"] = value(true);
                        write(&root, &problem("tests.toml"), doc.to_string());
                    }
                    _ => {}
                }
                let metadata = bytes(&root, &problem("problem.toml")).unwrap();
                let catalog = bytes(&root, &problem("tests.toml")).unwrap();
                let tests = tree(&root.path(problem("tests")));
                recover_edited(&root, via_fetch);
                assert_eq!(bytes(&root, &problem("tests.toml")).unwrap(), catalog);
                assert_eq!(tree(&root.path(problem("tests"))), tests);
                let status = document(&root, &fetch("status.toml"));
                assert_eq!(status["outcome"].as_str(), Some("committed"));
                let findings: Vec<_> = status
                    .get("finding")
                    .and_then(Item::as_array_of_tables)
                    .into_iter()
                    .flatten()
                    .map(|f| f["kind"].as_str().unwrap())
                    .collect();
                let expected: &[&str] = if point == "fetch.catalog_committed" && edit == "third" {
                    &["metadata_conflict:title"]
                } else if point == "fetch.metadata_prepared"
                    || (point == "fetch.metadata_committed" && edit != "alone")
                {
                    &["metadata_not_applied:interrupted"]
                } else {
                    &[]
                };
                assert_eq!(findings, expected, "{point} {edit}");
                if point != "fetch.catalog_committed" || edit == "third" {
                    assert_eq!(bytes(&root, &problem("problem.toml")).unwrap(), metadata);
                } else {
                    assert_eq!(
                        document(&root, &problem("problem.toml"))["problem"]["title"].as_str(),
                        Some("New")
                    );
                }
                let histories_before = histories(&root);
                assert_idempotent_fsck(&root);
                let child = spawn(&root, &mut command(&root, true, NEXT));
                wait(&root, child, true);
                assert_eq!(
                    document(&root, &problem("problem.toml"))["problem"]["title"].as_str(),
                    Some("New")
                );
                for (path, data) in histories_before {
                    assert_eq!(histories(&root)[&path], data);
                }
                assert_eq!(tree(&root.path(problem("tests"))), tests);
                assert_clean(&root);
            }
        }
    }
}

#[test]
fn live_input_case_collision_and_corrupt_refetch_abort() {
    for index in [1, 2, 3, 4] {
        for case_variant in [false, true] {
            let root = fixture();
            let barrier = format!("fetch.before_publish#{index}");
            let mut child = spawn(
                &root,
                command(&root, true, TXN)
                    .env("CPF_FETCH_EXPECT_FAILED", "1")
                    .env("CPF_STORAGE_PAUSE_AT", &barrier),
            );
            paused(&root, &mut child, &format!("CPF-PAUSED {barrier}"));
            let name = if case_variant {
                PLANNED[index - 1].to_uppercase()
            } else {
                PLANNED[index - 1].to_owned()
            };
            let path = problem(&format!("tests/{name}"));
            write(&root, &path, b"offending user bytes");
            let catalog = bytes(&root, &problem("tests.toml"));
            release(&root, &barrier);
            wait(&root, child, true);
            assert_eq!(bytes(&root, &path).unwrap(), b"offending user bytes");
            assert_eq!(bytes(&root, &problem("tests.toml")), catalog);
            let records = histories(&root);
            assert_eq!(records.len(), usize::from(index > 1));
            if index > 1 {
                let h = document(&root, &fetch(&format!("txn-{TXN}.toml")));
                assert_eq!(h["outcome"].as_str(), Some("failed"));
                let files = h["file"].as_array_of_tables().unwrap();
                assert_eq!(files.len(), index - 1);
                for (f, name) in files.iter().zip(PLANNED) {
                    assert_eq!(f["path"].as_str(), Some(format!("tests/{name}").as_str()));
                    assert_eq!(f["role"].as_str(), Some("unreferenced"));
                }
            }
            for name in &PLANNED[index..] {
                assert!(!root.path(problem(&format!("tests/{name}"))).exists());
            }
            let child = spawn(&root, &mut command(&root, true, NEXT));
            wait(&root, child, true);
            let ordinal = index.div_ceil(2);
            let catalog = document(&root, &problem("tests.toml"));
            assert_eq!(
                catalog["test"][0]["input"].as_str(),
                Some("tests/sample-1.r3.in")
            );
            if ordinal == 2 {
                assert_eq!(
                    bytes(&root, &problem("tests/sample-2.r3.in")).unwrap(),
                    b"new input 2\n"
                );
                assert_eq!(
                    bytes(&root, &problem("tests/sample-2.r3.ans")).unwrap(),
                    b"new answer 2\n"
                );
            }
            assert_eq!(bytes(&root, &path).unwrap(), b"offending user bytes");
            assert_clean(&root);
        }
    }
    let root = fixture();
    let mut child = spawn(
        &root,
        command(&root, true, TXN)
            .env("CPF_FETCH_EXPECT_FAILED", "1")
            .env("CPF_FETCH_EXPECT_REASON", "hash mismatch")
            .env("CPF_STORAGE_PAUSE_AT", "fetch.downloaded"),
    );
    paused(&root, &mut child, "CPF-PAUSED fetch.downloaded");
    let before = tree(&root.path("problems"));
    write(
        &root,
        &format!(".cpforge/downloads/{TXN}/1.in"),
        b"corrupt scratch",
    );
    release(&root, "fetch.downloaded");
    wait(&root, child, true);
    assert_eq!(tree(&root.path("problems")), before);
    assert!(histories(&root).is_empty());
    assert_clean(&root);
    let child = spawn(&root, &mut command(&root, true, NEXT));
    wait(&root, child, true);
    assert_eq!(
        bytes(&root, &problem("tests/sample-1.r2.in")).unwrap(),
        b"new input 1\n"
    );
    assert_eq!(
        bytes(&root, &problem("tests/sample-1.r2.ans")).unwrap(),
        b"new answer 1\n"
    );
}

#[test]
fn primitive_failures_map_to_fetch_transitions() {
    // Step, primitive failure, live outcome, catalog committed, journal kept,
    // published-file count in abort history, persistent finding.
    for (faults, outcome, committed, kept, count, finding) in [
        ("journal=io", "failed", false, false, 0, ""),
        ("journal=sync", "failed", false, false, 0, ""),
        ("publish#3=write", "failed", false, false, 2, ""),
        ("publish#3=sync+cleanup", "failed", false, false, 2, ""),
        ("catalog=io", "failed", false, false, 6, ""),
        ("publish#1=uncertain", "committed", true, false, 8, ""),
        (
            "metadata=io",
            "committed",
            true,
            true,
            0,
            "metadata_pending",
        ),
        (
            "metadata=conflict",
            "committed",
            true,
            true,
            0,
            "metadata_pending",
        ),
        (
            "journal_metadata=io",
            "committed",
            true,
            true,
            0,
            "metadata_pending",
        ),
        ("history=io", "committed", true, true, 0, "history_pending"),
        ("status=io", "committed", true, false, 8, ""),
        ("unlink=io", "committed", true, true, 8, "journal_pending"),
        (
            "catalog=io,history=io",
            "failed",
            false,
            true,
            0,
            "abort_unrecorded",
        ),
        (
            "catalog=io,unlink=io",
            "failed",
            false,
            true,
            6,
            "journal_pending",
        ),
    ] {
        let root = fixture();
        let before = bytes(&root, &problem("tests.toml")).unwrap();
        let child = spawn(
            &root,
            command(&root, true, TXN)
                .env("CPF_STORAGE_FETCH_FAULTS", faults)
                .env("CPF_FETCH_EXPECT_OUTCOME", outcome),
        );
        wait(&root, child, true);
        assert_eq!(root.path(fetch("journal.toml")).exists(), kept, "{faults}");
        let catalog = document(&root, &problem("tests.toml"));
        assert_eq!(
            catalog["fetch"]["txn"].as_str(),
            Some(if committed { TXN } else { OLD }),
            "{faults}"
        );
        if !committed {
            assert_eq!(bytes(&root, &problem("tests.toml")).unwrap(), before);
        }
        assert_eq!(histories(&root).len(), usize::from(count > 0), "{faults}");
        if count > 0 {
            let history = document(&root, &fetch(&format!("txn-{TXN}.toml")));
            assert_eq!(
                history["outcome"].as_str(),
                Some(if committed { "committed" } else { "failed" })
            );
            assert_eq!(history["file"].as_array_of_tables().unwrap().len(), count);
            if !committed {
                for (file, name) in history["file"]
                    .as_array_of_tables()
                    .unwrap()
                    .iter()
                    .zip(PLANNED)
                {
                    assert_eq!(file["role"].as_str(), Some("unreferenced"));
                    assert_eq!(
                        file["path"].as_str(),
                        Some(format!("tests/{name}").as_str())
                    );
                    assert_eq!(
                        file["sha256"].as_str(),
                        Some(
                            hash(&bytes(&root, &problem(&format!("tests/{name}"))).unwrap())
                                .as_str()
                        )
                    );
                }
            }
        }
        if faults == "status=io" {
            assert!(!root.path(fetch("status.toml")).exists());
        } else {
            let status = document(&root, &fetch("status.toml"));
            assert_eq!(status["outcome"].as_str(), Some(outcome), "{faults}");
            if !finding.is_empty() {
                assert!(
                    status["finding"]
                        .as_array_of_tables()
                        .unwrap()
                        .iter()
                        .any(|f| f["kind"].as_str() == Some(finding)),
                    "{faults}: {status}"
                );
            }
        }
        assert_eq!(
            fs::read_dir(root.path(".cpforge/downloads"))
                .unwrap()
                .count(),
            0
        );
        if faults == "publish#3=sync+cleanup" {
            let files = tree(&root.path(problem("tests")));
            let leftovers: Vec<_> = files
                .iter()
                .filter(|(name, _)| name.starts_with(".cpf-tmp-"))
                .collect();
            assert_eq!(leftovers.len(), 1);
            assert_eq!(leftovers[0].1.as_slice(), b"new input 2\n");
            let status = document(&root, &fetch("status.toml"));
            let failures: Vec<_> = status["finding"]
                .as_array_of_tables()
                .unwrap()
                .iter()
                .filter_map(|finding| finding["kind"].as_str())
                .filter(|reason| reason.contains("injected pre-commit sync failure"))
                .collect();
            assert_eq!(failures.len(), 1, "{status}");
            assert!(failures[0].contains("cleanup pending:"), "{status}");
        }
        // Restoring access redecides an undecided abort by rule 6. A
        // transient catalog error with every planned file present commits.
        maintenance(&root, &["fsck", "--apply"]);
        assert_clean(&root);
        if kept {
            let expected = committed || faults == "catalog=io,history=io";
            assert_eq!(
                document(&root, &fetch("status.toml"))["outcome"].as_str(),
                Some(if expected { "committed" } else { "rolled_back" }),
                "{faults}"
            );
            assert_eq!(
                document(&root, &problem("tests.toml"))["fetch"]["txn"].as_str(),
                Some(if expected { TXN } else { OLD })
            );
        }
        let history = histories(&root);
        let child = spawn(&root, &mut command(&root, true, NEXT));
        wait(&root, child, true);
        for (path, data) in history {
            assert_eq!(histories(&root)[&path], data);
        }
        assert_eq!(
            document(&root, &problem("problem.toml"))["problem"]["title"].as_str(),
            Some("New")
        );
        assert_clean(&root);
    }
}

#[test]
fn undecided_conflict_abort_rolls_back_after_history_access_is_restored() {
    let root = fixture();
    let mut child = spawn(
        &root,
        command(&root, true, TXN)
            .env("CPF_STORAGE_FETCH_FAULTS", "history=io")
            .env("CPF_FETCH_EXPECT_OUTCOME", "conflict")
            .env("CPF_FETCH_EXPECT_FINDING", "abort_unrecorded")
            .env("CPF_STORAGE_PAUSE_AT", "fetch.before_catalog_read"),
    );
    paused(&root, &mut child, "CPF-PAUSED fetch.before_catalog_read");
    let mut doc = document(&root, &problem("tests.toml"));
    doc["test"][0]["enabled"] = value(true);
    let saved = doc.to_string();
    write(&root, &problem("tests.toml"), &saved);
    release(&root, "fetch.before_catalog_read");
    wait(&root, child, true);
    assert!(root.path(fetch("journal.toml")).exists());
    assert!(histories(&root).is_empty());
    assert_eq!(
        document(&root, &fetch("status.toml"))["outcome"].as_str(),
        Some("conflict")
    );
    recover_via_fsck(&root);
    assert_eq!(
        bytes(&root, &problem("tests.toml")).unwrap(),
        saved.as_bytes()
    );
    let h = document(&root, &fetch(&format!("txn-{TXN}.toml")));
    assert_eq!(h["outcome"].as_str(), Some("rolled_back"));
    assert_eq!(h["file"].as_array_of_tables().unwrap().len(), 6);
    assert!(
        h["file"]
            .as_array_of_tables()
            .unwrap()
            .iter()
            .all(|f| f["role"].as_str() == Some("unreferenced"))
    );
    assert_clean(&root);
    assert_idempotent_fsck(&root);
}

#[test]
fn fetch_io_failures_preserve_transition_state() {
    for index in [1, 2, 3, 4, 5, 6] {
        let root = fixture();
        let catalog = bytes(&root, &problem("tests.toml"));
        let metadata = bytes(&root, &problem("problem.toml"));
        let child = spawn(
            &root,
            command(&root, true, TXN)
                .env("CPF_STORAGE_FETCH_FAULTS", format!("publish#{index}=write"))
                .env("CPF_FETCH_EXPECT_OUTCOME", "failed"),
        );
        wait(&root, child, true);
        assert_eq!(bytes(&root, &problem("tests.toml")), catalog);
        assert_eq!(bytes(&root, &problem("problem.toml")), metadata);
        assert_eq!(histories(&root).len(), usize::from(index > 1));
        if index > 1 {
            let h = document(&root, &fetch(&format!("txn-{TXN}.toml")));
            assert_eq!(h["outcome"].as_str(), Some("failed"));
            let files = h["file"].as_array_of_tables().unwrap();
            assert_eq!(files.len(), index - 1);
            for (file, name) in files.iter().zip(PLANNED) {
                assert_eq!(
                    file["path"].as_str(),
                    Some(format!("tests/{name}").as_str())
                );
                assert_eq!(file["role"].as_str(), Some("unreferenced"));
                assert_eq!(
                    file["sha256"].as_str(),
                    Some(hash(&bytes(&root, &problem(&format!("tests/{name}"))).unwrap()).as_str())
                );
            }
        }
        for name in &PLANNED[index - 1..] {
            assert!(!root.path(problem(&format!("tests/{name}"))).exists());
        }
        assert_clean(&root);
        let child = spawn(&root, &mut command(&root, true, NEXT));
        wait(&root, child, true);
        assert_eq!(
            document(&root, &fetch("status.toml"))["outcome"].as_str(),
            Some("committed")
        );
        assert_clean(&root);
    }
}

#[test]
fn metadata_refusals_preserve_bytes_after_catalog_commit() {
    for refusal in ["not_single_file", "too_large", "invalid", "unbound"] {
        for via_recovery in [false, true] {
            let root = fixture();
            let mut child = spawn(
                &root,
                command(&root, true, TXN)
                    .env("CPF_FETCH_EXPECT_OUTCOME", "committed")
                    .env(
                        "CPF_FETCH_LONG_TITLE",
                        if refusal == "too_large" { "1" } else { "0" },
                    )
                    .env("CPF_STORAGE_PAUSE_AT", "fetch.before_metadata"),
            );
            paused(&root, &mut child, "CPF-PAUSED fetch.before_metadata");
            let path = problem("problem.toml");
            match refusal {
                "not_single_file" => {
                    fs::hard_link(root.path(&path), root.path("alias.toml")).unwrap()
                }
                "too_large" => {
                    // The baseline remains below the cap; the pending title
                    // edit grows it past the cap at metadata publication.
                    let mut doc = document(&root, &path);
                    doc["problem"]["title"] = value("Old");
                    let text = doc.to_string();
                    let mut padded = text.into_bytes();
                    padded.push(b'#');
                    padded.resize(1024 * 1024 - 1, b'p');
                    padded.push(b'\n');
                    write(&root, &path, padded);
                }
                "invalid" => write(&root, &path, b"schema=1\ninvalid ["),
                "unbound" => {
                    let text = fs::read_to_string(root.path(&path))
                        .unwrap()
                        .replace(ID, "atcoder:abc400_b");
                    write(&root, &path, text);
                }
                _ => unreachable!(),
            }
            let before = bytes(&root, &path).unwrap();
            if via_recovery {
                child.kill().unwrap();
                wait(&root, child, false);
                recover_via_fsck(&root);
            } else {
                release(&root, "fetch.before_metadata");
                wait(&root, child, true);
            }
            assert_eq!(bytes(&root, &path).unwrap(), before);
            if refusal == "not_single_file" {
                assert_eq!(bytes(&root, "alias.toml").unwrap(), before);
            }
            let status = document(&root, &fetch("status.toml"));
            assert_eq!(status["outcome"].as_str(), Some("committed"));
            assert!(
                status["finding"]
                    .as_array_of_tables()
                    .unwrap()
                    .iter()
                    .any(|f| f["kind"].as_str()
                        == Some(format!("metadata_not_applied:{refusal}").as_str())),
                "{status}"
            );
            assert_eq!(
                document(&root, &problem("tests.toml"))["fetch"]["txn"].as_str(),
                Some(TXN)
            );
            assert_eq!(
                document(&root, &fetch(&format!("txn-{TXN}.toml")))["outcome"].as_str(),
                Some("committed")
            );
            assert_clean(&root);
        }
    }
}

#[test]
fn prepared_metadata_journal_hash_matches_exact_crlf_publication() {
    let root = fixture();
    let path = problem("problem.toml");
    let original = fs::read_to_string(root.path(&path))
        .unwrap()
        .replace('\n', "\r\n");
    write(&root, &path, &original);
    let mut child = spawn(
        &root,
        command(&root, true, TXN).env("CPF_STORAGE_PAUSE_AT", "fetch.metadata_prepared"),
    );
    paused(&root, &mut child, "CPF-PAUSED fetch.metadata_prepared");
    assert_eq!(bytes(&root, &path).unwrap(), original.as_bytes());
    let journal = document(&root, &fetch("journal.toml"));
    let expected_hash = journal["metadata_step"]["after_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    release(&root, "fetch.metadata_prepared");
    wait(&root, child, true);
    let published = bytes(&root, &path).unwrap();
    assert_eq!(hash(&published), expected_hash);
    // Exact untouched CRLF comments survive the prepared output path.
    assert!(published.ends_with(b"[user]\r\nkeep=42\r\n"));
    assert_eq!(
        document(&root, &path)["problem"]["title"].as_str(),
        Some("New")
    );
    assert_clean(&root);
}

#[cfg(windows)]
#[test]
fn metadata_and_journal_sharing_timeouts_recover() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    for (target, barrier, finding, count) in [
        ("catalog", "fetch.before_catalog_read", "", 1),
        ("metadata", "fetch.before_metadata", "metadata_pending", 0),
        ("journal", "fetch.before_unlink", "journal_pending", 1),
    ] {
        let root = fixture();
        let mut child = spawn(
            &root,
            command(&root, true, TXN)
                .env(
                    "CPF_FETCH_EXPECT_OUTCOME",
                    if target == "catalog" {
                        "failed"
                    } else {
                        "committed"
                    },
                )
                .env("CPF_STORAGE_PAUSE_AT", barrier),
        );
        paused(&root, &mut child, &format!("CPF-PAUSED {barrier}"));
        let path = match target {
            "catalog" => problem("tests.toml"),
            "metadata" => problem("problem.toml"),
            _ => fetch("journal.toml"),
        };
        let before = bytes(&root, &path).unwrap();
        let blocker = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(root.path(&path))
            .unwrap();
        release(&root, barrier);
        // Keep the nonsharing handle through the complete native backoff.
        wait(&root, child, true);
        assert_eq!(bytes(&root, &path).unwrap(), before);
        assert_eq!(histories(&root).len(), count);
        assert_eq!(
            root.path(fetch("journal.toml")).exists(),
            target != "catalog"
        );
        let status = document(&root, &fetch("status.toml"));
        assert_eq!(
            status["outcome"].as_str(),
            Some(if target == "catalog" {
                "failed"
            } else {
                "committed"
            })
        );
        if !finding.is_empty() {
            assert!(
                status["finding"]
                    .as_array_of_tables()
                    .unwrap()
                    .iter()
                    .any(|f| f["kind"].as_str() == Some(finding))
            );
        }
        drop(blocker);
        let catalog = bytes(&root, &problem("tests.toml"));
        let metadata = bytes(&root, &problem("problem.toml"));
        recover_via_fsck(&root);
        if target == "journal" {
            assert_eq!(bytes(&root, &problem("tests.toml")), catalog);
            assert_eq!(bytes(&root, &problem("problem.toml")), metadata);
        }
        let child = spawn(&root, &mut command(&root, true, NEXT));
        wait(&root, child, true);
        assert_eq!(
            document(&root, &problem("problem.toml"))["problem"]["title"].as_str(),
            Some("New")
        );
        assert_clean(&root);
    }
}

fn job_fixture() -> Directory {
    let root = fixture();
    // Job admission fails closed without a valid sequence (storage §6.2).
    write(
        &root,
        ".cpforge/job-seq",
        "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
    );
    write(
        &root,
        "cpforge.toml",
        "schema=1\ndefault_language='python'\n",
    );
    write(
        &root,
        &problem("main.py"),
        b"import sys\nsys.stdout.write(sys.stdin.read().replace('input', 'answer'))\n",
    );
    write(&root, &problem("tests/sample-2.in"), b"old input 2\n");
    let mut doc = document(&root, &problem("tests.toml"));
    for entry in doc["test"].as_array_of_tables_mut().unwrap().iter_mut() {
        entry["enabled"] = value(true);
    }
    write(&root, &problem("tests.toml"), doc.to_string());
    root
}

fn assert_frozen_job(root: &Directory, job: &str, prefix: &str, count: usize) {
    let report: serde_json::Value =
        serde_json::from_slice(&bytes(root, &format!(".cpforge/runs/{job}/report.json")).unwrap())
            .unwrap();
    let tests = report["tests"].as_array().unwrap();
    assert_eq!(tests.len(), count);
    for (index, test) in tests.iter().enumerate() {
        let ordinal = index + 1;
        assert_eq!(test["id"], format!("sample-{ordinal}"));
        assert_eq!(test["check"]["kind"], "passed");
        for (extension, side) in [("in", "input"), ("ans", "answer")] {
            let data = bytes(
                root,
                &format!(".cpforge/runs/{job}/inputs/sample-{ordinal}.{extension}"),
            )
            .unwrap();
            assert_eq!(data, format!("{prefix} {side} {ordinal}\n").as_bytes());
            assert_eq!(test[format!("{side}_sha256")], hash(&data));
        }
    }
    assert_eq!(
        bytes(root, &format!(".cpforge/runs/{job}/inputs/src/main.py")).unwrap(),
        bytes(root, &problem("main.py")).unwrap()
    );
}

#[test]
fn pending_planned_candidates_never_enter_job_selection() {
    let root = job_fixture();
    let sequence = bytes(&root, ".cpforge/job-seq");
    let cell = cells()
        .into_iter()
        .find(|c| c.point == "fetch.files_published")
        .unwrap();
    killed(&root, &cell);
    let journal = bytes(&root, &fetch("journal.toml"));
    for (explicit, expected) in [
        (true, if cfg!(windows) { 10 } else { 8 }),
        (false, if cfg!(windows) { 10 } else { 0 }),
    ] {
        let mut cmd = command(&root, false, NEXT);
        cmd.args(["--config", "user.toml", "--problem", ID, "test", "--json"]);
        if explicit {
            cmd.args(["--case", "sample-3"]);
        }
        let child = spawn_logged(&root, &mut cmd, "selection.log");
        let status = wait_logged_status(child);
        assert_eq!(
            status.code(),
            Some(expected),
            "{}",
            fs::read_to_string(root.path("selection.log")).unwrap()
        );
        if explicit || cfg!(windows) {
            assert!(!root.path(".cpforge/runs").exists());
            assert_eq!(bytes(&root, ".cpforge/job-seq"), sequence);
        } else {
            assert_frozen_job(&root, NEXT, "old", 2);
        }
    }
    assert_eq!(bytes(&root, &fetch("journal.toml")), journal);
    assert_eq!(
        document(&root, &problem("tests.toml"))["fetch"]["txn"].as_str(),
        Some(OLD)
    );
}

#[test]
fn jobs_freeze_the_catalog_resolved_before_or_after_refetch() {
    for barrier in ["inputs.source_copied", "inputs.test_copied#1"] {
        let root = job_fixture();
        let sequence = bytes(&root, ".cpforge/job-seq");
        let mut child = spawn_logged(
            &root,
            command(&root, false, NEXT)
                .args(["--config", "user.toml", "--problem", ID, "test", "--json"])
                .env("CPF_STORAGE_PAUSE_AT", barrier),
            "job.log",
        );
        if cfg!(windows) {
            assert_eq!(wait_logged_status(child).code(), Some(10));
            assert!(!root.path(".cpforge/runs").exists());
            assert_eq!(bytes(&root, ".cpforge/job-seq"), sequence);
            continue;
        }
        paused_logged(
            &root,
            &mut child,
            &format!("CPF-PAUSED {barrier}"),
            "job.log",
        );
        run(&root);
        assert_eq!(
            document(&root, &problem("tests.toml"))["fetch"]["txn"].as_str(),
            Some(TXN)
        );
        release(&root, barrier);
        wait_logged(&root, child, true, "job.log");
        assert_frozen_job(&root, NEXT, "old", 2);
        let next_job = "20261123101500125-0123456789abcdef";
        let child = spawn_logged(
            &root,
            command(&root, false, next_job).args([
                "--config",
                "user.toml",
                "--problem",
                ID,
                "test",
                "--json",
            ]),
            "new-job.log",
        );
        wait_logged(&root, child, true, "new-job.log");
        assert_frozen_job(&root, next_job, "new", 3);
        assert_clean(&root);
    }
}

#[cfg(feature = "http-test-hooks")]
#[test]
fn blocked_undetermined_and_inconsistent_journals_redecide_after_repair() {
    for state in [
        "malformed_history",
        "future_history",
        "pending_marker",
        "committed_marker",
        "inconsistent",
    ] {
        let root = fixture();
        let point = if matches!(state, "committed_marker" | "inconsistent") {
            "fetch.catalog_committed"
        } else {
            "fetch.files_published"
        };
        let cell = cells().into_iter().find(|c| c.point == point).unwrap();
        killed(&root, &cell);
        let catalog = bytes(&root, &problem("tests.toml")).unwrap();
        let history_path = fetch(&format!("txn-{TXN}.toml"));
        let reason = match state {
            "malformed_history" => {
                write(&root, &history_path, b"schema=1\ninvalid [");
                "history_blocked"
            }
            "future_history" => {
                write(&root, &history_path, b"schema=2\nfuture=true\n");
                "history_blocked"
            }
            "pending_marker" | "committed_marker" => {
                write(&root, &problem("tests.toml"), b"schema=1\ninvalid [");
                "undetermined"
            }
            "inconsistent" => {
                let journal = document(&root, &fetch("journal.toml"));
                let mut h = DocumentMut::new();
                *h.as_table_mut() = journal["history"].as_table().unwrap().clone();
                h["schema"] = value(1);
                h["txn"] = value(TXN);
                h["identity"] = value(ID);
                h["outcome"] = value("rolled_back");
                let files = h["file"].as_array_of_tables_mut().unwrap();
                for index in (0..files.len()).rev() {
                    if files.get(index).unwrap()["role"].as_str() == Some("superseded") {
                        files.remove(index);
                    }
                }
                for file in files.iter_mut() {
                    file["role"] = value("unreferenced");
                }
                write(&root, &history_path, h.to_string());
                "fetch_inconsistent"
            }
            _ => unreachable!(),
        };
        write(&root, "replay.json", b"[]");
        let before = tree(&root.path("problems"));
        let records = tree(&root.path(".cpforge/fetch"));
        let out = command(&root, false, NEXT)
            .args(["--config", "user.toml", "fetch", ID, "--json"])
            .env("CPF_HTTP_REPLAY", root.path("replay.json"))
            .env("CPF_CACHE_DIR", root.path("permit"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(8), "{out:?}");
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(doc["network"]["wire_requests"], 0);
        assert_eq!(doc["problems"][0]["outcome"], "refused");
        assert!(
            doc["problems"][0]["findings"].to_string().contains(reason),
            "{doc}"
        );
        assert_eq!(tree(&root.path("problems")), before);
        assert_eq!(tree(&root.path(".cpforge/fetch")), records);
        maintenance(&root, &["fsck", "--apply"]);
        let output = fs::read_to_string(root.path("driver.log")).unwrap();
        assert!(output.contains(reason), "{output}");
        assert_eq!(tree(&root.path("problems")), before);
        assert_eq!(tree(&root.path(".cpforge/fetch")), records);
        assert_eq!(
            fs::read_dir(root.path(".cpforge/downloads"))
                .unwrap()
                .count(),
            0
        );
        if state.ends_with("marker") {
            write(&root, &problem("tests.toml"), catalog);
        } else {
            fs::rename(root.path(&history_path), root.path("blocking-history.toml")).unwrap();
        }
        reconcile_selected(&root);
        assert_clean(&root);
        assert_eq!(
            document(&root, &problem("tests.toml"))["fetch"]["txn"].as_str(),
            Some(TXN)
        );
        assert_eq!(
            document(&root, &problem("problem.toml"))["problem"]["title"].as_str(),
            Some("New")
        );
        let history = document(&root, &history_path);
        assert_eq!(history["outcome"].as_str(), Some("committed"));
        assert_eq!(history["file"].as_array_of_tables().unwrap().len(), 8);
        assert_eq!(
            document(&root, &fetch("status.toml"))["recovered"].as_bool(),
            Some(true)
        );
        assert_idempotent_fsck(&root);
    }
}

#[test]
fn live_history_exists_preserves_committed_and_abort_decisions_until_repair() {
    for aborted in [false, true] {
        let root = fixture();
        let mut cmd = command(&root, true, TXN);
        cmd.env("CPF_STORAGE_PAUSE_AT", "fetch.before_history")
            .env(
                "CPF_FETCH_EXPECT_OUTCOME",
                if aborted { "failed" } else { "committed" },
            )
            .env("CPF_FETCH_EXPECT_FINDING", "history_blocked");
        if aborted {
            cmd.env("CPF_STORAGE_FETCH_FAULTS", "catalog=io");
        }
        let mut child = spawn(&root, &mut cmd);
        paused(&root, &mut child, "CPF-PAUSED fetch.before_history");
        let path = fetch(&format!("txn-{TXN}.toml"));
        let blocker = b"schema=2\nfuture='user planted'\n";
        write(&root, &path, blocker);
        let catalog = bytes(&root, &problem("tests.toml"));
        release(&root, "fetch.before_history");
        wait(&root, child, true);
        assert_eq!(bytes(&root, &path).unwrap(), blocker);
        assert!(root.path(fetch("journal.toml")).exists());
        assert_eq!(bytes(&root, &problem("tests.toml")), catalog);
        let status = document(&root, &fetch("status.toml"));
        assert_eq!(
            status["outcome"].as_str(),
            Some(if aborted { "failed" } else { "committed" })
        );
        assert!(
            status["finding"]
                .as_array_of_tables()
                .unwrap()
                .iter()
                .any(|f| f["kind"].as_str() == Some("history_blocked"))
        );
        fs::rename(root.path(&path), root.path("blocked-history.toml")).unwrap();
        recover_via_fsck(&root);
        assert_eq!(bytes(&root, "blocked-history.toml").unwrap(), blocker);
        assert_eq!(
            document(&root, &path)["outcome"].as_str(),
            Some("committed")
        );
        assert_eq!(
            document(&root, &problem("tests.toml"))["fetch"]["txn"].as_str(),
            Some(TXN)
        );
        assert_clean(&root);
        assert_idempotent_fsck(&root);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn committed_fetch_with_pending_sample_link_cleanup_recovers_without_republication() {
    let root = fixture();
    let child = spawn(
        &root,
        command(&root, true, TXN)
            .env("CPF_STORAGE_FETCH_FAULTS", "publish#1=link+cleanup")
            .env("CPF_FETCH_EXPECT_OUTCOME", "committed"),
    );
    wait(&root, child, true);
    assert!(!root.path(fetch("journal.toml")).exists());
    let before = bytes(&root, &problem("tests.toml"));
    let history = histories(&root);
    let files = tree(&root.path(problem("tests")));
    assert_eq!(
        files.keys().filter(|s| s.starts_with(".cpf-tmp-")).count(),
        1
    );
    maintenance(&root, &["fsck", "--apply"]);
    assert_eq!(bytes(&root, &problem("tests.toml")), before);
    assert_eq!(histories(&root), history);
    assert_eq!(tree(&root.path(problem("tests"))).len(), files.len() - 1);
    assert_eq!(
        bytes(&root, &problem("tests/sample-1.r2.in")).unwrap(),
        b"new input 1\n"
    );
    assert_clean(&root);
}

#[test]
fn metadata_refetch_preserves_updated_at() {
    for field in [
        "",
        "updated_at   =   '2026-01-01' # date spelling\n",
        "updated_at = '2026-01-01T00:00:00Z' # seconds spelling\n",
    ] {
        let root = fixture();
        let before = String::from_utf8(bytes(&root, &problem("problem.toml")).unwrap()).unwrap();
        write(
            &root,
            &problem("problem.toml"),
            before.replace(
                "title='Old' # retained\n",
                &format!("title='Old' # retained\n{field}"),
            ),
        );
        run(&root);
        let status = document(&root, &fetch("status.toml"));
        assert_eq!(status["outcome"].as_str(), Some("committed"));
        let metadata_conflicts = status
            .get("finding")
            .and_then(Item::as_array_of_tables)
            .map_or(0, |findings| {
                findings
                    .iter()
                    .filter(|finding| {
                        finding["kind"]
                            .as_str()
                            .is_some_and(|kind| kind.starts_with("metadata_conflict"))
                    })
                    .count()
            });
        assert_eq!(metadata_conflicts, 0);
        let after = String::from_utf8(bytes(&root, &problem("problem.toml")).unwrap()).unwrap();
        assert_eq!(
            document(&root, &problem("problem.toml"))["problem"]["title"].as_str(),
            Some("New")
        );
        if field.is_empty() {
            assert!(
                document(&root, &problem("problem.toml"))["problem"]
                    .get("updated_at")
                    .is_none()
            );
        } else {
            assert!(after.contains(field), "{after}");
        }
        maintenance(&root, &["tag", ID, "upsolve"]);
        assert_eq!(
            document(&root, &problem("problem.toml"))["problem"]["updated_at"].as_str(),
            Some("2026-11-23T10:15:00.000Z")
        );
    }
}
