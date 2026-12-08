use super::*;

#[test]
fn creation_revalidation_keeps_a_problem_added_during_the_download() {
    let root = Scenario::C.fixture();
    let lock = root.lock();
    let attempt = Attempt::prepare(&lock, ID, TIME).unwrap();
    let local = format!("schema=1\n[problem]\nid='local:{NAME}'\n");
    write(&root, &problem("problem.toml"), &local);
    write(
        &root,
        &problem("tests/sample-1.in"),
        b"unregistered user input",
    );
    let out = attempt.finish(&lock, Ok(parsed()), TIME);
    assert_eq!(out.outcome, "conflict", "{out:?}");
    assert!(out.findings.iter().any(|f| f == "base_changed"));
    assert!(out.txn.is_none());
    assert_eq!(
        bytes(&root, &problem("problem.toml")).unwrap(),
        local.as_bytes()
    );
    assert_eq!(
        bytes(&root, &problem("tests/sample-1.in")).unwrap(),
        b"unregistered user input"
    );
    assert!(histories(&root).is_empty());
    assert_clean(&root);
}

#[test]
fn staged_creation_collision_aborts_without_publishing_or_deleting_user_files() {
    let root = Scenario::C.fixture();
    let mut child = spawn(
        &root,
        Scenario::C
            .command(&root, TXN)
            .env("CPF_FETCH_EXPECT_FAILED", "1")
            .env("CPF_STORAGE_PAUSE_AT", "fetch.before_problem_publish"),
    );
    paused(&root, &mut child, "CPF-PAUSED fetch.before_problem_publish");
    let local = format!("schema=1\n[problem]\nid='local:{NAME}'\n");
    write(&root, &problem("problem.toml"), &local);
    write(&root, &problem("tests/sample-1.in"), b"user file");
    fs::write(
        root.path("fetch.before_problem_publish.release"),
        b"release",
    )
    .unwrap();
    wait(&root, child, true);
    assert_eq!(
        bytes(&root, &problem("problem.toml")).unwrap(),
        local.as_bytes()
    );
    assert_eq!(
        bytes(&root, &problem("tests/sample-1.in")).unwrap(),
        b"user file"
    );
    assert!(!root.path(problem("tests.toml")).exists());
    assert!(histories(&root).is_empty());
    assert_eq!(
        document(&root, &fetch("status.toml"))["outcome"].as_str(),
        Some("failed")
    );
    assert_clean(&root);
    assert_idempotent_fsck(&root);
}

#[test]
fn corrupt_scratch_prevents_the_entire_creation() {
    let root = Scenario::C.fixture();
    let mut child = spawn(
        &root,
        Scenario::C
            .command(&root, TXN)
            .env("CPF_FETCH_EXPECT_FAILED", "1")
            .env("CPF_FETCH_EXPECT_REASON", "hash mismatch")
            .env("CPF_STORAGE_PAUSE_AT", "fetch.downloaded"),
    );
    paused(&root, &mut child, "CPF-PAUSED fetch.downloaded");
    write(
        &root,
        &format!(".cpforge/downloads/{TXN}/1.in"),
        b"corrupt download",
    );
    fs::write(root.path("fetch.downloaded.release"), b"release").unwrap();
    wait(&root, child, true);
    assert!(!root.path(format!("problems/{NAME}")).exists());
    assert!(histories(&root).is_empty());
    assert_clean(&root);
}

#[test]
fn creation_uses_preflight_template_bytes_and_records_the_creating_command() {
    let root = Scenario::C.fixture();
    write(&root, "cpforge.toml", b"schema=1\ndefault_language='cpp'\n[languages.cpp]\nsources=['src/main.cpp']\ntemplate={path='template.cpp'}\n");
    write(&root, "template.cpp", b"// template before preflight\n");
    let mut child = spawn(
        &root,
        Scenario::C
            .command(&root, TXN)
            .env("CPF_STORAGE_PAUSE_AT", "fetch.journal_published"),
    );
    paused(&root, &mut child, "CPF-PAUSED fetch.journal_published");
    write(&root, "template.cpp", b"// edited after preflight\n");
    fs::write(root.path("fetch.journal_published.release"), b"release").unwrap();
    wait(&root, child, true);
    assert_eq!(
        bytes(&root, &problem("src/main.cpp")).unwrap(),
        b"// template before preflight\n"
    );
    let doc = document(&root, &problem("problem.toml"));
    assert_eq!(
        doc["problem"]["created_at"].as_str(),
        Some("2026-11-23T10:15:00.000Z")
    );
    assert!(doc.get("config").is_none()); // Default language stays inherited.
    let created = doc["files"]["created"].as_array().unwrap();
    assert_eq!(created.len(), 1);
    let created = created.get(0).unwrap().as_inline_table().unwrap();
    assert_eq!(created.get("path").unwrap().as_str(), Some("src/main.cpp"));
    assert_eq!(created.get("command").unwrap().as_str(), Some("fetch"));
    assert_clean(&root);
}

#[test]
fn creation_reconciliation_never_reapplies_metadata() {
    for point in [
        "dir_noclobber.renamed",
        "fetch.problem_published",
        "fetch.history_published",
    ] {
        let root = Scenario::C.fixture();
        let cell = cells_for(Scenario::C)
            .into_iter()
            .find(|cell| cell.point == point)
            .unwrap();
        killed_for(&root, Scenario::C, &cell);
        let mut doc = document(&root, &problem("problem.toml"));
        doc["problem"]["title"] = value("User title after publication");
        write(&root, &problem("problem.toml"), doc.to_string());
        let before = tree(&root.path("problems"));
        recover_via_fsck(&root);
        assert_eq!(tree(&root.path("problems")), before);
        assert_eq!(
            document(&root, &fetch("status.toml"))["outcome"].as_str(),
            Some("committed")
        );
        assert_idempotent_fsck(&root);
    }
}

#[test]
fn template_collisions_are_refused_before_the_journal() {
    for destination in [
        "tests.toml",
        "tests/sample-1.in",
        "tests/sample-1.ans",
        "tests",
    ] {
        let root = Scenario::C.fixture();
        write(
            &root,
            "cpforge.toml",
            format!(
                "schema=1\ndefault_language='cpp'\n[languages.cpp]\nsources=['{destination}']\ntemplate={{path='template.cpp'}}\n"
            ),
        );
        write(&root, "template.cpp", b"// template\n");
        let child = spawn(
            &root,
            Scenario::C
                .command(&root, TXN)
                .env("CPF_FETCH_EXPECT_REFUSED", "1"),
        );
        wait(&root, child, true);
        assert!(!root.path(format!("problems/{NAME}")).exists());
        assert!(histories(&root).is_empty());
        assert!(
            document(&root, &fetch("status.toml"))["finding"]
                .as_array_of_tables()
                .unwrap()
                .iter()
                .any(|f| f["kind"].as_str()
                    == Some("template destination collides with fetch files"))
        );
        assert_clean(&root);
    }
}

#[test]
fn parsed_url_and_kind_bounds_precede_publication() {
    for field in ["url", "kind"] {
        for multibyte in [false, true] {
            for overflow in [false, true] {
                let root = Scenario::C.fixture();
                let lock = root.lock();
                let attempt = Attempt::prepare(&lock, ID, TIME).unwrap();
                let mut parsed = parsed();
                let cap = if field == "url" { 2048 } else { 64 };
                let prefix = if field == "url" { URL } else { "" };
                let remaining = cap - prefix.len();
                let text = if multibyte {
                    format!(
                        "{prefix}{}{}",
                        "é".repeat(remaining / 2),
                        "x".repeat(remaining % 2)
                    )
                } else {
                    format!("{prefix}{}", "x".repeat(remaining))
                } + if overflow { "x" } else { "" };
                assert_eq!(text.len(), cap + usize::from(overflow));
                if field == "url" {
                    parsed.url = text.clone();
                } else {
                    parsed.kind = Some(text.clone());
                }
                let out = attempt.finish(&lock, Ok(parsed), TIME);
                assert_eq!(
                    out.outcome,
                    if overflow { "failed" } else { "committed" },
                    "{out:?}"
                );
                if overflow {
                    assert_eq!(out.findings, ["invalid adapter result"]);
                    assert_eq!(out.txn, None);
                    assert!(!root.path(format!("problems/{NAME}")).exists());
                    assert!(histories(&root).is_empty());
                    let status = document(&root, &fetch("status.toml"));
                    assert_eq!(status["outcome"].as_str(), Some("failed"));
                    assert_eq!(
                        status["finding"][0]["kind"].as_str(),
                        Some("invalid adapter result")
                    );
                    assert_eq!(tree(&root.path(format!(".cpforge/fetch/{NAME}"))).len(), 1);
                } else {
                    let doc = document(&root, &problem("problem.toml"));
                    assert_eq!(doc["problem"][field].as_str(), Some(text.as_str()));
                    assert_eq!(histories(&root).len(), 1);
                    assert_eq!(
                        bytes(&root, &problem("tests/sample-1.in")).unwrap(),
                        b"new input 1\n"
                    );
                    assert_eq!(
                        bytes(&root, &problem("tests/sample-1.ans")).unwrap(),
                        b"new answer 1\n"
                    );
                }
                assert_clean(&root);
            }
        }
    }
}
