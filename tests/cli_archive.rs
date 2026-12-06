//! Read-only archive plans use real binaries and contract-shaped on-disk records.
mod storage_support;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use storage_support::Directory;
const TXN: &str = "20261123101500123-0123456789abcdef";
const TIME: &str = "2026-11-23T10:15:00Z";
const BASE: &str = "schema=1\n[problem]\nid='local:p'\n[config]\nlanguage='cpp'\n";
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut result = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let name = PathBuf::from(entry.file_name());
        let meta = fs::symlink_metadata(entry.path()).unwrap();
        if meta.is_dir() && !meta.file_type().is_symlink() {
            result.insert(name.clone(), None);
            for (path, bytes) in snapshot(&entry.path()) {
                result.insert(name.join(path), bytes);
            }
        } else if meta.is_file() {
            result.insert(name, Some(fs::read(entry.path()).unwrap()));
        }
    }
    result
}
struct Fixture {
    workspace: Directory,
    archive: Directory,
    problem: &'static str,
    identity: &'static str,
}
impl Fixture {
    fn new() -> Self {
        Self::with_identity("p", "local:p")
    }
    fn with_identity(problem: &'static str, identity: &'static str) -> Self {
        let f = Self {
            workspace: Directory::new(),
            archive: Directory::new(),
            problem,
            identity,
        };
        f.write("cpforge.toml", "schema=1\n");
        f.write("user.toml", "schema=1\n");
        f.write("problems/p/problem.toml", BASE.replace("local:p", identity));
        f.write("problems/p/main.cpp", "int main() {}\n");
        drop(f.workspace.lock().acquire("fixture").unwrap());
        f
    }
    fn path(&self, path: &str) -> PathBuf {
        path.split('/')
            .fold(self.workspace.0.clone(), |base, part| {
                base.join(if part == "p" { self.problem } else { part })
            })
    }
    fn write(&self, path: &str, data: impl AsRef<[u8]>) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cpf"));
        c.current_dir(&self.workspace.0)
            .arg("--config")
            .arg(self.path("user.toml"))
            .args(args.iter().map(|arg| {
                if *arg == "p" {
                    self.problem.to_owned()
                } else {
                    arg.replace("problems/p/", &format!("problems/{}/", self.problem))
                }
            }))
            .env("HOME", &self.workspace.0)
            .env("USERPROFILE", &self.workspace.0)
            .env("APPDATA", &self.workspace.0)
            .env("XDG_CONFIG_HOME", &self.workspace.0)
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_CRASH_FILE")
            .env_remove("CPF_STORAGE_PAUSE_AT");
        c
    }
    fn unchanged(&self, mut command: Command, code: i32) -> Output {
        let workspace = snapshot(&self.workspace.0);
        let archive = snapshot(&self.archive.0);
        let out = command.output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        assert_eq!(snapshot(&self.workspace.0), workspace);
        assert_eq!(snapshot(&self.archive.0), archive);
        out
    }
    fn plan(&self, extra: &[&str]) -> Value {
        let mut c = self.command(&["archive", "p", "--json"]);
        c.arg("--to").arg(&self.archive.0).args(extra);
        let out = self.unchanged(c, 0);
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn classes(&self, extra: &[&str]) -> BTreeMap<String, (u64, bool)> {
        self.plan(extra)["problems"][0]["classes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["class"].as_str().unwrap().into(),
                    (c["files"].as_u64().unwrap(), c["kept"].as_bool().unwrap()),
                )
            })
            .collect()
    }
    fn history(&self, txn: &str, files: &[(&str, &[u8], &str, &str)], outcome: &str) {
        let superseded = files.iter().any(|f| f.3 == "superseded");
        let revisions = files.iter().any(|f| f.3 == "unregistered-upstream");
        let mut record = format!(
            "schema=1\ntxn='{txn}'\nidentity='{}'\noutcome='{outcome}'\nfetched_at='{TIME}'\nurl='https://atcoder.jp/contests/abc400/tasks/abc400_a'\n",
            self.identity
        );
        let pair_outcome = if superseded {
            "updated"
        } else if revisions {
            "kept_edited"
        } else {
            "added"
        };
        record.push_str(&format!("[[pair]]\nordinal=1\noutcome='{pair_outcome}'\n"));
        if superseded && revisions {
            record.push_str("[[pair]]\nordinal=2\noutcome='kept_edited'\n");
        }
        for (path, bytes, side, role) in files {
            let ordinal = if superseded && *role == "unregistered-upstream" {
                2
            } else {
                1
            };
            record.push_str(&format!("[[file]]\npath='{path}'\nsha256='{}'\nside='{side}'\nordinal={ordinal}\nrole='{role}'\n", sha(bytes)));
        }
        // Replaced pairs also record their newly published files, which the user has since removed.
        if superseded && !files.iter().any(|f| f.3 == "registered") {
            for (side, extension) in [("input", "in"), ("answer", "ans")] {
                record.push_str(&format!("[[file]]\npath='tests/new.{extension}'\nsha256='{}'\nside='{side}'\nordinal=1\nrole='registered'\n", sha(b"new")));
            }
        }
        self.write(&format!(".cpforge/fetch/p/txn-{txn}.toml"), record);
    }
    fn catalog(&self, records: &[(&str, &str, Option<(&[u8], &[u8])>)]) {
        let mut doc = String::from("schema=1\n");
        for (name, origin, download) in records {
            doc.push_str(&format!("[[test]]\nid='{name}'\ninput='tests/{name}.in'\nanswer='tests/{name}.ans'\norigin='{origin}'\nenabled=true\n"));
            if let Some((input, answer)) = download {
                doc.push_str(&format!("download={{input_sha256='{}',answer_sha256='{}',ordinal=1,fetched_at='{TIME}',txn='{TXN}'}}\n", sha(input), sha(answer)));
            }
        }
        self.write("problems/p/tests.toml", doc);
    }
}
#[test]
fn classification_and_keep_profiles_are_read_only() {
    let f = Fixture::new();
    for path in [
        "notes.md",
        "tests/download.in",
        "tests/download.ans",
        "tests/edited.in",
        "tests/edited.ans",
        "tests/superseded.in",
        "tests/superseded.ans",
        "tests/revision.in",
        "tests/revision.ans",
        "tests/rolled.in",
        "tests/rolled.ans",
        "tests/custom.in",
        "tests/custom.ans",
        "tests/extra.in",
        "tests/sample-like.in",
        "tests/promoted.in",
        "tests/promoted.ans",
        "stress/failures/f-0123456789abcdef0123456789abcdef-0-0/input",
        "alt.cpp",
        "helpers.hpp",
        "brute.py",
        "README.txt",
    ] {
        f.write(&format!("problems/p/{path}"), b"x");
    }
    f.catalog(&[
        ("download", "sample", Some((b"x", b"x"))),
        ("edited", "sample", Some((b"x", b"x"))),
        ("custom", "custom", None),
        ("promoted", "stress", None),
    ]);
    f.write("problems/p/tests/edited.ans", b"edited");
    f.history(
        TXN,
        &[
            ("tests/superseded.in", b"x", "input", "superseded"),
            ("tests/superseded.ans", b"x", "answer", "superseded"),
            ("tests/revision.in", b"x", "input", "unregistered-upstream"),
            (
                "tests/revision.ans",
                b"x",
                "answer",
                "unregistered-upstream",
            ),
        ],
        "committed",
    );
    f.history(
        "20261123101500124-0123456789abcdef",
        &[
            ("tests/rolled.in", b"x", "input", "unreferenced"),
            ("tests/rolled.ans", b"x", "answer", "unreferenced"),
        ],
        "rolled_back",
    );
    // Submission inventory is opaque; it does not infer provenance from names.
    f.write(".cpforge/submit/p/user-file", b"submit");
    let classes = f.classes(&[]);
    for (class, count) in [
        ("metadata", 2),
        ("notes", 1),
        ("tests:sample", 6),
        ("tests:stress", 2),
        ("tests:custom", 8),
        ("stress", 1),
        ("sources", 3),
        ("other", 2),
        ("fetch", 2),
        ("submit", 1),
    ] {
        assert_eq!(classes[class].0, count, "{class}");
    }
    assert!(!classes["submit"].1);
    let plan = f.plan(&[]);
    assert_eq!(plan["document"], "archive_plan");
    assert_eq!(
        plan["problems"][0]["other_files"],
        serde_json::json!(["README.txt", "helpers.hpp"])
    );
    f.write("cpforge.toml", "schema=1\n[archive]\ndiscard=['tests:sample']\n[archive.profiles.minimal]\ndiscard=['tests:custom','stress']\nkeep=['submit']\ncleanup='keep'\n");
    assert!(!f.classes(&[])["tests:sample"].1);
    let minimal = f.classes(&["--keep-profile", "minimal"]);
    assert!(minimal["tests:sample"].1);
    assert!(!minimal["tests:custom"].1);
    assert!(minimal["submit"].1);
    assert_eq!(
        f.plan(&["--keep-profile", "minimal"])["problems"][0]["decision"],
        "export"
    );
    let mut c = f.command(&["archive", "p", "--cleanup", "delete"]);
    c.arg("--to").arg(&f.archive.0);
    let out = f.unchanged(c, 0);
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("delete removes files permanently after their last check")
    );
}
#[test]
fn history_is_schema_first_strict_and_hash_bound() {
    let f = Fixture::new();
    f.write("problems/p/tests/old.in", b"x");
    f.write("problems/p/tests/old.ans", b"y");
    f.history(
        TXN,
        &[
            ("tests/old.in", b"x", "input", "superseded"),
            ("tests/old.ans", b"y", "answer", "superseded"),
        ],
        "committed",
    );
    let path = format!(".cpforge/fetch/p/txn-{TXN}.toml");
    let record = fs::read_to_string(f.path(&path)).unwrap();
    assert_eq!(f.classes(&[])["tests:sample"].0, 2);
    for text in [
        record.replace("schema=1", "schema=99"),
        record.replace("schema=1\n", ""),
        format!("{record}\nunknown=1\n"),
        record.replace("local:p", "local:q"),
        record.replace("side='input'", "side='invalid'"),
        record.replace("ordinal=1", "ordinal=65"),
        record.replace(TIME, "yesterday"),
        record.replace("sha256='", "sha256='F"),
        "not toml [".into(),
    ] {
        f.write(&path, text);
        assert_eq!(f.classes(&[])["tests:sample"].0, 0);
    }
    f.write(&path, record);
    f.write("problems/p/tests/old.ans", b"edited");
    assert_eq!(f.classes(&[])["tests:sample"].0, 1);
}
#[test]
fn refetch_sequence_then_register_uses_history() {
    // The end-to-end variant using actual refetches belongs to fetch C7.
    let f = Fixture::with_identity("atcoder_abc400_a", "atcoder:abc400_a");
    for (name, input, answer) in [
        ("sample-1", b"a".as_slice(), b"A".as_slice()),
        ("sample-1-r1", b"b", b"B"),
        ("sample-1-r2", b"c", b"C"),
        ("sample-1-r3", b"d", b"D"),
    ] {
        f.write(&format!("problems/p/tests/{name}.in"), input);
        f.write(&format!("problems/p/tests/{name}.ans"), answer);
    }
    f.history(
        TXN,
        &[
            ("tests/sample-1.in", b"a", "input", "registered"),
            ("tests/sample-1.ans", b"A", "answer", "registered"),
        ],
        "committed",
    );
    f.history(
        "20261123101500124-0123456789abcdef",
        &[
            ("tests/sample-1.in", b"a", "input", "superseded"),
            ("tests/sample-1.ans", b"A", "answer", "superseded"),
            ("tests/sample-1-r1.in", b"b", "input", "registered"),
            ("tests/sample-1-r1.ans", b"B", "answer", "registered"),
        ],
        "committed",
    );
    f.write("problems/p/tests/sample-1-r1.ans", b"edited");
    f.history(
        "20261123101500125-0123456789abcdef",
        &[
            (
                "tests/sample-1-r2.in",
                b"c",
                "input",
                "unregistered-upstream",
            ),
            (
                "tests/sample-1-r2.ans",
                b"C",
                "answer",
                "unregistered-upstream",
            ),
        ],
        "committed",
    );
    f.history(
        "20261123101500126-0123456789abcdef",
        &[
            (
                "tests/sample-1-r3.in",
                b"d",
                "input",
                "unregistered-upstream",
            ),
            (
                "tests/sample-1-r3.ans",
                b"D",
                "answer",
                "unregistered-upstream",
            ),
        ],
        "committed",
    );
    f.catalog(&[("sample-1-r1", "sample", Some((b"b", b"B")))]);
    let catalog = fs::read_to_string(f.path("problems/p/tests.toml"))
        .unwrap()
        .replace(TXN, "20261123101500124-0123456789abcdef")
        .replace("id='sample-1-r1'", "id='sample-1'");
    let catalog = catalog.replace("schema=1\n", "schema=1\n[fetch]\ntxn='20261123101500126-0123456789abcdef'\nupstream_samples=1\nmax_ordinal=1\n");
    f.write("problems/p/tests.toml", catalog);
    assert_eq!(f.classes(&[])["tests:sample"].0, 2);
    assert_eq!(f.classes(&[])["tests:custom"].0, 6);
    let out = f
        .command(&[
            "--problem",
            "p",
            "test",
            "register",
            "problems/p/tests/sample-1-r2.in",
            "--answer",
            "problems/p/tests/sample-1-r2.ans",
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(f.classes(&[])["tests:custom"].0, 6);
}
#[test]
fn binding_changes_and_future_forms_refuse_before_io() {
    let f = Fixture::new();
    let hash = f.plan(&[])["plan"].clone();
    assert_eq!(f.plan(&[])["plan"], hash);
    f.write("problems/p/main.cpp", "int main() { return 1; }\n");
    assert_ne!(f.plan(&[])["plan"], hash);
    let hash = f.plan(&[])["plan"].clone();
    f.write("problems/p/new", b"x");
    assert_ne!(f.plan(&[])["plan"], hash);
    assert_ne!(f.plan(&["--cleanup", "keep"])["plan"], f.plan(&[])["plan"]);
    f.write(
        "cpforge.toml",
        "schema=1\n[archive.profiles.same]\nkeep=[]\n",
    );
    assert_ne!(
        f.plan(&["--keep-profile", "same"])["plan"],
        f.plan(&[])["plan"]
    );
    let hash = f.plan(&[])["plan"].clone();
    f.write(
        ".cpforge/state.toml",
        "schema=1\ncurrent_problem='local:p'\n",
    );
    assert_ne!(f.plan(&[])["plan"], hash);
    let hash = f.plan(&[])["plan"].clone();
    f.write(
        "contests/c/contest.toml",
        "schema=1\n[[problem]]\nid='local:p'\nlabel='A'\n",
    );
    assert_ne!(f.plan(&[])["plan"], hash);
    assert_eq!(f.plan(&[])["problems"][0]["decision"], "snapshot_only");
    for args in [
        &["archive", "p", "--apply", "--plan", "old"][..],
        &["archive", "--resume"],
        &["archive", "--close", "txn"],
        &["archive", "contest:c"],
        &["quarantine", "ls"],
        &["restore", "snapshot"],
    ] {
        let out = f.unchanged(f.command(args), 2);
        assert!(String::from_utf8_lossy(&out.stderr).contains("not available yet"));
    }
}
#[test]
fn roots_configuration_and_layout_refusals() {
    let f = Fixture::new();
    for args in [
        &["archive", "p", "--to", "relative"][..],
        &["archive", "p", "--to", "~other/x"],
        &["archive", "p"],
    ] {
        f.unchanged(f.command(args), 7);
    }
    for config in [
        "discard=['metadata']",
        "discard=['fetch']",
        "discard=['unknown']",
        "keep=['notes']\ndiscard=['notes']",
        "layout='{snapshot_id}'",
        "layout='{tags}'",
        "layout='{title}'",
        "layout='a//b'",
        "layout='a/b/c/d/e/f/g/h/i'",
        "layout='{label}'",
    ] {
        f.write("cpforge.toml", format!("schema=1\n[archive]\n{config}\n"));
        let mut c = f.command(&["archive", "p"]);
        c.arg("--to").arg(&f.archive.0);
        f.unchanged(c, 7);
    }
    f.write(
        "cpforge.toml",
        "schema=1\n[archive]\nroots=['~/archive','~/second']\n",
    );
    fs::create_dir(f.path("archive")).unwrap();
    // This root is inside the workspace, so successful home expansion reaches overlap refusal.
    f.unchanged(f.command(&["archive", "p"]), 8);
    f.write("cpforge.toml", "schema=1\n");
    let plan = f.plan(&[]);
    assert_eq!(plan["problems"][0]["destination"]["path"], "local/p");
    assert_eq!(plan["warnings"], serde_json::json!(["root_not_in_roots"]));
    {
        fs::create_dir(f.archive.path("Local")).unwrap();
        let mut c = f.command(&["archive", "p"]);
        c.arg("--to").arg(&f.archive.0);
        let out = f.unchanged(c, 8);
        assert!(String::from_utf8_lossy(&out.stderr).contains("layout_collision"));
    }
}
#[test]
fn journals_and_bad_metadata_refuse_read_only() {
    let f = Fixture::new();
    let valid = format!(
        "schema=1\ntxn='{TXN}'\nidentity='local:p'\ncreate=false\nphase='files'\n[base]\nproblem='{}'\ncatalog='absent'\n[catalog]\nupstream_samples=0\nmax_ordinal=0\n[history]\nfetched_at='{TIME}'\nurl='https://example.test/p'\n",
        sha(BASE.as_bytes())
    );
    for journal in [
        valid,
        "schema=99\n".into(),
        "schema=1\nunknown=true\n".into(),
        "broken [".into(),
    ] {
        f.write(".cpforge/fetch/p/journal.toml", journal);
        let mut c = f.command(&["archive", "p"]);
        c.arg("--to").arg(&f.archive.0);
        let out = f.unchanged(c, 8);
        assert!(String::from_utf8_lossy(&out.stderr).contains("fetch_incomplete"));
    }
    fs::remove_file(f.path(".cpforge/fetch/p/journal.toml")).unwrap();
    fs::create_dir(f.path(".cpforge/fetch/p/journal.toml")).unwrap();
    let mut c = f.command(&["archive", "p"]);
    c.arg("--to").arg(&f.archive.0);
    f.unchanged(c, 8);
    fs::remove_dir(f.path(".cpforge/fetch/p/journal.toml")).unwrap();
    for record in ["schema=99\n", "bad [", "[problem]\nid='local:q'\n"] {
        f.write("problems/p/problem.toml", record);
        let mut c = f.command(&["archive", "p"]);
        c.arg("--to").arg(&f.archive.0);
        f.unchanged(c, 8);
    }
    f.write("problems/p/problem.toml", BASE);
    for catalog in ["schema=99\n", "bad [", "[[test]]\nid='bad'\n"] {
        f.write("problems/p/tests.toml", catalog);
        let mut c = f.command(&["archive", "p"]);
        c.arg("--to").arg(&f.archive.0);
        f.unchanged(c, 8);
    }
}
#[cfg(feature = "storage-test-hooks")]
#[test]
fn scaled_shared_limits_check_written_payload() {
    let f = Fixture::new();
    f.write("problems/p/large", vec![0; 512]);
    let run = |file, total, entries, code| {
        let mut c = f.command(&["archive", "p", "--json"]);
        c.arg("--to")
            .arg(&f.archive.0)
            .env("CPF_STORAGE_ARCHIVE_FILE_BYTES", file)
            .env("CPF_STORAGE_ARCHIVE_TOTAL_BYTES", total)
            .env("CPF_STORAGE_ARCHIVE_ENTRIES", entries);
        f.unchanged(c, code)
    };
    let mut staged: toml_edit::DocumentMut = BASE.parse().unwrap();
    staged["problem"]["archived_at"] = toml_edit::value("2000-01-01T00:00:00.000Z");
    let total = staged.to_string().len() + 14 + 512;
    run("512", &total.to_string(), "3", 0);
    run("512", &(total - 1).to_string(), "3", 8);
    run("511", "1024", "3", 8);
    run("512", "512", "3", 8);
    run("512", "1024", "2", 8);
    f.write("cpforge.toml", "schema=1\n[archive]\ndiscard=['sources']\n");
    f.write("problems/p/main.cpp", vec![0; 513]);
    run("512", "1024", "3", 0);
}

#[test]
fn payload_depth_and_portable_names_refuse_with_paths() {
    let f = Fixture::new();
    for (depth, width) in [(33, 1), (5, 204)] {
        // APFS needs a handle-relative fixture for the 1,025-byte path.
        #[cfg(target_os = "macos")]
        if depth == 5 {
            continue;
        }
        let mut path = f.path("problems/p");
        for index in 0..depth {
            path.push("x".repeat(width + usize::from(depth == 5 && index == depth - 1)));
        }
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"x").unwrap();
        let mut c = f.command(&["archive", "p"]);
        c.arg("--to").arg(&f.archive.0);
        let out = f.unchanged(c, 8);
        assert!(String::from_utf8_lossy(&out.stderr).contains("path_too_long"));
        fs::remove_dir_all(f.path("problems/p").join("x".repeat(width))).unwrap();
    }
    #[cfg(unix)]
    for name in ["a:b", "CON.txt", "x."] {
        f.write(&format!("problems/p/{name}"), b"x");
        let mut c = f.command(&["archive", "p"]);
        c.arg("--to").arg(&f.archive.0);
        let out = f.unchanged(c, 8);
        assert!(String::from_utf8_lossy(&out.stderr).contains(name));
        fs::remove_file(f.path(&format!("problems/p/{name}"))).unwrap();
    }
    #[cfg(target_os = "linux")]
    {
        f.write("problems/p/A.txt", b"A");
        f.write("problems/p/a.txt", b"a");
        let mut c = f.command(&["archive", "p"]);
        c.arg("--to").arg(&f.archive.0);
        let out = f.unchanged(c, 8);
        assert!(String::from_utf8_lossy(&out.stderr).contains("name_collision"));
    }
}
#[cfg(unix)]
#[test]
fn links_and_special_files_are_never_opened() {
    use std::os::unix::ffi::OsStrExt;
    let f = Fixture::new();
    let path = f.path("problems/p/link");
    std::os::unix::fs::symlink("main.cpp", &path).unwrap();
    let mut c = f.command(&["archive", "p"]);
    c.arg("--to").arg(&f.archive.0);
    let out = f.unchanged(c, 8);
    assert!(String::from_utf8_lossy(&out.stderr).contains("link_in_payload"));
    fs::remove_file(&path).unwrap();
    let path = f.path("problems/p/pipe");
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: name is NUL-terminated and mkfifo retains no pointers.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let mut c = f.command(&["archive", "p"]);
    c.arg("--to").arg(&f.archive.0);
    let out = f.unchanged(c, 8);
    assert!(String::from_utf8_lossy(&out.stderr).contains("special_file"));
}
#[test]
fn snapshot_and_inventory_entry_limits() {
    let f = Fixture::new();
    for i in 0..9_998 {
        let path = format!("problems/p/e{i:05}");
        if i % 2 == 0 {
            fs::create_dir(f.path(&path)).unwrap();
        } else {
            f.write(&path, b"");
        }
    }
    f.plan(&[]);
    f.write("problems/p/overflow", b"");
    let mut c = f.command(&["archive", "p"]);
    c.arg("--to").arg(&f.archive.0);
    let out = f.unchanged(c, 8);
    assert!(String::from_utf8_lossy(&out.stderr).contains("snapshot_too_large"));
    for i in 9_998..19_998 {
        f.write(&format!("problems/p/e{i:05}"), b"");
    }
    let mut c = f.command(&["archive", "p"]);
    c.arg("--to").arg(&f.archive.0);
    let out = f.unchanged(c, 8);
    assert!(String::from_utf8_lossy(&out.stderr).contains("inventory_too_large"));
}

#[test]
fn home_roots_choose_first_without_creating_a_marker() {
    let f = Fixture::new();
    let home = Directory::new();
    fs::create_dir(home.path("archive")).unwrap();
    fs::create_dir(home.path("second")).unwrap();
    f.write(
        "cpforge.toml",
        "schema=1\n[archive]\nroots=['~/archive','~/second']\n",
    );
    let before = snapshot(&home.0);
    let mut c = f.command(&["archive", "p", "--json"]);
    c.env("HOME", &home.0).env("USERPROFILE", &home.0);
    let out = f.unchanged(c, 0);
    let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
    let root = cpforge::report::wire::decode_native(
        &serde_json::to_vec(&plan["problems"][0]["destination"]["root"]).unwrap(),
    )
    .unwrap();
    assert_eq!(
        PathBuf::from(root),
        cpforge::storage::paths::plain(&fs::canonicalize(home.path("archive")).unwrap())
    );
    assert_eq!(snapshot(&home.0), before);
}
#[test]
fn binding_includes_discarded_bytes_layout_root_and_execute_bit() {
    let f = Fixture::new();
    f.write("cpforge.toml", "schema=1\n[archive]\ndiscard=['sources']\n");
    let before = f.plan(&[])["plan"].clone();
    f.write("problems/p/main.cpp", b"changed");
    assert_ne!(f.plan(&[])["plan"], before);
    let before = f.plan(&[])["plan"].clone();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = f.path("problems/p/main.cpp");
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        fs::set_permissions(path, fs::Permissions::from_mode(mode ^ 0o100)).unwrap();
        assert_ne!(f.plan(&[])["plan"], before);
    }
    #[cfg(windows)]
    let _ = before;
    let before = f.plan(&[])["plan"].clone();
    f.write(
        "cpforge.toml",
        "schema=1\n[archive]\ndiscard=['sources']\nlayout='exports/{site}/{problem_id}'\n",
    );
    assert_ne!(f.plan(&[])["plan"], before);
    let before = f.plan(&[])["plan"].clone();
    let root = Directory::new();
    let mut c = f.command(&["archive", "p", "--json"]);
    c.arg("--to").arg(&root.0);
    let out = f.unchanged(c, 0);
    let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_ne!(plan["plan"], before);
    assert!(snapshot(&root.0).is_empty());
}
