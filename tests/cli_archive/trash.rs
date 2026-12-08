//! Backend doubles run on every OS. Linux also exercises its real home trash.
use super::cleanup::{at_command, at_points, with_writer};
use super::publication::output;
use super::retirement::{command, transactions};
use super::*;
use std::io::Write;

fn result(f: &Fixture) -> Value {
    serde_json::from_slice(&fs::read(transactions(f).remove(0).join("trash-result.json")).unwrap())
        .unwrap()
}
fn bundle(f: &Fixture) -> PathBuf {
    fs::read_dir(transactions(f).remove(0).join("trash"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
}
fn test_bundle(f: &Fixture) -> PathBuf {
    fs::read_dir(f.path("test-trash"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
}
fn quarantined(f: &Fixture, report: &Value) -> PathBuf {
    f.path(".cpforge/quarantine").join(
        report["problems"][0]["cleanup"]["quarantine"]
            .as_str()
            .unwrap(),
    )
}

#[test]
fn backend_results_are_durable_before_any_fallback() {
    // AR-6.01: ignore the return code when deciding whether anything moved.
    for mode in [
        "success",
        "all-error",
        "error",
        "partial",
        "partial-success",
    ] {
        let f = Fixture::new();
        let original = object_identity(&f.path("problems/p/main.cpp"));
        let mut cmd = command(&f, "trash");
        cmd.env("CPF_STORAGE_TRASH_BACKEND", mode);
        let mut saved = Value::Null;
        let (out, report) = at_command(cmd, "archive.trash_result", || {
            saved = result(&f);
            assert_eq!(saved["document"], "archive_trash_result");
            assert_eq!(saved["items"].as_array().unwrap().len(), 2);
            // No fallback has left the bundle before the result is durable.
            assert!(!f.path(".cpforge/quarantine").exists());
            if mode == "error" {
                assert!(bundle(&f).join("problem").join("main.cpp").is_file());
            }
        });
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let cleanup = &report["problems"][0]["cleanup"];
        assert_eq!(cleanup["state"], "complete");
        let partial = matches!(mode, "partial" | "partial-success");
        let moved = matches!(mode, "success" | "all-error");
        assert_eq!(cleanup["trashed"], if moved { 2 } else { 0 });
        assert_eq!(cleanup["snapshot_only"], u32::from(partial));
        assert_eq!(
            cleanup["quarantined"],
            if moved {
                0
            } else if partial {
                1
            } else {
                2
            }
        );
        assert!(transactions(&f).is_empty());
        let first = &saved["items"][0];
        assert_eq!(first["object"], original);
        assert_eq!(
            first["outcome"],
            if moved {
                "trash"
            } else if partial {
                "snapshot_only"
            } else {
                "fallback"
            }
        );
        if mode == "all-error" {
            assert_eq!(first["reason"], "trash_error_after_move");
            assert!(String::from_utf8_lossy(&out.stderr).contains("trash_error_after_move"));
        }
        let main = if moved || partial {
            test_bundle(&f).join("problem").join("main.cpp")
        } else {
            quarantined(&f, &report)
                .join("files")
                .join("1")
                .join("problem")
                .join("main.cpp")
        };
        assert_eq!(object_identity(&main), original);
        assert_eq!(fs::read(main).unwrap(), b"int main() {}\n");
        if !moved {
            let record: Value = serde_json::from_slice(
                &fs::read(quarantined(&f, &report).join("record.json")).unwrap(),
            )
            .unwrap();
            for item in record["items"].as_array().unwrap() {
                assert_eq!(item["reason"], "trash_fallback");
            }
        }
    }
}

#[test]
fn partial_move_of_a_discarded_file_remains_unsettled() {
    // AR-6.01 and AR-5.16. Closing/replaying this state belongs to recovery.
    let f = Fixture::new();
    f.write("cpforge.toml", "schema=1\n[archive]\ndiscard=['notes']\n");
    f.write("problems/p/notes.md", b"discarded notes still protected");
    let mut cmd = command(&f, "trash");
    cmd.env("CPF_STORAGE_TRASH_BACKEND", "partial")
        .env("CPF_STORAGE_TRASH_COUNT", "2");
    let (_, report) = output(cmd, 9);
    let cleanup = &report["problems"][0]["cleanup"];
    assert_eq!(cleanup["state"], "incomplete");
    assert_eq!(cleanup["snapshot_only"], 1);
    assert_eq!(cleanup["quarantined"], 1);
    assert_eq!(
        cleanup["unsettled"],
        serde_json::json!([
            {"path":"problem/notes.md","reason":"absent_after_trash"}
        ])
    );
    let saved = result(&f);
    let notes = saved["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["path"] == "notes.md")
        .unwrap();
    assert_eq!(notes["outcome"], "unsettled");
    assert_eq!(notes["reason"], "absent_after_trash");
    assert_eq!(
        fs::read(test_bundle(&f).join("problem").join("notes.md")).unwrap(),
        b"discarded notes still protected"
    );
    assert!(!quarantined(&f, &report).join("record.json").exists());
    assert!(!transactions(&f).remove(0).join("trash").exists());
}

#[test]
fn a_missing_marked_bundle_never_proves_trash_delivery_on_recovery() {
    use super::recovery::{abort, execute, resume};
    for discarded in [false, true] {
        let f = Fixture::new();
        if discarded {
            f.write("cpforge.toml", "schema=1\n[archive]\ndiscard=['notes']\n");
            f.write("problems/p/notes.md", b"discarded bytes");
        }
        abort(command(&f, "trash"), "archive.trash_marked");
        let txn = transactions(&f).remove(0);
        let missing = bundle(&f);
        let before = snapshot(&missing);
        let relocated = f.path("relocated-bundle");
        fs::rename(&missing, &relocated).unwrap();

        // Stop after the result publication so even the snapshot-only case's
        // durable evidence can be inspected before successful teardown.
        let trace = f.path("recovery-trace");
        let mut cmd = f.command(&["archive", "--resume", "--apply", "--json"]);
        cmd.env("CPF_STORAGE_TRASH_BACKEND", "success")
            .env("CPF_STORAGE_TRASH_DIR", f.path("test-trash"))
            .env("CPF_STORAGE_FSYNC_TRACE", &trace);
        abort(cmd, "archive.trash_result");
        let saved = result(&f);
        assert!(saved["items"].as_array().unwrap().iter().all(|item| {
            item["outcome"] != "trash"
                && if item["path"] == "notes.md" {
                    item["outcome"] == "unsettled" && item["reason"] == "absent_after_trash"
                } else {
                    item["outcome"] == "snapshot_only" && item["reason"] == "trash_unverified"
                }
        }));
        assert!(!fs::read_to_string(&trace).unwrap().contains("trash-call"));
        let report = resume(&f, if discarded { 9 } else { 0 });
        let cleanup = &report["resumed"][0]["cleanup"];
        assert_eq!(cleanup["trashed"], 0);
        assert_eq!(cleanup["snapshot_only"], 2);
        assert_eq!(snapshot(&relocated), before);
        assert!(fs::read_dir(f.path("test-trash")).unwrap().next().is_none());
        if discarded {
            assert_eq!(cleanup["state"], "incomplete");
            assert_eq!(
                cleanup["unsettled"],
                serde_json::json!([{"path":"problem/notes.md","reason":"absent_after_trash"}])
            );
            assert_eq!(result(&f), saved);
            assert_eq!(resume(&f, 9)["resumed"][0]["cleanup"], *cleanup);
            let mut cmd = f.command(&[
                "archive",
                "--close",
                txn.file_name().unwrap().to_str().unwrap(),
                "--apply",
            ]);
            cmd.env("CPF_STORAGE_TRASH_BACKEND", "success");
            let out = execute(cmd);
            assert_eq!(out.status.code(), Some(0), "{out:?}");
        }
        assert!(transactions(&f).is_empty());
        assert_eq!(snapshot(&relocated), before);
    }
}

#[test]
fn an_occupied_fallback_destination_preserves_both_generations_and_advances_other_items() {
    let f = Fixture::new();
    let mut cmd = command(&f, "trash");
    cmd.env("CPF_STORAGE_TRASH_BACKEND", "error");
    let mut destination = PathBuf::new();
    let (out, report) = at_command(cmd, "archive.trash_result", || {
        let transaction = transactions(&f).remove(0);
        destination = f
            .path(".cpforge/quarantine")
            .join(transaction.file_name().unwrap())
            .join("files")
            .join("1")
            .join("problem")
            .join("main.cpp");
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::write(&destination, b"destination owner").unwrap();
    });
    assert_eq!(out.status.code(), Some(9), "{out:?}");
    assert_eq!(report["problems"][0]["cleanup"]["quarantined"], 1);
    assert_eq!(
        report["problems"][0]["cleanup"]["unsettled"],
        serde_json::json!([
            {"path":"problem/main.cpp","reason":"destination_taken"}
        ])
    );
    assert_eq!(fs::read(destination).unwrap(), b"destination owner");
    assert_eq!(
        fs::read(bundle(&f).join("problem").join("main.cpp")).unwrap(),
        b"int main() {}\n"
    );
    assert!(
        quarantined(&f, &report)
            .join("files")
            .join("1")
            .join("problem")
            .join("problem.toml")
            .is_file()
    );
}

#[test]
fn late_write_keeps_the_object_in_the_trash_bundle() {
    // AR-5.02: the writer follows staging renames (on Unix, retirement too).
    let f = Fixture::new();
    let mut original = String::new();
    let (out, report) = with_writer(&f, command(&f, "trash"), "archive.trash_marked", |file| {
        let path = bundle(&f);
        original = object_identity(&path);
        let started: Value = serde_json::from_slice(
            &fs::read(transactions(&f).remove(0).join("trash-started")).unwrap(),
        )
        .unwrap();
        assert_eq!(started["object"], original);
        assert_eq!(started["items"], "2");
        file.write_all(&[b'x'; 1024]).unwrap();
        file.flush().unwrap();
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(report["problems"][0]["cleanup"]["trashed"], 2);
    let path = test_bundle(&f);
    assert_eq!(object_identity(&path), original);
    assert_eq!(
        fs::read(path.join("problem").join("main.cpp")).unwrap(),
        [b'x'; 1024]
    );
}

#[test]
fn availability_lost_after_marking_records_fallback_without_a_backend_call() {
    let f = Fixture::new();
    let mut cmd = command(&f, "trash");
    let trace = f.path("trash-trace");
    cmd.env("CPF_STORAGE_FSYNC_TRACE", &trace);
    let (out, report) = at_points(
        cmd,
        &["archive.trash_marked", "archive.trash_result"],
        |point| {
            if point == "archive.trash_marked" {
                fs::rename(f.path("test-trash"), f.path("trash-away")).unwrap();
            } else {
                let saved = result(&f);
                assert_eq!(saved["cause"], "home_trash_unusable");
                assert!(
                    saved["items"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|i| i["outcome"] == "fallback" && i["reason"] == "trash_unavailable")
                );
                assert!(bundle(&f).join("problem").join("main.cpp").is_file());
                assert!(!f.path(".cpforge/quarantine").exists());
            }
        },
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(report["problems"][0]["cleanup"]["quarantined"], 2);
    assert_eq!(report["problems"][0]["cleanup"]["trashed"], 0);
    assert!(!fs::read_to_string(trace).unwrap().contains("trash-call"));
    assert!(transactions(&f).is_empty());
}

#[cfg(windows)]
#[test]
fn sharing_violation_retries_once_then_preserves_every_file() {
    let f = Fixture::new();
    let mut cmd = command(&f, "trash");
    let trace = f.path("trash-trace");
    cmd.env("CPF_STORAGE_TRASH_BACKEND", "sharing-error")
        .env("CPF_STORAGE_FSYNC_TRACE", &trace);
    let (_, report) = output(cmd, 0);
    assert_eq!(
        fs::read_to_string(trace)
            .unwrap()
            .lines()
            .filter(|line| line.contains("trash-call"))
            .count(),
        2
    );
    assert_eq!(report["problems"][0]["cleanup"]["quarantined"], 2);
}

#[cfg(windows)]
#[test]
fn a_partial_sharing_failure_is_reconciled_without_retrying() {
    let f = Fixture::new();
    let trace = f.path("trash-trace");
    let mut cmd = command(&f, "trash");
    cmd.env("CPF_STORAGE_TRASH_BACKEND", "partial-sharing")
        .env("CPF_STORAGE_FSYNC_TRACE", &trace);
    let (_, report) = output(cmd, 0);
    assert_eq!(
        fs::read_to_string(trace)
            .unwrap()
            .lines()
            .filter(|l| l.contains("trash-call"))
            .count(),
        1
    );
    assert_eq!(report["problems"][0]["cleanup"]["snapshot_only"], 1);
    assert_eq!(report["problems"][0]["cleanup"]["quarantined"], 1);
}

#[cfg(target_os = "linux")]
#[test]
fn unusable_home_trash_is_decided_before_the_first_move() {
    // AR-6.02: missing environment and a linked files directory are unavailable.
    for missing in [true, false] {
        let f = Fixture::new();
        let mut cmd = command(&f, "trash");
        cmd.env_remove("CPF_STORAGE_TRASH_BACKEND")
            .env_remove("CPF_STORAGE_TRASH_DIR");
        if missing {
            cmd.env_remove("HOME").env_remove("XDG_DATA_HOME");
        } else {
            let trash = f.path("data/Trash");
            fs::create_dir_all(&trash).unwrap();
            std::os::unix::fs::symlink(f.path("test-trash"), trash.join("files")).unwrap();
            cmd.env("XDG_DATA_HOME", f.path("data"));
        }
        let (out, report) = at_command(cmd, "archive.cleanup_planned", || {
            let txn = transactions(&f).remove(0);
            let planned: Value =
                serde_json::from_slice(&fs::read(txn.join("cleanup.json")).unwrap()).unwrap();
            for item in planned["items"].as_array().unwrap() {
                assert_eq!(item["decision"], "quarantine");
                assert_eq!(item["reason"], "trash_unavailable");
                assert_eq!(item["cause"], "home_trash_unusable");
            }
            assert!(txn.join("retired").join("main.cpp").is_file());
            assert!(!txn.join("trash-started").exists());
        });
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(report["problems"][0]["cleanup"]["quarantined"], 2);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn unwritable_home_trash_falls_back_before_planning() {
    use std::os::unix::fs::PermissionsExt;
    let uid = Command::new("id").arg("-u").output().unwrap();
    assert!(uid.status.success());
    if uid.stdout == b"0\n" {
        println!(
            "permission denial requires an unprivileged user; mount cases run separately as root"
        );
        return;
    }
    let f = Fixture::new();
    let files = f.path("data/Trash/files");
    fs::create_dir_all(&files).unwrap();
    fs::set_permissions(&files, fs::Permissions::from_mode(0o500)).unwrap();
    let mut cmd = command(&f, "trash");
    cmd.env_remove("CPF_STORAGE_TRASH_BACKEND")
        .env("XDG_DATA_HOME", f.path("data"));
    let (out, report) = at_command(cmd, "archive.cleanup_planned", || {
        let txn = transactions(&f).remove(0);
        let plan: Value =
            serde_json::from_slice(&fs::read(txn.join("cleanup.json")).unwrap()).unwrap();
        assert!(
            plan["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|i| i["reason"] == "trash_unavailable" && i["cause"] == "home_trash_unusable")
        );
    });
    fs::set_permissions(files, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(report["problems"][0]["cleanup"]["quarantined"], 2);
}

#[cfg(target_os = "linux")]
#[test]
fn real_linux_trash_preserves_bundle_identity_and_late_writes() {
    // AR-6.03: no desktop needed; both workspace and XDG_DATA_HOME are test-owned
    // directories on the CI runner's temporary filesystem.
    let f = Fixture::new();
    for directory in ["files", "info"] {
        fs::create_dir_all(f.path("data").join("Trash").join(directory)).unwrap();
    }
    let trace = f.path("trash-trace");
    let mut cmd = command(&f, "trash");
    cmd.env_remove("CPF_STORAGE_TRASH_BACKEND")
        .env_remove("CPF_STORAGE_TRASH_DIR")
        .env("XDG_DATA_HOME", f.path("data"))
        .env("CPF_STORAGE_FSYNC_TRACE", &trace);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(f.path("problems/p/main.cpp"))
        .unwrap();
    let mut original = String::new();
    let (out, report) = at_command(cmd, "archive.trash_marked", || {
        original = object_identity(&bundle(&f));
        file.write_all(&[b'r'; 1024]).unwrap();
        file.flush().unwrap();
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(report["problems"][0]["cleanup"]["trashed"], 2);
    assert_eq!(
        fs::read_to_string(trace)
            .unwrap()
            .lines()
            .filter(|line| line.contains("trash-call"))
            .count(),
        1
    );
    assert!(transactions(&f).is_empty());

    let files: Vec<_> = fs::read_dir(f.path("data/Trash/files"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1);
    assert_eq!(object_identity(&files[0]), original);
    assert_eq!(
        fs::read(files[0].join("problem").join("main.cpp")).unwrap(),
        [b'r'; 1024]
    );
    // The freedesktop trash specification requires both keys; the backend
    // writes DeletionDate only with its `chrono` feature (archive §6.5).
    let name = files[0].file_name().unwrap().to_str().unwrap().to_owned();
    let info =
        fs::read_to_string(f.path("data/Trash/info").join(format!("{name}.trashinfo"))).unwrap();
    let lines: Vec<_> = info.lines().collect();
    assert_eq!(lines.first(), Some(&"[Trash Info]"), "{info}");
    assert!(lines.iter().any(|line| line.starts_with("Path=")), "{info}");
    let date = lines
        .iter()
        .find_map(|line| line.strip_prefix("DeletionDate="))
        .unwrap_or_else(|| panic!("no DeletionDate in {info}"));
    let bytes = date.as_bytes();
    assert_eq!(bytes.len(), 19, "{date}");
    for (i, byte) in bytes.iter().enumerate() {
        match i {
            4 | 7 => assert_eq!(*byte, b'-', "{date}"),
            10 => assert_eq!(*byte, b'T', "{date}"),
            13 | 16 => assert_eq!(*byte, b':', "{date}"),
            _ => assert!(byte.is_ascii_digit(), "{date}"),
        }
    }
}

fn fixture_at(path: PathBuf) -> Fixture {
    fs::create_dir(&path).unwrap();
    let f = Fixture {
        workspace: Directory(cpforge::storage::paths::plain(
            &fs::canonicalize(path).unwrap(),
        )),
        archive: Directory::new(),
        problem: "p",
        identity: "local:p",
    };
    f.write("cpforge.toml", "schema=1\n");
    f.write("user.toml", "schema=1\n");
    f.write("problems/p/problem.toml", BASE);
    f.write("problems/p/main.cpp", "int main() {}\n");
    drop(f.workspace.lock().acquire("fixture").unwrap());
    f
}

#[cfg(target_os = "linux")]
mod linux_mounts {
    use super::*;

    struct Mount(PathBuf);
    impl Mount {
        fn tmpfs(path: &Path) -> Self {
            fs::create_dir_all(path).unwrap();
            let status = Command::new("mount")
                .args(["-t", "tmpfs", "-o", "size=64m", "none"])
                .arg(path)
                .status()
                .unwrap();
            assert!(status.success(), "this fixture requires mount privileges");
            Self(path.into())
        }
    }
    impl Drop for Mount {
        fn drop(&mut self) {
            // Child processes can keep the mount busy for a moment after they
            // exit; retry, then detach lazily. Teardown never fails the test.
            for _ in 0..20 {
                if Command::new("umount")
                    .arg(&self.0)
                    .status()
                    .is_ok_and(|s| s.success())
                {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            if !Command::new("umount")
                .arg("-l")
                .arg(&self.0)
                .status()
                .is_ok_and(|s| s.success())
            {
                eprintln!("warning: could not unmount {}", self.0.display());
            }
        }
    }

    #[test]
    #[ignore = "requires mount privileges; CI invokes this fixture with sudo"]
    fn home_and_files_mount_boundaries_never_call_the_backend() {
        // AR-6.02: a per-volume trash cannot make a cross-mount home safe.
        let volume = Directory::new();
        let _volume_mount = Mount::tmpfs(&volume.0);
        let home = Directory::new();
        let f = fixture_at(volume.0.join("workspace"));
        let uid = Command::new("id").arg("-u").output().unwrap();
        assert!(uid.status.success());
        let per_volume = volume.0.join(format!(
            ".Trash-{}",
            String::from_utf8(uid.stdout).unwrap().trim()
        ));
        let files = per_volume.join("files");
        fs::create_dir_all(&files).unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&files, fs::Permissions::from_mode(0o500)).unwrap();
        }
        let trace = f.path("trash-trace");
        let mut cmd = command(&f, "trash");
        cmd.env_remove("CPF_STORAGE_TRASH_BACKEND")
            .env("XDG_DATA_HOME", &home.0)
            .env("CPF_STORAGE_FSYNC_TRACE", &trace);
        let (out, report) = at_command(cmd, "archive.cleanup_planned", || {
            let txn = transactions(&f).remove(0);
            let plan: Value =
                serde_json::from_slice(&fs::read(txn.join("cleanup.json")).unwrap()).unwrap();
            for item in plan["items"].as_array().unwrap() {
                assert_eq!(item["reason"], "trash_unavailable");
                assert_eq!(item["cause"], "cross_filesystem");
            }
        });
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(report["problems"][0]["cleanup"]["quarantined"], 2);
        assert!(!fs::read_to_string(trace).unwrap().contains("trash-call"));

        // A mount below Trash, including a same-device bind mount, is unsafe.
        for bind in [false, true] {
            let name = if bind { "bind" } else { "tmpfs" };
            let f = fixture_at(volume.0.join(name));
            let files = f.path("data/Trash/files");
            fs::create_dir_all(&files).unwrap();
            let other = f.path("other-files");
            fs::create_dir(&other).unwrap();
            let _files_mount = if bind {
                assert!(
                    Command::new("mount")
                        .arg("--bind")
                        .arg(&other)
                        .arg(&files)
                        .status()
                        .unwrap()
                        .success()
                );
                Mount(files.clone())
            } else {
                Mount::tmpfs(&files)
            };
            let trace = f.path("trash-trace");
            let mut cmd = command(&f, "trash");
            cmd.env_remove("CPF_STORAGE_TRASH_BACKEND")
                .env("XDG_DATA_HOME", f.path("data"))
                .env("CPF_STORAGE_FSYNC_TRACE", &trace);
            let (out, report) = at_command(cmd, "archive.cleanup_planned", || {
                let txn = transactions(&f).remove(0);
                let plan: Value =
                    serde_json::from_slice(&fs::read(txn.join("cleanup.json")).unwrap()).unwrap();
                assert!(
                    plan["items"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|i| i["cause"] == "cross_filesystem")
                );
            });
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            assert_eq!(report["problems"][0]["cleanup"]["quarantined"], 2);
            assert!(!fs::read_to_string(trace).unwrap().contains("trash-call"));
        }

        // AR-6.02: late tmpfs AND same-device bind mounts, with kills
        // after the result and after each fallback. Keep this inside the
        // existing privileged entry point so every CI invocation runs it.
        for bind in [false, true] {
            for point in [
                None,
                Some("archive.trash_result"),
                Some("archive.trash_fallback#1"),
                Some("archive.trash_fallback#2"),
            ] {
                let name = format!(
                    "changed-{}-{}",
                    u8::from(bind),
                    point.unwrap_or("complete").replace(['.', '#'], "-")
                );
                let f = fixture_at(volume.0.join(name));
                let trace = f.path("trash-trace");
                let mut cmd = command(&f, "trash");
                cmd.env_remove("CPF_STORAGE_TRASH_BACKEND")
                    .env("XDG_DATA_HOME", f.path("data"))
                    .env("CPF_STORAGE_FSYNC_TRACE", &trace);
                if let Some(point) = point {
                    cmd.env("CPF_STORAGE_CRASH_AT", point);
                }
                let mut files_mount = None;
                let barriers: &[&str] = if point.is_none() {
                    &["archive.trash_marked", "archive.trash_result"]
                } else {
                    &["archive.trash_marked"]
                };
                let (out, report) = at_points(cmd, barriers, |barrier| {
                    if barrier == "archive.trash_marked" {
                        let files = f.path("data/Trash/files");
                        files_mount = Some(if bind {
                            let other = f.path("late-files");
                            fs::create_dir(&other).unwrap();
                            assert!(
                                Command::new("mount")
                                    .arg("--bind")
                                    .arg(other)
                                    .arg(&files)
                                    .status()
                                    .unwrap()
                                    .success()
                            );
                            Mount(files)
                        } else {
                            Mount::tmpfs(&files)
                        });
                    } else {
                        let saved = result(&f);
                        assert_eq!(saved["cause"], "cross_filesystem");
                        assert!(
                            saved["items"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .all(|i| i["outcome"] == "fallback"
                                    && i["reason"] == "trash_unavailable")
                        );
                        assert!(!f.path(".cpforge/quarantine").exists());
                    }
                });
                let report = if let Some(point) = point {
                    assert!(
                        String::from_utf8_lossy(&out.stderr)
                            .lines()
                            .any(|line| line == format!("CPF-CRASH-AT {point}")),
                        "{out:?}"
                    );
                    let saved = result(&f);
                    assert_eq!(saved["cause"], "cross_filesystem");
                    assert!(
                        saved["items"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .all(|i| i["outcome"] == "fallback"
                                && i["reason"] == "trash_unavailable")
                    );
                    if point == "archive.trash_result" {
                        assert!(!f.path(".cpforge/quarantine").exists());
                    }
                    // Restore availability: a durable fallback result must not
                    // call even a now-safe backend on replay.
                    drop(files_mount.take());
                    let mut cmd = f.command(&["archive", "--resume", "--apply", "--json"]);
                    cmd.env("XDG_DATA_HOME", f.path("data"))
                        .env("CPF_STORAGE_FSYNC_TRACE", &trace);
                    let out = super::super::recovery::execute(cmd);
                    assert_eq!(out.status.code(), Some(0), "{out:?}");
                    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
                    value["resumed"][0]["cleanup"].clone()
                } else {
                    assert_eq!(out.status.code(), Some(0), "{out:?}");
                    report["problems"][0]["cleanup"].clone()
                };
                assert_eq!(report["quarantined"], 2);
                assert_eq!(report["trashed"], 0);
                assert!(!fs::read_to_string(trace).unwrap().contains("trash-call"));
                let files = f
                    .path(".cpforge/quarantine")
                    .join(report["quarantine"].as_str().unwrap())
                    .join("files")
                    .join("1")
                    .join("problem");
                assert_eq!(
                    fs::read(files.join("main.cpp")).unwrap(),
                    b"int main() {}\n"
                );
                assert_eq!(
                    fs::read(files.join("problem.toml")).unwrap(),
                    BASE.as_bytes()
                );
                assert!(transactions(&f).is_empty());
                drop(files_mount);
            }
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires hdiutil and a disposable APFS disk image; CI runs it explicitly"]
fn real_macos_trash_uses_nsfilemanager_with_an_empty_path() {
    // AR-6.03: the image and its trash belong exclusively to this test.
    struct Image(PathBuf);
    impl Drop for Image {
        fn drop(&mut self) {
            // Spotlight or the trash daemon can keep the image busy briefly;
            // retry, then force. Teardown never fails the test.
            let detach = |force: bool| {
                let mut command = Command::new("/usr/bin/hdiutil");
                command.arg("detach");
                if force {
                    command.arg("-force");
                }
                command.arg(&self.0).status().is_ok_and(|s| s.success())
            };
            for _ in 0..20 {
                if detach(false) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            if !detach(true) {
                eprintln!("warning: could not detach {}", self.0.display());
            }
        }
    }
    let directory = Directory::new();
    let image = directory.0.join("trash.sparseimage");
    assert!(
        Command::new("/usr/bin/hdiutil")
            .args([
                "create",
                "-size",
                "128m",
                "-fs",
                "APFS",
                "-type",
                "SPARSE",
                "-volname",
                "cpf-trash"
            ])
            .arg(&image)
            .status()
            .unwrap()
            .success()
    );
    let mount = directory.0.join("volume");
    fs::create_dir(&mount).unwrap();
    assert!(
        Command::new("/usr/bin/hdiutil")
            .args(["attach", "-nobrowse", "-mountpoint"])
            .arg(&mount)
            .arg(&image)
            .status()
            .unwrap()
            .success()
    );
    let _image = Image(mount.clone());
    let f = fixture_at(mount.join("workspace"));
    let empty = directory.0.join("empty-path");
    fs::create_dir(&empty).unwrap();
    let mut cmd = command(&f, "trash");
    cmd.env_remove("CPF_STORAGE_TRASH_BACKEND")
        .env("PATH", &empty);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(f.path("problems/p/main.cpp"))
        .unwrap();
    let mut original = String::new();
    let mut name = std::ffi::OsString::new();
    let (out, report) = at_command(cmd, "archive.trash_marked", || {
        let bundle = bundle(&f);
        original = object_identity(&bundle);
        name = bundle.file_name().unwrap().to_owned();
        file.write_all(&[b'm'; 1024]).unwrap();
        file.flush().unwrap();
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(report["problems"][0]["cleanup"]["trashed"], 2);
    let uid = Command::new("/usr/bin/id").arg("-u").output().unwrap();
    assert!(uid.status.success());
    let path = mount
        .join(".Trashes")
        .join(String::from_utf8(uid.stdout).unwrap().trim())
        .join(name);
    assert_eq!(object_identity(&path), original);
    assert_eq!(
        fs::read(path.join("problem").join("main.cpp")).unwrap(),
        [b'm'; 1024]
    );
}

// Dependency probes use only disposable fixture data. Archive cleanup itself
// must never call this backend on Windows (archive §6.5 fallback rule).
#[cfg(windows)]
fn windows_bin() -> PathBuf {
    let volume = std::env::var_os("CPF_TRASH_WINDOWS_VOLUME")
        .expect("CPF_TRASH_WINDOWS_VOLUME must name the disposable NTFS volume");
    let sid = std::env::var("CPF_TRASH_WINDOWS_SID").expect("missing runner SID");
    assert!(
        sid.starts_with("S-1-")
            && sid
                .bytes()
                .all(|b| b == b'S' || b == b'-' || b.is_ascii_digit())
    );
    PathBuf::from(volume).join("$Recycle.Bin").join(sid)
}

#[cfg(windows)]
fn windows_dependency_probe(path: &Path, case: &str) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    let problem = path.join("problem");
    fs::create_dir_all(&problem).unwrap();
    let main = problem.join("main.cpp");
    fs::write(&main, b"before late write").unwrap();
    fs::write(problem.join("notes.md"), vec![b'n'; 2 * 1024 * 1024]).unwrap();
    let object = object_identity(path);
    let main_object = object_identity(&main);
    let notes_object = object_identity(&problem.join("notes.md"));
    let mut writer = fs::OpenOptions::new().write(true).open(&main).unwrap();
    writer.write_all(&[b'w'; 1024]).unwrap();
    writer.flush().unwrap();
    drop(writer);
    let held = (case == "sharing").then(|| {
        fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&main)
            .unwrap()
    });
    let bin = windows_bin();
    let before: std::collections::BTreeSet<_> = if bin.is_dir() {
        fs::read_dir(&bin)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect()
    } else {
        std::collections::BTreeSet::new()
    };
    let outcome = ::trash::delete(path);
    match ::trash::os_limited::list() {
        Ok(items) => println!(
            "shell enumeration matches for original name/parent: {:?}",
            items
                .iter()
                .filter(|item| item.name == path.file_name().unwrap()
                    && item.original_parent == path.parent().unwrap())
                .map(|item| &item.id)
                .collect::<Vec<_>>()
        ),
        Err(error) => println!("shell enumeration failed: {error}"),
    }
    // Shell enumeration alone is not proof of deletion, particularly for long
    // original paths. Find the actual $R directory by NTFS object identity.
    let mut recycled = None;
    if bin.exists() {
        for entry in fs::read_dir(&bin).unwrap() {
            let entry = entry.unwrap();
            println!("physical bin entry: {:?}", entry.path());
            if entry.file_name().to_string_lossy().starts_with("$R")
                && entry.file_type().unwrap().is_dir()
                && (object_identity(&entry.path()) == object || !before.contains(&entry.path()))
            {
                assert!(recycled.replace(entry.path()).is_none());
            }
        }
    }
    println!(
        "trash 5.2.9 probe: case={case}, source={path:?}, object={object}, return={outcome:?}"
    );
    let destination = if let Some(recycled) = recycled {
        assert!(!path.exists(), "recycling must move the source");
        assert_eq!(
            object_identity(&recycled),
            object,
            "backend copied the bundle"
        );
        println!("trash 5.2.9 probe: recycled at {recycled:?}");
        recycled
    } else if path.exists() {
        assert!(
            outcome.is_err(),
            "successful backend left its source in place"
        );
        assert_eq!(object_identity(path), object);
        println!("trash 5.2.9 probe: error with intact source");
        path.to_owned()
    } else {
        assert_ne!(case, "sharing", "sharing violation destroyed a bundle");
        assert!(
            outcome.is_ok(),
            "error removed a bundle without recycling it"
        );
        println!(
            "trash 5.2.9 probe: permanent deletion reported as success; cpf must use quarantine-only"
        );
        return false;
    };
    assert_eq!(
        object_identity(&destination.join("problem").join("main.cpp")),
        main_object
    );
    assert_eq!(
        object_identity(&destination.join("problem").join("notes.md")),
        notes_object
    );
    assert_eq!(
        fs::read(destination.join("problem").join("main.cpp")).unwrap(),
        [b'w'; 1024]
    );
    assert_eq!(
        fs::read(destination.join("problem").join("notes.md")).unwrap(),
        vec![b'n'; 2 * 1024 * 1024]
    );
    drop(held);
    destination != path
}

#[cfg(windows)]
#[test]
#[ignore = "requires the disposable NTFS volume provisioned by CI"]
fn initialise_windows_recycle_bin_on_a_disposable_volume() {
    // Run before creating the per-volume registry key. A successful shell
    // delete must initialise a real bin for the account that runs these tests.
    let volume = PathBuf::from(std::env::var_os("CPF_TRASH_WINDOWS_VOLUME").unwrap());
    let marker = Directory::new();
    let root = volume.join(marker.0.file_name().unwrap());
    fs::create_dir(&root).unwrap();
    let root = Directory(root);
    assert!(
        windows_dependency_probe(&root.0.join("initialise"), "ordinary"),
        "runner has no usable Recycle Bin on the disposable volume"
    );
    assert!(windows_bin().is_dir());
    println!(
        "Windows Recycle Bin initialised for runner SID: {:?}",
        windows_bin()
    );
}

#[cfg(windows)]
fn windows_quarantine_only(f: &Fixture, case: &str) {
    use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    f.write("cpforge.toml", "schema=1\n[archive]\ndiscard=['notes']\n");
    f.write("problems/p/notes.md", vec![b'n'; 2 * 1024 * 1024]);
    let trace = f.path("trash-trace");
    let mut cmd = command(f, "trash");
    cmd.env_remove("CPF_STORAGE_TRASH_BACKEND")
        .env("CPF_STORAGE_FSYNC_TRACE", &trace);
    let mut writer = None;
    let mut held = None;
    let mut main_object = String::new();
    let mut notes_object = String::new();
    let (out, report) = at_points(
        cmd,
        &[
            "archive.phase_retired",
            "archive.cleanup_planned",
            "archive.item_moved#3",
        ],
        |point| {
            let txn = transactions(f).remove(0);
            if point == "archive.phase_retired" {
                let retired = txn.join("retired");
                main_object = object_identity(&retired.join("main.cpp"));
                notes_object = object_identity(&retired.join("notes.md"));
                writer = Some(
                    fs::OpenOptions::new()
                        .write(true)
                        .open(retired.join("main.cpp"))
                        .unwrap(),
                );
            } else if point == "archive.cleanup_planned" {
                let planned: Value =
                    serde_json::from_slice(&fs::read(txn.join("cleanup.json")).unwrap()).unwrap();
                let items = planned["items"].as_array().unwrap();
                assert_eq!(items.len(), 3);
                for item in items {
                    assert_eq!(item["decision"], "quarantine");
                    assert_eq!(item["reason"], "trash_unavailable");
                    assert_eq!(item["cause"], "unsupported_platform");
                }
                let journal = super::retirement::journal(&txn);
                let bundle = txn.join("trash").join(format!(
                    "{}.{}",
                    journal["dir"].as_str().unwrap(),
                    journal["snapshot"].as_str().unwrap()
                ));
                if case == "long" {
                    assert!(bundle.as_os_str().encode_wide().count() > 260, "{bundle:?}");
                }
                assert!(!txn.join("trash-started").exists());
                assert!(!txn.join("trash-result.json").exists());
                assert!(!txn.join("trash").exists());
                assert!(!f.path(".cpforge/quarantine").exists());
                assert!(txn.join("retired").join("main.cpp").is_file());
            } else {
                // This write is after the quarantine rename, through the same
                // handle opened before it. The object's identity must survive.
                let mut file = writer.take().unwrap();
                file.write_all(&[b'w'; 1024]).unwrap();
                file.flush().unwrap();
                drop(file);
                if case == "sharing" {
                    // The quarantined object can remain open without DELETE
                    // sharing while the archive finishes; no shell may touch it.
                    let path = f
                        .path(".cpforge/quarantine")
                        .join(txn.file_name().unwrap())
                        .join("files")
                        .join("1")
                        .join("problem")
                        .join("main.cpp");
                    held = Some(
                        fs::OpenOptions::new()
                            .read(true)
                            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                            .open(path)
                            .unwrap(),
                    );
                }
            }
        },
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(!fs::read_to_string(&trace).unwrap().contains("trash-call"));
    let cleanup = &report["problems"][0]["cleanup"];
    assert_eq!(cleanup["state"], "complete");
    assert_eq!(cleanup["trashed"], 0);
    assert_eq!(cleanup["snapshot_only"], 0);
    assert_eq!(cleanup["quarantined"], 3);
    let quarantine = quarantined(f, &report);
    let files = quarantine.join("files").join("1").join("problem");
    assert_eq!(object_identity(&files.join("main.cpp")), main_object);
    assert_eq!(object_identity(&files.join("notes.md")), notes_object);
    assert_eq!(fs::read(files.join("main.cpp")).unwrap(), [b'w'; 1024]);
    assert_eq!(
        fs::read(files.join("notes.md")).unwrap(),
        vec![b'n'; 2 * 1024 * 1024]
    );
    let record: Value =
        serde_json::from_slice(&fs::read(quarantine.join("record.json")).unwrap()).unwrap();
    assert_eq!(record["items"].as_array().unwrap().len(), 3);
    for item in record["items"].as_array().unwrap() {
        assert_eq!(item["reason"], "trash_unavailable");
        assert_eq!(item["outcome"], "quarantined");
    }
    assert!(transactions(f).is_empty());
    drop(held);
}

#[cfg(windows)]
#[test]
fn windows_default_trash_is_quarantine_only_before_moves() {
    windows_quarantine_only(&Fixture::new(), "ordinary");
}

#[cfg(windows)]
#[test]
fn windows_old_trash_plans_and_markers_recover_without_backend_calls() {
    for point in ["archive.cleanup_planned", "archive.trash_marked"] {
        let f = Fixture::new();
        f.write("cpforge.toml", "schema=1\n[archive]\ndiscard=['notes']\n");
        f.write(
            "problems/p/notes.md",
            b"discarded bytes must survive recovery",
        );
        let object = object_identity(&f.path("problems/p/notes.md"));
        let trace = f.path("trash-trace");
        // The double creates exactly the records an older Windows backend
        // left, without ever invoking that backend on user data.
        let mut initial = command(&f, "trash");
        initial.env("CPF_STORAGE_FSYNC_TRACE", &trace);
        super::recovery::abort(initial, point);
        let txn = transactions(&f).remove(0);
        let destination = f.path(".cpforge/quarantine").join(txn.file_name().unwrap());
        let mut resume = f.command(&["archive", "--resume", "--apply", "--json"]);
        resume.env("CPF_STORAGE_FSYNC_TRACE", &trace);
        super::recovery::abort(resume, "archive.trash_result");
        let saved = result(&f);
        assert_eq!(saved["cause"], "unsupported_platform");
        let items = saved["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        assert!(
            items
                .iter()
                .all(|item| item["outcome"] == "fallback" && item["reason"] == "trash_unavailable")
        );
        assert!(!destination.exists(), "result must precede fallback moves");
        assert!(!fs::read_to_string(&trace).unwrap().contains("trash-call"));
        let staged = bundle(&f).join("problem").join("notes.md");
        assert_eq!(object_identity(&staged), object);
        let mut resume = f.command(&["archive", "--resume", "--apply", "--json"]);
        resume.env("CPF_STORAGE_FSYNC_TRACE", &trace);
        let out = super::recovery::execute(resume);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["resumed"][0]["cleanup"]["quarantined"], 3);
        assert_eq!(report["resumed"][0]["cleanup"]["trashed"], 0);
        assert!(!fs::read_to_string(&trace).unwrap().contains("trash-call"));
        let notes = destination
            .join("files")
            .join("1")
            .join("problem")
            .join("notes.md");
        assert_eq!(object_identity(&notes), object);
        assert_eq!(
            fs::read(notes).unwrap(),
            b"discarded bytes must survive recovery"
        );
        assert!(transactions(&f).is_empty());
    }
}

#[cfg(windows)]
#[test]
#[ignore = "requires the disposable NTFS volume and bin policies provisioned by CI"]
fn real_windows_trash_on_a_disposable_volume() {
    use std::os::windows::ffi::OsStrExt;
    let volume = PathBuf::from(std::env::var_os("CPF_TRASH_WINDOWS_VOLUME").unwrap());
    assert!(volume.is_absolute() && volume.is_dir());
    assert!(
        windows_bin().is_dir(),
        "initialise the runner's bin before setting policy"
    );
    let policy = std::env::var("CPF_TRASH_WINDOWS_POLICY").unwrap();
    assert!(matches!(policy.as_str(), "normal" | "disabled" | "small"));
    let marker = Directory::new();
    let root = volume.join(marker.0.file_name().unwrap());
    fs::create_dir(&root).unwrap();
    let root = Directory(root);
    let mut cases = 0;
    for case in ["ordinary", "long", "sharing"] {
        if policy != "normal" && case != "ordinary" {
            continue;
        }
        cases += 1;
        let mut parent = root.0.join(case);
        if case == "long" {
            // Keep CreateProcess's cwd below MAX_PATH, while the archive's
            // would-be bundle and the dependency probe both exceed it.
            for index in 0..5 {
                parent.push(format!("folder-{index:02}-abcdefghij"));
            }
        }
        fs::create_dir_all(&parent).unwrap();
        let f = fixture_at(parent.join("workspace"));
        assert!(f.workspace.0.as_os_str().encode_wide().count() < 260);
        windows_quarantine_only(&f, case);
        println!(
            "Windows policy {policy}, {case}: cpf quarantine-only; zero backend calls; identities and late-write bytes intact"
        );
        // Observe the pinned dependency separately, after proving cpf refused
        // it. Permanent deletion of these throwaway probes cannot pass as a
        // successful archive. Leave recycled probes for the job's bin listing.
        let probe = f
            .workspace
            .0
            .join("dependency-probe")
            .join("transaction-with-a-long-enough-name-for-the-shell")
            .join("trash")
            .join("bundle-with-a-long-enough-name-for-the-shell");
        if case == "long" {
            assert!(probe.as_os_str().encode_wide().count() > 260);
        }
        println!("Windows dependency observation: policy={policy}, case={case}");
        windows_dependency_probe(&probe, case);
    }
    assert_eq!(cases, if policy == "normal" { 3 } else { 1 });
    println!("Windows trash fixture completed: policy={policy}, cases={cases}");
}

#[test]
fn late_unavailability_results_and_each_fallback_replay_without_backend_calls() {
    // Portable counterpart to the late-files-mount cells of AR-6.02.
    for point in [
        "archive.trash_result",
        "archive.trash_fallback#1",
        "archive.trash_fallback#2",
    ] {
        let f = Fixture::new();
        let selector = f.path("selector");
        let trace = f.path("trash-trace");
        let mut cmd = command(&f, "trash");
        cmd.env("CPF_STORAGE_CRASH_FILE", &selector)
            .env("CPF_STORAGE_FSYNC_TRACE", &trace);
        let (out, _) = at_command(cmd, "archive.trash_marked", || {
            fs::rename(f.path("test-trash"), f.path("trash-away")).unwrap();
            fs::write(&selector, point).unwrap();
        });
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .any(|line| line == format!("CPF-CRASH-AT {point}")),
            "{out:?}"
        );
        let saved = result(&f);
        assert_eq!(saved["cause"], "home_trash_unusable");
        assert!(
            saved["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|i| i["outcome"] == "fallback" && i["reason"] == "trash_unavailable")
        );
        let txn = transactions(&f).remove(0);
        let destination = f.path(".cpforge/quarantine").join(txn.file_name().unwrap());
        if point == "archive.trash_result" {
            assert!(!destination.exists());
        }
        let mut cmd = f.command(&["archive", "--resume", "--apply", "--json"]);
        // A usable backend on recovery must still not be called once the
        // unavailable result exists. That result is the durable authority.
        fs::create_dir(f.path("test-trash")).unwrap();
        cmd.env("CPF_STORAGE_TRASH_BACKEND", "success")
            .env("CPF_STORAGE_TRASH_DIR", f.path("test-trash"))
            .env("CPF_STORAGE_FSYNC_TRACE", &trace);
        let out = super::recovery::execute(cmd);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["resumed"][0]["cleanup"]["quarantined"], 2);
        assert!(!fs::read_to_string(&trace).unwrap().contains("trash-call"));
        assert!(transactions(&f).is_empty());
        let files = destination.join("files").join("1").join("problem");
        assert_eq!(
            fs::read(files.join("main.cpp")).unwrap(),
            b"int main() {}\n"
        );
        assert_eq!(
            fs::read(files.join("problem.toml")).unwrap(),
            BASE.as_bytes()
        );
        let before = snapshot(&destination);
        super::recovery::resume(&f, 0);
        assert_eq!(snapshot(&destination), before);
    }
}

#[test]
fn initial_unavailability_is_durable_before_moves() {
    let f = Fixture::new();
    let mut cmd = command(&f, "trash");
    let trace = f.path("trash-trace");
    let counter = f.path("trash-count");
    cmd.env("CPF_STORAGE_FSYNC_TRACE", &trace)
        .env("CPF_STORAGE_TRASH_COUNT", &counter);
    fs::remove_dir(f.path("test-trash")).unwrap();
    let (out, report) = at_command(cmd, "archive.cleanup_planned", || {
        let txn = transactions(&f).remove(0);
        let planned: Value =
            serde_json::from_slice(&fs::read(txn.join("cleanup.json")).unwrap()).unwrap();
        let items = planned["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        for item in items {
            assert_eq!(item["decision"], "quarantine");
            assert_eq!(item["reason"], "trash_unavailable");
            assert_eq!(item["cause"], "home_trash_unusable");
        }
        assert_eq!(
            fs::read(txn.join("retired").join("main.cpp")).unwrap(),
            b"int main() {}\n"
        );
        assert_eq!(
            fs::read(txn.join("retired").join("problem.toml")).unwrap(),
            BASE.as_bytes()
        );
        assert!(!txn.join("trash-started").exists());
        assert!(!counter.exists());
        assert!(!f.path(".cpforge/quarantine").exists());
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(report["problems"][0]["cleanup"]["quarantined"], 2);
    assert_eq!(report["problems"][0]["cleanup"]["trashed"], 0);
    assert!(!counter.exists());
    assert_eq!(
        fs::read_to_string(trace)
            .unwrap()
            .lines()
            .filter(|l| l.contains("trash-call"))
            .count(),
        0
    );
    assert!(transactions(&f).is_empty());
}
