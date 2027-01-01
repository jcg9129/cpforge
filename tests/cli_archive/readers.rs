//! Archive listing/search rows and the shared organisation reader guarantees.
use super::publication::output;
use super::*;

fn roots(f: &Fixture, paths: &[&Path]) {
    let mut document: toml_edit::DocumentMut = "schema=1\n[archive]\n".parse().unwrap();
    let mut array = toml_edit::Array::new();
    for path in paths {
        array.push(path.to_str().unwrap());
    }
    document["archive"]["roots"] = toml_edit::value(array);
    f.write("cpforge.toml", document.to_string());
}
fn export(f: &Fixture, root: &Path, layout: &str) -> PathBuf {
    let mut document: toml_edit::DocumentMut = fs::read_to_string(f.path("cpforge.toml"))
        .unwrap()
        .parse()
        .unwrap();
    document["archive"]["layout"] = toml_edit::value(layout);
    f.write("cpforge.toml", document.to_string());
    let mut command = f.command(&["archive", "p", "--apply", "--cleanup", "keep", "--json"]);
    command.arg("--to").arg(root);
    let (_, value) = output(command, 0);
    value["problems"][0]["snapshot"]["path"]
        .as_str()
        .unwrap()
        .split('/')
        .fold(root.to_owned(), |p, c| p.join(c))
}
fn json_unchanged(f: &Fixture, command: Command) -> Value {
    serde_json::from_slice(&f.unchanged(command, 0).stdout).unwrap()
}
fn listing(f: &Fixture) -> Command {
    let mut command = f.command(&["ls", "--archived", "--json"]);
    command.arg("--root").arg(&f.archive.0);
    command
}
fn searching(f: &Fixture, terms: &[&str]) -> Command {
    let mut command = f.command(&["search", "--json"]);
    command
        .args(terms)
        .arg("--root")
        .arg(&f.archive.0)
        .env("TZ", "UTC0");
    command
}
fn kinds(value: &Value, field: &str) -> Vec<String> {
    value[field]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["kind"].as_str().unwrap().to_owned())
        .collect()
}
fn summary(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path.join("summary.json")).unwrap()).unwrap()
}
fn set_summary(path: &Path, value: &Value) {
    fs::write(
        path.join("summary.json"),
        serde_json::to_vec(value).unwrap(),
    )
    .unwrap();
}

#[test]
fn roots_and_frozen_summaries_are_ordered_and_read_only() {
    let f = Fixture::new();
    roots(&f, &[]);
    // Organisation values belong to [problem], independently of effective config.
    f.write("problems/p/problem.toml", "schema=1\n[problem]\nid='local:p'\ntags=['DP']\ntitle='Frozen title'\ncreated_at='2026-11-23'\n[config]\nlanguage='cpp'\n");
    f.write(
        "contests/c/contest.toml",
        "schema=1\ntags=['rated']\n[[problem]]\nid='local:p'\n",
    );
    let second = Directory::new();
    let z = export(&f, &f.archive.0, "z/{problem_id}");
    let a = export(&f, &f.archive.0, "a/{problem_id}");
    let other = export(&f, &second.0, "other/{problem_id}");
    roots(&f, &[&second.0, &f.archive.0]);
    f.write(
        "problems/p/problem.toml",
        "schema=1\n[problem]\nid='local:p'\ntags=['changed']\ntitle='Changed title'\n",
    );
    // Removing an idle lock makes accidental reader bootstrapping observable.
    fs::remove_file(f.path(".cpforge/lock")).unwrap();
    let before_second = snapshot(&second.0);
    let value = json_unchanged(
        &f,
        f.command(&[
            "ls",
            "--archived",
            "--json",
            "--tag",
            "dp",
            "--contest",
            "c",
        ]),
    );
    let rows = value["problems"].as_array().unwrap();
    assert_eq!(value["kind"], "archived");
    assert_eq!(rows.len(), 3);
    for (row, path) in rows.iter().zip([&other, &a, &z]) {
        assert_eq!(row["origin"], "snapshot");
        assert_eq!(row["title"], "Frozen title");
        assert_eq!(row["tags"], serde_json::json!(["DP"]));
        assert_eq!(row["user_status"], Value::Null);
        assert_eq!(row["effective_status"], "new");
        assert_eq!(row["contests"], serde_json::json!(["c"]));
        assert_eq!(
            row["snapshot"]["id"],
            path.file_name().unwrap().to_str().unwrap()
        );
        assert_eq!(row["snapshot"]["complete"], true);
    }
    assert_eq!(snapshot(&second.0), before_second);
    assert!(!f.path(".cpforge/lock").exists());
    // Explicit roots append, including a repeated root, without reordering config.
    let mut command = f.command(&["ls", "--archived", "--json"]);
    command.arg("--root").arg(&second.0);
    let value = json_unchanged(&f, command);
    assert_eq!(value["problems"].as_array().unwrap().len(), 4);
    assert_eq!(
        value["problems"][3]["snapshot"]["id"],
        other.file_name().unwrap().to_str().unwrap()
    );
}

#[test]
fn roots_and_summaries_report_every_classification_with_absolute_paths() {
    let f = Fixture::new();
    roots(&f, &[]);
    let path = export(&f, &f.archive.0, "local/{problem_id}");
    let original = fs::read(path.join("summary.json")).unwrap();
    for (bytes, expected) in [
        (b"{".to_vec(), "summary_malformed"),
        (b"{\"schema\":2}".to_vec(), "summary_too_new"),
        (b"{\"schema\":1,\"schema\":1}".to_vec(), "summary_malformed"),
        (vec![b' '; 65_537], "summary_too_large"),
    ] {
        fs::write(path.join("summary.json"), bytes).unwrap();
        let value = json_unchanged(&f, listing(&f));
        assert!(
            kinds(&value, "invalid").iter().any(|kind| kind == expected),
            "{value}"
        );
        assert_eq!(
            value["invalid"][0]["path"]["utf8"],
            path.join("summary.json").to_str().unwrap()
        );
    }
    fs::write(path.join("summary.json"), original).unwrap();
    fs::remove_file(path.join("manifest.json")).unwrap();
    let value = json_unchanged(&f, listing(&f));
    assert_eq!(value["problems"][0]["snapshot"]["complete"], false);
    assert!(
        kinds(&value, "invalid")
            .iter()
            .any(|kind| kind == "manifest_missing")
    );

    let absent = f.archive.path("absent");
    let file = f.archive.path("file");
    fs::write(&file, b"x").unwrap();
    let unmarked = Directory::new();
    let bad = Directory::new();
    fs::create_dir(bad.path(".cpforge-archive")).unwrap();
    for (marker, expected) in [
        ("schema=2\n", "root_record_too_new"),
        ("schema=[\n", "root_record_malformed"),
        ("schema=1\nunknown=1\n", "root_record_malformed"),
    ] {
        fs::write(bad.path(".cpforge-archive/root.toml"), marker).unwrap();
        roots(&f, &[&absent, &file, &unmarked.0, &bad.0]);
        let value = json_unchanged(&f, f.command(&["ls", "--archived", "--json"]));
        assert_eq!(
            kinds(&value, "invalid"),
            [
                "root_unavailable",
                "root_unavailable",
                "not_an_archive_root",
                expected
            ]
        );
        for finding in value["invalid"].as_array().unwrap() {
            assert!(Path::new(finding["path"]["utf8"].as_str().unwrap()).is_absolute());
        }
    }
    fs::remove_file(bad.path(".cpforge-archive/root.toml")).unwrap();
    fs::create_dir(bad.path(".cpforge-archive/root.toml")).unwrap();
    roots(&f, &[&bad.0]);
    let value = json_unchanged(&f, f.command(&["ls", "--archived", "--json"]));
    assert_eq!(kinds(&value, "invalid"), ["root_record_unreadable"]);
}

#[test]
fn configuration_errors_are_findings_and_explicit_roots_still_run() {
    let f = Fixture::new();
    roots(&f, &[]);
    f.write("problems/p/notes.md", "needle\n");
    export(&f, &f.archive.0, "local/{problem_id}");
    f.write("user.toml", "schema=[\n");
    let value = json_unchanged(&f, searching(&f, &["needle"]));
    assert_eq!(value["archives"], true);
    assert_eq!(value["hits"].as_array().unwrap().len(), 2);
    assert_eq!(value["hits"][0]["origin"], "active");
    assert_eq!(value["hits"][0]["snapshot"], Value::Null);
    assert_eq!(value["hits"][1]["origin"], "snapshot");
    assert_eq!(kinds(&value, "findings"), ["roots_unavailable"]);
    let value = json_unchanged(&f, listing(&f));
    assert_eq!(value["problems"].as_array().unwrap().len(), 1);
    assert_eq!(kinds(&value, "invalid"), ["roots_unavailable"]);
    let mut command = searching(&f, &["needle"]);
    command.arg("--no-archives");
    let value = json_unchanged(&f, command);
    assert_eq!(value["archives"], false);
    assert_eq!(value["hits"].as_array().unwrap().len(), 1);
    assert_eq!(value["incomplete"], false);
    assert!(value["findings"].as_array().unwrap().is_empty());
    // Active listing remains configuration-free too.
    let value = json_unchanged(&f, f.command(&["ls", "--json"]));
    assert_eq!(value["problems"][0]["snapshot"], Value::Null);
    assert!(value["invalid"].as_array().unwrap().is_empty());
}

#[test]
fn invalid_explicit_roots_are_findings_and_other_sources_still_run() {
    let f = Fixture::new();
    roots(&f, &[]);
    f.write("problems/p/notes.md", "needle\n");
    export(&f, &f.archive.0, "local/{problem_id}");
    for bad_config in [false, true] {
        if bad_config {
            f.write("user.toml", "schema=[\n");
        }
        for path in ["rel", "rel/dir", "~other/x", "~"] {
            for (mut command, findings, rows, count) in [
                (listing(&f), "invalid", "problems", 1),
                (searching(&f, &["needle"]), "findings", "hits", 2),
            ] {
                command.args(["--root", path]);
                let value = json_unchanged(&f, command);
                let expected = if bad_config {
                    vec!["roots_unavailable", "root_unavailable"]
                } else {
                    vec!["root_unavailable"]
                };
                assert_eq!(kinds(&value, findings), expected, "{value}");
                assert_eq!(value[rows].as_array().unwrap().len(), count, "{value}");
                let finding = value[findings].as_array().unwrap().last().unwrap();
                assert!(Path::new(finding["path"]["utf8"].as_str().unwrap()).is_absolute());
                assert!(
                    finding["message"]
                        .as_str()
                        .unwrap()
                        .contains("absolute or start with ~/"),
                    "{value}"
                );
                if rows == "hits" {
                    assert_eq!(
                        value["incomplete_reasons"],
                        serde_json::json!(["unreadable_source"])
                    );
                }
            }
        }
    }
    let value = json_unchanged(
        &f,
        f.command(&[
            "search",
            "needle",
            "--no-archives",
            "--root",
            "rel",
            "--json",
        ]),
    );
    assert_eq!(value["hits"].as_array().unwrap().len(), 1);
    assert_eq!(value["incomplete"], false);
    assert!(value["findings"].as_array().unwrap().is_empty());
}

#[test]
fn archived_dates_match_summary_and_restored_problem_and_empty_roots_are_explained() {
    let f = Fixture::new();
    roots(&f, &[]);
    let out = f.unchanged(f.command(&["ls", "--archived"]), 0);
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .contains("no archive folders are configured; pass --root <dir>")
    );
    let path = export(&f, &f.archive.0, "local/{problem_id}");
    let value = summary(&path);
    let day = &value["archived_at"].as_str().unwrap()[..10];
    let mut command = listing(&f);
    command.args(["--archived-in", day]).env("TZ", "UTC0");
    assert_eq!(
        json_unchanged(&f, command)["problems"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let mut command = listing(&f);
    command
        .args(["--archived-in", "1970-01-01"])
        .env("TZ", "UTC0");
    assert!(
        json_unchanged(&f, command)["problems"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    fs::remove_dir_all(f.path("problems/p")).unwrap();
    let mut command = f.command(&["restore", "--json"]);
    command.arg(&path);
    output(command, 0);
    let mut command = f.command(&["ls", "--json", "--archived-in", day]);
    command.env("TZ", "UTC0");
    let value = json_unchanged(&f, command);
    assert_eq!(value["problems"].as_array().unwrap().len(), 1);
    let mut command = searching(&f, &["local:p"]);
    command.args(["--archived-in", day]);
    let value = json_unchanged(&f, command);
    assert_eq!(value["hits"].as_array().unwrap().len(), 2);
}

#[test]
fn contest_summaries_list_planned_members_and_manifest_presence() {
    let f = Fixture::new();
    roots(&f, &[]);
    let source = export(&f, &f.archive.0, "local/{problem_id}");
    let sid = source
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .replacen("p-", "c-", 1);
    let path = f.archive.path("contests/c").join(&sid);
    fs::create_dir_all(path.join("contest")).unwrap();
    let mut value = summary(&source);
    value["snapshot"] = sid.clone().into();
    value["kind"] = "contest".into();
    value["identity"] = "local:c".into();
    value["dir"] = "c".into();
    value["layout_path"] = "contests/c".into();
    value["tags"] = serde_json::json!(["rated"]);
    value["members"] = 2.into();
    value["complete"] = false.into();
    set_summary(&path, &value);
    fs::write(path.join("contest").join("contest.toml"), "schema=1\ntags=['rated']\n[[problem]]\nid='local:p'\nlabel='A'\n[[problem]]\nid='local:q'\nlabel='B'\n").unwrap();
    let intent = serde_json::json!({
        "schema": 1, "document": "archive_contest_intent", "platform": if cfg!(windows) { "windows" } else { "unix" },
        "identity": "local:c", "dir": "c", "plan": "a".repeat(64),
        "members": [
            { "label": "A", "identity": "local:p", "dir": "p", "plan": "b".repeat(64) },
            { "label": "B", "identity": "local:q", "dir": "q", "plan": "c".repeat(64) },
        ]
    });
    fs::write(
        path.join("intent.json"),
        serde_json::to_vec(&intent).unwrap(),
    )
    .unwrap();
    let mut command = listing(&f);
    command.args(["--contests", "--tag", "rated", "--site", "local"]);
    let listed = json_unchanged(&f, command);
    assert_eq!(listed["kind"], "archived_contests");
    let row = &listed["contests"][0];
    assert_eq!(row["contest"], "c");
    assert_eq!(row["members"], 2);
    assert!(row["counts"].as_array().unwrap().is_empty());
    assert_eq!(row["snapshot"]["complete"], false);
    assert!(
        kinds(&listed, "invalid")
            .iter()
            .any(|kind| kind == "manifest_missing")
    );
}

#[test]
fn archive_notes_share_matching_utf8_truncation_and_line_rules() {
    let f = Fixture::new();
    roots(&f, &[]);
    f.write(
        "problems/p/notes.md",
        "archivedneedle e\u{301}\r\n".repeat(20),
    );
    let path = export(&f, &f.archive.0, "local/{problem_id}");
    f.write("problems/p/notes.md", "active only\n");
    let value = json_unchanged(&f, searching(&f, &["archivedneedle", "é"]));
    let row = &value["hits"][0];
    assert_eq!(value["hits"].as_array().unwrap().len(), 1);
    assert_eq!(row["origin"], "snapshot");
    assert_eq!(
        row["notes_lines"],
        serde_json::json!((1..=16).collect::<Vec<_>>())
    );
    assert_eq!(row["notes_lines_dropped"], 4);
    assert_eq!(value["incomplete"], false);
    for (mut bytes, truncated, invalid) in [
        (vec![b'x'; 65_536], false, false),
        (vec![b'x'; 65_537], true, false),
        (vec![0xff; 65_537], true, true),
    ] {
        bytes[..6].copy_from_slice(b"needle");
        fs::write(path.join("problem").join("notes.md"), bytes).unwrap();
        let value = json_unchanged(&f, searching(&f, &["needle"]));
        assert_eq!(value["hits"][0]["notes_truncated"], truncated);
        assert_eq!(
            kinds(&value, "findings")
                .iter()
                .any(|kind| kind == "notes_not_utf8"),
            invalid
        );
        assert_eq!(value["incomplete"], truncated);
    }
    let mut bytes = vec![b'x'; 65_535];
    bytes.extend_from_slice("€".as_bytes());
    fs::write(path.join("problem").join("notes.md"), bytes).unwrap();
    let value = json_unchanged(&f, searching(&f, &["€"]));
    assert!(value["hits"].as_array().unwrap().is_empty());
    assert!(
        !kinds(&value, "findings")
            .iter()
            .any(|kind| kind == "notes_not_utf8")
    );
    let mut command = searching(&f, &["archivedneedle"]);
    command.arg("--no-notes");
    let value = json_unchanged(&f, command);
    assert!(value["hits"].as_array().unwrap().is_empty());
    assert_eq!(value["incomplete"], false);
}

#[test]
fn archive_notes_directories_are_findings_even_with_no_hits() {
    let f = Fixture::new();
    roots(&f, &[]);
    let path = export(&f, &f.archive.0, "local/{problem_id}");
    fs::create_dir(path.join("problem").join("notes.md")).unwrap();
    let value = json_unchanged(&f, searching(&f, &["unmatched"]));
    assert!(value["hits"].as_array().unwrap().is_empty());
    assert_eq!(kinds(&value, "findings"), ["notes_not_regular"]);
    assert_eq!(
        value["incomplete_reasons"],
        serde_json::json!(["unreadable_source"])
    );
    let mut command = searching(&f, &["unmatched"]);
    command.arg("--no-notes");
    assert_eq!(json_unchanged(&f, command)["incomplete"], false);
}

#[cfg(unix)]
#[test]
fn archive_links_and_fifos_are_never_read() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    roots(&f, &[]);
    let path = export(&f, &f.archive.0, "local/{problem_id}");
    let outside = Directory::new();
    fs::write(outside.path("notes.md"), b"outside needle").unwrap();
    symlink(&outside.0, f.archive.path("linked-layout")).unwrap();
    let notes = path.join("problem").join("notes.md");
    symlink(outside.path("notes.md"), &notes).unwrap();
    let before = snapshot(&outside.0);
    let value = json_unchanged(&f, searching(&f, &["outside"]));
    assert!(value["hits"].as_array().unwrap().is_empty());
    let findings = kinds(&value, "findings");
    assert!(findings.iter().any(|kind| kind == "link"));
    assert!(findings.iter().any(|kind| kind == "notes_not_regular"));
    fs::remove_file(&notes).unwrap();
    let name = std::ffi::CString::new(notes.as_os_str().as_bytes()).unwrap();
    // SAFETY: name is NUL-terminated and mkfifo retains no pointers.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let value = json_unchanged(&f, searching(&f, &["outside"]));
    assert!(
        kinds(&value, "findings")
            .iter()
            .any(|kind| kind == "notes_not_regular")
    );
    assert_eq!(snapshot(&outside.0), before);
    fs::remove_file(&notes).unwrap();
    // A linked intermediate payload directory must also be refused.
    fs::rename(path.join("problem"), path.join("saved-problem")).unwrap();
    symlink(&outside.0, path.join("problem")).unwrap();
    let value = json_unchanged(&f, searching(&f, &["outside"]));
    assert!(value["hits"].as_array().unwrap().is_empty());
    assert!(
        kinds(&value, "findings")
            .iter()
            .any(|kind| kind == "notes_not_regular")
    );
    // Summary links use the same no-follow handle opening as notes.
    fs::rename(path.join("summary.json"), path.join("saved-summary.json")).unwrap();
    symlink(path.join("saved-summary.json"), path.join("summary.json")).unwrap();
    let value = json_unchanged(&f, listing(&f));
    assert!(kinds(&value, "invalid").iter().any(|kind| kind == "link"));
}

#[cfg(unix)]
#[test]
fn unreadable_archive_directories_are_reported_and_siblings_are_kept() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid only reads the effective uid; root bypasses mode bits.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let f = Fixture::new();
    roots(&f, &[]);
    export(&f, &f.archive.0, "local/{problem_id}");
    let blocked = f.archive.path("blocked");
    fs::create_dir(&blocked).unwrap();
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o000)).unwrap();
    let out = listing(&f).output().unwrap();
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(out.status.success(), "{out:?}");
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["problems"].as_array().unwrap().len(), 1);
    assert!(
        kinds(&value, "invalid")
            .iter()
            .any(|kind| kind == "unreadable_directory")
    );
}

#[cfg(windows)]
#[test]
fn archive_junctions_and_denied_notes_are_reported() {
    let f = Fixture::new();
    roots(&f, &[]);
    let path = export(&f, &f.archive.0, "local/{problem_id}");
    let outside = Directory::new();
    fs::write(outside.path("notes.md"), b"outside needle").unwrap();
    let junction = f.archive.path("linked-layout");
    let out = Command::new("cmd.exe")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&outside.0)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let value = json_unchanged(&f, listing(&f));
    assert!(kinds(&value, "invalid").iter().any(|kind| kind == "link"));
    let value = json_unchanged(&f, searching(&f, &["outside"]));
    assert_eq!(value["hits"].as_array().unwrap().len(), 0);
    assert!(kinds(&value, "findings").iter().any(|kind| kind == "link"));
    assert_eq!(
        fs::read(outside.path("notes.md")).unwrap(),
        b"outside needle"
    );
    fs::remove_dir(junction).unwrap();
    fs::rename(path.join("problem"), path.join("saved-problem")).unwrap();
    super::publication::directory_link(&outside.0, &path.join("problem"));
    let value = json_unchanged(&f, searching(&f, &["outside"]));
    assert_eq!(value["hits"].as_array().unwrap().len(), 0);
    assert!(
        kinds(&value, "findings")
            .iter()
            .any(|kind| kind == "notes_not_regular")
    );
    assert_eq!(
        fs::read(outside.path("notes.md")).unwrap(),
        b"outside needle"
    );
    fs::remove_dir(path.join("problem")).unwrap();
    fs::rename(path.join("saved-problem"), path.join("problem")).unwrap();
    let notes = path.join("problem").join("notes.md");
    fs::write(&notes, b"denied needle").unwrap();
    let deny = Command::new("icacls")
        .arg(&notes)
        .args(["/deny", "*S-1-1-0:(RD)"])
        .output()
        .unwrap();
    assert!(deny.status.success(), "{deny:?}");
    let out = searching(&f, &["needle"]).output().unwrap();
    let reset = Command::new("icacls")
        .arg(&notes)
        .args(["/remove:d", "*S-1-1-0"])
        .output()
        .unwrap();
    assert!(reset.status.success(), "{reset:?}");
    assert!(out.status.success(), "{out:?}");
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["incomplete"], true);
    assert!(
        kinds(&value, "findings")
            .iter()
            .any(|kind| kind == "notes_unreadable")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn native_archive_roots_remain_lossless_in_documents() {
    use std::os::unix::ffi::OsStringExt;
    let f = Fixture::new();
    roots(&f, &[]);
    let root = f
        .archive
        .0
        .join(std::ffi::OsString::from_vec(b"root-\xff".to_vec()));
    fs::create_dir(&root).unwrap();
    export(&f, &root, "local/{problem_id}");
    let mut command = f.command(&["ls", "--archived", "--json"]);
    command.arg("--root").arg(&root);
    let value = json_unchanged(&f, command);
    assert!(value["problems"][0]["snapshot"]["root"]["bytes_b64"].is_string());
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn workspace_and_archives_share_both_budgets_and_no_archives_reads_no_root() {
    let f = Fixture::new();
    roots(&f, &[]);
    f.write("problems/p/notes.md", "needle\n");
    export(&f, &f.archive.0, "local/{problem_id}");
    let mut command = searching(&f, &["needle"]);
    command.arg("--no-archives");
    let workspace = json_unchanged(&f, command);
    let entries = workspace["entries"].as_u64().unwrap();
    let bytes = workspace["bytes_read"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    let logs = Directory::new();
    let log = logs.path("trace");
    let mut command = searching(&f, &["needle"]);
    command.env("CPF_STORAGE_SEARCH_IO", &log);
    let all = json_unchanged(&f, command);
    assert_eq!(all["hits"].as_array().unwrap().len(), 2);
    let trace = fs::read_to_string(&log).unwrap();
    let read_bytes: u64 = trace
        .lines()
        .filter_map(|line| {
            let fields = line.split('\t').collect::<Vec<_>>();
            (fields[1] == "read").then(|| fields[3].parse::<u64>().unwrap())
        })
        .sum();
    assert_eq!(all["bytes_read"], read_bytes.to_string());
    assert!(
        trace
            .lines()
            .filter(|line| line.contains("\topen\t"))
            .all(|line| !line.contains("manifest.json"))
    );
    for (variable, limit, reason) in [
        ("CPF_STORAGE_SEARCH_ENTRIES", entries + 2, "entry_limit"),
        ("CPF_STORAGE_SEARCH_BYTES", bytes + 1, "byte_limit"),
    ] {
        let mut command = searching(&f, &["needle"]);
        command.env(variable, limit.to_string());
        let value = json_unchanged(&f, command);
        assert_eq!(value["hits"].as_array().unwrap().len(), 1, "{value}");
        assert_eq!(value["hits"][0]["origin"], "active");
        assert_eq!(value["incomplete_reasons"], serde_json::json!([reason]));
        assert!(value["entries"].as_u64().unwrap() <= 100_000);
        assert!(
            value["bytes_read"]
                .as_str()
                .unwrap()
                .parse::<u64>()
                .unwrap()
                <= 67_108_864
        );
    }
    fs::remove_file(&log).unwrap();
    let mut command = searching(&f, &["needle"]);
    command
        .arg("--no-archives")
        .env("CPF_STORAGE_SEARCH_IO", &log);
    let value = json_unchanged(&f, command);
    assert_eq!(value["incomplete"], false);
    let trace = fs::read_to_string(&log).unwrap();
    assert!(!trace.contains(f.archive.0.to_str().unwrap()));
    assert!(!trace.contains("root.toml"));
    assert!(!trace.contains("summary.json"));
    assert_eq!(value["entries"].as_u64(), Some(entries));
    assert_eq!(value["bytes_read"], bytes.to_string());
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn cancellation_abandons_stalled_archive_enumeration_for_search_and_listing() {
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    let f = Fixture::new();
    roots(&f, &[]);
    f.write("problems/p/notes.md", "needle\n");
    export(&f, &f.archive.0, "local/{problem_id}");
    let before_workspace = snapshot(&f.workspace.0);
    let before_archive = snapshot(&f.archive.0);
    for search in [true, false] {
        let mut command = if search {
            searching(&f, &["needle"])
        } else {
            listing(&f)
        };
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::{
                Console::AllocConsole, Threading::CREATE_NEW_PROCESS_GROUP,
            };
            // SAFETY: failure only means a console is already attached.
            unsafe {
                AllocConsole();
            }
            command.creation_flags(CREATE_NEW_PROCESS_GROUP);
        }
        let mut child = command
            .env("CPF_STORAGE_PAUSE_AT", "archive.reader_readdir")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (output_tx, output_rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut stdout = BufReader::new(stdout);
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            ready_tx.send(line).unwrap();
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes).unwrap();
            let _ = output_tx.send(bytes);
        });
        let marker = ready_rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|error| {
                let _ = child.kill();
                let _ = child.wait();
                panic!("archive reader barrier: {error}");
            });
        assert_eq!(marker.trim_end(), "CPF-PAUSED archive.reader_readdir");
        #[cfg(unix)]
        // SAFETY: child is live; kill retains no pointers.
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, GenerateConsoleCtrlEvent};
            // SAFETY: child owns its process group in this console.
            assert_ne!(
                unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, child.id()) },
                0
            );
        }
        let bytes = output_rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap_or_else(|error| {
                let _ = child.kill();
                let _ = child.wait();
                panic!("cancelled archive output: {error}");
            });
        let until = Instant::now() + Duration::from_secs(1);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                panic!("archive reader did not exit");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let out = child.wait_with_output().unwrap();
        reader.join().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(out.status.signal(), Some(libc::SIGINT));
        }
        #[cfg(windows)]
        assert_eq!(out.status.code(), Some(6));
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        if search {
            assert_eq!(value["hits"].as_array().unwrap().len(), 1);
            assert_eq!(value["hits"][0]["origin"], "active");
            assert_eq!(
                value["incomplete_reasons"],
                serde_json::json!(["cancelled"])
            );
        } else {
            assert_eq!(value["kind"], "archived");
            assert!(value["problems"].as_array().unwrap().is_empty());
        }
        assert!(String::from_utf8_lossy(&out.stderr).contains("cancelled"));
    }
    assert_eq!(snapshot(&f.workspace.0), before_workspace);
    assert_eq!(snapshot(&f.archive.0), before_archive);
}

#[test]
fn archive_metadata_matching_uses_frozen_fields_and_filters() {
    let f = Fixture::new();
    roots(&f, &[]);
    f.write("problems/p/problem.toml", "schema=1\n[problem]\nid='local:p'\ntitle='Frozen title'\nurl='https://example.invalid/graph'\ntags=['DP']\nstatus='solved'\n[config]\nlanguage='cpp'\n");
    export(&f, &f.archive.0, "local/{problem_id}");
    f.write("problems/p/problem.toml", BASE);
    let mut command = searching(&f, &["LOCAL:P", "frozen", "graph", "dp", "solved"]);
    command.args([
        "--no-notes",
        "--status",
        "solved",
        "--site",
        "local",
        "--tag",
        "dp",
    ]);
    let value = json_unchanged(&f, command);
    assert_eq!(value["hits"].as_array().unwrap().len(), 1);
    assert_eq!(value["hits"][0]["origin"], "snapshot");
    assert_eq!(
        value["hits"][0]["fields"],
        serde_json::json!(["identity", "title", "url", "tags", "status"])
    );
    let mut command = searching(&f, &["frozen"]);
    command.args(["--tag", "missing"]);
    assert!(
        json_unchanged(&f, command)["hits"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn archive_readers_ignore_held_workspace_and_archive_locks() {
    let f = Fixture::new();
    roots(&f, &[]);
    export(&f, &f.archive.0, "local/{problem_id}");
    let before_workspace = snapshot(&f.workspace.0);
    let before_archive = snapshot(&f.archive.0);
    let workspace_lock = f.workspace.lock();
    let root_lock = cpforge::storage::ArchiveRootLock::new(&f.workspace.0, &f.archive.0).unwrap();
    {
        let _workspace = workspace_lock.acquire("reader fixture").unwrap();
        let _archive = root_lock.acquire("reader fixture").unwrap();
        // On Windows the held lock files cannot be snapshotted through another handle.
        for command in [listing(&f), searching(&f, &["local:p"])] {
            let (_, value) = output(command, 0);
            assert!(value["invalid"].as_array().is_none_or(Vec::is_empty));
            assert!(value["findings"].as_array().is_none_or(Vec::is_empty));
        }
    }
    drop(root_lock);
    drop(workspace_lock);
    assert_eq!(snapshot(&f.workspace.0), before_workspace);
    assert_eq!(snapshot(&f.archive.0), before_archive);
}

#[test]
fn archived_reader_errors_keep_command_and_usage_classification() {
    let f = Fixture::new();
    roots(&f, &[]);
    let outside = Directory::new();
    for mut command in [listing(&f), searching(&f, &["term"])] {
        command.current_dir(&outside.0);
        let (_, value) = output(command, 8);
        assert_eq!(value["document"], "error");
        assert!(matches!(value["command"].as_str(), Some("ls" | "search")));
    }
    for args in [vec!["ls", "--root", "relative"], vec!["search", "--json"]] {
        let out = f.unchanged(f.command(&args), 2);
        assert!(out.stdout.is_empty(), "{out:?}");
    }
}

#[test]
fn archive_search_never_runs_enabled_hooks() {
    let f = Fixture::new();
    f.write("problems/p/notes.md", b"sentinelneedle\n");
    let path = export(&f, &f.archive.0, "local/{problem_id}");
    fs::remove_dir_all(f.path("problems/p")).unwrap();
    trusted_hooks(&f);
    let sequence = fs::read(f.path(".cpforge/job-seq")).ok();
    let mut command = f.trusted_command(&["search", "sentinelneedle", "--json"]);
    command
        .arg("--root")
        .arg(&f.archive.0)
        .env("CPF_STORAGE_SPAWN_COUNTER", f.path("spawn-count"));
    let (_, value) = output(command, 0);
    assert_eq!(value["hits"].as_array().unwrap().len(), 1);
    assert_eq!(value["hits"][0]["origin"], "snapshot");
    assert_eq!(
        value["hits"][0]["snapshot"]["id"],
        path.file_name().unwrap().to_str().unwrap()
    );
    assert_no_jobs_or_hooks(&f, sequence);
}

#[test]
fn query_uses_frozen_fields_and_archive_dates_in_list_and_search() {
    let f = Fixture::new();
    // Export's --to does not register a root for subsequent readers.
    roots(&f, &[&f.archive.0]);
    f.write("problems/p/problem.toml", "schema=1\n[problem]\nid='local:p'\ntitle='Frozen title'\ntags=['DP']\ncreated_at='2026-11-23'\n[config]\nlanguage='cpp'\n");
    export(&f, &f.archive.0, "local/{problem_id}");
    f.write(
        "problems/p/problem.toml",
        "schema=1\n[problem]\nid='local:p'\ntitle='Changed title'\ntags=['changed']\n",
    );
    let query = "title:frozen tag:dp created:2026-11-23 archived:2026-11-23..";
    for args in [
        vec!["ls", "--archived", "-q", query, "--json"],
        vec!["search", "-q", query, "--json"],
    ] {
        let mut command = f.command(&args);
        // Frozen date-only metadata is encoded as a midnight UTC timestamp.
        command.env("TZ", "UTC0");
        let value = json_unchanged(&f, command);
        let key = if args[0] == "ls" { "problems" } else { "hits" };
        let rows = value[key].as_array().unwrap();
        assert_eq!(rows.len(), 1, "{args:?}: {value}");
        assert_eq!(rows[0]["origin"], "snapshot");
        assert!(rows[0]["score"].as_i64().unwrap() > 0);
        assert_eq!(value["query"], query);
    }
}
