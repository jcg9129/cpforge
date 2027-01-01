//! Quarantine command conformance uses the real binary on all three platforms.
use super::recovery::{abort, execute};
use super::*;

const NOW: &str = "2026-12-01T00:00:00.000Z";
const OLD: &str = "2026-11-01T00:00:00.000Z";
const SID: &str = "p-20261123T101500000Z-0123456789abcdef";

fn id(index: usize) -> String {
    format!("20261123101500123-{index:016x}")
}
fn entry(f: &Fixture, index: usize, time: Option<&str>) -> PathBuf {
    let path = f.path(".cpforge/quarantine").join(id(index));
    let files = path.join("files").join("1").join("problem");
    fs::create_dir_all(&files).unwrap();
    fs::write(files.join("sentinel"), b"quarantined user bytes").unwrap();
    if let Some(time) = time {
        let record = serde_json::json!({
            "schema": 1, "document": "quarantine_record",
            "platform": if cfg!(windows) { "windows" } else { "unix" },
            "id": id(index), "created_at": time,
            "origin": {"kind":"archive", "identity":"local:p", "dir":"p", "snapshot":SID,
                "snapshot_path": serde_json::from_slice::<Value>(&cpforge::report::wire::encode_native(
                    f.archive.0.join("local").join("p").join(SID).as_os_str())).unwrap()},
            "items": [{"pass":"1", "tree":"problem", "path":"sentinel", "kind":"file",
                "size":"22", "sha256":sha(b"quarantined user bytes"), "reason":"cleanup_mode", "outcome":"quarantined"}]
        });
        fs::write(
            path.join("record.json"),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
    }
    path
}
fn pending(f: &Fixture, index: usize) -> PathBuf {
    // A malformed journal is still an open transaction; rule R preserves it.
    let txn = f.path(".cpforge/archive").join(id(index));
    fs::create_dir_all(&txn).unwrap();
    fs::write(txn.join("journal.toml"), b"incomplete hand-edited journal").unwrap();
    entry(f, index, None)
}
fn command(f: &Fixture, args: &[&str]) -> Command {
    let mut command = f.command(args);
    command.env("CPF_STORAGE_ORG_NOW", NOW);
    command
}
fn human(f: &Fixture, args: &[&str], code: i32) -> String {
    let out = execute(command(f, args));
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    let output = String::from_utf8(out.stdout).unwrap();
    assert!(output.is_empty() || output.ends_with('\n'), "{output:?}");
    assert!(!output.starts_with('{'), "{output:?}");
    output
}
fn refused(f: &Fixture, args: &[&str]) -> String {
    let out = execute(command(f, args));
    assert_eq!(out.status.code(), Some(8), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(!error.is_empty());
    error
}
fn selected(output: &str, action: &str) -> Vec<String> {
    output
        .lines()
        .map(|line| {
            line.strip_prefix(action)
                .unwrap_or_else(|| panic!("expected {action:?}: {line}"))
                .strip_prefix(' ')
                .unwrap()
                .split_once(' ')
                .unwrap()
                .0
                .to_owned()
        })
        .collect()
}

#[test]
fn quarantine_listing_is_lock_free_and_byte_identical() {
    // AR-7.01: records and user payloads are never repaired by a reader.
    let f = Fixture::new();
    entry(&f, 1, Some(OLD));
    pending(&f, 2);
    entry(&f, 3, None);
    let malformed = entry(&f, 4, None);
    fs::write(malformed.join("record.json"), b"broken").unwrap();
    let newer = entry(&f, 5, None);
    fs::write(newer.join("record.json"), b"{\"schema\":2}").unwrap();
    let unreadable = entry(&f, 6, None);
    fs::create_dir(unreadable.join("record.json")).unwrap();
    let purge = f
        .path(".cpforge/quarantine")
        .join(format!(".purge-{}", id(7)));
    fs::create_dir_all(&purge).unwrap();
    fs::write(purge.join("leftover"), b"must not recover during ls").unwrap();
    let before = snapshot(&f.workspace.0);
    // The held lock must not be read through another handle on Windows.
    let lock = f.workspace.lock();
    let guard = lock.acquire("listing test").unwrap();
    // Lock acquisition recovers the leftover; re-create it while holding the lock.
    fs::create_dir_all(&purge).unwrap();
    fs::write(purge.join("leftover"), b"must not recover during ls").unwrap();
    let listing = human(&f, &["quarantine", "ls"], 0);
    let entries: Vec<_> = listing.lines().collect();
    assert_eq!(entries.len(), 6);
    assert_eq!(
        entries[0],
        format!(
            "{} state=ready created_at={OLD} age_days=30 origin=local:p snapshot={SID} items=1 bytes=22 unsettled=0",
            id(1)
        )
    );
    for (index, state) in [
        "pending",
        "record_missing",
        "malformed",
        "too_new",
        "unreadable",
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            entries[index + 1],
            format!(
                "{} state={state} created_at=? age_days=? origin=? snapshot=? items=? bytes=? unsettled=?",
                id(index + 2)
            )
        );
    }
    assert_eq!(human(&f, &["quarantine", "ls"], 0), listing);
    // A plan also reads without waiting for the held lock or running recovery.
    assert_eq!(
        selected(&human(&f, &["quarantine", "purge"], 0), "would remove"),
        vec![id(1)]
    );
    drop(guard);
    assert_eq!(snapshot(&f.workspace.0), before);
}

#[test]
fn quarantine_retention_boundaries_and_explicit_selection() {
    // AR-7.02: compare milliseconds, including the exact cutoff and future dates.
    let f = Fixture::new();
    entry(&f, 1, Some(OLD));
    entry(&f, 2, Some("2026-11-01T00:00:00.001Z"));
    entry(&f, 3, Some("2026-12-01T00:00:00.001Z"));
    let pending_path = pending(&f, 4);
    let malformed = entry(&f, 5, None);
    fs::write(malformed.join("record.json"), b"{malformed").unwrap();
    let missing = entry(&f, 6, None);
    pending(&f, 7);
    // A published record does not close the owning transaction.
    entry(&f, 7, Some(OLD));
    let before = snapshot(&f.workspace.0);
    let plan = human(&f, &["quarantine", "purge"], 0);
    assert_eq!(selected(&plan, "would remove"), vec![id(1)]);
    assert!(plan.contains("state=ready"), "{plan}");
    assert_eq!(snapshot(&f.workspace.0), before);
    f.write(
        "cpforge.toml",
        "schema=1\n[archive.quarantine]\nretention_days=0\n",
    );
    let before = snapshot(&f.workspace.0);
    assert_eq!(
        selected(&human(&f, &["quarantine", "purge"], 0), "would remove"),
        vec![id(1), id(2)]
    );
    assert_eq!(
        selected(
            &human(&f, &["quarantine", "purge", &id(3)], 0),
            "would remove"
        ),
        vec![id(3)]
    );
    assert_eq!(snapshot(&f.workspace.0), before);
    for apply in [false, true] {
        let mut args = vec!["quarantine", "purge"];
        let ready_id = id(1);
        let pending_id = id(4);
        args.extend([ready_id.as_str(), pending_id.as_str()]);
        if apply {
            args.push("--apply");
        }
        let saved = snapshot(&f.workspace.0);
        let error = refused(&f, &args);
        assert!(error.contains("pending"), "{error}");
        assert_eq!(snapshot(&f.workspace.0), saved);
        assert!(pending_path.exists());
        let published_id = id(7);
        let mut published = vec!["quarantine", "purge", published_id.as_str()];
        if apply {
            published.push("--apply");
        }
        assert!(refused(&f, &published).contains("pending"));
        assert_eq!(snapshot(&f.workspace.0), saved);
    }
    f.write(
        "cpforge.toml",
        "schema=1\n[archive.quarantine]\nretention_days=30\n",
    );
    let applied = human(&f, &["quarantine", "purge", "--apply"], 0);
    assert_eq!(selected(&applied, "removed"), vec![id(1)]);
    assert!(!f.path(".cpforge/quarantine").join(id(1)).exists());
    for index in 2..=7 {
        assert!(f.path(".cpforge/quarantine").join(id(index)).exists());
    }
    let malformed_id = id(5);
    let missing_id = id(6);
    let named = [
        "quarantine",
        "purge",
        malformed_id.as_str(),
        missing_id.as_str(),
    ];
    let before = snapshot(&f.workspace.0);
    let plan = human(&f, &named, 0);
    assert_eq!(selected(&plan, "would remove"), vec![id(5), id(6)]);
    assert!(plan.contains("state=malformed"), "{plan}");
    assert!(plan.contains("state=record_missing"), "{plan}");
    assert_eq!(snapshot(&f.workspace.0), before);
    let mut apply = named.to_vec();
    apply.push("--apply");
    let result = human(&f, &apply, 0);
    assert_eq!(selected(&result, "removed"), vec![id(5), id(6)]);
    assert!(!malformed.exists());
    assert!(!missing.exists());
    // Named entries that already vanished are success, including repeated ids.
    assert!(human(&f, &["quarantine", "purge", &id(5), &id(5), "--apply"], 0).is_empty());
}

#[test]
fn quarantine_is_never_automatically_purged() {
    // AR-7.03: every operation acquires the lock and runs ordinary recovery.
    let f = Fixture::new();
    entry(&f, 1, Some("2000-01-01T00:00:00.000Z"));
    entry(&f, 2, Some(OLD));
    pending(&f, 3);
    let malformed = entry(&f, 4, None);
    fs::write(malformed.join("record.json"), b"malformed").unwrap();
    let before = snapshot(&f.path(".cpforge/quarantine"));
    for _ in 0..1_000 {
        let out = execute(command(&f, &["tag", "p", "kept"]));
        assert_eq!(out.status.code(), Some(0), "{out:?}");
    }
    assert_eq!(snapshot(&f.path(".cpforge/quarantine")), before);
}

#[test]
fn quarantine_purge_crashes_recover_only_authorized_entries() {
    // AR-7.04: ls does not recover; the next unrelated locked command does.
    for (point, record_kind) in [
        ("purge.renamed", "valid"),
        ("purge.deleting#1", "valid"),
        ("purge.renamed", "malformed"),
        ("purge.deleting#1", "malformed"),
        ("purge.renamed", "unreadable"),
        ("purge.deleting#1", "unreadable"),
    ] {
        let f = Fixture::new();
        let selected = entry(&f, 1, Some(OLD));
        if record_kind == "malformed" {
            fs::write(selected.join("record.json"), b"malformed").unwrap();
        } else if record_kind == "unreadable" {
            fs::remove_file(selected.join("record.json")).unwrap();
            fs::create_dir(selected.join("record.json")).unwrap();
        }
        entry(&f, 2, Some(OLD));
        pending(&f, 3);
        f.write("outside/sentinel", b"outside the selected entry");
        // A link inside the selected payload must never cause a walk outside it.
        #[cfg(unix)]
        std::os::unix::fs::symlink(f.path("outside"), selected.join("files").join("outside"))
            .unwrap();
        #[cfg(windows)]
        {
            let out = Command::new("cmd.exe")
                .args(["/C", "mklink", "/J"])
                .arg(selected.join("files").join("outside"))
                .arg(f.path("outside"))
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::OsStringExt;
            fs::write(
                selected
                    .join("files")
                    .join(std::ffi::OsString::from_vec(vec![0xff])),
                b"raw name",
            )
            .unwrap();
        }
        let before = snapshot(&f.workspace.0);
        abort(
            command(&f, &["quarantine", "purge", &id(1), "--apply"]),
            point,
        );
        let purge = selected.with_file_name(format!(".purge-{}", id(1)));
        assert!(!selected.exists());
        assert!(purge.exists());
        let leftover = snapshot(&purge);
        let listing = human(&f, &["quarantine", "ls"], 0);
        assert_eq!(listing.lines().count(), 2);
        assert!(
            listing.contains(&format!("{} state=ready", id(2))),
            "{listing}"
        );
        assert!(
            listing.contains(&format!("{} state=pending", id(3))),
            "{listing}"
        );
        assert_eq!(snapshot(&purge), leftover);
        let out = execute(command(&f, &["clean", "--apply"]));
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(!purge.exists());
        let mut expected = before;
        let relative = Path::new(".cpforge").join("quarantine").join(id(1));
        expected.retain(|path, _| !path.starts_with(&relative));
        assert_eq!(snapshot(&f.workspace.0), expected);
    }
}

#[test]
fn quarantine_purge_preserves_newer_records_and_reports_partial_rename() {
    let f = Fixture::new();
    let first = entry(&f, 1, Some(OLD));
    let second = entry(&f, 2, Some(OLD));
    let newer = entry(&f, 3, None);
    fs::write(newer.join("record.json"), b"{\"schema\":2}").unwrap();
    let before = snapshot(&f.workspace.0);
    let error = refused(&f, &["quarantine", "purge", &id(1), &id(3), "--apply"]);
    assert!(error.contains("too_new"), "{error}");
    assert_eq!(snapshot(&f.workspace.0), before);
    let collision = first.with_file_name(format!(".purge-{}", id(1)));
    fs::create_dir(&collision).unwrap();
    // Existing recovery preserves this newer-schema leftover, so the exclusive
    // rename fails deterministically on every OS without replacing its bytes.
    fs::write(collision.join("record.json"), b"{\"schema\":2}").unwrap();
    fs::write(collision.join("sentinel"), b"newer owned metadata").unwrap();
    let saved = snapshot(&collision);
    let first_before = snapshot(&first);
    let newer_before = snapshot(&newer);
    let result = human(&f, &["quarantine", "purge", &id(1), &id(2), "--apply"], 9);
    let lines: Vec<_> = result.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(
        lines[0].starts_with(&format!("failed {} ", id(1))),
        "{result}"
    );
    assert!(!lines[0].split_once(": ").unwrap().1.is_empty(), "{result}");
    assert!(
        lines[1].starts_with(&format!("removed {} ", id(2))),
        "{result}"
    );
    assert_eq!(snapshot(&first), first_before);
    assert_eq!(snapshot(&newer), newer_before);
    assert!(first.exists());
    assert!(!second.exists());
    assert!(newer.exists());
    assert_eq!(snapshot(&collision), saved);
}

#[test]
fn quarantine_enumeration_errors_and_empty_plans_do_not_write() {
    let f = Fixture::new();
    let before = snapshot(&f.workspace.0);
    assert_eq!(human(&f, &["quarantine", "ls"], 0), "quarantine is empty\n");
    assert!(human(&f, &["quarantine", "purge"], 0).is_empty());
    assert_eq!(snapshot(&f.workspace.0), before);
    f.write(".cpforge/quarantine", b"not a directory");
    let before = snapshot(&f.workspace.0);
    for args in [
        &["quarantine", "ls"][..],
        &["quarantine", "purge"][..],
        &["quarantine", "purge", "--apply"][..],
    ] {
        refused(&f, args);
        assert_eq!(snapshot(&f.workspace.0), before);
    }
}

#[test]
fn quarantine_rejects_json_before_creating_anything() {
    let f = Fixture::new();
    // A selected, eligible entry proves even --apply is refused before mutation.
    entry(&f, 1, Some(OLD));
    let before = snapshot(&f.workspace.0);
    let archive_before = snapshot(&f.archive.0);
    for args in [
        &["quarantine", "ls", "--json"][..],
        &["quarantine", "purge", "--json"][..],
        &["quarantine", "purge", "--apply", "--json"][..],
    ] {
        let out = execute(command(&f, args));
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(out.stdout.is_empty(), "{out:?}");
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(error.contains("unexpected argument '--json'"), "{error}");
        assert!(error.contains("Usage:"), "{error}");
        assert_eq!(snapshot(&f.workspace.0), before);
        assert_eq!(snapshot(&f.archive.0), archive_before);
    }
}

#[test]
fn quarantine_invalid_retention_is_a_read_only_refusal() {
    let f = Fixture::new();
    entry(&f, 1, Some(OLD));
    f.write(
        "cpforge.toml",
        "schema=1\n[archive.quarantine]\nretention_days=-1\n",
    );
    let before = snapshot(&f.workspace.0);
    // Listing does not need retention configuration.
    assert!(human(&f, &["quarantine", "ls"], 0).contains("state=ready"));
    for args in [
        &["quarantine", "purge"][..],
        &["quarantine", "purge", "--apply"][..],
    ] {
        assert!(refused(&f, args).contains("retention_days"));
        assert_eq!(snapshot(&f.workspace.0), before);
    }
}
