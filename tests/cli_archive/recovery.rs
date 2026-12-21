//! Process aborts use the storage harness and the real cpf on every supported OS.
use super::cleanup::{at_command, at_points};
use super::retirement::{command, transactions};
use super::*;
use std::io::Read;
use std::process::{Child, Stdio};

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub(super) fn execute(command: Command) -> Output {
    execute_bounded(command, std::time::Duration::from_secs(25))
}
pub(super) fn execute_bounded(mut command: Command, timeout: std::time::Duration) -> Output {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = Running(command.spawn().unwrap());
    let mut stdout = child.0.stdout.take().unwrap();
    let mut stderr = child.0.stderr.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).unwrap();
        bytes
    });
    let err = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stderr.read_to_end(&mut bytes).unwrap();
        bytes
    });
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(std::time::Instant::now() < deadline, "child did not finish");
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    Output {
        status,
        stdout: out.join().unwrap(),
        stderr: err.join().unwrap(),
    }
}
pub(super) fn abort(mut command: Command, point: &str) {
    command.env("CPF_STORAGE_CRASH_AT", point);
    let out = execute(command);
    assert!(!out.status.success(), "{point}: {out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .lines()
            .any(|line| line == format!("CPF-CRASH-AT {point}")),
        "{point}: {out:?}"
    );
}
fn resume_command(f: &Fixture) -> Command {
    let mut command = f.command(&["archive", "--resume", "--apply", "--json"]);
    command
        .env("CPF_STORAGE_TRASH_BACKEND", "success")
        .env("CPF_STORAGE_TRASH_DIR", f.path("test-trash"));
    command
}
pub(super) fn resume(f: &Fixture, expected: i32) -> Value {
    let out = execute(resume_command(f));
    assert_eq!(out.status.code(), Some(expected), "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}
pub(super) fn rule_r(f: &Fixture) {
    f.write(
        "problems/q/problem.toml",
        "schema=1\n[problem]\nid='local:q'\n",
    );
    let out = execute(f.command(&["tag", "q", "recovery"]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}
fn quarantine(f: &Fixture, txn: &Path) -> PathBuf {
    f.path(".cpforge/quarantine").join(txn.file_name().unwrap())
}
fn cleanup(report: &Value) -> &Value {
    &report["resumed"][0]["cleanup"]
}
fn assert_complete(f: &Fixture) {
    assert!(transactions(f).is_empty());
    let before = snapshot(&f.workspace.0);
    let report = resume(f, 0);
    assert!(report["resumed"].as_array().unwrap().is_empty());
    assert_eq!(snapshot(&f.workspace.0), before);
}

fn cleanup_item_and_finish_boundaries(modes: &[&str]) {
    // AR-5.04 and the non-close cells of AR-5.05. Three files make 1, 2,
    // and last distinct; each item gets a kill, including all delete stages.
    for &mode in modes {
        let mut points = vec![
            "archive.phase_retired".to_owned(),
            "archive.cleanup_planned".into(),
            "archive.sweep_planned#2".into(),
            "archive.swept".into(),
            "archive.finishing".into(),
        ];
        for i in 1..=3 {
            points.push(format!("archive.item_moved#{i}"));
            if mode == "delete" {
                for point in [
                    "archive.delete_moved",
                    "archive.before_unlink",
                    "archive.delete_pruned",
                ] {
                    points.push(format!("{point}#{i}"));
                }
            }
        }
        if mode == "trash" {
            points.extend(
                [
                    "archive.trash_marked",
                    "archive.trash_called",
                    "archive.trash_result",
                ]
                .map(str::to_owned),
            );
        }
        if mode == "quarantine" {
            points.push("archive.record_published".into());
        }
        // Exactly these records exist in the ordinary fixture's teardown.
        let teardown = if mode == "trash" { 8 } else { 6 };
        for i in 1..=teardown {
            points.push(format!("archive.teardown#{i}"));
        }
        for point in points {
            let f = Fixture::new();
            f.write("problems/p/notes.md", b"notes to preserve");
            let original = fs::read(f.path("problems/p/problem.toml")).unwrap();
            abort(command(&f, mode), &point);
            let txn = transactions(&f).first().cloned();
            rule_r(&f); // Never performs user cleanup; finishing is metadata-only.
            let report = resume(&f, 0);
            if let Some(item) = report["resumed"].as_array().unwrap().first() {
                let result = &item["cleanup"];
                assert_eq!(result["state"], "complete", "{mode} {point}: {report}");
                assert_eq!(
                    result["quarantined"].as_u64().unwrap()
                        + result["trashed"].as_u64().unwrap()
                        + result["deleted"].as_u64().unwrap()
                        + result["snapshot_only"].as_u64().unwrap(),
                    3
                );
            }
            if mode != "delete" {
                let base = if mode == "quarantine" {
                    quarantine(&f, txn.as_ref().unwrap())
                        .join("files")
                        .join("1")
                        .join("problem")
                } else {
                    fs::read_dir(f.path("test-trash"))
                        .unwrap()
                        .next()
                        .unwrap()
                        .unwrap()
                        .path()
                        .join("problem")
                };
                for (path, bytes) in [
                    ("main.cpp", b"int main() {}\n".as_slice()),
                    ("notes.md", b"notes to preserve".as_slice()),
                    ("problem.toml", original.as_slice()),
                ] {
                    assert_eq!(fs::read(base.join(path)).unwrap(), bytes, "{mode} {point}");
                }
            } else {
                assert!(!f.path(".cpforge/quarantine").exists());
                let snapshot_path = super::publication::published(&f).remove(0);
                assert_eq!(
                    fs::read(snapshot_path.join("problem").join("main.cpp")).unwrap(),
                    b"int main() {}\n"
                );
            }
            assert_complete(&f);
        }
    }
}

#[test]
fn every_cleanup_item_and_finish_boundary_recovers_without_losing_bytes_part_1_of_3() {
    cleanup_item_and_finish_boundaries(&["quarantine"]);
}

#[test]
fn every_cleanup_item_and_finish_boundary_recovers_without_losing_bytes_part_2_of_3() {
    cleanup_item_and_finish_boundaries(&["delete"]);
}

#[test]
fn every_cleanup_item_and_finish_boundary_recovers_without_losing_bytes_part_3_of_3() {
    cleanup_item_and_finish_boundaries(&["trash"]);
}

#[test]
fn sweeps_reconstruct_every_generation_after_kills_in_both_passes() {
    for point in [
        "archive.sweep_planned#2",
        "archive.item_moved#3",
        "archive.sweep_planned#3",
        "archive.item_moved#4",
        "archive.record_published",
    ] {
        let f = Fixture::new();
        let controls = Directory::new();
        let selector = controls.0.join("crash-selector");
        // Pausing after a move creates the next generation in the retired tree.
        let mut cmd = command(&f, "quarantine");
        cmd.env("CPF_STORAGE_CRASH_FILE", &selector);
        let points: &[&str] = if matches!(point, "archive.sweep_planned#2" | "archive.item_moved#3")
        {
            &["archive.item_moved#1"]
        } else {
            &["archive.item_moved#1", "archive.item_moved#3"]
        };
        let (out, _) = at_points(cmd, points, |barrier| {
            let txn = transactions(&f).remove(0);
            fs::write(
                txn.join("retired").join("main.cpp"),
                if barrier.ends_with("#1") {
                    b"second".as_slice()
                } else {
                    b"third".as_slice()
                },
            )
            .unwrap();
            fs::write(&selector, point).unwrap();
        });
        assert!(!out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .any(|line| line == format!("CPF-CRASH-AT {point}")),
            "{out:?}"
        );
        let txn = transactions(&f).remove(0);
        resume(&f, 0);
        let files = quarantine(&f, &txn).join("files");
        assert_eq!(
            fs::read(files.join("1").join("problem").join("main.cpp")).unwrap(),
            b"int main() {}\n"
        );
        assert_eq!(
            fs::read(files.join("2").join("problem").join("main.cpp")).unwrap(),
            b"second"
        );
        if !matches!(point, "archive.sweep_planned#2" | "archive.item_moved#3") {
            assert_eq!(
                fs::read(files.join("3").join("problem").join("main.cpp")).unwrap(),
                b"third"
            );
        }
        assert_complete(&f);
    }
}

#[test]
fn repeated_recovery_preserves_exact_unsettled_items_and_destinations() {
    for failure in ["vanished", "destination_taken", "unexpected_in_staging"] {
        let f = Fixture::new();
        abort(command(&f, "quarantine"), "archive.cleanup_planned");
        let txn = transactions(&f).remove(0);
        let saved = quarantine(&f, &txn)
            .join("files")
            .join("1")
            .join("problem")
            .join("main.cpp");
        match failure {
            "vanished" => fs::remove_file(txn.join("retired").join("main.cpp")).unwrap(),
            "destination_taken" => {
                fs::create_dir_all(saved.parent().unwrap()).unwrap();
                fs::write(&saved, b"destination owner").unwrap();
            }
            _ => {
                fs::create_dir_all(txn.join("delete")).unwrap();
                fs::write(txn.join("delete").join("extra.txt"), b"unchecked").unwrap();
            }
        }
        let first = resume(&f, 9);
        assert!(
            cleanup(&first)["unsettled"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["reason"] == failure),
            "{first}"
        );
        let before = snapshot(&txn);
        let second = resume(&f, 9);
        assert_eq!(cleanup(&first), cleanup(&second));
        assert_eq!(snapshot(&txn), before);
        if failure == "destination_taken" {
            assert_eq!(fs::read(&saved).unwrap(), b"destination owner");
        }
        if failure == "unexpected_in_staging" {
            assert_eq!(
                fs::read(txn.join("delete").join("extra.txt")).unwrap(),
                b"unchecked"
            );
        }
    }
}

#[test]
fn marked_trash_is_reconciled_and_a_durable_result_never_calls_again() {
    for backend in [
        "success",
        "all-error",
        "error",
        "partial",
        "partial-success",
    ] {
        for point in [
            "archive.trash_marked",
            "archive.trash_called",
            "archive.trash_result",
            if matches!(backend, "partial" | "partial-success") {
                "archive.trash_fallback#2"
            } else {
                "archive.trash_fallback#1"
            },
        ] {
            if point.contains("trash_fallback#") && matches!(backend, "success" | "all-error") {
                continue;
            }
            let f = Fixture::new();
            let mut cmd = command(&f, "trash");
            cmd.env("CPF_STORAGE_TRASH_BACKEND", backend);
            abort(cmd, point);
            let txn = transactions(&f).remove(0);
            let mut cmd = resume_command(&f);
            // Calling the backend after a result would move the bundle and lose
            // the required fallback paths; the marker also covers full retries.
            let trace = f.path("recovery-trace");
            cmd.env("CPF_STORAGE_FSYNC_TRACE", &trace);
            let out = execute(cmd);
            assert_eq!(out.status.code(), Some(0), "{backend} {point}: {out:?}");
            let report: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(cleanup(&report)["state"], "complete");
            // Without a durable result, §6.5 permits retrying a complete
            // bundle: an error backend left both objects in place.
            let retry = point == "archive.trash_marked"
                || (point == "archive.trash_called" && backend == "error");
            if !retry {
                assert!(
                    !fs::read_to_string(&trace)
                        .unwrap_or_default()
                        .contains("trash-call")
                );
            }
            if retry {
                assert!(fs::read_to_string(&trace).unwrap().contains("trash-call"));
            }
            let saved = quarantine(&f, &txn).join("files").join("1").join("problem");
            if backend == "error" && !retry {
                assert_eq!(
                    fs::read(saved.join("main.cpp")).unwrap(),
                    b"int main() {}\n"
                );
            }
            assert_complete(&f);
        }
    }
}

#[test]
fn snapshot_unavailable_never_moves_items_and_old_editor_path_survives() {
    for changed in [false, true] {
        let f = Fixture::new();
        abort(command(&f, "delete"), "archive.phase_retired");
        let txn = transactions(&f).remove(0);
        let before = snapshot(&txn.join("retired"));
        f.write("problems/p/main.cpp", b"editor save at old path");
        let manifest = super::publication::published(&f)
            .remove(0)
            .join("manifest.json");
        let saved = fs::read(&manifest).unwrap();
        let unavailable = f.archive.0.with_extension("unavailable");
        if changed {
            fs::write(&manifest, b"changed manifest").unwrap();
        } else {
            fs::rename(&f.archive.0, &unavailable).unwrap();
        }
        let first = resume(&f, 9);
        assert_eq!(
            cleanup(&first)["unsettled"][0]["reason"],
            "snapshot_unavailable"
        );
        assert_eq!(snapshot(&txn.join("retired")), before);
        if changed {
            fs::write(manifest, saved).unwrap();
        } else {
            fs::rename(unavailable, &f.archive.0).unwrap();
        }
        resume(&f, 0);
        assert_eq!(
            fs::read(f.path("problems/p/main.cpp")).unwrap(),
            b"editor save at old path"
        );
        assert_complete(&f);
    }
}

#[test]
fn held_owner_is_skipped_and_resume_plan_is_read_only() {
    let f = Fixture::new();
    let (out, _) = at_command(command(&f, "quarantine"), "archive.item_moved#1", || {
        let txn = transactions(&f).remove(0);
        // Windows excludes read sharing on a held lease. Inspect only content.
        let before = snapshot(&txn.join("retired"));
        let report = resume(&f, 0);
        assert!(report["resumed"].as_array().unwrap().is_empty());
        assert_eq!(snapshot(&txn.join("retired")), before);
    });
    assert_eq!(out.status.code(), Some(0));
    let f = Fixture::new();
    abort(command(&f, "quarantine"), "archive.cleanup_planned");
    let txn = transactions(&f).remove(0);
    let before = snapshot(&txn);
    let out = execute(f.command(&[
        "archive",
        "--resume",
        txn.file_name().unwrap().to_str().unwrap(),
        "--json",
    ]));
    assert_eq!(out.status.code(), Some(9), "{out:?}");
    assert_eq!(snapshot(&txn), before);
    resume(&f, 0);
    assert_complete(&f);
}

#[test]
fn captured_delete_files_are_checked_and_redirects_replay_at_every_boundary() {
    for replaced in [false, true] {
        for point in [
            "archive.redirect_recorded#2",
            "archive.redirected#2",
            "archive.delete_pruned#2",
        ] {
            let f = Fixture::new();
            fs::remove_file(f.path("problems/p/main.cpp")).unwrap();
            f.write("problems/p/src/main.cpp", b"nested source");
            let controls = Directory::new();
            let selector = controls.0.join("selector");
            let mut cmd = command(&f, "delete");
            cmd.env("CPF_STORAGE_CRASH_FILE", &selector);
            let (out, _) = at_command(cmd, "archive.delete_moved#2", || {
                let staging = transactions(&f)
                    .remove(0)
                    .join("delete")
                    .join("1")
                    .join("problem")
                    .join("src")
                    .join("main.cpp");
                if replaced {
                    fs::rename(&staging, f.path("saved-original")).unwrap();
                }
                fs::write(&staging, b"captured edit").unwrap();
                fs::write(&selector, point).unwrap();
            });
            assert!(!out.status.success(), "{point}: {out:?}");
            assert!(
                String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .any(|line| line == format!("CPF-CRASH-AT {point}")),
                "{out:?}"
            );
            let txn = transactions(&f).remove(0);
            let report = resume(&f, if replaced { 9 } else { 0 });
            let saved = quarantine(&f, &txn)
                .join("files")
                .join("redirect")
                .join("2")
                .join("problem")
                .join("src")
                .join("main.cpp");
            assert_eq!(fs::read(saved).unwrap(), b"captured edit");
            assert!(!txn.join("delete").exists());
            if replaced {
                assert_eq!(
                    cleanup(&report)["unsettled"],
                    serde_json::json!([{"path":"problem/src/main.cpp","reason":"replaced"}])
                );
                assert_eq!(cleanup(&resume(&f, 9)), cleanup(&report));
                assert_eq!(
                    fs::read(f.path("saved-original")).unwrap(),
                    b"nested source"
                );
            } else {
                assert_complete(&f);
            }
        }
    }
    // Crash immediately after capture, before any hash or redirect record.
    for replaced in [false, true] {
        let f = Fixture::new();
        abort(command(&f, "delete"), "archive.delete_moved#1");
        let txn = transactions(&f).remove(0);
        let staging = txn
            .join("delete")
            .join("1")
            .join("problem")
            .join("main.cpp");
        if replaced {
            fs::rename(&staging, f.path("saved-original")).unwrap();
        }
        fs::write(&staging, b"unvalidated replacement").unwrap();
        let report = resume(&f, if replaced { 9 } else { 0 });
        assert_eq!(
            fs::read(
                quarantine(&f, &txn)
                    .join("files")
                    .join("redirect")
                    .join("1")
                    .join("problem")
                    .join("main.cpp")
            )
            .unwrap(),
            b"unvalidated replacement"
        );
        if replaced {
            assert_eq!(cleanup(&report)["unsettled"][0]["reason"], "replaced");
            assert_eq!(cleanup(&resume(&f, 9)), cleanup(&report));
        } else {
            assert_complete(&f);
        }
    }
}

#[test]
fn final_unlink_refuses_a_replacement_generation() {
    let f = Fixture::new();
    let (out, report) = at_command(command(&f, "delete"), "archive.before_unlink#1", || {
        let staging = transactions(&f)
            .remove(0)
            .join("delete")
            .join("1")
            .join("problem")
            .join("main.cpp");
        fs::rename(&staging, f.path("saved-original")).unwrap();
        fs::write(staging, b"replacement after hash").unwrap();
    });
    assert_eq!(out.status.code(), Some(9), "{report}");
    let txn = transactions(&f).remove(0);
    let report = resume(&f, 9);
    assert_eq!(cleanup(&report)["unsettled"][0]["reason"], "replaced");
    assert_eq!(
        fs::read(
            quarantine(&f, &txn)
                .join("files")
                .join("redirect")
                .join("1")
                .join("problem")
                .join("main.cpp")
        )
        .unwrap(),
        b"replacement after hash"
    );
}

#[test]
fn record_recomputation_accepts_equal_bytes_and_preserves_a_mismatch() {
    for altered in [false, true] {
        let f = Fixture::new();
        abort(command(&f, "quarantine"), "archive.record_published");
        let txn = transactions(&f).remove(0);
        let record = quarantine(&f, &txn).join("record.json");
        if altered {
            let mut bytes = fs::read(&record).unwrap();
            bytes.push(b' ');
            fs::write(&record, bytes).unwrap();
        }
        let before = fs::read(&record).unwrap();
        let report = resume(&f, if altered { 9 } else { 0 });
        assert_eq!(fs::read(&record).unwrap(), before);
        if altered {
            assert_eq!(
                cleanup(&report)["unsettled"][0]["reason"],
                "record_mismatch"
            );
            assert_eq!(cleanup(&resume(&f, 9)), cleanup(&report));
            assert!(txn.join("journal.toml").is_file());
        } else {
            assert_complete(&f);
        }
    }
}

#[test]
fn ambiguous_trash_absence_is_durable_and_discarded_items_stay_unsettled() {
    for point in [
        "archive.trash_called",
        "archive.trash_result",
        "archive.trash_fallback#3",
    ] {
        let f = Fixture::new();
        f.write("cpforge.toml", "schema=1\n[archive]\ndiscard=['notes']\n");
        f.write("problems/p/notes.md", b"discarded but protected");
        let mut cmd = command(&f, "trash");
        cmd.env("CPF_STORAGE_TRASH_BACKEND", "partial")
            .env("CPF_STORAGE_TRASH_COUNT", "2");
        abort(cmd, point);
        let txn = transactions(&f).remove(0);
        let report = resume(&f, 9);
        assert_eq!(
            cleanup(&report)["unsettled"],
            serde_json::json!([{"path":"problem/notes.md","reason":"absent_after_trash"}])
        );
        assert_eq!(cleanup(&report)["snapshot_only"], 1);
        assert_eq!(cleanup(&report)["quarantined"], 1);
        assert_eq!(cleanup(&resume(&f, 9)), cleanup(&report));
        let trashed = fs::read_dir(f.path("test-trash"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(
            fs::read(trashed.join("problem").join("notes.md")).unwrap(),
            b"discarded but protected"
        );
        assert!(!txn.join("trash").exists());
    }
}

#[test]
fn recovery_takes_over_the_exact_lease_handle() {
    let f = Fixture::new();
    abort(command(&f, "quarantine"), "archive.cleanup_planned");
    let (out, report) = at_command(resume_command(&f), "archive.item_moved#1", || {
        let txn = transactions(&f).remove(0);
        let before = snapshot(&txn.join("retired"));
        let other = resume(&f, 0);
        assert!(other["resumed"].as_array().unwrap().is_empty());
        rule_r(&f);
        assert_eq!(snapshot(&txn.join("retired")), before);
    });
    assert_eq!(out.status.code(), Some(0), "{report}");
    assert_complete(&f);
}

#[test]
fn newer_malformed_and_duplicate_cleanup_records_preserve_all_content() {
    for record in [
        br#"{"schema":2}"#.as_slice(),
        br#"{"schema":1,"schema":1}"#.as_slice(),
        b"not JSON".as_slice(),
    ] {
        let f = Fixture::new();
        abort(command(&f, "delete"), "archive.cleanup_planned");
        let txn = transactions(&f).remove(0);
        fs::write(txn.join("cleanup.json"), record).unwrap();
        let before = snapshot(&txn);
        let report = resume(&f, 9);
        assert_eq!(cleanup(&report)["unsettled"][0]["reason"], "invalid_record");
        assert_eq!(snapshot(&txn), before);
        assert_eq!(cleanup(&resume(&f, 9)), cleanup(&report));
    }
}

#[test]
fn archive_apply_recovers_other_targets_and_named_resume_settles_the_new_transaction() {
    let f = Fixture::new();
    abort(command(&f, "quarantine"), "archive.cleanup_planned");
    let txn = transactions(&f).remove(0);
    // Archive inventory resolves a solution target; this fixture has no
    // default_language in either user.toml or cpforge.toml.
    f.write(
        "problems/q/problem.toml",
        BASE.replace("local:p", "local:q"),
    );
    f.write("problems/q/main.cpp", b"second problem");
    let mut cmd = f.command(&[
        "archive",
        "q",
        "--apply",
        "--cleanup",
        "quarantine",
        "--json",
    ]);
    cmd.arg("--to").arg(&f.archive.0);
    abort(cmd, "archive.cleanup_planned");
    // The second apply settled the first transaction before snapshot planning.
    assert!(!txn.exists());
    let txn = transactions(&f).remove(0);
    let out = execute(f.command(&[
        "archive",
        "--resume",
        txn.file_name().unwrap().to_str().unwrap(),
        "--apply",
        "--json",
    ]));
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["resumed"][0]["problem"], "local:q");
    assert_complete(&f);
}

#[cfg(target_os = "linux")]
#[test]
fn unavailable_trash_during_recovery_falls_back_without_calling_backend() {
    for point in [
        "archive.phase_retired",
        "archive.cleanup_planned",
        "archive.trash_marked",
    ] {
        let f = Fixture::new();
        abort(command(&f, "trash"), point);
        let txn = transactions(&f).remove(0);
        let unusable = f.path("blocked-data-home");
        fs::write(&unusable, b"not a directory").unwrap();
        let trace = f.path("trash-trace");
        let mut cmd = resume_command(&f);
        cmd.env_remove("CPF_STORAGE_TRASH_BACKEND")
            .env("XDG_DATA_HOME", &unusable)
            .env("CPF_STORAGE_FSYNC_TRACE", &trace);
        let out = execute(cmd);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(cleanup(&report)["quarantined"], 2);
        assert!(
            !fs::read_to_string(trace)
                .unwrap_or_default()
                .contains("trash-call")
        );
        assert_eq!(
            fs::read(
                quarantine(&f, &txn)
                    .join("files")
                    .join("1")
                    .join("problem")
                    .join("main.cpp")
            )
            .unwrap(),
            b"int main() {}\n"
        );
        assert_complete(&f);
    }
}

#[test]
fn delete_selectors_use_the_logical_item_index_after_a_quarantine() {
    for point in [
        "archive.delete_moved#2",
        "archive.before_unlink#2",
        "archive.delete_pruned#2",
    ] {
        let f = Fixture::new();
        let mut cmd = command(&f, "delete");
        cmd.env("CPF_STORAGE_CRASH_AT", point);
        let (out, _) = at_command(cmd, "archive.phase_retired", || {
            let txn = transactions(&f).remove(0);
            fs::write(
                txn.join("retired").join("main.cpp"),
                b"divergent first item",
            )
            .unwrap();
        });
        assert!(!out.status.success(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .any(|line| line == format!("CPF-CRASH-AT {point}")),
            "{out:?}"
        );
        let txn = transactions(&f).remove(0);
        resume(&f, 0);
        assert_eq!(
            fs::read(
                quarantine(&f, &txn)
                    .join("files")
                    .join("1")
                    .join("problem")
                    .join("main.cpp")
            )
            .unwrap(),
            b"divergent first item"
        );
        assert_complete(&f);
    }
}

#[test]
fn replaced_trash_captures_are_quarantined_durably_without_backend_calls() {
    // Both the validation/rename race and post-capture replacement are covered.
    for before_capture in [true, false] {
        for point in [
            "archive.redirect_recorded#1",
            "archive.redirected#1",
            "archive.trash_result",
        ] {
            let f = Fixture::new();
            let selector = f.path("selector");
            let mut cmd = command(&f, "trash");
            cmd.env("CPF_STORAGE_CRASH_FILE", &selector);
            let barrier = if before_capture {
                "archive.before_delete_move#1"
            } else {
                "archive.trash_marked"
            };
            let (out, _) = at_command(cmd, barrier, || {
                let txn = transactions(&f).remove(0);
                let file = if before_capture {
                    txn.join("retired").join("main.cpp")
                } else {
                    fs::read_dir(txn.join("trash"))
                        .unwrap()
                        .next()
                        .unwrap()
                        .unwrap()
                        .path()
                        .join("problem")
                        .join("main.cpp")
                };
                fs::rename(&file, f.path("saved-original")).unwrap();
                fs::write(file, b"unchecked captured content").unwrap();
                fs::write(&selector, point).unwrap();
            });
            assert!(
                String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .any(|line| line == format!("CPF-CRASH-AT {point}")),
                "{out:?}"
            );
            let txn = transactions(&f).remove(0);
            let report = resume(&f, 9);
            assert_eq!(
                fs::read(
                    quarantine(&f, &txn)
                        .join("files")
                        .join("redirect")
                        .join("1")
                        .join("problem")
                        .join("main.cpp")
                )
                .unwrap(),
                b"unchecked captured content"
            );
            assert_eq!(
                fs::read(f.path("saved-original")).unwrap(),
                b"int main() {}\n"
            );
            assert_eq!(fs::read_dir(f.path("test-trash")).unwrap().count(), 0);
            assert!(
                cleanup(&report)["unsettled"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|i| i["path"] == "problem/main.cpp" && i["reason"] == "replaced")
            );
            let first = snapshot(&quarantine(&f, &txn));
            resume(&f, 9);
            assert_eq!(snapshot(&quarantine(&f, &txn)), first);
        }
    }
}

#[test]
fn late_writes_to_the_captured_inode_remain_in_trash_after_recovery() {
    for before_capture in [true, false] {
        for point in [
            "archive.trash_marked",
            "archive.trash_called",
            "archive.trash_result",
        ] {
            // For the marker cell, mutate before capture: that point aborts
            // before its own barrier. Other cells mutate after the marker.
            if !before_capture && point == "archive.trash_marked" {
                continue;
            }
            let f = Fixture::new();
            let selector = f.path("selector");
            let mut cmd = command(&f, "trash");
            cmd.env("CPF_STORAGE_CRASH_FILE", &selector);
            let barrier = if before_capture {
                "archive.before_delete_move#1"
            } else {
                "archive.trash_marked"
            };
            let (out, _) = at_command(cmd, barrier, || {
                let txn = transactions(&f).remove(0);
                let file = if before_capture {
                    txn.join("retired").join("main.cpp")
                } else {
                    fs::read_dir(txn.join("trash"))
                        .unwrap()
                        .next()
                        .unwrap()
                        .unwrap()
                        .path()
                        .join("problem")
                        .join("main.cpp")
                };
                fs::write(file, b"late write to original inode").unwrap();
                fs::write(&selector, point).unwrap();
            });
            assert!(
                String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .any(|line| line == format!("CPF-CRASH-AT {point}")),
                "{out:?}"
            );
            let report = resume(&f, 0);
            // With only the marker after a completed call, recovery cannot
            // distinguish delivery from outside removal of the whole bundle.
            let ambiguous = point == "archive.trash_called";
            assert_eq!(cleanup(&report)["trashed"], if ambiguous { 0 } else { 2 });
            assert_eq!(
                cleanup(&report)["snapshot_only"],
                if ambiguous { 2 } else { 0 }
            );
            assert_eq!(cleanup(&report)["quarantined"], 0);
            let bundle = fs::read_dir(f.path("test-trash"))
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            assert_eq!(
                fs::read(bundle.join("problem").join("main.cpp")).unwrap(),
                b"late write to original inode"
            );
            assert_complete(&f);
        }
    }
}
