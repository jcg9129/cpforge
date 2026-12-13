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
fn batch_shrink_keeps_original_and_stages_best() {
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
    assert_eq!(shrink["publication"]["kind"], "not_promoted");
    assert!(shrink["saved"].is_null());
    let failures = f.path("problems/A/stress/failures");
    assert_eq!(fs::read_dir(&failures).unwrap().count(), 1);
    let original = failures.join(shrink["original"].as_str().unwrap());
    assert_eq!(fs::read(original.join("input")).unwrap(), b"100\n");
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
    let replay = f.run(
        &[
            "stress",
            "--replay",
            shrink["original"].as_str().unwrap(),
            "--json",
        ],
        1,
    );
    let replay = wire::read::read_json(&replay.stdout).unwrap();
    assert!(replay["stress"]["shrink"].is_null());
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
