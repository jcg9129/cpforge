//! Snapshot phase through the real CLI; the workspace remains active.
use super::*;

fn command(f: &Fixture) -> Command {
    let mut command = f.command(&["archive", "p", "--apply", "--cleanup", "keep", "--json"]);
    command.arg("--to").arg(&f.archive.0);
    command
}

pub(super) fn output(mut command: Command, code: i32) -> (Output, Value) {
    let out = command.output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    let value = serde_json::from_slice(&out.stdout).unwrap();
    (out, value)
}

pub(super) fn published(f: &Fixture) -> Vec<PathBuf> {
    let parent = f.archive.0.join("local").join(f.problem);
    let mut paths: Vec<_> = fs::read_dir(parent)
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("manifest.json").is_file())
        .collect();
    paths.sort();
    paths
}

fn staging_empty(f: &Fixture) {
    let staging = f.archive.0.join(".cpforge-archive").join("staging");
    assert!(fs::read_dir(staging).unwrap().next().is_none());
}

fn manifest(path: &Path) -> Value {
    cpforge::archive::manifest::decode(
        fs::File::open(path.join("manifest.json")).unwrap(),
        path.file_name().unwrap().to_str().unwrap(),
    )
    .unwrap()
}

pub(super) fn verify_payload(f: &Fixture, path: &Path) -> Value {
    let value = manifest(path);
    let summary = fs::read(path.join("summary.json")).unwrap();
    assert_eq!(value["summary_sha256"], sha(&summary));
    let summary: Value = serde_json::from_slice(&summary).unwrap();
    assert_eq!(summary["snapshot"], value["snapshot"]);
    assert_eq!(summary["archived_at"], value["created_at"]);
    // Use the actual config-show bytes to decide whether the optional document
    // must be stored, independently of the manifest's claim (AR §4.3).
    let expected = f
        .command(&["config", "show", "--problem", "p", "--json"])
        .output()
        .unwrap();
    assert_eq!(expected.status.code(), Some(0), "{expected:?}");
    // CLI delivery appends one LF; the stored document has no framing newline.
    let expected_config = expected.stdout.strip_suffix(b"\n").unwrap();
    let omissions: Vec<_> = value["omissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["what"] == "config_too_large")
        .collect();
    if expected_config.len() > 1_048_576 {
        assert!(!path.join("config.json").exists());
        assert_eq!(value["config_sha256"], Value::Null);
        assert_eq!(
            omissions,
            [&serde_json::json!({
                "what":"config_too_large", "count":1,
                "bytes":expected_config.len().to_string()
            })]
        );
    } else {
        let config = fs::read(path.join("config.json")).unwrap();
        assert_eq!(config, expected_config);
        assert_eq!(value["config_sha256"], sha(&config));
        assert!(omissions.is_empty());
    }
    for entry in value["entries"].as_array().unwrap() {
        let tree = entry["tree"].as_str().unwrap();
        let relative = entry["path"].as_str().unwrap();
        let file = relative.split('/').fold(path.join(tree), |p, c| p.join(c));
        if entry["kind"] == "dir" {
            assert!(file.is_dir());
            continue;
        }
        let actual = saved_file(fs::File::open(&file).unwrap());
        assert_eq!(
            actual,
            SavedEntry::File {
                size: entry["size"].as_str().unwrap().parse().unwrap(),
                sha256: entry["sha256"].as_str().unwrap().to_owned(),
            }
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                entry["exec"],
                fs::metadata(&file).unwrap().permissions().mode() & 0o100 != 0
            );
        }
        let source_base = if tree == "problem" {
            f.path("problems/p")
        } else {
            f.path(&format!(".cpforge/{tree}/p"))
        };
        let source = relative.split('/').fold(source_base, |p, c| p.join(c));
        if tree == "problem" && relative == "problem.toml" {
            assert_eq!(entry["source_sha256"], sha(&fs::read(source).unwrap()));
            let doc: toml_edit::DocumentMut = fs::read_to_string(&file).unwrap().parse().unwrap();
            assert_eq!(
                doc["problem"]["archived_at"].as_str(),
                value["created_at"].as_str()
            );
        } else {
            assert_eq!(actual, saved_file(fs::File::open(source).unwrap()));
        }
    }
    value
}

pub(super) fn directory_link(source: &Path, target: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(source, target).unwrap();
    #[cfg(windows)]
    assert!(
        Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(target)
            .arg(source)
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn root_alias_is_planned_and_applied_at_the_canonical_path() {
    let f = Fixture::new();
    let alias = f.path("archive-alias");
    directory_link(&f.archive.0, &alias);
    let before = snapshot(&f.workspace.0);
    let mut c = f.command(&["archive", "p", "--cleanup", "keep", "--json"]);
    c.arg("--to").arg(&alias);
    let out = f.unchanged(c, 0);
    let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
    let root = cpforge::report::wire::decode_native(
        &serde_json::to_vec(&plan["problems"][0]["destination"]["root"]).unwrap(),
    )
    .unwrap();
    assert_eq!(PathBuf::from(root), f.archive.0);
    assert!(!f.archive.path(".cpforge-archive").exists());
    let mut c = f.command(&["archive", "p", "--apply", "--cleanup", "keep", "--json"]);
    c.arg("--to").arg(&alias);
    let (_, report) = output(c, 0);
    let root = cpforge::report::wire::decode_native(
        &serde_json::to_vec(&report["problems"][0]["snapshot"]["root"]).unwrap(),
    )
    .unwrap();
    assert_eq!(PathBuf::from(root), f.archive.0);
    verify_payload(&f, &published(&f)[0]);
    assert_eq!(snapshot(&f.workspace.0), before);
}

#[test]
fn layout_link_is_refused_by_plan_and_apply() {
    let f = Fixture::new();
    let outside = Directory::new();
    directory_link(&outside.0, &f.archive.path("local"));
    f.refuse("link_in_destination");
    assert!(fs::read_dir(&outside.0).unwrap().next().is_none());
    assert!(!f.archive.path(".cpforge-archive").exists());
}

#[test]
fn export_publishes_verified_payload_and_preserves_workspace() {
    let f = Fixture::new();
    f.write("problems/p/problem.toml", "# before\r\nschema=1\r\n[problem]\r\nid='local:p' # id\r\narchived_at = '2020-01-01T00:00:00.000Z' # old\r\n[config]\r\nlanguage='cpp'\r\n");
    f.write("problems/p/empty/.keep", b"");
    fs::remove_file(f.path("problems/p/empty/.keep")).unwrap();
    f.write(
        ".cpforge/state.toml",
        "schema=1\ncurrent_problem='local:p'\n",
    );
    f.write(".cpforge/facts/p/sentinel", b"derived, untouched");
    f.write(".cpforge/submit/p/version.txt", b"submission");
    f.write(
        "contests/c/contest.toml",
        "schema=1\n[[problem]]\nid='local:p'\nlabel='A'\n",
    );
    let identities: BTreeMap<_, _> = snapshot(&f.workspace.0)
        .keys()
        .map(|p| {
            let path = f.workspace.0.join(p);
            (p.clone(), object_identity(&path))
        })
        .collect();
    let before = snapshot(&f.workspace.0);
    let mut c = command(&f);
    c.args(["--on-existing", "new"]);
    let (_, report) = output(c, 0);
    assert_eq!(report["document"], "archive");
    assert_eq!(report["problems"][0]["retirement"], "exported");
    assert_eq!(report["problems"][0]["selection_cleared"], false);
    assert_eq!(report["problems"][0]["reused"], false);
    assert!(report["problems"][0]["cleanup"].is_null());
    assert_eq!(snapshot(&f.workspace.0), before);
    for (relative, identity) in identities {
        assert_eq!(object_identity(&f.workspace.0.join(relative)), identity);
    }
    let paths = published(&f);
    assert_eq!(paths.len(), 1);
    let value = verify_payload(&f, &paths[0]);
    assert_eq!(report["problems"][0]["snapshot"]["id"], value["snapshot"]);
    assert!(!paths[0].join("submit").exists());
    let omissions: Vec<_> = value["omissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["what"] == "submit")
        .collect();
    assert_eq!(
        omissions,
        [&serde_json::json!({"what":"submit", "count":1, "bytes":"10"})]
    );
    let archived = fs::read_to_string(paths[0].join("problem").join("problem.toml")).unwrap();
    let expected = fs::read_to_string(f.path("problems/p/problem.toml"))
        .unwrap()
        .replace(
            "'2020-01-01T00:00:00.000Z'",
            &format!("\"{}\"", value["created_at"].as_str().unwrap()),
        );
    assert_eq!(archived, expected);
    staging_empty(&f);
}

#[test]
fn contest_member_is_snapshot_only() {
    let f = Fixture::new();
    f.write(
        "contests/c/contest.toml",
        "schema=1\n[[problem]]\nid='local:p'\nlabel='A'\n",
    );
    let before = snapshot(&f.workspace.0);
    let mut c = f.command(&["archive", "p", "--apply", "--json"]);
    c.arg("--to").arg(&f.archive.0);
    let (_, report) = output(c, 9);
    assert_eq!(report["problems"][0]["retirement"], "snapshot_only");
    assert_eq!(report["problems"][0]["reason"], "member_of_active_contest");
    assert_eq!(snapshot(&f.workspace.0), before);
    assert_eq!(published(&f).len(), 1);
    assert!(!f.path(".cpforge/archive").exists());
}

#[test]
fn bound_plan_and_to_override_do_not_edit_configuration() {
    let f = Fixture::new();
    let default = Directory::new();
    let root = toml_edit::Value::from(default.0.to_str().unwrap()).to_string();
    f.write(
        "cpforge.toml",
        format!("schema=1\n[archive]\nroots=[{root}]\ndefault_root={root}\ncleanup='keep'\n"),
    );
    let plan = f.plan(&["--cleanup", "keep"]);
    let hash = plan["plan"].as_str().unwrap();
    let mut stale = command(&f);
    stale.args(["--plan", "old"]);
    let out = f.unchanged(stale, 8);
    assert!(String::from_utf8_lossy(&out.stdout).contains("the archive plan changed"));
    assert!(String::from_utf8_lossy(&out.stderr).contains(hash));
    let before = snapshot(&f.workspace.0);
    let mut c = command(&f);
    c.args(["--plan", hash]);
    let (out, report) = output(c, 0);
    assert_eq!(report["plan"], hash);
    assert!(String::from_utf8_lossy(&out.stderr).contains("not listed in archive.roots"));
    assert!(fs::read_dir(&default.0).unwrap().next().is_none());
    assert_eq!(snapshot(&f.workspace.0), before);
    let (_, report) = output(f.command(&["archive", "p", "--apply", "--json"]), 0);
    assert_eq!(
        report["problems"][0]["snapshot"]["root"]["utf8"],
        default.0.to_str().unwrap()
    );
    assert_eq!(snapshot(&f.workspace.0), before);
}

#[test]
fn human_output_names_snapshot_and_export_outcome() {
    let f = Fixture::new();
    let mut c = f.command(&["archive", "p", "--apply", "--cleanup", "keep"]);
    c.arg("--to").arg(&f.archive.0);
    let out = c.output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("Archived local:p") && text.contains("exported"));
    assert!(text.contains(manifest(&published(&f)[0])["snapshot"].as_str().unwrap()));
    for token in ["schema:", "document:", "Some(", "None", "{ "] {
        assert!(!text.contains(token), "{text}");
    }
    fs::remove_dir_all(f.path("problems/p")).unwrap();
    let mut restore = f.command(&["restore"]);
    restore.arg(&published(&f)[0]);
    let output = restore.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("Restored local:p"), "{text}");
    let repeated = restore.output().unwrap();
    assert!(repeated.status.success(), "{repeated:?}");
    assert!(
        String::from_utf8_lossy(&repeated.stdout).contains("already restored; nothing changed"),
        "{repeated:?}"
    );
    for token in [
        "schema:",
        "document:",
        "already_restored",
        "Some(",
        "None",
        "{ ",
    ] {
        assert!(!text.contains(token), "{text}");
    }
}

#[test]
fn reuse_checks_source_payload_modes_omissions_and_configuration() {
    for change in [
        "none",
        "discarded_same_size",
        "source",
        "config",
        "payload",
        "omissions",
        "exec",
        "summary",
        "stored_config",
    ] {
        #[cfg(windows)]
        if change == "exec" {
            continue;
        }
        let f = Fixture::new();
        f.write("problems/p/notes.md", b"discarded");
        f.write("cpforge.toml", "schema=1\n[archive]\ndiscard=['notes']\n");
        output(command(&f), 0);
        let first = published(&f).remove(0);
        match change {
            "discarded_same_size" => f.write("problems/p/notes.md", b"different"),
            "source" => f.write("problems/p/main.cpp", b"different bytes"),
            "config" => f.write(
                "cpforge.toml",
                "schema=1\n[archive]\ndiscard=['notes']\n[retention]\nkeep_jobs=21\n",
            ),
            "payload" => {
                fs::write(first.join("problem").join("main.cpp"), b"corrupt payload").unwrap()
            }
            "omissions" => f.write("problems/p/notes.md", b"longer discarded notes"),
            "summary" => fs::write(first.join("summary.json"), b"corrupt summary").unwrap(),
            "stored_config" => fs::write(first.join("config.json"), b"corrupt config").unwrap(),
            #[cfg(unix)]
            "exec" => {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(
                    f.path("problems/p/main.cpp"),
                    fs::Permissions::from_mode(0o755),
                )
                .unwrap();
            }
            _ => {}
        }
        let refused = f.unchanged(command(&f), 8);
        assert!(String::from_utf8_lossy(&refused.stdout).contains("snapshot_exists"));
        let before = snapshot(&f.workspace.0);
        let root_before = snapshot(&f.archive.0);
        let mut c = command(&f);
        c.args(["--on-existing", "reuse-identical"]);
        let identical = matches!(change, "none" | "discarded_same_size");
        let (_, value) = output(c, if identical { 0 } else { 8 });
        assert_eq!(snapshot(&f.workspace.0), before);
        assert_eq!(snapshot(&f.archive.0), root_before);
        if identical {
            assert_eq!(value["problems"][0]["reused"], true);
            assert_eq!(
                value["problems"][0]["snapshot"]["id"],
                manifest(&first)["snapshot"]
            );
        } else {
            assert!(
                value["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("snapshot_exists")
            );
        }
        assert_eq!(published(&f).len(), 1);
        let mut c = command(&f);
        c.args(["--on-existing", "new"]);
        output(c, 0);
        assert_eq!(published(&f).len(), 2);
    }
}

#[test]
fn published_payload_accepts_maximum_depth_and_relative_path() {
    let f = Fixture::new();
    // 32 components, 1,024 bytes including separators; no component exceeds 255.
    let mut components = vec!["d".to_owned(); 27];
    components.extend([
        "w".repeat(255),
        "x".repeat(255),
        "y".repeat(255),
        "z".repeat(200),
        "f".to_owned(),
    ]);
    assert_eq!(components.len(), 32);
    assert_eq!(components.join("/").len(), 1024);
    payload_file(&f.path("problems/p"), &components);
    output(command(&f), 0);
    let value = manifest(&published(&f)[0]);
    let file = value["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["path"].as_str().is_some_and(|p| p.len() == 1024))
        .unwrap();
    assert_eq!(file["sha256"], sha(b"payload"));
    let mut restore = f.command(&["restore"]);
    restore
        .arg(&published(&f)[0])
        .args(["--into", "boundary", "--json"]);
    output(restore, 0);
    let restored = snapshot(&f.path("problems/boundary"));
    let relative: PathBuf = components.iter().collect();
    assert_eq!(
        restored[&relative],
        SavedEntry::File {
            size: 7,
            sha256: sha(b"payload")
        }
    );
}

#[test]
fn kept_submit_and_fetch_trees_are_copied_alongside_problem() {
    let f = Fixture::new();
    f.history(
        TXN,
        &[
            ("tests/kept.in", b"input", "input", "registered"),
            ("tests/kept.ans", b"answer", "answer", "registered"),
        ],
        "committed",
    );
    f.write("problems/p/tests/kept.in", b"input");
    f.write("problems/p/tests/kept.ans", b"answer");
    f.write(".cpforge/submit/p/version.txt", b"submitted bytes");
    f.write("cpforge.toml", "schema=1\n[archive]\nkeep=['submit']\n");
    let before = snapshot(&f.workspace.0);
    output(command(&f), 0);
    let value = verify_payload(&f, &published(&f)[0]);
    assert_eq!(
        value["omissions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|o| o["what"] == "submit")
            .count(),
        0
    );
    for tree in ["problem", "fetch", "submit"] {
        assert!(
            value["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["tree"] == tree)
        );
    }
    assert_eq!(snapshot(&f.workspace.0), before);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[path = "../support/tiny_filesystem.rs"]
mod tiny_filesystem;

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn cross_filesystem_snapshot_and_real_root_disk_full() {
    let Some(filesystem) = tiny_filesystem::TinyFs::one_mib() else {
        return;
    };
    let mut f = Fixture::new();
    // Keep the mount owner alive; Directory owns only our child of that volume.
    let root = filesystem.directory.join("archive");
    fs::create_dir(&root).unwrap();
    f.archive = Directory(root);
    let before = snapshot(&f.workspace.0);
    output(command(&f), 0);
    verify_payload(&f, &published(&f)[0]);
    filesystem.fill();
    f.write("problems/p/large.bin", vec![1; 2 * 1024 * 1024]);
    let mut c = command(&f);
    c.args(["--on-existing", "new"]);
    let (_, error) = output(c, 8);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("disk_full")
    );
    staging_empty(&f);
    assert_eq!(published(&f).len(), 1);
    fs::remove_file(f.path("problems/p/large.bin")).unwrap();
    assert_eq!(snapshot(&f.workspace.0), before);
}

#[test]
fn unmentioned_helper_and_alternate_source_are_retained() {
    let f = Fixture::new();
    let files: [(&str, &[u8], &str); 2] = [
        ("helpers.hpp", b"// helper\n#define ANSWER 42\n", "other"),
        (
            "alt.cpp",
            b"// alternate\nint main() { return 0; }\n",
            "sources",
        ),
    ];
    for (name, bytes, _) in files {
        f.write(&format!("problems/p/{name}"), bytes);
    }
    let plan = f.plan(&[]);
    assert_eq!(
        plan["problems"][0]["other_files"],
        serde_json::json!(["helpers.hpp"])
    );
    assert_eq!(f.classes(&[])["sources"], (2, true));
    assert_eq!(f.classes(&[])["other"], (1, true));
    output(command(&f), 0);
    let path = published(&f).remove(0);
    let manifest = verify_payload(&f, &path);
    for (name, bytes, class) in files {
        let entries: Vec<_> = manifest["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["tree"] == "problem" && e["path"] == name)
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["kind"], "file");
        assert_eq!(entries[0]["class"], class);
        assert_eq!(entries[0]["size"], bytes.len().to_string());
        assert_eq!(entries[0]["sha256"], sha(bytes));
        assert_eq!(fs::read(path.join("problem").join(name)).unwrap(), bytes);
    }
}

#[test]
fn summary_truncates_long_title_and_url_at_utf8_boundaries() {
    for over in [false, true] {
        let f = Fixture::new();
        let title = if over {
            format!("{}é-tail", "t".repeat(1023))
        } else {
            "t".repeat(1024)
        };
        let url = if over {
            format!("{}界-tail", "u".repeat(2047))
        } else {
            "u".repeat(2048)
        };
        f.write("problems/p/problem.toml", format!("schema=1\n[problem]\nid='local:p'\ntitle='{title}'\nurl='{url}'\n[config]\nlanguage='cpp'\n"));
        output(command(&f), 0);
        let path = published(&f).remove(0);
        let bytes = fs::read(path.join("summary.json")).unwrap();
        assert!(bytes.len() <= 65_536);
        let text = std::str::from_utf8(&bytes).unwrap();
        let summary: Value = serde_json::from_str(text).unwrap();
        assert_eq!(summary["title"], "t".repeat(if over { 1023 } else { 1024 }));
        assert_eq!(summary["url"], "u".repeat(if over { 2047 } else { 2048 }));
        assert_eq!(summary["title_truncated"], over);
        assert_eq!(summary["url_truncated"], over);
        verify_payload(&f, &path);
    }
}

fn external_config(template: &Path) -> String {
    format!(
        "schema=1\n[languages.cpp.template]\npath={}\n[languages.cpp.build]\nargv=['missing-archive-compiler', '{{sources}}', '-o', '{{artifact}}']\n",
        serde_json::to_string(template.to_str().unwrap()).unwrap()
    )
}

fn assert_native_summary(value: &Value, text: &str) {
    let head = &text[..text.len().min(512)]; // These fixture paths are ASCII.
    assert_eq!(
        value,
        &serde_json::json!({
            "head":{"utf8":head}, "len":text.len().to_string(),
            "truncated":text.len() > 512, "sha256":sha(text.as_bytes())
        })
    );
}

#[test]
fn writer_records_configured_externals_and_submit_omission() {
    let f = Fixture::new();
    let template = f.path("missing-template.cpp");
    f.write("cpforge.toml", external_config(&template));
    f.write(".cpforge/submit/p/first", b"first submission");
    f.write(".cpforge/submit/p/second", b"second");
    output(command(&f), 0);
    let path = published(&f).remove(0);
    let manifest = verify_payload(&f, &path);
    for (key, kind, text) in [
        (
            "languages.cpp.template.path",
            "template",
            template.to_str().unwrap(),
        ),
        (
            "languages.cpp.build.argv.0",
            "program",
            "missing-archive-compiler",
        ),
    ] {
        let found: Vec<_> = manifest["externals"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["key"] == key)
            .collect();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["kind"], kind);
        assert_native_summary(&found[0]["value"], text);
    }
    let omissions: Vec<_> = manifest["omissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o["what"] == "submit")
        .collect();
    assert_eq!(
        omissions,
        [&serde_json::json!({"what":"submit", "count":2, "bytes":"22"})]
    );
    assert!(!path.join("submit").exists());
    assert!(!template.exists());
}

#[test]
fn configured_externals_are_bounded_and_never_run() {
    let f = Fixture::new();
    let baseline = f.plan(&[])["problems"][0]["externals"]
        .as_array()
        .unwrap()
        .len();
    let mut template = f.path("missing-template");
    // Keep each component portable, and the full native value exactly 2,000 bytes.
    while template.to_str().unwrap().len() + 102 < 2000 {
        template.push("x".repeat(100));
    }
    let remaining = 2000 - template.to_str().unwrap().len() - 1;
    template.push("y".repeat(remaining));
    let mut config = external_config(&template);
    f.write("cpforge.toml", &config);
    let mut export = command(&f);
    export.env("CPF_STORAGE_SPAWN_COUNTER", f.path("spawn-count"));
    output(export, 0);
    #[cfg(feature = "storage-test-hooks")]
    assert_eq!(fs::read_to_string(f.path("spawn-count")).unwrap(), "0");
    let path = published(&f).remove(0);
    let manifest = verify_payload(&f, &path);
    let external = manifest["externals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["key"] == "languages.cpp.template.path")
        .unwrap();
    assert_eq!(external["kind"], "template");
    assert_native_summary(&external["value"], template.to_str().unwrap());
    assert_eq!(external["value"]["len"], "2000");
    fs::remove_dir_all(f.path("problems/p")).unwrap();
    let mut restore = f.command(&["restore"]);
    restore
        .arg(&path)
        .arg("--json")
        .env("CPF_STORAGE_SPAWN_COUNTER", f.path("spawn-count"));
    let (_, report) = output(restore, 0);
    let program = report["externals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["key"] == "languages.cpp.build.argv.0")
        .unwrap();
    assert_eq!(program["exists"], Value::Null);
    let external = report["externals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["key"] == "languages.cpp.template.path")
        .unwrap();
    assert_eq!(external["exists"], Value::Null);
    assert!(!template.exists());
    #[cfg(feature = "storage-test-hooks")]
    assert_eq!(fs::read_to_string(f.path("spawn-count")).unwrap(), "0");
    #[cfg(not(feature = "storage-test-hooks"))]
    assert!(!f.path("spawn-count").exists());
    for index in 0..260 {
        config.push_str(&format!(
            "[commands.external{index:03}]\nargv=['missing-external-{index:03}']\n"
        ));
    }
    f.write("cpforge.toml", config);
    let mut next = command(&f);
    next.args(["--on-existing", "new"])
        .env("CPF_STORAGE_SPAWN_COUNTER", f.path("spawn-count"));
    output(next, 0);
    #[cfg(feature = "storage-test-hooks")]
    assert_eq!(fs::read_to_string(f.path("spawn-count")).unwrap(), "0");
    let paths = published(&f);
    assert_eq!(paths.len(), 2);
    let newest = paths.iter().find(|candidate| **candidate != path).unwrap();
    let manifest = verify_payload(&f, newest);
    assert_eq!(manifest["externals"].as_array().unwrap().len(), 256);
    assert_eq!(manifest["externals_dropped"], (baseline + 261 - 256) as u32);
}

#[cfg(feature = "storage-test-hooks")]
mod hooks {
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

    fn wait(child: &mut Child) -> std::process::ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                return status;
            }
            assert!(Instant::now() < deadline, "archive child hung");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn save(f: &Fixture, relative: &str, bytes: &[u8]) {
        let temporary = f.path("editor-save.tmp");
        fs::write(&temporary, bytes).unwrap();
        fs::rename(temporary, f.path(relative)).unwrap();
    }

    fn at_copy(f: &Fixture, change: impl FnOnce()) -> (Output, Value) {
        let mut c = command(f);
        c.env("CPF_STORAGE_PAUSE_AT", "archive.copied#1")
            .env_remove("CPF_STORAGE_BARRIER_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = Running(c.spawn().unwrap());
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
            "CPF-PAUSED archive.copied#1"
        );
        change();
        child.0.stdin.as_mut().unwrap().write_all(b"x").unwrap();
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
    fn concurrent_layout_creation_is_checked_before_publication() {
        for file in [false, true] {
            let f = Fixture::new();
            let controls = Directory::new();
            let point = "archive.before_layout_create";
            let mut c = command(&f);
            c.env("CPF_STORAGE_PAUSE_AT", point)
                .env("CPF_STORAGE_BARRIER_DIR", &controls.0)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = Running(c.spawn().unwrap());
            let stdout = child.0.stdout.take().unwrap();
            let (tx, rx) = mpsc::channel();
            let reader = std::thread::spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut marker = String::new();
                reader.read_line(&mut marker).unwrap();
                tx.send(marker).unwrap();
                let mut remaining = Vec::new();
                reader.read_to_end(&mut remaining).unwrap();
                remaining
            });
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(15)).unwrap().trim(),
                format!("CPF-PAUSED {point}")
            );
            let parent = f.archive.0.join("local");
            fs::create_dir(&parent).unwrap();
            if file {
                fs::write(parent.join("p"), b"independent creator").unwrap();
            } else {
                fs::create_dir(parent.join("p")).unwrap();
            }
            fs::write(controls.0.join(format!("{point}.release")), b"").unwrap();
            let status = wait(&mut child.0);
            let stdout = reader.join().unwrap();
            assert_eq!(
                status.code(),
                Some(if file { 8 } else { 0 }),
                "{}",
                String::from_utf8_lossy(&stdout)
            );
            staging_empty(&f);
            if file {
                assert_eq!(fs::read(parent.join("p")).unwrap(), b"independent creator");
                assert!(published(&f).is_empty());
            } else {
                verify_payload(&f, &published(&f)[0]);
            }
        }
    }

    #[test]
    fn reuse_considers_only_the_newest_complete_snapshot() {
        let f = Fixture::new();
        let mut c = command(&f);
        c.env("CPF_STORAGE_ORG_NOW", "2026-01-01T00:00:00.000Z");
        output(c, 0);
        f.write("problems/p/main.cpp", b"later source");
        let mut c = command(&f);
        c.args(["--on-existing", "new"])
            .env("CPF_STORAGE_ORG_NOW", "2026-01-02T00:00:00.000Z");
        output(c, 0);
        f.write("problems/p/main.cpp", b"int main() {}\n");
        let mut c = command(&f);
        c.args(["--on-existing", "reuse-identical"]);
        let out = f.unchanged(c, 8);
        assert!(String::from_utf8_lossy(&out.stdout).contains("snapshot_exists"));
        assert_eq!(published(&f).len(), 2);
    }

    #[test]
    fn interrupted_marker_bootstrap_is_completed_only_by_apply() {
        let f = Fixture::new();
        let before = snapshot(&f.workspace.0);
        let marker = f.archive.path(".cpforge-archive");
        let record = marker.join("root.toml");
        let mut c = command(&f);
        c.env("CPF_STORAGE_CRASH_AT", "archive.root_locked");
        let out = c.output().unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("CPF-CRASH-AT archive.root_locked"));
        assert!(marker.join("lock").is_file());
        assert!(!record.exists());
        assert!(published(&f).is_empty());
        assert_eq!(snapshot(&f.workspace.0), before);

        // A reader reports the incomplete marker without attempting repair.
        let mut c = f.command(&["archive", "p", "--json"]);
        c.arg("--to").arg(&f.archive.0);
        let out = f.unchanged(c, 8);
        assert!(String::from_utf8_lossy(&out.stdout).contains("invalid archive root.toml"));
        assert!(!record.exists());

        // Apply may complete a missing record, never replace an invalid one.
        for (bytes, reason) in [
            ("schema=1\nextra=true\n", "invalid archive root.toml"),
            ("schema=2\nfuture=true\n", "archive root.toml too_new"),
        ] {
            fs::write(&record, bytes).unwrap();
            f.refuse(reason);
        }
        fs::remove_file(&record).unwrap();
        output(command(&f), 0);
        assert_eq!(fs::read(&record).unwrap(), b"schema = 1\n");
        assert_eq!(published(&f).len(), 1);
        verify_payload(&f, &published(&f)[0]);
        staging_empty(&f);
        assert_eq!(snapshot(&f.workspace.0), before);
    }

    #[test]
    fn all_snapshot_crash_points_recover_or_preserve_the_committed_snapshot() {
        for point in [
            "archive.root_staged",
            "archive.copied#1",
            "archive.copied#2",
            "archive.manifest_written",
            "archive.published",
        ] {
            let f = Fixture::new();
            let before = snapshot(&f.workspace.0);
            let mut c = command(&f);
            c.env("CPF_STORAGE_CRASH_AT", point);
            let out = c.output().unwrap();
            assert!(!out.status.success(), "{out:?}");
            assert!(
                String::from_utf8_lossy(&out.stderr)
                    .lines()
                    .any(|line| line == format!("CPF-CRASH-AT {point}"))
            );
            assert_eq!(snapshot(&f.workspace.0), before);
            assert_eq!(
                published(&f).len(),
                usize::from(point == "archive.published")
            );
            // Root recovery runs before deciding to reuse the existing snapshot.
            let mut c = command(&f);
            c.args(["--on-existing", "reuse-identical"]);
            output(c, 0);
            assert_eq!(published(&f).len(), 1);
            verify_payload(&f, &published(&f)[0]);
            staging_empty(&f);
            assert_eq!(snapshot(&f.workspace.0), before);
        }
    }

    #[test]
    fn disk_full_aborts_and_uncertain_publication_is_snapshot_only() {
        for fault in ["write", "publish", "uncertain"] {
            let f = Fixture::new();
            let before = snapshot(&f.workspace.0);
            let mut c = command(&f);
            c.env("CPF_STORAGE_ARCHIVE_FAULT", fault);
            let (out, value) = output(c, if fault == "uncertain" { 9 } else { 8 });
            assert_eq!(snapshot(&f.workspace.0), before);
            staging_empty(&f);
            assert!(!f.path(".cpforge/archive").exists());
            if fault == "uncertain" {
                assert_eq!(value["problems"][0]["retirement"], "snapshot_only");
                assert_eq!(
                    value["problems"][0]["reason"],
                    "snapshot_durability_uncertain"
                );
                assert!(String::from_utf8_lossy(&out.stderr).contains("durability_uncertain"));
                verify_payload(&f, &published(&f)[0]);
            } else {
                assert!(published(&f).is_empty());
                assert!(
                    value["error"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("disk_full")
                );
                output(command(&f), 0);
                verify_payload(&f, &published(&f)[0]);
            }
        }
    }

    #[test]
    fn snapshot_permission_and_io_abort_without_success() {
        for class in ["permission", "io"] {
            let f = Fixture::new();
            let before = snapshot(&f.workspace.0);
            let source = f.path("problems/p/problem.toml");
            let mut expected_path = PathBuf::new();
            #[cfg(unix)]
            let permissions = fs::metadata(&source).unwrap().permissions();
            #[cfg(unix)]
            // Mode bits cannot deny the superuser. CI runs this case as an
            // unprivileged account; the I/O case still runs as root.
            // SAFETY: geteuid queries the process identity and has no preconditions.
            if class == "permission" && unsafe { libc::geteuid() } == 0 {
                continue;
            }
            let (out, report) = at_copy(&f, || {
                if class == "io" {
                    let stages: Vec<_> = fs::read_dir(f.archive.path(".cpforge-archive/staging"))
                        .unwrap()
                        .map(|e| e.unwrap().path())
                        .collect();
                    assert_eq!(stages.len(), 1);
                    expected_path = stages[0].join("problem").join("problem.toml");
                    // create_new sees AlreadyExists on every OS, independently
                    // of each OS's error for opening a directory as a file.
                    fs::write(&expected_path, b"occupied staging destination").unwrap();
                } else {
                    expected_path = source.clone();
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        fs::set_permissions(&source, fs::Permissions::from_mode(0o000)).unwrap();
                    }
                    #[cfg(windows)]
                    {
                        let deny = Command::new("icacls")
                            .arg(&source)
                            .args(["/deny", "*S-1-1-0:(RD)"])
                            .output()
                            .unwrap();
                        assert_eq!(deny.status.code(), Some(0), "{deny:?}");
                    }
                }
            });
            if class == "permission" {
                #[cfg(unix)]
                fs::set_permissions(&source, permissions).unwrap();
                #[cfg(windows)]
                {
                    let reset = Command::new("icacls")
                        .arg(&source)
                        .args(["/remove:d", "*S-1-1-0"])
                        .output()
                        .unwrap();
                    assert_eq!(reset.status.code(), Some(0), "{reset:?}");
                }
            }
            assert_eq!(out.status.code(), Some(8), "{out:?}");
            let message = report["error"]["message"].as_str().unwrap();
            assert!(message.starts_with(&format!("{class}: ")), "{message}");
            // Human stderr retains the full path even when the JSON diagnostic
            // is shortened by the report text bound.
            assert!(
                String::from_utf8_lossy(&out.stderr).contains(expected_path.to_str().unwrap()),
                "{out:?}"
            );
            assert_eq!(published(&f).len(), 0);
            staging_empty(&f);
            assert_eq!(snapshot(&f.workspace.0), before);
            assert!(!f.path(".cpforge/archive").exists());
        }
    }

    #[test]
    fn edits_during_copy_detect_unread_bytes_and_new_names_but_keep_copied_bytes() {
        for edit in ["unread", "copied", "new", "discarded_size", "discarded_new"] {
            let f = Fixture::new();
            // Byte order puts this first, before main.cpp and problem.toml.
            f.write("problems/p/a.txt", b"original");
            f.write("problems/p/notes.md", b"discarded");
            f.write("cpforge.toml", "schema=1\n[archive]\ndiscard=['notes']\n");
            let (out, value) = at_copy(&f, || match edit {
                "unread" => save(&f, "problems/p/main.cpp", b"int MAIN() {}\n"),
                "copied" => save(&f, "problems/p/a.txt", b"modified"),
                "discarded_size" => f.write("problems/p/notes.md", b"larger discarded"),
                "discarded_new" => f.write("problems/p/notes-new", b"new"),
                _ => f.write("problems/p/new.txt", b"new"),
            });
            if edit == "copied" {
                assert_eq!(out.status.code(), Some(0), "{out:?}");
                let path = published(&f).remove(0);
                assert_eq!(
                    fs::read(path.join("problem").join("a.txt")).unwrap(),
                    b"original"
                );
                assert_eq!(fs::read(f.path("problems/p/a.txt")).unwrap(), b"modified");
                assert_eq!(value["problems"][0]["retirement"], "exported");
            } else {
                assert_eq!(out.status.code(), Some(8), "{out:?}");
                assert!(
                    value["error"]["message"]
                        .as_str()
                        .unwrap()
                        .contains("source_changed")
                );
                assert!(published(&f).is_empty());
            }
            staging_empty(&f);
        }
    }

    #[test]
    fn writer_accepts_exact_transformed_limits_and_refuses_one_over_without_root_writes() {
        let baseline = Fixture::new();
        output(command(&baseline), 0);
        let baseline_manifest = manifest(&published(&baseline)[0]);
        let entries = baseline_manifest["entries"].as_array().unwrap();
        let total: u64 = entries
            .iter()
            .map(|e| e["size"].as_str().unwrap().parse::<u64>().unwrap())
            .sum();
        let file = entries
            .iter()
            .map(|e| e["size"].as_str().unwrap().parse::<u64>().unwrap())
            .max()
            .unwrap();
        for (name, bound) in [
            ("CPF_STORAGE_ARCHIVE_ENTRIES", entries.len() as u64),
            ("CPF_STORAGE_ARCHIVE_FILE_BYTES", file),
            ("CPF_STORAGE_ARCHIVE_TOTAL_BYTES", total),
        ] {
            let f = Fixture::new();
            let mut c = command(&f);
            c.env(name, bound.to_string());
            output(c, 0);
            verify_payload(&f, &published(&f)[0]);
            let f = Fixture::new();
            let mut c = command(&f);
            c.env(name, (bound - 1).to_string());
            let out = f.unchanged(c, 8);
            assert!(String::from_utf8_lossy(&out.stdout).contains("snapshot_too_large"));
        }
    }

    #[test]
    fn fsync_trace_orders_payload_manifest_rename_and_parent_sync() {
        let f = Fixture::new();
        let recorder = Directory::new();
        let trace = recorder.0.join("sync.tsv");
        let mut c = command(&f);
        c.env("CPF_STORAGE_FSYNC_TRACE", &trace);
        output(c, 0);
        let rows = fs::read_to_string(trace).unwrap();
        let rows: Vec<_> = rows.lines().collect();
        let manifest_write = rows
            .iter()
            .position(|r| r.starts_with("manifest_write\t"))
            .unwrap();
        let rename = rows
            .iter()
            .position(|r| r.starts_with("rename\t") && r.contains("p-"))
            .unwrap();
        assert!(manifest_write < rename);
        for name in ["main.cpp", "problem.toml", "summary.json", "config.json"] {
            assert!(
                rows[..manifest_write]
                    .iter()
                    .any(|r| r.starts_with("file_sync\t") && r.ends_with(name)),
                "{name}: {rows:?}"
            );
        }
        assert!(
            rows[manifest_write + 1..rename]
                .iter()
                .any(|r| r.starts_with("file_sync\t") && r.ends_with("manifest.json"))
        );
        #[cfg(unix)]
        {
            let parent = f.archive.0.join("local").join(f.problem);
            assert!(
                rows[rename + 1..].contains(&format!("dir_sync\t{}", parent.display()).as_str())
            );
        }
        #[cfg(windows)]
        assert!(!rows.iter().any(|r| r.starts_with("dir_sync\t")));
    }

    #[test]
    fn network_warnings_do_not_block_export() {
        #[cfg(target_os = "linux")]
        let types = [
            "6969", "517b", "ff534d42", "fe534d42", "01021997", "65735546",
        ];
        #[cfg(target_os = "macos")]
        let types = ["nfs", "smbfs", "afpfs", "webdav"];
        #[cfg(windows)]
        let types = ["4"];
        for kind in types {
            let f = Fixture::new();
            let mut c = command(&f);
            c.env("CPF_STORAGE_ARCHIVE_FILESYSTEM", kind);
            let (out, _) = output(c, 0);
            assert_eq!(
                String::from_utf8_lossy(&out.stderr)
                    .matches("the archive folder is on a network filesystem")
                    .count(),
                1
            );
            assert_eq!(published(&f).len(), 1);
        }
    }
}
