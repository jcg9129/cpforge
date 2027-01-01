//! Size-guided search through the command's ordinary batch pipeline.
use super::*;

fn configure(f: &Fixture, stress: &str) {
    let interpreter = if cfg!(windows) { "python" } else { "python3" };
    f.write("cpforge.toml", &format!("schema=1\n[languages.generator]\nsources=['gen.py']\nbuild=false\n[languages.generator.run]\nargv=['{interpreter}', '{{source}}', '{{size}}']\n"));
    f.problem("", "", stress);
    let path = f.path("problems/A/problem.toml");
    let text = fs::read_to_string(&path).unwrap().replace(
        "sources = ['gen.py'], language = 'python'",
        "sources = ['gen.py'], language = 'generator'",
    );
    fs::write(path, text).unwrap();
    f.program("gen.py", "import sys\nprint(sys.argv[1])\n");
    f.program("main.py", "n=int(input())\nprint(n if n < 40 else -1)\n");
}

#[test]
fn a_size_generator_language_does_not_break_other_commands_or_problems() {
    let f = Fixture::new();
    configure(&f, "size={min=1,max=8}");
    let language = fs::read_to_string(f.path("cpforge.toml"))
        .unwrap()
        .replace("sources=['gen.py']", "extensions=['gen']")
        .replace("'{source}'", "'-B','{source}'");
    f.write("cpforge.toml", &language);
    f.program(
        "main.py",
        "import sys\nsys.stdout.write(sys.stdin.read())\n",
    );
    let catalog = "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\nanswer='tests/a.ans'\norigin='custom'\nenabled=true\n";
    f.program("tests.toml", catalog);
    f.program("tests/a.in", "8\n");
    f.program("tests/a.ans", "8\n");
    f.write(
        "problems/B/problem.toml",
        "schema=1\n[problem]\nid='local:B'\n[config]\nlanguage='python'\n",
    );
    f.write("problems/B/main.py", "print(8)\n");
    f.write("problems/B/tests.toml", catalog);
    f.write("problems/B/tests/a.in", "8\n");
    f.write("problems/B/tests/a.ans", "8\n");

    // Windows reaches the existing execution-backend refusal after validation.
    let execution_code = if cfg!(windows) { 10 } else { 0 };
    f.run(&["test"], execution_code);
    #[cfg(unix)]
    f.run(&["run"], 0);
    for args in [
        vec!["status"],
        vec!["config", "show"],
        vec!["config", "check"],
    ] {
        f.run(&args, 0);
    }
    f.finish(
        f.start_for_problem("B", &["test"], &[]),
        &["--problem", "B", "test"],
        execution_code,
    );
    let Some(doc) = f.search(&["--seed", "1", "--iterations", "1", "--shrink"], 0) else {
        return;
    };
    assert_eq!(doc["stress"]["iterations"]["admitted"], "1");
    assert_eq!(doc["stress"]["classes"][0]["class"], "passed");
}

#[test]
fn batch_shrink_publishes_child_and_all_consumers_prefer_it() {
    let f = Fixture::new();
    configure(&f, "size={min=3,max=100}\nshrink=true\nshrink_seeds=0\n");
    let Some(doc) = f.search(&["--seed", "42", "--iterations", "1"], 1) else {
        return;
    };
    let stress = &doc["stress"];
    assert_eq!(stress["iterations"]["admitted"], "1");
    assert_eq!(stress["iterations"]["saved"], 1);
    assert_eq!(stress["iterations"]["promoted"], 1);
    assert_eq!(stress["failures"].as_array().unwrap().len(), 1);
    let shrink = &stress["shrink"];
    assert_eq!(shrink["from"]["size"], "100");
    assert_eq!(shrink["to"]["size"], "40");
    assert_eq!(shrink["attempts"], 11);
    assert_eq!(shrink["stop"], "schedule_exhausted");
    assert_eq!(shrink["publication"]["kind"], "promoted");
    let original_id = shrink["original"].as_str().unwrap();
    let child_id = format!("{original_id}-s");
    assert_eq!(shrink["saved"], child_id);
    assert_eq!(shrink["publication"]["binaries"], "all");
    let failures = f.path("problems/A/stress/failures");
    assert_eq!(fs::read_dir(&failures).unwrap().count(), 2);
    let original = failures.join(shrink["original"].as_str().unwrap());
    assert_eq!(fs::read(original.join("input")).unwrap(), b"100\n");
    let original_manifest = fs::read(original.join("failure.toml")).unwrap();
    let child = failures.join(&child_id);
    super::verify_failure(&child);
    let manifest: toml_edit::DocumentMut = fs::read_to_string(child.join("failure.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(manifest["size"].as_str(), Some("40"));
    assert_eq!(manifest["iteration"].as_str(), Some("0"));
    assert_eq!(manifest["shrunk_from"]["id"].as_str(), Some(original_id));
    assert_eq!(manifest["shrunk_from"]["seed"].as_str(), Some("42"));
    assert_eq!(manifest["shrunk_from"]["size"].as_str(), Some("100"));
    assert_eq!(manifest["shrunk_from"]["input_bytes"].as_str(), Some("4"));
    assert_eq!(manifest["shrink"]["attempt"].as_str(), Some("10"));
    assert_eq!(manifest["shrink"]["attempts"].as_str(), Some("11"));
    assert_eq!(fs::read(child.join("input")).unwrap(), b"40\n");
    assert_eq!(fs::read(child.join("out").join("brute")).unwrap(), b"40\n");
    assert_eq!(
        fs::read(child.join("out").join("candidate")).unwrap(),
        b"-1\n"
    );
    let job = f
        .jobs()
        .into_iter()
        .find(|job| job.file_name().unwrap() == doc["job"]["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        fs::read(
            job.join("shrink")
                .join("10.generator")
                .join("out")
                .join("stdout")
        )
        .unwrap(),
        b"40\n"
    );
    for run in manifest["run"].as_array_of_tables().unwrap() {
        let role = run["role"].as_str().unwrap();
        let spec: Value = serde_json::from_slice(
            &fs::read(
                job.join("shrink")
                    .join(format!("10.{role}"))
                    .join("spec.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            run["spec_sha256"].as_str(),
            Some(spec_digest::published_spec_digest(&spec).as_str())
        );
    }
    let entries: Vec<_> = fs::read_dir(job.join("shrink"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(entries.iter().filter(|path| path.is_file()).count(), 11);
    assert_eq!(entries.iter().filter(|path| path.is_dir()).count(), 3);
    for path in entries.iter().filter(|path| path.is_file()) {
        assert!(fs::metadata(path).unwrap().len() <= 16 * 1024);
        let summary: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(summary["schema"], 1);
        for run in summary["runs"].as_array().unwrap() {
            if summary["attempt"] == shrink["best_attempt"] {
                let record = run["record"]["path"].as_str().unwrap();
                let record = record
                    .split('/')
                    .fold(job.clone(), |path, part| path.join(part));
                assert!(record.is_file());
                assert!(run["record"]["error"].is_null());
            } else {
                assert!(run["record"].is_null());
            }
        }
    }
    let human = f.run(&["stress", "ls"], 0);
    let human = String::from_utf8(human.stdout).unwrap();
    assert!(human.contains(original_id) && human.contains(&child_id));
    let listing = f.run(&["stress", "ls", "--json"], 0);
    let listing = wire::read::read_json(&listing.stdout).unwrap();
    assert_eq!(listing["entries"].as_array().unwrap().len(), 2);
    assert!(
        listing["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["state"] == "valid")
    );
    for selector in ["--replay", "--replay-binaries"] {
        for requested in [original_id, child_id.as_str()] {
            let output = f.run(&["stress", selector, requested, "--json"], 1);
            let replay = wire::read::read_json(&output.stdout).unwrap();
            assert!(replay["stress"]["shrink"].is_null());
            assert_eq!(replay["stress"]["replay"]["requested"], requested);
            assert_eq!(replay["stress"]["replay"]["resolved"], child_id);
            let replay_job = f
                .jobs()
                .into_iter()
                .find(|job| job.file_name().unwrap() == replay["job"]["id"].as_str().unwrap())
                .unwrap();
            assert_eq!(
                fs::read(replay_job.join("inputs").join("replay").join("input")).unwrap(),
                b"40\n"
            );
            assert_eq!(replay["stress"]["runs"], "2");
        }
    }
    f.run(&["test", "add", "--from-stress", original_id], 0);
    assert_eq!(
        fs::read(f.path("problems/A/tests/stress-1.in")).unwrap(),
        b"40\n"
    );
    assert_eq!(
        fs::read(f.path("problems/A/tests/stress-1.ans")).unwrap(),
        b"40\n"
    );
    // A valid manifest with mismatched provenance and a malformed manifest both
    // refuse every consumer before admission or test publication.
    let child_manifest = fs::read(child.join("failure.toml")).unwrap();
    for corruption in ["hash", "malformed", "payload", "missing"] {
        match corruption {
            "hash" => super::replay::edit_manifest(&child, |doc| {
                doc["shrunk_from"]["input_sha256"] = toml_edit::value("0".repeat(64))
            }),
            "malformed" => fs::write(child.join("failure.toml"), b"invalid [").unwrap(),
            "payload" => fs::write(child.join("input"), b"bad").unwrap(),
            "missing" => fs::remove_file(child.join("failure.toml")).unwrap(),
            _ => unreachable!(),
        }
        for selector in ["--replay", "--replay-binaries"] {
            f.run(&["stress", selector, original_id, "--json"], 8);
        }
        f.run(&["test", "add", "--from-stress", original_id], 8);
        fs::write(child.join("failure.toml"), &child_manifest).unwrap();
        fs::write(child.join("input"), b"40\n").unwrap();
        assert!(!f.path("problems/A/tests/stress-2.in").exists());
    }
    #[cfg(unix)]
    {
        fs::remove_file(child.join("failure.toml")).unwrap();
        std::os::unix::fs::symlink(original.join("failure.toml"), child.join("failure.toml"))
            .unwrap();
        for selector in ["--replay", "--replay-binaries"] {
            f.run(&["stress", selector, original_id, "--json"], 8);
        }
        f.run(&["test", "add", "--from-stress", original_id], 8);
        fs::remove_file(child.join("failure.toml")).unwrap();
        fs::write(child.join("failure.toml"), &child_manifest).unwrap();
    }
    fs::remove_dir_all(&child).unwrap();
    for selector in ["--replay", "--replay-binaries"] {
        let output = f.run(&["stress", selector, original_id, "--json"], 1);
        let replay = wire::read::read_json(&output.stdout).unwrap();
        assert_eq!(replay["stress"]["replay"]["requested"], original_id);
        assert_eq!(replay["stress"]["replay"]["resolved"], original_id);
    }
    let output = f.run(&["test", "add", "--from-stress", original_id], 0);
    assert_eq!(output.stdout, b"stress-1\n");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("already added as test stress-1; nothing added")
    );
    assert!(!f.path("problems/A/tests/stress-2.in").exists());
    assert_eq!(
        fs::read(original.join("failure.toml")).unwrap(),
        original_manifest
    );
}

#[test]
fn shrink_usage_errors_create_no_job() {
    let f = Fixture::new();
    let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
    let id = "f-0123456789abcdef0123456789abcdef-0-0";
    for args in [
        vec!["--shrink-attempts", "0"],
        vec!["--shrink-attempts", "1001"],
        vec!["--shrink-attempts", "-1"],
        vec!["--shrink-attempts", "1.5"],
        vec!["--shrink-time", "0"],
        vec!["--shrink", "--keep-going"],
        vec!["--shrink-attempts", "2", "--keep-going"],
        vec!["--shrink", "--replay", id],
        vec!["--shrink-time", "1s", "--replay-binaries", id],
    ] {
        let mut command = vec!["stress"];
        command.extend(args);
        f.run(&command, 2);
        f.unchanged(&seq);
    }
}

#[test]
fn size_configuration_refusals_create_no_job() {
    for stress in [
        "size={min=0,max=100}",
        "size={min=3,max=2}",
        "size={min=1}",
        "size={min=1,max=2,extra=1}",
        "size={min='1',max=2}",
        "shrink_seeds=65",
        "shrink_attempts=0",
        "shrink_attempts=1001",
        "shrink_time_s=0",
        "shrink='true'",
        "size=false",
    ] {
        let f = Fixture::new();
        configure(&f, stress);
        let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
        f.run(&["stress", "--json"], 7);
        f.unchanged(&seq);
    }
    // 2^63 is not a TOML integer: the problem file itself is malformed, a
    // workspace error before any configuration phase runs.
    let f = Fixture::new();
    configure(&f, "size={min=1,max=9223372036854775808}");
    let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
    f.run(&["stress", "--json"], 8);
    f.unchanged(&seq);
    let f = Fixture::new();
    f.problem("", "", "size={min=1,max=100}"); // generator has no placeholder
    f.run(&["stress", "--json"], 7);
    let f = Fixture::new();
    f.problem("", "", "shrink=true");
    f.run(&["stress", "--json"], if cfg!(windows) { 10 } else { 7 });
    let f = Fixture::new();
    configure(&f, "size={min=1,max=100}\nshrink=true");
    f.run(
        &["stress", "--keep-going", "--json"],
        if cfg!(windows) { 10 } else { 7 },
    );
}

#[test]
fn size_placeholder_is_confined_to_generator_arguments() {
    for (language, role) in [
        (
            "[languages.generator.run]\nargv=['python3','{source}','{size}']\nenv={BAD='{size}'}\n",
            "generator",
        ),
        (
            "[languages.generator.run]\nargv=['{size}','{source}']\n",
            "generator",
        ),
        (
            "[languages.generator.run]\nshell={interpreter=['sh','-c'],script='echo {size}',args=['{size}']}\n",
            "generator",
        ),
        (
            "[languages.generator.run]\nargv=['python3','{source}','{size}']\ncwd={path='{size}'}\n",
            "generator",
        ),
        (
            "[languages.generator.build]\nargv=['echo','{size}']\n[languages.generator.run]\nargv=['python3','{source}','{size}']\n",
            "generator",
        ),
        (
            "[languages.generator.run]\nargv=['python3','{source}','{size}']\n",
            "brute",
        ),
    ] {
        let f = Fixture::new();
        configure(&f, "size={min=1,max=100}");
        let build = if language.contains("[languages.generator.build]") {
            ""
        } else {
            "build=false\n"
        };
        f.write(
            "cpforge.toml",
            &format!("schema=1\n[languages.generator]\nsources=['gen.py']\n{build}{language}"),
        );
        if role == "brute" {
            let problem = f.path("problems/A/problem.toml");
            let text = fs::read_to_string(&problem).unwrap().replace(
                "sources = ['brute.py'], language = 'python'",
                "sources = ['brute.py'], language = 'generator'",
            );
            fs::write(problem, text).unwrap();
        }
        let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
        f.run(&["stress", "--json"], 7);
        f.unchanged(&seq);
    }
    let f = Fixture::new();
    configure(&f, ""); // A generator placeholder without a size declaration.
    let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
    f.run(&["stress", "--json"], 7);
    f.unchanged(&seq);
}

#[test]
fn literal_size_braces_stay_literal_during_instantiation() {
    let f = Fixture::new();
    configure(&f, "size={min=1,max=7}");
    let config = f.path("cpforge.toml");
    let text = fs::read_to_string(&config)
        .unwrap()
        .replace("'{size}']", "'{size}', '{{size}}', 'prefix-{size}-suffix']");
    fs::write(config, text).unwrap();
    f.program("gen.py", "import sys\nassert sys.argv[2] == '{size}'\nassert sys.argv[3] == 'prefix-7-suffix'\nassert sys.argv[-1] == '42'\nprint(sys.argv[1])\n");
    let Some(doc) = f.search(&["--seed", "42", "--iterations", "1"], 0) else {
        return;
    };
    assert!(doc["stress"]["shrink"].is_null());
    assert_eq!(doc["stress"]["classes"][0]["class"], "passed");
}

#[test]
fn shrink_budget_flags_enable_shrinking() {
    for args in [vec!["--shrink-attempts", "1"], vec!["--shrink-time", "30s"]] {
        let f = Fixture::new();
        configure(&f, "size={min=3,max=100}\nshrink_seeds=0\n");
        let Some(doc) = f.search(&args, 1) else {
            continue;
        };
        assert!(doc["stress"]["shrink"]["attempts"].as_u64().unwrap() > 0);
        assert_eq!(doc["stress"]["shrink"]["budget"]["time_us"], "30000000");
    }
}

#[test]
fn a_named_checker_called_generator_cannot_use_size() {
    let f = Fixture::new();
    configure(&f, "size={min=1,max=100}");
    let path = f.path("problems/A/problem.toml");
    let mut text = fs::read_to_string(&path).unwrap();
    text.push_str("\n[check.checkers.generator]\nsources=['gen.py']\nlanguage='generator'\nprofile='simple'\n");
    fs::write(path, text).unwrap();
    let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
    let output = f.run(&["stress", "--json"], 7);
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("only available to the stress generator")
    );
    f.unchanged(&seq);
}

#[cfg(unix)]
#[test]
fn shell_generator_receives_size_and_appended_seed_as_arguments() {
    let f = Fixture::new();
    configure(&f, "size={min=1,max=7}");
    f.write(
        "cpforge.toml",
        r#"schema=1
[languages.generator]
sources=['gen.py']
build=false
[languages.generator.run]
shell={interpreter=['sh','-c'],script='exec python3 "$1" "$2" "$3"',args=['{source}','{size}']}
"#,
    );
    f.program(
        "gen.py",
        "import sys\nassert sys.argv[1:] == ['7', '42']\nprint(sys.argv[1])\n",
    );
    let doc = f.search(&["--seed", "42", "--iterations", "1"], 0).unwrap();
    assert_eq!(doc["stress"]["classes"][0]["class"], "passed");
}

#[test]
fn child_publication_collision_reports_staging_and_keeps_original() {
    let f = Fixture::new();
    configure(&f, "size={min=3,max=100}\nshrink=true\nshrink_seeds=0\n");
    let id = "f-0123456789abcdef0123456789abcdef-0-0";
    let child_id = format!("{id}-s");
    let child = f.path("problems/A/stress/failures").join(&child_id);
    fs::create_dir_all(&child).unwrap();
    fs::write(child.join("sentinel"), b"kept").unwrap();
    let Some(doc) = f.search(&["--seed", "42", "--iterations", "1"], 1) else {
        return;
    };
    let shrink = &doc["stress"]["shrink"];
    assert!(shrink["saved"].is_null());
    assert_eq!(shrink["publication"]["kind"], "not_promoted");
    assert_eq!(shrink["publication"]["reason"], "exists");
    assert!(
        shrink["publication"]["message"]
            .as_str()
            .unwrap()
            .contains("exists")
    );
    let staged = shrink["publication"]["path"]
        .as_str()
        .unwrap()
        .split('/')
        .fold(f.jobs()[0].clone(), |path, part| path.join(part));
    super::verify_failure(&staged);
    assert_eq!(fs::read(staged.join("input")).unwrap(), b"40\n");
    assert_eq!(fs::read(child.join("sentinel")).unwrap(), b"kept");
    let original = f.path("problems/A/stress/failures").join(id);
    assert_eq!(fs::read(original.join("input")).unwrap(), b"100\n");
    // A present incomplete child is an error, never a fallback replay source.
    f.run(&["stress", "--replay", id, "--json"], 8);
    fs::remove_dir_all(child).unwrap();
    let output = f.run(&["stress", "--replay", id, "--json"], 1);
    assert_eq!(
        wire::read::read_json(&output.stdout).unwrap()["stress"]["replay"]["resolved"],
        id
    );
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn interrupted_child_publication_exposes_only_committed_complete_failures() {
    for point in ["stress.failure_staged#2", "dir_noclobber.renamed#2"] {
        let f = Fixture::new();
        configure(&f, "size={min=3,max=100}\nshrink=true\nshrink_seeds=0\n");
        f.program("main.py", "print(-1)\n");
        let args = [
            "stress",
            "--json",
            "--seed",
            "42",
            "--iterations",
            "1",
            "--shrink-attempts",
            "1",
        ];
        let output = Fixture::finish_output(f.start(&args, &[("CPF_STORAGE_CRASH_AT", point)]));
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(&format!("CPF-CRASH-AT {point}")),
            "{output:?}"
        );
        let id = "f-0123456789abcdef0123456789abcdef-0-0";
        let child_id = format!("{id}-s");
        let failures = f.path("problems/A/stress/failures");
        let original = failures.join(id);
        super::verify_failure(&original);
        let before = fs::read(original.join("failure.toml")).unwrap();
        let committed = point.starts_with("dir_noclobber");
        let child = failures.join(&child_id);
        assert_eq!(child.exists(), committed);
        let listing = f.run(&["stress", "ls", "--json"], 0);
        let listing = wire::read::read_json(&listing.stdout).unwrap();
        assert_eq!(
            listing["entries"].as_array().unwrap().len(),
            if committed { 2 } else { 1 }
        );
        assert!(
            listing["entries"]
                .as_array()
                .unwrap()
                .iter()
                .all(|entry| entry["state"] == "valid")
        );
        if committed {
            super::verify_failure(&child);
        }
        for selector in ["--replay", "--replay-binaries"] {
            let output = f.run(&["stress", selector, id, "--json"], 1);
            let replay = wire::read::read_json(&output.stdout).unwrap();
            assert_eq!(
                replay["stress"]["replay"]["resolved"],
                if committed { child_id.as_str() } else { id }
            );
        }
        f.run(&["test", "add", "--from-stress", id], 0);
        let expected: &[u8] = if committed { b"3\n" } else { b"100\n" };
        assert_eq!(
            fs::read(f.path("problems/A/tests/stress-1.in")).unwrap(),
            expected
        );
        assert_eq!(
            fs::read(f.path("problems/A/tests/stress-1.ans")).unwrap(),
            expected
        );
        assert_eq!(fs::read(original.join("failure.toml")).unwrap(), before);
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn failure_stop_uses_zero_based_iteration_with_and_without_shrink() {
    for shrink in [false, true] {
        let f = Fixture::new();
        configure(&f, "size={min=1,max=100}");
        f.program("main.py", "print('wrong')\n");
        let mut args = vec!["stress", "--seed", "5", "--iterations", "2"];
        if shrink {
            args.extend(["--shrink", "--shrink-attempts", "1"]);
        }
        let output = f.run(&args, 1);
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(
            text.contains("wrong answer at iteration 0, seed 5"),
            "{text}"
        );
        assert!(!text.contains("at iteration 1"), "{text}");
    }
}

/// Exercise real processes and the complete human renderer, including shrinking.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn representative_human_results_have_no_wire_or_rust_tokens() {
    let f = Fixture::new();
    configure(&f, "size={min=3,max=100}\nshrink_seeds=0\n");
    f.program("tests.toml", "schema=1\n[[test]]\nid='sample-1'\ninput='tests/one.in'\nanswer='tests/one.ans'\norigin='custom'\nenabled=true\n");
    f.program("tests/one.in", "3\n");
    f.program("tests/one.ans", "3\n");
    let wire = regex::Regex::new(r"\b[a-z][a-z0-9]*(?:_[a-z0-9]+)+\b").unwrap();
    let units = regex::Regex::new(r"\b[0-9]+(?:\.[0-9]+)?\s*(?:ns|us|µs|μs)\b").unwrap();
    let check = |output: &Output| {
        let text = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(!wire.is_match(&text), "{text}");
        assert!(!units.is_match(&text), "{text}");
        for forbidden in [
            "{ ",
            "Some(",
            "None",
            "executions finished",
            "output differs",
            "tokens comparison",
        ] {
            assert!(!text.contains(forbidden), "{forbidden}: {text}");
        }
        text
    };
    f.program("main.py", "print(input())\n");
    let ok = check(&f.run(&["test"], 0));
    assert!(ok.contains("OK  1/1 passed"), "{ok}");
    let line = ok.lines().find(|s| s.starts_with("sample-1  OK")).unwrap();
    assert!(line.contains(" ms") || line.contains(" s"), "{line}");
    let clean = check(&f.run(&["stress", "--seed", "1", "--iterations", "3"], 0));
    assert!(
        clean.contains("no failure in 3 iterations (seeds 1–3,"),
        "{clean}"
    );
    f.program("main.py", "print(-1)\n");
    let wa = check(&f.run(&["test"], 1));
    assert!(wa.contains("line 1, token 1: expected 3, got -1"), "{wa}");
    assert!(wa.contains("WA  0/1 passed"), "{wa}");
    f.program("main.py", "pass\n");
    let missing = check(&f.run(&["test"], 1));
    assert!(
        missing.contains("expected 1 token, got 0 (first missing: 3)"),
        "{missing}"
    );
    f.program(
        "main.py",
        "import os, signal\nos.kill(os.getpid(), signal.SIGSEGV)\n",
    );
    let re = check(&f.run(&["test"], 1));
    assert!(re.contains("segmentation fault (SIGSEGV)"), "{re}");
    f.program("main.py", "import time\ntime.sleep(5)\n");
    let tle = check(&f.run(&["test", "--deadline", "100ms"], 1));
    assert!(
        tle.contains("stopped after")
            && tle.contains("time limit 0.1 s")
            && tle.contains("TLE  0/1 passed"),
        "{tle}"
    );
    f.program("main.py", "import sys\nprint('main.py:2:1: runtime error: illustrative finding', file=sys.stderr)\nsys.exit(1)\n");
    let debug = check(&f.run(&["test", "--debug"], 1));
    assert!(
        debug.contains("debug build: time and memory limits are off"),
        "{debug}"
    );
    assert!(
        debug.contains("illustrative finding (UBSan) at main.py:2:1\n"),
        "{debug}"
    );
    assert!(
        debug.find("illustrative finding").unwrap() < debug.find("sample-1").unwrap(),
        "{debug}"
    );
    // A recovered sanitizer finding can coexist with WA: the finding must come first.
    f.program("main.py", "import sys\nprint('main.py:2:1: runtime error: recovered finding', file=sys.stderr)\nprint(-1)\n");
    let recovered = check(&f.run(&["test", "--debug"], 1));
    assert!(
        recovered.find("recovered finding").unwrap() < recovered.find("expected 3").unwrap(),
        "{recovered}"
    );
    let stress_debug = check(&f.run(
        &["stress", "--debug", "--seed", "5", "--iterations", "1"],
        1,
    ));
    assert!(
        stress_debug.find("recovered finding").unwrap() < stress_debug.find("expected:").unwrap(),
        "{stress_debug}"
    );
    f.program("main.py", "n=int(input())\nprint(n if n < 40 else -1)\n");
    let failure = check(&f.run(
        &["stress", "--seed", "5", "--iterations", "1", "--shrink"],
        1,
    ));
    for text in [
        "wrong answer at iteration 0, seed 5",
        "shrunk from size 100",
        "to size 40",
        "expected: 40",
        "actual:   -1",
        "input: problems/A/stress/failures/",
        "cpf stress --replay f-",
        "cpf test add --from-stress f-",
    ] {
        assert!(failure.contains(text), "missing {text}: {failure}");
    }
    // Helper failures must identify the role and exit cause even with no stderr.
    f.program("main.py", "print(input())\n");
    f.program("brute.py", "raise SystemExit(2)\n");
    let brute = check(&f.run(&["stress", "--seed", "5", "--iterations", "1"], 5));
    assert!(
        brute.contains("brute force exited with code 2 at iteration 0, seed 5"),
        "{brute}"
    );
    f.program("brute.py", "print(input())\n");
    f.program("gen.py", "raise SystemExit(3)\n");
    let generator = check(&f.run(&["stress", "--seed", "5", "--iterations", "1"], 5));
    assert!(
        generator.contains("generator exited with code 3 at iteration 0, seed 5"),
        "{generator}"
    );
    f.program(
        "problem.toml",
        "schema=1\n[problem]\nid='local:A'\n[config]\nlanguage='cpp'\n",
    );
    f.program("main.cpp", "#error illustrative compiler error\n");
    let ce = check(&f.run(&["test"], 3));
    assert!(
        ce.contains("illustrative compiler error") && ce.contains("CE"),
        "{ce}"
    );
}
