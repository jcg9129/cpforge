//! Live cleanup fixtures. Crash replay belongs to recovery.
use super::publication::{output, published};
use super::retirement::{command, journal, sides, transactions, wait};
use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn at(f: &Fixture, mode: &str, point: &str, change: impl FnOnce()) -> (Output, Value) {
    at_command(command(f, mode), point, change)
}
pub(super) fn at_command(command: Command, point: &str, change: impl FnOnce()) -> (Output, Value) {
    let mut change = Some(change);
    at_points(command, &[point], |_| change.take().unwrap()())
}
pub(super) fn at_points(
    mut command: Command,
    points: &[&str],
    mut change: impl FnMut(&str),
) -> (Output, Value) {
    let controls = Directory::new();
    command
        .env("CPF_STORAGE_PAUSE_AT", points.join(","))
        .env("CPF_STORAGE_BARRIER_DIR", &controls.0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = Running(command.spawn().unwrap_or_else(|error| {
        panic!(
            "cannot spawn {command:?}: {error:?}; cwd metadata: {:?}",
            command.get_current_dir().map(fs::metadata)
        )
    }));
    let stdout = child.0.stdout.take().unwrap();
    let mut stderr = child.0.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stderr.read_to_end(&mut bytes).unwrap();
        bytes
    });
    let (tx, rx) = mpsc::channel();
    // Drain through exit: dropping a child's stdout can affect concurrent tests.
    let reader = std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut bytes = Vec::new();
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line).unwrap() != 0 {
            if line.starts_with(b"CPF-PAUSED ") {
                tx.send(String::from_utf8(line.clone()).unwrap()).unwrap();
            } else {
                bytes.extend_from_slice(&line);
            }
            line.clear();
        }
        bytes
    });
    for point in points {
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(120)).unwrap().trim(),
            format!("CPF-PAUSED {point}")
        );
        change(point);
        fs::write(controls.0.join(format!("{point}.release")), b"").unwrap();
    }
    let status = finish_cleanup(&mut child.0);
    let stdout = reader.join().unwrap();
    let stderr = errors.join().unwrap();
    let value = serde_json::from_slice(&stdout).unwrap_or_else(|error| {
        if String::from_utf8_lossy(&stderr).contains("CPF-CRASH-AT archive.") {
            return Value::Null;
        }
        panic!(
            "cleanup output ({status}): {error}; stderr: {}",
            String::from_utf8_lossy(&stderr)
        )
    });
    (
        Output {
            status,
            stdout,
            stderr,
        },
        value,
    )
}
// Windows refuses retirement while a file inside the directory is open (§5.3).
// Open there after retirement; Unix exercises the pre-retirement handle itself.
pub(super) fn with_writer(
    f: &Fixture,
    command: Command,
    point: &str,
    change: impl FnOnce(&mut fs::File),
) -> (Output, Value) {
    let mut file = if cfg!(windows) {
        None
    } else {
        Some(
            fs::OpenOptions::new()
                .write(true)
                .open(f.path("problems/p/main.cpp"))
                .unwrap(),
        )
    };
    let mut points = Vec::new();
    if cfg!(windows) {
        points.push("archive.phase_retired");
    }
    points.push(point);
    let mut change = Some(change);
    at_points(command, &points, |point| {
        if point == "archive.phase_retired" {
            println!(
                "Windows: writer opened after retirement; pre-retirement sharing refusal is tested separately"
            );
            file = Some(
                fs::OpenOptions::new()
                    .write(true)
                    .open(transactions(f).remove(0).join("retired").join("main.cpp"))
                    .unwrap(),
            );
        } else {
            change.take().unwrap()(file.as_mut().unwrap());
            // The writer closes before the backend moves the whole directory.
            drop(file.take());
        }
    })
}

// A real-time bound also covers the 20,001-entry NTFS walk and subtree record.
fn finish_cleanup(child: &mut Child) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        assert!(Instant::now() < deadline, "cleanup child did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn quarantine(f: &Fixture, report: &Value) -> PathBuf {
    f.path(".cpforge/quarantine").join(
        report["problems"][0]["cleanup"]["quarantine"]
            .as_str()
            .unwrap(),
    )
}
fn record(f: &Fixture, report: &Value) -> Value {
    serde_json::from_slice(&fs::read(quarantine(f, report).join("record.json")).unwrap()).unwrap()
}
fn reason<'a>(record: &'a Value, path: &str) -> &'a str {
    record["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["path"] == path)
        .unwrap()["reason"]
        .as_str()
        .unwrap()
}
fn entry_path(base: &Path, relative: &str) -> PathBuf {
    relative.split('/').fold(base.into(), |p, c| p.join(c))
}

#[test]
fn reused_uncertain_publication_must_be_synced_before_retirement() {
    let f = Fixture::new();
    let mut first = command(&f, "keep");
    first.env("CPF_STORAGE_ARCHIVE_FAULT", "uncertain");
    output(first, 9);
    let before = snapshot(&f.workspace.0);
    let mut reuse = command(&f, "quarantine");
    reuse
        .args(["--on-existing", "reuse-identical"])
        .env("CPF_STORAGE_ARCHIVE_FAULT", "uncertain");
    let (_, report) = output(reuse, 9);
    assert_eq!(report["problems"][0]["reused"], true);
    assert_eq!(
        report["problems"][0]["reason"],
        "snapshot_durability_uncertain"
    );
    assert_eq!(snapshot(&f.workspace.0), before);
    assert!(transactions(&f).is_empty());
    let mut reuse = command(&f, "quarantine");
    reuse.args(["--on-existing", "reuse-identical"]);
    let (_, report) = output(reuse, 0);
    assert_eq!(report["problems"][0]["cleanup"]["state"], "complete");
    assert_eq!(published(&f).len(), 1);
}

#[test]
fn revalidation_quarantines_edits_and_new_files_in_each_mode() {
    // AR-5.01: the trash double retains the same inode as the real rename backend.
    for mode in ["quarantine", "delete", "trash"] {
        let f = Fixture::new();
        let (out, report) = at(&f, mode, "archive.phase_retired", || {
            let retired = transactions(&f).remove(0).join("retired");
            fs::write(retired.join("main.cpp"), b"edited after retirement").unwrap();
            fs::write(retired.join("helper2.hpp"), b"new helper").unwrap();
        });
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let files = quarantine(&f, &report)
            .join("files")
            .join("1")
            .join("problem");
        assert_eq!(
            fs::read(files.join("main.cpp")).unwrap(),
            b"edited after retirement"
        );
        assert_eq!(fs::read(files.join("helper2.hpp")).unwrap(), b"new helper");
        let saved = record(&f, &report);
        assert_eq!(reason(&saved, "main.cpp"), "divergent");
        assert_eq!(reason(&saved, "helper2.hpp"), "new");
        assert!(transactions(&f).is_empty());
    }
}

#[test]
fn metadata_revalidation_uses_source_bytes_in_every_cleanup_mode() {
    for mode in ["quarantine", "delete", "trash"] {
        for staged in [false, true] {
            let f = Fixture::new();
            let mut changed = Vec::new();
            let (out, report) = at(&f, mode, "archive.phase_retired", || {
                // Also try the exact staged payload: its size and payload hash
                // match the manifest, but it is not the recorded source.
                changed = if staged {
                    fs::read(published(&f).remove(0).join("problem").join("problem.toml")).unwrap()
                } else {
                    BASE.replace("local:p", "local:q").into_bytes()
                };
                fs::write(
                    transactions(&f)
                        .remove(0)
                        .join("retired")
                        .join("problem.toml"),
                    &changed,
                )
                .unwrap();
            });
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            let saved = record(&f, &report);
            assert_eq!(reason(&saved, "problem.toml"), "divergent");
            assert_eq!(
                fs::read(
                    quarantine(&f, &report)
                        .join("files")
                        .join("1")
                        .join("problem")
                        .join("problem.toml")
                )
                .unwrap(),
                changed
            );
            assert!(transactions(&f).is_empty());
        }
    }
}

#[test]
fn discarded_samples_are_quarantined_under_delete() {
    // AR-5.03: each catalog entry has its own answer file.
    let f = Fixture::new();
    f.write(
        "cpforge.toml",
        "schema=1\n[archive]\ndiscard=['tests:sample']\n",
    );
    f.write("problems/p/tests/sample.in", b"input");
    f.write("problems/p/tests/sample.ans", b"answer");
    f.catalog(&[("sample", "sample", Some((b"input", b"answer")))]);
    let (_, report) = output(command(&f, "delete"), 0);
    let saved = record(&f, &report);
    for name in ["sample.in", "sample.ans"] {
        let path = format!("tests/{name}");
        assert_eq!(reason(&saved, &path), "delete_discarded");
        assert!(
            quarantine(&f, &report)
                .join("files")
                .join("1")
                .join("problem")
                .join("tests")
                .join(name)
                .is_file()
        );
    }
    assert!(transactions(&f).is_empty());
}

#[test]
fn item_journal_precedes_moves_and_preserves_object_identity() {
    let f = Fixture::new();
    let original = object_identity(&f.path("problems/p/main.cpp"));
    let (out, report) = at(&f, "quarantine", "archive.cleanup_planned", || {
        let transaction = transactions(&f).remove(0);
        assert_eq!(journal(&transaction)["phase"].as_str(), Some("retired"));
        assert!(transaction.join("retired").join("main.cpp").is_file());
        let items: Value =
            serde_json::from_slice(&fs::read(transaction.join("cleanup.json")).unwrap()).unwrap();
        assert_eq!(items["document"], "archive_cleanup");
        let main = items["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["path"] == "main.cpp")
            .unwrap();
        assert_eq!(main["object"], original);
        assert_eq!(main["sha256"], sha(b"int main() {}\n"));
        assert_eq!(main["decision"], "quarantine");
        assert!(
            fs::metadata(transaction.join("cleanup.json"))
                .unwrap()
                .len()
                < 1_048_576
        );
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let moved = quarantine(&f, &report)
        .join("files")
        .join("1")
        .join("problem")
        .join("main.cpp");
    assert_eq!(object_identity(&moved), original);
}

#[test]
fn later_generation_has_its_own_pass_and_destination_is_never_replaced() {
    // AR-5.06 without recovery: main.cpp sorts first in this fixture.
    let f = Fixture::new();
    let (out, report) = at(&f, "quarantine", "archive.item_moved#1", || {
        fs::write(
            transactions(&f).remove(0).join("retired").join("main.cpp"),
            b"second generation",
        )
        .unwrap();
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let files = quarantine(&f, &report).join("files");
    assert_eq!(
        fs::read(files.join("1").join("problem").join("main.cpp")).unwrap(),
        b"int main() {}\n"
    );
    assert_eq!(
        fs::read(files.join("2").join("problem").join("main.cpp")).unwrap(),
        b"second generation"
    );
    let saved = record(&f, &report);
    assert_eq!(
        saved["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["path"] == "main.cpp")
            .count(),
        2
    );

    let f = Fixture::new();
    let (out, report) = at(&f, "quarantine", "archive.cleanup_planned", || {
        let transaction = transactions(&f).remove(0);
        let id = transaction.file_name().unwrap().to_str().unwrap();
        let target = f
            .path(".cpforge/quarantine")
            .join(id)
            .join("files")
            .join("1")
            .join("problem");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("main.cpp"), b"destination owner").unwrap();
    });
    assert_eq!(out.status.code(), Some(9), "{out:?}");
    assert!(
        report["problems"][0]["cleanup"]["unsettled"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["reason"] == "destination_taken")
    );
    let transaction = transactions(&f).remove(0);
    assert_eq!(
        fs::read(transaction.join("retired").join("main.cpp")).unwrap(),
        b"int main() {}\n"
    );
    let id = transaction.file_name().unwrap();
    assert_eq!(
        fs::read(
            f.path(".cpforge/quarantine")
                .join(id)
                .join("files")
                .join("1")
                .join("problem")
                .join("main.cpp")
        )
        .unwrap(),
        b"destination owner"
    );
}

#[test]
fn delete_rechecks_staged_bytes_and_prunes_nested_redirect_paths() {
    // AR-5.09: same inode changed in delete staging must be preserved.
    let f = Fixture::new();
    fs::rename(f.path("problems/p/main.cpp"), f.path("problems/p/main.old")).unwrap();
    f.write("problems/p/src/main.cpp", b"nested source");
    fs::remove_file(f.path("problems/p/main.old")).unwrap();
    // problem.toml precedes src/main.cpp, so the nested file is delete item 2.
    let (out, report) = at(&f, "delete", "archive.delete_moved#2", || {
        let path = transactions(&f)
            .remove(0)
            .join("delete")
            .join("1")
            .join("problem")
            .join("src")
            .join("main.cpp");
        fs::write(path, b"late staged edit").unwrap();
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let path = quarantine(&f, &report)
        .join("files")
        .join("redirect")
        .join("2")
        .join("problem")
        .join("src")
        .join("main.cpp");
    assert_eq!(fs::read(path).unwrap(), b"late staged edit");
    assert_eq!(record(&f, &report)["items"][0]["pass"], "redirect");
    assert_eq!(record(&f, &report)["items"][0]["reason"], "divergent");
    assert!(transactions(&f).is_empty());
}

#[test]
fn replacement_captured_before_delete_is_redirected_and_original_unsettled() {
    let f = Fixture::new();
    let (out, report) = at(&f, "delete", "archive.before_delete_move#1", || {
        let retired = transactions(&f).remove(0).join("retired");
        fs::rename(retired.join("main.cpp"), f.path("saved-original.cpp")).unwrap();
        fs::write(retired.join("main.cpp"), b"replacement generation").unwrap();
    });
    assert_eq!(out.status.code(), Some(9), "{out:?}");
    let path = quarantine(&f, &report)
        .join("files")
        .join("redirect")
        .join("1")
        .join("problem")
        .join("main.cpp");
    assert_eq!(fs::read(path).unwrap(), b"replacement generation");
    assert!(
        report["problems"][0]["cleanup"]["unsettled"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["reason"] == "replaced")
    );
    let transaction = transactions(&f).remove(0);
    let redirect: toml_edit::DocumentMut =
        fs::read_to_string(transaction.join("redirect").join("1.toml"))
            .unwrap()
            .parse()
            .unwrap();
    assert_eq!(redirect["reason"].as_str(), Some("new"));
    assert!(!transaction.join("delete").exists());
}

#[test]
fn fetch_and_submit_matches_are_deleted_and_edits_are_quarantined() {
    // AR-5.13; a valid submit fixture supplies both its payload and manifest.
    let f = Fixture::new();
    sides(&f);
    const SECOND: &str = "20261123101500123-1123456789abcdef";
    for txn in [TXN, SECOND] {
        f.history(
            txn,
            &[
                ("tests/old.in", b"input", "input", "superseded"),
                ("tests/old.ans", b"answer", "answer", "superseded"),
            ],
            "committed",
        );
    }
    let (out, report) = at(&f, "quarantine", "archive.phase_retired", || {
        let history = transactions(&f)
            .remove(0)
            .join("fetch")
            .join(format!("txn-{TXN}.toml"));
        fs::OpenOptions::new()
            .append(true)
            .open(history)
            .unwrap()
            .write_all(b"# edited after retirement\n")
            .unwrap();
        fs::write(
            transactions(&f).remove(0).join("submit").join("current"),
            b"edited pointer",
        )
        .unwrap();
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let saved = record(&f, &report);
    assert_eq!(reason(&saved, "current"), "divergent");
    assert_eq!(reason(&saved, &format!("txn-{TXN}.toml")), "divergent");
    assert!(
        report["problems"][0]["cleanup"]["deleted"]
            .as_u64()
            .unwrap()
            >= 3
    );
    assert!(transactions(&f).is_empty());
}

#[test]
fn unavailable_or_altered_snapshot_moves_nothing() {
    // AR-5.14 live-process half; resume after a crash is outside this fixture.
    for missing in [true, false] {
        let f = Fixture::new();
        let mut before = BTreeMap::new();
        let (out, report) = at(&f, "quarantine", "archive.phase_retired", || {
            let transaction = transactions(&f).remove(0);
            before = snapshot(&transaction.join("retired"));
            let path = published(&f).remove(0).join("manifest.json");
            if missing {
                fs::remove_file(path).unwrap();
            } else {
                let mut bytes = fs::read(&path).unwrap();
                bytes[0] = b'!';
                fs::write(path, bytes).unwrap();
            }
        });
        assert_eq!(out.status.code(), Some(9), "{out:?}");
        assert_eq!(
            snapshot(&transactions(&f).remove(0).join("retired")),
            before
        );
        assert_eq!(
            report["problems"][0]["cleanup"]["unsettled"][0]["reason"],
            "snapshot_unavailable"
        );
    }
}

#[test]
fn old_workspace_path_is_outside_cleanup_and_human_output_reports_completion() {
    // AR-5.15: resume is a recovery cell; the other commands work on the new
    // workspace generation while the retired transaction still owns its lease.
    let f = Fixture::new();
    f.write(
        "problems/q/problem.toml",
        "schema=1\n[problem]\nid='local:q'\n",
    );
    let (out, report) = at(&f, "delete", "archive.cleanup_planned", || {
        f.write("problems/p/main.cpp", b"new workspace generation");
        let original = object_identity(&f.path("problems/p/main.cpp"));
        for (args, code) in [
            (&["status", "--all"][..], 8),
            (&["fsck"][..], 0),
            (&["fsck", "--apply"][..], 0),
            (&["clean", "--apply"][..], 0),
            (&["tag", "q", "new-generation"][..], 0),
        ] {
            let output = f.command(args).output().unwrap();
            assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
            if args[0] == "status" || args[0] == "fsck" {
                let text = format!(
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                assert!(text.contains("problem.toml"), "{text}");
                assert!(
                    text.contains("missing") || text.contains("without"),
                    "{text}"
                );
            }
            assert_eq!(
                fs::read(f.path("problems/p/main.cpp")).unwrap(),
                b"new workspace generation"
            );
            assert_eq!(object_identity(&f.path("problems/p/main.cpp")), original);
        }
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(report["problems"][0]["cleanup"]["state"], "complete");
    assert_eq!(
        fs::read(f.path("problems/p/main.cpp")).unwrap(),
        b"new workspace generation"
    );
    let f = Fixture::new();
    let out = f
        .command(&["archive", "p", "--apply", "--cleanup", "quarantine"])
        .arg("--to")
        .arg(&f.archive.0)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("complete") && text.contains("quarantined"),
        "{text}"
    );
}

#[test]
fn a_long_native_path_collapses_at_its_nearest_recordable_ancestor() {
    // AR-5.07: 2,000 bytes, portable components, no raw names on APFS.
    let f = Fixture::new();
    let components: Vec<_> = (0..20)
        .map(|index| {
            format!(
                "{index:02}{}",
                "x".repeat(if index == 19 { 96 } else { 97 })
            )
        })
        .collect();
    let relative = format!("{}/z", components.join("/"));
    assert_eq!(relative.len(), 2000);
    let (out, report) = at(&f, "delete", "archive.phase_retired", || {
        let root = transactions(&f).remove(0).join("retired");
        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::fd::{AsRawFd, FromRawFd};
            let mut parent = fs::File::open(root).unwrap();
            for component in &components {
                let name = CString::new(component.as_str()).unwrap();
                // SAFETY: live parent and terminated single-component name.
                assert_eq!(
                    unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) },
                    0
                );
                let fd = unsafe {
                    libc::openat(
                        parent.as_raw_fd(),
                        name.as_ptr(),
                        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    )
                };
                assert!(fd >= 0, "{}", std::io::Error::last_os_error());
                // SAFETY: openat returned an owned descriptor.
                parent = unsafe { fs::File::from_raw_fd(fd) };
            }
            let name = CString::new("z").unwrap();
            // SAFETY: live parent, terminated name, and mode supplied for O_CREAT.
            let fd = unsafe {
                libc::openat(
                    parent.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC,
                    0o600,
                )
            };
            assert!(fd >= 0, "{}", std::io::Error::last_os_error());
            // SAFETY: openat returned an owned descriptor.
            unsafe { fs::File::from_raw_fd(fd) }
                .write_all(b"long path content")
                .unwrap();
        }
        #[cfg(windows)]
        {
            let mut path = root;
            for component in &components {
                path.push(component);
                fs::create_dir(&path).unwrap();
            }
            fs::write(path.join("z"), b"long path content").unwrap();
        }
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let saved = record(&f, &report);
    let items = saved["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item["kind"], "subtree");
    assert_eq!(item["reason"], "unrecordable_name");
    let ancestor = item["path"].as_str().unwrap();
    assert!(ancestor.len() <= 1024);
    assert_eq!(ancestor.split('/').count(), 10);
    // Snapshot walks by directory handles too, so verification exceeds APFS's
    // absolute-path syscall limit without shortening the required 2,000 bytes.
    let files = quarantine(&f, &report)
        .join("files")
        .join("1")
        .join("problem");
    assert_eq!(
        snapshot(&files).get(&entry_path(Path::new(""), &relative)),
        Some(&SavedEntry::File {
            size: 17,
            sha256: sha(b"long path content")
        })
    );
    assert!(serde_json::to_vec(item).unwrap().len() <= 1600);
    assert_eq!(item["files"], "1");
    assert_eq!(item["bytes"], "17");
    assert!(transactions(&f).is_empty());
}

#[test]
fn excess_entries_collapse_the_whole_tree_without_losing_content() {
    // AR-5.07: overflow is decided before anything moves.
    let f = Fixture::new();
    let extras = f.path("extras");
    fs::create_dir(&extras).unwrap();
    for index in 0..19_999 {
        fs::write(extras.join(format!("extra-{index:05}")), b"x").unwrap();
    }
    let (out, report) = at(&f, "delete", "archive.phase_retired", || {
        let retired = transactions(&f).remove(0).join("retired");
        fs::rename(&extras, retired.join("extras")).unwrap();
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let saved = record(&f, &report);
    let items = saved["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["path"], "");
    assert_eq!(items[0]["kind"], "subtree");
    assert_eq!(items[0]["reason"], "too_many_entries");
    assert_eq!(items[0]["files"], "20001");
    assert_eq!(
        items[0]["bytes"],
        (19_999 + b"int main() {}\n".len() + BASE.len()).to_string()
    );
    let tree = quarantine(&f, &report)
        .join("files")
        .join("1")
        .join("problem");
    assert_eq!(fs::read_dir(&tree).unwrap().count(), 3);
    assert_eq!(fs::read_dir(tree.join("extras")).unwrap().count(), 19_999);
    for index in 0..19_999 {
        assert_eq!(
            fs::read(tree.join("extras").join(format!("extra-{index:05}"))).unwrap(),
            b"x"
        );
    }
    assert_eq!(fs::read(tree.join("main.cpp")).unwrap(), b"int main() {}\n");
    assert_eq!(
        fs::read(tree.join("problem.toml")).unwrap(),
        BASE.as_bytes()
    );
    assert!(serde_json::to_vec(&saved).unwrap().len() <= 1_048_576 + 56_390 * 1600);
    assert!(transactions(&f).is_empty());
}

#[test]
fn late_write_through_an_open_handle_follows_quarantine_and_delete_warning_is_visible() {
    // AR-5.02 without a job command: Windows job admission is unsupported.
    let f = Fixture::new();
    let (out, report) = with_writer(
        &f,
        command(&f, "quarantine"),
        "archive.before_item_move#1",
        |handle| {
            handle.write_all(&[b'x'; 1024]).unwrap();
            handle.flush().unwrap();
        },
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let bytes = fs::read(
        quarantine(&f, &report)
            .join("files")
            .join("1")
            .join("problem")
            .join("main.cpp"),
    )
    .unwrap();
    assert_eq!(bytes, [b'x'; 1024]);
    let f = Fixture::new();
    let plan = f.plan(&["--cleanup", "delete"]);
    assert!(
        plan["problems"][0]["delete_warning"]
            .as_str()
            .unwrap()
            .contains("delete removes files permanently")
    );
    let (out, report) = with_writer(
        &f,
        command(&f, "delete"),
        "archive.before_unlink#1",
        |handle| {
            handle.write_all(&[b'x'; 1024]).unwrap();
            handle.flush().unwrap();
        },
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(report["problems"][0]["cleanup"]["deleted"], 2);
    assert!(report["problems"][0]["cleanup"]["quarantine"].is_null());
}

#[cfg(target_os = "linux")]
#[test]
fn raw_name_is_quarantined_as_its_nearest_recordable_subtree() {
    // AR-5.07: APFS refuses these native names, so exercise them only on Linux.
    use std::os::unix::ffi::OsStringExt;
    let f = Fixture::new();
    let (out, report) = at(&f, "delete", "archive.phase_retired", || {
        let root = transactions(&f).remove(0).join("retired");
        let dir = root.join("nested");
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join(std::ffi::OsString::from_vec(vec![0xff])),
            b"raw name bytes",
        )
        .unwrap();
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let saved = record(&f, &report);
    assert_eq!(reason(&saved, "nested"), "unrecordable_name");
    assert_eq!(saved["items"][0]["files"], "1");
    let path = quarantine(&f, &report)
        .join("files")
        .join("1")
        .join("problem")
        .join("nested")
        .join(std::ffi::OsString::from_vec(vec![0xff]));
    assert_eq!(fs::read(path).unwrap(), b"raw name bytes");
}

#[test]
fn edit_after_copy_is_quarantined_as_divergent() {
    // AR-3.09: same size keeps the snapshot's post-copy shape check satisfied.
    let f = Fixture::new();
    let (out, report) = at(&f, "delete", "archive.copied#1", || {
        fs::write(f.path("problems/p/main.cpp"), b"int main(){ }\n").unwrap();
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(reason(&record(&f, &report), "main.cpp"), "divergent");
    let path = entry_path(&published(&f).remove(0).join("problem"), "main.cpp");
    assert_eq!(fs::read(path).unwrap(), b"int main() {}\n");
}

#[test]
fn cleanup_record_publication_keeps_the_workspace_lock_until_rename() {
    // AR-5.08: the competing command cannot recover a live temporary file.
    let f = Fixture::new();
    f.write(
        "problems/q/problem.toml",
        "schema=1\n[problem]\nid='local:q'\n",
    );
    let mut tag = None;
    let (out, report) = at(
        &f,
        "quarantine",
        "archive.cleanup_record_temp_synced",
        || {
            let transaction = transactions(&f).remove(0);
            assert!(!transaction.join("cleanup.json").exists());
            assert!(fs::read_dir(&transaction).unwrap().any(|e| {
                e.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".cpf-tmp-")
            }));
            let mut child = Running(
                f.command(&["tag", "q", "concurrent"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap(),
            );
            std::thread::sleep(Duration::from_millis(100));
            assert!(child.0.try_wait().unwrap().is_none());
            tag = Some(child);
        },
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(report["problems"][0]["cleanup"]["state"], "complete");
    assert!(wait(&mut tag.unwrap().0).success());
    assert!(transactions(&f).is_empty());
}

#[cfg(unix)]
#[test]
fn changed_file_kind_and_executable_bit_are_preserved() {
    use std::os::unix::fs::PermissionsExt;
    for directory in [true, false] {
        let f = Fixture::new();
        let (out, report) = at(&f, "delete", "archive.phase_retired", || {
            let path = transactions(&f).remove(0).join("retired").join("main.cpp");
            if directory {
                fs::remove_file(&path).unwrap();
                fs::create_dir(&path).unwrap();
                fs::write(path.join("child.txt"), b"kind changed").unwrap();
            } else {
                fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
            }
        });
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(
            reason(&record(&f, &report), "main.cpp"),
            if directory {
                "type_changed"
            } else {
                "divergent"
            }
        );
    }
}

#[test]
fn unexpected_delete_staging_content_is_left_untouched_and_named() {
    let f = Fixture::new();
    let (out, report) = at(&f, "delete", "archive.delete_moved#1", || {
        fs::write(
            transactions(&f)
                .remove(0)
                .join("delete")
                .join("1")
                .join("problem")
                .join("extra.txt"),
            b"unexpected staging content",
        )
        .unwrap();
    });
    assert_eq!(out.status.code(), Some(9), "{out:?}");
    let unsettled = report["problems"][0]["cleanup"]["unsettled"]
        .as_array()
        .unwrap();
    assert!(
        unsettled
            .iter()
            .any(|item| item["path"] == "delete/1/problem/extra.txt"
                && item["reason"] == "unexpected_in_staging")
    );
    assert_eq!(
        fs::read(
            transactions(&f)
                .remove(0)
                .join("delete")
                .join("1")
                .join("problem")
                .join("extra.txt")
        )
        .unwrap(),
        b"unexpected staging content"
    );
}

#[test]
fn a_new_old_name_during_unlink_is_quarantined_by_the_next_sweep() {
    let f = Fixture::new();
    let (out, report) = at(&f, "delete", "archive.before_unlink#1", || {
        fs::write(
            transactions(&f).remove(0).join("retired").join("main.cpp"),
            b"new name after capture",
        )
        .unwrap();
    });
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let moved = quarantine(&f, &report)
        .join("files")
        .join("2")
        .join("problem")
        .join("main.cpp");
    assert_eq!(fs::read(moved).unwrap(), b"new name after capture");
    assert_eq!(reason(&record(&f, &report), "main.cpp"), "new");
    assert!(transactions(&f).is_empty());
}
