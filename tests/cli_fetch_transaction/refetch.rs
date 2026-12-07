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
fn save_after_last_rehash_exercises_the_documented_remaining_race() {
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
