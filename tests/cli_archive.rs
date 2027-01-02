//! Read-only archive plans use real binaries and contract-shaped on-disk records.
mod layout_support;
#[allow(dead_code)] // Shared helpers; this file uses only some of them.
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
#[derive(Debug, PartialEq, Eq)]
enum SavedEntry {
    Directory,
    File { size: u64, sha256: String },
    Link(PathBuf),
    Special,
}
fn saved_file(mut file: fs::File) -> SavedEntry {
    use std::io::Read;
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buffer = [0; 64 * 1024];
    loop {
        let n = file.read(&mut buffer).unwrap();
        if n == 0 {
            break;
        }
        size += n as u64;
        hash.update(&buffer[..n]);
    }
    SavedEntry::File {
        size,
        sha256: format!("{:x}", hash.finalize()),
    }
}
#[cfg(windows)]
fn snapshot(root: &Path) -> BTreeMap<PathBuf, SavedEntry> {
    use std::os::windows::fs::MetadataExt;
    // Extended paths also let the fixture inspect reserved device spellings.
    let root = fs::canonicalize(root).unwrap();
    let mut result = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let name = PathBuf::from(entry.file_name());
        let meta = fs::symlink_metadata(entry.path()).unwrap();
        if meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            result.insert(name, SavedEntry::Link(fs::read_link(entry.path()).unwrap()));
        } else if meta.is_dir() {
            result.insert(name.clone(), SavedEntry::Directory);
            for (path, bytes) in snapshot(&entry.path()) {
                result.insert(name.join(path), bytes);
            }
        } else if meta.is_file() {
            result.insert(name, saved_file(fs::File::open(entry.path()).unwrap()));
        } else {
            result.insert(name, SavedEntry::Special);
        }
    }
    result
}
#[cfg(unix)]
fn snapshot(root: &Path) -> BTreeMap<PathBuf, SavedEntry> {
    use std::ffi::{CStr, CString, OsString};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStringExt;
    fn walk(parent: fs::File) -> BTreeMap<PathBuf, SavedEntry> {
        let mut result = BTreeMap::new();
        // SAFETY: parent is a live directory; fdopendir owns the duplicated descriptor.
        let fd = unsafe { libc::fcntl(parent.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        assert!(fd >= 0);
        let dir = unsafe { libc::fdopendir(fd) };
        assert!(!dir.is_null());
        loop {
            // SAFETY: dir is live and this is its only iterator.
            let entry = unsafe { libc::readdir(dir) };
            if entry.is_null() {
                break;
            }
            // SAFETY: readdir returned a terminated name, copied before advancing.
            let bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
            if bytes == b"." || bytes == b".." {
                continue;
            }
            let name = PathBuf::from(OsString::from_vec(bytes.to_vec()));
            let c_name = CString::new(bytes).unwrap();
            let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
            // SAFETY: the descriptor, name and writable stat are live; links are not followed.
            assert_eq!(
                unsafe {
                    libc::fstatat(
                        parent.as_raw_fd(),
                        c_name.as_ptr(),
                        stat.as_mut_ptr(),
                        libc::AT_SYMLINK_NOFOLLOW,
                    )
                },
                0
            );
            // SAFETY: fstatat succeeded.
            let stat = unsafe { stat.assume_init() };
            let kind = stat.st_mode & libc::S_IFMT;
            if kind == libc::S_IFLNK {
                let mut target = vec![0; 65_536];
                // SAFETY: parent, terminated name and writable buffer are live.
                let len = unsafe {
                    libc::readlinkat(
                        parent.as_raw_fd(),
                        c_name.as_ptr(),
                        target.as_mut_ptr().cast(),
                        target.len(),
                    )
                };
                assert!(len >= 0 && (len as usize) < target.len());
                target.truncate(len as usize);
                result.insert(
                    name,
                    SavedEntry::Link(PathBuf::from(OsString::from_vec(target))),
                );
            } else if kind == libc::S_IFDIR || kind == libc::S_IFREG {
                // SAFETY: parent and name are live; O_NOFOLLOW prevents opening a link.
                let child = unsafe {
                    libc::openat(
                        parent.as_raw_fd(),
                        c_name.as_ptr(),
                        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    )
                };
                assert!(child >= 0, "{}", std::io::Error::last_os_error());
                // SAFETY: openat returned a newly owned descriptor.
                let file = unsafe { fs::File::from_raw_fd(child) };
                if kind == libc::S_IFDIR {
                    result.insert(name.clone(), SavedEntry::Directory);
                    for (path, entry) in walk(file) {
                        result.insert(name.join(path), entry);
                    }
                } else {
                    result.insert(name, saved_file(file));
                }
            } else {
                result.insert(name, SavedEntry::Special);
            }
        }
        // SAFETY: dir owns the duplicated descriptor and is no longer used.
        assert_eq!(unsafe { libc::closedir(dir) }, 0);
        result
    }
    walk(fs::File::open(root).unwrap())
}
/// A catalog entry: id, origin and the download's (input, answer) bytes.
type CatalogRecord<'a> = (&'a str, &'a str, Option<(&'a [u8], &'a [u8])>);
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
        Self::with_layout(problem, identity, "flat")
    }
    fn with_layout(problem: &'static str, identity: &'static str, layout: &str) -> Self {
        let f = Self {
            workspace: Directory::new(),
            archive: Directory::new(),
            problem,
            identity,
        };
        f.write("cpforge.toml", "schema=1\n");
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        f.write("user.toml", "schema=1\n");
        f.write("problems/p/problem.toml", BASE.replace("local:p", identity));
        f.write("problems/p/main.cpp", "int main() {}\n");
        drop(f.workspace.lock().acquire("fixture").unwrap());
        f
    }
    fn path(&self, path: &str) -> PathBuf {
        let relative = path
            .split('/')
            .map(|part| if part == "p" { self.problem } else { part })
            .collect::<PathBuf>();
        layout_support::path(&self.workspace.0, relative)
    }
    fn write(&self, path: &str, data: impl AsRef<[u8]>) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }
    fn command(&self, args: &[&str]) -> Command {
        self.configured_command(args, false)
    }
    fn trusted_command(&self, args: &[&str]) -> Command {
        self.configured_command(args, true)
    }
    fn configured_command(&self, args: &[&str], default_user: bool) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cpf"));
        c.current_dir(&self.workspace.0);
        if !default_user {
            c.arg("--config").arg(self.path("user.toml"));
        }
        c.args(args.iter().map(|arg| {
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
        .env_remove("CPF_STORAGE_ORG_NOW")
        .env_remove("CPF_STORAGE_CRASH_AT")
        .env_remove("CPF_STORAGE_CRASH_FILE")
        .env_remove("CPF_STORAGE_PAUSE_AT")
        .env_remove("CPF_STORAGE_ARCHIVE_ENTRIES")
        .env_remove("CPF_STORAGE_ARCHIVE_FILE_BYTES")
        .env_remove("CPF_STORAGE_ARCHIVE_TOTAL_BYTES")
        .env_remove("CPF_STORAGE_ARCHIVE_FAULT")
        .env_remove("CPF_STORAGE_RETIRE_FAULT")
        .env_remove("CPF_STORAGE_TRASH_BACKEND")
        .env_remove("CPF_STORAGE_TRASH_DIR")
        .env_remove("CPF_STORAGE_TRASH_COUNT")
        .env_remove("CPF_STORAGE_ARCHIVE_FILESYSTEM")
        .env_remove("CPF_STORAGE_FSYNC_TRACE");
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
    fn refuse(&self, reason: &str) {
        for apply in [false, true] {
            for json in [false, true] {
                let mut c = self.command(&["archive", "p"]);
                c.arg("--to").arg(&self.archive.0);
                if apply {
                    c.arg("--apply");
                }
                if json {
                    c.arg("--json");
                }
                let out = self.unchanged(c, 8);
                let message = if json {
                    let error: Value = serde_json::from_slice(&out.stdout).unwrap();
                    assert_eq!(error["document"], "error");
                    error["error"]["message"].as_str().unwrap().to_owned()
                } else {
                    String::from_utf8(out.stderr).unwrap()
                };
                // JSON messages are bounded (report text cap); long temporary
                // paths can push the reason past it. The human form is never cut.
                if json && message.ends_with('…') {
                    continue;
                }
                for reason in reason.lines() {
                    assert!(message.contains(reason), "expected {reason:?}: {message}");
                }
            }
        }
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
    fn catalog(&self, records: &[CatalogRecord<'_>]) {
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
        assert_eq!(classes[class].1, class != "submit", "{class}");
    }
    assert!(!classes["submit"].1);
    let plan = f.plan(&[]);
    assert_eq!(plan["document"], "archive_plan");
    assert_eq!(
        plan["problems"][0]["other_files"],
        serde_json::json!(["README.txt", "helpers.hpp"])
    );
    // Export this complete classification fixture using the default lists.
    let before = snapshot(&f.workspace.0);
    let mut export = f.command(&["archive", "p", "--apply", "--cleanup", "keep", "--json"]);
    export.arg("--to").arg(&f.archive.0);
    publication::output(export, 0);
    let paths = publication::published(&f);
    assert_eq!(paths.len(), 1);
    publication::verify_payload(&f, &paths[0]);
    for (relative, entry) in snapshot(&f.path("problems/p")) {
        if relative == Path::new("problem.toml") {
            continue; // Only archived_at differs; verify_payload checks its source hash.
        }
        let payload = paths[0].join("problem").join(&relative);
        match entry {
            SavedEntry::File { .. } => assert_eq!(
                fs::read(&payload).unwrap(),
                fs::read(f.path("problems/p").join(relative)).unwrap()
            ),
            SavedEntry::Directory => assert!(payload.is_dir()),
            _ => panic!("unexpected fixture entry"),
        }
    }
    assert!(!paths[0].join("submit").exists());
    assert_eq!(snapshot(&f.workspace.0), before);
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
    let f = Fixture::with_identity("atcoder-abc400_a", "atcoder:abc400_a");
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
    let mut apply = f.command(&["archive", "p", "--apply", "--plan", "old"]);
    apply.arg("--to").arg(&f.archive.0);
    let out = f.unchanged(apply, 8);
    assert!(String::from_utf8_lossy(&out.stderr).contains("the archive plan changed"));
    f.unchanged(f.command(&["archive", "--resume"]), 0);
    let mut contest = f.command(&["archive", "contest:c", "--json"]);
    contest.arg("--to").arg(&f.archive.0);
    let out = f.unchanged(contest, 0);
    let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(plan["target"]["kind"], "contest");
}
#[test]
fn roots_configuration_and_layout_refusals() {
    let f = Fixture::new();
    for args in [
        &["archive", "p", "--to", "rel/dir"][..],
        &["archive", "p", "--to", "~other/x"],
        &["archive", "p"],
        &["restore", "snapshot", "--root", "rel"],
        &["restore", "snapshot", "--root", "~other/x"],
    ] {
        let out = f.unchanged(f.command(args), 7);
        let message = String::from_utf8_lossy(&out.stderr);
        assert!(
            message.contains(if args.len() == 2 {
                "no archive folder is set"
            } else {
                "absolute or start with ~/"
            }),
            "{message}"
        );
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
        "schema=1\n[archive]\nroots=['~/cp-archive','~/second']\n",
    );
    fs::create_dir(f.path("cp-archive")).unwrap();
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
    // valid, too_new, malformed syntax, malformed fields, unreadable (non-file).
    for journal in [
        valid,
        "schema=99\n".into(),
        "broken [".into(),
        "schema=1\nunknown=true\n".into(),
    ] {
        f.write(".cpforge/fetch/p/journal.toml", journal);
        f.refuse("fetch_incomplete");
    }
    fs::remove_file(f.path(".cpforge/fetch/p/journal.toml")).unwrap();
    fs::create_dir(f.path(".cpforge/fetch/p/journal.toml")).unwrap();
    f.refuse("fetch_incomplete");
    fs::remove_dir(f.path(".cpforge/fetch/p/journal.toml")).unwrap();
    #[cfg(unix)]
    {
        // An existing dangling journal link must also block planning, even
        // though a reader following it would classify its target as missing.
        std::os::unix::fs::symlink("missing.toml", f.path(".cpforge/fetch/p/journal.toml"))
            .unwrap();
        f.refuse("fetch_incomplete");
        fs::remove_file(f.path(".cpforge/fetch/p/journal.toml")).unwrap();
    }
    for (record, reason) in [
        ("schema=99\n", "too_new"),
        ("bad [", "malformed"),
        (
            "schema=1\n[problem]\nid='local:q'\n",
            "the problem identity does not match its folder",
        ),
    ] {
        f.write("problems/p/problem.toml", record);
        f.refuse(reason);
    }
    f.write("problems/p/problem.toml", BASE);
    for (catalog, reason) in [
        ("schema=99\n", "too_new"),
        ("bad [", "malformed"),
        ("[[test]]\nid='bad'\n", "malformed"),
    ] {
        f.write("problems/p/tests.toml", catalog);
        f.refuse(reason);
    }
}
fn object_identity(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let metadata = fs::metadata(path).unwrap();
        format!("unix:{}:{}", metadata.dev(), metadata.ino())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, GetFileInformationByHandle,
        };
        let file = fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .unwrap();
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle is live and info is writable during the call.
        assert_ne!(
            unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) },
            0
        );
        format!(
            "windows:{}:{}",
            info.dwVolumeSerialNumber,
            (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow)
        )
    }
}
#[test]
fn retiring_transaction_with_a_missing_source_object_refuses() {
    let f = Fixture::new();
    let source_object = object_identity(&f.path("problems/p"));
    let sid = "p-20261123T101500000Z-0123456789abcdef";
    let (snapshot_path, mut manifest) =
        complete_snapshot(&f, sid, "local:p", "2026-11-23T10:15:00.000Z");
    manifest["plan"] = f.plan(&["--cleanup", "quarantine"])["plan"].clone();
    manifest["cleanup"] = "quarantine".into();
    manifest["source_object"] = source_object.clone().into();
    let manifest = serde_json::to_vec(&manifest).unwrap();
    fs::write(snapshot_path.join("manifest.json"), &manifest).unwrap();
    let entries: Vec<_> = [("main.cpp", "sources", "keep"), ("problem.toml", "metadata", "keep")].into_iter().map(|(name, class, decision)| {
        let path = f.path("problems/p").join(name);
        let bytes = fs::read(&path).unwrap();
        serde_json::json!({"tree": "problem", "path": name, "kind": "file", "size": bytes.len().to_string(),
            "sha256": sha(&bytes), "exec": false, "object": object_identity(&path), "class": class, "decision": decision})
    }).collect();
    let inventory = serde_json::json!({"schema": 1, "document": "archive_plan_inventory",
        "platform": if cfg!(windows) { "windows" } else { "unix" }, "entries": entries});
    let path = format!(".cpforge/archive/{TXN}");
    f.write(
        &format!("{path}/plan.json"),
        serde_json::to_vec(&inventory).unwrap(),
    );
    // A different, otherwise valid problem now occupies the source path. Neither
    // that object nor retired/ is the recorded source, so recovery must leave it.
    fs::rename(f.path("problems/p"), f.path("previous-problem")).unwrap();
    f.write("problems/p/problem.toml", BASE);
    f.write("problems/p/main.cpp", b"replacement source");
    assert_ne!(object_identity(&f.path("problems/p")), source_object);
    fs::remove_dir_all(f.path("previous-problem")).unwrap();
    // TOML literal strings retain native Windows separators in snapshot_path.
    let journal = format!(
        "schema=1\nkind='problem'\ntxn='{TXN}'\nphase='retiring'\nidentity='local:p'\ndir='p'\nsnapshot='{sid}'\nsnapshot_path='{}'\nmanifest_sha256='{}'\ncleanup='quarantine'\nsource_object='{source_object}'\nclear_selection=false\n",
        snapshot_path.display(),
        sha(&manifest),
    );
    f.write(&format!("{path}/journal.toml"), journal);
    f.write(&format!("{path}/lease"), b"");
    f.refuse(&format!("archive_incomplete: {}", f.path(&path).display()));
}
#[cfg(unix)]
#[test]
fn unreadable_catalog_and_fetch_journal_refuse_in_both_modes() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid only reads process identity; root bypasses permission bits.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("permission fixture skipped: root bypasses mode 000");
        return;
    }
    let f = Fixture::new();
    for (path, reason) in [
        ("problems/p/tests.toml", "tests.toml: unreadable"),
        (".cpforge/fetch/p/journal.toml", "fetch_incomplete"),
    ] {
        f.write(path, "schema=1\n");
        let workspace = snapshot(&f.workspace.0);
        let archive = snapshot(&f.archive.0);
        let permissions = fs::metadata(f.path(path)).unwrap().permissions();
        for apply in [false, true] {
            let mut c = f.command(&["archive", "p"]);
            c.arg("--to").arg(&f.archive.0);
            if apply {
                c.arg("--apply");
            }
            fs::set_permissions(f.path(path), fs::Permissions::from_mode(0o000)).unwrap();
            let out = c.output().unwrap();
            assert_eq!(
                fs::metadata(f.path(path)).unwrap().permissions().mode() & 0o777,
                0
            );
            fs::set_permissions(f.path(path), permissions.clone()).unwrap();
            assert_eq!(out.status.code(), Some(8), "{out:?}");
            assert!(
                String::from_utf8_lossy(&out.stderr).contains(reason),
                "{out:?}"
            );
            assert_eq!(snapshot(&f.workspace.0), workspace);
            assert_eq!(snapshot(&f.archive.0), archive);
        }
        fs::remove_file(f.path(path)).unwrap();
    }
}
#[cfg(feature = "storage-test-hooks")]
#[test]
fn scaled_shared_limits_check_written_payload() {
    let f = Fixture::new();
    f.write("problems/p/large", vec![0; 512]);
    let run = |file: &str, total: &str, entries: &str, code: i32| {
        let mut c = f.command(&["archive", "p", "--json"]);
        c.arg("--to")
            .arg(&f.archive.0)
            .env("CPF_STORAGE_ARCHIVE_FILE_BYTES", file)
            .env("CPF_STORAGE_ARCHIVE_TOTAL_BYTES", total)
            .env("CPF_STORAGE_ARCHIVE_ENTRIES", entries);
        let out = f.unchanged(c, code);
        if code == 8 {
            let error: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert!(
                error["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("snapshot_too_large"),
                "{error}"
            );
        }
        out
    };
    let mut staged: toml_edit::DocumentMut = BASE.parse().unwrap();
    staged["problem"]["archived_at"] = toml_edit::value("2000-01-01T00:00:00.000Z");
    let total = staged.to_string().len() + 14 + 512;
    run("512", &total.to_string(), "3", 0);
    run("512", &(total - 1).to_string(), "3", 8);
    run("511", "1024", "3", 8);
    run("512", "512", "3", 8);
    run("512", "1024", "2", 8);
    // The staged metadata, including archived_at, must fit even when the
    // source metadata would fit the lower bound.
    f.write("problems/p/large", b"");
    let staged_size = staged.to_string().len();
    run(&staged_size.to_string(), "1024", "3", 0);
    let out = run(&(staged_size - 1).to_string(), "1024", "3", 8);
    let error: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains(&format!("file_bytes={staged_size}"))
    );
    f.write("problems/p/large", vec![0; 512]);
    f.write("cpforge.toml", "schema=1\n[archive]\ndiscard=['sources']\n");
    f.write("problems/p/main.cpp", vec![0; 513]);
    run("512", "1024", "3", 0);
}

// Use descriptor-relative creation on Unix: macOS PATH_MAX is smaller than
// this deliberately invalid tree-relative path plus the temporary root.
fn payload_file(root: &Path, components: &[String]) {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::fd::{AsRawFd, FromRawFd};
        let mut parent = fs::File::open(root).unwrap();
        for (index, component) in components.iter().enumerate() {
            let name = CString::new(component.as_str()).unwrap();
            let last = index == components.len() - 1;
            if !last {
                // SAFETY: parent and the terminated component are live.
                assert_eq!(
                    unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) },
                    0
                );
            }
            let flags = if last {
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL
            } else {
                libc::O_RDONLY | libc::O_DIRECTORY
            };
            // SAFETY: descriptor and name are live, and mode accompanies O_CREAT.
            let fd = unsafe {
                libc::openat(
                    parent.as_raw_fd(),
                    name.as_ptr(),
                    flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    0o600,
                )
            };
            assert!(fd >= 0, "{}", std::io::Error::last_os_error());
            // SAFETY: openat returned a newly owned descriptor.
            let file = unsafe { fs::File::from_raw_fd(fd) };
            if last {
                use std::io::Write;
                (&file).write_all(b"payload").unwrap();
            }
            parent = file;
        }
    }
    #[cfg(windows)]
    {
        let mut path = fs::canonicalize(root).unwrap();
        for component in components {
            path.push(component);
        }
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"payload").unwrap();
    }
}
#[test]
fn payload_depth_and_portable_names_refuse_with_paths() {
    for (depth, width) in [(33, 1), (5, 204)] {
        let f = Fixture::new();
        let components: Vec<_> = (0..depth)
            .map(|index| "x".repeat(width + usize::from(depth == 5 && index == depth - 1)))
            .collect();
        let relative = components.join("/");
        assert_eq!(relative.split('/').count(), depth);
        if depth == 5 {
            assert_eq!(relative.len(), 1025);
        }
        payload_file(&f.path("problems/p"), &components);
        let mut c = f.command(&["archive", "p"]);
        c.arg("--to").arg(&f.archive.0);
        let out = f.unchanged(c, 8);
        let message = String::from_utf8_lossy(&out.stderr);
        let path = components
            .iter()
            .fold(f.path("problems/p"), |base, part| base.join(part));
        assert!(message.contains("path_too_long"), "{message}");
        assert!(message.contains(&path.display().to_string()), "{message}");
    }
    // Extended paths allow CON.txt to exist on Windows without device aliasing.
    let f = Fixture::new();
    payload_file(&f.path("problems/p"), &["CON.txt".into()]);
    f.refuse(&format!(
        "unportable_name: {}",
        f.path("problems/p/CON.txt").display()
    ));
    #[cfg(unix)]
    for name in ["a:b", "x."] {
        let f = Fixture::new();
        f.write(&format!("problems/p/{name}"), b"x");
        f.refuse(&format!(
            "unportable_name: {}",
            f.path(&format!("problems/p/{name}")).display()
        ));
    }
    #[cfg(target_os = "linux")]
    {
        let f = Fixture::new();
        f.write("problems/p/A.txt", b"A");
        f.write("problems/p/a.txt", b"a");
        f.refuse(&format!(
            "name_collision: {}\nname_collision: {}",
            f.path("problems/p/A.txt").display(),
            f.path("problems/p/a.txt").display()
        ));
    }
}
#[cfg(unix)]
#[test]
fn links_and_special_files_are_never_opened() {
    use std::os::unix::ffi::OsStrExt;
    let f = Fixture::new();
    let path = f.path("problems/p/link");
    std::os::unix::fs::symlink("main.cpp", &path).unwrap();
    f.refuse(&format!("link_in_payload: {}", path.display()));
    fs::remove_file(&path).unwrap();
    let path = f.path("problems/p/pipe");
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: name is NUL-terminated and mkfifo retains no pointers.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    f.refuse(&format!("special_file: {}", path.display()));
}
#[cfg(windows)]
#[test]
fn junction_in_payload_is_refused_without_following_it() {
    let f = Fixture::new();
    let target = Directory::new();
    fs::write(target.path("sentinel"), b"outside payload").unwrap();
    let before = snapshot(&target.0);
    let path = f.path("problems/p/junction");
    let out = Command::new("cmd.exe")
        .args(["/C", "mklink", "/J"])
        .arg(&path)
        .arg(&target.0)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    f.refuse(&format!("link_in_payload: {}", path.display()));
    assert_eq!(snapshot(&target.0), before);
    fs::remove_dir(path).unwrap();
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
    assert!(String::from_utf8_lossy(&out.stderr).contains("snapshot_too_large: entries=10001"));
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
    fs::create_dir(home.path("cp-archive")).unwrap();
    fs::create_dir(home.path("second")).unwrap();
    f.write(
        "cpforge.toml",
        "schema=1\n[archive]\nroots=['~/cp-archive','~/second']\n",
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
        cpforge::storage::paths::plain(&fs::canonicalize(home.path("cp-archive")).unwrap())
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

#[cfg(target_os = "linux")]
#[test]
#[ignore = "hashes an unscaled 1 GiB logical payload; run separately in CI"]
fn unscaled_gibibyte_payload_limits() {
    const GIB: u64 = 1_073_741_824;
    const FILE: u64 = 268_435_456;
    let f = Fixture::new();
    let mut staged: toml_edit::DocumentMut = BASE.parse().unwrap();
    staged["problem"]["archived_at"] = toml_edit::value("2000-01-01T00:00:00.000Z");
    let metadata = staged.to_string().len() as u64
        + fs::metadata(f.path("problems/p/main.cpp")).unwrap().len();
    for index in 0..4 {
        let size = if index == 3 { FILE - metadata } else { FILE };
        fs::File::create(f.path(&format!("problems/p/large-{index}")))
            .unwrap()
            .set_len(size)
            .unwrap();
    }
    // The walker must count and hash logical zero bytes, regardless of allocation.
    let plan = f.plan(&[]);
    let bytes: u64 = plan["problems"][0]["classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["bytes"].as_str().unwrap().parse::<u64>().unwrap())
        .sum();
    assert_eq!(
        bytes + staged.to_string().len() as u64 - BASE.len() as u64,
        GIB
    );
    let mut c = f.command(&["archive", "p", "--apply", "--cleanup", "keep", "--json"]);
    c.arg("--to").arg(&f.archive.0);
    let out = c.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let sid = report["problems"][0]["snapshot"]["id"].as_str().unwrap();
    let path = f.archive.0.join("local").join("p").join(sid);
    let manifest = cpforge::archive::manifest::decode(
        fs::File::open(path.join("manifest.json")).unwrap(),
        sid,
    )
    .unwrap();
    assert_eq!(
        manifest["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["size"].as_str().unwrap().parse::<u64>().unwrap())
            .sum::<u64>(),
        GIB
    );
    for entry in manifest["entries"].as_array().unwrap() {
        let path = path.join("problem").join(entry["path"].as_str().unwrap());
        assert_eq!(
            saved_file(fs::File::open(path).unwrap()),
            SavedEntry::File {
                size: entry["size"].as_str().unwrap().parse().unwrap(),
                sha256: entry["sha256"].as_str().unwrap().to_owned(),
            }
        );
    }
    // Exercise the same unscaled boundary through the real restore command.
    fs::rename(f.path("problems/p"), f.path("original-p")).unwrap();
    let mut restore = f.command(&["restore"]);
    restore.arg(&path).arg("--json");
    let out = restore.output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    for entry in manifest["entries"].as_array().unwrap() {
        let restored = entry["path"]
            .as_str()
            .unwrap()
            .split('/')
            .fold(f.path("problems/p"), |p, c| p.join(c));
        assert_eq!(
            saved_file(fs::File::open(restored).unwrap()),
            SavedEntry::File {
                size: entry["size"].as_str().unwrap().parse().unwrap(),
                sha256: entry["sha256"].as_str().unwrap().to_owned(),
            }
        );
    }
    fs::remove_dir_all(f.path("problems/p")).unwrap();
    fs::rename(f.path("original-p"), f.path("problems/p")).unwrap();
    let last = fs::OpenOptions::new()
        .write(true)
        .open(f.path("problems/p/large-3"))
        .unwrap();
    last.set_len(FILE - metadata + 1).unwrap();
    let mut c = f.command(&["archive", "p"]);
    c.arg("--to").arg(&f.archive.0);
    let out = f.unchanged(c, 8);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("snapshot_too_large: total_bytes=1073741825")
    );
    last.set_len(FILE - metadata).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(f.path("problems/p/large-0"))
        .unwrap()
        .set_len(FILE + 1)
        .unwrap();
    let mut c = f.command(&["archive", "p"]);
    c.arg("--to").arg(&f.archive.0);
    let out = f.unchanged(c, 8);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("snapshot_too_large: file_bytes=268435457")
    );
}

fn complete_snapshot(f: &Fixture, sid: &str, identity: &str, time: &str) -> (PathBuf, Value) {
    fs::create_dir_all(f.archive.path(".cpforge-archive")).unwrap();
    fs::write(
        f.archive.path(".cpforge-archive").join("root.toml"),
        "schema=1\n",
    )
    .unwrap();
    fs::write(f.archive.path(".cpforge-archive").join("lock"), b"").unwrap();
    let identity_parsed = cpforge::names::ProblemIdentity::parse(identity).unwrap();
    let dir = identity_parsed.name().as_str();
    let path = f.archive.path("local").join("p").join(sid);
    fs::create_dir_all(path.join("problem")).unwrap();
    let mut metadata: toml_edit::DocumentMut = BASE.replace("local:p", identity).parse().unwrap();
    metadata["problem"]["archived_at"] = toml_edit::value(time);
    let metadata = metadata.to_string();
    fs::write(path.join("problem").join("problem.toml"), &metadata).unwrap();
    let config = f
        .command(&["--problem", "p", "config", "show", "--json"])
        .output()
        .unwrap();
    assert!(config.status.success(), "{config:?}");
    fs::write(path.join("config.json"), &config.stdout).unwrap();
    let summary = serde_json::json!({
        "schema": 1, "document": "archive_summary", "platform": if cfg!(windows) { "windows" } else { "unix" },
        "snapshot": sid, "kind": "problem", "identity": identity, "dir": dir,
        "title": null, "url": null, "tags": [], "status": null,
        "created_at": null, "updated_at": null, "solved_at": null, "archived_at": time,
        "contests": [], "layout_path": "local/p", "title_truncated": false, "url_truncated": false
    });
    let summary = serde_json::to_vec(&summary).unwrap();
    fs::write(path.join("summary.json"), &summary).unwrap();
    let source = BASE.replace("local:p", identity);
    let plan = f.plan(&["--cleanup", "keep"]);
    let main = fs::read(f.path("problems/p/main.cpp")).unwrap();
    fs::write(path.join("problem").join("main.cpp"), &main).unwrap();
    let layout = if identity == "local:p" {
        serde_json::json!({"template": "{site}/{problem_id}", "values": [{"name": "site", "value": "local"}, {"name": "problem_id", "value": "p"}], "path": "local/p"})
    } else {
        serde_json::json!({"template": "local/p", "values": [], "path": "local/p"})
    };
    let manifest = serde_json::json!({
        "schema": 1, "document": "archive_manifest", "platform": if cfg!(windows) { "windows" } else { "unix" },
        "snapshot": sid, "kind": "problem", "created_at": time, "cpf_version": env!("CARGO_PKG_VERSION"),
        "identity": identity, "dir": dir, "layout": layout,
        "plan": plan["plan"], "profile": null, "cleanup": "keep", "contests": [], "contests_dropped": 0,
        "source_object": object_identity(&f.path("problems/p")),
        "entries": [
            {"tree": "problem", "path": "main.cpp", "kind": "file", "class": "sources",
             "size": main.len().to_string(), "sha256": sha(&main), "source_sha256": null, "exec": false},
            {"tree": "problem", "path": "problem.toml", "kind": "file", "class": "metadata",
             "size": metadata.len().to_string(), "sha256": sha(metadata.as_bytes()), "source_sha256": sha(source.as_bytes()), "exec": false}],
        "omissions": [], "externals": plan["problems"][0]["externals"], "externals_dropped": 0,
        "summary_sha256": sha(&summary), "config_sha256": sha(&config.stdout)
    });
    fs::write(
        path.join("manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    (path, manifest)
}

#[test]
fn existing_snapshots_are_reported_without_applying_conflict_policy() {
    let f = Fixture::new();
    let older = "p-20261123T101500000Z-0123456789abcdef";
    let newer = "p-20261124T101500000Z-0123456789abcdef";
    complete_snapshot(&f, older, "local:p", "2026-11-23T10:15:00.000Z");
    let (newer_path, newer_manifest) =
        complete_snapshot(&f, newer, "local:p", "2026-11-24T10:15:00.000Z");
    let other = "p-20261125T101500000Z-0123456789abcdef";
    complete_snapshot(&f, other, "local:q", "2026-11-25T10:15:00.000Z");
    let incomplete = "p-20261126T101500000Z-0123456789abcdef";
    fs::create_dir(f.archive.path("local").join("p").join(incomplete)).unwrap();
    // Snapshot-like directories in a nested layout are not direct children.
    let nested = f.archive.path("local").join("p").join("nested").join(newer);
    fs::create_dir_all(&nested).unwrap();
    fs::write(
        nested.join("manifest.json"),
        serde_json::to_vec(&newer_manifest).unwrap(),
    )
    .unwrap();
    for mode in ["error", "new", "reuse-identical"] {
        for json in [false, true] {
            let mut c = f.command(&["archive", "p", "--on-existing", mode]);
            c.arg("--to").arg(&f.archive.0);
            if json {
                c.arg("--json");
            }
            let out = f.unchanged(c, 0);
            let stderr = String::from_utf8(out.stderr).unwrap();
            assert_eq!(stderr.matches("existing snapshot:").count(), 2, "{stderr}");
            assert!(
                stderr.find(newer).unwrap() < stderr.find(older).unwrap(),
                "{stderr}"
            );
            assert!(
                !stderr.contains(other) && !stderr.contains(incomplete),
                "{stderr}"
            );
            assert!(stderr.contains(&format!("on_existing={mode}")));
            if json {
                let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
                assert_eq!(plan["document"], "archive_plan");
            }
        }
    }
    for invalid in [
        {
            let mut v = newer_manifest.clone();
            v["schema"] = 2.into();
            serde_json::to_vec(&v).unwrap()
        },
        {
            let mut v = newer_manifest.clone();
            v["entries"][0]["size"] = "01".into();
            serde_json::to_vec(&v).unwrap()
        },
        {
            let mut v = newer_manifest.clone();
            v["entries"][0]["path"] = "../escape".into();
            serde_json::to_vec(&v).unwrap()
        },
        {
            let mut v = newer_manifest.clone();
            v["entries"][1]["source_sha256"] = Value::Null;
            serde_json::to_vec(&v).unwrap()
        },
        b"{\"schema\":1,\"schema\":1}".to_vec(),
    ] {
        fs::write(newer_path.join("manifest.json"), invalid).unwrap();
        let mut c = f.command(&["archive", "p", "--json"]);
        c.arg("--to").arg(&f.archive.0);
        let out = f.unchanged(c, 0);
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(stderr.matches("existing snapshot:").count(), 1, "{stderr}");
        assert!(
            stderr.contains("snapshot invalid:") && stderr.contains(newer),
            "{stderr}"
        );
    }
}

#[cfg(feature = "storage-test-hooks")]
mod plan_races {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::{Child, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    #[derive(Debug)]
    struct Running(Child);
    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn refuse_after_change(f: &Fixture, point: &str, reason: &str, change: impl FnOnce()) {
        let mut command = f.command(&["archive", "p", "--json"]);
        command
            .arg("--to")
            .arg(&f.archive.0)
            .env("CPF_STORAGE_PAUSE_AT", point)
            .env_remove("CPF_STORAGE_BARRIER_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = Running(command.spawn().unwrap());
        let stdout = child.0.stdout.take().unwrap();
        let (sender, receiver) = mpsc::channel();
        // Keep stdout open and drain it through process exit, including on
        // Windows where closing it early can affect other concurrent tests.
        let reader = std::thread::spawn(move || {
            let mut stdout = BufReader::new(stdout);
            let mut marker = String::new();
            stdout.read_line(&mut marker).unwrap();
            sender.send(marker).unwrap();
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes).unwrap();
            bytes
        });
        let marker = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("archive plan barrier");
        assert_eq!(marker.trim_end(), format!("CPF-PAUSED {point}"));
        change();
        let workspace = snapshot(&f.workspace.0);
        let archive = snapshot(&f.archive.0);
        child.0.stdin.as_mut().unwrap().write_all(b"x").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "archive plan hung after {point}");
            std::thread::sleep(Duration::from_millis(10));
        };
        let stdout = reader.join().unwrap();
        let mut stderr = Vec::new();
        child
            .0
            .stderr
            .take()
            .unwrap()
            .read_to_end(&mut stderr)
            .unwrap();
        let output = Output {
            status,
            stdout,
            stderr,
        };
        assert_eq!(output.status.code(), Some(8), "{output:?}");
        let document: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(document["document"], "error", "{output:?}");
        assert!(
            document["error"]["message"]
                .as_str()
                .unwrap()
                .contains(reason),
            "{output:?}"
        );
        assert_eq!(snapshot(&f.workspace.0), workspace);
        assert_eq!(snapshot(&f.archive.0), archive);
    }

    #[test]
    fn catalog_changes_between_locked_read_and_inventory_refuse() {
        for change in ["edit", "remove", "add", "directory", "comment"] {
            let f = Fixture::new();
            f.write(
                "cpforge.toml",
                "schema=1\n[archive]\ndiscard=['tests:sample']\n",
            );
            f.write("problems/p/tests/sample.in", b"input");
            f.write("problems/p/tests/sample.ans", b"answer");
            if change != "add" {
                f.catalog(&[("sample", "sample", Some((b"input", b"answer")))]);
                assert_eq!(f.classes(&[])["tests:sample"], (2, false));
            } else {
                assert_eq!(f.classes(&[])["tests:custom"], (2, true));
            }
            refuse_after_change(
                &f,
                "archive.plan_unlocked",
                "source_changed: tests.toml",
                || match change {
                    "edit" => f.catalog(&[("sample", "sample", None)]),
                    "remove" => fs::remove_file(f.path("problems/p/tests.toml")).unwrap(),
                    "add" => f.catalog(&[("sample", "sample", Some((b"input", b"answer")))]),
                    "directory" => {
                        fs::remove_file(f.path("problems/p/tests.toml")).unwrap();
                        fs::create_dir(f.path("problems/p/tests.toml")).unwrap();
                    }
                    "comment" => {
                        let path = f.path("problems/p/tests.toml");
                        let mut bytes = fs::read(&path).unwrap();
                        bytes.extend_from_slice(b"# changed\n");
                        fs::write(path, bytes).unwrap();
                    }
                    _ => unreachable!(),
                },
            );
        }
    }

    #[test]
    fn history_changes_between_locked_read_and_inventory_refuse() {
        for change in [
            "edit",
            "remove",
            "add",
            "malformed-add",
            "too-new-add",
            "large-edit",
        ] {
            let f = Fixture::new();
            f.write(
                "cpforge.toml",
                "schema=1\n[archive]\ndiscard=['tests:sample']\n",
            );
            f.write("problems/p/tests/old.in", b"input");
            f.write("problems/p/tests/old.ans", b"answer");
            fs::create_dir_all(f.path(".cpforge/fetch/p")).unwrap();
            let path = format!(".cpforge/fetch/p/txn-{TXN}.toml");
            let history = || {
                f.history(
                    TXN,
                    &[
                        ("tests/old.in", b"input", "input", "superseded"),
                        ("tests/old.ans", b"answer", "answer", "superseded"),
                    ],
                    "committed",
                );
            };
            if matches!(change, "edit" | "remove") {
                history();
                assert_eq!(f.classes(&[])["tests:sample"], (2, false));
            } else if change == "large-edit" {
                // Oversized records establish no provenance, but their exact
                // hashes must still be captured and compared.
                f.write(&path, vec![b'x'; 1_048_577]);
                assert_eq!(f.classes(&[])["tests:custom"], (2, true));
            }
            refuse_after_change(
                &f,
                "archive.plan_unlocked",
                "source_changed: fetch history",
                || match change {
                    "edit" => f.write(&path, "schema=99\n"),
                    "remove" => fs::remove_file(f.path(&path)).unwrap(),
                    "add" => history(),
                    "malformed-add" => f.write(&path, "broken ["),
                    "too-new-add" => f.write(&path, "schema=99\n"),
                    "large-edit" => f.write(&path, vec![b'y'; 1_048_577]),
                    _ => unreachable!(),
                },
            );
        }
    }

    #[test]
    fn problem_record_replaced_by_link_after_inventory_refuses() {
        let f = Fixture::new();
        let external = Directory::new();
        // Equal content makes a hash-only recheck insufficient.
        fs::write(external.path("problem.toml"), BASE).unwrap();
        let before = snapshot(&external.0);
        refuse_after_change(
            &f,
            "archive.plan_before_payload",
            "source_changed: problem.toml",
            || {
                let path = f.path("problems/p/problem.toml");
                fs::remove_file(&path).unwrap();
                #[cfg(unix)]
                std::os::unix::fs::symlink(external.path("problem.toml"), &path).unwrap();
                #[cfg(windows)]
                std::os::windows::fs::symlink_file(external.path("problem.toml"), &path).unwrap();
            },
        );
        assert_eq!(snapshot(&external.0), before);
    }

    #[cfg(unix)]
    #[test]
    fn problem_record_replaced_by_fifo_after_inventory_refuses_without_blocking() {
        use std::os::unix::ffi::OsStrExt;
        let f = Fixture::new();
        refuse_after_change(
            &f,
            "archive.plan_before_payload",
            "source_changed: problem.toml",
            || {
                let path = f.path("problems/p/problem.toml");
                fs::remove_file(&path).unwrap();
                let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
                // SAFETY: name is terminated and mkfifo retains no pointers.
                assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            },
        );
    }

    #[test]
    fn problem_record_replacement_and_growth_after_inventory_refuse() {
        for replace in [false, true] {
            let f = Fixture::new();
            refuse_after_change(
                &f,
                "archive.plan_before_payload",
                "source_changed: problem.toml",
                || {
                    if replace {
                        // Keep the original inode alive to prevent inode reuse.
                        fs::rename(
                            f.path("problems/p/problem.toml"),
                            f.path("problems/p/old.toml"),
                        )
                        .unwrap();
                        f.write("problems/p/problem.toml", BASE);
                    } else {
                        f.write("problems/p/problem.toml", vec![b'x'; 1_048_577]);
                    }
                },
            );
        }
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn network_filesystem_overrides_warn_once_without_creating_root_metadata() {
    let f = Fixture::new();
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
        let mut command = f.command(&["archive", "p", "--json"]);
        command
            .arg("--to")
            .arg(&f.archive.0)
            .env("CPF_STORAGE_ARCHIVE_FILESYSTEM", kind);
        let out = f.unchanged(command, 0);
        let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            plan["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|s| **s == "network_root")
                .count(),
            1
        );
        assert!(!f.archive.path(".cpforge-archive").exists());
    }
    let mut command = f.command(&["archive", "p", "--json"]);
    command
        .arg("--to")
        .arg(&f.archive.0)
        .env("CPF_STORAGE_ARCHIVE_FILESYSTEM", "local");
    let out = f.unchanged(command, 0);
    let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        !plan["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "network_root")
    );
}

#[test]
fn delete_plan_prints_the_complete_fixed_warning() {
    let f = Fixture::new();
    let warning = "delete removes files permanently after their last check; bytes written after that check through a file handle opened before retirement are lost.";
    let plan = f.plan(&["--cleanup", "delete"]);
    assert_eq!(plan["problems"][0]["delete_warning"], warning);
    let mut command = f.command(&["archive", "p", "--cleanup", "delete"]);
    command.arg("--to").arg(&f.archive.0);
    let output = f.unchanged(command, 0);
    assert!(String::from_utf8(output.stdout).unwrap().contains(warning));
}

fn trusted_hooks(f: &Fixture) {
    let sentinel = f.path("hook-sentinel");
    let argv = [
        env!("CARGO_BIN_EXE_cpf"),
        "init",
        sentinel.to_str().unwrap(),
    ]
    .map(str::to_owned);
    f.write("cpforge/config.toml", format!(
        "schema=1\n[hooks]\nenabled=true\ntrusted_workspaces=[{}]\non_switch=['observe']\nafter_test=['observe']\n[commands.observe]\nargv={}\n",
        serde_json::to_string(f.workspace.0.to_str().unwrap()).unwrap(),
        serde_json::to_string(&argv).unwrap()
    ));
}

fn assert_no_jobs_or_hooks(f: &Fixture, sequence: Option<Vec<u8>>) {
    assert!(!f.path(".cpforge/runs").exists());
    assert_eq!(fs::read(f.path(".cpforge/job-seq")).ok(), sequence);
    assert!(!f.path("hook-sentinel").exists());
    #[cfg(feature = "storage-test-hooks")]
    assert_eq!(fs::read_to_string(f.path("spawn-count")).unwrap(), "0");
    #[cfg(not(feature = "storage-test-hooks"))]
    assert!(!f.path("spawn-count").exists());
}

#[cfg(feature = "storage-test-hooks")]
struct HttpCounter {
    address: std::net::SocketAddr,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<usize>>,
}
#[cfg(feature = "storage-test-hooks")]
impl HttpCounter {
    fn new() -> Self {
        use std::io::Write;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&stop);
        let worker = std::thread::spawn(move || {
            let mut count = 0;
            loop {
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        count += 1;
                        socket
                            .set_write_timeout(Some(std::time::Duration::from_secs(1)))
                            .unwrap();
                        let _ = socket.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if done.load(Ordering::Acquire) {
                            return count;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(error) => panic!("HTTP counter: {error}"),
                }
            }
        });
        Self {
            address,
            stop,
            worker: Some(worker),
        }
    }
    fn finish(&mut self) -> usize {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        self.worker.take().unwrap().join().unwrap()
    }
}
#[cfg(feature = "storage-test-hooks")]
impl Drop for HttpCounter {
    fn drop(&mut self) {
        if self.worker.is_some() {
            self.finish();
        }
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn archive_commands_are_file_only() {
    for case in [
        "plan",
        "apply",
        "resume-plan",
        "resume",
        "close-plan",
        "close",
        "restore",
        "quarantine-ls",
        "purge-plan",
        "purge",
        "listing",
        "search",
    ] {
        let f = Fixture::new();
        let mut endpoint = HttpCounter::new();
        let url = format!("http://{}/archive-probe", endpoint.address);
        f.write("problems/p/notes.md", b"fileonlyneedle\n");
        let mut snapshot_path = None;
        let mut transaction = None;
        let mut quarantine = None;
        if matches!(case, "restore" | "listing" | "search") {
            let mut export = f.command(&["archive", "p", "--apply", "--cleanup", "keep", "--json"]);
            export.arg("--to").arg(&f.archive.0);
            publication::output(export, 0);
            snapshot_path = Some(publication::published(&f).remove(0));
            fs::remove_dir_all(f.path("problems/p")).unwrap();
        } else if case.starts_with("resume") || case.starts_with("close") {
            recovery::abort(retirement::command(&f, "trash"), "archive.cleanup_planned");
            transaction = Some(retirement::transactions(&f).remove(0));
        } else if matches!(case, "quarantine-ls" | "purge-plan" | "purge") {
            let (_, report) = publication::output(retirement::command(&f, "quarantine"), 0);
            quarantine = Some(
                report["problems"][0]["cleanup"]["quarantine"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
        }
        trusted_hooks(&f);
        let mut config = fs::read_to_string(f.path("cpforge/config.toml")).unwrap();
        config.push_str(&format!("[commands.network_probe]\nargv=['python', '-c', 'import sys, urllib.request; urllib.request.urlopen(sys.argv[1])', '{url}']\n"));
        f.write("cpforge/config.toml", config);
        let sequence = fs::read(f.path(".cpforge/job-seq")).ok();
        let trace = f.path("side-effect-trace");
        fs::write(&trace, b"").unwrap();
        let mut args = match case {
            "plan" => vec!["archive", "p", "--json"],
            "apply" => vec!["archive", "p", "--apply", "--json"],
            "resume-plan" => vec!["archive", "--resume", "--json"],
            "resume" => vec!["archive", "--resume", "--apply", "--json"],
            "close-plan" => vec![
                "archive",
                "--close",
                transaction
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap(),
            ],
            "close" => vec![
                "archive",
                "--close",
                transaction
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap(),
                "--apply",
            ],
            "restore" => vec![
                "restore",
                snapshot_path.as_ref().unwrap().to_str().unwrap(),
                "--json",
            ],
            "quarantine-ls" => vec!["quarantine", "ls"],
            "purge-plan" => vec!["quarantine", "purge", quarantine.as_deref().unwrap()],
            "purge" => vec![
                "quarantine",
                "purge",
                quarantine.as_deref().unwrap(),
                "--apply",
            ],
            "listing" => vec!["ls", "--archived", "--json"],
            "search" => vec!["search", "fileonlyneedle", "--json"],
            _ => unreachable!(),
        };
        if matches!(case, "plan" | "apply") {
            args.extend(["--to", f.archive.0.to_str().unwrap()]);
        } else if matches!(case, "listing" | "search") {
            args.extend(["--root", f.archive.0.to_str().unwrap()]);
        }
        let trash = f.path("test-trash");
        fs::create_dir_all(&trash).unwrap();
        let mut command = f.trusted_command(&args);
        command
            .env("CPF_STORAGE_SPAWN_COUNTER", f.path("spawn-count"))
            .env("CPF_STORAGE_FSYNC_TRACE", &trace)
            .env("CPF_STORAGE_TRASH_BACKEND", "success")
            .env("CPF_STORAGE_TRASH_DIR", &trash)
            .env("CPF_HTTP_LOG", f.path("http-log"));
        let output = recovery::execute(command);
        assert_eq!(
            output.status.code(),
            Some(if case == "resume-plan" { 9 } else { 0 }),
            "{case}: {output:?}"
        );
        let text = String::from_utf8(output.stdout).unwrap();
        match case {
            "plan" => {
                let report: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(report["document"], "archive_plan");
                assert_eq!(report["problems"][0]["decision"], "retire");
            }
            "apply" => {
                let report: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(report["problems"][0]["cleanup"]["trashed"], 3);
                assert!(retirement::transactions(&f).is_empty());
            }
            "resume-plan" | "resume" => {
                let report: Value = serde_json::from_str(&text).unwrap();
                assert_eq!(report["resumed"].as_array().unwrap().len(), 1);
                assert_eq!(
                    transaction.as_ref().unwrap().exists(),
                    case == "resume-plan"
                );
            }
            "close-plan" | "close" => {
                assert_eq!(transaction.as_ref().unwrap().exists(), case == "close-plan");
                let txn = transaction
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap();
                assert_eq!(text, format!("close {txn}: quarantine retired (dir)\n"));
                if case == "close" {
                    let root = f
                        .path(".cpforge/quarantine")
                        .join(transaction.as_ref().unwrap().file_name().unwrap());
                    assert!(root.join("record.json").is_file());
                    assert_eq!(
                        fs::read(
                            root.join("files")
                                .join("close")
                                .join("retired")
                                .join("notes.md")
                        )
                        .unwrap(),
                        b"fileonlyneedle\n"
                    );
                }
            }
            "restore" => assert_eq!(
                fs::read(f.path("problems/p/notes.md")).unwrap(),
                b"fileonlyneedle\n"
            ),
            "quarantine-ls" | "purge-plan" | "purge" => {
                assert_eq!(text.lines().count(), 1);
                assert!(text.contains(quarantine.as_deref().unwrap()), "{text}");
                assert_eq!(
                    f.path(".cpforge/quarantine")
                        .join(quarantine.as_ref().unwrap())
                        .exists(),
                    case != "purge"
                );
            }
            "listing" | "search" => {
                let report: Value = serde_json::from_str(&text).unwrap();
                let field = if case == "listing" {
                    "problems"
                } else {
                    "hits"
                };
                assert_eq!(report[field].as_array().unwrap().len(), 1);
            }
            _ => unreachable!(),
        }
        assert_no_jobs_or_hooks(&f, sequence);
        assert_eq!(
            fs::read_to_string(trace)
                .unwrap()
                .lines()
                .filter(|line| line.starts_with("job_lease_acquired\t"))
                .count(),
            0,
            "{case}"
        );
        assert!(!f.path("http-log").exists());
        // This endpoint counts connections, so zero also proves zero requests.
        assert_eq!(endpoint.finish(), 0, "{case}");
    }
}

#[path = "cli_archive/contest.rs"]
mod contest;

#[path = "cli_archive/publication.rs"]
mod publication;

#[path = "cli_archive/retirement.rs"]
mod retirement;

#[cfg(feature = "storage-test-hooks")]
#[path = "cli_archive/cleanup.rs"]
mod cleanup;

#[cfg(feature = "storage-test-hooks")]
#[path = "cli_archive/trash.rs"]
mod trash;

#[cfg(feature = "storage-test-hooks")]
#[path = "cli_archive/close.rs"]
mod close;
#[cfg(feature = "storage-test-hooks")]
#[path = "cli_archive/recovery.rs"]
mod recovery;

#[cfg(feature = "storage-test-hooks")]
#[path = "cli_archive/maintenance.rs"]
mod maintenance;

#[cfg(feature = "storage-test-hooks")]
#[path = "cli_archive/quarantine.rs"]
mod quarantine;

#[path = "cli_archive/restore.rs"]
mod restore;

#[path = "cli_archive/readers.rs"]
mod readers;

#[cfg(feature = "storage-test-hooks")]
#[path = "cli_archive/refetch.rs"]
mod refetch;

#[test]
fn reviewing_an_archive_plan_preserves_recovery_leftovers() {
    let f = Fixture::new();
    let leftover = ".cpforge/.cpf-tmp-00000000000000000000000000000000";
    f.write(leftover, "pending recovery");
    let plan = f.plan(&[]);
    assert_eq!(plan["target"]["identity"], "local:p");
    assert_eq!(fs::read(f.path(leftover)).unwrap(), b"pending recovery");
}
