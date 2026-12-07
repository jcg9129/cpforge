//! Maintenance inspects durable archive state without performing user cleanup.
use super::cleanup::at_command;
use super::recovery::{abort, execute, resume};
use super::retirement::{command, transactions};
use super::*;

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}
fn run(f: &Fixture, args: &[&str]) -> Output {
    let out = execute(f.command(args));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    out
}
fn id(index: usize) -> String {
    format!("20261123101500123-{index:016x}")
}
fn entry(f: &Fixture, index: usize, record: Option<Value>) -> PathBuf {
    let path = f.path(".cpforge/quarantine").join(id(index));
    fs::create_dir_all(path.join("files")).unwrap();
    let files = path.join("files").join("1").join("problem");
    fs::create_dir_all(&files).unwrap();
    fs::write(files.join("sentinel"), b"quarantined user bytes").unwrap();
    if let Some(record) = record {
        fs::write(
            path.join("record.json"),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
    }
    path
}

#[test]
fn fsck_and_status_report_open_phases_and_unsettled_items_without_cleaning() {
    // AR-11.01: valid phases, closing intent and non-valid journals; rule R
    // leaves these states open, and fsck --apply never runs user cleanup.
    for phase in ["retiring", "retired", "closing", "malformed", "too_new"] {
        let f = Fixture::new();
        abort(
            command(&f, "quarantine"),
            if phase == "retiring" {
                "archive.journal_published"
            } else {
                "archive.cleanup_planned"
            },
        );
        let txn = transactions(&f).remove(0);
        if phase == "retiring" {
            fs::rename(f.path("problems/p"), f.path("original-problem")).unwrap();
        } else if phase == "closing" {
            let mut cmd = f.command(&[
                "archive",
                "--close",
                txn.file_name().unwrap().to_str().unwrap(),
                "--apply",
            ]);
            cmd.env("CPF_STORAGE_CRASH_AT", "archive.closing");
            let out = execute(cmd);
            assert!(
                text(&out).contains("CPF-CRASH-AT archive.closing"),
                "{out:?}"
            );
        } else if phase == "malformed" {
            fs::write(txn.join("journal.toml"), b"broken journal").unwrap();
        } else if phase == "too_new" {
            fs::write(txn.join("journal.toml"), b"schema=2\n").unwrap();
        } else {
            fs::remove_file(txn.join("retired").join("main.cpp")).unwrap();
        }
        let pending = f.path(".cpforge/quarantine").join(txn.file_name().unwrap());
        fs::create_dir_all(pending.join("files")).unwrap();
        fs::write(
            pending.join("files").join("sentinel"),
            b"pending quarantine",
        )
        .unwrap();
        let before = snapshot(&txn);
        let quarantine = snapshot(&pending);
        for args in [
            &["fsck"][..],
            &["fsck", "--apply"][..],
            &["status", "--all"][..],
        ] {
            let out = run(&f, args);
            let text = text(&out);
            assert!(
                text.contains(txn.file_name().unwrap().to_str().unwrap()),
                "{text}"
            );
            assert!(text.contains("archive_incomplete"), "{text}");
            assert!(
                text.contains(if args[0] == "fsck" {
                    "lease=free"
                } else {
                    "lease=unprobed"
                }),
                "{text}"
            );
            assert!(
                text.contains(&format!(
                    "phase={}",
                    if matches!(phase, "malformed" | "too_new") {
                        "unknown"
                    } else {
                        phase
                    }
                )),
                "{text}"
            );
            if phase == "retired" {
                assert!(text.contains("unsettled=2"), "{text}");
                assert!(text.contains("problem/main.cpp: vanished"), "{text}");
                assert!(text.contains("problem/problem.toml: pending"), "{text}");
            }
            if matches!(phase, "malformed" | "too_new") {
                assert!(text.contains(phase), "{text}");
            }
            if args[0] == "fsck" {
                assert!(text.contains("pending"), "{text}");
            }
            assert_eq!(snapshot(&txn), before);
            assert_eq!(snapshot(&pending), quarantine);
        }
    }
}

#[test]
fn fsck_reports_quarantine_states_purges_unexpected_entries_and_invalid_origin() {
    // AR-11.01: ready, pending (above), record_missing, malformed, too_new,
    // purge leftovers, unexpected entries and a non-identity origin.
    let f = Fixture::new();
    f.write(
        "problems/p/problem.toml",
        BASE.replace("id='local:p'", "id='local:p'\norigin='not an identity'"),
    );
    let ready = entry(
        &f,
        1,
        Some(
            serde_json::json!({"schema":1,"document":"quarantine_record",
        "platform":if cfg!(windows) {"windows"} else {"unix"},"id":id(1),"created_at":TIME,
        "origin":{"kind":"archive","identity":null,"dir":null,"snapshot":null,"snapshot_path":null},"items":[{"pass":"1","tree":"problem","path":"sentinel","kind":"file","size":"22","sha256":sha(b"quarantined user bytes"),"reason":"cleanup_mode","outcome":"quarantined"}]}),
        ),
    );
    let missing = entry(&f, 2, None);
    let malformed = entry(
        &f,
        3,
        Some(serde_json::json!({"schema":1,"document":"quarantine_record","platform":"unix"})),
    );
    let newer = entry(&f, 4, Some(serde_json::json!({"schema":2})));
    f.write(
        ".cpforge/archive/unexpected",
        b"unexpected transaction entry",
    );
    f.write(
        ".cpforge/quarantine/unexpected",
        b"unexpected quarantine entry",
    );
    let purge = f
        .path(".cpforge/quarantine")
        .join(format!(".purge-{}", id(5)));
    fs::create_dir(&purge).unwrap();
    fs::write(purge.join("sentinel"), b"previously authorized purge").unwrap();
    let saved: Vec<_> = [&ready, &missing, &malformed, &newer]
        .iter()
        .map(|path| snapshot(path))
        .collect();
    let out = run(&f, &["fsck", "--apply"]);
    let output = text(&out);
    for finding in [
        "ready",
        "record_missing",
        "malformed",
        "too_new",
        "purge leftover",
        "unexpected archive entry",
        "unexpected quarantine entry",
        "invalid origin",
    ] {
        assert!(output.contains(finding), "{finding}: {output}");
    }
    assert!(!purge.exists());
    for (path, before) in [&ready, &missing, &malformed, &newer].iter().zip(saved) {
        assert_eq!(snapshot(path), before);
    }
    assert_eq!(
        fs::read(f.path(".cpforge/archive/unexpected")).unwrap(),
        b"unexpected transaction entry"
    );
    assert_eq!(
        fs::read(f.path(".cpforge/quarantine/unexpected")).unwrap(),
        b"unexpected quarantine entry"
    );
}

#[test]
fn clean_preserves_open_transactions_and_every_quarantine_byte() {
    // AR-11.02: held and free owners, plus an unsettled transaction.
    let f = Fixture::new();
    let (out, _) = at_command(command(&f, "quarantine"), "archive.item_moved#1", || {
        let txn = transactions(&f).remove(0);
        let retired = snapshot(&txn.join("retired"));
        let record = fs::read(txn.join("cleanup.json")).unwrap();
        let quarantine = snapshot(&f.path(".cpforge/quarantine"));
        let out = run(&f, &["fsck", "--apply"]);
        assert!(text(&out).contains("lease=held"), "{out:?}");
        run(&f, &["clean", "--apply"]);
        // A held Windows lease cannot be read by another handle.
        assert_eq!(snapshot(&txn.join("retired")), retired);
        assert_eq!(fs::read(txn.join("cleanup.json")).unwrap(), record);
        assert_eq!(snapshot(&f.path(".cpforge/quarantine")), quarantine);
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let f = Fixture::new();
    abort(command(&f, "quarantine"), "archive.cleanup_planned");
    let txn = transactions(&f).remove(0);
    fs::remove_file(txn.join("retired").join("main.cpp")).unwrap();
    resume(&f, 9);
    entry(&f, 1, None);
    let archive = snapshot(&f.path(".cpforge/archive"));
    let quarantine = snapshot(&f.path(".cpforge/quarantine"));
    run(&f, &["clean", "--apply"]);
    assert_eq!(snapshot(&f.path(".cpforge/archive")), archive);
    assert_eq!(snapshot(&f.path(".cpforge/quarantine")), quarantine);
}

#[test]
fn newer_archive_records_are_reported_and_preserved_by_maintenance_and_recovery() {
    // AR-11.03: schema-first readers must not require any schema-1 fields.
    for kind in ["journal", "manifest", "cleanup", "quarantine", "root"] {
        let f = Fixture::new();
        abort(command(&f, "quarantine"), "archive.cleanup_planned");
        let txn = transactions(&f).remove(0);
        let path = match kind {
            "journal" => txn.join("journal.toml"),
            "manifest" => super::publication::published(&f)
                .remove(0)
                .join("manifest.json"),
            "cleanup" => txn.join("cleanup.json"),
            "quarantine" => f
                .path(".cpforge/quarantine")
                .join(txn.file_name().unwrap())
                .join("record.json"),
            "root" => f.archive.0.join(".cpforge-archive").join("root.toml"),
            _ => unreachable!(),
        };
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            if matches!(kind, "journal" | "root") {
                b"schema=2\n".as_slice()
            } else {
                b"{\"schema\":2}".as_slice()
            },
        )
        .unwrap();
        let bytes = fs::read(&path).unwrap();
        let retired = snapshot(&txn.join("retired"));
        for args in [&["fsck"][..], &["fsck", "--apply"][..]] {
            let out = run(&f, args);
            let output = text(&out);
            assert!(output.contains("too_new"), "{kind}: {output}");
            assert!(
                output.contains(path.file_name().unwrap().to_str().unwrap())
                    || kind == "quarantine",
                "{kind}: {output}"
            );
            assert_eq!(fs::read(&path).unwrap(), bytes);
            assert_eq!(snapshot(&txn.join("retired")), retired);
        }
        run(&f, &["clean", "--apply"]);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let out = execute(f.command(&["archive", "--resume", "--apply", "--json"]));
        assert_eq!(
            out.status.code(),
            Some(if kind == "journal" { 8 } else { 9 }),
            "{out:?}"
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(snapshot(&txn.join("retired")), retired);
    }
}

#[test]
fn finishing_recovery_preserves_newer_metadata_instead_of_tearing_it_down() {
    // AR-11.03 also applies after finishing intent, including a partly torn
    // down transaction. A previous schema-1 intent cannot delete newer data.
    for point in ["archive.finishing", "archive.teardown#1"] {
        for name in ["journal.toml", "cleanup.json"] {
            let f = Fixture::new();
            abort(command(&f, "quarantine"), point);
            let txn = transactions(&f).remove(0);
            fs::write(
                txn.join(name),
                if name.ends_with("json") {
                    b"{\"schema\":2}".as_slice()
                } else {
                    b"schema=2\n".as_slice()
                },
            )
            .unwrap();
            let archive = snapshot(&txn);
            let quarantine = snapshot(&f.path(".cpforge/quarantine"));
            let out = run(&f, &["fsck", "--apply"]);
            assert!(text(&out).contains("too_new"), "{out:?}");
            assert_eq!(snapshot(&txn), archive);
            assert_eq!(snapshot(&f.path(".cpforge/quarantine")), quarantine);
            run(&f, &["clean", "--apply"]);
            assert_eq!(snapshot(&txn), archive);
        }
    }
}

#[test]
fn fsck_reports_newer_snapshots_without_an_open_transaction() {
    let f = Fixture::new();
    let out = execute(command(&f, "quarantine"));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(transactions(&f).is_empty());
    let manifest = super::publication::published(&f)
        .remove(0)
        .join("manifest.json");
    fs::write(&manifest, b"{\"schema\":2}").unwrap();
    f.write(
        "cpforge.toml",
        format!(
            "schema=1\n[archive]\nroots=[{}]\n",
            serde_json::to_string(&f.archive.0.to_str().unwrap()).unwrap()
        ),
    );
    let archive = snapshot(&f.archive.0);
    for args in [&["fsck"][..], &["fsck", "--apply"][..]] {
        let out = run(&f, args);
        let output = text(&out);
        assert!(output.contains("manifest.json: too_new"), "{output}");
        assert_eq!(snapshot(&f.archive.0), archive);
    }
}

#[test]
fn newer_initialization_and_purge_records_survive_every_locked_command() {
    let f = Fixture::new();
    let txn = f.path(".cpforge/archive").join(id(1));
    fs::create_dir_all(&txn).unwrap();
    fs::write(txn.join("cleanup.json"), b"{\"schema\":2}").unwrap();
    let purge = f
        .path(".cpforge/quarantine")
        .join(format!(".purge-{}", id(2)));
    fs::create_dir_all(&purge).unwrap();
    fs::write(purge.join("record.json"), b"{\"schema\":2}").unwrap();
    fs::write(purge.join("sentinel"), b"newer quarantine content").unwrap();
    let archive = snapshot(&txn);
    let quarantine = snapshot(&purge);
    for args in [
        &["fsck", "--apply"][..],
        &["clean", "--apply"][..],
        &["tag", "p", "kept"][..],
    ] {
        let out = run(&f, args);
        assert!(text(&out).contains("too_new"), "{out:?}");
        assert_eq!(snapshot(&txn), archive);
        assert_eq!(snapshot(&purge), quarantine);
    }
}

#[test]
fn fsck_performs_only_retirement_roll_forward_and_finishing_teardown() {
    // AR-11.01: acquiring the lock can advance metadata, but never clean a
    // retired file. Finishing already has all content safely in quarantine.
    let f = Fixture::new();
    abort(command(&f, "quarantine"), "archive.retired");
    let txn = transactions(&f).remove(0);
    let before = snapshot(&txn.join("retired"));
    let out = run(&f, &["fsck", "--apply"]);
    assert!(text(&out).contains("phase=retired"), "{out:?}");
    assert_eq!(snapshot(&txn.join("retired")), before);
    assert!(!txn.join("cleanup.json").exists());
    assert!(!f.path(".cpforge/quarantine").exists());
    let f = Fixture::new();
    abort(command(&f, "quarantine"), "archive.finishing");
    let quarantine = snapshot(&f.path(".cpforge/quarantine"));
    run(&f, &["fsck", "--apply"]);
    assert!(transactions(&f).is_empty());
    assert_eq!(snapshot(&f.path(".cpforge/quarantine")), quarantine);
}

#[test]
fn fsck_reports_unreadable_journals_and_missing_or_unprobeable_leases() {
    for state in ["unreadable", "absent", "failed"] {
        let f = Fixture::new();
        abort(command(&f, "quarantine"), "archive.cleanup_planned");
        let txn = transactions(&f).remove(0);
        if state == "unreadable" {
            fs::remove_file(txn.join("journal.toml")).unwrap();
            fs::create_dir(txn.join("journal.toml")).unwrap();
        } else {
            fs::remove_file(txn.join("lease")).unwrap();
            if state == "failed" {
                fs::create_dir(txn.join("lease")).unwrap();
            }
        }
        let before = snapshot(&txn);
        let out = run(&f, &["fsck", "--apply"]);
        assert!(text(&out).contains(state), "{state}: {out:?}");
        assert_eq!(snapshot(&txn), before);
    }
}
