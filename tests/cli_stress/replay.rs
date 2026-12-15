//! Saved-failure replay through the real CLI, with a wall-clock watchdog.
use super::*;
use toml_edit::{DocumentMut, value};

fn id(doc: &Value) -> &str {
    doc["stress"]["failures"][0]["id"].as_str().unwrap()
}
fn failure(f: &Fixture, id: &str) -> PathBuf {
    f.path("problems/A/stress/failures").join(id)
}
pub(super) fn edit_manifest(path: &Path, change: impl FnOnce(&mut DocumentMut)) {
    let manifest = path.join("failure.toml");
    let mut doc: DocumentMut = fs::read_to_string(&manifest).unwrap().parse().unwrap();
    change(&mut doc);
    // Cloned tables can retain positions from another document, and tables
    // render in position order: renumber every table in its current order,
    // which keeps admission and build order.
    let mut position = 1;
    for (_, item) in doc.iter_mut() {
        match item {
            toml_edit::Item::Table(table) => {
                table.set_position(position);
                position += 1;
            }
            toml_edit::Item::ArrayOfTables(tables) => {
                for table in tables.iter_mut() {
                    table.set_position(position);
                    position += 1;
                }
            }
            _ => {}
        }
    }
    fs::write(manifest, doc.to_string()).unwrap();
}
fn save(f: &Fixture) -> Option<Value> {
    f.program("main.py", "print('wrong')\n");
    f.search(&["--seed", "42", "--iterations", "1"], 1)
}
pub(super) fn replay(f: &Fixture, id: &str, binaries: bool, code: i32) -> Value {
    let out = f.run(
        &[
            "stress",
            if binaries {
                "--replay-binaries"
            } else {
                "--replay"
            },
            id,
            "--json",
        ],
        code,
    );
    let doc = wire::read::read_json(&out.stdout).unwrap();
    let stress = &doc["stress"];
    assert_eq!(stress["budget"], Value::Null);
    assert_eq!(stress["stop"]["reason"], "replay");
    assert_eq!(stress["iterations"]["admitted"], "1");
    assert_eq!(stress["iterations"]["retired"], "1");
    assert_eq!(stress["iterations"]["saved"], 0);
    assert_eq!(stress["iterations"]["promoted"], 0);
    assert_eq!(
        stress["mode"],
        if binaries {
            "replay_binaries"
        } else {
            "replay"
        }
    );
    assert_eq!(stress["replay"]["of"], id);
    assert_eq!(stress["replay"]["binaries"], binaries);
    assert_eq!(stress["seeds"]["start"], stress["seeds"]["last"]);
    let job = f
        .jobs()
        .into_iter()
        .find(|p| p.file_name().unwrap() == doc["job"]["id"].as_str().unwrap())
        .unwrap();
    let k = stress["stop"]["iteration"].as_str().unwrap();
    if stress["replay"]["from_input"] == true {
        assert!(
            !job.join("iterations")
                .join(format!("{k}.generator"))
                .exists()
        );
        assert_eq!(
            fs::read(job.join("inputs").join("replay").join("input")).unwrap(),
            fs::read(failure(f, id).join("input")).unwrap()
        );
    }
    assert!(
        job.join("iterations")
            .join(format!("{k}.candidate"))
            .join("record.json")
            .is_file()
            || stress["replay"]["from_input"] == false
    );
    doc
}

#[test]
fn st_p01_saved_candidate_failure_reproduces_from_frozen_input() {
    let f = Fixture::new();
    let Some(saved) = save(&f) else { return };
    f.program("gen.py", "raise Exception('generator must not run')\n");
    let doc = replay(&f, id(&saved), false, 1);
    assert_eq!(doc["stress"]["replay"]["reproduced"], true);
    assert_eq!(doc["stress"]["replay"]["from_input"], true);
    assert_eq!(doc["stress"]["runs"], "2");
    assert_eq!(doc["stress"]["failures"][0]["saved"]["reason"], "replay");
    assert_eq!(
        fs::read_dir(f.path("problems/A/stress/failures"))
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn st_p02_current_candidate_passes_and_human_says_not_reproduced() {
    let f = Fixture::new();
    let Some(saved) = save(&f) else { return };
    f.program(
        "main.py",
        "import sys\nsys.stdout.write(sys.stdin.read())\n",
    );
    let doc = replay(&f, id(&saved), false, 0);
    assert_eq!(doc["stress"]["classes"][0]["class"], "passed");
    assert_eq!(doc["stress"]["replay"]["reproduced"], false);
    let out = f.run(&["stress", "--replay", id(&saved)], 0);
    let human = String::from_utf8_lossy(&out.stderr);
    assert!(human.contains("not reproduced"));
    assert!(human.contains("saved candidate_failure, replay passed"));
}

#[test]
fn st_p03_controlled_candidate_reproduction_and_changed_class() {
    let f = Fixture::new();
    f.write("control", "fail");
    f.program("main.py", &format!("import pathlib,sys\nmode=pathlib.Path({:?}).read_text()\nif mode == 'crash': sys.exit(1)\nprint('wrong' if mode == 'fail' else sys.stdin.read(), end='')\n", f.path("control").to_str().unwrap()));
    let Some(saved) = f.search(&["--seed", "42", "--iterations", "1"], 1) else {
        return;
    };
    let doc = replay(&f, id(&saved), false, 1);
    assert_eq!(doc["stress"]["replay"]["reproduced"], true);
    f.write("control", "pass");
    let doc = replay(&f, id(&saved), false, 0);
    assert_eq!(doc["stress"]["replay"]["reproduced"], false);
    let out = f.run(&["stress", "--replay", id(&saved)], 0);
    let human = String::from_utf8_lossy(&out.stderr).to_lowercase();
    for claim in [
        "deterministic",
        "determinism",
        "fixed",
        "fix proven",
        "timing equivalence",
    ] {
        assert!(!human.contains(claim), "{human}");
    }
    f.program("brute.py", "import sys\nsys.exit(1)\n");
    let out = f.run(&["stress", "--replay", id(&saved)], 5);
    let human = String::from_utf8_lossy(&out.stderr);
    assert!(human.contains("not reproduced"));
    assert!(human.contains("saved candidate_failure, replay oracle_failure"));
}

#[test]
fn st_p04_generator_failure_runs_with_the_saved_seed() {
    let f = Fixture::new();
    f.program("gen.py", "import sys\nprint(sys.argv[-1])\nsys.exit(1)\n");
    let Some(saved) = f.search(&["--seed", "91", "--iterations", "1"], 5) else {
        return;
    };
    let doc = replay(&f, id(&saved), false, 5);
    assert_eq!(doc["stress"]["replay"]["from_input"], false);
    assert_eq!(doc["stress"]["replay"]["reproduced"], true);
    assert_eq!(doc["stress"]["seeds"]["start"], "91");
    assert_eq!(doc["stress"]["runs"], "1");
    // The replay job itself: the search job may hold the same generator output.
    let job = f
        .jobs()
        .into_iter()
        .find(|p| p.file_name().unwrap() == doc["job"]["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        fs::read(
            job.join("iterations")
                .join("0.generator")
                .join("out")
                .join("stdout")
        )
        .unwrap(),
        b"91\n"
    );
}

#[test]
fn st_p05_preserved_programs_ignore_edited_sources_and_skip_builds() {
    let f = Fixture::new();
    f.problem("", "", "");
    let config = fs::read_to_string(f.path("problems/A/problem.toml"))
        .unwrap()
        .replacen("language = 'python'", "language = 'cpp'", 1);
    f.write("problems/A/problem.toml", &config);
    f.program(
        "main.cpp",
        "#include <iostream>\nint main(){std::cout << \"wrong\\n\";}\n",
    );
    let Some(saved) = f.search(&["--seed", "42", "--iterations", "1"], 1) else {
        return;
    };
    f.program(
        "main.cpp",
        "#include <iostream>\nint main(){std::cout << std::cin.rdbuf();}\n",
    );
    let doc = replay(&f, id(&saved), true, 1);
    assert_eq!(doc["stress"]["replay"]["reproduced"], true);
    assert!(doc["executions"].as_array().unwrap().is_empty());
    for role in doc["roles"].as_array().unwrap() {
        assert!(role["build"].is_null());
    }
    let job = f
        .jobs()
        .into_iter()
        .find(|p| p.join("inputs").join("bin").exists())
        .unwrap();
    let manifest: DocumentMut = fs::read_to_string(failure(&f, id(&saved)).join("failure.toml"))
        .unwrap()
        .parse()
        .unwrap();
    for file in manifest["file"].as_array_of_tables().unwrap() {
        let name = file["path"].as_str().unwrap();
        if name.starts_with("bin/") {
            let original = name
                .split('/')
                .fold(failure(&f, id(&saved)), |p, c| p.join(c));
            let copied = name.split('/').fold(job.join("inputs"), |p, c| p.join(c));
            assert_eq!(fs::read(&copied).unwrap(), fs::read(original).unwrap());
            #[cfg(unix)]
            if name.starts_with("bin/candidate/") {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    fs::metadata(copied).unwrap().permissions().mode() & 0o777,
                    0o700
                );
            }
        }
    }
    // The preserved artifact is still selected, while argv is composed from
    // the current configuration rather than the saved run record.
    f.write(
        "cpforge.toml",
        "schema = 1\n[languages.cpp.run]\nargv = ['/bin/sh', '-c', 'cat']\n",
    );
    let doc = replay(&f, id(&saved), true, 0);
    assert_eq!(doc["stress"]["replay"]["reproduced"], false);
    assert!(doc["executions"].as_array().unwrap().is_empty());
}

#[test]
fn st_p06_preserved_program_platform_mismatch_refuses_before_admission() {
    let f = Fixture::new();
    let Some(saved) = save(&f) else { return };
    let path = failure(&f, id(&saved));
    for key in ["os", "arch"] {
        let old = fs::read(path.join("failure.toml")).unwrap();
        edit_manifest(&path, |doc| doc[key] = value("other"));
        let jobs = f.jobs().len();
        let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
        let out = f.run(&["stress", "--replay-binaries", id(&saved)], 7);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("other"));
        assert!(stderr.contains(std::env::consts::OS));
        assert!(stderr.contains(std::env::consts::ARCH));
        assert_eq!(f.jobs().len(), jobs);
        assert_eq!(fs::read(f.path(".cpforge/job-seq")).unwrap(), seq);
        fs::write(path.join("failure.toml"), old).unwrap();
    }
}

#[test]
fn st_p07_untrusted_paths_hashes_links_and_replacement_programs_never_run() {
    let f = Fixture::new();
    f.write(
        "cpforge.toml",
        "schema = 1\n[languages.cpp]\nartifacts = { file = 'sol' }\n",
    );
    f.problem("", "", "");
    let config = fs::read_to_string(f.path("problems/A/problem.toml"))
        .unwrap()
        .replacen("language = 'python'", "language = 'cpp'", 1);
    f.write("problems/A/problem.toml", &config);
    f.program(
        "main.cpp",
        "#include <iostream>\nint main(){std::cout << \"wrong\\n\";}\n",
    );
    let Some(saved) = f.search(&["--seed", "42", "--iterations", "1"], 1) else {
        return;
    };
    let path = failure(&f, id(&saved));
    let original_jobs = f.jobs();
    let manifest = fs::read(path.join("failure.toml")).unwrap();
    edit_manifest(&path, |doc| {
        doc["file"]
            .as_array_of_tables_mut()
            .unwrap()
            .get_mut(0)
            .unwrap()["path"] = value("../../../tests/x")
    });
    let out = f.run(&["stress", "--replay", id(&saved)], 8);
    assert!(String::from_utf8_lossy(&out.stderr).contains("malformed"));
    fs::write(path.join("failure.toml"), &manifest).unwrap();
    let input = fs::read(path.join("input")).unwrap();
    fs::write(path.join("input"), b"changed").unwrap();
    f.run(&["stress", "--replay", id(&saved)], 8);
    assert!(
        f.jobs()
            .iter()
            .filter(|p| !original_jobs.contains(p))
            .all(|p| !p.join("iterations").exists())
    );
    fs::remove_file(path.join("input")).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(f.path("problems/A/main.py"), path.join("input")).unwrap();
        f.run(&["stress", "--replay", id(&saved)], 8);
        fs::remove_file(path.join("input")).unwrap();
    }
    fs::write(path.join("input"), input).unwrap();
    let preserved = path.join("bin").join("candidate").join("sol");
    let original = fs::read(&preserved).unwrap();
    f.program(
        "main.cpp",
        &format!(
            "#include <fstream>\nint main(){{std::ofstream({:?}) << \"ran\";}}\n",
            f.path("sentinel").to_str().unwrap()
        ),
    );
    let build = f.run(&["build", "--json"], 0);
    let build = wire::read::read_json(&build.stdout).unwrap();
    let built = f
        .jobs()
        .into_iter()
        .find(|p| p.file_name().unwrap() == build["job"]["id"].as_str().unwrap())
        .unwrap();
    fs::copy(built.join("builds").join("b00000").join("sol"), &preserved).unwrap();
    f.run(&["stress", "--replay-binaries", id(&saved)], 8);
    assert!(!f.path("sentinel").exists());
    assert!(
        f.jobs()
            .iter()
            .filter(|p| !original_jobs.contains(p))
            .all(|p| !p.join("iterations").exists())
    );
    // Extra unlisted payloads have no authority and are never opened.
    fs::write(preserved, original).unwrap();
    fs::write(path.join("notes"), b"unlisted").unwrap();
    replay(&f, id(&saved), true, 1);
}

#[test]
fn st_p08_saved_interactive_shape_is_refused_by_a_batch_problem() {
    let f = Fixture::new();
    f.program("gen.py", "import sys\nsys.exit(1)\n");
    let Some(saved) = f.search(&["--seed", "0", "--iterations", "1"], 5) else {
        return;
    };
    edit_manifest(&failure(&f, id(&saved)), |doc| {
        doc["shape"] = value("interactive");
        doc["check_kind"] = value("interactive");
        doc["judge"] = value("0".repeat(64));
        // Even a generator failure follows the builds of every declared role.
        let mut builds: Vec<_> = doc["build"]
            .as_array_of_tables()
            .unwrap()
            .iter()
            .cloned()
            .collect();
        let mut interactor = builds[1].clone();
        interactor["role"] = value("interactor");
        interactor.remove("program");
        interactor["omitted"] = value("io");
        builds.insert(1, interactor);
        let tables = doc["build"].as_array_of_tables_mut().unwrap();
        tables.clear();
        for build in builds {
            tables.push(build);
        }
    });
    let jobs = f.jobs().len();
    let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
    let out = f.run(&["stress", "--replay", id(&saved)], 7);
    assert!(String::from_utf8_lossy(&out.stderr).contains("saved for an interactive problem"));
    assert_eq!(f.jobs().len(), jobs);
    assert_eq!(fs::read(f.path(".cpforge/job-seq")).unwrap(), seq);
}

#[cfg(windows)]
#[test]
fn st_p12_windows_refuses_after_configuration_and_before_saved_failure_reading() {
    let f = Fixture::new();
    let id = "f-0123456789abcdef0123456789abcdef-0-0";
    let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
    for option in ["--replay", "--replay-binaries"] {
        f.run(&["stress", option, id], 10);
        f.unchanged(&seq);
    }
    f.problem("", "", "unknown = true");
    for option in ["--replay", "--replay-binaries"] {
        let out = f.run(&["stress", option, id], 7);
        assert!(String::from_utf8_lossy(&out.stderr).contains("stress.unknown"));
        f.unchanged(&seq);
    }
}

#[test]
fn st_p13_saved_iteration_identity_has_no_search_budget_or_successor() {
    for k in [9_999, 10_000, u64::MAX] {
        let f = Fixture::new();
        f.problem("", "", "");
        let config = fs::read_to_string(f.path("problems/A/problem.toml"))
            .unwrap()
            .replacen("language = 'python'", "language = 'cpp'", 1);
        f.write("problems/A/problem.toml", &config);
        f.program(
            "main.cpp",
            "#include <iostream>\nint main(){std::cout<<\"wrong\\n\";}\n",
        );
        let Some(saved) = f.search(&["--seed", "0", "--iterations", "1"], 1) else {
            return;
        };
        let new_id = format!("f-0123456789abcdef0123456789abcdef-0-{k}");
        let path = failure(&f, &new_id);
        fs::rename(failure(&f, id(&saved)), &path).unwrap();
        edit_manifest(&path, |doc| {
            doc["id"] = value(new_id.as_str());
            doc["iteration"] = value(k.to_string());
            doc["start_seed"] = value("0");
            doc["seeds"]["generator"] = value(k.to_string());
        });
        let doc = replay(&f, &new_id, false, 1);
        assert_eq!(doc["stress"]["replay"]["reproduced"], true);
        assert_eq!(doc["stress"]["stop"]["iteration"], k.to_string());
        assert_eq!(doc["stress"]["seeds"]["start"], k.to_string());
        f.program(
            "main.cpp",
            "#include <iostream>\nint main(){std::cout<<std::cin.rdbuf();}\n",
        );
        let doc = replay(&f, &new_id, false, 0);
        assert_eq!(doc["stress"]["replay"]["reproduced"], false);
        f.program("main.cpp", "invalid C++\n");
        let out = f.run(&["stress", "--replay", &new_id, "--json"], 3);
        let doc = wire::read::read_json(&out.stdout).unwrap();
        assert_eq!(doc["stress"]["stop"]["reason"], "build_failed");
        assert_eq!(doc["stress"]["iterations"]["admitted"], "0");
        assert!(doc["stress"]["budget"].is_null());
    }
}
