//! Close is exercised through real processes, including journal-independent replay.
use super::cleanup::at_command;
use super::recovery::{abort, execute, resume, rule_r};
use super::retirement::{command, transactions};
use super::*;

fn close_command(f: &Fixture, txn: &Path, apply: bool) -> Command {
    let name = txn.file_name().unwrap().to_str().unwrap();
    let mut cmd = f.command(&["archive", "--close", name]);
    if apply {
        cmd.arg("--apply");
    }
    cmd
}
fn close(f: &Fixture, txn: &Path, code: i32) {
    let out = execute(close_command(f, txn, true));
    assert_eq!(out.status.code(), Some(code), "{out:?}");
}
fn quarantine(f: &Fixture, txn: &Path) -> PathBuf {
    f.path(".cpforge/quarantine").join(txn.file_name().unwrap())
}
fn record(f: &Fixture, txn: &Path) -> Value {
    serde_json::from_slice(&fs::read(quarantine(f, txn).join("record.json")).unwrap()).unwrap()
}
fn setup(kind: &str) -> (Fixture, PathBuf) {
    let f = Fixture::new();
    if kind == "source_missing" {
        abort(command(&f, "quarantine"), "archive.journal_published");
        fs::rename(f.path("problems/p"), f.path("original-problem")).unwrap();
    } else {
        abort(command(&f, "quarantine"), "archive.cleanup_planned");
    }
    let txn = transactions(&f).remove(0);
    if kind == "malformed" {
        fs::write(txn.join("journal.toml"), b"malformed journal").unwrap();
    } else if kind == "unsettled" {
        fs::rename(
            txn.join("retired").join("main.cpp"),
            f.path("missing-generation"),
        )
        .unwrap();
        let report = resume(&f, 9);
        assert_eq!(
            report["resumed"][0]["cleanup"]["unsettled"][0]["reason"],
            "vanished"
        );
    }
    for name in ["retired", "fetch", "submit", "facts", "trash", "delete"] {
        fs::create_dir_all(txn.join(name)).unwrap();
        fs::write(
            txn.join(name).join("preserved.txt"),
            format!("{kind}/{name}"),
        )
        .unwrap();
    }
    (f, txn)
}
fn contents(f: &Fixture, txn: &Path, kind: &str) {
    assert!(!txn.exists());
    let root = quarantine(f, txn).join("files").join("close");
    for name in ["retired", "fetch", "submit", "facts", "trash", "delete"] {
        assert_eq!(
            fs::read(root.join(name).join("preserved.txt")).unwrap(),
            format!("{kind}/{name}").as_bytes()
        );
    }
    let record = record(f, txn);
    let items = record["items"].as_array().unwrap();
    let closed: Vec<_> = items.iter().filter(|i| i["pass"] == "close").collect();
    assert_eq!(closed.len(), 6);
    for item in closed {
        assert_eq!(item["reason"], "close");
        assert_eq!(item["outcome"], "quarantined");
        assert!(item["files"].as_str().unwrap().parse::<u64>().unwrap() >= 1);
        assert!(item["bytes"].as_str().unwrap().parse::<u64>().unwrap() >= 1);
    }
    if kind == "unsettled" {
        assert!(items.iter().any(|i| i["pass"] == "1"
            && i["path"] == "main.cpp"
            && i["reason"] == "vanished"
            && i["outcome"] == "unsettled"));
    }
    if kind == "malformed" {
        assert!(record["origin"]["identity"].is_null());
        assert!(record["origin"]["snapshot"].is_null());
    } else {
        assert_eq!(record["origin"]["identity"], "local:p");
    }
}

#[test]
fn every_close_boundary_replays_before_examining_the_journal() {
    // AR-5.05 and AR-5.10: the six subtree indexes are logical indexes,
    // including after earlier subtrees have already reached quarantine.
    for kind in ["malformed", "source_missing", "unsettled"] {
        let (f, txn) = setup(kind);
        let before = snapshot(&txn);
        let out = execute(close_command(&f, &txn, false));
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(snapshot(&txn), before);
        assert!(!txn.join("closing").exists());
        close(&f, &txn, 0);
        contents(&f, &txn, kind);
        // Teardown visits existing records only, in contract order.
        let unlinks = if kind == "source_missing" {
            5
        } else if kind == "unsettled" {
            7
        } else {
            6
        };
        let mut points = vec![
            "archive.closing".to_owned(),
            "archive.record_published".into(),
            "archive.finishing".into(),
        ];
        points.extend((1..=6).map(|i| format!("archive.close_moved#{i}")));
        points.extend((1..=unlinks).map(|i| format!("archive.teardown#{i}")));
        for point in points {
            let (f, txn) = setup(kind);
            abort(close_command(&f, &txn, true), &point);
            let before = txn.exists().then(|| snapshot(&txn));
            let finishing = txn.join("finishing").exists();
            rule_r(&f);
            if !finishing && txn.exists() {
                assert_eq!(
                    Some(snapshot(&txn)),
                    before,
                    "rule R touched closing at {point}"
                );
            }
            // Alternate both permitted recovery entry points.
            if point.starts_with("archive.close_moved") {
                close(&f, &txn, 0);
            } else {
                resume(&f, 0);
            }
            contents(&f, &txn, kind);
            let saved = snapshot(&quarantine(&f, &txn));
            resume(&f, 0);
            assert_eq!(snapshot(&quarantine(&f, &txn)), saved);
        }
    }
}

#[test]
fn close_preserves_redirects_original_unsettled_items_and_unexpected_staging() {
    // AR-5.09's explicit close cells.
    let f = Fixture::new();
    fs::remove_file(f.path("problems/p/main.cpp")).unwrap();
    f.write("problems/p/src/main.cpp", b"original source");
    let (out, _) = at_command(command(&f, "delete"), "archive.delete_moved#2", || {
        let staged = transactions(&f)
            .remove(0)
            .join("delete")
            .join("1")
            .join("problem")
            .join("src")
            .join("main.cpp");
        fs::rename(&staged, f.path("saved-original")).unwrap();
        fs::write(staged, b"replacement bytes").unwrap();
    });
    assert_eq!(out.status.code(), Some(9), "{out:?}");
    let txn = transactions(&f).remove(0);
    let unexpected = txn
        .join("delete")
        .join("1")
        .join("problem")
        .join("extra.txt");
    fs::create_dir_all(unexpected.parent().unwrap()).unwrap();
    fs::write(&unexpected, b"unexpected staging content").unwrap();
    resume(&f, 9);
    // The first teardown unlink removes the redirect record itself. Its
    // content and the original unsettled item are already durable in record.json.
    abort(close_command(&f, &txn, true), "archive.teardown#1");
    rule_r(&f);
    resume(&f, 0);
    assert!(!txn.exists());
    let root = quarantine(&f, &txn).join("files");
    assert_eq!(
        fs::read(
            root.join("redirect")
                .join("2")
                .join("problem")
                .join("src")
                .join("main.cpp")
        )
        .unwrap(),
        b"replacement bytes"
    );
    assert_eq!(
        fs::read(
            root.join("close")
                .join("delete")
                .join("1")
                .join("problem")
                .join("extra.txt")
        )
        .unwrap(),
        b"unexpected staging content"
    );
    let record = record(&f, &txn);
    let items = record["items"].as_array().unwrap();
    assert_eq!(
        items
            .iter()
            .filter(|i| i["pass"] == "redirect" && i["path"] == "src/main.cpp")
            .count(),
        1
    );
    assert_eq!(
        items
            .iter()
            .filter(|i| i["pass"] == "1"
                && i["path"] == "src/main.cpp"
                && i["outcome"] == "unsettled"
                && i["reason"] == "replaced")
            .count(),
        1
    );
}

#[test]
fn close_records_missing_discarded_trash_after_partial_backend_calls() {
    // AR-6.01 and AR-5.16, with both trash result crash windows.
    for point in [
        None,
        Some("archive.trash_called"),
        Some("archive.trash_result"),
    ] {
        let f = Fixture::new();
        f.write("cpforge.toml", "schema=1\n[archive]\ndiscard=['notes']\n");
        f.write("problems/p/notes.md", b"discarded bytes in trash");
        let mut cmd = command(&f, "trash");
        cmd.env("CPF_STORAGE_TRASH_BACKEND", "partial")
            .env("CPF_STORAGE_TRASH_COUNT", "2");
        if let Some(point) = point {
            abort(cmd, point);
            resume(&f, 9);
        } else {
            let out = execute(cmd);
            assert_eq!(out.status.code(), Some(9), "{out:?}");
        }
        let txn = transactions(&f).remove(0);
        close(&f, &txn, 0);
        assert!(!txn.exists());
        let record = record(&f, &txn);
        let notes: Vec<_> = record["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["path"] == "notes.md")
            .collect();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0]["outcome"], "unsettled");
        assert_eq!(notes[0]["reason"], "absent_after_trash");
        assert_eq!(notes[0]["pass"], "1");
    }
}

#[test]
fn close_refuses_a_live_owner_and_never_clobbers_a_destination() {
    let f = Fixture::new();
    let (out, _) = at_command(command(&f, "quarantine"), "archive.item_moved#1", || {
        let txn = transactions(&f).remove(0);
        let before = (
            snapshot(&txn.join("retired")),
            fs::read(txn.join("cleanup.json")).unwrap(),
            fs::read(txn.join("journal.toml")).unwrap(),
        );
        let out = execute(close_command(&f, &txn, true));
        assert_eq!(out.status.code(), Some(8), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("lease_held"));
        assert_eq!(
            (
                snapshot(&txn.join("retired")),
                fs::read(txn.join("cleanup.json")).unwrap(),
                fs::read(txn.join("journal.toml")).unwrap()
            ),
            before
        );
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let (f, txn) = setup("malformed");
    let target = quarantine(&f, &txn)
        .join("files")
        .join("close")
        .join("retired");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("sentinel"), b"existing destination").unwrap();
    let before = snapshot(&txn.join("retired"));
    close(&f, &txn, 9);
    assert_eq!(snapshot(&txn.join("retired")), before);
    assert_eq!(
        fs::read(target.join("sentinel")).unwrap(),
        b"existing destination"
    );
    resume(&f, 9);
    assert!(txn.join("closing").exists());
}

#[test]
fn newer_records_are_left_byte_identical_by_close() {
    for name in [
        "journal.toml",
        "plan.json",
        "cleanup.json",
        "sweep-2.json",
        "sweep-3.json",
        "trash-started",
        "trash-result.json",
        "redirect/1.toml",
        "closing",
    ] {
        for closing in [false, true] {
            let (f, txn) = setup("malformed");
            if closing {
                abort(close_command(&f, &txn, true), "archive.closing");
            }
            let path = name.split('/').fold(txn.clone(), |p, c| p.join(c));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(
                path,
                if name.ends_with("json") || name == "trash-started" {
                    b"{\"schema\":2}".as_slice()
                } else {
                    b"schema=2\n".as_slice()
                },
            )
            .unwrap();
            let before = snapshot(&txn);
            close(&f, &txn, 8);
            assert_eq!(snapshot(&txn), before);
        }
    }
}

#[test]
fn malformed_older_cleanup_metadata_reports_uncertainty_and_closes() {
    // AR-5.10: parsing old records is best effort. Reconstructable unsettled
    // items from other records still belong in the final quarantine record.
    for name in [
        "plan.json",
        "cleanup.json",
        "sweep-2.json",
        "sweep-3.json",
        "trash-result.json",
        "redirect/1.toml",
    ] {
        for syntax in [false, true] {
            let (f, txn) = setup("malformed");
            let path = name.split('/').fold(txn.clone(), |p, c| p.join(c));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let bytes = if syntax {
                b"malformed record".as_slice()
            } else if name.ends_with(".toml") {
                b"schema=1\n".as_slice()
            } else {
                b"{\"schema\":1,\"document\":\"archive_cleanup\",\"platform\":\"unix\"}".as_slice()
            };
            // A valid later pass must still contribute its missing generation
            // even when an earlier pass or the plan cannot be parsed.
            let mut sweep: Value =
                serde_json::from_slice(&fs::read(txn.join("cleanup.json")).unwrap()).unwrap();
            let mut item = sweep["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["path"] == "main.cpp")
                .unwrap()
                .clone();
            item["pass"] = "3".into();
            item["path"] = "missing-sweep.txt".into();
            item["reason"] = "new".into();
            sweep["items"] = serde_json::json!([item]);
            fs::write(
                txn.join("sweep-3.json"),
                serde_json::to_vec(&sweep).unwrap(),
            )
            .unwrap();
            fs::write(&path, bytes).unwrap();
            abort(close_command(&f, &txn, true), "archive.closing");
            let cmd = if syntax {
                abort(close_command(&f, &txn, true), "archive.record_published");
                f.command(&["archive", "--resume", "--apply", "--json"])
            } else {
                close_command(&f, &txn, true)
            };
            let out = execute(cmd);
            assert_eq!(out.status.code(), Some(0), "{name}: {out:?}");
            let diagnostic = String::from_utf8_lossy(&out.stderr);
            assert!(diagnostic.contains("unsettled prior outcomes"), "{out:?}");
            assert!(
                diagnostic.contains(name.split('/').next_back().unwrap()),
                "{out:?}"
            );
            contents(&f, &txn, "malformed");
            let record = record(&f, &txn);
            let items = record["items"].as_array().unwrap();
            if name == "redirect/1.toml" {
                assert!(items.iter().any(|i| i["pass"] == "1"
                    && i["path"] == "main.cpp"
                    && i["reason"] == "unreadable"
                    && i["outcome"] == "unsettled"));
            }
            if name != "sweep-3.json" {
                assert!(items.iter().any(|i| i["pass"] == "3"
                    && i["path"] == "missing-sweep.txt"
                    && i["outcome"] == "unsettled"));
            }
            let out = execute(f.command(&["quarantine", "ls"]));
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            assert!(
                String::from_utf8_lossy(&out.stdout).contains("ready"),
                "{out:?}"
            );
        }
    }
}

#[test]
fn vanished_close_captures_are_recorded_and_remaining_captures_survive() {
    let names = ["retired", "fetch", "submit", "facts", "trash", "delete"];
    for (index, name) in names.iter().enumerate() {
        for already_moved in [false, true] {
            let (f, txn) = setup("malformed");
            let captures: Vec<_> = names.iter().map(|name| snapshot(&txn.join(name))).collect();
            let point = if already_moved {
                format!("archive.close_moved#{}", index + 1)
            } else {
                "archive.closing".into()
            };
            abort(close_command(&f, &txn, true), &point);
            let target = quarantine(&f, &txn).join("files").join("close");
            let vanished = if already_moved {
                target.join(name)
            } else {
                txn.join(name)
            };
            let before = snapshot(&vanished);
            let relocated = f.path("vanished-capture");
            fs::rename(&vanished, &relocated).unwrap();
            // Recomputing after publication must reproduce the vanished item.
            abort(close_command(&f, &txn, true), "archive.record_published");
            let published = fs::read(quarantine(&f, &txn).join("record.json")).unwrap();
            if already_moved {
                resume(&f, 0);
            } else {
                close(&f, &txn, 0);
            }
            assert!(!txn.exists());
            assert_eq!(
                fs::read(quarantine(&f, &txn).join("record.json")).unwrap(),
                published
            );
            assert_eq!(snapshot(&relocated), before);
            for (capture, saved) in names.iter().zip(&captures) {
                if capture != name {
                    assert_eq!(snapshot(&target.join(capture)), *saved);
                }
            }
            let record = record(&f, &txn);
            let closed: Vec<_> = record["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|i| i["pass"] == "close")
                .collect();
            assert_eq!(closed.len(), 6);
            for item in closed {
                if item["tree"] == *name {
                    assert_eq!(item["outcome"], "unsettled");
                    assert_eq!(item["reason"], "vanished");
                    assert_eq!(item["files"], "0");
                    assert_eq!(item["bytes"], "0");
                } else {
                    assert_eq!(item["outcome"], "quarantined");
                    assert_eq!(item["reason"], "close");
                    assert_eq!(
                        fs::read(
                            target
                                .join(item["tree"].as_str().unwrap())
                                .join("preserved.txt")
                        )
                        .unwrap(),
                        format!("malformed/{}", item["tree"].as_str().unwrap()).as_bytes()
                    );
                }
            }
            let out = execute(f.command(&["quarantine", "ls"]));
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            assert!(
                String::from_utf8_lossy(&out.stdout).contains("ready"),
                "{out:?}"
            );
        }
    }
}

#[test]
fn resumed_close_indexes_skip_already_captured_subtrees() {
    let (f, txn) = setup("malformed");
    abort(close_command(&f, &txn, true), "archive.close_moved#1");
    abort(close_command(&f, &txn, true), "archive.close_moved#2");
    close(&f, &txn, 0);
    contents(&f, &txn, "malformed");
}

#[test]
fn close_retains_every_unsettled_item_beyond_the_human_report_cap() {
    let f = Fixture::new();
    for i in 0..70 {
        f.write(
            &format!("problems/p/entry-{i:02}.txt"),
            b"missing generation",
        );
    }
    abort(command(&f, "quarantine"), "archive.cleanup_planned");
    let txn = transactions(&f).remove(0);
    for i in 0..70 {
        fs::remove_file(txn.join("retired").join(format!("entry-{i:02}.txt"))).unwrap();
    }
    let report = resume(&f, 9);
    assert_eq!(
        report["resumed"][0]["cleanup"]["unsettled"]
            .as_array()
            .unwrap()
            .len(),
        64
    );
    assert_eq!(report["resumed"][0]["cleanup"]["unsettled_dropped"], 6);
    close(&f, &txn, 0);
    assert!(!txn.exists());
    let record = record(&f, &txn);
    let items = record["items"].as_array().unwrap();
    let unsettled: Vec<_> = items
        .iter()
        .filter(|i| i["outcome"] == "unsettled")
        .collect();
    assert_eq!(unsettled.len(), 70);
    for i in 0..70 {
        let name = format!("entry-{i:02}.txt");
        assert_eq!(
            unsettled
                .iter()
                .filter(|i| i["path"].as_str() == Some(name.as_str()) && i["reason"] == "vanished")
                .count(),
            1
        );
    }
}

#[cfg(unix)]
#[test]
fn close_preserves_a_linked_staging_root_without_enumerating_its_target() {
    let f = Fixture::new();
    abort(command(&f, "trash"), "archive.cleanup_planned");
    let txn = transactions(&f).remove(0);
    fs::write(txn.join("journal.toml"), b"malformed").unwrap();
    fs::remove_file(txn.join("retired").join("main.cpp")).unwrap();
    let outside = f.path("link-target");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("sentinel"), b"do not enumerate or modify").unwrap();
    std::os::unix::fs::symlink(&outside, txn.join("trash")).unwrap();
    let before = snapshot(&outside);
    close(&f, &txn, 0);
    assert!(!txn.exists());
    assert_eq!(snapshot(&outside), before);
    assert_eq!(
        fs::read_link(
            quarantine(&f, &txn)
                .join("files")
                .join("close")
                .join("trash")
        )
        .unwrap(),
        outside
    );
    let record = record(&f, &txn);
    assert!(
        record["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["path"] == "main.cpp"
                && i["outcome"] == "unsettled"
                && i["reason"] == "vanished")
    );
}

#[test]
fn close_preserves_non_bundle_trash_entries_when_a_generation_vanished() {
    // AR-5.10: preserve unexpected staging content without treating files or
    // links as bundles that could account for a missing generation.
    let f = Fixture::new();
    abort(command(&f, "trash"), "archive.cleanup_planned");
    let txn = transactions(&f).remove(0);
    let outside = f.path("bundle-target");
    fs::create_dir_all(outside.join("problem")).unwrap();
    fs::rename(
        txn.join("retired").join("main.cpp"),
        outside.join("problem").join("main.cpp"),
    )
    .unwrap();
    let trash = txn.join("trash");
    fs::create_dir_all(&trash).unwrap();
    fs::write(trash.join("sentinel"), b"preserve staging bytes").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, trash.join("linked-bundle")).unwrap();
    let outside_before = snapshot(&outside);
    let trash_before = snapshot(&trash);
    close(&f, &txn, 0);
    assert!(!txn.exists());
    assert_eq!(snapshot(&outside), outside_before);
    let closed_trash = quarantine(&f, &txn)
        .join("files")
        .join("close")
        .join("trash");
    assert_eq!(snapshot(&closed_trash), trash_before);
    assert!(
        record(&f, &txn)["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["path"] == "main.cpp"
                && item["pass"] == "1"
                && item["reason"] == "vanished"
                && item["outcome"] == "unsettled")
    );
}

#[test]
fn full_quarantine_bound_replays_journals_redirects_and_close_without_truncation() {
    // AR-5.11: omitted submit output permits 19,994 delete files without
    // exceeding the snapshot payload limits. Paths reach the shared 1,024-byte
    // limit where native absolute paths permit it (macOS has a 1,024-byte cap).
    // Outside removals leave most redirects and both sweeps vanished.
    use super::recovery::execute_bounded;
    use std::collections::BTreeSet;
    use std::time::Duration;
    let f = Fixture::new();
    abort(command(&f, "delete"), "archive.phase_retired");
    let txn = transactions(&f).remove(0);
    f.write("original-record", b"replacement generation");
    let original = object_identity(&f.path("original-record"));
    f.write("replacement", b"replacement generation");
    let replacement = object_identity(&f.path("replacement"));
    let digest = sha(b"replacement generation");
    let quarantine = quarantine(&f, &txn);
    #[cfg(target_os = "macos")]
    let absolute_limit = 1_024_usize;
    #[cfg(all(unix, not(target_os = "macos")))]
    let absolute_limit = 4_096_usize;
    // std's Windows file operations use extended paths. Reserve the verbatim
    // prefix as well as the terminating NUL, rather than applying MAX_PATH.
    #[cfg(windows)]
    let absolute_limit = 32_767_usize - 4;
    let longest_base = [
        f.path("record-ancestors"),
        txn.join("submit"),
        quarantine.join("files").join("3").join("submit"),
        quarantine
            .join("files")
            .join("redirect")
            .join("19994")
            .join("submit"),
        quarantine
            .join("files")
            .join("close")
            .join("delete")
            .join("1")
            .join("submit"),
    ]
    .iter()
    .map(|path| {
        #[cfg(unix)]
        {
            path.as_os_str().len()
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            path.as_os_str().encode_wide().count()
        }
    })
    .max()
    .unwrap();
    // Include the base's separator and the syscall's terminating NUL.
    let path_length = 1_024_usize.min(absolute_limit.checked_sub(longest_base + 2).unwrap());
    // Four directory components, four separators, and a 20-digit file name.
    let component_bytes = path_length.checked_sub(24).unwrap();
    assert!(component_bytes >= 4, "fixture root leaves no path budget");
    let prefix = ["a", "b", "c", "d"]
        .iter()
        .enumerate()
        .map(|(index, letter)| {
            letter.repeat(component_bytes / 4 + usize::from(index < component_bytes % 4))
        })
        .collect::<Vec<_>>()
        .join("/");
    let long_path = |index: usize| format!("{prefix}/{index:020}");
    let first_path = long_path(0);
    assert_eq!(first_path.len(), path_length);
    assert!(first_path.split('/').count() <= 32);
    let make_item = |pass: &str, index: usize, decision: &str, reason: Value| {
        serde_json::json!({
            "pass":pass, "tree":"submit", "path":long_path(index),
            "kind":"file", "object":original, "size":"22", "sha256":digest,
            "decision":decision, "reason":reason, "cause":null
        })
    };
    let plan: Value = serde_json::from_slice(&fs::read(txn.join("plan.json")).unwrap()).unwrap();
    let mut planned = plan["entries"].as_array().unwrap().clone();
    // Include structural directory decisions as well as the 19,994 files.
    // Directory pruning entries do not consume logical move/redirect indexes.
    let mut first = Vec::new();
    let mut ancestor = String::new();
    let mut directory = f.path("record-ancestors");
    fs::create_dir(&directory).unwrap();
    for component in prefix.split('/') {
        if !ancestor.is_empty() {
            ancestor.push('/');
        }
        ancestor.push_str(component);
        directory.push(component);
        fs::create_dir(&directory).unwrap();
        let object = object_identity(&directory);
        planned.push(serde_json::json!({"tree":"submit", "path":ancestor,
            "kind":"dir", "size":"0", "sha256":null, "exec":false,
            "object":object,"class":null,"decision":"keep"}));
        first.push(
            serde_json::json!({"pass":"1", "tree":"submit", "path":ancestor,
            "kind":"dir", "size":"0", "sha256":null, "object":object,
            "decision":"delete", "reason":null, "cause":null}),
        );
    }
    fs::create_dir(txn.join("redirect")).unwrap();
    for index in 0..19_994 {
        let item = make_item("1", index, "delete", Value::Null);
        let mut entry = item.clone();
        for key in ["pass", "reason", "cause"] {
            entry.as_object_mut().unwrap().remove(key);
        }
        entry["exec"] = false.into();
        entry["class"] = "submit".into();
        entry["decision"] = "omit".into();
        planned.push(entry);
        let target = long_path(index).split('/').fold(
            quarantine
                .join("files")
                .join("redirect")
                .join((index + 1).to_string())
                .join("submit"),
            |path, part| path.join(part),
        );
        let mut redirect = toml_edit::DocumentMut::new();
        redirect["schema"] = toml_edit::value(1);
        redirect["item"] = toml_edit::value(item.to_string());
        redirect["object"] = toml_edit::value(replacement.as_str());
        redirect["size"] = toml_edit::value("22");
        redirect["sha256"] = toml_edit::value(digest.as_str());
        redirect["reason"] = toml_edit::value("new");
        redirect["created_at"] = toml_edit::value(TIME);
        redirect["destination"] = toml_edit::value(
            String::from_utf8(cpforge::report::wire::encode_native(target.as_os_str())).unwrap(),
        );
        fs::write(
            txn.join("redirect").join(format!("{}.toml", index + 1)),
            redirect.to_string(),
        )
        .unwrap();
        if index == 0 {
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::rename(f.path("replacement"), target).unwrap();
        }
        first.push(item);
    }
    // These are durable codec fixtures, rather than filesystem inventories:
    // absent source generations are deliberately represented by their journals.
    // The original problem files represent content reinserted by an outside
    // writer after pass 3; close must preserve these remaining subtrees too.
    let envelope = |kind: &str, key: &str, values: Vec<Value>| {
        let mut doc = serde_json::json!({"schema":1,"document":kind,
            "platform":if cfg!(windows) {"windows"} else {"unix"},"created_at":TIME});
        doc[key] = values.into();
        serde_json::to_vec(&doc).unwrap()
    };
    fs::write(
        txn.join("plan.json"),
        envelope("archive_plan_inventory", "entries", planned),
    )
    .unwrap();
    fs::write(
        txn.join("cleanup.json"),
        envelope("archive_cleanup", "items", first),
    )
    .unwrap();
    for pass in [2, 3] {
        let items = (0..4_096)
            .map(|i| make_item(&pass.to_string(), i, "quarantine", "new".into()))
            .collect();
        fs::write(
            txn.join(format!("sweep-{pass}.json")),
            envelope("archive_cleanup", "items", items),
        )
        .unwrap();
    }
    let retired = snapshot(&txn.join("retired"));
    let mut previous = None;
    for _ in 0..2 {
        let out = execute_bounded(
            f.command(&["archive", "--resume", "--apply", "--json"]),
            Duration::from_secs(300),
        );
        assert_eq!(out.status.code(), Some(9), "{out:?}");
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        let cleanup = report["resumed"][0]["cleanup"].clone();
        assert_eq!(cleanup["unsettled"].as_array().unwrap().len(), 64);
        assert!(cleanup["unsettled_dropped"].as_u64().unwrap() > 28_000);
        if let Some(previous) = previous {
            assert_eq!(cleanup, previous);
        }
        previous = Some(cleanup);
        assert_eq!(snapshot(&txn.join("retired")), retired);
    }
    for name in ["retired", "fetch", "submit", "facts", "trash", "delete"] {
        fs::create_dir_all(txn.join(name)).unwrap();
        fs::write(txn.join(name).join("sentinel"), name).unwrap();
    }
    // Closing replay must derive all 48,186 rows from the journals, including
    // the entries beyond the 64-item human report cap, and be byte-stable.
    let mut cmd = close_command(&f, &txn, true);
    cmd.env("CPF_STORAGE_CRASH_AT", "archive.record_published");
    let out = execute_bounded(cmd, Duration::from_secs(300));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("CPF-CRASH-AT archive.record_published"),
        "{out:?}"
    );
    let bytes = fs::read(quarantine.join("record.json")).unwrap();
    assert!(bytes.len() <= 1_048_576 + 56_390 * 1_600);
    let record: Value = serde_json::from_slice(&bytes).unwrap();
    let items = record["items"].as_array().unwrap();
    assert_eq!(items.len(), 48_186);
    let mut unique = BTreeSet::new();
    for item in items {
        assert!(serde_json::to_vec(item).unwrap().len() <= 1_600);
        assert!(unique.insert((
            item["pass"].as_str().unwrap(),
            item["tree"].as_str().unwrap(),
            item["path"].as_str().unwrap()
        )));
        if item["pass"] == "1" {
            assert_eq!(item["outcome"], "unsettled");
            assert_eq!(item["reason"], "replaced");
        } else if item["pass"] == "redirect" {
            assert_eq!(
                item["outcome"],
                if item["path"] == first_path {
                    "quarantined"
                } else {
                    "unsettled"
                }
            );
        } else if item["pass"] == "2" || item["pass"] == "3" {
            assert_eq!(item["reason"], "vanished");
        } else if item["pass"] == "close" {
            let tree = item["tree"].as_str().unwrap();
            assert_eq!(item["files"], if tree == "retired" { "3" } else { "1" });
            let bytes = tree.len()
                + if tree == "retired" {
                    BASE.len() + b"int main() {}\n".len()
                } else {
                    0
                };
            assert_eq!(item["bytes"], bytes.to_string());
        }
    }
    for pass in ["1", "redirect", "2", "3"] {
        let count = if matches!(pass, "1" | "redirect") {
            19_994
        } else {
            4_096
        };
        for index in 0..count {
            let path = long_path(index);
            assert!(unique.contains(&(pass, "submit", path.as_str())));
        }
    }
    let out = execute_bounded(close_command(&f, &txn, true), Duration::from_secs(300));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(!txn.exists());
    assert_eq!(fs::read(quarantine.join("record.json")).unwrap(), bytes);
    for name in ["retired", "fetch", "submit", "facts", "trash", "delete"] {
        assert_eq!(
            fs::read(
                quarantine
                    .join("files")
                    .join("close")
                    .join(name)
                    .join("sentinel")
            )
            .unwrap(),
            name.as_bytes()
        );
    }
    resume(&f, 0);
    assert_eq!(fs::read(quarantine.join("record.json")).unwrap(), bytes);
}
