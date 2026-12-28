//! Shared completion fixtures. No compiler, editor, network or hooks required.
#[allow(dead_code)]
#[path = "../storage_support/mod.rs"]
mod storage_support;
use std::{fs, path::Path};
pub use storage_support::Directory;

pub const SNAPSHOT: &str = "p-20261123T101500000Z-0123456789abcdef";

pub fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub fn workspace() -> Directory {
    let dir = Directory::new();
    write(
        &dir.0,
        "cpforge.toml",
        "schema=1\n[languages.cpp.profiles.quick]\n[languages.python.profiles.python-only]\n",
    );
    write(
        &dir.0,
        "user/cpforge/config.toml",
        "schema=1\n[languages.cpp.profiles.user-profile]\n",
    );
    write(
        &dir.0,
        "problems/alpha/problem.toml",
        "schema=1\n[problem]\nid='local:alpha'\ntitle='Alpha title'\ntags=['dp','graphs']\n[config]\nlanguage='cpp'\n",
    );
    write(
        &dir.0,
        "problems/atcoder-abc300_a/problem.toml",
        "schema=1\n[problem]\nid='atcoder:abc300_a'\ntitle='Contest A'\ntags=['dp']\n",
    );
    write(
        &dir.0,
        "contests/round/contest.toml",
        "schema=1\ntags=['math']\n[[problem]]\nid='atcoder:abc300_a'\nlabel='A'\n",
    );
    write(
        &dir.0,
        ".cpforge/state.toml",
        "schema=1\ncurrent_problem='local:alpha'\n",
    );
    write(
        &dir.0,
        ".cpforge/tabs.toml",
        "version=1\ncurrent=1\n[[tab]]\nkind='problem'\nref='local:alpha'\n[[tab]]\nkind='contest'\nref='round'\n",
    );
    write(
        &dir.0,
        "problems/alpha/tests.toml",
        "schema=1\n[[test]]\nid='sample-1'\ninput='tests/sample-1.in'\norigin='custom'\nenabled=true\n[[test]]\nid='disabled'\ninput='tests/disabled.in'\norigin='custom'\nenabled=false\n",
    );
    dir
}

pub fn archived(dir: &Directory) -> (Directory, String) {
    // Archive roots cannot overlap the workspace. Keep a separate temporary
    // owner alive until the caller has finished completing its snapshots.
    let archive = Directory::new();
    let root = archive.path("archive with spaces");
    let text = fs::read_to_string(dir.path("cpforge.toml")).unwrap();
    // TOML literal strings preserve native Windows separators.
    write(
        &dir.0,
        "cpforge.toml",
        &format!("{text}\n[archive]\nroots=['{}']\n", root.display()),
    );
    write(&root, ".cpforge-archive/root.toml", "schema=1\n");
    let path = root.join("local").join("retired").join(SNAPSHOT);
    let summary = serde_json::json!({
        "schema": 1, "document": "archive_summary", "platform": if cfg!(windows) { "windows" } else { "unix" },
        "snapshot": SNAPSHOT, "kind": "problem", "identity": "local:retired", "dir": "retired",
        "title": "Retired title", "url": null, "tags": [], "status": "solved",
        "created_at": null, "updated_at": null, "solved_at": null, "archived_at": "2026-11-23T10:15:00.000Z",
        "contests": [], "layout_path": "local/retired", "title_truncated": false, "url_truncated": false
    });
    write(&path, "summary.json", &summary.to_string());
    write(&path, "manifest.json", "{}");
    (archive, path.to_str().unwrap().to_owned())
}
