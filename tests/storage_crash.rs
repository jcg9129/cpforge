//! Real process-abort checks for primitive and shared-record commit boundaries.
#![cfg(feature = "storage-test-hooks")]

mod storage_support;

use std::fs;
use std::process::{Command, Output};

use cpforge::storage::{
    ErrorKind, LockOptions, TestHooks, WorkspaceLock, atomic_replace, edit_toml,
    publish_dir_noclobber, publish_file_noclobber,
};
use storage_support::{Directory, assert_no_temps};

const OLD: &[u8] = b"schema = 1\ncount = 0\n";
const NEW: &[u8] = b"schema = 1\ncount = 1\n";

fn assert_aborted(output: &Output, point: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr
            .lines()
            .any(|line| line == format!("CPF-CRASH-AT {point}")),
        "{stderr}"
    );
    assert!(!output.status.success());
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(output.status.signal(), Some(libc::SIGABRT), "{output:?}");
    }
    #[cfg(windows)]
    {
        // Rust aborts with STATUS_FATAL_APP_EXIT or the CRT's abort exit code.
        let code = output.status.code().expect("Windows process exit code") as u32;
        assert!(
            code == 3 || code == 0x4000_0015 || code >= 0x8000_0000,
            "{output:?}"
        );
    }
}

#[test]
fn every_commit_boundary_has_only_complete_allowed_states_and_recovers() {
    let mut points = vec![
        ("atomic_replace.temp_synced", false),
        ("atomic_replace.renamed", true),
        ("atomic_replace.directory_synced", true),
        ("file_noclobber.before_publish", false),
        ("file_noclobber.after_publish", true),
        ("file_noclobber.directory_synced", true),
        ("dir_noclobber.staging_synced", false),
        ("dir_noclobber.renamed", true),
        ("dir_noclobber.directories_synced", true),
        ("edit_toml.validated", false),
        ("edit_toml.published", true),
        ("lock.acquired", false),
        ("lock.recovered", false),
    ];
    if cfg!(target_os = "linux") {
        points.push(("file_noclobber.linked", true));
    }
    for (point, committed) in points {
        let dir = Directory::new();
        fs::write(dir.path("record.toml"), OLD).unwrap();
        let leftover = dir.path(format!(".cpf-tmp-{}", "a".repeat(32)));
        fs::write(&leftover, b"leftover").unwrap();
        fs::create_dir_all(dir.path(".cpforge/staging/old")).unwrap();
        fs::write(dir.path(".cpforge/staging/old/data"), b"leftover").unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "crash_child", "--nocapture"])
            .env("CPF_STORAGE_HELPER_ROOT", &dir.0)
            .env("CPF_STORAGE_CRASH_AT", point)
            .output()
            .unwrap();
        assert_aborted(&output, point);
        assert_eq!(leftover.exists(), point == "lock.acquired", "{point}");
        assert_eq!(
            dir.path(".cpforge/staging/old").exists(),
            point == "lock.acquired",
            "{point}"
        );
        let operation = point.split_once('.').unwrap().0;
        match operation {
            "atomic_replace" | "edit_toml" => {
                assert_eq!(
                    fs::read(dir.path("record.toml")).unwrap(),
                    if committed { NEW } else { OLD },
                    "{point}"
                );
                if !committed {
                    assert!(fs::read_dir(&dir.0).unwrap().any(|entry| {
                        entry
                            .unwrap()
                            .file_name()
                            .to_string_lossy()
                            .starts_with(".cpf-tmp-")
                    }));
                }
            }
            "file_noclobber" => {
                assert_eq!(dir.path("exclusive").exists(), committed, "{point}");
                if committed {
                    assert_eq!(fs::read(dir.path("exclusive")).unwrap(), NEW);
                }
                if matches!(
                    point,
                    "file_noclobber.before_publish" | "file_noclobber.linked"
                ) {
                    assert!(fs::read_dir(&dir.0).unwrap().any(|entry| {
                        entry
                            .unwrap()
                            .file_name()
                            .to_string_lossy()
                            .starts_with(".cpf-tmp-")
                    }));
                }
            }
            "dir_noclobber" => {
                assert_eq!(dir.path("published").exists(), committed, "{point}");
                assert_eq!(
                    dir.path(".cpforge/staging/current").exists(),
                    !committed,
                    "{point}"
                );
                let data = if committed {
                    "published/nested/data"
                } else {
                    ".cpforge/staging/current/nested/data"
                };
                assert_eq!(fs::read(dir.path(data)).unwrap(), NEW);
            }
            "lock" => assert_eq!(fs::read(dir.path("record.toml")).unwrap(), OLD),
            _ => unreachable!(),
        }
        // A new acquisition proves OS-lock release on process death and recovery
        // before the rerun can create any new transaction artifacts.
        let lock = dir.lock();
        let guard = lock.acquire("recover and rerun").unwrap();
        assert!(guard.recovery_warning().is_none());
        assert_no_temps(&dir.0);
        assert!(
            fs::read_dir(dir.path(".cpforge/staging"))
                .unwrap()
                .next()
                .is_none()
        );
        match operation {
            "atomic_replace" | "lock" => {
                assert!(
                    atomic_replace(&guard, "record.toml", NEW, || Ok(()))
                        .unwrap()
                        .committed
                );
            }
            "edit_toml" => {
                let published = edit_toml(
                    &guard,
                    "record.toml",
                    |_| Ok::<_, ()>(()),
                    |doc| {
                        doc["count"] = toml_edit::value(1);
                        Ok(())
                    },
                )
                .unwrap();
                assert_eq!(published.committed, !committed);
                assert_eq!(fs::read(dir.path("record.toml")).unwrap(), NEW);
            }
            "file_noclobber" => {
                let result = publish_file_noclobber(&guard, "exclusive", NEW);
                if committed {
                    assert!(matches!(result.unwrap_err().kind, ErrorKind::Exists { .. }));
                } else {
                    assert!(result.unwrap().committed);
                }
                assert_eq!(fs::read(dir.path("exclusive")).unwrap(), NEW);
            }
            "dir_noclobber" => {
                let stage = guard
                    .create_dir_all(".cpforge/staging/rerun/nested")
                    .unwrap();
                fs::write(stage.join("data"), NEW).unwrap();
                let result = publish_dir_noclobber(&guard, ".cpforge/staging/rerun", "published");
                if committed {
                    assert!(matches!(result.unwrap_err().kind, ErrorKind::Exists { .. }));
                } else {
                    assert!(result.unwrap().committed);
                }
                assert_eq!(fs::read(dir.path("published/nested/data")).unwrap(), NEW);
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn crash_occurrences_are_one_based_and_process_local() {
    for point in [
        "atomic_replace.temp_synced",
        "lock.acquired",
        "edit_toml.validated",
    ] {
        // Repeating a fresh process also verifies the counters never leak across processes.
        for _ in 0..2 {
            let dir = Directory::new();
            fs::write(dir.path("record.toml"), OLD).unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "crash_child", "--nocapture"])
                .env("CPF_STORAGE_HELPER_ROOT", &dir.0)
                .env("CPF_STORAGE_CRASH_AT", format!("{point}#2"))
                .output()
                .unwrap();
            assert_aborted(&output, point);
            assert_eq!(fs::read(dir.path("record.toml")).unwrap(), NEW);
            let lock = dir.lock();
            let guard = lock.acquire("recover second attempt").unwrap();
            assert!(guard.recovery_warning().is_none());
            assert_no_temps(&dir.0);
            atomic_replace(&guard, "record.toml", NEW, || Ok(())).unwrap();
        }
    }
}

#[test]
#[ignore]
fn crash_child() {
    let Some(root) = std::env::var_os("CPF_STORAGE_HELPER_ROOT") else {
        return;
    };
    suppress_crash_artifacts();
    let selected = std::env::var("CPF_STORAGE_CRASH_AT").unwrap();
    let point = selected.split('#').next().unwrap();
    let lock = WorkspaceLock::new(root).unwrap();
    for _ in 0..2 {
        let guard = lock
            .acquire_with_options(
                "crash operation",
                LockOptions {
                    test_hooks: TestHooks {
                        force_link_fallback: point == "file_noclobber.linked",
                        ..TestHooks::default()
                    },
                    ..LockOptions::default()
                },
            )
            .unwrap();
        match point.split_once('.').unwrap().0 {
            "atomic_replace" => {
                atomic_replace(&guard, "record.toml", NEW, || Ok(())).unwrap();
            }
            "file_noclobber" => {
                publish_file_noclobber(&guard, "exclusive", NEW).unwrap();
            }
            "dir_noclobber" => {
                let stage = guard
                    .create_dir_all(".cpforge/staging/current/nested")
                    .unwrap();
                fs::write(stage.join("data"), NEW).unwrap();
                publish_dir_noclobber(&guard, ".cpforge/staging/current", "published").unwrap();
            }
            "edit_toml" => {
                edit_toml(
                    &guard,
                    "record.toml",
                    |_| Ok::<_, ()>(()),
                    |doc| {
                        // Each iteration must change the document so an nth
                        // crash point still reaches an actual publication.
                        let count = doc["count"].as_integer().unwrap();
                        doc["count"] = toml_edit::value(count + 1);
                        Ok(())
                    },
                )
                .unwrap();
            }
            "lock" => {
                atomic_replace(&guard, "record.toml", NEW, || Ok(())).unwrap();
            }
            _ => panic!("unknown crash operation"),
        }
    }
    panic!("crash point was not reached");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn stress_crash(point: &str, committed: bool, parents: bool) {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    let dir = Directory::new();
    fs::create_dir_all(dir.path("problems/A")).unwrap();
    fs::create_dir_all(dir.path(".cpforge")).unwrap();
    fs::write(dir.path("cpforge.toml"), "schema = 1\n").unwrap();
    fs::write(dir.path("user.toml"), "schema = 1\n").unwrap();
    fs::write(
        dir.path(".cpforge/job-seq"),
        "schema = 1\nepoch = '0123456789abcdef0123456789abcdef'\nnext = '0'\n",
    )
    .unwrap();
    fs::write(dir.path("problems/A/problem.toml"), "schema = 1\n[problem]\nid = 'local:A'\n[config]\nlanguage = 'python'\n[stress]\ngenerator = { sources = ['gen.py'], language = 'python' }\nbrute = { sources = ['brute.py'], language = 'python' }\n").unwrap();
    fs::write(dir.path("problems/A/gen.py"), "print('input')\n").unwrap();
    fs::write(dir.path("problems/A/brute.py"), "print('answer')\n").unwrap();
    fs::write(dir.path("problems/A/main.py"), "print('wrong')\n").unwrap();
    let live = point == "during_iteration";
    let kept = point.starts_with("stress.iteration_persisted");
    if live || kept {
        let script = format!(
            "import os, signal, time\nopen({:?}, 'w').write(str(os.getpid()))\n{}time.sleep(120)\n",
            dir.path("candidate.pid").to_str().unwrap(),
            if kept {
                "os.kill(os.getppid(), signal.SIGINT)\n"
            } else {
                ""
            }
        );
        fs::write(dir.path("problems/A/main.py"), script).unwrap();
    }
    let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
    command
        .current_dir(&dir.0)
        .args([
            "--problem",
            "A",
            "--config",
            "user.toml",
            "stress",
            "--json",
            "--seed",
            "0",
            "--iterations",
            "1",
        ])
        .env("CPF_STORAGE_CRASH_AT", point)
        .env_remove("CPF_STORAGE_PAUSE_AT")
        .env_remove("CPF_STORAGE_STRESS_FAULT")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: this child-only hook performs one async-signal-safe system call
    // with a stack-owned argument, and does not acquire a Rust lock.
    unsafe {
        command.pre_exec(|| {
            let limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if libc::setrlimit(libc::RLIMIT_CORE, &limit) == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        });
    }
    let mut child = command.spawn().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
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
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        let live_pid = if live {
            fs::read_to_string(dir.path("candidate.pid"))
                .ok()
                .and_then(|s| s.parse::<i32>().ok())
        } else {
            None
        };
        if let Some(pid) = live_pid {
            child.kill().unwrap();
            // SAFETY: the fixture published its own live pid; kill releases its
            // inherited capture pipes after the cpf process has been killed.
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
            break child.wait().unwrap();
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("stress crash watchdog");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let output = Output {
        status,
        stdout: out.join().unwrap(),
        stderr: err.join().unwrap(),
    };
    if live {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(output.status.signal(), Some(libc::SIGKILL));
    } else {
        assert_aborted(&output, point.split('#').next().unwrap());
    }
    let job = fs::read_dir(dir.path(".cpforge/runs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    if live || kept {
        assert!(!dir.path("problems/A/stress").exists());
        assert!(matches!(
            cpforge::storage::job::probe(&job),
            cpforge::storage::job::ProbeOutcome::Acquired(_)
        ));
        if kept {
            for role in ["generator", "brute", "candidate"] {
                let run = job.join("iterations").join(format!("0.{role}"));
                for file in ["spec.json", "record.json", "cleanup.log"] {
                    assert!(run.join(file).is_file(), "{}", run.join(file).display());
                }
            }
            let fsck = Command::new(env!("CARGO_BIN_EXE_cpf"))
                .current_dir(&dir.0)
                .args(["--config", "user.toml", "fsck"])
                .env_remove("CPF_STORAGE_CRASH_AT")
                .env_remove("CPF_STORAGE_PAUSE_AT")
                .output()
                .unwrap();
            assert!(fsck.status.success(), "{fsck:?}");
            assert!(
                !String::from_utf8_lossy(&fsck.stdout).contains("/stress"),
                "{fsck:?}"
            );
        }
        let clean = Command::new(env!("CARGO_BIN_EXE_cpf"))
            .current_dir(&dir.0)
            .args(["clean", "--apply"])
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .output()
            .unwrap();
        assert!(clean.status.success(), "{clean:?}");
        assert!(!job.exists());
        assert!(!dir.path("problems/A/stress").exists());
        return;
    }
    let id = "f-0123456789abcdef0123456789abcdef-0-0";
    let staged = job.join("failures").join(id);
    let published = dir.path("problems/A/stress/failures").join(id);
    assert_eq!(staged.exists(), !committed);
    assert_eq!(published.exists(), committed);
    assert_eq!(
        dir.path("problems/A/stress/failures").exists(),
        parents || committed
    );
    let path = if committed { &published } else { &staged };
    let manifest: toml_edit::DocumentMut = fs::read_to_string(path.join("failure.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(manifest["id"].as_str(), Some(id));
    for file in manifest["file"].as_array_of_tables().unwrap() {
        use sha2::{Digest, Sha256};
        let path = file["path"]
            .as_str()
            .unwrap()
            .split('/')
            .fold(path.clone(), |p, c| p.join(c));
        let bytes = fs::read(path).unwrap();
        assert_eq!(file["bytes"].as_str().unwrap(), bytes.len().to_string());
        assert_eq!(
            file["sha256"].as_str().unwrap(),
            format!("{:x}", Sha256::digest(&bytes))
        );
    }
    if committed {
        let listing = Command::new(env!("CARGO_BIN_EXE_cpf"))
            .current_dir(&dir.0)
            .args(["--problem", "A", "stress", "ls", "--json"])
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .output()
            .unwrap();
        assert!(listing.status.success(), "{listing:?}");
        let listing = cpforge::report::wire::read::read_json(&listing.stdout).unwrap();
        assert_eq!(listing["entries"].as_array().unwrap().len(), 1);
        assert_eq!(listing["entries"][0]["state"], "valid");
    }
    let lock = dir.lock();
    let guard = lock.acquire("recover stress crash").unwrap();
    assert!(guard.recovery_warning().is_none());
    drop(guard);
    // Job-side staging survives ordinary recovery, then pruning owns its removal.
    assert_eq!(staged.exists(), !committed);
    let cleaned = Command::new(env!("CARGO_BIN_EXE_cpf"))
        .current_dir(&dir.0)
        .args(["clean", "--apply"])
        .env_remove("CPF_STORAGE_CRASH_AT")
        .env_remove("CPF_STORAGE_PAUSE_AT")
        .output()
        .unwrap();
    assert!(cleaned.status.success(), "{cleaned:?}");
    assert!(!job.exists());
    let output = Command::new(env!("CARGO_BIN_EXE_cpf"))
        .current_dir(&dir.0)
        .args([
            "--problem",
            "A",
            "--config",
            "user.toml",
            "stress",
            "--seed",
            "1",
            "--iterations",
            "1",
        ])
        .env_remove("CPF_STORAGE_CRASH_AT")
        .env_remove("CPF_STORAGE_PAUSE_AT")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(!job.exists());
    assert_eq!(
        fs::read_dir(dir.path("problems/A/stress/failures"))
            .unwrap()
            .count(),
        if committed { 2 } else { 1 }
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn st_c02_complete_job_side_staging_survives_until_job_pruning() {
    stress_crash("stress.failure_staged", false, false);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn st_c03_empty_failure_parents_accept_the_next_publication() {
    stress_crash("stress.failure_parents", false, true);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn st_c04_publish_commit_leaves_complete_failure_outside_job() {
    stress_crash("dir_noclobber.renamed", true, true);
    stress_crash("stress.failure_published", true, true);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn st_c01_kill_during_live_candidate_leaves_only_an_inactive_prunable_job() {
    stress_crash("during_iteration", false, false);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn st_c05_kill_after_keep_persistence_preserves_records_without_failure_findings() {
    stress_crash("stress.iteration_persisted#1", false, false);
}

fn suppress_crash_artifacts() {
    #[cfg(unix)]
    {
        // Process-crash tests need no core file (which can be very large).
        let limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: limit is valid and only this helper's core limit is changed.
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_CORE, &limit) }, 0);
    }
    #[cfg(windows)]
    {
        // Suppress the OS crash dialog in unattended test runs.
        // SAFETY: changes only this helper process's error-reporting mode.
        unsafe {
            windows_sys::Win32::System::Diagnostics::Debug::SetErrorMode(
                windows_sys::Win32::System::Diagnostics::Debug::SEM_NOGPFAULTERRORBOX,
            );
        }
    }
}

fn submit_command(dir: &Directory) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
    command
        .current_dir(&dir.0)
        .args(["--config", "user.toml", "--problem", "p"])
        .env_remove("CPF_STORAGE_CRASH_AT")
        .env_remove("CPF_STORAGE_PAUSE_AT");
    command
}

fn submit_snapshot(
    root: &std::path::Path,
) -> std::collections::BTreeMap<std::path::PathBuf, Option<Vec<u8>>> {
    let mut result = std::collections::BTreeMap::new();
    if !root.exists() {
        return result;
    }
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let name = std::path::PathBuf::from(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            result.insert(name.clone(), None);
            for (tail, bytes) in submit_snapshot(&entry.path()) {
                result.insert(name.join(tail), bytes);
            }
        } else {
            result.insert(name, Some(fs::read(entry.path()).unwrap()));
        }
    }
    result
}

#[test]
fn source_copy_crash_states_recover_without_mutating_surviving_versions() {
    let baseline = submit_fixture();
    assert!(
        submit_command(&baseline)
            .arg("submit-prep")
            .output()
            .unwrap()
            .status
            .success()
    );
    let current: toml_edit::DocumentMut =
        fs::read_to_string(baseline.path(".cpforge/submit/p/current"))
            .unwrap()
            .parse()
            .unwrap();
    let baseline = normalized_submission(
        &baseline
            .path(".cpforge/submit/p")
            .join(current["version"].as_str().unwrap()),
    );
    for initial in [false, true] {
        for point in [
            "submit.staging_created",
            "submit.staged",
            "dir_noclobber.renamed",
            "submit.version_published",
            "submit.current_validated",
            "submit.current_replaced",
        ] {
            let dir = submit_fixture();
            let parent = dir.path(".cpforge/submit/p");
            let current = parent.join("current");
            if initial {
                assert!(
                    submit_command(&dir)
                        .arg("submit-prep")
                        .output()
                        .unwrap()
                        .status
                        .success()
                );
            }
            let before = submit_snapshot(&parent);
            let problems = submit_snapshot(&dir.path("problems"));
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "submit_crash_driver", "--nocapture"])
                .env("CPF_STORAGE_HELPER_ROOT", &dir.0)
                .env("CPF_STORAGE_CRASH_AT", point)
                .output()
                .unwrap();
            assert!(output.status.success(), "{point}: {output:?}");
            let after = submit_snapshot(&parent);
            for (path, bytes) in &before {
                if path == std::path::Path::new("current") && point == "submit.current_replaced" {
                    continue;
                }
                assert_eq!(after.get(path), Some(bytes), "{point}: {path:?}");
            }
            assert_eq!(submit_snapshot(&dir.path("problems")), problems);
            let out = submit_command(&dir)
                .args(["status", "--json"])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            let status: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(
                status["problems"][0]["submit"]["state"],
                if initial || point == "submit.current_replaced" {
                    "current"
                } else {
                    "none"
                }
            );
            let survivor = if current.exists() {
                let doc: toml_edit::DocumentMut =
                    fs::read_to_string(&current).unwrap().parse().unwrap();
                Some(doc["version"].as_str().unwrap().to_owned())
            } else {
                None
            };
            let survivor_bytes = survivor
                .as_ref()
                .map(|id| submit_snapshot(&parent.join(id)));
            let clean = submit_command(&dir)
                .args(["clean", "--apply"])
                .output()
                .unwrap();
            assert!(clean.status.success(), "{clean:?}");
            let names: Vec<_> = if parent.exists() {
                fs::read_dir(&parent)
                    .unwrap()
                    .map(|e| e.unwrap().file_name())
                    .collect()
            } else {
                vec![]
            };
            assert_eq!(
                names.len(),
                if survivor.is_some() { 2 } else { 0 },
                "{point}: {names:?}"
            );
            if let Some(id) = &survivor {
                assert_eq!(normalized_submission(&parent.join(id)), baseline);
                assert_eq!(submit_snapshot(&parent.join(id)), survivor_bytes.unwrap());
            }
            assert_eq!(submit_snapshot(&dir.path("problems")), problems);
            assert!(
                !dir.path(".cpforge/staging").exists()
                    || fs::read_dir(dir.path(".cpforge/staging"))
                        .unwrap()
                        .next()
                        .is_none()
            );
            if parent.exists() {
                assert_no_temps(&parent);
            }
            let fsck = submit_command(&dir).arg("fsck").output().unwrap();
            assert!(fsck.status.success(), "{fsck:?}");
            assert!(
                !String::from_utf8_lossy(&fsck.stdout).contains(".cpforge/submit"),
                "{fsck:?}"
            );
        }
    }
}

#[test]
#[ignore]
fn submit_crash_driver() {
    let Some(root) = std::env::var_os("CPF_STORAGE_HELPER_ROOT") else {
        return;
    };
    suppress_crash_artifacts();
    let point = std::env::var("CPF_STORAGE_CRASH_AT").unwrap();
    let args: &[&str] = if std::env::var_os("CPF_STORAGE_SUBMIT_CRASH_CLEAN").is_some() {
        &["clean", "--apply"]
    } else {
        &["submit-prep"]
    };
    let out = Command::new(env!("CARGO_BIN_EXE_cpf"))
        .current_dir(root)
        .args(["--config", "user.toml", "--problem", "p"])
        .args(args)
        .env("CPF_STORAGE_CRASH_AT", &point)
        .output()
        .unwrap();
    assert_aborted(&out, &point);
}

fn submit_fixture() -> Directory {
    let dir = Directory::new();
    fs::create_dir_all(dir.path("problems/p")).unwrap();
    fs::write(
        dir.path("cpforge.toml"),
        "schema=1\ndefault_language='cpp'\n",
    )
    .unwrap();
    fs::write(dir.path("user.toml"), "schema=1\n").unwrap();
    fs::write(dir.path("problems/p/problem.toml"), "schema=1\n[problem]\nid='local:p'\nkind='batch'\n[config]\nlanguage='cpp'\nsources=['main.cpp']\n").unwrap();
    fs::write(dir.path("problems/p/main.cpp"), "source\n").unwrap();
    dir
}

fn normalized_submission(
    root: &std::path::Path,
) -> std::collections::BTreeMap<std::path::PathBuf, Option<Vec<u8>>> {
    let mut snapshot = submit_snapshot(root);
    let mut manifest: toml_edit::DocumentMut = fs::read_to_string(root.join("manifest.toml"))
        .unwrap()
        .parse()
        .unwrap();
    manifest["id"] = toml_edit::value("<id>");
    manifest["created_at"] = toml_edit::value("<time>");
    snapshot.insert(
        std::path::PathBuf::from("manifest.toml"),
        Some(manifest.to_string().into_bytes()),
    );
    snapshot
}

#[test]
fn source_copy_clean_crash_recovers_reclamation_and_keeps_current() {
    let dir = submit_fixture();
    for _ in 0..2 {
        assert!(
            submit_command(&dir)
                .arg("submit-prep")
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let parent = dir.path(".cpforge/submit/p");
    let current: toml_edit::DocumentMut = fs::read_to_string(parent.join("current"))
        .unwrap()
        .parse()
        .unwrap();
    let version = parent.join(current["version"].as_str().unwrap());
    let before = submit_snapshot(&version);
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "submit_crash_driver", "--nocapture"])
        .env("CPF_STORAGE_HELPER_ROOT", &dir.0)
        .env("CPF_STORAGE_CRASH_AT", "submit_clean.renamed")
        .env("CPF_STORAGE_SUBMIT_CRASH_CLEAN", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(
        submit_command(&dir)
            .args(["clean", "--apply"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(submit_snapshot(&version), before);
    assert_eq!(fs::read_dir(parent).unwrap().count(), 2);
}
