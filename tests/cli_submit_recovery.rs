//! Storage-only external-directory recovery also runs on Windows.
#[allow(dead_code)]
mod storage_support;

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use cpforge::storage::job::{Epoch, JobRecord, ProbeOutcome, probe};
use storage_support::Directory;

const JOB: &str = "20261124153012345-0123456789abcdef";
const NAME: &str = "cpforge-submit-0123456789abcdef0123456789abcdef";
const TOKEN: &str = "fedcba9876543210fedcba9876543210";

struct Recovery {
    workspace: Directory,
    base: Directory,
    name: String,
}
impl Recovery {
    fn new() -> Self {
        let fixture = Self {
            workspace: Directory::new(),
            base: Directory::new(),
            name: NAME.into(),
        };
        fs::write(fixture.workspace.path("cpforge.toml"), "schema=1\n").unwrap();
        fs::write(fixture.workspace.path("user.toml"), "schema=1\n").unwrap();
        let job = fixture.job();
        fs::create_dir_all(job.join("submit")).unwrap();
        fs::write(job.join("lease"), "").unwrap();
        fs::write(
            job.join("job.toml"),
            JobRecord {
                epoch: Epoch::parse("0123456789abcdef0123456789abcdef").unwrap(),
                n: 0,
            }
            .encode(),
        )
        .unwrap();
        fs::create_dir(fixture.external()).unwrap();
        fs::write(
            fixture.external().join(".cpforge-submit"),
            format!("{TOKEN}\n{JOB}\n"),
        )
        .unwrap();
        fs::write(fixture.external().join("payload"), "kept bytes\n").unwrap();
        fixture.record("schema=1\n");
        fixture
    }
    #[cfg(all(
        feature = "storage-test-hooks",
        any(target_os = "linux", target_os = "macos")
    ))]
    fn crashed() -> Self {
        let mut f = Self::new();
        fs::remove_dir_all(f.job()).unwrap();
        fs::remove_dir_all(f.external()).unwrap();
        // A real stage job must enter through ordinary sequence admission.
        fs::write(
            f.workspace.path(".cpforge/job-seq"),
            "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
        )
        .unwrap();
        let problem = f.workspace.path("problems/p");
        fs::create_dir_all(problem.join("tests")).unwrap();
        fs::write(problem.join("problem.toml"), "schema=1\n[problem]\nid='local:p'\nkind='batch'\n[config]\nlanguage='python'\nsources=['main.py']\n").unwrap();
        fs::write(problem.join("main.py"), "print(int(input()) * 2)\n").unwrap();
        let mut catalog = String::from("schema=1\n");
        for i in 1..=3 {
            fs::write(
                problem.join("tests").join(format!("t{i}.in")),
                format!("{i}\n"),
            )
            .unwrap();
            fs::write(
                problem.join("tests").join(format!("t{i}.ans")),
                format!("{}\n", i * 2),
            )
            .unwrap();
            catalog.push_str(&format!("[[test]]\nid='t{i}'\ninput='tests/t{i}.in'\nanswer='tests/t{i}.ans'\norigin='custom'\nenabled=true\n"));
        }
        fs::write(problem.join("tests.toml"), catalog).unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("submit")
            .join("distill.py");
        let script = toml_edit::Value::from(script.to_str().unwrap());
        let base = toml_edit::Value::from(f.base.0.to_str().unwrap());
        fs::write(f.workspace.path("cpforge.toml"), format!("schema=1\ndefault_language='python'\n[submit]\ntest_dir={base}\n[languages.python.submit]\nargv=['python3',{script},'-o','{{submit_file}}','{{solution_sources}}']\n")).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_cpf"))
            .current_dir(&f.workspace.0)
            .arg("--config")
            .arg(f.workspace.path("user.toml"))
            .args(["--problem", "p", "submit-prep", "--json"])
            .env("CPF_STORAGE_CRASH_AT", "submit.external_marked")
            .env("CPF_STORAGE_FIXED_JOB_ID", JOB)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let output = finish(child);
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("CPF-CRASH-AT submit.external_marked"),
            "{output:?}"
        );
        let record: toml_edit::DocumentMut =
            fs::read_to_string(f.job().join("submit").join("external.toml"))
                .unwrap()
                .parse()
                .unwrap();
        f.name = record["name"].as_str().unwrap().into();
        assert!(f.external().join(".cpforge-submit").is_file());
        f
    }
    fn job(&self) -> PathBuf {
        self.workspace.path(".cpforge/runs").join(JOB)
    }
    fn external(&self) -> PathBuf {
        self.base.path(&self.name)
    }
    fn record(&self, header: &str) {
        let base = toml_edit::Value::from(self.base.0.to_str().unwrap());
        fs::write(
            self.job().join("submit").join("external.toml"),
            format!("{header}base={{text={base}}}\nname='{NAME}'\ntoken='{TOKEN}'\njob='{JOB}'\n"),
        )
        .unwrap();
    }
    fn run(&self, args: &[&str]) -> Output {
        let child = Command::new(env!("CARGO_BIN_EXE_cpf"))
            .current_dir(&self.workspace.0)
            .arg("--config")
            .arg(self.workspace.path("user.toml"))
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let output = finish(child);
        assert!(output.status.success(), "{output:?}");
        output
    }
}

fn finish(mut child: std::process::Child) -> Output {
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut b = Vec::new();
        stdout.read_to_end(&mut b).unwrap();
        b
    });
    let err = std::thread::spawn(move || {
        let mut b = Vec::new();
        stderr.read_to_end(&mut b).unwrap();
        b
    });
    let until = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            panic!("recovery subprocess watchdog");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    Output {
        status,
        stdout: out.join().unwrap(),
        stderr: err.join().unwrap(),
    }
}

fn snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, files);
            } else {
                files.push((
                    path.strip_prefix(root).unwrap().into(),
                    // Empty lease bytes can be compared without a read handle
                    // overlapping the helper's Windows byte-range lock.
                    if fs::metadata(&path).unwrap().len() == 0 {
                        Vec::new()
                    } else {
                        fs::read(path).unwrap()
                    },
                ));
            }
        }
    }
    let mut files = Vec::new();
    walk(root, root, &mut files);
    files.sort();
    files
}

#[test]
fn fsck_reports_external_states_and_never_removes_them() {
    for state in ["absent", "present and marked", "unmarked", "foreign"] {
        let f = Recovery::new();
        match state {
            "absent" => fs::remove_dir_all(f.external()).unwrap(),
            "unmarked" => fs::remove_file(f.external().join(".cpforge-submit")).unwrap(),
            "foreign" => {
                fs::write(f.external().join(".cpforge-submit"), "another token\n").unwrap()
            }
            _ => {}
        }
        for apply in [false, true] {
            let before = f.external().exists().then(|| snapshot(&f.external()));
            let args = if apply {
                vec!["fsck", "--apply"]
            } else {
                vec!["fsck"]
            };
            let output = f.run(&args);
            let text = String::from_utf8(output.stdout).unwrap();
            assert!(text.contains("external.toml: valid"), "{text}");
            assert!(text.contains(&format!("{NAME}: {state}")), "{text}");
            assert_eq!(
                f.external().exists().then(|| snapshot(&f.external())),
                before
            );
            assert!(f.job().join("submit").join("external.toml").exists());
        }
    }
}

#[test]
fn clean_removes_only_proven_external_directories_and_reports_lost_pointers_once() {
    for state in [
        "absent",
        "marked",
        "unmarked_empty",
        "unmarked_full",
        "foreign",
        "malformed",
    ] {
        let f = Recovery::new();
        match state {
            "absent" => fs::remove_dir_all(f.external()).unwrap(),
            "unmarked_empty" => {
                fs::remove_file(f.external().join(".cpforge-submit")).unwrap();
                fs::remove_file(f.external().join("payload")).unwrap();
            }
            "unmarked_full" => fs::remove_file(f.external().join(".cpforge-submit")).unwrap(),
            "foreign" => fs::write(f.external().join(".cpforge-submit"), "wrong token\n").unwrap(),
            "malformed" => f.record("schema=1\nunknown=true\n"),
            _ => {}
        }
        let before = f.external().exists().then(|| snapshot(&f.external()));
        f.run(&["clean"]);
        assert!(f.job().exists());
        assert_eq!(
            f.external().exists().then(|| snapshot(&f.external())),
            before
        );
        let output = f.run(&["clean", "--apply"]);
        assert!(!f.job().exists());
        let kept = !["absent", "marked"].contains(&state);
        assert_eq!(f.external().exists(), kept, "{state}");
        if kept {
            assert_eq!(snapshot(&f.external()), before.unwrap());
            let finding = if state == "malformed" {
                "test_dir_lost"
            } else {
                "test_dir_kept"
            };
            let text = String::from_utf8(output.stdout).unwrap();
            assert_eq!(text.matches(finding).count(), 1, "{text}");
        }
        let again = f.run(&["clean", "--apply"]);
        assert!(
            !String::from_utf8(again.stdout)
                .unwrap()
                .contains("test_dir_")
        );
        assert_eq!(f.external().exists(), kept);
    }
}

#[test]
fn newer_and_unreadable_external_records_keep_the_only_recovery_pointer() {
    for newer in [true, false] {
        let f = Recovery::new();
        if newer {
            f.record("schema=2\n");
        } else {
            // Portable unreadable record: a directory cannot be a record file.
            let path = f.job().join("submit").join("external.toml");
            fs::remove_file(&path).unwrap();
            fs::create_dir(path).unwrap();
        }
        let job = snapshot(&f.job());
        let external = snapshot(&f.external());
        let output = f.run(&["clean", "--apply"]);
        assert_eq!(snapshot(&f.job()), job, "{output:?}");
        assert_eq!(snapshot(&f.external()), external);
        let output = f.run(&["fsck", "--apply"]);
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(
            text.contains(if newer {
                "too_new: schema 2"
            } else {
                "unreadable"
            }),
            "{text}"
        );
        assert_eq!(snapshot(&f.external()), external);
    }
}

#[cfg(unix)]
#[test]
fn recovery_never_follows_links_in_the_external_base_directory_or_marker() {
    use std::os::unix::fs::symlink;
    for part in ["base", "directory", "marker"] {
        let f = Recovery::new();
        let saved = Directory::new();
        let original = match part {
            "base" => f.base.0.clone(),
            "directory" => f.external(),
            _ => f.external().join(".cpforge-submit"),
        };
        let destination = saved.path("original");
        fs::rename(&original, &destination).unwrap();
        symlink(&destination, &original).unwrap();
        let output = f.run(&["clean", "--apply"]);
        assert_eq!(
            String::from_utf8(output.stdout)
                .unwrap()
                .matches("test_dir_kept")
                .count(),
            1
        );
        assert!(!f.job().exists());
        assert!(
            fs::symlink_metadata(&original)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(destination.exists());
        // Remove the test link before Directory's teardown of the moved base.
        fs::remove_file(original).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn unreadable_external_record_is_retried_after_permissions_are_restored() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("permission refusal fixture skipped for root");
        return;
    }
    let f = Recovery::new();
    let path = f.job().join("submit").join("external.toml");
    let external = snapshot(&f.external());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    let output = f.run(&["clean", "--apply"]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("unreadable record"));
    assert!(f.job().exists());
    assert_eq!(snapshot(&f.external()), external);
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    f.run(&["clean", "--apply"]);
    assert!(!f.job().exists());
    assert!(!f.external().exists());
}

#[cfg(target_os = "linux")]
#[test]
fn raw_byte_external_base_is_recovered_losslessly() {
    use std::ffi::OsString;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let f = Recovery::new();
    fs::remove_dir_all(f.external()).unwrap();
    let base = f.base.0.join(OsString::from_vec(b"base-\xff".to_vec()));
    let external = base.join(NAME);
    fs::create_dir_all(&external).unwrap();
    fs::write(
        external.join(".cpforge-submit"),
        format!("{TOKEN}\n{JOB}\n"),
    )
    .unwrap();
    fs::write(external.join("payload"), "own bytes").unwrap();
    let raw = cpforge::report::wire::base64(base.as_os_str().as_bytes());
    fs::write(
        f.job().join("submit").join("external.toml"),
        format!(
            "schema=1\nbase={{bytes_b64='{raw}'}}\nname='{NAME}'\ntoken='{TOKEN}'\njob='{JOB}'\n"
        ),
    )
    .unwrap();
    let output = f.run(&["fsck"]);
    assert!(String::from_utf8_lossy(&output.stdout).contains("present and marked"));
    f.run(&["clean", "--apply"]);
    assert!(!f.job().exists());
    assert!(!external.exists());
    assert!(base.is_dir());
}

#[test]
fn independent_lease_holder_protects_job_and_external_bytes_until_release() {
    use std::io::{BufRead, BufReader};
    #[cfg(all(
        feature = "storage-test-hooks",
        any(target_os = "linux", target_os = "macos")
    ))]
    let f = Recovery::crashed();
    #[cfg(not(all(
        feature = "storage-test-hooks",
        any(target_os = "linux", target_os = "macos")
    )))]
    let f = Recovery::new();
    let mut helper = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "external_lease_holder",
            "--nocapture",
        ])
        .env("CPF_EXTERNAL_LEASE_JOB", f.job())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = helper.stdout.take().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line.contains("EXTERNAL-LEASE-HELD") {
                break;
            }
            line.clear();
        }
        send.send(reader.into_inner()).unwrap();
    });
    let result = receive.recv_timeout(Duration::from_secs(10));
    if result.is_err() {
        let _ = helper.kill();
        let _ = helper.wait();
    }
    helper.stdout = Some(result.expect("lease helper watchdog"));
    reader.join().unwrap();
    let job = snapshot(&f.job());
    let external = snapshot(&f.external());
    f.run(&["clean", "--apply"]);
    assert_eq!(snapshot(&f.job()), job);
    assert_eq!(snapshot(&f.external()), external);
    helper.stdin.take().unwrap().write_all(b"x").unwrap();
    assert!(finish(helper).status.success());
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        match probe(f.job()) {
            ProbeOutcome::Acquired(lock) => {
                drop(lock);
                break;
            }
            ProbeOutcome::Held if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(10))
            }
            other => panic!("lease did not release: {other:?}"),
        }
    }
    f.run(&["clean", "--apply"]);
    assert!(!f.job().exists());
    assert!(!f.external().exists());
}

#[test]
#[ignore = "independent lease holder subprocess"]
fn external_lease_holder() {
    let path = PathBuf::from(std::env::var_os("CPF_EXTERNAL_LEASE_JOB").unwrap());
    let ProbeOutcome::Acquired(lock) = probe(path) else {
        panic!("expected free lease")
    };
    println!("EXTERNAL-LEASE-HELD");
    std::io::stdout().flush().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut b = [0];
        send.send(std::io::stdin().read_exact(&mut b)).unwrap();
    });
    receive
        .recv_timeout(Duration::from_secs(30))
        .unwrap()
        .unwrap();
    drop(lock);
}

#[cfg(feature = "storage-test-hooks")]
fn paused_removal(f: &Recovery, point: &'static str) -> std::process::Child {
    let barriers = f.workspace.path("barriers");
    fs::create_dir(&barriers).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_cpf"))
        .current_dir(&f.workspace.0)
        .arg("--config")
        .arg(f.workspace.path("user.toml"))
        .args(["clean", "--apply"])
        .env("CPF_STORAGE_PAUSE_AT", point)
        .env("CPF_STORAGE_BARRIER_DIR", barriers)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line.trim() == format!("CPF-PAUSED {point}") {
                break;
            }
            line.clear();
        }
        // Preserve any bytes read beyond the notification in this buffer.
        send.send(reader).unwrap();
    });
    let result = receive.recv_timeout(Duration::from_secs(10));
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let buffered = result.expect("external removal barrier watchdog");
    assert!(
        buffered.buffer().is_empty(),
        "unexpected output after pause"
    );
    child.stdout = Some(buffered.into_inner());
    reader.join().unwrap();
    child
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn removal_never_deletes_a_replacement_after_proving_the_original_marker() {
    for point in ["submit.external_proven", "submit.external_walk_opened"] {
        for swap_base in [false, true] {
            for link in [false, true] {
                #[cfg(windows)]
                let _ = link;
                let f = Recovery::new();
                let moved = Directory::new();
                let foreign = Directory::new();
                fs::write(foreign.path("sentinel"), "unrelated bytes\n").unwrap();
                let before = snapshot(&foreign.0);
                #[cfg(unix)]
                let original = snapshot(&f.external());
                let child = paused_removal(&f, point);
                let external = f.external();
                let replace = if swap_base { &f.base.0 } else { &external };
                let saved = moved.path("owned");
                let renamed = fs::rename(replace, &saved);
                #[cfg(unix)]
                renamed.unwrap();
                #[cfg(windows)]
                {
                    // Open ancestors and D deny delete sharing. A swap at
                    // either boundary must fail while their handles are live.
                    assert!(renamed.is_err(), "pinned external directory was renamed");
                    fs::write(
                        f.workspace
                            .path("barriers")
                            .join(format!("{point}.release")),
                        "",
                    )
                    .unwrap();
                    let output = finish(child);
                    assert!(output.status.success(), "{output:?}");
                    assert!(!f.external().exists());
                    assert_eq!(snapshot(&foreign.0), before);
                    continue;
                }
                #[cfg(unix)]
                {
                    if link {
                        std::os::unix::fs::symlink(&foreign.0, replace).unwrap();
                    } else {
                        fs::create_dir(replace).unwrap();
                        fs::write(replace.join("sentinel"), "replacement bytes\n").unwrap();
                        // Nested entries ensure this exercises traversal too.
                        fs::create_dir(replace.join("nested")).unwrap();
                        fs::write(replace.join("nested").join("payload"), "keep\n").unwrap();
                    }
                    let replacement = snapshot(replace);
                    fs::write(
                        f.workspace
                            .path("barriers")
                            .join(format!("{point}.release")),
                        "",
                    )
                    .unwrap();
                    let output = finish(child);
                    assert!(output.status.success(), "{output:?}");
                    assert_eq!(snapshot(&foreign.0), before);
                    assert_eq!(snapshot(replace), replacement);
                    let owned = if swap_base {
                        saved.join(&f.name)
                    } else {
                        saved.clone()
                    };
                    // Replacing just D is refused before traversal. A moved
                    // B still grants access to its original child.
                    if point == "submit.external_proven" && !swap_base {
                        assert_eq!(snapshot(&owned), original);
                    }
                    if link {
                        fs::remove_file(replace).unwrap();
                    } else {
                        fs::remove_dir_all(replace).unwrap();
                    }
                    fs::rename(saved, replace).unwrap();
                }
            }
        }
    }
}
