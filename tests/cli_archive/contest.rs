//! Contest snapshot and rerun coverage through the real CLI on every host.
use super::*;
use publication::output;

#[path = "contest/retirement.rs"]
mod retirement;

const ORDER: [&str; 4] = ["d", "b", "p", "a"];

fn fixture() -> Fixture {
    fixture_layout("flat")
}
fn fixture_layout(layout: &str) -> Fixture {
    let f = Fixture::with_layout("p", "local:p", layout);
    let mut contest = String::from("schema=1\ntags=['practice']\n# keep this comment\n");
    for (index, dir) in ORDER.iter().enumerate() {
        f.write(
            &format!("problems/{dir}/problem.toml"),
            BASE.replace("local:p", &format!("local:{dir}")),
        );
        f.write(
            &format!("problems/{dir}/main.cpp"),
            format!("source {dir}\n"),
        );
        contest.push_str(&format!(
            "[[problem]]\nid='local:{dir}'\nlabel='L{index}'\nfuture={{limit=3}}\n"
        ));
    }
    f.write("contests/c/contest.toml", contest);
    f.write("contests/c/notes.md", b"contest notes\n");
    f
}
fn command(f: &Fixture, apply: bool) -> Command {
    let mut c = f.command(&["archive", "contest:c", "--cleanup", "keep", "--json"]);
    c.arg("--to").arg(&f.archive.0);
    if apply {
        c.arg("--apply");
    }
    c
}
fn path(root: &Path, relative: &str) -> PathBuf {
    relative.split('/').fold(root.to_owned(), |p, c| p.join(c))
}
fn contests(f: &Fixture) -> Vec<PathBuf> {
    let parent = f.archive.0.join("local").join("contests").join("c");
    let mut paths: Vec<_> = fs::read_dir(parent)
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().path())
        .collect();
    paths.sort();
    paths
}
fn listing(f: &Fixture) -> Value {
    let mut c = f.command(&["ls", "--archived", "--contests", "--json"]);
    c.arg("--root").arg(&f.archive.0);
    output(c, 0).1
}
fn verified(f: &Fixture, contest: &Path) -> Value {
    let sid = contest.file_name().unwrap().to_str().unwrap();
    let manifest = cpforge::archive::manifest::decode(
        fs::File::open(contest.join("manifest.json")).unwrap(),
        sid,
    )
    .unwrap();
    assert_eq!(manifest["document"], "archive_contest_manifest");
    assert_eq!(
        manifest["summary_sha256"],
        sha(&fs::read(contest.join("summary.json")).unwrap())
    );
    let summary: Value =
        serde_json::from_slice(&fs::read(contest.join("summary.json")).unwrap()).unwrap();
    assert_eq!(summary["complete"], false);
    assert_eq!(summary["members"], 4);
    for (index, member) in manifest["members"].as_array().unwrap().iter().enumerate() {
        assert_eq!(member["dir"], ORDER[index]);
        assert_eq!(member["label"], format!("L{index}"));
        let member_path = path(&f.archive.0, member["path"].as_str().unwrap());
        let raw = fs::read(member_path.join("manifest.json")).unwrap();
        assert_eq!(member["manifest_sha256"], sha(&raw));
        let decoded = cpforge::archive::manifest::decode(
            raw.as_slice(),
            member["snapshot"].as_str().unwrap(),
        )
        .unwrap();
        assert_eq!(decoded["identity"], member["identity"]);
        for entry in decoded["entries"]
            .as_array()
            .unwrap()
            .iter()
            .chain(manifest["entries"].as_array().unwrap())
        {
            if entry["kind"] == "dir" {
                continue;
            }
            let base = if entry["tree"] == "contest" {
                contest
            } else {
                &member_path
            };
            let file = path(
                &base.join(entry["tree"].as_str().unwrap()),
                entry["path"].as_str().unwrap(),
            );
            assert_eq!(entry["sha256"], sha(&fs::read(file).unwrap()));
        }
        let marker: Value = serde_json::from_slice(
            &fs::read(
                contest
                    .join("members")
                    .join(format!("{}.json", ORDER[index])),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(marker["source_object"], decoded["source_object"]);
        assert_eq!(marker["snapshot"], decoded["snapshot"]);
    }
    manifest
}

#[test]
fn human_apply_hint_replays_the_contest_plan_with_its_overrides() {
    let f = fixture();
    let mut cmd = f.command(&[
        "archive",
        "contest:c",
        "--cleanup",
        "keep",
        "--on-existing",
        "new",
    ]);
    cmd.arg("--to").arg(&f.archive.0);
    let out = f.unchanged(cmd, 0);
    let text = String::from_utf8(out.stdout).unwrap();
    let hint = text
        .lines()
        .find_map(|line| line.strip_prefix("Apply with: cpf "))
        .unwrap();
    assert_eq!(text.matches("Apply with:").count(), 1, "{text}");
    assert!(hint.contains(" archive contest:c "), "{text}");
    assert!(
        hint.contains("--cleanup keep --on-existing new --apply --plan "),
        "{text}"
    );
    // Fixture paths contain no whitespace or quotes, but Windows backslashes
    // cause the hint to quote the whole argument. Remove those shell quotes
    // before passing arguments directly to Command (which never invokes a shell).
    let args = hint
        .split_whitespace()
        .map(|word| {
            word.strip_prefix('\'')
                .and_then(|word| word.strip_suffix('\''))
                .unwrap_or(word)
        })
        .collect::<Vec<_>>();
    let applied = f.trusted_command(&args).output().unwrap();
    assert_eq!(applied.status.code(), Some(0), "{applied:?}");
    assert!(String::from_utf8_lossy(&applied.stdout).contains("Archived contest c"));
    assert!(f.path("contests/c/contest.toml").is_file());
    let snapshot = contests(&f).pop().unwrap();
    // Restore into empty destinations: a kept export has the original metadata,
    // while its archived payload includes archived_at and must not overwrite it.
    for dir in ORDER {
        fs::remove_dir_all(f.path(&format!("problems/{dir}"))).unwrap();
    }
    fs::remove_dir_all(f.path("contests/c")).unwrap();
    let restored = f
        .command(&["restore", snapshot.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(restored.status.code(), Some(0), "{restored:?}");
    assert!(
        String::from_utf8_lossy(&restored.stdout).contains("Restored contest c"),
        "{restored:?}"
    );
}

#[test]
fn contest_plan_is_read_only_and_binds_record_order_labels_and_contest_bytes() {
    let f = fixture();
    let before_root = snapshot(&f.archive.0);
    let out = f.unchanged(command(&f, false), 0);
    let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        plan["target"],
        serde_json::json!({"kind":"contest","identity":"local:c","dir":"c"})
    );
    assert_eq!(
        plan["problems"]
            .as_array()
            .unwrap()
            .iter()
            .take(4)
            .map(|v| v["dir"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ORDER
    );
    assert_eq!(snapshot(&f.archive.0), before_root);
    f.write("contests/c/notes.md", b"changed contest note");
    let next = output(command(&f, false), 0).1;
    assert_ne!(plan["plan"], next["plan"]);
    let mut c = command(&f, true);
    c.arg("--plan").arg(plan["plan"].as_str().unwrap());
    f.unchanged(c, 8);
    assert_eq!(snapshot(&f.archive.0), before_root);
}

#[test]
fn contest_export_commits_members_then_the_completion_marker_and_reuses_identical() {
    let f = fixture();
    let before = snapshot(&f.workspace.0);
    let result = output(command(&f, true), 0).1;
    assert_eq!(result["contest"]["complete"], true);
    assert_eq!(result["contest"]["retired"], false);
    let contest = contests(&f).remove(0);
    verified(&f, &contest);
    assert_eq!(listing(&f)["contests"][0]["snapshot"]["complete"], true);
    assert_eq!(snapshot(&f.workspace.0), before);
    let root_before = snapshot(&f.archive.0);
    let (_, error) = output(command(&f, true), 8);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("snapshot_exists")
    );
    let mut reuse = command(&f, true);
    reuse.args(["--on-existing", "reuse-identical"]);
    output(reuse, 0);
    assert_eq!(snapshot(&f.archive.0), root_before);
    f.write("problems/b/main.cpp", b"different");
    let mut reuse = command(&f, true);
    reuse.args(["--on-existing", "reuse-identical"]);
    output(reuse, 8);
    assert_eq!(snapshot(&f.archive.0), root_before);
}

#[test]
fn every_member_refusal_precedes_contest_publication_and_unavailable_labels_refuse() {
    for problem in ["b", "d", "a"] {
        let f = fixture();
        f.write(&format!("problems/{problem}/tests.toml"), "malformed");
        let root_before = snapshot(&f.archive.0);
        f.unchanged(command(&f, true), 8);
        assert_eq!(snapshot(&f.archive.0), root_before);
    }
    let f = fixture();
    f.write(
        "contests/c/contest.toml",
        "schema=1\n[[problem]]\nid='local:missing'\n",
    );
    f.unchanged(command(&f, true), 8);
    assert!(snapshot(&f.archive.0).is_empty());
    f.write(
        "contests/c/contest.toml",
        "schema=1\n[[problem]]\nid='local:p'\n",
    );
    f.write(
        "cpforge.toml",
        "schema=1\n[archive]\nlayout='{contest_id}/{label}'\n",
    );
    let (_, error) = output(command(&f, true), 7);
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("layout_value_missing: label")
    );
    assert!(snapshot(&f.archive.0).is_empty());
}

#[test]
fn contest_layout_values_are_frozen_in_every_member_manifest() {
    let f = fixture();
    f.write(
        "cpforge.toml",
        "schema=1\n[archive]\nlayout='{site}/{contest_id}/{label}/{problem_id}'\n",
    );
    output(command(&f, true), 0);
    let manifest = verified(&f, &contests(&f)[0]);
    for (index, member) in manifest["members"].as_array().unwrap().iter().enumerate() {
        assert!(
            member["path"]
                .as_str()
                .unwrap()
                .starts_with(&format!("local/c/L{index}/{}/", ORDER[index]))
        );
        let raw =
            fs::read(path(&f.archive.0, member["path"].as_str().unwrap()).join("manifest.json"))
                .unwrap();
        let manifest = cpforge::archive::manifest::decode(
            raw.as_slice(),
            member["snapshot"].as_str().unwrap(),
        )
        .unwrap();
        assert!(
            manifest["layout"]["values"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!({"name":"contest_id","value":"c"}))
        );
    }
}

#[test]
fn contest_member_bound_refuses_before_resolving_or_publishing_members() {
    let f = fixture();
    let mut record = String::from("schema=1\n");
    for index in 0..257 {
        record.push_str(&format!(
            "[[problem]]\nid='local:m{index}'\nlabel='L{index}'\n"
        ));
    }
    f.write("contests/c/contest.toml", record);
    let out = f.unchanged(command(&f, true), 8);
    assert!(String::from_utf8_lossy(&out.stdout).contains("contest_member_limit"));
    assert!(snapshot(&f.archive.0).is_empty());
}

fn restore_command(f: &Fixture, contest: &Path) -> Command {
    let mut c = f.command(&["restore", "--json"]);
    c.arg(contest).env_remove("CPF_STORAGE_RESTORE_FAULT");
    c
}
fn empty_destination() -> Fixture {
    let f = Fixture::new();
    fs::remove_dir_all(f.path("problems/p")).unwrap();
    f
}
fn exported_contest(f: &Fixture) -> PathBuf {
    output(command(f, true), 0);
    contests(f).remove(0)
}
fn saved_contest_record(contest: &Path, bytes: &[u8], incomplete: bool) {
    fs::write(contest.join("contest").join("contest.toml"), bytes).unwrap();
    let record = contest.join(if incomplete {
        "intent.json"
    } else {
        "manifest.json"
    });
    let mut value: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    let manifest = if incomplete {
        &mut value["manifest"]
    } else {
        &mut value
    };
    let entry = manifest["entries"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|e| e["path"] == "contest.toml")
        .unwrap();
    entry["size"] = bytes.len().to_string().into();
    entry["sha256"] = sha(bytes).into();
    fs::write(record, serde_json::to_vec(&value).unwrap()).unwrap();
}
fn assert_restored(f: &Fixture, archive: &Fixture, contest: &Path, count: usize) {
    for (index, dir) in ORDER.iter().enumerate() {
        let destination = f.path(&format!("problems/{dir}"));
        if index >= count {
            assert!(!destination.exists(), "{dir}");
            continue;
        }
        let marker: Value = serde_json::from_slice(
            &fs::read(contest.join("members").join(format!("{dir}.json"))).unwrap(),
        )
        .unwrap();
        let source = path(&archive.archive.0, marker["path"].as_str().unwrap()).join("problem");
        assert_eq!(snapshot(&destination), snapshot(&source));
    }
    assert_eq!(
        snapshot(&f.path("contests/c")),
        snapshot(&contest.join("contest"))
    );
    for name in ["archive", "staging"] {
        assert!(
            fs::read_dir(f.path(&format!(".cpforge/{name}")))
                .into_iter()
                .flatten()
                .next()
                .is_none()
        );
    }
}

#[test]
fn contest_restore_round_trip_rerun_and_snapshot_id_lookup() {
    for layout in ["flat", "site"] {
        let archive = fixture_layout(layout);
        let contest = exported_contest(&archive);
        let destination = Fixture::with_layout("p", "local:p", layout);
        fs::remove_dir_all(destination.path("problems/p")).unwrap();
        let before = snapshot(&archive.archive.0);
        let result = output(restore_command(&destination, &contest), 0).1;
        assert_eq!(result["snapshot"]["kind"], "contest");
        assert_eq!(result["snapshot"]["complete"], true);
        assert_eq!(result["contest"], "c");
        assert_eq!(result["restored"].as_array().unwrap().len(), 4);
        assert_restored(&destination, &archive, &contest, 4);
        destination.unchanged(restore_command(&destination, &contest), 0);
        assert_eq!(snapshot(&archive.archive.0), before);
        let other = Fixture::with_layout("p", "local:p", layout);
        fs::remove_dir_all(other.path("problems/p")).unwrap();
        let mut c = other.command(&[
            "restore",
            contest.file_name().unwrap().to_str().unwrap(),
            "--json",
        ]);
        c.arg("--root").arg(&archive.archive.0);
        output(c, 0);
        assert_restored(&other, &archive, &contest, 4);
    }
}

#[test]
fn contest_restore_preflights_every_destination_and_reports_all_conflicts() {
    let archive = fixture();
    let contest = exported_contest(&archive);
    for conflict in ["member", "history", "contest", "spelling", "file"] {
        let f = empty_destination();
        match conflict {
            "member" => {
                f.write("problems/a/main.cpp", b"foreign");
                f.write("problems/b/main.cpp", b"foreign");
            }
            // §7.3 permits status.toml with any bytes; an unexpected entry conflicts.
            "history" => f.write(".cpforge/fetch/a/foreign.txt", b"foreign"),
            "contest" => f.write("contests/c/contest.toml", b"foreign"),
            "spelling" => f.write("contests/C/contest.toml", b"foreign"),
            "file" => f.write("contests/c", b"foreign"),
            _ => unreachable!(),
        }
        let result = f.unchanged(restore_command(&f, &contest), 8);
        let value: Value = serde_json::from_slice(&result.stdout).unwrap();
        let message = value["error"]["message"].as_str().unwrap();
        if conflict == "member" {
            assert!(message.contains("identity_conflict: a:"), "{message}");
            assert!(message.contains("identity_conflict: b:"), "{message}");
        } else if conflict == "history" {
            assert!(message.contains("fetch_records_present:"), "{message}");
            assert!(message.contains("foreign.txt"), "{message}");
        }
        assert!(!f.path("problems/d").exists());
    }
}

#[test]
fn contest_payload_members_labels_identity_and_schema_are_validated_before_any_restore() {
    // Correct hashes cannot admit a payload whose metadata disagrees with its manifest.
    for replacement in [
        "schema=1\n[[problem]]\nid='local:other'\n",
        "schema=1\n[contest]\nid='atcoder:abc100'\n",
        "schema=99\n",
        "malformed",
    ] {
        let archive = fixture();
        let contest = exported_contest(&archive);
        saved_contest_record(&contest, replacement.as_bytes(), false);
        let f = empty_destination();
        let out = f.unchanged(restore_command(&f, &contest), 8);
        assert!(String::from_utf8_lossy(&out.stdout).contains("payload_invalid"));
    }
    let archive = fixture();
    let contest = exported_contest(&archive);
    let original = fs::read_to_string(contest.join("contest").join("contest.toml")).unwrap();
    saved_contest_record(
        &contest,
        original.replace("label='L3'", "label='other'").as_bytes(),
        false,
    );
    let f = empty_destination();
    let out = f.unchanged(restore_command(&f, &contest), 8);
    assert!(String::from_utf8_lossy(&out.stdout).contains("payload_invalid"));
}

#[test]
fn contest_restore_checks_every_member_manifest_hash_before_publishing() {
    let archive = fixture();
    let contest = exported_contest(&archive);
    let manifest = verified(&archive, &contest);
    let last = path(
        &archive.archive.0,
        manifest["members"][3]["path"].as_str().unwrap(),
    )
    .join("manifest.json");
    let mut bytes = fs::read(&last).unwrap();
    bytes.push(b'\n'); // Still a valid manifest, but no longer the recorded bytes.
    fs::write(last, bytes).unwrap();
    let f = empty_destination();
    let out = f.unchanged(restore_command(&f, &contest), 8);
    assert!(String::from_utf8_lossy(&out.stdout).contains("member manifest hash"));
}

#[cfg(feature = "storage-test-hooks")]
mod hooks {
    use super::super::recovery::{abort, execute, rule_r};
    use super::*;

    #[test]
    fn resumed_manifest_accepts_mixed_member_layout_lengths() {
        let f = fixture();
        // Keep two distinct, labelled members in the contest record.
        f.write(
            "contests/c/contest.toml",
            "schema=1\n[[problem]]\nid='local:d'\nlabel='L0'\n\
             [[problem]]\nid='local:b'\nlabel='L1'\n",
        );
        abort(command(&f, true), "archive.member_marked#1");
        let contest = contests(&f).remove(0);
        assert!(!contest.join("manifest.json").exists());
        let intent_bytes = fs::read(contest.join("intent.json")).unwrap();
        let intent: Value = serde_json::from_slice(&intent_bytes).unwrap();
        let first_marker = fs::read(contest.join("members").join("d.json")).unwrap();
        f.write(
            "cpforge.toml",
            "schema=1\n[archive]\nlayout='{site}/longer/{problem_id}'\n",
        );
        let result = output(command(&f, true), 0).1;
        // §3.7 binds layout into the plan; §5.6 matches the intent by membership.
        assert_ne!(result["plan"], intent["plan"]);
        assert_eq!(result["problems"][0]["reused"], true);
        assert_eq!(result["problems"][1]["reused"], false);
        assert_eq!(contests(&f), vec![contest.clone()]);
        assert_eq!(fs::read(contest.join("intent.json")).unwrap(), intent_bytes);
        assert_eq!(
            fs::read(contest.join("members").join("d.json")).unwrap(),
            first_marker
        );
        let sid = contest.file_name().unwrap().to_str().unwrap();
        let raw = fs::read(contest.join("manifest.json")).unwrap();
        assert!(raw.len() <= cpforge::archive::manifest::BYTE_LIMIT);
        let manifest = cpforge::archive::manifest::decode(raw.as_slice(), sid).unwrap();
        assert_eq!(manifest["members"].as_array().unwrap().len(), 2);
        for (index, prefix) in ["local/d/", "local/longer/b/"].into_iter().enumerate() {
            let member = &manifest["members"][index];
            let relative = member["path"].as_str().unwrap();
            assert!(relative.starts_with(prefix), "{relative}");
            let raw = fs::read(path(&f.archive.0, relative).join("manifest.json")).unwrap();
            assert_eq!(member["manifest_sha256"], sha(&raw));
            cpforge::archive::manifest::decode(
                raw.as_slice(),
                member["snapshot"].as_str().unwrap(),
            )
            .unwrap();
        }
        let completed = snapshot(&f.archive.0);
        let mut rerun = command(&f, true);
        rerun.args(["--on-existing", "reuse-identical"]);
        // Once complete, §5.7 requires equal config_sha256 for every member.
        // The first member's frozen config.json still contains the old layout.
        let (_, error) = output(rerun, 8);
        assert_eq!(error["error"]["message"], format!("snapshot_exists: {sid}"));
        assert_eq!(snapshot(&f.archive.0), completed);
    }

    #[test]
    fn interrupted_contest_resumes_the_same_snapshot_and_keeps_marked_members() {
        // Snapshot portion of the mid-contest crash row, including an orphan
        // problem publication between its commit and its member marker.
        for (point, marked) in [
            ("archive.contest_published", 0),
            ("archive.member_marked#1", 1),
            ("archive.member_marked#2", 2),
            ("archive.before_contest_manifest", 4),
            ("archive.published", 0),
        ] {
            let f = fixture();
            let before = snapshot(&f.workspace.0);
            let mut c = command(&f, true);
            c.env("CPF_STORAGE_CRASH_AT", point);
            let out = execute(c);
            assert!(!out.status.success(), "{out:?}");
            assert!(
                String::from_utf8_lossy(&out.stderr).contains(&format!("CPF-CRASH-AT {point}"))
            );
            assert_eq!(snapshot(&f.workspace.0), before);
            let contest = contests(&f).remove(0);
            assert!(!contest.join("manifest.json").exists());
            assert_eq!(
                fs::read_dir(contest.join("members")).unwrap().count(),
                marked
            );
            let saved_markers = snapshot(&contest.join("members"));
            let incomplete = listing(&f);
            assert_eq!(incomplete["contests"][0]["snapshot"]["complete"], false);
            let mut restore = f.command(&["restore"]);
            restore.arg(&contest).arg("--json");
            let out = f.unchanged(restore, 8);
            assert!(String::from_utf8_lossy(&out.stdout).contains("incomplete"));
            let destination = empty_destination();
            let mut restore = restore_command(&destination, &contest);
            restore.arg("--partial");
            let (out, result) = output(restore, 0);
            assert_eq!(result["snapshot"]["complete"], false);
            assert_eq!(result["restored"].as_array().unwrap().len(), marked);
            assert_restored(&destination, &f, &contest, marked);
            if marked < ORDER.len() {
                assert!(
                    result["findings"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|v| v == "dangling_references")
                );
                for dir in &ORDER[marked..] {
                    assert!(String::from_utf8_lossy(&out.stderr).contains(&format!("local:{dir}")));
                }
            }
            let mut rerun = restore_command(&destination, &contest);
            rerun.arg("--partial");
            destination.unchanged(rerun, 0);
            output(command(&f, true), 0);
            assert_eq!(contests(&f), vec![contest.clone()]);
            for (path, entry) in saved_markers {
                assert_eq!(snapshot(&contest.join("members"))[&path], entry);
            }
            verified(&f, &contest);
            assert_eq!(snapshot(&f.workspace.0), before);
            assert!(
                fs::read_dir(f.archive.0.join(".cpforge-archive").join("staging"))
                    .unwrap()
                    .next()
                    .is_none()
            );
        }
    }

    #[test]
    fn contest_restore_rerun_skips_published_members_and_publishes_contest_last() {
        for point in [
            "restore.published#2",
            "restore.journal#5",
            "restore.staged#5",
            "restore.published#5",
            "restore.finished#5",
        ] {
            let archive = fixture();
            let contest = exported_contest(&archive);
            let f = empty_destination();
            abort(restore_command(&f, &contest), point);
            assert!(f.path("problems/d").is_dir());
            assert!(f.path("problems/b").is_dir());
            if point == "restore.published#2" {
                assert!(!f.path("problems/p").exists());
                assert!(!f.path("problems/a").exists());
                assert!(!f.path("contests/c").exists());
            }
            let first = snapshot(&f.path("problems/d"));
            let second = snapshot(&f.path("problems/b"));
            rule_r(&f);
            output(restore_command(&f, &contest), 0);
            assert_eq!(snapshot(&f.path("problems/d")), first);
            assert_eq!(snapshot(&f.path("problems/b")), second);
            assert_restored(&f, &archive, &contest, 4);
            f.unchanged(restore_command(&f, &contest), 0);
        }
    }

    #[test]
    fn contest_restore_finishes_pending_member_history_before_publishing_contest() {
        let archive = fixture();
        archive.history(
            TXN,
            &[
                ("tests/a.in", b"input", "input", "registered"),
                ("tests/a.ans", b"answer", "answer", "registered"),
            ],
            "committed",
        );
        archive.write("problems/p/tests/a.in", b"input");
        archive.write("problems/p/tests/a.ans", b"answer");
        let contest = exported_contest(&archive);
        let f = empty_destination();
        let mut c = restore_command(&f, &contest);
        c.env("CPF_STORAGE_RESTORE_FAULT", "history");
        let result = output(c, 9).1;
        assert_eq!(result["restored"][2]["history"], "pending");
        assert!(result["contest"].is_null());
        assert!(!f.path("contests/c").exists());
        assert!(!f.path("problems/a").exists());
        let published = snapshot(&f.path("problems/p"));
        output(restore_command(&f, &contest), 0);
        assert_eq!(snapshot(&f.path("problems/p")), published);
        assert!(
            f.path(&format!(".cpforge/fetch/p/txn-{TXN}.toml"))
                .is_file()
        );
        assert_restored(&f, &archive, &contest, 4);
        f.unchanged(restore_command(&f, &contest), 0);
    }

    #[test]
    fn partial_contest_payload_must_match_intent_members_and_labels() {
        for edit in ["member", "label"] {
            let archive = fixture();
            let mut c = command(&archive, true);
            c.env("CPF_STORAGE_CRASH_AT", "archive.member_marked#2");
            let out = execute(c);
            assert!(!out.status.success());
            let contest = contests(&archive).remove(0);
            let original =
                fs::read_to_string(contest.join("contest").join("contest.toml")).unwrap();
            let changed = if edit == "member" {
                original.replace("id='local:a'", "id='local:other'")
            } else {
                original.replace("label='L3'", "label='other'")
            };
            saved_contest_record(&contest, changed.as_bytes(), true);
            let f = empty_destination();
            let mut c = restore_command(&f, &contest);
            c.arg("--partial");
            let out = f.unchanged(c, 8);
            assert!(String::from_utf8_lossy(&out.stdout).contains("payload_invalid"));
        }
    }

    #[test]
    fn changed_membership_creates_a_new_intent_and_an_invalid_marker_never_gets_replaced() {
        let f = fixture();
        let mut c = command(&f, true);
        c.env("CPF_STORAGE_CRASH_AT", "archive.member_marked#1");
        assert!(!execute(c).status.success());
        let incomplete = contests(&f).remove(0);
        let member = incomplete.join("members").join("d.json");
        fs::write(&member, b"malformed").unwrap();
        output(command(&f, true), 8);
        assert_eq!(fs::read(&member).unwrap(), b"malformed");
        assert!(!incomplete.join("manifest.json").exists());

        let f = fixture();
        let mut c = command(&f, true);
        c.env("CPF_STORAGE_CRASH_AT", "archive.contest_published");
        assert!(!execute(c).status.success());
        let incomplete = contests(&f).remove(0);
        let record = fs::read_to_string(f.path("contests/c/contest.toml"))
            .unwrap()
            .replace("label='L0'", "label='changed'");
        f.write("contests/c/contest.toml", record);
        output(command(&f, true), 0);
        assert_eq!(contests(&f).len(), 2);
        assert!(!incomplete.join("manifest.json").exists());
    }
}

#[test]
fn contest_restore_refuses_shared_keys_in_both_directions_and_layouts() {
    for layout in ["flat", "site"] {
        for remote_source in [false, true] {
            let f = Fixture::new();
            let key = "atcoder-abc086";
            let source = if remote_source {
                "atcoder:abc086"
            } else {
                "local:atcoder-abc086"
            };
            let other = if remote_source {
                "local:atcoder-abc086"
            } else {
                "atcoder:abc086"
            };
            let header = if remote_source {
                "[contest]\nid='atcoder:abc086'\n"
            } else {
                ""
            };
            f.write(
                "contests/atcoder-abc086/contest.toml",
                format!("schema=1\n{header}[[problem]]\nid='local:p'\nlabel='A'\n"),
            );
            let mut c = f.command(&[
                "archive",
                "contest:atcoder-abc086",
                "--apply",
                "--cleanup",
                "keep",
                "--json",
            ]);
            c.arg("--to").arg(&f.archive.0);
            let result = output(c, 0).1;
            let relative = result["contest"]["snapshot"]["path"].as_str().unwrap();
            let archived = path(&f.archive.0, relative);
            fs::remove_dir_all(f.path("problems")).unwrap();
            fs::remove_dir_all(f.path("contests")).unwrap();
            f.write(
                ".cpforge/layout.toml",
                format!("schema=1\nlayout='{layout}'\n"),
            );
            let directory = if layout == "flat" {
                f.workspace.0.join("contests").join(key)
            } else if other.starts_with("local:") {
                f.workspace.0.join("contests").join("local").join(key)
            } else {
                f.workspace
                    .0
                    .join("contests")
                    .join("atcoder")
                    .join("abc086")
            };
            fs::create_dir_all(&directory).unwrap();
            fs::write(
                directory.join("contest.toml"),
                if remote_source {
                    "schema=1\n"
                } else {
                    "schema=1\n[contest]\nid='atcoder:abc086'\n"
                },
            )
            .unwrap();
            let out = f.unchanged(restore_command(&f, &archived), 8);
            let value: Value = serde_json::from_slice(&out.stdout).unwrap();
            let message = value["error"]["message"].as_str().unwrap();
            assert!(message.contains(source), "{message}");
            assert!(message.contains(other), "{message}");
        }
    }
}

#[test]
fn contest_restore_applies_destination_local_name_limit_before_members() {
    for (layout, length, code) in [("site", 60, 0), ("site", 61, 8), ("flat", 64, 0)] {
        let f = Fixture::new();
        let name = "x".repeat(length);
        f.write(
            &format!("contests/{name}/contest.toml"),
            "schema=1\n[[problem]]\nid='local:p'\nlabel='A'\n",
        );
        let target = format!("contest:{name}");
        let mut c = f.command(&["archive", &target, "--apply", "--cleanup", "keep", "--json"]);
        c.arg("--to").arg(&f.archive.0);
        let result = output(c, 0).1;
        let archived = path(
            &f.archive.0,
            result["contest"]["snapshot"]["path"].as_str().unwrap(),
        );
        fs::remove_dir_all(f.path("problems")).unwrap();
        fs::remove_dir_all(f.path("contests")).unwrap();
        f.write(
            ".cpforge/layout.toml",
            format!("schema=1\nlayout='{layout}'\n"),
        );
        if code == 0 {
            output(restore_command(&f, &archived), 0);
            assert!(f.path(&format!("contests/{name}/contest.toml")).is_file());
        } else {
            let out = f.unchanged(restore_command(&f, &archived), code);
            assert!(
                String::from_utf8_lossy(&out.stdout).contains("60 bytes"),
                "{out:?}"
            );
        }
    }
}
