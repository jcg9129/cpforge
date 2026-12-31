//! Portable readers use hand-made, Linux-origin metadata and start no jobs.
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use cpforge::report::wire;
use serde_json::Value;
use toml_edit::{DocumentMut, value};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "stress-readers-{}",
                cpforge::build::BuildId::generate().unwrap()
            ));
        fs::create_dir_all(&root).unwrap();
        let f = Self(cpforge::storage::paths::plain(
            &fs::canonicalize(root).unwrap(),
        ));
        f.write("cpforge.toml", "schema = 1\n");
        f.write("user.toml", "schema = 1\n");
        f.write(
            ".cpforge/job-seq",
            "schema = 1\nepoch = 'ffffffffffffffffffffffffffffffff'\nnext = '0'\n",
        );
        for name in ["A", "B", "C"] {
            f.write(
                &format!("problems/{name}/problem.toml"),
                format!(
                    "schema = 1\n[problem]\nid = 'local:{name}'\n[config]\nlanguage = 'python'\n"
                ),
            );
            f.write(&format!("problems/{name}/main.py"), "print(0)\n");
        }
        f
    }
    fn path(&self, relative: &str) -> PathBuf {
        relative.split('/').fold(self.0.clone(), |p, c| p.join(c))
    }
    fn write(&self, relative: &str, bytes: impl AsRef<[u8]>) {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn run(&self, args: &[&str], code: i32) -> Output {
        self.run_command(self.command(args), args, code)
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&self.0)
            .args(["--config", "user.toml"])
            .args(args)
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .env_remove("CPF_STORAGE_DELIVERY_FAULT")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
    fn run_command(&self, mut command: Command, args: &[&str], code: i32) -> Output {
        let mut child = command.spawn().unwrap();
        let stdout = child.stdout.take();
        let mut stderr = child.stderr.take().unwrap();
        let out = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut stdout) = stdout {
                stdout.read_to_end(&mut bytes).unwrap();
            }
            bytes
        });
        let err = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            stderr.read_to_end(&mut bytes).unwrap();
            bytes
        });
        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("reader watchdog: {args:?}");
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let output = Output {
            status,
            stdout: out.join().unwrap(),
            stderr: err.join().unwrap(),
        };
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        output
    }
    fn listing(&self) -> Value {
        let output = self.run(&["stress", "ls", "--problem", "A", "--json"], 0);
        assert!(String::from_utf8_lossy(&output.stderr).contains("hashes are not verified"));
        let doc = wire::read::read_json(&output.stdout).unwrap();
        assert_eq!(doc["document"], "stress_failures");
        assert_eq!(doc["schema"], 1);
        assert_eq!(doc["problem"], "local:A");
        doc
    }
    fn failure(&self, n: u64) -> PathBuf {
        let id = format!("f-0123456789abcdef0123456789abcdef-{n}-0");
        let path = self.path("problems/A/stress/failures").join(&id);
        fs::create_dir_all(&path).unwrap();
        // This is a Linux manifest even when the reader runs on Windows.
        let digest = "0".repeat(64);
        use sha2::{Digest, Sha256};
        let input_digest = format!("{:x}", Sha256::digest(b"x"));
        let manifest = format!(
            "schema = 1\nid = '{id}'\nproblem = 'local:A'\njob = '20261124101500123-0123456789abcdef'\ncreated_at = '2026-11-24T10:15:03.456Z'\ncpf_version = '0.3.0'\nos = 'linux'\narch = 'x86_64'\nshape = 'batch'\nclass = 'generator_failure'\nrole = 'generator'\nreason = 'nonzero_exit'\niteration = '0'\nstart_seed = '42'\ncheck_kind = 'compare'\nsource = '{digest}'\n[seeds]\ngenerator = '42'\n[[run]]\nrole = 'generator'\nstage = 'generator'\nargv = [{{utf8 = '/usr/bin/python3'}}, {{bytes_b64 = '/w=='}}]\nspec_sha256 = '{digest}'\nclass = 'nonzero_exit'\n[[build]]\nrole = 'candidate'\norigin = 'build_free'\ncontent_sha256 = '{digest}'\nomitted = 'too_large'\n[[build]]\nrole = 'generator'\norigin = 'build_free'\ncontent_sha256 = '{digest}'\nomitted = 'io'\n[[file]]\npath = 'input'\nbytes = '1'\nsha256 = '{input_digest}'\n"
        );
        fs::write(path.join("failure.toml"), manifest).unwrap();
        fs::write(path.join("input"), b"x").unwrap();
        path
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn edit(path: &Path, change: impl FnOnce(&mut DocumentMut)) {
    let path = path.join("failure.toml");
    let mut doc: DocumentMut = fs::read_to_string(&path).unwrap().parse().unwrap();
    change(&mut doc);
    // Cloned tables can retain positions from another document, and tables
    // render in position order: renumber every table in its current order,
    // which keeps admission and build order.
    let mut position = 1;
    for (_, item) in doc.iter_mut() {
        match item {
            toml_edit::Item::Table(table) => {
                table.set_position(position);
                position += 1;
            }
            toml_edit::Item::ArrayOfTables(tables) => {
                for table in tables.iter_mut() {
                    table.set_position(position);
                    position += 1;
                }
            }
            _ => {}
        }
    }
    fs::write(path, doc.to_string()).unwrap();
}
fn states(doc: &Value) -> BTreeMap<String, String> {
    doc["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["name"]["head"]["utf8"].as_str().unwrap().to_owned(),
                e["state"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}
fn link_file(target: &Path, path: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, path).unwrap();
        true
    }
    #[cfg(windows)]
    {
        match std::os::windows::fs::symlink_file(target, path) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => false,
            Err(e) => panic!("symlink: {e}"),
        }
    }
}

#[test]
fn st_f13_linux_metadata_is_readable_without_lock_or_configuration_on_every_os() {
    let f = Fixture::new();
    assert!(f.listing()["entries"].as_array().unwrap().is_empty());
    f.failure(0);
    f.write("cpforge.toml", "schema = 1\n[invalid\n");
    let lock = cpforge::storage::WorkspaceLock::new(&f.0).unwrap();
    let _guard = lock.acquire("hold during reader").unwrap();
    let doc = f.listing();
    assert_eq!(doc["entries_dropped"], 0);
    let e = &doc["entries"][0];
    assert_eq!(e["state"], "valid");
    assert!(e["detail"].is_null());
    assert_eq!(e["class"], "generator_failure");
    assert_eq!(e["role"], "generator");
    assert_eq!(e["iteration"], "0");
    assert_eq!(e["seed"], "42");
    assert_eq!(e["shape"], "batch");
    assert_eq!(e["created_at"], "2026-11-24T10:15:03.456Z");
    assert_eq!(e["binaries"], "none");
    let output = f.run(&["--problem", "A", "stress", "ls"], 0);
    let human = String::from_utf8(output.stdout).unwrap();
    assert_eq!(human.lines().count(), 1);
    for token in [
        "valid",
        "generator_failure",
        "nonzero_exit",
        "role=generator",
        "iteration=0",
        "seed=42",
        "shape=batch",
        "binaries=none",
    ] {
        assert!(human.contains(token), "{human}");
    }
    assert!(!f.path(".cpforge/runs").exists());
}

#[test]
fn st_f14_every_entry_is_classified_in_byte_order_without_payload_checks() {
    let f = Fixture::new();
    f.failure(0);
    f.write("problems/A/stress/failures/notes.txt", "notes");
    f.write(
        "problems/A/stress/failures/f-0123456789abcdef0123456789abcdef-1-0",
        "file",
    );
    fs::create_dir(f.path("problems/A/stress/failures/f-ABCDEF0123456789abcdef0123456789ab-0-0"))
        .unwrap();
    edit(&f.failure(2), |d| d["schema"] = value(2));
    fs::write(
        f.failure(3).join("failure.toml"),
        vec![b'x'; 1024 * 1024 + 1],
    )
    .unwrap();
    edit(&f.failure(4), |d| {
        d["id"] = value("f-0123456789abcdef0123456789abcdef-99-0")
    });
    edit(&f.failure(5), |d| d["unknown"] = value(true));
    edit(&f.failure(6), |d| {
        d["file"]
            .as_array_of_tables_mut()
            .unwrap()
            .get_mut(0)
            .unwrap()["path"] = value("../x")
    });
    let link = f.failure(7);
    fs::remove_file(link.join("failure.toml")).unwrap();
    let linked = link_file(
        &f.failure(0).join("failure.toml"),
        &link.join("failure.toml"),
    );
    if !linked {
        fs::remove_dir_all(&link).unwrap();
    }
    let doc = f.listing();
    let entries = doc["entries"].as_array().unwrap();
    let names = entries
        .iter()
        .map(|e| e["name"]["head"]["utf8"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.windows(2).all(|p| p[0].as_bytes() < p[1].as_bytes()));
    let mut counts = BTreeMap::new();
    for e in entries {
        *counts.entry(e["state"].as_str().unwrap()).or_insert(0) += 1;
        if e["state"] != "valid" {
            assert!(e["detail"].as_str().is_some());
            for field in [
                "id",
                "class",
                "role",
                "reason",
                "iteration",
                "seed",
                "shape",
                "created_at",
                "binaries",
            ] {
                assert!(e[field].is_null());
            }
        }
    }
    assert_eq!(counts["valid"], 1);
    assert_eq!(counts["unexpected"], 3);
    assert_eq!(counts["too_new"], 1);
    assert_eq!(counts["malformed"], 4);
    if linked {
        assert_eq!(counts["unreadable"], 1);
    }
    let output = f.run(&["stress", "ls", "--problem", "A"], 0);
    let text = String::from_utf8(output.stdout).unwrap();
    let actual: Vec<_> = text
        .lines()
        .map(|line| {
            let (name, rest) = line.split_once(": ").unwrap();
            (
                name.to_owned(),
                rest.split_whitespace().next().unwrap().to_owned(),
            )
        })
        .collect();
    let mut expected = vec![(
        "\"f-0123456789abcdef0123456789abcdef-0-0\"".to_owned(),
        "valid".to_owned(),
    )];
    for (n, state) in [
        (1, "unexpected"),
        (2, "too_new"),
        (3, "malformed"),
        (4, "malformed"),
        (5, "malformed"),
        (6, "malformed"),
    ] {
        expected.push((
            format!("\"f-0123456789abcdef0123456789abcdef-{n}-0\""),
            state.to_owned(),
        ));
    }
    if linked {
        expected.push((
            "\"f-0123456789abcdef0123456789abcdef-7-0\"".into(),
            "unreadable".into(),
        ));
    }
    expected.push((
        "\"f-ABCDEF0123456789abcdef0123456789ab-0-0\"".into(),
        "unexpected".into(),
    ));
    expected.push(("\"notes.txt\"".into(), "unexpected".into()));
    assert_eq!(actual, expected);
}

#[test]
fn manifest_rules_are_schema_first_and_validate_nested_fields() {
    let f = Fixture::new();
    let mutations = [
        ("schema", value("1")),
        ("iteration", value("01")),
        ("start_seed", value("18446744073709551616")),
        ("problem", value("local:B")),
        ("job", value("bad")),
        ("source", value("A".repeat(64))),
        ("shape", value("unknown")),
        ("class", value("passed")),
        ("role", value("none")),
        ("reason", value("unknown")),
        ("check_kind", value("unknown")),
        ("created_at", value("2026-11-24")),
        ("answer", value("input")),
        ("judge", value(42)),
    ];
    for (n, (key, item)) in mutations.into_iter().enumerate() {
        edit(&f.failure(n as u64), |d| d[key] = item);
    }
    let path = f.failure(100);
    edit(&path, |d| {
        d["schema"] = value(2);
        d["unknown"] = value(true);
        d.remove("problem");
    });
    let path = f.failure(101);
    edit(&path, |d| {
        d.remove("schema");
    });
    let path = f.failure(102);
    edit(&path, |d| d["seeds"]["generator"] = value("43"));
    let path = f.failure(103);
    edit(&path, |d| {
        d["run"]
            .as_array_of_tables_mut()
            .unwrap()
            .get_mut(0)
            .unwrap()["extra"] = value(1)
    });
    let path = f.failure(104);
    edit(&path, |d| {
        d["build"]
            .as_array_of_tables_mut()
            .unwrap()
            .get_mut(0)
            .unwrap()["origin"] = value("unknown")
    });
    for n in 105..115 {
        edit(&f.failure(n), |d| match n {
            105 => {
                d["run"]
                    .as_array_of_tables_mut()
                    .unwrap()
                    .get_mut(0)
                    .unwrap()["stage"] = value("run")
            }
            106 => {
                d["run"]
                    .as_array_of_tables_mut()
                    .unwrap()
                    .get_mut(0)
                    .unwrap()["argv"] = value(toml_edit::Array::new())
            }
            107 => {
                let mut argv = toml_edit::Array::new();
                let mut native = toml_edit::InlineTable::new();
                native.insert("bytes_b64", toml_edit::Value::from("eA==")); // Eligible UTF-8 must use utf8.
                argv.push(toml_edit::Value::InlineTable(native));
                d["run"]
                    .as_array_of_tables_mut()
                    .unwrap()
                    .get_mut(0)
                    .unwrap()["argv"] = value(argv);
            }
            108 => {
                let run = d["run"]
                    .as_array_of_tables()
                    .unwrap()
                    .get(0)
                    .unwrap()
                    .clone();
                d["run"].as_array_of_tables_mut().unwrap().push(run);
            }
            109 => {
                d["build"]
                    .as_array_of_tables_mut()
                    .unwrap()
                    .get_mut(0)
                    .unwrap()["program"] = value("bin/candidate")
            }
            110 => {
                d["file"]
                    .as_array_of_tables_mut()
                    .unwrap()
                    .get_mut(0)
                    .unwrap()["bytes"] = value(1)
            }
            111 => {
                d["file"]
                    .as_array_of_tables_mut()
                    .unwrap()
                    .get_mut(0)
                    .unwrap()["sha256"] = value("A".repeat(64))
            }
            112 => {
                d["file"]
                    .as_array_of_tables_mut()
                    .unwrap()
                    .get_mut(0)
                    .unwrap()["path"] = value(format!("bin/candidate/{}", ["x"; 15].join("/")))
            }
            113 => {
                let build = d["build"]
                    .as_array_of_tables_mut()
                    .unwrap()
                    .get_mut(0)
                    .unwrap();
                build.remove("omitted");
                build["program"] = value("bin/candidate");
                let file = d["file"]
                    .as_array_of_tables_mut()
                    .unwrap()
                    .get_mut(0)
                    .unwrap();
                file["path"] = value("bin/candidate/X");
                let mut second = file.clone();
                second["path"] = value("bin/candidate/x");
                d["file"].as_array_of_tables_mut().unwrap().push(second);
            }
            114 => {
                let mut second = d["file"]
                    .as_array_of_tables()
                    .unwrap()
                    .get(0)
                    .unwrap()
                    .clone();
                second["path"] = value("err/generator");
                d["file"].as_array_of_tables_mut().unwrap().push(second); // Out of byte order.
            }
            _ => unreachable!(),
        });
    }
    let doc = f.listing();
    for (name, state) in states(&doc) {
        assert_eq!(
            state,
            if name.ends_with("-100-0") {
                "too_new"
            } else {
                "malformed"
            },
            "{name}"
        );
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Snapshot {
    bytes: Vec<u8>,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(windows)]
    identity: (u32, u64),
}
fn snapshot(root: &Path, out: &mut BTreeMap<PathBuf, Snapshot>) {
    let m = fs::symlink_metadata(root).unwrap();
    #[cfg(unix)]
    let linked = m.file_type().is_symlink();
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    };
    let bytes = if linked {
        wire::native_bytes(fs::read_link(root).unwrap().as_os_str())
    } else if m.is_file() {
        fs::read(root).unwrap()
    } else {
        Vec::new()
    };
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        (m.dev(), m.ino())
    };
    #[cfg(windows)]
    let identity = {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, GetFileInformationByHandle,
        };
        let file = fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(root)
            .unwrap();
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is live and info is writable for this call.
        assert_ne!(
            unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) },
            0
        );
        (
            info.dwVolumeSerialNumber,
            (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        )
    };
    out.insert(root.to_owned(), Snapshot { bytes, identity });
    if m.is_dir() && !linked {
        for entry in fs::read_dir(root).unwrap() {
            snapshot(&entry.unwrap().path(), out);
        }
    }
}

#[test]
fn st_f17_fsck_reports_only_metadata_findings_and_apply_preserves_user_trees() {
    let f = Fixture::new();
    f.failure(0); // Another epoch than job-seq is valid.
    let flipped = f.failure(1);
    fs::write(flipped.join("input"), b"y").unwrap();
    f.write("problems/A/stress/failures/notes.txt", "notes");
    f.write(
        "problems/A/stress/failures/f-0123456789abcdef0123456789abcdef-2-0",
        "file",
    );
    edit(&f.failure(3), |d| d["schema"] = value(2));
    edit(&f.failure(4), |d| d["unknown"] = value(1));
    fs::remove_file(f.failure(5).join("failure.toml")).unwrap();
    let linked = f.failure(6);
    fs::remove_file(linked.join("failure.toml")).unwrap();
    let has_link = link_file(
        &f.failure(0).join("failure.toml"),
        &linked.join("failure.toml"),
    );
    if !has_link {
        fs::remove_dir_all(linked).unwrap();
    }
    f.write("problems/B/stress", "blocked");
    fs::create_dir(f.path("problems/C/stress")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        f.path("problems/A/stress/failures"),
        f.path("problems/C/stress/failures"),
    )
    .unwrap();
    #[cfg(windows)]
    {
        // A junction requires no symlink privilege and is a reparse point too.
        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(f.path("problems/C/stress/failures"))
            .arg(f.path("problems/A/stress/failures"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    let mut before = BTreeMap::new();
    for p in ["A", "B", "C"] {
        snapshot(&f.path(&format!("problems/{p}/stress")), &mut before);
    }
    let output = f.run(&["fsck"], 0);
    let output = String::from_utf8(output.stdout).unwrap();
    let findings = output
        .lines()
        .filter(|l| {
            l.contains("/stress/")
                || l.contains("/stress:")
                || l.contains("\\stress\\")
                || l.contains("\\stress:")
        })
        .collect::<Vec<_>>();
    assert_eq!(findings.len(), if has_link { 8 } else { 7 }, "{output}");
    for (state, count) in [
        ("unexpected:", 2),
        ("too_new:", 1),
        ("malformed:", 1),
        ("missing:", 1),
        ("unreadable:", if has_link { 3 } else { 2 }),
    ] {
        assert_eq!(
            findings.iter().filter(|l| l.contains(state)).count(),
            count,
            "{output}"
        );
    }
    f.run(&["fsck", "--apply"], 0);
    let mut after = BTreeMap::new();
    for p in ["A", "B", "C"] {
        snapshot(&f.path(&format!("problems/{p}/stress")), &mut after);
    }
    assert_eq!(before, after);
}

#[test]
fn listing_errors_are_workspace_error_documents_and_do_not_admit_jobs() {
    let f = Fixture::new();
    for args in [
        vec!["stress", "ls", "--json"],
        vec!["--problem", "absent", "stress", "ls", "--json"],
    ] {
        let output = f.run(&args, 8);
        let doc = wire::read::read_json(&output.stdout).unwrap();
        assert_eq!(doc["document"], "error");
        assert_eq!(doc["command"], "stress");
        assert_eq!(doc["exit"], 8);
    }
    f.write("problems/A/problem.toml", "schema = 2\n");
    f.run(&["--problem", "A", "stress", "ls", "--json"], 8);
    assert!(!f.path(".cpforge/runs").exists());
}

#[test]
fn listing_caps_json_at_first_ten_thousand_and_counts_the_rest() {
    let f = Fixture::new();
    for n in 0..10_001 {
        f.write(&format!("problems/A/stress/failures/n{n:05}"), []);
    }
    let doc = f.listing();
    assert_eq!(doc["entries"].as_array().unwrap().len(), 10_000);
    assert_eq!(doc["entries_dropped"], 1);
    assert_eq!(doc["entries"][0]["name"]["head"]["utf8"], "n00000");
    assert_eq!(doc["entries"][9999]["name"]["head"]["utf8"], "n09999");
    let human = f.run(&["stress", "ls", "--problem", "A"], 0);
    assert_eq!(
        String::from_utf8(human.stdout).unwrap().lines().count(),
        10_001
    );
}

#[test]
fn manifest_size_boundary_and_non_regular_manifest_are_classified() {
    let f = Fixture::new();
    let exact = f.failure(0).join("failure.toml");
    let mut bytes = fs::read(&exact).unwrap();
    bytes.push(b'#');
    bytes.resize(1024 * 1024, b'x');
    fs::write(exact, bytes).unwrap();
    let directory = f.failure(1).join("failure.toml");
    fs::remove_file(&directory).unwrap();
    fs::create_dir(directory).unwrap();
    let doc = f.listing();
    assert_eq!(doc["entries"][0]["state"], "valid");
    assert_eq!(doc["entries"][1]["state"], "unreadable");
}

#[cfg(unix)]
#[test]
fn native_entry_names_are_lossless_and_manifest_fifos_never_block() {
    use std::os::unix::ffi::OsStringExt;
    let f = Fixture::new();
    let fifo = f.failure(0).join("failure.toml");
    fs::remove_file(&fifo).unwrap();
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: the path is terminated and owned for this call; mode is portable.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    // macOS-backed mounts can refuse non-UTF-8 names even on a Linux host.
    // Keep the FIFO assertions on every filesystem; exercise raw names where supported.
    let raw_name = cfg!(target_os = "linux")
        && match fs::write(
            f.path("problems/A/stress/failures")
                .join(std::ffi::OsString::from_vec(vec![0xff])),
            [],
        ) {
            Ok(()) => true,
            Err(error)
                if matches!(
                    error.raw_os_error(),
                    Some(libc::EILSEQ | libc::EACCES | libc::EINVAL)
                ) =>
            {
                false
            }
            Err(error) => panic!("raw filename fixture: {error}"),
        };
    let doc = f.listing();
    assert_eq!(doc["entries"][0]["state"], "unreadable");
    if raw_name {
        let last = &doc["entries"][1];
        assert_eq!(last["state"], "unexpected");
        assert_eq!(last["name"]["head"]["bytes_b64"], "/w==");
    }
    let human = f.run(&["stress", "ls", "--problem", "A"], 0);
    assert_eq!(
        String::from_utf8(human.stdout).unwrap().lines().count(),
        if raw_name { 2 } else { 1 }
    );
}

fn candidate_failure_with_answer(f: &Fixture, n: u64) -> PathBuf {
    use sha2::{Digest, Sha256};
    let path = f.failure(n);
    let digest = "0".repeat(64);
    let answer = b"answer\0\r\n";
    let answer_hash = format!("{:x}", Sha256::digest(answer));
    fs::create_dir(path.join("out")).unwrap();
    fs::write(path.join("out").join("brute"), answer).unwrap();
    edit(&path, |doc| {
        doc["class"] = value("candidate_failure");
        doc["role"] = value("candidate");
        doc["reason"] = value("token_mismatch");
        doc["answer"] = value("out/brute");
        doc["run"]
            .as_array_of_tables_mut()
            .unwrap()
            .get_mut(0)
            .unwrap()["class"] = value("exited_zero");
        for role in ["brute", "candidate"] {
            let extra: DocumentMut = format!("[[run]]\nrole = '{role}'\nstage = '{}'\nargv = [{{utf8 = 'python3'}}]\nspec_sha256 = '{digest}'\nclass = 'exited_zero'\n", if role == "candidate" { "run" } else { "brute" }).parse().unwrap();
            doc["run"].as_array_of_tables_mut().unwrap().push(
                extra["run"]
                    .as_array_of_tables()
                    .unwrap()
                    .get(0)
                    .unwrap()
                    .clone(),
            );
        }
        let extra: DocumentMut = format!("[[build]]\nrole = 'brute'\norigin = 'build_free'\ncontent_sha256 = '{digest}'\nomitted = 'io'\n[[file]]\npath = 'out/brute'\nbytes = '{}'\nsha256 = '{answer_hash}'\n", answer.len()).parse().unwrap();
        doc["build"].as_array_of_tables_mut().unwrap().push(
            extra["build"]
                .as_array_of_tables()
                .unwrap()
                .get(0)
                .unwrap()
                .clone(),
        );
        doc["file"].as_array_of_tables_mut().unwrap().push(
            extra["file"]
                .as_array_of_tables()
                .unwrap()
                .get(0)
                .unwrap()
                .clone(),
        );
    });
    path
}
fn failure_name(path: &Path) -> &str {
    path.file_name().unwrap().to_str().unwrap()
}
fn from_stress(f: &Fixture, path: &Path, code: i32) -> Output {
    f.run(
        &[
            "test",
            "add",
            "--problem",
            "A",
            "--from-stress",
            failure_name(path),
        ],
        code,
    )
}

#[test]
fn st_p09_from_stress_captures_answer_and_registers_under_the_lock_on_every_os() {
    let f = Fixture::new();
    let path = candidate_failure_with_answer(&f, 0);
    assert_eq!(f.listing()["entries"][0]["state"], "valid");
    let mut before = BTreeMap::new();
    snapshot(&f.path("problems/A/stress"), &mut before);
    let out = from_stress(&f, &path, 0);
    assert_eq!(out.stdout, b"stress-1\n");
    assert_eq!(
        fs::read(f.path("problems/A/tests/stress-1.in")).unwrap(),
        fs::read(path.join("input")).unwrap()
    );
    assert_eq!(
        fs::read(f.path("problems/A/tests/stress-1.ans")).unwrap(),
        fs::read(path.join("out").join("brute")).unwrap()
    );
    let catalog: DocumentMut = fs::read_to_string(f.path("problems/A/tests.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let entry = catalog["test"]
        .as_array_of_tables()
        .unwrap()
        .get(0)
        .unwrap();
    assert_eq!(entry["id"].as_str(), Some("stress-1"));
    assert_eq!(entry["origin"].as_str(), Some("stress"));
    assert_eq!(entry["answer"].as_str(), Some("tests/stress-1.ans"));
    let mut after = BTreeMap::new();
    snapshot(&f.path("problems/A/stress"), &mut after);
    assert_eq!(before, after);
    // A reserved catalog name, an occupied file and an occupied answer all
    // take a number, even when no answer is requested by this registration.
    f.write("problems/A/tests/stress-2.ans", "occupied");
    let before = fs::read(f.path("problems/A/tests.toml")).unwrap();
    let repeated = from_stress(&f, &path, 0);
    assert_eq!(repeated.stdout, b"stress-1\n");
    assert!(
        String::from_utf8_lossy(&repeated.stderr)
            .contains("already added as test stress-1; nothing added")
    );
    assert_eq!(fs::read(f.path("problems/A/tests.toml")).unwrap(), before);
    assert!(!f.path("problems/A/tests/stress-3.in").exists());
    f.write("problems/A/tests.toml", "schema=1\n");
    from_stress(&f, &path, 0);
    assert!(f.path("problems/A/tests/stress-3.in").is_file());
    assert!(f.path("problems/A/tests/stress-3.ans").is_file());
    assert!(!f.path(".cpforge/runs").exists());
}

#[test]
fn st_p10_oracle_and_interactive_failures_register_without_answers_on_every_os() {
    let f = Fixture::new();
    let path = candidate_failure_with_answer(&f, 0);
    edit(&path, |doc| {
        doc["class"] = value("oracle_failure");
        doc["role"] = value("brute");
        doc["reason"] = value("nonzero_exit");
        doc.as_table_mut().remove("answer");
        let runs = doc["run"].as_array_of_tables_mut().unwrap();
        // Keep generator and failing brute only.
        let generator = runs.get(0).unwrap().clone();
        let mut brute = runs.get(1).unwrap().clone();
        brute["class"] = value("nonzero_exit");
        runs.clear();
        runs.push(generator);
        runs.push(brute);
    });
    assert_eq!(f.listing()["entries"][0]["state"], "valid");
    from_stress(&f, &path, 0);
    assert_eq!(
        fs::read(f.path("problems/A/tests/stress-1.in")).unwrap(),
        b"x"
    );
    assert!(!f.path("problems/A/tests/stress-1.ans").exists());
    let interactive = f.failure(1);
    edit(&interactive, |doc| {
        doc["shape"] = value("interactive");
        doc["check_kind"] = value("interactive");
        doc["judge"] = value("0".repeat(64));
        // Interactive stress declares both an interactor and a brute, even
        // though this generator failure never admits either session.
        let builds = doc["build"].as_array_of_tables_mut().unwrap();
        let candidate = builds.get(0).unwrap().clone();
        let generator = builds.get(1).unwrap().clone();
        let mut interactor = generator.clone();
        interactor["role"] = value("interactor");
        let mut brute = generator.clone();
        brute["role"] = value("brute");
        builds.clear();
        for build in [candidate, interactor, generator, brute] {
            builds.push(build);
        }
    });
    assert_eq!(f.listing()["entries"][1]["state"], "valid");
    from_stress(&f, &interactive, 0);
    assert_eq!(
        fs::read(f.path("problems/A/tests/stress-2.in")).unwrap(),
        b"x"
    );
    assert!(!f.path("problems/A/tests/stress-2.ans").exists());
    let catalog: DocumentMut = fs::read_to_string(f.path("problems/A/tests.toml"))
        .unwrap()
        .parse()
        .unwrap();
    for entry in catalog["test"].as_array_of_tables().unwrap() {
        assert_eq!(entry["origin"].as_str(), Some("stress"));
        assert!(entry.get("answer").is_none());
    }
}

#[test]
fn st_p11_modified_or_missing_payloads_publish_nothing_on_every_os() {
    let f = Fixture::new();
    let path = candidate_failure_with_answer(&f, 0);
    assert_eq!(f.listing()["entries"][0]["state"], "valid");
    let manifest = fs::read(path.join("failure.toml")).unwrap();
    for bytes in [&b"y"[..], &b"longer"[..], &b""[..]] {
        fs::write(path.join("input"), bytes).unwrap();
        let out = from_stress(&f, &path, 8);
        assert!(String::from_utf8_lossy(&out.stderr).contains("mismatch"));
        assert!(!f.path("problems/A/tests").exists());
        assert!(!f.path("problems/A/tests.toml").exists());
    }
    fs::write(path.join("input"), b"x").unwrap();
    let answer = fs::read(path.join("out").join("brute")).unwrap();
    fs::write(path.join("out").join("brute"), b"edited").unwrap();
    from_stress(&f, &path, 8);
    assert!(!f.path("problems/A/tests").exists());
    fs::write(path.join("out").join("brute"), answer).unwrap();
    fs::remove_file(path.join("input")).unwrap();
    from_stress(&f, &path, 8);
    fs::create_dir(path.join("input")).unwrap();
    from_stress(&f, &path, 8);
    fs::remove_dir(path.join("input")).unwrap();
    if link_file(&f.path("problems/A/main.py"), &path.join("input")) {
        from_stress(&f, &path, 8);
        fs::remove_file(path.join("input")).unwrap();
    }
    fs::write(path.join("input"), b"x").unwrap();
    edit(&path, |doc| doc["schema"] = value(2));
    from_stress(&f, &path, 8);
    fs::write(path.join("failure.toml"), &manifest).unwrap();
    edit(&path, |doc| {
        doc["file"]
            .as_array_of_tables_mut()
            .unwrap()
            .get_mut(0)
            .unwrap()["path"] = value("../../../tests/x")
    });
    from_stress(&f, &path, 8);
    assert!(!f.path("problems/A/tests").exists());
    assert!(!f.path("problems/A/tests.toml").exists());
    assert!(!f.path(".cpforge/runs").exists());
}

#[test]
fn saved_failure_bytes_and_identities_survive_job_maintenance() {
    use cpforge::storage::job::{Epoch, JobLease, JobRecord};
    let f = Fixture::new();
    let failure = f.failure(0);
    let mut before = BTreeMap::new();
    snapshot(&failure, &mut before);
    let producer = f.path(".cpforge/runs/20261124101500123-0123456789abcdef");
    fs::create_dir_all(&producer).unwrap();
    fs::write(
        producer.join("job.toml"),
        JobRecord {
            epoch: Epoch::parse("0123456789abcdef0123456789abcdef").unwrap(),
            n: 0,
        }
        .encode(),
    )
    .unwrap();
    drop(JobLease::create_and_lock(producer.clone()).unwrap());
    f.run(&["clean", "--apply"], 0);
    assert!(!producer.exists());
    let mut after = BTreeMap::new();
    snapshot(&failure, &mut after);
    assert_eq!(after, before);
    #[cfg(not(windows))]
    {
        f.write("cpforge.toml", "schema=1\n[retention]\nkeep_jobs=1\n");
        f.run(&["--problem", "A", "run"], 0);
        let jobs: Vec<_> = fs::read_dir(f.path(".cpforge/runs"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(jobs.len(), 1);
        f.run(&["--problem", "A", "run"], 0);
        after.clear();
        snapshot(&failure, &mut after);
        assert_eq!(after, before);
        f.run(&["--problem", "A", "run"], 0);
        assert!(!jobs[0].exists());
        after.clear();
        snapshot(&failure, &mut after);
        assert_eq!(after, before);
    }
    #[cfg(windows)]
    {
        f.run(&["--problem", "A", "run"], 10);
        after.clear();
        snapshot(&failure, &mut after);
        assert_eq!(after, before);
    }
}

#[test]
fn listing_json_closed_stdout_exits_eleven() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "isolated_listing_json_closed_stdout",
            "--test-threads=1",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}

#[test]
#[ignore = "runs single-threaded through listing_json_closed_stdout_exits_eleven"]
fn isolated_listing_json_closed_stdout() {
    fn broken_stdout() -> Stdio {
        #[cfg(unix)]
        {
            use std::os::fd::FromRawFd;
            let mut handles = [-1; 2];
            // SAFETY: writable storage for both descriptors; this isolated test
            // owns them and drops the reader before creating the child.
            assert_eq!(unsafe { libc::pipe(handles.as_mut_ptr()) }, 0);
            unsafe {
                drop(fs::File::from_raw_fd(handles[0]));
                Stdio::from(fs::File::from_raw_fd(handles[1]))
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::FromRawHandle;
            use windows_sys::Win32::System::Pipes::CreatePipe;
            let mut reader = std::ptr::null_mut();
            let mut writer = std::ptr::null_mut();
            // SAFETY: writable outputs and default pipe attributes.
            assert_ne!(
                unsafe { CreatePipe(&mut reader, &mut writer, std::ptr::null(), 0) },
                0
            );
            // SAFETY: the two handles are distinct and exclusively owned here.
            unsafe {
                drop(fs::File::from_raw_handle(reader));
                Stdio::from(fs::File::from_raw_handle(writer))
            }
        }
    }
    let f = Fixture::new();
    f.failure(0);
    let mut before = BTreeMap::new();
    snapshot(&f.0, &mut before);
    let args = ["stress", "ls", "--problem", "A", "--json"];
    let mut command = f.command(&args);
    command.stdout(broken_stdout());
    let output = f.run_command(command, &args, 11);
    assert_eq!(output.stdout, b"");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("hashes are not verified"), "{stderr}");
    assert!(stderr.contains("cannot deliver machine output"), "{stderr}");
    #[cfg(feature = "storage-test-hooks")]
    {
        let mut command = f.command(&args);
        command.env("CPF_STORAGE_DELIVERY_FAULT", "delivery.write");
        let output = f.run_command(command, &args, 11);
        assert_eq!(output.stdout, b"");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("hashes are not verified"), "{stderr}");
        assert!(
            stderr.contains("injected delivery.write failure"),
            "{stderr}"
        );
    }
    let mut after = BTreeMap::new();
    snapshot(&f.0, &mut after);
    assert_eq!(after, before);
    assert!(!f.path(".cpforge/runs").exists());
    assert!(!f.path(".cpforge/lock").exists());
}

fn manifest_argv(parts: &[&str]) -> toml_edit::Item {
    let mut argv = toml_edit::Array::new();
    for part in parts {
        let mut native = toml_edit::InlineTable::new();
        native.insert("utf8", toml_edit::Value::from(*part));
        argv.push(toml_edit::Value::InlineTable(native));
    }
    toml_edit::Item::Value(toml_edit::Value::Array(argv))
}

/// A complete old-compatible original and child, with distinct payloads and an
/// extra attempt seed. The manifest's iteration stays the original's number.
fn saved_pair(f: &Fixture, sequence: u64, iteration: u64) -> (PathBuf, PathBuf) {
    let old = f.failure(sequence);
    let id = format!("f-0123456789abcdef0123456789abcdef-{sequence}-{iteration}");
    let original = old.with_file_name(&id);
    if original != old {
        fs::rename(old, &original).unwrap();
    }
    edit(&original, |doc| {
        doc["id"] = value(id.clone());
        doc["iteration"] = value(iteration.to_string());
        doc["start_seed"] = value("0");
        doc["seeds"]["generator"] = value(iteration.to_string());
        doc["size"] = value("100");
        doc["candidate_verdict"] = value("wrong_answer");
        doc["class"] = value("candidate_failure");
        doc["role"] = value("candidate");
        doc["reason"] = value("token_mismatch");
        doc["answer"] = value("out/brute");
        let runs = doc["run"].as_array_of_tables_mut().unwrap();
        runs.get_mut(0).unwrap()["class"] = value("exited_zero");
        runs.get_mut(0).unwrap()["argv"] =
            manifest_argv(&["/usr/bin/python3", "/gen.py", "100", &iteration.to_string()]);
        let template = runs.get(0).unwrap().clone();
        for (role, stage) in [("brute", "brute"), ("candidate", "run")] {
            let mut run = template.clone();
            run["role"] = value(role);
            run["stage"] = value(stage);
            run["argv"] = manifest_argv(&["/usr/bin/python3", &format!("/{role}.py")]);
            runs.push(run);
        }
        let builds = doc["build"].as_array_of_tables_mut().unwrap();
        let mut brute = builds.get(1).unwrap().clone();
        brute["role"] = value("brute");
        builds.push(brute);
        let files = doc["file"].as_array_of_tables_mut().unwrap();
        let mut answer = files.get(0).unwrap().clone();
        answer["path"] = value("out/brute");
        files.push(answer);
    });
    fs::create_dir(original.join("out")).unwrap();
    fs::write(original.join("out").join("brute"), b"x").unwrap();
    let child = original.with_file_name(format!("{id}-s"));
    fs::create_dir(&child).unwrap();
    fs::create_dir(child.join("out")).unwrap();
    fs::write(child.join("input"), b"y").unwrap();
    fs::write(child.join("out").join("brute"), b"y").unwrap();
    fs::copy(original.join("failure.toml"), child.join("failure.toml")).unwrap();
    edit(&child, |doc| {
        use sha2::{Digest, Sha256};
        doc["id"] = value(format!("{id}-s"));
        doc["size"] = value("1");
        doc["seeds"]["generator"] = value("999");
        doc["run"]
            .as_array_of_tables_mut()
            .unwrap()
            .get_mut(0)
            .unwrap()["argv"] = manifest_argv(&["/usr/bin/python3", "/gen.py", "1", "999"]);
        let mut from = toml_edit::Table::new();
        from["id"] = value(id.clone());
        from["seed"] = value(iteration.to_string());
        from["size"] = value("100");
        from["input_bytes"] = value("1");
        from["input_sha256"] = value(format!("{:x}", Sha256::digest(b"x")));
        doc["shrunk_from"] = toml_edit::Item::Table(from);
        let mut shrink = toml_edit::Table::new();
        shrink["attempt"] = value("1");
        shrink["attempts"] = value("2");
        shrink["stop"] = value("schedule_exhausted");
        shrink["elapsed_us"] = value("10");
        doc["shrink"] = toml_edit::Item::Table(shrink);
        for file in doc["file"].as_array_of_tables_mut().unwrap().iter_mut() {
            file["sha256"] = value(format!("{:x}", Sha256::digest(b"y")));
        }
    });
    (original, child)
}

#[test]
fn shrunk_reader_roundtrip_maximum_id_and_portable_import_preference() {
    let f = Fixture::new();
    let (original, child) = saved_pair(&f, u64::MAX, u64::MAX);
    let original_id = original.file_name().unwrap().to_str().unwrap();
    let child_id = child.file_name().unwrap().to_str().unwrap();
    assert_eq!(serde_json::to_vec(child_id).unwrap().len(), 80);
    let listing = f.listing();
    let rows = listing["entries"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row["state"], "valid", "{row}");
        assert!(serde_json::to_vec(row).unwrap().len() <= 1536);
    }
    let before = fs::read(original.join("failure.toml")).unwrap();
    for requested in [original_id, child_id] {
        let output = f.run(
            &["test", "add", "--problem", "A", "--from-stress", requested],
            0,
        );
        assert_eq!(output.stdout, b"stress-1\n");
        if requested == child_id {
            assert!(
                String::from_utf8_lossy(&output.stderr)
                    .contains("already added as test stress-1; nothing added"),
                "{output:?}"
            );
        }
    }
    assert_eq!(
        fs::read(f.path("problems/A/tests/stress-1.in")).unwrap(),
        b"y"
    );
    assert_eq!(
        fs::read(f.path("problems/A/tests/stress-1.ans")).unwrap(),
        b"y"
    );
    assert!(!f.path("problems/A/tests/stress-2.in").exists());
    let catalog = fs::read(f.path("problems/A/tests.toml")).unwrap();
    let mut legacy: DocumentMut = std::str::from_utf8(&catalog).unwrap().parse().unwrap();
    legacy["test"]
        .as_array_of_tables_mut()
        .unwrap()
        .get_mut(0)
        .unwrap()
        .remove("stress_failure");
    f.write("problems/A/tests.toml", legacy.to_string());
    let before_legacy = fs::read(f.path("problems/A/tests.toml")).unwrap();
    let output = f.run(
        &[
            "test",
            "add",
            "--problem",
            "A",
            "--from-stress",
            original_id,
        ],
        0,
    );
    assert_eq!(output.stdout, b"stress-1\n");
    assert_eq!(
        fs::read(f.path("problems/A/tests.toml")).unwrap(),
        before_legacy
    );
    assert!(!f.path("problems/A/tests/stress-2.in").exists());
    f.write("problems/A/tests.toml", &catalog);
    let manifest = fs::read(child.join("failure.toml")).unwrap();
    for defect in ["hash", "id", "malformed", "missing", "payload"] {
        match defect {
            "hash" => edit(&child, |doc| {
                doc["shrunk_from"]["input_sha256"] = value("0".repeat(64))
            }),
            "id" => edit(&child, |doc| {
                doc["shrunk_from"]["id"] = value("f-0123456789abcdef0123456789abcdef-0-0")
            }),
            "malformed" => fs::write(child.join("failure.toml"), "invalid [").unwrap(),
            "missing" => fs::remove_file(child.join("failure.toml")).unwrap(),
            "payload" => fs::write(child.join("input"), "z").unwrap(),
            _ => unreachable!(),
        }
        f.run(
            &[
                "test",
                "add",
                "--problem",
                "A",
                "--from-stress",
                original_id,
            ],
            8,
        );
        assert!(!f.path("problems/A/tests/stress-3.in").exists());
        fs::write(child.join("failure.toml"), &manifest).unwrap();
        fs::write(child.join("input"), b"y").unwrap();
    }
    fs::remove_file(child.join("failure.toml")).unwrap();
    if link_file(&original.join("failure.toml"), &child.join("failure.toml")) {
        f.run(
            &[
                "test",
                "add",
                "--problem",
                "A",
                "--from-stress",
                original_id,
            ],
            8,
        );
        fs::remove_file(child.join("failure.toml")).unwrap();
    }
    fs::write(child.join("failure.toml"), &manifest).unwrap();
    // A child requested directly remains usable without its original.
    let hidden = original.with_file_name("original-hidden");
    fs::rename(&original, &hidden).unwrap();
    f.run(
        &["test", "add", "--problem", "A", "--from-stress", child_id],
        0,
    );
    fs::rename(hidden, &original).unwrap();
    fs::remove_dir_all(child).unwrap();
    // Removing the old catalog entry permits promotion again, even if its files remain.
    f.write("problems/A/tests.toml", "schema=1\n");

    f.run(
        &[
            "test",
            "add",
            "--problem",
            "A",
            "--from-stress",
            original_id,
        ],
        0,
    );
    assert_eq!(
        fs::read(f.path("problems/A/tests/stress-2.in")).unwrap(),
        b"x"
    );
    assert_eq!(
        fs::read(f.path("problems/A/tests/stress-2.ans")).unwrap(),
        b"x"
    );
    assert_eq!(fs::read(original.join("failure.toml")).unwrap(), before);
}

#[test]
fn shrunk_metadata_rejects_invalid_tables_counts_and_recursive_ids() {
    let f = Fixture::new();
    let (original, child) = saved_pair(&f, 1, 0);
    let manifest = fs::read(child.join("failure.toml")).unwrap();
    for defect in [
        "from",
        "shrink",
        "attempt",
        "attempts",
        "stop",
        "elapsed",
        "size",
        "verdict",
        "unknown",
        "same_size",
        "wrong_verdict",
        "input",
    ] {
        edit(&child, |doc| match defect {
            "from" => {
                doc.remove("shrunk_from");
            }
            "shrink" => {
                doc.remove("shrink");
            }
            "attempt" => doc["shrink"]["attempt"] = value("2"),
            "attempts" => doc["shrink"]["attempts"] = value("1001"),
            "stop" => doc["shrink"]["stop"] = value("minimal"),
            "elapsed" => doc["shrink"]["elapsed_us"] = value(10),
            "size" => {
                doc.remove("size");
            }
            "verdict" => {
                doc.remove("candidate_verdict");
            }
            "unknown" => doc["shrunk_from"]["other"] = value("0"),
            "same_size" => doc["size"] = value("100"),
            "wrong_verdict" => doc["candidate_verdict"] = value("scored"),
            "input" => {
                doc["file"]
                    .as_array_of_tables_mut()
                    .unwrap()
                    .get_mut(0)
                    .unwrap()["path"] = value("err/generator");
            }
            _ => unreachable!(),
        });
        let listing = f.listing();
        assert_eq!(
            listing["entries"][1]["state"], "malformed",
            "{defect}: {listing}"
        );
        fs::write(child.join("failure.toml"), &manifest).unwrap();
    }
    let recursive = child.with_file_name(format!(
        "{}-s",
        child.file_name().unwrap().to_str().unwrap()
    ));
    fs::create_dir(recursive).unwrap();
    edit(&original, |doc| {
        let child_doc: DocumentMut = String::from_utf8(manifest).unwrap().parse().unwrap();
        doc["shrunk_from"] = child_doc["shrunk_from"].clone();
    });
    let listing = f.listing();
    assert_eq!(listing["entries"][0]["state"], "malformed");
    assert_eq!(listing["entries"][2]["state"], "unexpected");
}
