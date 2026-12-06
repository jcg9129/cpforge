//! Crash rows exercise the real stage job, storage reconciler and external base.
use super::tested::Tested;
use super::*;
use std::collections::BTreeMap;
use std::path::Path;

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(root: &Path, dir: &Path, result: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(root, &path, result);
            } else {
                result.insert(
                    path.strip_prefix(root).unwrap().into(),
                    fs::read(path).unwrap(),
                );
            }
        }
    }
    let mut result = BTreeMap::new();
    visit(root, root, &mut result);
    result
}

fn command(t: &Tested, args: &[&str]) -> Output {
    let child = Command::new(env!("CARGO_BIN_EXE_cpf"))
        .current_dir(&t.f.0.0)
        .arg("--config")
        .arg(t.f.path("user.toml"))
        .args(["--problem", "p"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let output = Fixture::finish(child);
    assert!(output.status.success(), "{output:?}");
    output
}

fn versions(t: &Tested) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(t.f.path(".cpforge/submit/p"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("v-"))
        .collect();
    names.sort();
    names
}

fn assert_no_temps(root: &Path) {
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        assert!(
            !path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".cpf-tmp-")
        );
        if path.is_dir() {
            assert_no_temps(&path);
        }
    }
}

fn normalized_version(path: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = snapshot(path);
    let manifest = files.get_mut(Path::new("manifest.toml")).unwrap();
    let mut doc: toml_edit::DocumentMut = std::str::from_utf8(manifest).unwrap().parse().unwrap();
    for name in ["id", "created_at"] {
        doc[name] = toml_edit::value("substituted");
    }
    *manifest = doc.to_string().into_bytes();
    files
}

#[test]
fn stage_crash_matrix_preserves_versions_and_reconciles_external_directories() {
    for point in [
        "submit.out_validated",
        "submit.external_recorded",
        "submit.external_created",
        "submit.external_marked",
        "submit.external_filled",
        "submit.test_started#1",
        "submit.external_removed",
        "submit.version_staged",
        "submit.publication_staged",
        "dir_noclobber.renamed",
        "submit.current_replaced",
    ] {
        let t = Tested::new();
        // Build-free artifact keeps the matrix fast; it still traverses the
        // same external lifecycle and judges every one of three own answers.
        t.config("python", "");
        t.problem("python", "sources=['main.py']\n", false);
        t.f.write("problems/p/main.py", "print(int(input()) * 2)\n");
        let initial = t.report(&[], 0);
        let old_id = initial["submission"]["id"].as_str().unwrap().to_owned();
        let old_version = t.f.path(".cpforge/submit/p").join(&old_id);
        let old_bytes = snapshot(&old_version);
        // An uninterrupted V1 is the reference for the new artifact and fields.
        let fixed_job = "20261124153012345-1123456789abcdef";
        // Keep the entire submit spec identical: its environment is hashed,
        // and configuration cannot remove reserved CPF_ names. Arm the crash
        // through file contents only after the uninterrupted reference run.
        let crash_file = t.f.path("crash-at");
        fs::write(&crash_file, "").unwrap();
        let settings = [
            ("CPF_STORAGE_CRASH_FILE", crash_file.to_str().unwrap()),
            ("CPF_STORAGE_FIXED_JOB_ID", fixed_job),
        ];
        let reference = t.report(&settings, 0);
        let reference_id = reference["submission"]["id"].as_str().unwrap();
        let reference_version = t.f.path(".cpforge/submit/p").join(reference_id);
        let expected = normalized_version(&reference_version);
        // Restore the exact S1 starting state outside cpf, as a harness setup.
        fs::remove_dir_all(reference_version).unwrap();
        t.f.write(
            ".cpforge/submit/p/current",
            format!("schema=1\nversion='{old_id}'\n"),
        );
        command(&t, &["clean", "--apply"]); // retire completed reference jobs
        let problems = snapshot(&t.f.path("problems"));
        fs::write(&crash_file, point).unwrap();
        let output = Fixture::finish(
            t.f.command(&["--json"], &settings)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        assert!(!output.status.success(), "{point}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(&format!(
                "CPF-CRASH-AT {}",
                point.split('#').next().unwrap()
            )),
            "{point}: {output:?}"
        );
        assert_eq!(snapshot(&t.f.path("problems")), problems, "{point}");
        assert_eq!(snapshot(&old_version), old_bytes, "{point}");
        let jobs: Vec<_> = fs::read_dir(t.f.path(".cpforge/runs"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(jobs.len(), 1, "{point}: {jobs:?}");
        let job = &jobs[0];
        let record = job.join("submit").join("external.toml");
        let directories: Vec<_> = fs::read_dir(&t.base.0)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        let absent = matches!(
            point,
            "submit.out_validated"
                | "submit.external_recorded"
                | "submit.external_removed"
                | "submit.version_staged"
                | "submit.publication_staged"
                | "dir_noclobber.renamed"
                | "submit.current_replaced"
        );
        assert_eq!(directories.len(), usize::from(!absent), "{point}");
        assert_eq!(
            record.exists(),
            matches!(
                point,
                "submit.external_recorded"
                    | "submit.external_created"
                    | "submit.external_marked"
                    | "submit.external_filled"
                    | "submit.test_started#1"
                    | "submit.external_removed"
            ),
            "{point}"
        );
        if let Some(dir) = directories.first() {
            assert_eq!(
                dir.join(".cpforge-submit").exists(),
                point != "submit.external_created"
            );
            if point == "submit.external_created" {
                assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
            }
        }
        if point == "submit.out_validated" {
            assert!(job.join("submit").join("out").join("main.py").is_file());
        }
        if point == "submit.version_staged" {
            assert!(
                job.join("submit")
                    .join("version")
                    .join("manifest.toml")
                    .is_file()
            );
        }
        let before = versions(&t);
        let published = matches!(point, "dir_noclobber.renamed" | "submit.current_replaced");
        assert_eq!(before.len(), if published { 2 } else { 1 }, "{point}");
        let new_id = before.iter().find(|name| **name != old_id).cloned();
        let new_bytes = new_id.as_ref().map(|id| {
            let version = t.f.path(".cpforge/submit/p").join(id);
            assert_eq!(normalized_version(&version), expected, "{point}");
            let doc: toml_edit::DocumentMut = fs::read_to_string(version.join("manifest.toml"))
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(
                doc["tool"]["spec_sha256"].as_str(),
                reference["executions"][1]["spec"]["digest"].as_str()
            );
            snapshot(&version)
        });
        let current: toml_edit::DocumentMut =
            fs::read_to_string(t.f.path(".cpforge/submit/p/current"))
                .unwrap()
                .parse()
                .unwrap();
        assert_eq!(
            current["version"].as_str(),
            Some(if point == "submit.current_replaced" {
                new_id.as_deref().unwrap()
            } else {
                &old_id
            })
        );
        command(&t, &["status", "--json"]);
        let clean = command(&t, &["clean", "--apply"]);
        assert!(!job.exists(), "{point}");
        let leaks = usize::from(point == "submit.external_created");
        assert_eq!(fs::read_dir(&t.base.0).unwrap().count(), leaks, "{point}");
        assert_eq!(
            String::from_utf8_lossy(&clean.stdout)
                .matches("test_dir_kept")
                .count(),
            leaks,
            "{point}"
        );
        let survivor = if point == "submit.current_replaced" {
            new_id.as_ref().unwrap()
        } else {
            &old_id
        };
        assert_eq!(versions(&t), vec![survivor.clone()], "{point}");
        assert_eq!(
            snapshot(&t.f.path(".cpforge/submit/p").join(survivor)),
            if point == "submit.current_replaced" {
                new_bytes.unwrap()
            } else {
                old_bytes
            },
            "{point}"
        );
        assert_eq!(snapshot(&t.f.path("problems")), problems);
        assert_eq!(
            fs::read_dir(t.f.path(".cpforge/staging")).unwrap().count(),
            0
        );
        assert_no_temps(&t.f.0.0);
        let fsck = command(&t, &["fsck"]);
        let text = String::from_utf8(fsck.stdout).unwrap();
        assert!(!text.contains("external.toml"), "{text}");
        assert!(
            !text.contains("dangling") && !text.contains("malformed"),
            "{text}"
        );
        let status: Value =
            serde_json::from_slice(&command(&t, &["status", "--json"]).stdout).unwrap();
        assert_eq!(status["problems"][0]["submit"]["state"], "current");
        assert_eq!(status["problems"][0]["submit"]["id"], survivor.as_str());
    }
}

#[test]
fn failed_live_removal_keeps_the_pointer_for_the_next_clean() {
    let t = Tested::new();
    t.config("python", "");
    t.problem("python", "sources=['main.py']\n", false);
    t.f.write("problems/p/main.py", "print(int(input()) * 2)\n");
    let report = t.report(&[("CPF_STORAGE_SUBMIT_EXTERNAL_FAULT", "remove")], 0);
    assert_eq!(report["result"]["verdict"], "passed");
    assert_eq!(report["submission"]["external_dir"]["state"], "leftover");
    assert_eq!(
        report["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|w| w["kind"] == "submit_test_dir")
            .count(),
        1
    );
    let job =
        t.f.path(".cpforge/runs")
            .join(report["job"]["id"].as_str().unwrap());
    assert!(job.join("submit").join("external.toml").is_file());
    assert_eq!(fs::read_dir(&t.base.0).unwrap().count(), 1);
    command(&t, &["clean", "--apply"]);
    assert!(!job.exists());
    assert_eq!(fs::read_dir(&t.base.0).unwrap().count(), 0);
}

#[test]
fn preexisting_foreign_directory_is_never_adopted_or_removed() {
    let t = Tested::new();
    t.config("python", "");
    t.problem("python", "sources=['main.py']\n", false);
    t.f.write("problems/p/main.py", "print(int(input()) * 2)\n");
    let point = "submit.external_recorded";
    let child = paused_args(&t.f, point, &[], &["--json"]);
    let job = fs::read_dir(t.f.path(".cpforge/runs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let record: toml_edit::DocumentMut =
        fs::read_to_string(job.join("submit").join("external.toml"))
            .unwrap()
            .parse()
            .unwrap();
    let external = t.base.0.join(record["name"].as_str().unwrap());
    fs::create_dir(&external).unwrap();
    release(&t.f, point);
    let output = Fixture::finish(child);
    assert_eq!(output.status.code(), Some(10), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["result"]["verdict"], "infrastructure");
    assert_eq!(
        report["executions"][2]["coverage"]["reason"]["kind"],
        "setup"
    );
    assert!(report["submission"]["id"].is_null());
    assert_eq!(fs::read_dir(&external).unwrap().count(), 0);
    let first = command(&t, &["clean", "--apply"]);
    assert_eq!(
        String::from_utf8_lossy(&first.stdout)
            .matches("test_dir_kept")
            .count(),
        1
    );
    assert!(!job.exists());
    let second = command(&t, &["clean", "--apply"]);
    assert!(!String::from_utf8_lossy(&second.stdout).contains("test_dir_kept"));
    assert_eq!(fs::read_dir(external).unwrap().count(), 0);
}

#[test]
fn setup_writes_stay_in_opened_directories_when_external_names_are_swapped() {
    for (point, swap_base) in [
        ("submit.external_recorded", true),
        ("submit.external_base_opened", true),
        ("submit.external_created", true),
        ("submit.external_created", false),
        ("submit.external_marked", false),
    ] {
        for link in [false, true] {
            let t = Tested::new();
            let moved = Directory::new();
            t.config("python", "");
            t.problem("python", "sources=['main.py']\n", false);
            t.f.write("problems/p/main.py", "print(int(input()) * 2)\n");
            t.f.write("foreign/sentinel", "unrelated workspace bytes\n");
            let foreign = t.f.path("foreign");
            let before = snapshot(&foreign);
            let child = paused_args(&t.f, point, &[], &["--json"]);
            let job = fs::read_dir(t.f.path(".cpforge/runs"))
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            let record: toml_edit::DocumentMut =
                fs::read_to_string(job.join("submit").join("external.toml"))
                    .unwrap()
                    .parse()
                    .unwrap();
            let external = t.base.0.join(record["name"].as_str().unwrap());
            let replace = if swap_base { &t.base.0 } else { &external };
            let saved = moved.path("owned");
            fs::rename(replace, &saved).unwrap();
            if link {
                std::os::unix::fs::symlink(&foreign, replace).unwrap();
            } else {
                fs::create_dir(replace).unwrap();
                fs::write(replace.join("sentinel"), "replacement bytes\n").unwrap();
            }
            let replacement = snapshot(replace);
            release(&t.f, point);
            let output = Fixture::finish(child);
            // A fresh directory replacing B before it was opened is usable;
            // all other replacements are refused before any artifact runs.
            let expected = if point == "submit.external_recorded" && !link {
                0
            } else {
                10
            };
            assert_eq!(
                output.status.code(),
                Some(expected),
                "{point}, base={swap_base}, link={link}: {output:?}"
            );
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            if expected == 10 {
                assert_eq!(report["result"]["verdict"], "infrastructure");
                assert!(report["submission"]["id"].is_null());
            }
            assert_eq!(snapshot(&foreign), before);
            assert_eq!(snapshot(replace), replacement);
            command(&t, &["clean", "--apply"]);
            assert_eq!(snapshot(&foreign), before);
            assert_eq!(snapshot(replace), replacement);
            if link {
                fs::remove_file(replace).unwrap();
            } else {
                fs::remove_dir_all(replace).unwrap();
            }
            fs::rename(saved, replace).unwrap();
        }
    }
}
