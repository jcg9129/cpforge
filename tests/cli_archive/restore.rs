//! Real CLI restore vectors. No engine, hooks, or network are needed.
use super::publication::output;
use super::*;

fn export(f: &Fixture) -> PathBuf {
    let mut c = f.command(&["archive", "p", "--apply", "--cleanup", "keep", "--json"]);
    c.arg("--to").arg(&f.archive.0);
    let (_, value) = output(c, 0);
    value["problems"][0]["snapshot"]["path"]
        .as_str()
        .unwrap()
        .split('/')
        .fold(f.archive.0.clone(), |p, c| p.join(c))
}
fn command(f: &Fixture, snapshot: &Path) -> Command {
    let mut c = f.command(&["restore"]);
    c.arg(snapshot)
        .arg("--json")
        .env_remove("CPF_STORAGE_RESTORE_FAULT");
    c
}
fn remove_active(f: &Fixture) {
    fs::remove_dir_all(f.path("problems/p")).unwrap();
    let fetch = f.path(".cpforge/fetch/p");
    if fetch.exists() {
        fs::remove_dir_all(fetch).unwrap();
    }
}
fn read_manifest(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path.join("manifest.json")).unwrap()).unwrap()
}
fn edit_manifest(path: &Path, edit: impl FnOnce(&mut Value)) {
    let mut value = read_manifest(path);
    edit(&mut value);
    fs::write(
        path.join("manifest.json"),
        serde_json::to_vec(&value).unwrap(),
    )
    .unwrap();
}
fn update_payload(path: &Path, name: &str, bytes: &[u8]) {
    let file = name.split('/').fold(path.join("problem"), |p, c| p.join(c));
    fs::write(file, bytes).unwrap();
    edit_manifest(path, |value| {
        let entry = value["entries"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|e| e["tree"] == "problem" && e["path"] == name)
            .unwrap();
        entry["size"] = bytes.len().to_string().into();
        entry["sha256"] = sha(bytes).into();
    });
}
fn empty_transactions(f: &Fixture) {
    for parent in [".cpforge/archive", ".cpforge/staging"] {
        assert!(
            fs::read_dir(f.path(parent))
                .into_iter()
                .flatten()
                .next()
                .is_none(),
            "{parent}"
        );
    }
}
fn history(f: &Fixture) {
    f.history(
        TXN,
        &[
            ("tests/a.in", b"input", "input", "registered"),
            ("tests/a.ans", b"answer", "answer", "registered"),
        ],
        "committed",
    );
    f.write("problems/p/tests/a.in", b"input");
    f.write("problems/p/tests/a.ans", b"answer");
}

#[test]
fn ordinary_restore_is_byte_identical_and_rerun_is_read_only() {
    for layout in ["flat", "site"] {
        for (key, identity) in [("p", "local:p"), ("atcoder-abc400_a", "atcoder:abc400_a")] {
            let f = Fixture::with_layout(key, identity, layout);
            f.write("problems/p/empty/.keep", b"");
            let path = export(&f);
            let payload = snapshot(&path.join("problem"));
            let archive = snapshot(&f.archive.0);
            remove_active(&f);
            let (_, value) = output(command(&f, &path), 0);
            assert_eq!(value["document"], "restore");
            assert_eq!(value["restored"][0]["problem"], identity);
            assert_eq!(value["restored"][0]["dir"], key);
            assert_eq!(read_manifest(&path)["dir"], key);
            assert!(
                !value["findings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v == "submit_not_restored")
            );
            assert_eq!(snapshot(&f.path("problems/p")), payload);
            assert_eq!(snapshot(&f.archive.0), archive);
            empty_transactions(&f);
            let out = f.unchanged(command(&f, &path), 0);
            let value: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert!(
                value["findings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v == "already_restored")
            );
        }
    }
}

#[test]
fn archive_restore_across_migrated_layouts_keeps_snapshot_and_copy_keys() {
    for (from, to) in [("flat", "site"), ("site", "flat")] {
        for (key, identity) in [("p", "local:p"), ("atcoder-abc400_a", "atcoder:abc400_a")] {
            let f = Fixture::with_layout(key, identity, from);
            f.catalog(&[("a", "sample", Some((b"input", b"answer")))]);
            history(&f);
            let path = export(&f);
            let payload = snapshot(&path.join("problem"));
            let archive = snapshot(&f.archive.0);
            assert_eq!(read_manifest(&path)["dir"], key);
            remove_active(&f);
            let out = f.command(&["layout", to, "--apply"]).output().unwrap();
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            assert!(out.stderr.is_empty(), "{out:?}");
            let (_, restored) = output(command(&f, &path), 0);
            assert_eq!(restored["restored"][0]["dir"], key);
            assert_eq!(restored["restored"][0]["problem"], identity);
            assert_eq!(snapshot(&f.path("problems/p")), payload);
            for (option, name) in [("--into", "copy"), ("--as", "another")] {
                let mut c = command(&f, &path);
                c.args([option, name]);
                let (_, restored) = output(c, 0);
                assert_eq!(restored["restored"][0]["dir"], name);
                assert_eq!(restored["restored"][0]["problem"], format!("local:{name}"));
                let text =
                    fs::read_to_string(f.path(&format!("problems/{name}/problem.toml"))).unwrap();
                let doc: toml_edit::DocumentMut = text.parse().unwrap();
                assert_eq!(
                    doc["problem"]["id"].as_str(),
                    Some(format!("local:{name}").as_str())
                );
                assert_eq!(doc["problem"]["origin"].as_str(), Some(identity));
            }
            assert_eq!(snapshot(&f.archive.0), archive);
            empty_transactions(&f);
        }
    }
}

#[test]
fn into_preserves_catalog_stress_and_first_origin() {
    let f = Fixture::with_identity("atcoder-abc400_a", "atcoder:abc400_a");
    let base = "schema = 1\r\n# leading\r\n[problem]\r\nid = 'atcoder:abc400_a' # identity\r\ntitle = 'A'\r\n[config]\r\nlanguage='cpp'\r\n";
    f.write("problems/p/problem.toml", base);
    f.catalog(&[("a", "sample", Some((b"input", b"answer")))]);
    history(&f);
    f.write(
        "problems/p/stress/failures/f-0123456789abcdef0123456789abcdef-0-0/input",
        b"saved",
    );
    let path = export(&f);
    let original = fs::read(path.join("problem").join("problem.toml")).unwrap();
    let original = String::from_utf8(original).unwrap();
    let mut c = command(&f, &path);
    c.args(["--into", "b"]);
    let (_, value) = output(c, 0);
    let actual = fs::read_to_string(f.path("problems/b/problem.toml")).unwrap();
    assert_eq!(
        actual,
        original
            .replace("id = 'atcoder:abc400_a'", "id = \"local:b\"")
            .replace("[config]", "origin = \"atcoder:abc400_a\"\r\n[config]")
    );
    assert_eq!(value["restored"][0]["origin"], "atcoder:abc400_a");
    assert!(
        value["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "fetch_history_not_restored")
    );
    assert!(!f.path(".cpforge/fetch/b").exists());
    assert_eq!(
        fs::read(f.path("problems/b/tests.toml")).unwrap(),
        fs::read(path.join("problem").join("tests.toml")).unwrap()
    );
    assert_eq!(
        fs::read(f.path("problems/b/stress/failures/f-0123456789abcdef0123456789abcdef-0-0/input"))
            .unwrap(),
        b"saved"
    );
    let mut c = f.command(&["archive", "b", "--apply", "--cleanup", "keep", "--json"]);
    c.arg("--to").arg(&f.archive.0);
    let (_, value) = output(c, 0);
    let own = value["problems"][0]["snapshot"]["path"]
        .as_str()
        .unwrap()
        .split('/')
        .fold(f.archive.0.clone(), |p, c| p.join(c));
    let mut c = command(&f, &own);
    c.args(["--into", "c"]);
    let (_, value) = output(c, 0);
    assert_eq!(value["restored"][0]["origin"], "atcoder:abc400_a");
    let mut c = command(&f, &path);
    c.args(["--into", "b"]);
    f.unchanged(c, 0);
}

#[test]
fn corrupt_bytes_size_and_hashed_invalid_metadata_never_publish() {
    for mutation in ["flip", "truncate", "identity", "schema", "toml", "catalog"] {
        let f = Fixture::new();
        f.write("problems/p/tests.toml", "schema=1\n");
        let path = export(&f);
        remove_active(&f);
        match mutation {
            "flip" => fs::write(path.join("problem").join("main.cpp"), b"int MAIN() {}\n").unwrap(),
            "truncate" => fs::write(path.join("problem").join("main.cpp"), b"x").unwrap(),
            "identity" => update_payload(
                &path,
                "problem.toml",
                b"schema=1\n[problem]\nid='local:b'\n",
            ),
            "schema" => update_payload(
                &path,
                "problem.toml",
                b"schema=99\n[problem]\nid='local:p'\n",
            ),
            "toml" => update_payload(&path, "problem.toml", b"[problem"),
            _ => update_payload(&path, "tests.toml", b"[[test]"),
        }
        let before = snapshot(&f.workspace.0);
        let (_, value) = output(command(&f, &path), 8);
        assert_eq!(snapshot(&f.workspace.0), before);
        assert!(value["error"]["message"].as_str().unwrap().contains(
            if ["flip", "truncate"].contains(&mutation) {
                "snapshot_corrupt"
            } else {
                "payload_invalid"
            }
        ));
        assert!(!f.path("problems/p").exists());
        empty_transactions(&f);
    }
}

#[test]
fn identity_and_history_conflicts_write_nothing() {
    for conflict in ["same", "other", "file", "history"] {
        let f = Fixture::new();
        let path = export(&f);
        if conflict == "same" {
            f.write("problems/p/main.cpp", b"edited");
        } else {
            remove_active(&f);
            match conflict {
                "other" => f.write(
                    "problems/p/problem.toml",
                    b"schema=1\n[problem]\nid='local:b'\n",
                ),
                "file" => f.write("problems/p", b"not a directory"),
                _ => f.write(".cpforge/fetch/p/journal.toml", b"unexpected"),
            }
        }
        f.unchanged(command(&f, &path), 8);
    }
    #[cfg(target_os = "linux")]
    {
        let f = Fixture::new();
        let path = export(&f);
        remove_active(&f);
        f.write("problems/P/problem.toml", BASE);
        f.unchanged(command(&f, &path), 8);
    }
}

#[test]
fn history_reruns_ignore_status_but_refuse_missing_edited_or_foreign_records() {
    let f = Fixture::with_identity("atcoder-abc400_a", "atcoder:abc400_a");
    history(&f);
    let path = export(&f);
    remove_active(&f);
    let (_, value) = output(command(&f, &path), 0);
    assert_eq!(value["restored"][0]["history"], "restored");
    let record = f.path(&format!(".cpforge/fetch/p/txn-{TXN}.toml"));
    let bytes = fs::read(&record).unwrap();
    f.write(".cpforge/fetch/p/status.toml", b"malformed TOML [");
    f.unchanged(command(&f, &path), 0);
    let later = "20261123101500124-0123456789abcdef";
    let later_path = f.path(&format!(".cpforge/fetch/p/txn-{later}.toml"));
    fs::write(
        &later_path,
        String::from_utf8(bytes.clone())
            .unwrap()
            .replace(TXN, later),
    )
    .unwrap();
    f.unchanged(command(&f, &path), 0);
    for mutation in ["missing", "edited", "foreign", "journal"] {
        match mutation {
            "missing" => fs::remove_file(&record).unwrap(),
            "edited" => fs::write(&record, b"edited").unwrap(),
            "foreign" => fs::write(
                &later_path,
                String::from_utf8(bytes.clone())
                    .unwrap()
                    .replace(TXN, later)
                    .replace(f.identity, "atcoder:abc400_b"),
            )
            .unwrap(),
            _ => f.write(".cpforge/fetch/p/journal.toml", b"schema=1\n"),
        }
        let out = f.unchanged(command(&f, &path), 8);
        assert!(String::from_utf8_lossy(&out.stdout).contains("fetch_records_present"));
        fs::write(&record, &bytes).unwrap();
        fs::write(
            &later_path,
            String::from_utf8(bytes.clone())
                .unwrap()
                .replace(TXN, later),
        )
        .unwrap();
    }
}

#[test]
fn lookup_handles_ambiguity_narrowing_and_marker_free_paths() {
    let f = Fixture::new();
    let path = export(&f);
    remove_active(&f);
    let sid = path.file_name().unwrap().to_str().unwrap();
    let second = Directory::new();
    fs::create_dir(second.path(".cpforge-archive")).unwrap();
    fs::write(second.path(".cpforge-archive/root.toml"), "schema=1\n").unwrap();
    let duplicate = second.path(sid);
    fs::create_dir(&duplicate).unwrap();
    f.write(
        "cpforge.toml",
        format!(
            "schema=1\n[archive]\nroots=[{},{}]\n",
            serde_json::to_string(f.archive.0.to_str().unwrap()).unwrap(),
            serde_json::to_string(second.0.to_str().unwrap()).unwrap()
        ),
    );
    let out = f.unchanged(command(&f, Path::new(sid)), 8);
    let error = String::from_utf8_lossy(&out.stdout);
    assert!(error.contains("snapshot_ambiguous"));
    // The full error names both roots in human diagnostics (JSON text is bounded).
    let mut c = f.command(&["restore", sid]);
    let out = c.output().unwrap();
    let message = String::from_utf8_lossy(&out.stderr);
    assert!(
        message.contains(f.archive.0.to_str().unwrap())
            && message.contains(second.0.to_str().unwrap())
    );
    let mut c = command(&f, Path::new(sid));
    c.arg("--root").arg(&f.archive.0);
    output(c, 0);
    remove_active(&f);
    fs::remove_dir_all(&duplicate).unwrap();
    output(command(&f, Path::new(sid)), 0);
    f.unchanged(
        command(&f, Path::new("p-20261123T101500123Z-0000000000000000")),
        8,
    );
    f.unchanged(command(&f, Path::new("wrong-name")), 8);
    remove_active(&f);
    fs::remove_dir_all(f.archive.path(".cpforge-archive")).unwrap();
    f.write("user.toml", b"invalid [");
    output(command(&f, &path), 0); // Direct paths load no configuration.
}

#[test]
fn extras_externals_and_submission_omission_are_reported_as_data() {
    let f = Fixture::new();
    f.write("cpforge.toml", "schema=1\n[archive]\nkeep=['submit']\n");
    f.write(".cpforge/submit/p/v1/payload", b"one");
    f.write(".cpforge/submit/p/v2/payload", b"two");
    let path = export(&f);
    remove_active(&f);
    let submit_before = snapshot(&f.path(".cpforge/submit"));
    fs::write(path.join("extra"), b"not retained").unwrap();
    let external = |kind: &str, text: &str| serde_json::json!({"kind":kind,"key":"templates.cpp","value":serde_json::from_slice::<Value>(&cpforge::report::wire::encode_native_summary(std::ffi::OsStr::new(text),512)).unwrap()});
    edit_manifest(&path, |value| {
        value["externals"] = serde_json::json!([
            external("template", &"x".repeat(2000)),
            external("program", "missing-compiler"),
            external("template", f.path("missing-template").to_str().unwrap())
        ])
    });
    let (_, value) = output(command(&f, &path), 0);
    for finding in ["submit_not_restored", "extra_file"] {
        assert!(
            value["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == finding)
        );
    }
    assert_eq!(value["externals"][0]["exists"], Value::Null);
    assert_eq!(value["externals"][1]["exists"], Value::Null);
    assert_eq!(value["externals"][2]["exists"], false);
    assert_eq!(snapshot(&f.path(".cpforge/submit")), submit_before);
    assert!(!f.path("problems/p/extra").exists());
    // Restore again with no active submission destination: retained snapshot
    // versions remain data and must never be recreated.
    remove_active(&f);
    fs::remove_dir_all(f.path(".cpforge/submit/p")).unwrap();
    let (_, value) = output(command(&f, &path), 0);
    assert_eq!(
        snapshot(&f.path("problems/p")),
        snapshot(&path.join("problem"))
    );
    assert!(!f.path(".cpforge/submit/p").exists());
    assert!(
        value["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "submit_not_restored")
    );
    let mut c = f.command(&["restore"]);
    c.arg(&path);
    let out = c.output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("submit not restored"));
    assert!(!f.path(".cpforge/submit/p").exists());
}

#[test]
fn contest_into_is_usage_before_lock_and_members_require_partial() {
    let f = Fixture::new();
    let path = export(&f);
    remove_active(&f);
    edit_manifest(&path, |v| {
        v["contests"] = serde_json::json!([{"dir":"c","identity":null,"label":"A"}])
    });
    f.unchanged(command(&f, &path), 8);
    let mut c = command(&f, &path);
    c.arg("--partial");
    output(c, 0);
    let workspace = Directory::new();
    fs::write(workspace.path("cpforge.toml"), "schema=1\n").unwrap();
    let contest = f.archive.path("c-20261123T101500123Z-0123456789abcdef");
    fs::create_dir(&contest).unwrap();
    let mut c = command(&f, &contest);
    c.current_dir(&workspace.0).args(["--into", "x"]);
    let out = c.output().unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(!workspace.path(".cpforge/lock").exists());
}

#[cfg(unix)]
#[test]
fn payload_links_fifos_and_extra_links_are_never_read() {
    use std::os::unix::fs::symlink;
    for kind in ["link", "fifo", "extra"] {
        let f = Fixture::new();
        let path = export(&f);
        remove_active(&f);
        let target = path.join("problem").join("main.cpp");
        if kind == "extra" {
            symlink("missing", path.join("extra-link")).unwrap();
        } else {
            fs::remove_file(&target).unwrap();
            if kind == "link" {
                symlink(f.path("user.toml"), &target).unwrap();
            } else {
                use std::os::unix::ffi::OsStrExt;
                let name = std::ffi::CString::new(target.as_os_str().as_bytes()).unwrap();
                // SAFETY: name is terminated and the path is fixture-owned.
                assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            }
        }
        output(command(&f, &path), if kind == "extra" { 0 } else { 8 });
        if kind != "extra" {
            assert!(!f.path("problems/p").exists());
        }
    }
}

#[cfg(windows)]
#[test]
fn payload_junction_is_refused() {
    let f = Fixture::new();
    f.write("problems/p/sub/data", b"payload");
    let path = export(&f);
    remove_active(&f);
    let target = path.join("problem").join("sub");
    fs::remove_dir_all(&target).unwrap();
    let out = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&target)
        .arg(&f.workspace.0)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    output(command(&f, &path), 8);
    fs::remove_dir(target).unwrap();
}

#[cfg(feature = "storage-test-hooks")]
mod hooks {
    use super::super::cleanup::at_command;
    use super::super::recovery::{abort, execute, rule_r};
    use super::*;

    #[test]
    fn layout_refuses_a_live_unfinished_restore_journal() {
        for (from, to) in [("flat", "site"), ("site", "flat")] {
            let f = Fixture::with_layout("p", "local:p", from);
            let path = export(&f);
            remove_active(&f);
            abort(command(&f, &path), "restore.journal");
            let transactions = super::super::retirement::transactions(&f);
            assert_eq!(transactions.len(), 1);
            let cpforge::storage::job::ProbeOutcome::Acquired(lease) =
                cpforge::storage::job::probe(&transactions[0])
            else {
                panic!("free restore lease");
            };
            for args in [vec!["layout", to], vec!["layout", to, "--apply"]] {
                let out = execute(f.command(&args));
                assert_eq!(out.status.code(), Some(8), "{out:?}");
                assert!(
                    String::from_utf8_lossy(&out.stderr).contains("archive_incomplete"),
                    "{out:?}"
                );
            }
            assert!(!f.path("problems/p").exists());
            assert!(transactions[0].join("journal.toml").is_file());
            drop(lease);
            rule_r(&f);
            empty_transactions(&f);
        }
    }

    #[test]
    fn every_restore_kill_point_recovers_through_an_unrelated_locked_command() {
        for layout in ["flat", "site"] {
            for point in [
                "restore.journal",
                "restore.staged",
                "restore.published",
                "restore.fetch_published",
                "restore.finished",
            ] {
                let f = Fixture::with_layout("p", "local:p", layout);
                history(&f);
                let path = export(&f);
                remove_active(&f);
                let payload = snapshot(&path.join("problem"));
                let fetch = snapshot(&path.join("fetch"));
                abort(command(&f, &path), point);
                rule_r(&f);
                let published = !["restore.journal", "restore.staged"].contains(&point);
                assert_eq!(f.path("problems/p").exists(), published);
                if published {
                    assert_eq!(snapshot(&f.path("problems/p")), payload);
                    assert_eq!(snapshot(&f.path(".cpforge/fetch/p")), fetch);
                }
                empty_transactions(&f);
                output(command(&f, &path), 0);
            }
        }
    }

    #[test]
    fn published_restore_recovery_ignores_a_broken_layout_record() {
        for layout in ["flat", "site"] {
            let f = Fixture::with_layout("p", "local:p", layout);
            history(&f);
            let path = export(&f);
            remove_active(&f);
            let fetch = snapshot(&path.join("fetch"));
            let target = f.path("problems/p");
            abort(command(&f, &path), "restore.published");
            f.write(".cpforge/layout.toml", "[broken\n");
            let out = execute(f.command(&["init"]));
            assert!(out.status.success(), "{out:?}");
            assert!(
                !String::from_utf8_lossy(&out.stderr).contains("recovery incomplete"),
                "{out:?}"
            );
            assert!(target.join("problem.toml").exists());
            assert_eq!(snapshot(&f.path(".cpforge/fetch/p")), fetch);
            empty_transactions(&f);
        }
    }

    #[test]
    fn history_failure_reruns_without_rewriting_the_problem_and_conflict_recovery_keeps_user_bytes()
    {
        let f = Fixture::new();
        history(&f);
        let path = export(&f);
        remove_active(&f);
        let mut c = command(&f, &path);
        c.env("CPF_STORAGE_RESTORE_FAULT", "history");
        let (_, value) = output(c, 9);
        assert_eq!(value["restored"][0]["history"], "pending");
        let before = snapshot(&f.path("problems/p"));
        output(command(&f, &path), 0);
        assert_eq!(snapshot(&f.path("problems/p")), before);
        f.unchanged(command(&f, &path), 0);
        remove_active(&f);
        abort(command(&f, &path), "restore.published");
        f.write(".cpforge/fetch/p/status.toml", b"hand-created");
        let before = snapshot(&f.path(".cpforge/fetch/p"));
        let c = f.command(&["tag", "q", "recovery"]);
        f.write(
            "problems/q/problem.toml",
            "schema=1\n[problem]\nid='local:q'\n",
        );
        let out = execute(c);
        assert_eq!(out.status.code(), Some(0));
        assert!(String::from_utf8_lossy(&out.stderr).contains("history_conflict"));
        assert_eq!(snapshot(&f.path(".cpforge/fetch/p")), before);
        empty_transactions(&f);
    }

    #[test]
    fn destination_races_never_clobber_and_staging_is_removed() {
        let f = Fixture::new();
        let path = export(&f);
        remove_active(&f);
        let (out, _) = at_command(command(&f, &path), "restore.before_publish", || {
            f.write("problems/p/independent", b"creator");
        });
        assert_eq!(out.status.code(), Some(8));
        assert_eq!(
            fs::read(f.path("problems/p/independent")).unwrap(),
            b"creator"
        );
        assert!(!f.path("problems/p/problem.toml").exists());
        empty_transactions(&f);
    }

    #[cfg(unix)]
    #[test]
    fn swapped_problem_parent_is_refused_at_the_final_check() {
        let f = Fixture::new();
        let path = export(&f);
        remove_active(&f);
        let outside = Directory::new();
        let (out, _) = at_command(command(&f, &path), "restore.before_publish", || {
            fs::remove_dir(f.path("problems")).unwrap();
            std::os::unix::fs::symlink(&outside.0, f.path("problems")).unwrap();
        });
        assert_eq!(out.status.code(), Some(8));
        assert!(fs::read_dir(&outside.0).unwrap().next().is_none());
        empty_transactions(&f);
        fs::remove_file(f.path("problems")).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn swapped_problem_parent_junction_is_refused() {
        let f = Fixture::new();
        let path = export(&f);
        remove_active(&f);
        let outside = Directory::new();
        let (out, _) = at_command(command(&f, &path), "restore.before_publish", || {
            fs::remove_dir(f.path("problems")).unwrap();
            let result = Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(f.path("problems"))
                .arg(&outside.0)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
        });
        assert_eq!(out.status.code(), Some(8));
        assert!(fs::read_dir(&outside.0).unwrap().next().is_none());
        empty_transactions(&f);
        fs::remove_dir(f.path("problems")).unwrap();
    }

    #[test]
    fn recovery_preserves_a_replaced_problem() {
        let f = Fixture::new();
        history(&f);
        let path = export(&f);
        remove_active(&f);
        abort(command(&f, &path), "restore.published");
        fs::rename(f.path("problems/p"), f.path("problems/original")).unwrap();
        f.write(
            "problems/p/problem.toml",
            b"schema=1\n[problem]\nid='local:p'\n",
        );
        f.write("problems/p/other", b"replacement");
        let before = snapshot(&f.path("problems/p"));
        rule_r(&f);
        assert_eq!(snapshot(&f.path("problems/p")), before);
        assert!(!f.path(".cpforge/fetch/p").exists());
        empty_transactions(&f);
    }

    #[test]
    fn writer_boundaries_restore_exact_payloads() {
        let baseline = Fixture::new();
        let path = export(&baseline);
        let value = read_manifest(&path);
        let entries = value["entries"].as_array().unwrap();
        let total: u64 = entries
            .iter()
            .map(|e| e["size"].as_str().unwrap().parse::<u64>().unwrap())
            .sum();
        let largest = entries
            .iter()
            .map(|e| e["size"].as_str().unwrap().parse::<u64>().unwrap())
            .max()
            .unwrap();
        for (name, bound) in [
            ("CPF_STORAGE_ARCHIVE_ENTRIES", entries.len() as u64),
            ("CPF_STORAGE_ARCHIVE_FILE_BYTES", largest),
            ("CPF_STORAGE_ARCHIVE_TOTAL_BYTES", total),
        ] {
            let f = Fixture::new();
            let mut c = f.command(&["archive", "p", "--apply", "--cleanup", "keep", "--json"]);
            c.arg("--to").arg(&f.archive.0).env(name, bound.to_string());
            let (_, value) = output(c, 0);
            let path = value["problems"][0]["snapshot"]["path"]
                .as_str()
                .unwrap()
                .split('/')
                .fold(f.archive.0.clone(), |p, c| p.join(c));
            remove_active(&f);
            output(command(&f, &path), 0);
            assert_eq!(
                snapshot(&f.path("problems/p")),
                snapshot(&path.join("problem"))
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn executable_bits_are_restored_and_read_only_problem_parent_refuses_publication() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    fs::set_permissions(
        f.path("problems/p/main.cpp"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let path = export(&f);
    remove_active(&f);
    output(command(&f, &path), 0);
    assert_ne!(
        fs::metadata(f.path("problems/p/main.cpp"))
            .unwrap()
            .permissions()
            .mode()
            & 0o100,
        0
    );
    assert_eq!(
        fs::metadata(f.path("problems/p/problem.toml"))
            .unwrap()
            .permissions()
            .mode()
            & 0o100,
        0
    );
    remove_active(&f);
    // SAFETY: geteuid only reads the effective uid; root bypasses permission bits.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let parent = f.path("problems");
    let original = fs::metadata(&parent).unwrap().permissions();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o555)).unwrap();
    let out = command(&f, &path).output().unwrap();
    fs::set_permissions(parent, original).unwrap();
    assert_eq!(out.status.code(), Some(8), "{out:?}");
    assert!(!f.path("problems/p").exists());
    empty_transactions(&f);
}

#[cfg(windows)]
#[test]
fn read_only_problem_parent_acl_refuses_publication() {
    let f = Fixture::new();
    let path = export(&f);
    remove_active(&f);
    let parent = f.path("problems");
    let deny = Command::new("icacls")
        .arg(&parent)
        .args(["/deny", "*S-1-1-0:(AD)"])
        .output()
        .unwrap();
    assert!(deny.status.success(), "{deny:?}");
    let out = command(&f, &path).output().unwrap();
    let reset = Command::new("icacls")
        .arg(&parent)
        .args(["/remove:d", "*S-1-1-0"])
        .output()
        .unwrap();
    assert!(reset.status.success(), "{reset:?}");
    assert_eq!(out.status.code(), Some(8), "{out:?}");
    assert!(!f.path("problems/p").exists());
    empty_transactions(&f);
}

#[test]
fn restore_never_runs_enabled_switch_hooks() {
    let f = Fixture::new();
    let path = export(&f);
    remove_active(&f);
    trusted_hooks(&f);
    let sequence = fs::read(f.path(".cpforge/job-seq")).ok();
    let mut command = f.trusted_command(&["restore"]);
    command
        .arg(&path)
        .arg("--json")
        .env("CPF_STORAGE_SPAWN_COUNTER", f.path("spawn-count"));
    let (_, report) = output(command, 0);
    assert_eq!(report["document"], "restore");
    assert_no_jobs_or_hooks(&f, sequence);
}

#[test]
fn maximum_entry_count_and_manifest_byte_cap_restore() {
    let f = Fixture::new();
    // The two existing files plus these empty files meet the real entry bound.
    for index in 0..9_998 {
        f.write(&format!("problems/p/f{index:05}"), b"");
    }
    let path = export(&f);
    assert_eq!(
        read_manifest(&path)["entries"].as_array().unwrap().len(),
        10_000
    );
    remove_active(&f);
    output(command(&f, &path), 0);
    assert_eq!(
        snapshot(&f.path("problems/p")),
        snapshot(&path.join("problem"))
    );

    // Unknown members are accepted by the reader, including at exactly C.
    let manifest = path.join("manifest.json");
    let mut bytes = fs::read(&manifest).unwrap();
    assert_eq!(bytes.pop(), Some(b'}'));
    bytes.extend_from_slice(b",\"extension\":\"");
    bytes.resize(cpforge::archive::manifest::BYTE_LIMIT - 2, b'x');
    bytes.extend_from_slice(b"\"}");
    fs::write(&manifest, &bytes).unwrap();
    f.unchanged(command(&f, &path), 0);
    bytes.push(b' ');
    fs::write(&manifest, bytes).unwrap();
    let out = f.unchanged(command(&f, &path), 8);
    assert!(String::from_utf8_lossy(&out.stdout).contains("manifest_too_large"));
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn bad_archive_journals_block_restore_until_close() {
    for kind in ["malformed", "unknown", "newer"] {
        let f = Fixture::new();
        let path = export(&f);
        remove_active(&f);
        f.write(
            "problems/q/problem.toml",
            BASE.replace("local:p", "local:q"),
        );
        let mut retire = f.command(&["archive", "q", "--apply", "--cleanup", "quarantine"]);
        retire.arg("--to").arg(&f.archive.0);
        super::recovery::abort(retire, "archive.retired");
        let txn = super::retirement::transactions(&f).remove(0);
        let mut doc = super::retirement::journal(&txn);
        match kind {
            "unknown" => doc["surprise"] = toml_edit::value(true),
            "newer" => doc["schema"] = toml_edit::value(99),
            _ => {}
        }
        let bytes = if kind == "malformed" {
            "bad [".to_owned()
        } else {
            doc.to_string()
        };
        fs::write(txn.join("journal.toml"), &bytes).unwrap();
        let before = snapshot(&txn);
        let (_, value) = output(command(&f, &path), 8);
        assert!(
            value["error"]["message"]
                .as_str()
                .unwrap()
                .contains("archive_incomplete")
        );
        assert!(!f.path("problems/p").exists());
        assert_eq!(snapshot(&txn), before);
        let name = txn.file_name().unwrap().to_str().unwrap();
        let out = super::recovery::execute(f.command(&["archive", "--close", name, "--apply"]));
        assert_eq!(
            out.status.code(),
            Some(if kind == "newer" { 8 } else { 0 }),
            "{out:?}"
        );
        if kind == "newer" {
            assert_eq!(snapshot(&txn), before);
            assert_eq!(
                fs::read(txn.join("journal.toml")).unwrap(),
                bytes.as_bytes()
            );
            output(command(&f, &path), 8);
            assert!(!f.path("problems/p").exists());
        } else {
            assert!(!txn.exists());
            output(command(&f, &path), 0);
            assert_eq!(
                fs::read(f.path("problems/p/main.cpp")).unwrap(),
                b"int main() {}\n"
            );
        }
    }
}

#[test]
fn restore_refuses_shared_problem_keys_in_both_directions_and_layouts() {
    let key = "atcoder-abc086_a";
    for layout in ["flat", "site"] {
        for (restored, other) in [
            ("atcoder:abc086_a", "local:atcoder-abc086_a"),
            ("local:atcoder-abc086_a", "atcoder:abc086_a"),
        ] {
            // Export in flat layout so the source can also contain a local
            // remote-shaped key, then restore into either destination layout.
            let f = Fixture::with_identity(key, restored);
            let archived = export(&f);
            remove_active(&f);
            f.write(
                ".cpforge/layout.toml",
                format!("schema=1\nlayout='{layout}'\n"),
            );
            let directory = if layout == "flat" {
                f.workspace.0.join("problems").join(key)
            } else if other.starts_with("local:") {
                f.workspace.0.join("problems").join("local").join(key)
            } else {
                f.workspace
                    .0
                    .join("problems")
                    .join("atcoder")
                    .join("abc086_a")
            };
            fs::create_dir_all(&directory).unwrap();
            fs::write(
                directory.join("problem.toml"),
                format!("schema=1\n[problem]\nid='{other}'\n"),
            )
            .unwrap();
            let out = f.unchanged(command(&f, &archived), 8);
            let value: Value = serde_json::from_slice(&out.stdout).unwrap();
            let message = value["error"]["message"].as_str().unwrap();
            assert!(message.contains(restored), "{message}");
            assert!(message.contains(other), "{message}");
            empty_transactions(&f);
        }
    }
}

#[test]
fn restore_local_name_limits_apply_to_into_as_and_original_names() {
    for (layout, limit) in [("site", 60), ("flat", 64)] {
        for option in ["--into", "--as"] {
            let f = Fixture::new();
            let archived = export(&f);
            f.write(
                ".cpforge/layout.toml",
                format!("schema=1\nlayout='{layout}'\n"),
            );
            let accepted = "x".repeat(limit);
            let mut c = command(&f, &archived);
            c.args([option, &accepted]);
            output(c, 0);
            assert!(
                f.path(&format!("problems/{accepted}/problem.toml"))
                    .is_file()
            );
            let refused = "y".repeat(limit + 1);
            let mut c = command(&f, &archived);
            c.args([option, &refused]);
            let out = f.unchanged(c, 8);
            if layout == "site" {
                assert!(
                    String::from_utf8_lossy(&out.stdout).contains("60 bytes"),
                    "{out:?}"
                );
            }
        }
    }
    let name = "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx";
    assert_eq!(name.len(), 61);
    let f = Fixture::with_identity(
        name,
        "local:xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
    );
    let archived = export(&f);
    remove_active(&f);
    f.write(".cpforge/layout.toml", "schema=1\nlayout='site'\n");
    let out = f.unchanged(command(&f, &archived), 8);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("60 bytes"),
        "{out:?}"
    );
}

#[cfg(unix)]
#[test]
fn submission_link_is_managed_during_archive_retirement_and_restore() {
    for layout in ["flat", "site"] {
        let f = Fixture::with_layout("p", "local:p", layout);
        f.write("cpforge.toml", "schema=1\n[submit]\nlink=true\n");
        let out = f
            .command(&["--problem", "p", "submit-prep"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(
            fs::read_link(f.path("problems/p/submit.cpp"))
                .unwrap()
                .is_relative()
        );
        let mut archive = f.command(&["archive", "p", "--apply", "--cleanup", "delete", "--json"]);
        archive.arg("--to").arg(&f.archive.0);
        let (_, value) = output(archive, 0);
        let path = value["problems"][0]["snapshot"]["path"]
            .as_str()
            .unwrap()
            .split('/')
            .fold(f.archive.0.clone(), |path, component| path.join(component));
        assert!(!f.path("problems/p").exists());
        assert!(!path.join("problem/submit.cpp").exists());
        assert!(
            !read_manifest(&path)["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["tree"] == "problem" && entry["path"] == "submit.cpp")
        );
        output(command(&f, &path), 0);
        assert!(f.path("problems/p/main.cpp").exists());
        assert!(fs::symlink_metadata(f.path("problems/p/submit.cpp")).is_err());
    }
}
