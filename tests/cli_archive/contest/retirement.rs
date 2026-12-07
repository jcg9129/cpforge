//! Contest retirement rows run through the real binary on every supported OS.
use super::*;
use crate::retirement::transactions;

fn command(f: &Fixture, mode: &str) -> Command {
    let mut c = f.command(&[
        "archive",
        "contest:c",
        "--cleanup",
        mode,
        "--apply",
        "--json",
    ]);
    c.arg("--to").arg(&f.archive.0);
    #[cfg(feature = "storage-test-hooks")]
    if mode == "trash" {
        let trash = f.path("test-trash");
        fs::create_dir_all(&trash).unwrap();
        c.env("CPF_STORAGE_TRASH_BACKEND", "success")
            .env("CPF_STORAGE_TRASH_DIR", trash);
    }
    c
}

fn retired(f: &Fixture) {
    assert!(!f.path("contests/c").exists());
    for dir in ORDER {
        assert!(!f.path(&format!("problems/{dir}")).exists(), "{dir}");
    }
    assert!(transactions(f).is_empty());
    verified(f, &contests(f)[0]);
}

#[test]
fn contest_retirement_finishes_cleanup_and_never_moves_contest_side_trees() {
    #[cfg(feature = "storage-test-hooks")]
    let modes = ["quarantine", "delete", "trash"];
    #[cfg(not(feature = "storage-test-hooks"))]
    let modes = ["quarantine", "delete"];
    for mode in modes {
        let f = fixture();
        let contest = fs::read(f.path("contests/c/contest.toml")).unwrap();
        crate::retirement::sides(&f);
        f.write(
            ".cpforge/state.toml",
            "schema=1\ncurrent_problem='local:p'\n",
        );
        // A contest directory named c has no ownership of problem c's side trees.
        for side in ["fetch", "submit", "facts"] {
            f.write(&format!(".cpforge/{side}/c/user.txt"), b"unrelated bytes");
        }
        let result = output(command(&f, mode), 0).1;
        assert_eq!(result["contest"]["retired"], true);
        for (index, outcome) in result["problems"].as_array().unwrap().iter().enumerate() {
            assert_eq!(outcome["problem"], format!("local:{}", ORDER[index]));
            assert_eq!(outcome["retirement"], "retired");
            assert_eq!(outcome["cleanup"]["state"], "complete");
            assert_eq!(outcome["selection_cleared"], ORDER[index] == "p");
        }
        retired(&f);
        for side in ["fetch", "submit", "facts"] {
            assert_eq!(
                fs::read(f.path(&format!(".cpforge/{side}/c/user.txt"))).unwrap(),
                b"unrelated bytes"
            );
            assert!(!f.path(&format!(".cpforge/{side}/p")).exists());
        }
        assert_eq!(
            fs::read(contests(&f)[0].join("contest").join("contest.toml")).unwrap(),
            contest
        );
        let state = fs::read_to_string(f.path(".cpforge/state.toml")).unwrap();
        assert!(!state.contains("current_problem"));
        if mode == "quarantine" {
            let entries = fs::read_dir(f.path(".cpforge/quarantine")).unwrap();
            let records: Vec<Value> = entries
                .map(|e| {
                    serde_json::from_slice(
                        &fs::read(e.unwrap().path().join("record.json")).unwrap(),
                    )
                    .unwrap()
                })
                .collect();
            assert_eq!(records.len(), 5);
            assert!(records.iter().any(|r| {
                r["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|i| i["tree"] == "contest")
            }));
            let listed = f.command(&["quarantine", "ls"]).output().unwrap();
            assert_eq!(listed.status.code(), Some(0), "{listed:?}");
            let text = String::from_utf8(listed.stdout).unwrap();
            assert_eq!(text.lines().count(), 5);
            assert!(
                text.lines().all(|line| line.contains("state=ready")),
                "{text}"
            );
        }
    }
}

#[test]
fn member_in_two_contests_stays_active_and_the_archived_contest_retires() {
    // AR-9.02: keep the shared member selected, and preserve both contest records.
    let f = fixture();
    f.write(
        "contests/other/contest.toml",
        "schema=1\n[[problem]]\nid='local:d'\n",
    );
    f.write(
        ".cpforge/state.toml",
        "schema=1\ncurrent_problem='local:d'\n",
    );
    let shared = snapshot(&f.path("problems/d"));
    let other = snapshot(&f.path("contests/other"));
    let state = fs::read(f.path(".cpforge/state.toml")).unwrap();
    let mut plan = command(&f, "quarantine");
    // The apply report must agree with the planned membership exception.
    plan.args(["--on-existing", "error"]);
    let result = output(plan, 9).1;
    assert_eq!(result["problems"][0]["reason"], "member_of_active_contest");
    assert_eq!(result["problems"][0]["retirement"], "snapshot_only");
    assert!(result["problems"][0]["cleanup"].is_null());
    assert_eq!(result["contest"]["retired"], true);
    assert_eq!(snapshot(&f.path("problems/d")), shared);
    assert_eq!(snapshot(&f.path("contests/other")), other);
    assert_eq!(fs::read(f.path(".cpforge/state.toml")).unwrap(), state);
    for dir in &ORDER[1..] {
        assert!(!f.path(&format!("problems/{dir}")).exists());
    }
    assert!(transactions(&f).is_empty());
    verified(&f, &contests(&f)[0]);
}

#[test]
fn contest_and_member_can_have_the_same_directory_name() {
    let f = fixture();
    f.write(
        "problems/c/problem.toml",
        BASE.replace("local:p", "local:c"),
    );
    f.write("problems/c/main.cpp", b"member c bytes");
    let contest = fs::read_to_string(f.path("contests/c/contest.toml"))
        .unwrap()
        .replace("id='local:a'", "id='local:c'");
    f.write("contests/c/contest.toml", &contest);
    let result = output(command(&f, "quarantine"), 0).1;
    assert_eq!(result["problems"][3]["problem"], "local:c");
    assert_eq!(result["problems"][3]["retirement"], "retired");
    assert_eq!(result["contest"]["retired"], true);
    assert!(!f.path("problems/c").exists());
    assert!(!f.path("contests/c").exists());
    assert!(f.path("problems/a").is_dir());
    assert!(transactions(&f).is_empty());
}

#[test]
fn remote_contest_quarantine_preserves_identity_and_derived_directory_name() {
    let f = fixture();
    // S §2.1 binds the remote identity to its derived directory name.
    fs::rename(f.path("contests/c"), f.path("contests/atcoder-abc100")).unwrap();
    let original = fs::read_to_string(f.path("contests/atcoder-abc100/contest.toml")).unwrap();
    f.write(
        "contests/atcoder-abc100/contest.toml",
        format!("{original}\n[contest]\nid='atcoder:abc100'\n"),
    );
    f.write(
        ".cpforge/state.toml",
        "schema=1\ncurrent_problem='local:unrelated'\n",
    );
    let state = fs::read(f.path(".cpforge/state.toml")).unwrap();
    let mut archive = f.command(&[
        "archive",
        "contest:atcoder-abc100",
        "--cleanup",
        "quarantine",
        "--apply",
        "--json",
    ]);
    archive.arg("--to").arg(&f.archive.0);
    let result = output(archive, 0).1;
    assert_eq!(result["contest"]["retired"], true);
    assert!(!f.path("contests/atcoder-abc100").exists());
    assert_eq!(fs::read(f.path(".cpforge/state.toml")).unwrap(), state);
    assert!(transactions(&f).is_empty());
    let listed = f.command(&["quarantine", "ls"]).output().unwrap();
    assert_eq!(listed.status.code(), Some(0), "{listed:?}");
    let text = String::from_utf8(listed.stdout).unwrap();
    assert_eq!(text.lines().count(), 5);
    assert!(
        text.lines().all(|line| line.contains("state=ready")),
        "{text}"
    );
    assert!(text.contains("origin=atcoder:abc100"), "{text}");
    let record = fs::read_dir(f.path(".cpforge/quarantine"))
        .unwrap()
        .map(|entry| {
            serde_json::from_slice::<Value>(
                &fs::read(entry.unwrap().path().join("record.json")).unwrap(),
            )
            .unwrap()
        })
        .find(|record| record["origin"]["identity"] == "atcoder:abc100")
        .expect("remote contest quarantine record");
    assert_eq!(record["origin"]["dir"], "atcoder-abc100");
}

#[cfg(feature = "storage-test-hooks")]
mod hooks {
    use super::*;
    use crate::cleanup::at_command;
    use crate::recovery::{abort, resume, rule_r};

    fn run(f: &Fixture) -> PathBuf {
        transactions(f)
            .into_iter()
            .find(|p| crate::retirement::journal(p)["kind"].as_str() == Some("contest_run"))
            .unwrap()
    }

    #[test]
    fn uncertain_publication_keeps_every_active_tree_and_creates_no_run() {
        let f = fixture();
        let before = snapshot(&f.workspace.0);
        let mut c = command(&f, "quarantine");
        c.env("CPF_STORAGE_ARCHIVE_FAULT", "uncertain");
        let result = output(c, 9).1;
        assert_eq!(result["contest"]["retired"], false);
        assert!(
            result["problems"]
                .as_array()
                .unwrap()
                .iter()
                .all(|outcome| outcome["reason"] == "snapshot_durability_uncertain")
        );
        assert_eq!(snapshot(&f.workspace.0), before);
        assert!(transactions(&f).is_empty());
        verified(&f, &contests(&f)[0]);
    }

    #[test]
    fn marked_members_can_retire_after_an_interrupted_snapshot_phase() {
        let f = fixture();
        abort(command(&f, "quarantine"), "archive.member_marked#2");
        let contest = contests(&f)[0].clone();
        let markers = snapshot(&contest.join("members"));
        output(command(&f, "quarantine"), 0);
        retired(&f);
        assert_eq!(contests(&f), vec![contest.clone()]);
        for (path, expected) in markers {
            assert_eq!(snapshot(&contest.join("members"))[&path], expected);
        }
    }

    #[test]
    fn reused_member_and_contest_snapshots_quarantine_unsnapshotted_bytes() {
        for mode in ["delete", "trash", "quarantine"] {
            let f = fixture();
            abort(command(&f, mode), "archive.member_marked#1");
            let contest = contests(&f)[0].clone();
            let markers = snapshot(&contest.join("members"));
            f.write("problems/d/main.cpp", b"edited after member snapshot");
            f.write("problems/d/new.txt", b"new member bytes");
            f.write("contests/c/notes.md", b"edited after contest snapshot");
            f.write("contests/c/new.txt", b"new contest bytes");

            output(command(&f, mode), 0);
            retired(&f);
            assert_eq!(contests(&f), vec![contest.clone()]);
            for (path, expected) in markers {
                assert_eq!(snapshot(&contest.join("members"))[&path], expected);
            }
            for (dir, tree, edited, expected, added) in [
                (
                    "d",
                    "problem",
                    "main.cpp",
                    b"edited after member snapshot".as_slice(),
                    b"new member bytes".as_slice(),
                ),
                (
                    "c",
                    "contest",
                    "notes.md",
                    b"edited after contest snapshot".as_slice(),
                    b"new contest bytes".as_slice(),
                ),
            ] {
                let (quarantine, record) = fs::read_dir(f.path(".cpforge/quarantine"))
                    .unwrap()
                    .map(|entry| {
                        let path = entry.unwrap().path();
                        let record: Value =
                            serde_json::from_slice(&fs::read(path.join("record.json")).unwrap())
                                .unwrap();
                        (path, record)
                    })
                    .find(|(_, record)| record["origin"]["dir"] == dir)
                    .unwrap();
                let saved = quarantine.join("files").join("1").join(tree);
                assert_eq!(fs::read(saved.join(edited)).unwrap(), expected);
                assert_eq!(fs::read(saved.join("new.txt")).unwrap(), added);
                for (name, reason) in [(edited, "divergent"), ("new.txt", "new")] {
                    assert!(record["items"].as_array().unwrap().iter().any(|item| {
                        item["tree"] == tree
                            && item["path"] == name
                            && item["reason"] == reason
                            && item["outcome"] == "quarantined"
                    }));
                }
            }
        }
    }

    #[test]
    fn recordless_run_creation_and_teardown_are_reclaimed_by_rule_r() {
        for (point, finished) in [
            ("archive.contest_run_created", false),
            ("archive.contest_run_leased", false),
            ("archive.contest_run_journal_removed", true),
        ] {
            let f = fixture();
            abort(command(&f, "delete"), point);
            let paths = transactions(&f);
            assert_eq!(paths.len(), 1);
            let run = &paths[0];
            assert!(!run.join("journal.toml").exists());
            let root = snapshot(&f.archive.0);
            let active = (!finished).then(|| snapshot(&f.path("problems/d")));
            rule_r(&f);
            assert!(!run.exists(), "{point}");
            if let Some(active) = active {
                assert_eq!(snapshot(&f.path("problems/d")), active);
                let mut rerun = command(&f, "delete");
                rerun.args(["--on-existing", "reuse-identical"]);
                output(rerun, 0);
            } else {
                resume(&f, 0);
            }
            retired(&f);
            assert_eq!(snapshot(&f.archive.0), root);
        }
    }

    #[test]
    fn recordless_run_with_unexpected_content_is_preserved() {
        for point in [
            "archive.contest_run_created",
            "archive.contest_run_journal_removed",
        ] {
            let f = fixture();
            abort(command(&f, "delete"), point);
            let run = transactions(&f).remove(0);
            fs::write(run.join("unexpected.txt"), b"must survive recovery").unwrap();
            fs::create_dir(run.join("retired")).unwrap();
            fs::write(run.join("retired").join("main.cpp"), b"user payload").unwrap();
            let before = snapshot(&run);
            rule_r(&f);
            resume(&f, 8);
            output(command(&f, "delete"), 8);
            assert_eq!(snapshot(&run), before);
        }
    }

    #[test]
    fn run_teardown_interrupted_after_lease_removal_can_finish() {
        let f = fixture();
        abort(command(&f, "quarantine"), "archive.contest_retired");
        let run = run(&f);
        fs::remove_file(run.join("lease")).unwrap();
        rule_r(&f);
        assert!(run.join("journal.toml").is_file());
        resume(&f, 0);
        retired(&f);
    }

    #[test]
    fn run_teardown_crash_after_lease_removal_can_finish() {
        let f = fixture();
        abort(command(&f, "delete"), "archive.contest_run_lease_removed");
        let run = run(&f);
        assert!(!run.join("lease").exists());
        rule_r(&f);
        assert!(run.join("journal.toml").is_file());
        resume(&f, 0);
        retired(&f);
    }

    #[test]
    fn partial_retirement_resumes_the_bound_run_without_replanning() {
        // AR-9.03, plus the contest tree's §5.3/§6 crash boundaries.
        for point in [
            "archive.contest_run",
            "archive.member_retired#1",
            "archive.member_retired#2",
            "archive.contest_retired",
            "archive.txn_created#5",
            "archive.plan_published#5",
            "archive.journal_published#5",
            "archive.retired#5",
            "archive.selection_cleared#5",
            "archive.facts_removed#5",
            "archive.phase_retired#5",
            "archive.cleanup_planned#5",
            "archive.record_published#5",
            "archive.finishing#5",
        ] {
            for through_resume in [false, true] {
                let f = fixture();
                let expected: BTreeMap<_, _> = ORDER
                    .into_iter()
                    .map(|dir| (dir, snapshot(&f.path(&format!("problems/{dir}")))))
                    .collect();
                let expected_contest = snapshot(&f.path("contests/c"));
                abort(command(&f, "quarantine"), point);
                let root = snapshot(&f.archive.0);
                let run = run(&f);
                let saved = snapshot(&run);
                rule_r(&f);
                assert_eq!(snapshot(&run), saved, "rule R changed run: {point}");
                if through_resume {
                    resume(&f, 0);
                } else {
                    output(command(&f, "quarantine"), 0);
                }
                retired(&f);
                assert_eq!(snapshot(&f.archive.0), root, "{point}");
                let mut saved = BTreeMap::new();
                for entry in fs::read_dir(f.path(".cpforge/quarantine")).unwrap() {
                    let entry = entry.unwrap().path();
                    let record: Value =
                        serde_json::from_slice(&fs::read(entry.join("record.json")).unwrap())
                            .unwrap();
                    let dir = record["origin"]["dir"].as_str().unwrap().to_owned();
                    let tree = if record["origin"]["snapshot"]
                        .as_str()
                        .unwrap()
                        .starts_with("c-")
                    {
                        "contest"
                    } else {
                        "problem"
                    };
                    saved.insert(dir, snapshot(&entry.join("files").join("1").join(tree)));
                }
                for (dir, expected) in &expected {
                    assert_eq!(&saved[*dir], expected, "{point}: {dir}");
                }
                assert_eq!(saved["c"], expected_contest, "{point}");
            }
        }
    }

    #[test]
    fn every_contest_cleanup_move_and_teardown_boundary_replays() {
        for point in [
            "archive.item_moved#1",
            "archive.item_moved#2",
            "archive.sweep_planned#2",
            "archive.record_published",
            "archive.finishing",
            "archive.teardown#1",
            "archive.teardown#5",
        ] {
            let f = fixture();
            let controls = Directory::new();
            let selector = controls.0.join("crash");
            fs::write(&selector, b"").unwrap();
            let mut c = command(&f, "quarantine");
            c.env("CPF_STORAGE_CRASH_FILE", &selector);
            let (out, _) = at_command(c, "archive.before_contest_retire", || {
                fs::write(&selector, point).unwrap();
            });
            assert!(!out.status.success(), "{point}: {out:?}");
            assert!(
                String::from_utf8_lossy(&out.stderr).contains(&format!("CPF-CRASH-AT {point}")),
                "{out:?}"
            );
            rule_r(&f);
            resume(&f, 0);
            retired(&f);
        }
    }

    #[test]
    fn replacement_member_keeps_the_contest_and_can_be_closed_without_touching_it() {
        // AR-9.03: a same-identity directory is still a replacement object.
        let f = fixture();
        abort(command(&f, "quarantine"), "archive.member_retired#1");
        fs::rename(f.path("problems/b"), f.path("saved-b")).unwrap();
        f.write(
            "problems/b/problem.toml",
            BASE.replace("local:p", "local:b"),
        );
        f.write("problems/b/main.cpp", b"replacement bytes");
        let replacement = snapshot(&f.path("problems/b"));
        let contest = snapshot(&f.path("contests/c"));
        let result = output(command(&f, "quarantine"), 9).1;
        assert_eq!(result["problems"][0]["reason"], "member_absent");
        assert_eq!(result["problems"][1]["reason"], "member_replaced");
        assert_eq!(result["contest"]["retired"], false);
        assert_eq!(snapshot(&f.path("problems/b")), replacement);
        assert_eq!(snapshot(&f.path("contests/c")), contest);
        let run = run(&f);
        let txn = run.file_name().unwrap().to_str().unwrap();
        let closed = crate::recovery::execute(f.command(&["archive", "--close", txn, "--apply"]));
        assert_eq!(closed.status.code(), Some(0), "{closed:?}");
        assert!(!run.exists());
        assert_eq!(snapshot(&f.path("problems/b")), replacement);
        assert_eq!(snapshot(&f.path("contests/c")), contest);
    }

    #[test]
    fn a_file_replacing_a_member_directory_is_reported_and_kept() {
        let f = fixture();
        abort(command(&f, "quarantine"), "archive.contest_run");
        fs::rename(f.path("problems/b"), f.path("saved-b")).unwrap();
        fs::write(f.path("problems/b"), b"replacement file bytes").unwrap();
        let result = output(command(&f, "quarantine"), 9).1;
        assert_eq!(result["problems"][1]["reason"], "member_replaced");
        assert_eq!(result["contest"]["retired"], false);
        assert_eq!(
            fs::read(f.path("problems/b")).unwrap(),
            b"replacement file bytes"
        );
        assert!(f.path("contests/c").is_dir());
        assert!(run(&f).is_dir());
    }

    #[test]
    fn failed_member_recheck_leaves_an_open_run_and_the_next_apply_finishes_it() {
        // AR-9.04: a genuine independent lease, available even without job
        // execution on Windows, is acquired after A's retirement and before B.
        for through_resume in [false, true] {
            let f = fixture();
            let lease_path = f.path(".cpforge/runs").join(TXN);
            let mut lease = None;
            let contest = snapshot(&f.path("contests/c"));
            let (out, result) = at_command(
                command(&f, "quarantine"),
                "archive.before_member_retire#2",
                || {
                    fs::create_dir_all(&lease_path).unwrap();
                    fs::write(
                        lease_path.join("job.toml"),
                        "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nn='1'\n",
                    )
                    .unwrap();
                    lease = Some(
                        cpforge::storage::job::JobLease::create_and_lock(&lease_path).unwrap(),
                    );
                },
            );
            assert_eq!(out.status.code(), Some(9), "{out:?}");
            assert_eq!(result["problems"][0]["retirement"], "retired");
            assert_eq!(result["problems"][1]["reason"], "lease_held");
            assert_eq!(result["contest"]["retired"], false);
            assert!(!f.path("problems/d").exists());
            assert!(f.path("problems/b").is_dir());
            assert_eq!(snapshot(&f.path("contests/c")), contest);
            assert!(run(&f).exists());
            drop(lease);
            let root = snapshot(&f.archive.0);
            if through_resume {
                resume(&f, 0);
            } else {
                let result = output(command(&f, "quarantine"), 0).1;
                assert_eq!(result["problems"][0]["reason"], "member_absent");
                assert_eq!(result["problems"][1]["retirement"], "retired");
            }
            retired(&f);
            assert_eq!(snapshot(&f.archive.0), root);
        }
    }

    #[test]
    fn unavailable_contest_snapshot_keeps_the_retired_tree_untouched_until_repaired() {
        let f = fixture();
        abort(command(&f, "quarantine"), "archive.phase_retired#5");
        let txn = transactions(&f)
            .into_iter()
            .find(|p| crate::retirement::journal(p)["kind"].as_str() == Some("contest"))
            .unwrap();
        let retired_tree = snapshot(&txn.join("retired"));
        let record = contests(&f)[0].join("manifest.json");
        let original = fs::read(&record).unwrap();
        let mut changed = original.clone();
        changed.push(b'\n');
        fs::write(&record, changed).unwrap();
        resume(&f, 9);
        assert_eq!(snapshot(&txn.join("retired")), retired_tree);
        assert!(run(&f).is_dir());
        fs::write(record, original).unwrap();
        resume(&f, 0);
        retired(&f);
    }

    #[test]
    fn newer_run_journal_is_never_resumed_or_changed_by_rule_r() {
        let f = fixture();
        abort(command(&f, "quarantine"), "archive.contest_run");
        let run = run(&f);
        let mut journal = crate::retirement::journal(&run);
        journal["schema"] = toml_edit::value(99);
        fs::write(run.join("journal.toml"), journal.to_string()).unwrap();
        rule_r(&f);
        let before = snapshot(&f.workspace.0);
        resume(&f, 8);
        output(command(&f, "quarantine"), 8);
        assert_eq!(snapshot(&f.workspace.0), before);
    }

    #[test]
    fn contest_cleanup_revalidates_late_bytes_and_replays_all_modes() {
        for mode in ["delete", "quarantine", "trash"] {
            let f = fixture();
            let mut c = command(&f, mode);
            // The fifth retirement transaction is the contest, after four members.
            c.env("CPF_STORAGE_CRASH_AT", "archive.phase_retired#5");
            assert!(!crate::recovery::execute(c).status.success());
            let txn = transactions(&f)
                .into_iter()
                .find(|p| crate::retirement::journal(p)["kind"].as_str() == Some("contest"))
                .unwrap();
            let journal = crate::retirement::journal(&txn);
            assert!(journal.get("side").is_none());
            assert_eq!(journal["clear_selection"].as_bool(), Some(false));
            fs::write(txn.join("retired").join("notes.md"), b"late contest edit").unwrap();
            fs::write(txn.join("retired").join("new.txt"), b"new contest bytes").unwrap();
            let quarantine = f.path(".cpforge/quarantine").join(txn.file_name().unwrap());
            resume(&f, 0);
            retired(&f);
            assert_eq!(
                fs::read(
                    quarantine
                        .join("files")
                        .join("1")
                        .join("contest")
                        .join("notes.md")
                )
                .unwrap(),
                b"late contest edit"
            );
            assert_eq!(
                fs::read(
                    quarantine
                        .join("files")
                        .join("1")
                        .join("contest")
                        .join("new.txt")
                )
                .unwrap(),
                b"new contest bytes"
            );
            let record: Value =
                serde_json::from_slice(&fs::read(quarantine.join("record.json")).unwrap()).unwrap();
            assert!(
                record["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|i| i["tree"] == "contest" && i["reason"] == "divergent")
            );
        }
    }
}
