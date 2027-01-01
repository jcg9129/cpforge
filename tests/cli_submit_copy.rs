//! Portable, real-command source-copy, status and maintenance conformance.
#[allow(dead_code)] // Shared storage harness includes helpers used by other suites.
mod storage_support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use sha2::{Digest, Sha256};
use storage_support::Directory;

struct Fixture(Directory);
impl Fixture {
    fn new(settings: &str) -> Self {
        let f = Self(Directory::new());
        f.write("cpforge.toml", "schema=1\ndefault_language='cpp'\n");
        f.write("user.toml", "schema=1\n");
        f.problem(settings);
        f.write("problems/p/main.cpp", "int main() {}\n");
        f
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.path(name)
    }
    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn problem(&self, settings: &str) {
        self.write("problems/p/problem.toml", format!("schema=1\n[problem]\nid='local:p'\nkind='batch'\n[config]\nlanguage='cpp'\n{settings}"));
    }
    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cpf"));
        cmd.current_dir(&self.0.0)
            .arg("--config")
            .arg(self.path("user.toml"))
            .args(["--problem", "p"])
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .env_remove("CPF_STORAGE_SUBMIT_FAULT")
            .env_remove("CPF_STORAGE_SUBMIT_EXISTS");
        cmd
    }
    fn run(&self, args: &[&str], code: i32) -> Output {
        let out = self.command().args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
        out
    }
    fn prepare(&self) -> Value {
        let out = self.run(&["submit-prep", "--source-copy", "--json"], 0);
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        let mut path = self.version(id(&value)).join("files");
        if let Some(primary) = value["submission"]["primary"]["head"]["utf8"].as_str() {
            path = primary.split('/').fold(path, |p, c| p.join(c));
        }
        let path_end = if value["submission"]["primary"].is_null() {
            "\n"
        } else {
            " ("
        };
        assert!(String::from_utf8_lossy(&out.stderr).contains(&format!(
            "path: {}{path_end}",
            path.strip_prefix(&self.0.0).unwrap().display()
        )));
        value
    }
    fn version(&self, id: &str) -> PathBuf {
        self.path(".cpforge/submit/p").join(id)
    }
    fn manifest(&self, id: &str) -> toml_edit::DocumentMut {
        fs::read_to_string(self.version(id).join("manifest.toml"))
            .unwrap()
            .parse()
            .unwrap()
    }
    fn current(&self) -> String {
        let doc: toml_edit::DocumentMut =
            fs::read_to_string(self.path(".cpforge/submit/p/current"))
                .unwrap()
                .parse()
                .unwrap();
        doc["version"].as_str().unwrap().to_owned()
    }
    fn submit_state(&self) -> Value {
        let out = self.run(&["status", "--json"], 0);
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        value["problems"][0]["submit"].clone()
    }
    fn staging_empty(&self) {
        let path = self.path(".cpforge/staging");
        assert!(!path.exists() || fs::read_dir(path).unwrap().next().is_none());
    }
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(base: &Path, at: &Path, result: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(at).unwrap() {
            let entry = entry.unwrap();
            // The workspace lock file is byte-range locked while a test holds the
            // lock, and Windows refuses to read it; its contents carry no state.
            if entry.path() == base.join("lock") {
                continue;
            }
            if entry.file_type().unwrap().is_dir() {
                walk(base, &entry.path(), result);
            } else {
                result.insert(
                    entry.path().strip_prefix(base).unwrap().to_owned(),
                    fs::read(entry.path()).unwrap(),
                );
            }
        }
    }
    let mut result = BTreeMap::new();
    if root.exists() {
        walk(root, root, &mut result);
    }
    result
}
fn id(value: &Value) -> &str {
    value["submission"]["id"].as_str().unwrap()
}

#[test]
fn source_copy_preserves_effective_solution_order_and_bytes() {
    for (settings, expected) in [
        (
            "sources=['main.cpp','grader.cpp']\nsupport_files=['grader.h']\n",
            vec!["main.cpp", "grader.cpp", "grader.h"],
        ),
        (
            "sources=['grader.py']\nsupport_files=['solution.py']\nsolution_files=['solution.py']\n",
            vec!["solution.py"],
        ),
        (
            "sources=['main.cpp']\nsupport_files=['nested/helper.py']\n",
            vec!["main.cpp", "nested/helper.py"],
        ),
    ] {
        let f = Fixture::new(settings);
        for name in [
            "grader.cpp",
            "grader.h",
            "grader.py",
            "solution.py",
            "nested/helper.py",
        ] {
            f.write(
                &format!("problems/p/{name}"),
                format!("content of {name}\n"),
            );
        }
        let source_before = snapshot(&f.path("problems"));
        #[cfg(all(unix, feature = "storage-test-hooks"))]
        let value = {
            let out = f
                .command()
                .args(["submit-prep", "--source-copy", "--json"])
                .env("CPF_STORAGE_SPAWN_COUNTER", f.path("spawn-count"))
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            assert_eq!(fs::read_to_string(f.path("spawn-count")).unwrap(), "0");
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        };
        #[cfg(not(all(unix, feature = "storage-test-hooks")))]
        let value = f.prepare();
        let submission = &value["submission"];
        assert_eq!(value["document"], "submit");
        assert_eq!(submission["mode"], "source_copy");
        assert_eq!(
            submission["publication"],
            serde_json::json!({"kind":"published","current":true})
        );
        assert_eq!(submission["clipboard"]["kind"], "not_requested");
        assert_eq!(submission["files_count"], expected.len());
        assert_eq!(submission["tested"], false);
        assert!(submission["tool_version"].is_null());
        assert!(!f.path(".cpforge/runs").exists());
        let manifest = f.manifest(id(&value));
        assert_eq!(manifest["id"].as_str(), Some(id(&value)));
        assert_eq!(manifest["tested"].as_bool(), Some(false));
        assert!(manifest.get("tool").is_none());
        let inputs = manifest["input"].as_array_of_tables().unwrap();
        let files = manifest["file"].as_array_of_tables().unwrap();
        assert_eq!(inputs.len(), expected.len());
        assert_eq!(files.len(), expected.len());
        let mut artifact_paths = Vec::new();
        for (i, name) in expected.iter().enumerate() {
            let source = fs::read(f.path(&format!("problems/p/{name}"))).unwrap();
            let artifact = name
                .split('/')
                .fold(f.version(id(&value)).join("files"), |p, c| p.join(c));
            artifact_paths.push(name.to_string());
            assert_eq!(fs::read(artifact).unwrap(), source);
            for entries in [inputs, files] {
                assert_eq!(entries.get(i).unwrap()["path"].as_str(), Some(*name));
                assert_eq!(
                    entries.get(i).unwrap()["sha256"].as_str(),
                    Some(format!("{:x}", Sha256::digest(&source)).as_str())
                );
            }
        }
        let actual: Vec<_> = snapshot(&f.version(id(&value)).join("files"))
            .keys()
            .map(|p| {
                p.components()
                    .map(|p| p.as_os_str().to_str().unwrap())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .collect();
        artifact_paths.sort();
        assert_eq!(actual, artifact_paths);
        assert_eq!(submission["primary"].is_null(), expected.len() != 1);
        assert_eq!(f.current(), id(&value));
        assert_eq!(snapshot(&f.path("problems")), source_before);
        f.staging_empty();
    }
}

#[test]
fn versions_are_immutable_and_status_detects_content_and_list_changes() {
    let f = Fixture::new("sources=['main.cpp']\n");
    let first = f.prepare();
    let before = snapshot(&f.version(id(&first)));
    assert_eq!(f.submit_state()["state"], "current");
    f.write("problems/p/main.cpp", "changed\n");
    assert_eq!(f.submit_state()["state"], "stale");
    let second = f.prepare();
    assert_ne!(id(&first), id(&second));
    assert_eq!(f.current(), id(&second));
    assert_eq!(snapshot(&f.version(id(&first))), before);
    assert_eq!(f.submit_state()["state"], "current");
    f.write("problems/p/header.h", "support\n");
    f.problem("sources=['main.cpp']\nsupport_files=['header.h']\n");
    assert_eq!(f.submit_state()["state"], "stale");
    f.problem("sources=['main.cpp']\n");
    fs::remove_file(f.path("problems/p/main.cpp")).unwrap();
    assert_eq!(f.submit_state()["state"], "stale");
}

#[test]
fn current_classification_prevents_writes_and_invalid_current_is_replaceable() {
    for (record, expected, text) in [
        ("schema=2\n", 8, "needs a newer cpf"),
        ("schema=1\nversion='invalid'\n", 0, ""),
    ] {
        let f = Fixture::new("sources=['main.cpp']\n");
        f.write(".cpforge/submit/p/current", record);
        let before = snapshot(&f.path(".cpforge/submit"));
        let out = f.run(&["submit-prep", "--json"], expected);
        if expected == 8 {
            let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(doc["document"], "error");
            assert!(String::from_utf8_lossy(&out.stderr).contains(text));
            assert_eq!(snapshot(&f.path(".cpforge/submit")), before);
            assert!(!f.path(".cpforge/staging").exists());
        } else {
            assert_ne!(f.current(), "invalid");
        }
    }
}

#[test]
fn source_count_bound_aborts_and_cleans_staging() {
    let f = Fixture::new("sources=['main.cpp']\n");
    let mut names = Vec::new();
    for i in 0..257 {
        let name = format!("f{i}.cpp");
        f.write(&format!("problems/p/{name}"), "x");
        names.push(format!("'{name}'"));
    }
    f.problem(&format!("sources=[{}]\n", names.join(",")));
    let out = f.run(&["submit-prep", "--source-copy", "--json"], 7);
    assert!(String::from_utf8_lossy(&out.stderr).contains("submission too large"));
    assert!(!f.path(".cpforge/submit").exists());
    f.staging_empty();
}

#[test]
fn clean_removes_only_unreferenced_versions_and_preserves_newer_manifests() {
    let f = Fixture::new("sources=['main.cpp']\n");
    let a = f.prepare();
    let b = f.prepare();
    let c = f.prepare();
    f.write(
        ".cpforge/submit/p/current",
        format!("schema=1\nversion='{}'\n", id(&b)),
    );
    let before = snapshot(&f.version(id(&b)));
    let out = f.run(&["clean"], 0);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains(id(&a)) && text.contains(id(&c)));
    assert!(!text.contains(id(&b)));
    f.run(&["clean", "--apply"], 0);
    assert!(!f.version(id(&a)).exists() && !f.version(id(&c)).exists());
    assert_eq!(snapshot(&f.version(id(&b))), before);
    let d = f.prepare();
    fs::write(f.version(id(&b)).join("manifest.toml"), "schema=2\n").unwrap();
    let before = snapshot(&f.version(id(&b)));
    f.run(&["clean", "--apply"], 0);
    assert_eq!(snapshot(&f.version(id(&b))), before);
    assert!(f.version(id(&d)).exists());
    fs::remove_file(f.path(".cpforge/submit/p/current")).unwrap();
    f.run(&["clean", "--apply"], 0);
    assert!(!f.version(id(&d)).exists());
    assert_eq!(snapshot(&f.version(id(&b))), before);
}

#[test]
fn clean_preserves_versions_when_current_cannot_be_used_and_status_explains_it() {
    for record in [
        "schema=2\n".to_owned(),
        "schema=1\nversion=0\n".to_owned(),
        "schema=1\nversion='v-20261124T153012345Z-1a2b3c4d'\n".to_owned(),
    ] {
        let f = Fixture::new("sources=['main.cpp']\n");
        let value = f.prepare();
        f.write(".cpforge/submit/p/current", &record);
        let before = snapshot(&f.version(id(&value)));
        assert_eq!(f.submit_state()["state"], "unknown");
        f.run(&["clean", "--apply"], 0);
        assert_eq!(snapshot(&f.version(id(&value))), before);
        assert_eq!(
            fs::read_to_string(f.path(".cpforge/submit/p/current")).unwrap(),
            record
        );
    }
    let f = Fixture::new("sources=['main.cpp']\n");
    let value = f.prepare();
    let manifest = f.version(id(&value)).join("manifest.toml");
    let text = fs::read_to_string(&manifest)
        .unwrap()
        .replace("local:p", "local:q");
    fs::write(manifest, text).unwrap();
    assert_eq!(f.submit_state()["state"], "unknown");
}

#[test]
fn fsck_reports_orphans_strays_and_invalid_versions_without_repairing_them() {
    let f = Fixture::new("sources=['main.cpp']\n");
    let value = f.prepare();
    f.write(".cpforge/submit/orphan/junk", "x");
    f.write(".cpforge/submit/p/junk", "x");
    fs::remove_file(f.version(id(&value)).join("files").join("main.cpp")).unwrap();
    let before = snapshot(&f.path(".cpforge/submit"));
    for args in [&["fsck"][..], &["fsck", "--apply"][..]] {
        let out = f.run(args, 0);
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(
            text.contains("orphan submission tree")
                && text.contains("unexpected entry")
                && text.contains("missing file"),
            "{text}"
        );
        assert_eq!(snapshot(&f.path(".cpforge/submit")), before);
    }
}

#[test]
fn source_copy_prints_the_primary_file_byte_count_and_kib_when_needed() {
    for (bytes, suffix) in [
        (0, " (0 bytes)"),
        (13, " (13 bytes)"),
        (1023, " (1023 bytes)"),
        (1024, " (1024 bytes, 1.0 KiB)"),
        (42183, " (42183 bytes, 41.2 KiB)"),
        (65537, " (65537 bytes, 64.0 KiB)"),
    ] {
        for name in ["main.cpp", "my source (é).cpp"] {
            let f = Fixture::new(&format!("sources=['{name}']\n"));
            // Count UTF-8 bytes, including for non-ASCII source text.
            let source = "é".repeat(bytes / 2) + if bytes % 2 == 1 { "x" } else { "" };
            f.write(&format!("problems/p/{name}"), source.as_bytes());
            let out = f.run(&["submit-prep", "--source-copy", "--json"], 0);
            let report: Value = serde_json::from_slice(&out.stdout).unwrap();
            let path = f.version(id(&report)).join("files").join(name);
            assert_eq!(fs::read(&path).unwrap(), source.as_bytes());
            assert_eq!(report["submission"]["files"][0]["bytes"], bytes.to_string());
            let manifest = f.manifest(id(&report));
            assert_eq!(
                manifest["file"]
                    .as_array_of_tables()
                    .unwrap()
                    .get(0)
                    .unwrap()["bytes"]
                    .as_integer(),
                Some(bytes as i64)
            );
            assert_eq!(
                String::from_utf8(out.stderr).unwrap(),
                format!(
                    "Prepared local:p (copy of source, not tested)\npath: {}{suffix}\n",
                    path.strip_prefix(&f.0.0).unwrap().display()
                )
            );
        }
    }
}

#[test]
fn source_copy_with_multiple_files_prints_a_directory_without_a_size() {
    let f = Fixture::new("sources=['main.cpp','helper.cpp']\n");
    f.write("problems/p/helper.cpp", "// another file\n");
    let out = f.run(&["submit-prep", "--source-copy", "--json"], 0);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let path = f.version(id(&report)).join("files");
    assert!(path.is_dir());
    assert!(report["submission"]["primary"].is_null());
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        format!(
            "Prepared local:p (copy of source, not tested)\npath: {}\n",
            path.strip_prefix(&f.0.0).unwrap().display()
        )
    );
}

#[test]
fn human_paths_and_submit_urls_follow_the_problem_identity_and_canonical_url() {
    for (identity, name, url, expected) in [
        (
            "atcoder:abc400_a",
            "atcoder-abc400_a",
            Some("https://atcoder.jp/contests/abc400/tasks/abc400_a"),
            Some("https://atcoder.jp/contests/abc400/submit?taskScreenName=abc400_a"),
        ),
        (
            "atcoder:abc400_a",
            "atcoder-abc400_a",
            Some("https://atcoder.jp/contests/arc190/tasks/abc400_a"),
            Some("https://atcoder.jp/contests/arc190/submit?taskScreenName=abc400_a"),
        ),
        (
            "atcoder:abc400_a",
            "atcoder-abc400_a",
            Some("http://atcoder.jp/contests/abc400/tasks/abc400_a"),
            None,
        ),
        (
            "atcoder:abc400_a",
            "atcoder-abc400_a",
            Some("https://atcoder.jp/contests/abc400/tasks/abc400_a/"),
            None,
        ),
        (
            "atcoder:abc400_a",
            "atcoder-abc400_a",
            Some("https://atcoder.jp/contests/abc400/tasks/abc400_a?q=x"),
            None,
        ),
        (
            "cses:1068",
            "cses-1068",
            None,
            Some("https://cses.fi/problemset/submit/1068/"),
        ),
        (
            "cses:510-a",
            "cses-510-a",
            Some("https://cses.fi/510/task/A"),
            None,
        ),
        (
            "nthu:1001",
            "nthu-1001",
            None,
            Some("https://acm.cs.nthu.edu.tw/users/submit/1001"),
        ),
        (
            "tioj:1001",
            "tioj-1001",
            None,
            Some("https://tioj.ck.tp.edu.tw/problems/1001/submissions/new"),
        ),
        (
            "codechef:SUMSTAR",
            "codechef-SUMSTAR",
            None,
            Some("https://www.codechef.com/submit/SUMSTAR"),
        ),
        (
            "zerojudge:b321",
            "zerojudge-b321",
            None,
            Some("https://zerojudge.tw/Submit?problemid=b321"),
        ),
        (
            "acmp:42",
            "acmp-42",
            None,
            Some("https://acmp.ru/index.asp?main=send&id_task=42"),
        ),
        (
            "informatics:1",
            "informatics-1",
            None,
            Some("https://informatics.msk.ru/mod/statements/view.php?chapterid=1"),
        ),
        ("local:p", "p", None, None),
    ] {
        let f = Fixture::new("sources=['main.cpp']\n");
        if name != "p" {
            fs::rename(f.path("problems/p"), f.path("problems").join(name)).unwrap();
        }
        let url_field = url.map_or(String::new(), |u| format!("url='{u}'\n"));
        f.write(&format!("problems/{name}/problem.toml"), format!("schema=1\n[problem]\nid='{identity}'\nkind='batch'\n{url_field}[config]\nlanguage='cpp'\nsources=['main.cpp']\n"));
        let out = Command::new(env!("CARGO_BIN_EXE_cpf"))
            .current_dir(&f.0.0)
            .arg("--config")
            .arg(f.path("user.toml"))
            .args(["--problem", name, "submit-prep", "--json"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            value["submission"]["submit_url"].is_null(),
            expected.is_none()
        );
        if let Some(url) = expected {
            assert_eq!(value["submission"]["submit_url"]["head"]["utf8"], url);
        }
        let stderr = String::from_utf8(out.stderr).unwrap();
        let path = f
            .path(".cpforge/submit")
            .join(name)
            .join(id(&value))
            .join("files")
            .join("main.cpp");
        assert!(
            stderr.starts_with(&format!(
                "Prepared {identity} (copy of source, not tested)\npath: {} (14 bytes)\n",
                path.strip_prefix(&f.0.0).unwrap().display()
            )),
            "{stderr}"
        );
        assert_eq!(stderr.contains("submit: "), expected.is_some());
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn collisions_partial_publication_and_durability_have_distinct_outcomes() {
    let f = Fixture::new("sources=['main.cpp']\n");
    let first = f.prepare();
    let first_before = snapshot(&f.version(id(&first)));
    let current_before = fs::read(f.path(".cpforge/submit/p/current")).unwrap();
    for (fault, code) in [("current", 9), ("uncertain", 0)] {
        let out = f
            .command()
            .args(["submit-prep", "--json"])
            .env("CPF_STORAGE_SUBMIT_FAULT", fault)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        if code == 9 {
            assert_eq!(value["document"], "error");
            assert_eq!(f.current(), id(&first));
            assert_eq!(
                fs::read(f.path(".cpforge/submit/p/current")).unwrap(),
                current_before
            );
            let versions: Vec<_> = fs::read_dir(f.path(".cpforge/submit/p"))
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .filter(|name| name.starts_with("v-") && name != id(&first))
                .collect();
            assert_eq!(versions.len(), 1);
            let manifest = f.manifest(&versions[0]);
            assert_eq!(manifest["id"].as_str(), Some(versions[0].as_str()));
            assert_eq!(manifest["mode"].as_str(), Some("source_copy"));
            for key in ["input", "file"] {
                let entries = manifest[key].as_array_of_tables().unwrap();
                assert_eq!(entries.len(), 1);
                let entry = entries.get(0).unwrap();
                let bytes =
                    fs::read(f.version(&versions[0]).join("files").join("main.cpp")).unwrap();
                assert_eq!(bytes, b"int main() {}\n");
                assert_eq!(entry["path"].as_str(), Some("main.cpp"));
                assert_eq!(entry["bytes"].as_integer(), Some(bytes.len() as i64));
                assert_eq!(
                    entry["sha256"].as_str(),
                    Some(format!("{:x}", Sha256::digest(&bytes)).as_str())
                );
            }
            assert_eq!(snapshot(&f.version(id(&first))), first_before);
            f.run(&["clean", "--apply"], 0);
            assert_eq!(
                fs::read_dir(f.path(".cpforge/submit/p")).unwrap().count(),
                2
            );
            assert!(!f.version(&versions[0]).exists());
            assert_eq!(snapshot(&f.version(id(&first))), first_before);
            assert_eq!(
                fs::read(f.path(".cpforge/submit/p/current")).unwrap(),
                current_before
            );
        } else {
            assert_eq!(value["warnings"][0]["kind"], "durability");
            assert_eq!(value["warnings"].as_array().unwrap().len(), 1);
        }
    }
    for (collisions, code) in [(2, 0), (3, 8)] {
        let out = f
            .command()
            .args(["submit-prep", "--json"])
            .env("CPF_STORAGE_SUBMIT_EXISTS", collisions.to_string())
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        if code == 0 {
            f.staging_empty();
        } else {
            f.run(&["clean", "--apply"], 0);
            f.staging_empty();
        }
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn clean_retries_a_failed_rename_and_continues_other_candidates() {
    let f = Fixture::new("sources=['main.cpp']\n");
    let a = f.prepare();
    let b = f.prepare();
    let c = f.prepare();
    let before = snapshot(&f.version(id(&c)));
    let out = f
        .command()
        .args(["clean", "--apply"])
        .env("CPF_STORAGE_SUBMIT_FAULT", "clean")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(9), "{out:?}");
    assert_ne!(f.version(id(&a)).exists(), f.version(id(&b)).exists());
    assert_eq!(snapshot(&f.version(id(&c))), before);
    f.run(&["clean", "--apply"], 0);
    assert!(!f.version(id(&a)).exists() && !f.version(id(&b)).exists());
    assert_eq!(snapshot(&f.version(id(&c))), before);
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn copy_rechecks_file_type_and_enforces_the_bound_on_bytes_read() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    #[cfg(windows)]
    let cases = ["grow", "parent"];
    #[cfg(unix)]
    let cases = ["grow", "link", "fifo", "parent"];
    for case in cases {
        let f = Fixture::new("sources=['main.cpp']\n");
        let source = f.path("problems/p/main.cpp");
        let stdout = f.path("stdout");
        let mut child = f
            .command()
            .args(["submit-prep", "--source-copy"])
            .env("CPF_STORAGE_PAUSE_AT", "submit.copy")
            .env("CPF_STORAGE_BARRIER_DIR", &f.0.0)
            .stdin(Stdio::null())
            .stdout(fs::File::create(&stdout).unwrap())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while !fs::read_to_string(&stdout)
            .unwrap()
            .contains("CPF-PAUSED submit.copy")
        {
            assert!(
                child.try_wait().unwrap().is_none(),
                "child exited before copy barrier"
            );
            if Instant::now() >= until {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("copy barrier deadline");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        match case {
            "grow" => {
                fs::OpenOptions::new()
                    .write(true)
                    .open(&source)
                    .unwrap()
                    .set_len(64 * 1024 * 1024 + 1)
                    .unwrap();
            }
            "parent" => {
                fs::rename(f.path("problems/p"), f.path("old-problem")).unwrap();
                f.write("replacement/main.cpp", "foreign target\n");
                #[cfg(windows)]
                {
                    let out = Command::new("cmd")
                        .args(["/C", "mklink", "/J"])
                        .arg(f.path("problems/p"))
                        .arg(f.path("replacement"))
                        .output()
                        .unwrap();
                    assert!(out.status.success(), "{out:?}");
                }
                #[cfg(unix)]
                std::os::unix::fs::symlink(f.path("replacement"), f.path("problems/p")).unwrap();
            }
            #[cfg(unix)]
            "link" => {
                fs::remove_file(&source).unwrap();
                f.write("other.cpp", "foreign\n");
                std::os::unix::fs::symlink(f.path("other.cpp"), &source).unwrap();
            }
            #[cfg(unix)]
            "fifo" => {
                fs::remove_file(&source).unwrap();
                let path = std::ffi::CString::new(source.as_os_str().as_encoded_bytes()).unwrap();
                // SAFETY: path is a live NUL-terminated native Unix path.
                assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
            }
            _ => unreachable!(),
        }
        fs::write(f.path("submit.copy.release"), "release").unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= until {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("copy completion deadline");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let out = child.wait_with_output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(if case == "grow" { 7 } else { 8 }),
            "{out:?}"
        );
        assert!(!f.path(".cpforge/submit").exists());
        f.staging_empty();
        if case == "parent" {
            assert_eq!(
                fs::read(f.path("replacement/main.cpp")).unwrap(),
                b"foreign target\n"
            );
            assert_eq!(fs::read_dir(f.path("replacement")).unwrap().count(), 1);
            #[cfg(windows)]
            fs::remove_dir(f.path("problems/p")).unwrap();
            #[cfg(unix)]
            fs::remove_file(f.path("problems/p")).unwrap();
        }
    }
}

#[cfg(unix)]
#[test]
fn unreadable_current_is_kept_by_preparation_and_clean() {
    use std::os::unix::fs::PermissionsExt;
    // Permission denial cannot be induced by mode bits for a root test runner.
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let f = Fixture::new("sources=['main.cpp']\n");
    let value = f.prepare();
    let before = snapshot(&f.version(id(&value)));
    let submit_before = snapshot(&f.path(".cpforge/submit"));
    let staging_before = snapshot(&f.path(".cpforge/staging"));
    let current = f.path(".cpforge/submit/p/current");
    fs::set_permissions(&current, fs::Permissions::from_mode(0o000)).unwrap();
    let out = f.run(&["submit-prep", "--json"], 8);
    assert!(String::from_utf8_lossy(&out.stderr).contains("current"));
    fs::set_permissions(&current, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(snapshot(&f.path(".cpforge/submit")), submit_before);
    assert_eq!(snapshot(&f.path(".cpforge/staging")), staging_before);
    f.staging_empty();
    fs::set_permissions(&current, fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(f.submit_state()["state"], "unknown");
    f.run(&["clean", "--apply"], 0);
    assert_eq!(snapshot(&f.version(id(&value))), before);
    fs::set_permissions(current, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(snapshot(&f.path(".cpforge/submit")), submit_before);
    assert_eq!(snapshot(&f.path(".cpforge/staging")), staging_before);
    f.staging_empty();
}

#[test]
fn fsck_rejects_bad_id_grammar_and_manifest_directory_mismatch() {
    let f = Fixture::new("sources=['main.cpp']\n");
    let value = f.prepare();
    for bad in [
        "v-20261124T153012345Z-1A2B3C4D",
        "v-20261124T153012345Z-1a2b3c4",
        "v-20261124T153012345Z-1a2b3c4d5",
        "v-20261124T153012345-1a2b3c4d",
        "v-20261324T153012345Z-1a2b3c4d",
    ] {
        f.write(&format!(".cpforge/submit/p/{bad}/foreign"), "kept");
    }
    let manifest = f.version(id(&value)).join("manifest.toml");
    let text = fs::read_to_string(&manifest)
        .unwrap()
        .replace(id(&value), "v-20261124T153012345Z-12345678");
    fs::write(manifest, text).unwrap();
    let before = snapshot(&f.path(".cpforge/submit"));
    let out = f.run(&["fsck", "--apply"], 0);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("id differs from directory"), "{text}");
    assert!(
        text.matches("unexpected entry; kept").count() >= 5,
        "{text}"
    );
    assert_eq!(snapshot(&f.path(".cpforge/submit")), before);
}

#[test]
fn stage_manifests_compare_captured_files_and_the_effective_solution_list() {
    use toml_edit::{ArrayOfTables, Item, Table, value};
    let f = Fixture::new("sources=['main.cpp','grader.cpp']\nsupport_files=['grader.h']\n");
    f.write("problems/p/grader.cpp", "grader\n");
    f.write("problems/p/grader.h", "header\n");
    let prepared = f.prepare();
    let mut doc = f.manifest(id(&prepared));
    doc["mode"] = value("stage");
    doc["job"] = value("20261124153012345-0123456789abcdef");
    let mut tool = Table::new();
    let mut program = Table::new();
    program["text"] = value(env!("CARGO_BIN_EXE_cpf"));
    tool["program"] = Item::Table(program);
    tool["spec_sha256"] = value("f".repeat(64));
    tool["version"] = value("unpinned");
    doc["tool"] = Item::Table(tool);
    let mut solutions = ArrayOfTables::new();
    for name in ["main.cpp", "grader.cpp", "grader.h"] {
        let mut entry = Table::new();
        entry["path"] = value(name);
        solutions.push(entry);
    }
    doc["solution"] = Item::ArrayOfTables(solutions);
    fs::write(
        f.version(id(&prepared)).join("manifest.toml"),
        doc.to_string(),
    )
    .unwrap();
    assert_eq!(f.submit_state()["state"], "current");
    f.problem("sources=['main.cpp','grader.cpp']\nsupport_files=['grader.h']\nsolution_files=['main.cpp']\n");
    assert_eq!(f.submit_state()["state"], "stale");
    f.problem("sources=['main.cpp','grader.cpp']\nsupport_files=['grader.h']\n");
    fs::remove_file(f.path("problems/p/grader.h")).unwrap();
    assert_eq!(f.submit_state()["state"], "stale");
}

#[test]
fn malformed_manifest_paths_keep_every_version_during_clean() {
    for path in [
        "C:x",
        r"C:\x",
        r"\\server",
        "/x",
        "..",
        "a/../x",
        "a//b",
        "a/CON",
        "a/x.",
        "a/x ",
        "a/\u{1}",
        "a/",
    ] {
        let f = Fixture::new("sources=['main.cpp']\n");
        let old = f.prepare();
        let current = f.prepare();
        let mut manifest = f.manifest(id(&current));
        for key in ["input", "file"] {
            manifest[key]
                .as_array_of_tables_mut()
                .unwrap()
                .get_mut(0)
                .unwrap()["path"] = toml_edit::value(path);
        }
        manifest["primary"] = toml_edit::value(path);
        fs::write(
            f.version(id(&current)).join("manifest.toml"),
            manifest.to_string(),
        )
        .unwrap();
        let before = snapshot(&f.path(".cpforge/submit"));
        assert_eq!(f.submit_state()["state"], "unknown", "{path:?}");
        let out = f.run(&["fsck"], 0);
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("invalid or duplicate file path"),
            "{out:?}"
        );
        f.run(&["clean", "--apply"], 0);
        assert_eq!(snapshot(&f.path(".cpforge/submit")), before, "{path:?}");
        assert!(f.version(id(&old)).exists());
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn source_copy_syncs_files_before_each_rename_and_parent_after_it() {
    let f = Fixture::new("sources=['nested/main.cpp']\n");
    f.write("problems/p/nested/main.cpp", "source");
    let out = f
        .command()
        .args(["submit-prep", "--json"])
        .env("CPF_STORAGE_FSYNC_TRACE", f.path("sync-trace"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    let trace = fs::read_to_string(f.path("sync-trace")).unwrap();
    let rows: Vec<_> = trace
        .lines()
        .map(|line| line.split_once('\t').unwrap())
        .collect();
    let renames: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, (op, _))| *op == "rename")
        .collect();
    assert_eq!(renames.len(), 2, "{trace}");
    let (version_index, (_, version)) = renames[0];
    assert_eq!(Path::new(version), f.version(id(&value)));
    for tail in [
        Path::new("manifest.toml").to_owned(),
        Path::new("files").join("nested").join("main.cpp"),
    ] {
        assert!(
            rows[..version_index]
                .iter()
                .any(|(op, path)| *op == "file_sync" && Path::new(path).ends_with(&tail)),
            "{trace}"
        );
    }
    let (current_index, (_, current)) = renames[1];
    assert_eq!(Path::new(current), f.path(".cpforge/submit/p/current"));
    assert!(
        rows[version_index + 1..current_index]
            .iter()
            .any(|(op, path)| *op == "file_sync"
                && Path::new(path)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".cpf-tmp-")),
        "{trace}"
    );
    #[cfg(unix)]
    {
        let parent = f.path(".cpforge/submit/p");
        for (index, end) in [(version_index, current_index), (current_index, rows.len())] {
            assert!(
                rows[index + 1..end]
                    .iter()
                    .any(|(op, path)| *op == "dir_sync" && Path::new(path) == parent),
                "{trace}"
            );
        }
        // Staged files precede their containing directories, bottom-up.
        let nested = rows
            .iter()
            .position(|(op, path)| {
                *op == "dir_sync" && Path::new(path).ends_with(Path::new("files").join("nested"))
            })
            .unwrap();
        let files = rows
            .iter()
            .position(|(op, path)| {
                *op == "dir_sync"
                    && Path::new(path)
                        .file_name()
                        .is_some_and(|name| name == "files")
            })
            .unwrap();
        assert!(nested < files && files < version_index, "{trace}");
    }
    #[cfg(windows)]
    assert!(rows.iter().all(|(op, _)| *op != "dir_sync"), "{trace}");
}

#[path = "cli_submit_copy/clipboard.rs"]
mod clipboard;

#[test]
fn source_copy_ids_do_not_depend_on_job_sequence() {
    let f = Fixture::new("sources=['main.cpp']\n");
    for sequence in [
        "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='42'\n",
        "schema=2\n",
    ] {
        f.write(".cpforge/job-seq", sequence);
        let first = f.prepare();
        let second = f.prepare();
        assert_ne!(id(&first), id(&second));
        for value in [&first, &second] {
            let name = id(value);
            assert_eq!(name.len(), 30);
            assert!(name.starts_with("v-"));
            assert_eq!(&name[10..11], "T");
            assert_eq!(&name[20..22], "Z-");
            assert!(
                name.as_bytes()[2..10]
                    .iter()
                    .chain(&name.as_bytes()[11..20])
                    .all(u8::is_ascii_digit)
            );
            assert!(
                name.as_bytes()[22..]
                    .iter()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
            );
            assert_eq!(f.manifest(name)["id"].as_str(), Some(name));
        }
        assert_eq!(
            fs::read(f.path(".cpforge/job-seq")).unwrap(),
            sequence.as_bytes()
        );
        assert!(!f.path(".cpforge/runs").exists());
    }
}

#[cfg(windows)]
#[test]
fn unreadable_current_refuses_without_creating_anything() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new("sources=['main.cpp']\n");
    f.prepare();
    let before = snapshot(&f.path(".cpforge/submit"));
    let staging = snapshot(&f.path(".cpforge/staging"));
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(f.path(".cpforge/submit/p/current"))
        .unwrap();
    let out = f.run(&["submit-prep", "--source-copy", "--json"], 8);
    assert!(String::from_utf8_lossy(&out.stderr).contains("current"));
    drop(held);
    assert_eq!(snapshot(&f.path(".cpforge/submit")), before);
    assert_eq!(snapshot(&f.path(".cpforge/staging")), staging);
    f.staging_empty();
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn clean_retries_failed_version_deletion() {
    let f = Fixture::new("sources=['main.cpp']\n");
    let first = f.prepare();
    let old = snapshot(&f.version(id(&first)));
    let second = f.prepare();
    let current = fs::read(f.path(".cpforge/submit/p/current")).unwrap();
    let latest = snapshot(&f.version(id(&second)));
    let out = f
        .command()
        .args(["clean", "--apply"])
        .env("CPF_STORAGE_SUBMIT_FAULT", "delete")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(9), "{out:?}");
    assert!(!f.version(id(&first)).exists());
    let reclaim = f
        .path(".cpforge/submit/p")
        .join(format!(".reclaim-{}", id(&first)));
    assert_eq!(snapshot(&reclaim), old);
    assert_eq!(snapshot(&f.version(id(&second))), latest);
    assert_eq!(
        fs::read(f.path(".cpforge/submit/p/current")).unwrap(),
        current
    );
    f.run(&["clean", "--apply"], 0);
    assert!(!reclaim.exists());
    assert_eq!(snapshot(&f.version(id(&second))), latest);
    assert_eq!(
        fs::read(f.path(".cpforge/submit/p/current")).unwrap(),
        current
    );
}

#[test]
fn site_layout_submission_and_status_keep_the_remote_key() {
    let f = Fixture(Directory::new());
    f.write("cpforge.toml", "schema=1\ndefault_language='cpp'\n");
    f.write(".cpforge/layout.toml", "schema=1\nlayout='site'\n");
    f.write("user.toml", "schema=1\n");
    f.write(
        "problems/atcoder/abc086_a/problem.toml",
        "schema=1\n[problem]\nid='atcoder:abc086_a'\nkind='batch'\n",
    );
    f.write("problems/atcoder/abc086_a/main.cpp", "int main() {}\n");
    let command = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&f.0.0)
            .arg("--config")
            .arg(f.path("user.toml"))
            .args(["--problem", "atcoder:abc086_a"])
            .args(args)
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_SUBMIT_FAULT");
        command
    };
    let out = command(&["submit-prep", "--source-copy", "--json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(
        f.path(".cpforge/submit/atcoder-abc086_a")
            .join(id(&value))
            .join("manifest.toml")
            .is_file()
    );
    assert!(!f.path(".cpforge/submit/abc086_a").exists());
    let out = command(&["status", "--json"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["problems"][0]["submit"]["state"], "current");
}

#[test]
fn current_submission_path_is_read_only_and_handles_no_primary() {
    let f = Fixture::new("sources=['main.cpp']\n");
    let out = f.run(&["submit-prep", "--path"], 8);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no submission yet; run cpf submit-prep")
    );
    for multiple in [false, true] {
        if multiple {
            f.problem("sources=['main.cpp']\nsupport_files=['header.h']\n");
            f.write("problems/p/header.h", "header\n");
        }
        let doc = f.prepare();
        // Invalid config proves path lookup does not build or plan anything.
        f.write("cpforge.toml", "schema=1\ninvalid_key=true\n");
        let guard = f.0.lock();
        let held = guard.acquire("path test").unwrap();
        let before = snapshot(&f.path(".cpforge"));
        let out = f.run(&["submit-prep", "--path"], 0);
        let mut expected = f.version(id(&doc)).join("files");
        if !multiple {
            expected.push("main.cpp");
        }
        assert_eq!(out.stdout, format!("{}\n", expected.display()).as_bytes());
        drop(held);
        assert_eq!(snapshot(&f.path(".cpforge")), before);
        f.write("cpforge.toml", "schema=1\ndefault_language='cpp'\n");
    }
    for contents in [
        "schema=2\n",
        "schema=1\nversion='v-20261124T153012345Z-1a2b3c4d'\n",
    ] {
        f.write(".cpforge/submit/p/current", contents);
        let out = f.run(&["submit-prep", "--path"], 8);
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("no submission yet; run cpf submit-prep")
        );
    }
}

#[test]
fn submission_path_conflicts_with_preparation_flags() {
    let f = Fixture::new("sources=['main.cpp']\n");
    for flag in [
        "--source-copy",
        "--no-test",
        "--debug",
        "--copy",
        "--no-copy",
        "--json",
        "--events",
        "--cache",
        "--no-cache",
    ] {
        f.run(&["submit-prep", "--path", flag], 2);
    }
    for flag in ["--profile", "--judge"] {
        f.run(&["submit-prep", "--path", flag, "name"], 2);
    }
    assert!(!f.path(".cpforge/lock").exists());
}

#[cfg(unix)]
#[path = "cli_submit_copy/link.rs"]
mod link;

#[cfg(windows)]
#[test]
fn submission_link_setting_prints_a_note_on_windows() {
    let f = Fixture::new("sources=['main.cpp']\n");
    f.write(
        "cpforge.toml",
        "schema=1\ndefault_language='cpp'\n[submit]\nlink=true\n",
    );
    let out = f.run(&["submit-prep", "--json"], 0);
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["submission"]["publication"]["current"], true);
    assert_eq!(doc["warnings"][0]["kind"], "submit_link");
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("cpf: note: submission link: links are not supported on Windows")
    );
    assert!(!f.path("problems/p/submit.cpp").exists());
}
