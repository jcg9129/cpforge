//! Fetch storage observations and lease protection through real maintenance commands.
#[allow(dead_code)] // Reuse the portable storage fixture without its optional assertions.
mod storage_support;

use std::fs;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use cpforge::storage::job::{JobLease, ProbeOutcome, probe};
use sha2::{Digest, Sha256};
use storage_support::Directory;

const TXN: &str = "20261123101500123-0123456789abcdef";
const ID: &str = "atcoder:abc400_a";
const PROBLEM: &str =
    "schema=1\n[problem]\nid='atcoder:abc400_a'\ntitle='Old'\n[config]\nlanguage='cpp'\n";
const FETCH: &str = ".cpforge/fetch/atcoder-abc400_a";

struct Workspace(Directory);
impl Workspace {
    fn new() -> Self {
        let fixture = Self(Directory::new());
        fixture.write("cpforge.toml", "schema=1\n");
        fixture.write("user.toml", "schema=1\n");
        fixture.write("problems/atcoder-abc400_a/problem.toml", PROBLEM);
        fixture.write("problems/atcoder-abc400_a/tests.toml", "schema=1\n");
        fixture
    }
    fn write(&self, relative: &str, bytes: impl AsRef<[u8]>) {
        let path = self.0.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&self.0.0)
            .arg("--config")
            .arg(self.0.path("user.toml"))
            .args(args)
            .env("HOME", &self.0.0)
            .env("USERPROFILE", &self.0.0)
            .env("XDG_CONFIG_HOME", &self.0.0)
            .env("APPDATA", &self.0.0)
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .env_remove("CPF_STORAGE_BARRIER_DIR")
            .env_remove("CPF_STORAGE_FSYNC_TRACE")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
    fn run(&self, args: &[&str]) -> Output {
        finish(self.command(args).spawn().unwrap())
    }
    fn journal(&self) -> String {
        let bytes = format!(
            "schema=1\ntxn='{TXN}'\nidentity='{ID}'\ncreate=false\nphase='files'\n[base]\nproblem='{:x}'\ncatalog='{:x}'\n[catalog]\nupstream_samples=0\nmax_ordinal=0\n[[metadata]]\nfield='title'\nold='Old'\nnew='New'\n[history]\nfetched_at='2026-11-23T10:15:00Z'\nurl='https://atcoder.jp/contests/abc400/tasks/abc400_a'\n",
            Sha256::digest(PROBLEM.as_bytes()),
            Sha256::digest(b"schema=1\n")
        );
        self.write(&format!("{FETCH}/journal.toml"), &bytes);
        bytes
    }
}

fn finish(mut child: Child) -> Output {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("maintenance command exceeded watchdog");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    output
}

#[test]
fn status_and_test_listing_report_journal_without_reconciling() {
    let fixture = Workspace::new();
    let journal = fixture.journal();
    let output = fixture.run(&["status", ID, "--json"]);
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["problems"][0]["fetch"]["record"], "missing");
    assert_eq!(doc["problems"][0]["fetch"]["incomplete"], "pending");
    assert!(
        doc["problems"][0]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m
                .as_str()
                .is_some_and(|s| s.contains("fetch_incomplete: pending")))
    );
    let output = fixture.run(&["--problem", ID, "test", "ls"]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("fetch_incomplete: pending"));
    assert_eq!(
        fs::read_to_string(fixture.0.path(format!("{FETCH}/journal.toml"))).unwrap(),
        journal
    );
    assert!(!fixture.0.path(".cpforge/lock").exists()); // Both readers remain lock-free.
    fixture.write(
        "problems/atcoder-abc400_a/tests.toml",
        format!("schema=1\n[fetch]\ntxn='{TXN}'\nupstream_samples=0\nmax_ordinal=0\n"),
    );
    let output = fixture.run(&["status", ID, "--json"]);
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["problems"][0]["fetch"]["incomplete"], "committed");
    fixture.write(&format!("{FETCH}/status.toml"), format!("schema=1\nattempted_at='2026-11-23T10:15:00Z'\noutcome='committed'\ntxn='{TXN}'\nrecovered=true\nreason=''\n"));
    let output = fixture.run(&["status", ID, "--json"]);
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["problems"][0]["fetch"]["record"], "valid");
    assert_eq!(doc["problems"][0]["fetch"]["txn"], TXN);
    assert_eq!(doc["problems"][0]["fetch"]["recovered"], true);
    fixture.write("problems/atcoder-abc400_a/tests.toml", "schema=2\n");
    let output = fixture.run(&["status", ID, "--json"]);
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["problems"][0]["fetch"]["incomplete"], "undetermined");
}

#[test]
fn fsck_and_clean_preserve_live_download_then_reclaim_a_dead_owner() {
    let fixture = Workspace::new();
    let lock = fixture.0.lock();
    let guard = lock.acquire("prepare download fixture").unwrap();
    let parent = guard
        .create_dir_all(fixture.0.path(".cpforge/downloads"))
        .unwrap();
    let path = parent.join(TXN);
    fs::create_dir(&path).unwrap();
    let owner = JobLease::create_and_lock(&path).unwrap();
    drop(guard);
    // The adapter owns this area and writes without the workspace lock.
    fs::write(path.join("1.in"), b"input\n").unwrap();
    fs::write(path.join("1.ans"), b"answer\n").unwrap();
    let fsck = fixture.command(&["fsck", "--apply"]).spawn().unwrap();
    let clean = fixture.command(&["clean", "--apply"]).spawn().unwrap();
    let output = finish(fsck);
    finish(clean);
    assert!(String::from_utf8_lossy(&output.stdout).contains("download lease held; kept"));
    assert_eq!(fs::read(path.join("1.in")).unwrap(), b"input\n");
    assert_eq!(fs::read(path.join("1.ans")).unwrap(), b"answer\n");
    assert!(matches!(probe(&path), ProbeOutcome::Held));
    drop(owner);
    fixture.run(&["clean", "--apply"]);
    assert!(!path.exists());
    assert_eq!(fs::read_dir(parent).unwrap().count(), 0);
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn download_reclamation_performs_no_flushes() {
    let fixture = Workspace::new();
    fixture.write(&format!(".cpforge/downloads/{TXN}/1.in"), b"input\n");
    fixture.write(&format!(".cpforge/downloads/{TXN}/1.ans"), b"answer\n");
    let trace = fixture.0.path("trace.txt");
    let mut command = fixture.command(&["clean", "--apply"]);
    command.env("CPF_STORAGE_FSYNC_TRACE", &trace);
    finish(command.spawn().unwrap());
    let trace = fs::read_to_string(trace).unwrap_or_default();
    assert!(!trace.contains("downloads"), "{trace}");
    assert!(!fixture.0.path(format!(".cpforge/downloads/{TXN}")).exists());
}

#[test]
fn status_classifies_every_attempt_record_without_writing_or_locking() {
    let fixture = Workspace::new();
    let path = fixture.0.path(format!("{FETCH}/status.toml"));
    for (bytes, expected) in [
        ("schema=1\nnot toml [", "malformed"),
        ("schema=2\n", "too_new"),
    ] {
        fixture.write(&format!("{FETCH}/status.toml"), bytes);
        let output = fixture.run(&["status", ID, "--json"]);
        assert!(output.status.success(), "{output:?}");
        let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(doc["problems"][0]["fetch"]["record"], expected);
        assert!(doc["problems"][0]["fetch"]["outcome"].is_null());
        assert_eq!(fs::read(&path).unwrap(), bytes.as_bytes());
    }
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    let output = fixture.run(&["status", ID, "--json"]);
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["problems"][0]["fetch"]["record"], "unreadable");
    fs::remove_dir(&path).unwrap();
    for outcome in [
        "committed",
        "unchanged",
        "conflict",
        "refused",
        "failed",
        "rolled_back",
    ] {
        let bytes = format!(
            "schema=1\nattempted_at='2026-11-23T10:15:00Z'\noutcome='{outcome}'\nrecovered=false\nreason=''\n"
        );
        fixture.write(&format!("{FETCH}/status.toml"), &bytes);
        let output = fixture.run(&["status", ID, "--json"]);
        assert!(output.status.success(), "{output:?}");
        let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(doc["problems"][0]["fetch"]["outcome"], outcome);
        assert!(doc["problems"][0]["fetch"]["txn"].is_null());
        assert_eq!(fs::read(&path).unwrap(), bytes.as_bytes());
    }
    fixture.journal();
    fixture.write(&format!("{FETCH}/txn-{TXN}.toml"), format!("schema=1\ntxn='{TXN}'\nidentity='{ID}'\noutcome='committed'\nfetched_at='2026-11-23T10:15:00Z'\nurl='https://atcoder.jp/contests/abc400/tasks/abc400_a'\n"));
    let output = fixture.run(&["status", ID, "--json"]);
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["problems"][0]["fetch"]["incomplete"], "finished");
    assert!(!fixture.0.path(".cpforge/lock").exists());
}

#[test]
fn fsck_reports_and_preserves_unexpected_download_entry() {
    let fixture = Workspace::new();
    let path = ".cpforge/downloads/unknown/keep";
    fixture.write(path, b"user bytes\0\r\n");
    for args in [&["fsck"][..], &["fsck", "--apply"][..]] {
        let output = fixture.run(args);
        let text = String::from_utf8(output.stdout).unwrap();
        let entry = std::path::Path::new(".cpforge")
            .join("downloads")
            .join("unknown");
        assert!(text.contains(&entry.display().to_string()), "{text}");
        assert!(text.contains("unexpected download entry; kept"), "{text}");
        assert_eq!(fs::read(fixture.0.path(path)).unwrap(), b"user bytes\0\r\n");
        assert_eq!(
            fs::read_dir(fixture.0.path(".cpforge/downloads"))
                .unwrap()
                .count(),
            1
        );
    }
}

fn snapshot(
    path: &std::path::Path,
) -> std::collections::BTreeMap<std::path::PathBuf, Option<Vec<u8>>> {
    let mut files = std::collections::BTreeMap::new();
    for e in fs::read_dir(path).unwrap() {
        let e = e.unwrap();
        let name = std::path::PathBuf::from(e.file_name());
        if e.file_type().unwrap().is_dir() {
            files.insert(name.clone(), None);
            for (p, bytes) in snapshot(&e.path()) {
                files.insert(name.join(p), bytes);
            }
        } else {
            files.insert(name, Some(fs::read(e.path()).unwrap()));
        }
    }
    files
}

#[test]
fn all_journal_phases_leave_readers_committed_and_byte_identical() {
    for phase in ["pending", "committed", "finished", "undetermined"] {
        let fixture = Workspace::new();
        fixture.journal();
        fixture.write(
            "problems/atcoder-abc400_a/tests/candidate.in",
            b"planned input\n",
        );
        fixture.write(
            "problems/atcoder-abc400_a/tests/candidate.ans",
            b"planned answer\n",
        );
        if matches!(phase, "committed" | "finished") {
            fixture.write(
                "problems/atcoder-abc400_a/tests.toml",
                format!("schema=1\n[fetch]\ntxn='{TXN}'\nupstream_samples=0\nmax_ordinal=0\n"),
            );
        }
        if phase == "finished" {
            fixture.write(&format!("{FETCH}/txn-{TXN}.toml"), format!("schema=1\ntxn='{TXN}'\nidentity='{ID}'\noutcome='committed'\nfetched_at='2026-11-23T10:15:00Z'\nurl='https://atcoder.jp/contests/abc400/tasks/abc400_a'\n"));
        }
        if phase == "undetermined" {
            fixture.write(&format!("{FETCH}/journal.toml"), "schema=2\nfuture=true\n");
        }
        let before = snapshot(&fixture.0.0);
        let output = fixture.run(&["status", ID, "--json"]);
        let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(doc["problems"][0]["fetch"]["incomplete"], phase);
        assert!(
            doc["problems"][0]["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(serde_json::Value::as_str)
                .any(|s| s.starts_with(&format!("fetch_incomplete: {phase}"))),
            "{doc}"
        );
        assert_eq!(snapshot(&fixture.0.0), before);
        let output = fixture.run(&["--problem", ID, "test", "ls"]);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(&format!("fetch_incomplete: {phase}")),
            "{output:?}"
        );
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            text,
            "candidate tests/candidate.in answer tests/candidate.ans\n"
        );
        assert_eq!(snapshot(&fixture.0.0), before);
        assert!(!fixture.0.path(".cpforge/lock").exists());
    }
}
