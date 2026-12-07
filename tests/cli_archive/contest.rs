//! Contest snapshot and rerun coverage through the real CLI on every host.
use super::*;
use publication::output;

const ORDER: [&str; 4] = ["d", "b", "p", "a"];

fn fixture() -> Fixture {
    let f = Fixture::new();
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
fn non_keep_contest_publication_reports_partial_and_preserves_all_active_trees() {
    let f = fixture();
    let before = snapshot(&f.workspace.0);
    let mut c = f.command(&[
        "archive",
        "contest:c",
        "--cleanup",
        "quarantine",
        "--apply",
        "--json",
    ]);
    c.arg("--to").arg(&f.archive.0);
    let result = output(c, 9).1;
    assert_eq!(result["contest"]["retired"], false);
    assert_eq!(
        result["problems"][0]["reason"],
        "contest_retirement_unavailable"
    );
    verified(&f, &contests(&f)[0]);
    assert_eq!(snapshot(&f.workspace.0), before);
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

#[cfg(feature = "storage-test-hooks")]
mod hooks {
    use super::*;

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
            let out = c.output().unwrap();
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
    fn changed_membership_creates_a_new_intent_and_an_invalid_marker_never_gets_replaced() {
        let f = fixture();
        let mut c = command(&f, true);
        c.env("CPF_STORAGE_CRASH_AT", "archive.member_marked#1");
        assert!(!c.output().unwrap().status.success());
        let incomplete = contests(&f).remove(0);
        let member = incomplete.join("members").join("d.json");
        fs::write(&member, b"malformed").unwrap();
        output(command(&f, true), 8);
        assert_eq!(fs::read(&member).unwrap(), b"malformed");
        assert!(!incomplete.join("manifest.json").exists());

        let f = fixture();
        let mut c = command(&f, true);
        c.env("CPF_STORAGE_CRASH_AT", "archive.contest_published");
        assert!(!c.output().unwrap().status.success());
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
