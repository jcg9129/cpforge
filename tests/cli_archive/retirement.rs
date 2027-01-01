//! Retirement through the real binary, with process-abort recovery at each boundary.
use super::publication::{output, published};
use super::*;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

pub(super) fn command(f: &Fixture, cleanup: &str) -> Command {
    let mut command = f.command(&["archive", "p", "--apply", "--cleanup", cleanup, "--json"]);
    command.arg("--to").arg(&f.archive.0);
    if cleanup == "trash" {
        let trash = f.path("test-trash");
        fs::create_dir_all(&trash).unwrap();
        command
            .env("CPF_STORAGE_TRASH_BACKEND", "success")
            .env("CPF_STORAGE_TRASH_DIR", trash);
    }
    command
}
pub(super) fn transactions(f: &Fixture) -> Vec<PathBuf> {
    let parent = f.path(".cpforge/archive");
    let mut entries: Vec<_> = fs::read_dir(parent)
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    entries
}
#[cfg(feature = "storage-test-hooks")]
pub(super) fn journal(path: &Path) -> toml_edit::DocumentMut {
    fs::read_to_string(path.join("journal.toml"))
        .unwrap()
        .parse()
        .unwrap()
}
fn selected(f: &Fixture) {
    f.write(
        ".cpforge/state.toml",
        "schema=1\ncurrent_problem='local:p'\n",
    );
}
pub(super) fn sides(f: &Fixture) {
    fs::create_dir_all(f.path(".cpforge/fetch/p")).unwrap();
    const VERSION: &str = "v-20261123T101500000Z-01234567";
    f.write(
        &format!(".cpforge/submit/p/{VERSION}/files/main.cpp"),
        b"submission bytes",
    );
    let digest = sha(b"submission bytes");
    f.write(&format!(".cpforge/submit/p/{VERSION}/manifest.toml"), format!(
        "schema=1\nid='{VERSION}'\nproblem='local:p'\ncreated_at='2026-11-23T10:15:00.000Z'\nmode='source_copy'\ntested=false\nlanguage='cpp'\nprimary='main.cpp'\n[[input]]\npath='main.cpp'\nsha256='{digest}'\nbytes=16\n[[file]]\npath='main.cpp'\nsha256='{digest}'\nbytes=16\n"));
    f.write(
        ".cpforge/submit/p/current",
        format!("schema=1\nversion='{VERSION}'\n"),
    );
    let fact = cpforge::storage::facts::FactRecord {
        epoch: cpforge::storage::job::Epoch::parse("0123456789abcdef0123456789abcdef").unwrap(),
        n: 1,
        job: cpforge::storage::job::JobId::parse(TXN).unwrap(),
        finished_at: "2026-11-23T10:15:00.000Z".into(),
        verdict: cpforge::report::JobVerdict::Passed,
        source: [0; 32],
        tests: [0; 32],
        judge: None,
        capture_check: cpforge::jobs::CaptureCheck::Checked,
    };
    f.write(".cpforge/facts/p/solution.toml", fact.encode());
}
#[cfg(feature = "storage-test-hooks")]
fn recover(f: &Fixture) -> Output {
    // Recovery precedes resolution of this different, active problem.
    f.write(
        "problems/q/problem.toml",
        "schema=1\n[problem]\nid='local:q'\n",
    );
    let out = f.command(&["tag", "q", "recovered"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    out
}
#[cfg(feature = "storage-test-hooks")]
fn assert_retired(f: &Fixture, transaction: &Path) {
    assert!(!f.path("problems/p").exists());
    assert_eq!(journal(transaction)["phase"].as_str(), Some("retired"));
    assert_eq!(
        fs::read(transaction.join("retired").join("main.cpp")).unwrap(),
        b"int main() {}\n"
    );
    assert_eq!(
        fs::read(
            transaction
                .join("submit")
                .join("v-20261123T101500000Z-01234567")
                .join("files")
                .join("main.cpp")
        )
        .unwrap(),
        b"submission bytes"
    );
    assert!(transaction.join("fetch").is_dir());
    assert!(!transaction.join("facts").exists());
    for tree in ["fetch", "submit", "facts"] {
        assert!(!f.path(&format!(".cpforge/{tree}/p")).exists());
    }
    let state: toml_edit::DocumentMut = fs::read_to_string(f.path(".cpforge/state.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert!(state.get("current_problem").is_none());
}

#[test]
fn all_cleanup_modes_finish_and_release_their_transaction() {
    #[cfg(feature = "storage-test-hooks")]
    let modes = ["quarantine", "delete", "trash"];
    #[cfg(not(feature = "storage-test-hooks"))]
    let modes = ["quarantine", "delete"];
    for cleanup in modes {
        let f = Fixture::new();
        sides(&f);
        selected(&f);
        let (_, report) = output(command(&f, cleanup), 0);
        let outcome = &report["problems"][0];
        assert_eq!(outcome["retirement"], "retired");
        assert_eq!(outcome["selection_cleared"], true);
        assert_eq!(outcome["cleanup"]["state"], "complete");
        assert!(!f.path("problems/p").exists());
        assert_eq!(published(&f).len(), 1);
        assert!(transactions(&f).is_empty());
        // Unchanged source metadata follows the selected mode even though
        // archived_at makes its snapshot payload larger. Side records delete.
        assert_eq!(
            outcome["cleanup"]["trashed"],
            if cleanup == "trash" { 2 } else { 0 }
        );
        assert_eq!(
            outcome["cleanup"]["quarantined"],
            if cleanup == "quarantine" { 2 } else { 0 }
        );
        assert_eq!(
            outcome["cleanup"]["deleted"],
            if cleanup == "delete" { 5 } else { 3 }
        );
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn omitted_cleanup_uses_trash() {
    let f = Fixture::new();
    assert_eq!(f.plan(&[])["problems"][0]["cleanup"], "trash");
    let expected_bytes = fs::read(f.path("problems/p/problem.toml")).unwrap().len()
        + fs::read(f.path("problems/p/main.cpp")).unwrap().len();
    let trash = f.path("test-trash");
    fs::create_dir(&trash).unwrap();
    let mut command = f.command(&["archive", "p", "--apply", "--json"]);
    command
        .arg("--to")
        .arg(&f.archive.0)
        .env("CPF_STORAGE_TRASH_BACKEND", "success")
        .env("CPF_STORAGE_TRASH_DIR", &trash);
    let (_, report) = output(command, 0);
    let cleanup = &report["problems"][0]["cleanup"];
    assert_eq!(cleanup["state"], "complete");
    assert_eq!(cleanup["trashed"], 2);
    let bundles: Vec<_> = fs::read_dir(&trash)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(bundles.len(), 1);
    let payload = bundles[0].join("problem");
    let metadata = fs::read(payload.join("problem.toml")).unwrap();
    let source = fs::read(payload.join("main.cpp")).unwrap();
    assert_eq!(metadata, BASE.as_bytes());
    assert_eq!(source, b"int main() {}\n");
    assert_eq!(metadata.len() + source.len(), expected_bytes);
    assert_eq!(cleanup["quarantined"], 0);
    assert!(!f.path(".cpforge/quarantine").exists());
    assert!(!f.path("problems/p").exists());
    assert!(transactions(&f).is_empty());
    assert_eq!(published(&f).len(), 1);
}

#[test]
fn reused_snapshot_can_retire_after_the_root_lock_is_released() {
    let f = Fixture::new();
    sides(&f);
    selected(&f);
    output(command(&f, "keep"), 0);
    let sid = published(&f)[0].file_name().unwrap().to_owned();
    let mut command = command(&f, "quarantine");
    command.args(["--on-existing", "reuse-identical"]);
    let (_, report) = output(command, 0);
    assert_eq!(report["problems"][0]["reused"], true);
    assert_eq!(report["problems"][0]["retirement"], "retired");
    assert_eq!(published(&f).len(), 1);
    assert_eq!(
        report["problems"][0]["snapshot"]["id"],
        sid.to_str().unwrap()
    );
    assert!(transactions(&f).is_empty());
    assert!(!f.path("problems/p").exists());
}

#[test]
fn selection_is_cleared_only_for_the_retired_identity_and_invalid_state_is_reported() {
    for state in [
        "schema=1\ncurrent_problem='local:p'\n",
        "schema=1\ncurrent_problem='local:q'\n",
        "bad [",
        "schema=99\n",
    ] {
        let f = Fixture::new();
        f.write(".cpforge/state.toml", state);
        let (out, report) = output(command(&f, "quarantine"), 0);
        let clears = state.contains("local:p");
        assert_eq!(report["problems"][0]["selection_cleared"], clears);
        if !clears {
            assert_eq!(
                fs::read(f.path(".cpforge/state.toml")).unwrap(),
                state.as_bytes()
            );
        }
        if !state.starts_with("schema=1\n") {
            assert!(String::from_utf8_lossy(&out.stderr).contains("selection_unknown"));
        }
    }
}

#[test]
fn malformed_contest_counts_as_active_membership() {
    let f = Fixture::new();
    f.write("contests/c/contest.toml", "bad [");
    selected(&f);
    let before = snapshot(&f.workspace.0);
    let (_, report) = output(command(&f, "quarantine"), 9);
    assert_eq!(report["problems"][0]["reason"], "member_of_active_contest");
    assert_eq!(snapshot(&f.workspace.0), before);
    assert!(transactions(&f).is_empty());
}

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub(super) fn wait(child: &mut Child) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        assert!(Instant::now() < deadline, "child did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
}

// Independent process, also usable on Windows where job execution is unsupported.
#[test]
fn lease_child() {
    let Some(path) = std::env::var_os("CPF_ARCHIVE_LEASE_CHILD") else {
        return;
    };
    let path = PathBuf::from(path);
    let _owner = cpforge::storage::job::JobLease::create_and_lock(&path).unwrap();
    fs::write(path.join("ready"), b"").unwrap();
    let deadline = Instant::now() + Duration::from_secs(25);
    while !path.join("release").exists() {
        assert!(Instant::now() < deadline, "lease child not released");
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn held_job(f: &Fixture) -> (Running, PathBuf) {
    let path = f.path(&format!(".cpforge/runs/{TXN}"));
    fs::create_dir_all(&path).unwrap();
    f.write(
        &format!(".cpforge/runs/{TXN}/job.toml"),
        "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nn='1'\n",
    );
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "retirement::lease_child", "--nocapture"])
        .env("CPF_ARCHIVE_LEASE_CHILD", &path)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    let child = Running(command.spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !path.join("ready").exists() {
        assert!(Instant::now() < deadline, "lease child not ready");
        std::thread::sleep(Duration::from_millis(5));
    }
    (child, path)
}

#[test]
fn independent_job_lease_blocks_every_cleanup_mode() {
    let f = Fixture::new();
    let (mut child, path) = held_job(&f);
    for mode in ["keep", "trash", "quarantine", "delete"] {
        for apply in [false, true] {
            let mut command = command(&f, mode);
            if !apply {
                command = f.command(&["archive", "p", "--cleanup", mode, "--json"]);
                command.arg("--to").arg(&f.archive.0);
            }
            let out = command.output().unwrap();
            assert_eq!(out.status.code(), Some(8), "{out:?}");
            assert!(f.path("problems/p").is_dir());
            assert!(published(&f).is_empty());
            assert!(transactions(&f).is_empty());
            assert!(String::from_utf8_lossy(&out.stdout).contains("lease_held"));
        }
    }
    fs::write(path.join("release"), b"").unwrap();
    assert!(wait(&mut child.0).success());
}

#[test]
fn unprobeable_job_lease_blocks_archive() {
    let f = Fixture::new();
    let path = f.path(&format!(".cpforge/runs/{TXN}/lease"));
    fs::create_dir_all(&path).unwrap();
    for mode in ["keep", "trash", "quarantine", "delete"] {
        let out = f.unchanged(command(&f, mode), 8);
        assert!(String::from_utf8_lossy(&out.stdout).contains("lease_held"));
    }
}

#[cfg(unix)]
#[test]
fn unreadable_job_lease_is_never_evidence_of_inactivity() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid only reads the effective uid. Root bypasses mode bits.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let f = Fixture::new();
    let path = format!(".cpforge/runs/{TXN}/lease");
    f.write(&path, b"");
    let original = fs::metadata(f.path(&path)).unwrap().permissions();
    fs::set_permissions(f.path(&path), fs::Permissions::from_mode(0o000)).unwrap();
    let out = command(&f, "keep").output().unwrap();
    fs::set_permissions(f.path(&path), original).unwrap();
    assert_eq!(out.status.code(), Some(8), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("lease_held"));
    assert!(published(&f).is_empty());
}

#[cfg(windows)]
#[test]
fn deny_read_acl_on_job_lease_refuses_archive() {
    let f = Fixture::new();
    let path = format!(".cpforge/runs/{TXN}/lease");
    f.write(&path, b"");
    let path = f.path(&path);
    let deny = Command::new("icacls")
        .arg(&path)
        .args(["/deny", "*S-1-1-0:(R)"])
        .output()
        .unwrap();
    assert!(deny.status.success(), "{deny:?}");
    let out = command(&f, "keep").output().unwrap();
    let restore = Command::new("icacls")
        .arg(&path)
        .args(["/remove:d", "*S-1-1-0"])
        .output()
        .unwrap();
    assert!(restore.status.success(), "{restore:?}");
    assert_eq!(out.status.code(), Some(8), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("lease_held"));
    assert!(published(&f).is_empty());
}

#[cfg(windows)]
#[test]
fn a_pre_retirement_writer_refuses_retirement_without_changing_the_source() {
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    for cleanup in ["trash", "quarantine", "delete"] {
        let f = Fixture::new();
        selected(&f);
        let mut writer = fs::OpenOptions::new()
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(f.path("problems/p/main.cpp"))
            .unwrap();
        let before = snapshot(&f.path("problems/p"));
        let state = fs::read(f.path(".cpforge/state.toml")).unwrap();
        let (_, report) = output(command(&f, cleanup), 9);
        assert_eq!(report["problems"][0]["retirement"], "snapshot_only");
        assert_eq!(report["problems"][0]["reason"], "retire_failed");
        assert_eq!(report["problems"][0]["cleanup"], Value::Null);
        assert_eq!(report["problems"][0]["selection_cleared"], false);
        assert_eq!(snapshot(&f.path("problems/p")), before);
        assert_eq!(fs::read(f.path(".cpforge/state.toml")).unwrap(), state);
        assert!(transactions(&f).is_empty());
        assert_eq!(published(&f).len(), 1);
        writer.write_all(b"still writable").unwrap();
        writer.flush().unwrap();
        assert_eq!(
            fs::read(f.path("problems/p/main.cpp")).unwrap(),
            b"still writable"
        );
        assert!(!f.path(".cpforge/quarantine").exists());
        assert!(
            !f.path("test-trash").exists()
                || fs::read_dir(f.path("test-trash")).unwrap().count() == 0
        );
    }
}

#[cfg(windows)]
#[test]
fn busy_child() {
    let Some(controls) = std::env::var_os("CPF_ARCHIVE_BUSY_CHILD") else {
        return;
    };
    let controls = PathBuf::from(controls);
    fs::write(controls.join("ready"), b"").unwrap();
    let deadline = Instant::now() + Duration::from_secs(25);
    while !controls.join("release").exists() {
        assert!(Instant::now() < deadline, "busy child not released");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(windows)]
#[test]
fn windows_busy_problem_is_snapshot_only_and_still_selected() {
    let f = Fixture::new();
    selected(&f);
    let controls = Directory::new();
    let mut child = Running(
        Command::new(std::env::current_exe().unwrap())
            .current_dir(f.path("problems/p"))
            .args(["--exact", "retirement::busy_child", "--nocapture"])
            .env("CPF_ARCHIVE_BUSY_CHILD", &controls.0)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !controls.path("ready").exists() {
        assert!(Instant::now() < deadline, "busy child not ready");
        std::thread::sleep(Duration::from_millis(5));
    }
    let before = snapshot(&f.path("problems/p"));
    let state = fs::read(f.path(".cpforge/state.toml")).unwrap();
    let (_, report) = output(command(&f, "quarantine"), 9);
    assert_eq!(report["problems"][0]["retirement"], "snapshot_only");
    assert_eq!(report["problems"][0]["reason"], "retire_failed");
    assert_eq!(snapshot(&f.path("problems/p")), before);
    assert_eq!(fs::read(f.path(".cpforge/state.toml")).unwrap(), state);
    assert!(transactions(&f).is_empty());
    fs::write(controls.path("release"), b"").unwrap();
    assert!(wait(&mut child.0).success());
}

#[cfg(feature = "storage-test-hooks")]
mod hooks {
    use super::*;
    use std::io::{BufRead, BufReader, Read};
    use std::sync::mpsc;

    fn crash(f: &Fixture, point: &str) {
        let out = command(f, "quarantine")
            .env("CPF_STORAGE_CRASH_AT", point)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .any(|line| line == format!("CPF-CRASH-AT {point}")),
            "{out:?}"
        );
        assert_eq!(published(f).len(), 1);
    }
    fn at_publication(f: &Fixture, change: impl FnOnce()) -> (Output, Value) {
        let controls = Directory::new();
        let point = "archive.published";
        let mut command = command(f, "quarantine");
        command
            .env("CPF_STORAGE_PAUSE_AT", point)
            .env("CPF_STORAGE_BARRIER_DIR", &controls.0)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = Running(command.spawn().unwrap());
        let stdout = child.0.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            tx.send(line).unwrap();
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes).unwrap();
            bytes
        });
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(15)).unwrap().trim(),
            "CPF-PAUSED archive.published"
        );
        change();
        fs::write(controls.0.join(format!("{point}.release")), b"").unwrap();
        let status = wait(&mut child.0);
        let stdout = reader.join().unwrap();
        let mut stderr = Vec::new();
        child
            .0
            .stderr
            .take()
            .unwrap()
            .read_to_end(&mut stderr)
            .unwrap();
        let value = serde_json::from_slice(&stdout).unwrap();
        (
            Output {
                status,
                stdout,
                stderr,
            },
            value,
        )
    }

    #[test]
    fn retirement_recovery_ignores_a_broken_layout_record() {
        for layout in ["flat", "site"] {
            for point in ["archive.journal_published", "archive.retired"] {
                let f = Fixture::with_layout("p", "local:p", layout);
                sides(&f);
                selected(&f);
                #[cfg(unix)]
                {
                    f.write(
                        "cpforge.toml",
                        "schema=1\n[workspace]\nactive='editor/active'\n",
                    );
                    let out = f.command(&["switch", "p"]).output().unwrap();
                    assert!(out.status.success(), "{out:?}");
                }
                let target = f.path("problems/p");
                crash(&f, point);
                f.write(".cpforge/layout.toml", "schema=2\n");
                let out = f.command(&["init"]).output().unwrap();
                assert!(out.status.success(), "{out:?}");
                assert!(
                    !String::from_utf8_lossy(&out.stderr).contains("recovery incomplete"),
                    "{out:?}"
                );
                if point == "archive.retired" {
                    #[cfg(unix)]
                    assert!(fs::symlink_metadata(f.path("editor/active")).is_err());
                    let transaction = &transactions(&f)[0];
                    assert!(!target.exists());
                    assert_eq!(journal(transaction)["phase"].as_str(), Some("retired"));
                    assert_eq!(
                        fs::read(transaction.join("retired").join("main.cpp")).unwrap(),
                        b"int main() {}\n"
                    );
                } else {
                    assert!(target.join("problem.toml").exists());
                    assert!(transactions(&f).is_empty());
                }
            }
        }
    }

    #[test]
    fn every_retirement_crash_boundary_recovers_on_tag() {
        for (point, committed) in [
            ("archive.txn_created", false),
            ("archive.plan_published", false),
            ("archive.journal_published", false),
            ("archive.retired", true),
            ("archive.side_retired#1", true),
            ("archive.side_retired#2", true),
            ("archive.side_retired#3", true),
            ("archive.selection_cleared", true),
            ("archive.facts_removed", true),
            ("archive.phase_retired", true),
        ] {
            let f = Fixture::new();
            sides(&f);
            selected(&f);
            let before = snapshot(&f.path("problems/p"));
            let state = fs::read(f.path(".cpforge/state.toml")).unwrap();
            let fact = fs::read(f.path(".cpforge/facts/p/solution.toml")).unwrap();
            crash(&f, point);
            recover(&f);
            if committed {
                assert_retired(&f, &transactions(&f)[0]);
            } else {
                assert!(transactions(&f).is_empty(), "{point}");
                assert_eq!(snapshot(&f.path("problems/p")), before);
                assert_eq!(fs::read(f.path(".cpforge/state.toml")).unwrap(), state);
                assert_eq!(
                    fs::read(f.path(".cpforge/facts/p/solution.toml")).unwrap(),
                    fact
                );
                assert_eq!(
                    fs::read(
                        f.path(".cpforge/submit/p/v-20261123T101500000Z-01234567/files/main.cpp")
                    )
                    .unwrap(),
                    b"submission bytes"
                );
            }
        }
    }

    #[test]
    fn replacement_after_commit_is_untouched_and_before_commit_is_source_missing() {
        for point in ["archive.retired", "archive.journal_published"] {
            let f = Fixture::new();
            sides(&f);
            selected(&f);
            crash(&f, point);
            if f.path("problems/p").exists() {
                fs::rename(f.path("problems/p"), f.path("old-problem")).unwrap();
            }
            f.write("problems/p/problem.toml", BASE);
            f.write("problems/p/main.cpp", b"independent replacement");
            let before = snapshot(&f.path("problems/p"));
            let id = object_identity(&f.path("problems/p"));
            let out = recover(&f);
            assert_eq!(snapshot(&f.path("problems/p")), before);
            assert_eq!(object_identity(&f.path("problems/p")), id);
            let transaction = &transactions(&f)[0];
            if point == "archive.journal_published" {
                assert!(String::from_utf8_lossy(&out.stderr).contains("source_missing"));
                assert_eq!(journal(transaction)["phase"].as_str(), Some("retiring"));
                let out = f.unchanged(command(&f, "quarantine"), 8);
                assert!(String::from_utf8_lossy(&out.stdout).contains("archive_incomplete"));
            } else {
                assert_eq!(journal(transaction)["phase"].as_str(), Some("retired"));
            }
        }
        let f = Fixture::new();
        sides(&f);
        selected(&f);
        crash(&f, "archive.retired");
        let transaction = transactions(&f).remove(0);
        let before = snapshot(&transaction.join("retired"));
        let out = f.command(&["add", "p"]).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(snapshot(&transaction.join("retired")), before);
        let replacement = snapshot(&f.path("problems/p"));
        recover(&f);
        assert_eq!(snapshot(&f.path("problems/p")), replacement);
    }

    #[test]
    fn lease_taken_after_publication_is_snapshot_only() {
        let f = Fixture::new();
        selected(&f);
        let source = snapshot(&f.path("problems/p"));
        let mut owner = None;
        let (out, report) = at_publication(&f, || {
            owner = Some(held_job(&f));
        });
        assert_eq!(out.status.code(), Some(9), "{out:?}");
        assert_eq!(report["problems"][0]["reason"], "lease_held");
        assert_eq!(snapshot(&f.path("problems/p")), source);
        assert!(transactions(&f).is_empty());
        let (mut child, path) = owner.unwrap();
        fs::write(path.join("release"), b"").unwrap();
        assert!(wait(&mut child.0).success());
    }

    #[test]
    fn rechecks_contest_identity_and_fetch_after_snapshot() {
        for change in ["contest", "identity", "fetch"] {
            // Windows cannot rename a directory cpf still holds open while it
            // is paused after publication, so the swap cannot happen there.
            if cfg!(windows) && change == "identity" {
                continue;
            }
            let f = Fixture::new();
            selected(&f);
            let (out, report) = at_publication(&f, || match change {
                "contest" => f.write("contests/c/contest.toml", "bad ["),
                "identity" => {
                    fs::rename(f.path("problems/p"), f.path("old-problem")).unwrap();
                    f.write("problems/p/problem.toml", BASE);
                }
                _ => f.write(".cpforge/fetch/p/journal.toml", "schema=99\n"),
            });
            assert_eq!(out.status.code(), Some(9), "{out:?}");
            assert_eq!(
                report["problems"][0]["reason"],
                match change {
                    "contest" => "member_of_active_contest",
                    "identity" => "source_changed",
                    _ => "fetch_incomplete",
                }
            );
            assert!(f.path("problems/p").is_dir());
            assert!(transactions(&f).is_empty());
        }
    }

    #[test]
    fn ordinary_failures_before_and_after_commit_have_distinct_outcomes() {
        for fault in ["rename", "side", "selection", "journal"] {
            let f = Fixture::new();
            sides(&f);
            selected(&f);
            let before = snapshot(&f.path("problems/p"));
            let mut command = command(&f, "quarantine");
            command.env("CPF_STORAGE_RETIRE_FAULT", fault);
            let (_, report) = output(command, 9);
            assert_eq!(
                report["problems"][0]["reason"],
                if fault == "rename" {
                    "retire_failed"
                } else {
                    "retirement_incomplete"
                }
            );
            if fault == "rename" {
                assert!(transactions(&f).is_empty());
                assert_eq!(snapshot(&f.path("problems/p")), before);
                assert!(
                    fs::read_to_string(f.path(".cpforge/state.toml"))
                        .unwrap()
                        .contains("current_problem")
                );
            } else {
                let transaction = transactions(&f).remove(0);
                assert_eq!(journal(&transaction)["phase"].as_str(), Some("retiring"));
                recover(&f);
                assert_retired(&f, &transaction);
            }
        }
    }

    #[test]
    fn unknown_and_newer_journals_are_preserved_and_block_apply() {
        for edit in ["unknown", "newer", "malformed"] {
            let f = Fixture::new();
            sides(&f);
            selected(&f);
            crash(&f, "archive.retired");
            let path = transactions(&f).remove(0);
            let mut doc = journal(&path);
            if edit == "unknown" {
                doc["surprise"] = toml_edit::value(true);
            } else if edit == "newer" {
                doc["schema"] = toml_edit::value(99);
            }
            let bytes = if edit == "malformed" {
                "bad [".to_owned()
            } else {
                doc.to_string()
            };
            fs::write(path.join("journal.toml"), bytes).unwrap();
            let before = snapshot(&path);
            recover(&f);
            assert_eq!(snapshot(&path), before);
            let out = f
                .command(&["archive", "q", "--apply", "--cleanup", "keep", "--json"])
                .arg("--to")
                .arg(&f.archive.0)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(8), "{out:?}");
            assert!(String::from_utf8_lossy(&out.stdout).contains("archive_incomplete"));
            assert_eq!(snapshot(&path), before);
        }
    }

    #[test]
    fn network_roots_still_retire_after_snapshot() {
        #[cfg(target_os = "linux")]
        let types = [
            "0x6969",
            "0x517b",
            "0xff534d42",
            "0xfe534d42",
            "0x01021997",
            "0x65735546",
        ];
        #[cfg(target_os = "macos")]
        let types = ["nfs", "smbfs", "afpfs", "webdav"];
        #[cfg(windows)]
        let types = ["4"];
        for kind in types {
            let f = Fixture::new();
            let mut command = command(&f, "quarantine");
            command.env("CPF_STORAGE_ARCHIVE_FILESYSTEM", kind);
            let (out, report) = output(command, 0);
            assert_eq!(report["problems"][0]["retirement"], "retired");
            assert_eq!(
                String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .filter(|line| line.contains("the archive folder is on a network filesystem"))
                    .count(),
                1
            );
            assert!(!f.path("problems/p").exists());
        }
    }

    #[test]
    fn replaced_side_trees_are_left_in_place_during_recovery() {
        let f = Fixture::new();
        sides(&f);
        selected(&f);
        crash(&f, "archive.retired");
        for tree in ["fetch", "submit", "facts"] {
            fs::rename(
                f.path(&format!(".cpforge/{tree}/p")),
                f.path(&format!("old-{tree}")),
            )
            .unwrap();
            f.write(
                &format!(".cpforge/{tree}/p/new-owner"),
                b"replacement side content",
            );
        }
        recover(&f);
        for tree in ["fetch", "submit", "facts"] {
            assert_eq!(
                fs::read(f.path(&format!(".cpforge/{tree}/p/new-owner"))).unwrap(),
                b"replacement side content"
            );
        }
        assert_eq!(
            journal(&transactions(&f)[0])["phase"].as_str(),
            Some("retired")
        );
    }

    #[test]
    fn journal_is_synced_before_retirement_commit() {
        let f = Fixture::new();
        let controls = Directory::new();
        let trace = controls.path("sync-trace");
        let mut command = command(&f, "quarantine");
        command.env("CPF_STORAGE_FSYNC_TRACE", &trace);
        output(command, 0);
        let rows = fs::read_to_string(trace).unwrap();
        let journal = rows
            .lines()
            .position(|row| row.starts_with("journal_sync\t"))
            .unwrap();
        let retired = rows
            .lines()
            .position(|row| row.starts_with("rename\t") && row.ends_with("retired"))
            .unwrap();
        assert!(journal < retired, "{rows}");
        #[cfg(windows)]
        assert!(!rows.lines().any(|row| row.starts_with("dir_sync\t")));
    }

    #[test]
    fn uncertain_snapshot_never_starts_retirement() {
        let f = Fixture::new();
        selected(&f);
        let before = snapshot(&f.workspace.0);
        let mut command = command(&f, "quarantine");
        command.env("CPF_STORAGE_ARCHIVE_FAULT", "uncertain");
        let (_, report) = output(command, 9);
        assert_eq!(
            report["problems"][0]["reason"],
            "snapshot_durability_uncertain"
        );
        assert_eq!(snapshot(&f.workspace.0), before);
        assert!(transactions(&f).is_empty());
    }
}

#[cfg(unix)]
#[test]
fn retirement_removes_only_a_matching_active_link_and_restore_does_not_recreate_it() {
    use std::os::unix::fs::symlink;
    for cleanup in ["delete", "quarantine", "keep"] {
        for state in [
            "matching",
            "matching_alias",
            "other",
            "cycle",
            "file",
            "directory",
        ] {
            let f = Fixture::new();
            f.write("cpforge.toml", "schema=1\n[workspace]\nactive='active'\n");
            selected(&f);
            match state {
                "matching" => symlink(Path::new("problems").join("p"), f.path("active")).unwrap(),
                "matching_alias" => {
                    symlink(Path::new("problems").join("p"), f.path("alias")).unwrap();
                    symlink("alias", f.path("active")).unwrap();
                }
                "other" => symlink("user.toml", f.path("active")).unwrap(),
                "cycle" => symlink("active", f.path("active")).unwrap(),
                "file" => f.write("active", "keep"),
                "directory" => f.write("active/precious", "keep"),
                _ => unreachable!(),
            }
            let before = snapshot(&f.workspace.0)
                .remove(Path::new("active"))
                .unwrap();
            let out = command(&f, cleanup).output().unwrap();
            assert_eq!(out.status.code(), Some(0), "{cleanup} {state}: {out:?}");
            if state.starts_with("matching") && cleanup != "keep" {
                assert!(fs::symlink_metadata(f.path("active")).is_err());
                assert!(!f.path("problems/p").exists());
                let snapshot = published(&f).pop().expect("published snapshot");
                let restored = f.command(&["restore"]).arg(snapshot).output().unwrap();
                assert_eq!(restored.status.code(), Some(0), "{restored:?}");
                assert!(fs::symlink_metadata(f.path("active")).is_err());
            } else {
                assert_eq!(
                    snapshot(&f.workspace.0)
                        .remove(Path::new("active"))
                        .unwrap(),
                    before
                );
                if state == "directory" {
                    assert_eq!(
                        fs::read_to_string(f.path("active/precious")).unwrap(),
                        "keep"
                    );
                }
            }
        }
    }
}
