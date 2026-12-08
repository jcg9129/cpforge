use super::*;

#[test]
fn only_selected_fetch_and_applying_fsck_reconcile_journals() {
    let root = Scenario::M.fixture();
    let cell = cells_for(Scenario::M)
        .into_iter()
        .find(|c| c.point == "fetch.journal_published")
        .unwrap();
    killed_for(&root, Scenario::M, &cell);
    let original = tree(&root.path(format!(".cpforge/fetch/{NAME}")));
    let problem_before = tree(&root.path("problems"));
    {
        let lock = root.lock();
        drop(lock.acquire("unrelated locked operation").unwrap());
        // Preparing another problem must leave this one's journal undecided.
        drop(Attempt::prepare(&lock, "atcoder:abc400_b", TIME).unwrap());
    }
    maintenance(&root, &["clean", "--apply"]);
    maintenance(&root, &["fsck"]);
    assert!(
        fs::read_to_string(root.path("driver.log"))
            .unwrap()
            .contains("fetch_incomplete: pending")
    );
    assert_eq!(tree(&root.path("problems")), problem_before);
    assert_eq!(tree(&root.path(format!(".cpforge/fetch/{NAME}"))), original);

    // A second valid intent proves that fetch is scoped to its own problem,
    // whereas applying fsck visits every journal.
    let mut second = document(&root, &problem("problem.toml"));
    second["problem"]["id"] = value("atcoder:abc400_b");
    let second_bytes = second.to_string();
    write(
        &root,
        "problems/atcoder-abc400_b/problem.toml",
        &second_bytes,
    );
    write(
        &root,
        "problems/atcoder-abc400_b/tests.toml",
        bytes(&root, &problem("tests.toml")).unwrap(),
    );
    let mut journal = document(&root, &fetch("journal.toml"));
    journal["identity"] = value("atcoder:abc400_b");
    journal["base"]["problem"] = value(hash(second_bytes.as_bytes()));
    let second_journal = journal.to_string();
    let second_path = ".cpforge/fetch/atcoder-abc400_b/journal.toml";
    write(&root, second_path, &second_journal);
    // Download bases refer to real files even in this hand-made fixture.
    for (path, bytes) in tree(&root.path(problem("tests"))) {
        write(
            &root,
            &format!("problems/atcoder-abc400_b/tests/{path}"),
            bytes,
        );
    }
    let mut child = spawn(
        &root,
        Scenario::M
            .command(&root, NEXT)
            .env("CPF_STORAGE_PAUSE_AT", "fetch.after_reconcile"),
    );
    paused(&root, &mut child, "CPF-PAUSED fetch.after_reconcile");
    assert!(!root.path(fetch("journal.toml")).exists());
    assert_eq!(
        bytes(&root, second_path).unwrap(),
        second_journal.as_bytes()
    );
    assert_eq!(
        document(&root, "problems/atcoder-abc400_b/problem.toml")["problem"]["title"].as_str(),
        Some("Old")
    );
    fs::write(root.path("fetch.after_reconcile.release"), b"release").unwrap();
    wait(&root, child, true);
    maintenance(&root, &["fsck", "--apply"]);
    assert!(!root.path(second_path).exists());
    assert_eq!(
        document(&root, "problems/atcoder-abc400_b/problem.toml")["problem"]["title"].as_str(),
        Some("New")
    );
    let history = document(
        &root,
        &format!(".cpforge/fetch/atcoder-abc400_b/txn-{TXN}.toml"),
    );
    assert_eq!(history["identity"].as_str(), Some("atcoder:abc400_b"));
    assert_eq!(history["outcome"].as_str(), Some("committed"));
    assert_eq!(
        document(&root, ".cpforge/fetch/atcoder-abc400_b/status.toml")["recovered"].as_bool(),
        Some(true)
    );
    assert_idempotent_fsck(&root);
}

#[test]
fn maintenance_during_transaction_network_phase_preserves_live_area_and_reclaims_dead_fetch() {
    let reference = fixture();
    run(&reference);
    for dead in [false, true] {
        let root = fixture();
        let initial_catalog = bytes(&root, &problem("tests.toml"));
        let initial_metadata = bytes(&root, &problem("problem.toml"));
        let initial_tests = tree(&root.path(problem("tests")));
        let mut child = spawn(
            &root,
            command(&root, true, TXN).env("CPF_STORAGE_PAUSE_AT", "fetch.downloaded"),
        );
        paused(&root, &mut child, "CPF-PAUSED fetch.downloaded");
        let parent = root.path(".cpforge/downloads");
        let areas: Vec<_> = fs::read_dir(&parent)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(areas.len(), 1);
        let area = &areas[0];
        assert_eq!(area.file_name().unwrap(), TXN);
        let fsck = spawn_logged(
            &root,
            command(&root, false, NEXT).args(["--config", "user.toml", "fsck", "--apply"]),
            "fsck.log",
        );
        let clean = spawn_logged(
            &root,
            command(&root, false, NEXT).args(["--config", "user.toml", "clean", "--apply"]),
            "clean.log",
        );
        wait_logged(&root, fsck, true, "fsck.log");
        wait_logged(&root, clean, true, "clean.log");
        assert!(matches!(
            cpforge::storage::job::probe(area),
            cpforge::storage::job::ProbeOutcome::Held
        ));
        for (index, pair) in parsed().samples.iter().enumerate() {
            for (extension, bytes) in ["in", "ans"].into_iter().zip(pair) {
                assert_eq!(
                    fs::read(area.join(format!("{}.{extension}", index + 1))).unwrap(),
                    *bytes
                );
            }
        }
        assert_eq!(bytes(&root, &problem("tests.toml")), initial_catalog);
        assert_eq!(bytes(&root, &problem("problem.toml")), initial_metadata);
        assert_eq!(tree(&root.path(problem("tests"))), initial_tests);
        assert!(!root.path(fetch("journal.toml")).exists());
        if dead {
            child.kill().unwrap();
            wait(&root, child, false);
            maintenance(&root, &["clean", "--apply"]);
            assert!(!area.exists());
            assert!(histories(&root).is_empty());
        } else {
            fs::write(root.path("fetch.downloaded.release"), b"release").unwrap();
            wait(&root, child, true);
            assert_eq!(
                tree(&root.path("problems")),
                tree(&reference.path("problems"))
            );
            assert_eq!(histories(&root), histories(&reference));
        }
        assert_eq!(fs::read_dir(parent).unwrap().count(), 0);
        assert_clean(&root);
    }
}

#[test]
fn transaction_fsync_trace_orders_publications_and_never_flushes_downloads() {
    let root = fixture();
    let trace = root.path("fsync.tsv");
    let child = spawn(
        &root,
        command(&root, true, TXN).env("CPF_STORAGE_FSYNC_TRACE", &trace),
    );
    wait(&root, child, true);
    let text = fs::read_to_string(trace).unwrap();
    let rows: Vec<_> = text
        .lines()
        .map(|line| {
            let (operation, path) = line.split_once('\t').unwrap();
            let relative = Path::new(path).strip_prefix(&root.0).unwrap();
            let path = relative
                .components()
                .map(|c| c.as_os_str().to_str().unwrap())
                .collect::<Vec<_>>()
                .join("/");
            (operation, path)
        })
        .collect();
    assert!(!rows.is_empty());
    assert!(
        rows.iter()
            .all(|(_, p)| !p.split('/').any(|c| c == "downloads" || c == "staging"))
    );
    let renames: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, (op, _))| *op == "rename")
        .map(|(i, (_, path))| (i, path.clone()))
        .collect();
    let mut expected = vec![fetch("journal.toml")];
    expected.extend(PLANNED.iter().map(|name| problem(&format!("tests/{name}"))));
    expected.extend([
        problem("tests.toml"),
        fetch("journal.toml"),
        problem("problem.toml"),
        fetch(&format!("txn-{TXN}.toml")),
        fetch("status.toml"),
    ]);
    assert_eq!(
        renames
            .iter()
            .map(|(_, path)| path.clone())
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        rows.iter().filter(|(op, _)| *op == "file_sync").count(),
        renames.len()
    );
    let mut previous_rename = None;
    for (index, path) in &renames {
        let start = previous_rename.map_or(0, |i| i + 1);
        let syncs: Vec<_> = rows[start..*index]
            .iter()
            .filter(|(op, _)| *op == "file_sync")
            .collect();
        assert_eq!(syncs.len(), 1, "sync before {path}: {rows:?}");
        assert_eq!(Path::new(&syncs[0].1).parent(), Path::new(path).parent());
        assert!(
            Path::new(&syncs[0].1)
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(".cpf-tmp-")
        );
        previous_rename = Some(*index);
    }
    let unlink = rows
        .iter()
        .position(|(op, path)| *op == "unlink" && *path == fetch("journal.toml"))
        .unwrap();
    assert_eq!(rows.iter().filter(|(op, _)| *op == "unlink").count(), 1);
    #[cfg(unix)]
    {
        // Each rename is followed by its parent sync before any subsequent
        // publication. This includes both journal writes and the last sample.
        for (position, (index, path)) in renames.iter().enumerate() {
            let end = renames.get(position + 1).map_or(unlink, |(i, _)| *i);
            let parent = Path::new(path).parent().unwrap();
            assert!(
                rows[index + 1..end]
                    .iter()
                    .any(|(op, p)| *op == "dir_sync" && Path::new(p) == parent),
                "directory sync for {path}: {rows:?}"
            );
        }
        assert_eq!(
            rows[unlink + 1],
            ("dir_sync", format!(".cpforge/fetch/{NAME}"))
        );
    }
    #[cfg(windows)]
    {
        assert!(rows.iter().all(|(op, _)| *op != "dir_sync"), "{rows:?}");
        assert!(renames.last().unwrap().0 < unlink);
    }
    assert_clean(&root);
}

#[test]
fn fetch_mutations_exclude_other_writers_through_finish() {
    use cpforge::storage::{ErrorKind, LockOptions};
    for barrier in [
        "fetch.area_created",
        "fetch.prepared",
        "fetch.revalidated",
        "fetch.journal_published",
        "fetch.before_publish#1",
        "fetch.before_publish#2",
        "fetch.before_publish#3",
        "fetch.before_publish#4",
        "fetch.before_publish#5",
        "fetch.before_publish#6",
        "fetch.file_published#1",
        "fetch.file_published#2",
        "fetch.file_published#3",
        "fetch.file_published#4",
        "fetch.file_published#5",
        "fetch.file_published#6",
        "fetch.files_published",
        "fetch.before_catalog_read",
        "fetch.catalog_validated",
        "fetch.catalog_committed",
        "fetch.before_metadata",
        "fetch.metadata_prepared",
        "fetch.metadata_validated",
        "fetch.metadata_committed",
        "fetch.before_history",
        "fetch.history_published",
        "fetch.status_replaced",
        "fetch.before_unlink",
        "fetch.journal_unlinked",
        "fetch.journal_removed",
        "fetch.area_renamed",
    ] {
        let root = fixture();
        write(&root, "competing.in", b"competing input\0\r\n");
        write(&root, "competing.ans", b"competing answer\r\n");
        let preparing = matches!(barrier, "fetch.area_created" | "fetch.prepared");
        let mut cmd = command(&root, true, TXN);
        if preparing {
            // Preparation releases the lock for the network phase. Hold that
            // phase until the waiting writer commits, then require revalidation
            // to detect the changed base rather than racing to reacquire.
            cmd.env("CPF_STORAGE_PAUSE_AT", format!("{barrier},fetch.network"))
                .env("CPF_FETCH_EXPECT_CONFLICT", "1")
                .env("CPF_FETCH_EXPECT_REASON", "base_changed");
        } else {
            cmd.env("CPF_STORAGE_PAUSE_AT", barrier);
        }
        let mut child = spawn(&root, &mut cmd);
        paused(&root, &mut child, &format!("CPF-PAUSED {barrier}"));
        let catalog = bytes(&root, &problem("tests.toml"));
        let files = tree(&root.path(problem("tests")));
        let lock = root.lock(); // This process opens its own OS handle.
        let error = lock
            .acquire_with_options(
                "independent fetch lock probe",
                LockOptions {
                    timeout: Duration::ZERO,
                    ..LockOptions::default()
                },
            )
            .unwrap_err();
        assert!(matches!(error.kind, ErrorKind::Busy { .. }), "{error:?}");
        let writer = spawn_logged(
            &root,
            command(&root, false, NEXT).args([
                "--config",
                "user.toml",
                "--problem",
                ID,
                "test",
                "add",
                "--input",
                "competing.in",
                "--answer",
                "competing.ans",
            ]),
            "writer.log",
        );
        let mut writer = writer;
        // Give the other process a chance to attempt acquisition while the
        // explicit independent probe above proves the actual exclusion.
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            writer.try_wait().unwrap(),
            None,
            "{barrier}: {}",
            fs::read_to_string(root.path("writer.log")).unwrap()
        );
        assert_eq!(bytes(&root, &problem("tests.toml")), catalog, "{barrier}");
        assert_eq!(tree(&root.path(problem("tests"))), files, "{barrier}");
        fs::write(root.path(format!("{barrier}.release")), b"release").unwrap();
        let committed_txn = if preparing {
            paused(&root, &mut child, "CPF-PAUSED fetch.network");
            wait_logged(&root, writer, true, "writer.log");
            let after_writer = bytes(&root, &problem("tests.toml"));
            let tests_after_writer = tree(&root.path(problem("tests")));
            let doc = document(&root, &problem("tests.toml"));
            assert_eq!(doc["fetch"]["txn"].as_str(), Some(OLD));
            assert_eq!(doc["test"].as_array_of_tables().unwrap().len(), 3);
            fs::write(root.path("fetch.network.release"), b"release").unwrap();
            wait(&root, child, true);
            assert_eq!(bytes(&root, &problem("tests.toml")), after_writer);
            assert_eq!(tree(&root.path(problem("tests"))), tests_after_writer);
            assert!(histories(&root).is_empty());
            assert_clean(&root);
            let retry = spawn(&root, &mut command(&root, true, NEXT));
            wait(&root, retry, true);
            NEXT
        } else {
            wait(&root, child, true);
            wait_logged(&root, writer, true, "writer.log");
            TXN
        };
        let catalog = document(&root, &problem("tests.toml"));
        assert_eq!(catalog["fetch"]["txn"].as_str(), Some(committed_txn));
        assert_eq!(catalog["test"].as_array_of_tables().unwrap().len(), 4);
        assert_eq!(
            bytes(&root, &problem("tests/custom-1.in")).unwrap(),
            b"competing input\0\r\n"
        );
        assert_eq!(
            bytes(&root, &problem("tests/custom-1.ans")).unwrap(),
            b"competing answer\r\n"
        );
        assert_eq!(
            document(&root, &fetch(&format!("txn-{committed_txn}.toml")))["outcome"].as_str(),
            Some("committed")
        );
        drop(lock.acquire("writer after fetch release").unwrap());
        assert_clean(&root);
    }
}
