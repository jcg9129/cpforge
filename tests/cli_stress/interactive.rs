//! Interactive search, replay, promotion and the eight-run iteration.
use super::*;
use sha2::{Digest, Sha256};

const SOLUTION: &str = r#"import os,sys
g = int(input())
hi = int(input())
lo = 1
while lo <= hi:
    m = (lo + hi) // 2
    print(m, flush=True)
    reply = input()
    if reply == 'ok': break
    if reply == 'low': lo = m + 1
    else: hi = m - 1
"#;
const INTERACTOR: &str = r#"import os,pathlib,sys
seed = os.environ['CPF_SEED_INTERACTOR']
g = int(pathlib.Path(sys.argv[1]).read_text())
secret = int(seed) % 97 + 1
pathlib.Path(sys.argv[2]).write_text(seed + '\n')
print(g, flush=True)
print(100, flush=True)
code = 1
for _ in range(10):
    line = sys.stdin.readline()
    if not line: break
    guess = int(line)
    if guess < 1 or guess > 100: break
    if guess == secret:
        print('ok', flush=True)
        code = 0
        break
    print('low' if guess < secret else 'high', flush=True)
pathlib.Path(sys.argv[4]).write_text("<result outcome='" + ('accepted' if code == 0 else 'wrong-answer') + "'/>")
sys.exit(code)
"#;
fn configure(f: &Fixture, checker: bool, validator: bool) {
    let check = format!(
        "[check]\nkind='interactive'\nanswer='none'\n{}{}[check.interactive]\nchecking='{}'\nsolution_seed='env'\ninteractor={{sources=['int.py'],language='python',profile='testlib',seed='env'}}\n",
        if checker {
            "checker={sources=['checker.py'],language='python',profile='testlib'}\n"
        } else {
            ""
        },
        if validator {
            "validator={sources=['val.py'],language='python',profile='simple'}\n"
        } else {
            ""
        },
        if checker {
            "interactor+checker"
        } else {
            "interactor"
        }
    );
    f.problem("", &check, "");
    let problem = fs::read_to_string(f.path("problems/A/problem.toml"))
        .unwrap()
        .replace("id = 'local:A'", "id = 'local:A'\nkind='interactive'");
    f.write("problems/A/problem.toml", &problem);
    f.program("int.py", INTERACTOR);
    f.program("brute.py", SOLUTION);
    f.program("main.py", SOLUTION);
    f.program("checker.py", "import pathlib,sys\npathlib.Path(sys.argv[4]).write_text(\"<result outcome='accepted'/>\")\n");
    f.program(
        "val.py",
        "import pathlib,sys\nassert pathlib.Path(sys.argv[1]).read_text().strip().isdigit()\n",
    );
}
fn failure_id(report: &Value) -> &str {
    report["stress"]["failures"][0]["id"].as_str().unwrap()
}

#[test]
fn persistent_sessions_refuse_stress_before_job_registration() {
    let f = Fixture::new();
    configure(&f, false, false);
    let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    f.write(
        "problems/A/problem.toml",
        &problem.replace(
            "[check.interactive]",
            "[check.interactive]\npersistent = true",
        ),
    );
    let sequence = fs::read(f.path(".cpforge/job-seq")).unwrap();
    let output = f.run(&["stress", "--json", "--iterations", "1"], 7);
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("cpf stress is unavailable for persistent sessions"),
        "{output:?}"
    );
    f.unchanged(&sequence);
}
fn failure_dir(f: &Fixture, id: &str) -> PathBuf {
    f.path("problems/A/stress/failures").join(id)
}

#[test]
fn saved_candidate_transcript_verifies_and_freezes_after_source_job_pruning() {
    use cpforge::storage::{
        WorkspaceLock, admission::register_job, prune::PrunePolicy, transcripts,
    };
    use cpforge::supervisor::session::playback::{Evidence, VerifiedTranscript};
    use std::time::SystemTime;

    let f = Fixture::new();
    configure(&f, false, false);
    f.program("main.py", "input()\ninput()\nprint(-1,flush=True)\n");
    let Some(saved) = f.search(&["--seed", "0", "--iterations", "1"], 1) else {
        return; // The ordinary platform gate refuses Windows before admission.
    };
    let id = failure_id(&saved);
    let problem = f.path("problems/A");
    let first = transcripts::load_failure(&problem, "local:A", id).unwrap();
    assert_eq!(
        first.origin,
        transcripts::Origin::Failure {
            failure: id.into(),
            run: "0.candidate".into(),
            seed: 0,
        }
    );
    let job = saved["job"]["id"].as_str().unwrap();
    fs::remove_dir_all(f.path(".cpforge/runs").join(job)).unwrap();
    let source = transcripts::load_failure(&problem, "local:A", id).unwrap();
    assert_eq!(source.transcript.digest(), first.transcript.digest());

    let lock = WorkspaceLock::new(&f.0).unwrap();
    let registered = register_job(
        lock.acquire("freeze retained candidate transcript")
            .unwrap(),
        PrunePolicy::default(),
        128 << 20,
        SystemTime::now(),
    )
    .unwrap();
    let directory = source.freeze(&registered).unwrap();
    assert_eq!(directory, registered.dir.join("inputs").join("transcript"));
    let frozen = VerifiedTranscript::open(&directory, &Evidence::default()).unwrap();
    assert_eq!(frozen.digest(), source.transcript.digest());
    assert_eq!(frozen.lengths(), source.transcript.lengths());
    let budget = registered.budget.clone();
    drop(registered);
    let deadline = Instant::now() + Duration::from_secs(10);
    while budget.usage().retained != 0 || budget.usage().reserved != 0 {
        assert!(
            Instant::now() < deadline,
            "frozen transcript lease did not release"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn wrong(f: &Fixture, name: &str) {
    let correct = SOLUTION.split_once("lo = 1\n").unwrap().1;
    use std::fmt::Write;
    let mut indented = String::new();
    for line in correct.lines() {
        writeln!(indented, "    {line}").unwrap();
    }
    f.program(name, &format!("import os\ng=int(input())\nhi=int(input())\nlo=1\nif int(os.environ['CPF_SEED_SOLUTION']) % 2: print(-1,flush=True)\nelse:\n{indented}"));
}

fn replay_seeds(f: &Fixture, id: &str, binaries: bool, code: i32, seeds: [&str; 2]) -> Value {
    let out = f.run(
        &[
            "stress",
            if binaries {
                "--replay-binaries"
            } else {
                "--replay"
            },
            id,
            "--events",
        ],
        code,
    );
    let events: Vec<Value> = out
        .stdout
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| wire::read::read_json(line).unwrap())
        .collect();
    let started = events
        .iter()
        .find(|event| event["event"] == "iteration_started")
        .unwrap();
    assert_eq!(started["seeds"]["interactor"], seeds[0]);
    assert_eq!(started["seeds"]["solution"], seeds[1]);
    let final_event = events.last().unwrap();
    assert_eq!(final_event["event"], "report");
    final_event["report"].clone()
}

fn assert_seed_delivery(f: &Fixture, report: &Value, interactor_mode: &str, seeds: [&str; 2]) {
    let job = f
        .path(".cpforge/runs")
        .join(report["job"]["id"].as_str().unwrap());
    for (role, variable, expected) in [
        ("brute", "CPF_SEED_SOLUTION", seeds[1]),
        ("candidate", "CPF_SEED_SOLUTION", seeds[1]),
        ("brute_interactor", "CPF_SEED_INTERACTOR", seeds[0]),
        ("candidate_interactor", "CPF_SEED_INTERACTOR", seeds[0]),
    ] {
        let spec: Value = serde_json::from_slice(
            &fs::read(
                job.join("iterations")
                    .join(format!("0.{role}"))
                    .join("spec.json"),
            )
            .unwrap(),
        )
        .unwrap();
        let entry = spec["env"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"]["utf8"] == variable);
        let args = spec["args"].as_array().unwrap();
        if variable == "CPF_SEED_SOLUTION" {
            assert_eq!(entry.unwrap()["value"]["utf8"], expected);
            assert_eq!(args.len(), 2); // Python's -B and source, without an argv seed.
        } else if interactor_mode == "env" {
            assert_eq!(entry.unwrap()["value"]["utf8"], expected);
            assert_eq!(args.len(), 7);
        } else {
            assert!(entry.is_none());
            assert_eq!(args.len(), 8);
            assert_eq!(args.last().unwrap()["utf8"], expected);
        }
    }
}

#[test]
fn interactive_replay_derives_missing_seeds_after_generator_or_validator_failure() {
    let seeds = ["1070811988136109722", "1733034929431036035"];
    for role in ["gen.py", "val.py"] {
        let f = Fixture::new();
        configure(&f, false, true);
        f.program(role, "import sys\nprint(0)\nsys.exit(1)\n");
        let Some(saved) = f.search(&["--seed", "0", "--iterations", "1"], 5) else {
            continue;
        };
        let id = failure_id(&saved);
        let manifest = verify_failure(&failure_dir(&f, id));
        assert!(manifest["seeds"].get("interactor").is_none());
        assert!(manifest["seeds"].get("solution").is_none());
        for binaries in [false, true] {
            let replay = replay_seeds(&f, id, binaries, 5, seeds);
            assert_eq!(replay["stress"]["replay"]["reproduced"], true);
            assert_eq!(replay["stress"]["replay"]["from_input"], role == "val.py");
            assert_eq!(replay["stress"]["seeds"]["start"], "0");
            assert_eq!(replay["stress"]["runs"], "1");
        }
        // Fix the early failure so replay actually delivers and records the seeds.
        f.program(role, "print(0)\n");
        wrong(&f, "main.py");
        let replay = replay_seeds(&f, id, false, 1, seeds);
        assert_eq!(replay["stress"]["replay"]["reproduced"], false);
        Fixture::class(&replay, "candidate_failure", "wrong_answer");
        assert_seed_delivery(&f, &replay, "env", seeds);
    }
}

#[test]
fn interactive_replay_derives_seeds_enabled_after_saving() {
    let f = Fixture::new();
    configure(&f, false, false);
    let seeded = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    f.write(
        "problems/A/problem.toml",
        &seeded
            .replace("solution_seed='env'\n", "")
            .replace(",seed='env'", ""),
    );
    f.program(
        "int.py",
        &INTERACTOR.replace(
            "os.environ['CPF_SEED_INTERACTOR']",
            "os.environ.get('CPF_SEED_INTERACTOR', sys.argv[-1] if len(sys.argv) > 6 else '0')",
        ),
    );
    f.program("main.py", "input()\ninput()\nprint(-1,flush=True)\n");
    let Some(saved) = f.search(&["--seed", "0", "--iterations", "1"], 1) else {
        return;
    };
    let id = failure_id(&saved);
    let manifest = verify_failure(&failure_dir(&f, id));
    assert!(manifest["seeds"].get("interactor").is_none());
    assert!(manifest["seeds"].get("solution").is_none());
    assert_eq!(manifest["run"].as_array_of_tables().unwrap().len(), 5);
    for mode in ["env", "argv"] {
        f.write(
            "problems/A/problem.toml",
            &seeded.replace(",seed='env'", &format!(",seed='{mode}'")),
        );
        for binaries in [false, true] {
            let seeds = ["1070811988136109722", "1733034929431036035"];
            let replay = replay_seeds(&f, id, binaries, 1, seeds);
            assert_eq!(replay["stress"]["replay"]["reproduced"], true);
            assert_seed_delivery(&f, &replay, mode, seeds);
        }
    }
}

#[test]
fn interactive_replay_preserves_recorded_seeds_in_current_delivery_mode() {
    let f = Fixture::new();
    configure(&f, false, false);
    f.program(
        "int.py",
        &INTERACTOR.replace(
            "os.environ['CPF_SEED_INTERACTOR']",
            "os.environ.get('CPF_SEED_INTERACTOR', sys.argv[-1] if len(sys.argv) > 6 else '0')",
        ),
    );
    f.program("main.py", "input()\ninput()\nprint(-1,flush=True)\n");
    let Some(saved) = f.search(&["--seed", "0", "--iterations", "1"], 1) else {
        return;
    };
    let id = failure_id(&saved);
    let directory = failure_dir(&f, id);
    let mut manifest = verify_failure(&directory);
    // Saved seeds are authoritative, even when they differ from today's derivation.
    let seeds = ["9348864240263994029", "2190445126481607525"];
    manifest["seeds"]["interactor"] = toml_edit::value(seeds[0]);
    manifest["seeds"]["solution"] = toml_edit::value(seeds[1]);
    fs::write(directory.join("failure.toml"), manifest.to_string()).unwrap();
    let seeded = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    for mode in ["env", "argv"] {
        f.write(
            "problems/A/problem.toml",
            &seeded.replace(",seed='env'", &format!(",seed='{mode}'")),
        );
        for binaries in [false, true] {
            let replay = replay_seeds(&f, id, binaries, 1, seeds);
            assert_eq!(replay["stress"]["replay"]["reproduced"], true);
            assert_seed_delivery(&f, &replay, mode, seeds);
        }
    }
}

#[test]
fn st_i02_i05_seeded_sessions_save_replay_and_promote_without_answer() {
    let f = Fixture::new();
    configure(&f, false, false);
    wrong(&f, "main.py");
    let Some(saved) = f.search(&["--seed", "0", "--iterations", "1"], 1) else {
        return;
    };
    Fixture::class(&saved, "candidate_failure", "wrong_answer");
    assert_eq!(saved["stress"]["shape"], "interactive");
    let id = failure_id(&saved);
    let path = failure_dir(&f, id);
    let manifest = verify_failure(&path);
    assert_eq!(
        manifest["seeds"]["interactor"].as_str(),
        Some("1070811988136109722")
    );
    assert_eq!(
        manifest["seeds"]["solution"].as_str(),
        Some("1733034929431036035")
    );
    assert!(manifest.get("answer").is_none());
    for role in ["brute_interactor", "candidate_interactor"] {
        assert_eq!(
            fs::read_to_string(path.join("judge").join(role).join("tout")).unwrap(),
            "1070811988136109722\n"
        );
    }
    for side in ["brute", "candidate"] {
        let directory = path.join("transcript").join(side);
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 4);
        let meta: Value =
            serde_json::from_slice(&fs::read(directory.join("meta.json")).unwrap()).unwrap();
        assert_eq!(meta["schema"], 2);
        assert_eq!(meta["mode"], "session");
        assert_eq!(meta["complete"], true);
        for (name, field) in [
            ("events.jsonl", "events_sha256"),
            ("s_to_i.bin", "s_sha256"),
            ("i_to_s.bin", "i_sha256"),
        ] {
            assert_eq!(
                meta[field],
                format!(
                    "{:x}",
                    Sha256::digest(fs::read(directory.join(name)).unwrap())
                )
            );
        }
    }
    assert_seed_delivery(
        &f,
        &saved,
        "env",
        ["1070811988136109722", "1733034929431036035"],
    );
    let list = f.run(&["stress", "ls", "--json"], 0);
    let list: Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(list["entries"][0]["state"], "valid");
    for binaries in [false, true] {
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
            1,
        );
        let replay = wire::read::read_json(&out.stdout).unwrap();
        assert_eq!(replay["stress"]["replay"]["reproduced"], true);
        assert_eq!(replay["stress"]["replay"]["from_input"], true);
        assert_eq!(replay["stress"]["iterations"]["retired"], "1");
        assert_eq!(replay["stress"]["iterations"]["saved"], 0);
    }
    let out = f.run(&["stress", "--replay", id, "--events"], 1);
    let events: Vec<Value> = out
        .stdout
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| wire::read::read_json(line).unwrap())
        .collect();
    let started = events
        .iter()
        .find(|e| e["event"] == "iteration_started")
        .unwrap();
    assert_eq!(started["seeds"]["interactor"], "1070811988136109722");
    assert_eq!(started["seeds"]["solution"], "1733034929431036035");
    assert_eq!(
        events
            .iter()
            .filter(|e| e["event"] == "iteration_run_started")
            .count(),
        4
    );
    assert!(!events.iter().any(|e| e["event"] == "run_started"));
    f.program("main.py", SOLUTION);
    let out = f.run(&["stress", "--replay", id, "--json"], 0);
    let replay = wire::read::read_json(&out.stdout).unwrap();
    assert_eq!(replay["stress"]["replay"]["reproduced"], false);
    // Preserved programs retain the failing candidate after its source changes.
    f.run(&["stress", "--replay-binaries", id], 1);
    let original_problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    for (mode, expression) in [("argv", "sys.argv[-1]"), ("none", "'1070811988136109722'")] {
        f.write(
            "problems/A/problem.toml",
            &original_problem.replace(",seed='env'", &format!(",seed='{mode}'")),
        );
        f.program(
            "int.py",
            &INTERACTOR.replace("os.environ['CPF_SEED_INTERACTOR']", expression),
        );
        let out = f.run(&["stress", "--replay", id, "--json"], 0);
        let replay = wire::read::read_json(&out.stdout).unwrap();
        assert_eq!(replay["stress"]["replay"]["reproduced"], false);
    }
    f.write("problems/A/problem.toml", &original_problem);
    f.program("int.py", INTERACTOR);
    f.run(&["test", "add", "--from-stress", id], 0);
    assert_eq!(
        fs::read(f.path("problems/A/tests/stress-1.in")).unwrap(),
        fs::read(path.join("input")).unwrap()
    );
    assert!(!f.path("problems/A/tests/stress-1.ans").exists());
    let tests: toml_edit::DocumentMut = fs::read_to_string(f.path("problems/A/tests.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        tests["test"].as_array_of_tables().unwrap().get(0).unwrap()["origin"].as_str(),
        Some("stress")
    );
    let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    f.problem("", "", "");
    let count = f.jobs().len();
    f.run(&["stress", "--replay", id], 7);
    assert_eq!(f.jobs().len(), count);
    f.write("problems/A/problem.toml", &problem);
}

#[test]
fn st_i03_i04_reference_rejection_and_judge_failure_stop_candidate_admission() {
    for judge in [false, true] {
        let f = Fixture::new();
        configure(&f, false, false);
        if judge {
            // The failing interactor sends no dialogue. input() would make S
            // crash on EOF and race I's declared failure for the first decisive
            // session fact (interactive_v7). Keep S successful in either order.
            f.program("brute.py", "import sys\nsys.stdin.read()\n");
            f.program("int.py", "import pathlib,sys\npathlib.Path(sys.argv[2]).write_text('evidence')\npathlib.Path(sys.argv[4]).write_text(\"<result outcome='fail'/>\")\nsys.exit(3)\n");
        } else {
            wrong(&f, "brute.py");
        }
        let Some(report) = f.search(&["--seed", "0", "--iterations", "1"], 5) else {
            continue;
        };
        Fixture::class(
            &report,
            if judge {
                "judge_failure"
            } else {
                "oracle_failure"
            },
            if judge {
                "declared_fail"
            } else {
                "wrong_answer"
            },
        );
        let manifest = verify_failure(&failure_dir(&f, failure_id(&report)));
        let roles: Vec<_> = manifest["run"]
            .as_array_of_tables()
            .unwrap()
            .iter()
            .map(|r| r["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["generator", "brute", "brute_interactor"]);
        if judge {
            assert_eq!(manifest["role"].as_str(), Some("brute_interactor"));
        }
    }
}

#[test]
fn st_i07_all_failing_classes_and_pass_share_the_eight_run_plan() {
    let f = Fixture::new();
    configure(&f, true, true);
    f.program(
        "gen.py",
        "import sys\ng=int(sys.argv[-1])\nprint(g)\nsys.exit(1 if g == 0 else 0)\n",
    );
    f.program("val.py", "import pathlib,sys\nsys.exit(1 if pathlib.Path(sys.argv[1]).read_text().strip() == '1' else 0)\n");
    f.program("checker.py", "import pathlib,sys\ng=int(pathlib.Path(sys.argv[1]).read_text())\nbad=g==2\npathlib.Path(sys.argv[4]).write_text(\"<result outcome='\" + ('fail' if bad else 'accepted') + \"'/>\")\nsys.exit(3 if bad else 0)\n");
    for (name, fail) in [("brute.py", 3), ("main.py", 4)] {
        f.program(
            name,
            &SOLUTION.replace(
                "hi = int(input())",
                &format!(
                    "hi = int(input())\nif g == {fail}:\n    print(-1,flush=True)\n    sys.exit(0)"
                ),
            ),
        );
    }
    let Some(report) = f.search(&["--seed", "0", "--iterations", "6", "--keep-going"], 1) else {
        return;
    };
    assert_eq!(report["stress"]["iterations"]["retired"], "6");
    assert_eq!(report["stress"]["iterations"]["saved"], 5);
    for class in report["stress"]["classes"].as_array().unwrap() {
        assert_eq!(class["count"], "1");
    }
    assert_eq!(report["stress"]["classes"].as_array().unwrap().len(), 6);
    assert!(
        report["stress"]["runs"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            <= 6 * 8
    );
    for failure in report["stress"]["failures"].as_array().unwrap() {
        let manifest = verify_failure(&failure_dir(&f, failure["id"].as_str().unwrap()));
        if matches!(
            failure["class"].as_str().unwrap(),
            "generator_failure" | "validator_failure"
        ) {
            assert!(manifest["seeds"].get("interactor").is_none());
            assert!(manifest["seeds"].get("solution").is_none());
        }
        assert!(manifest["run"].as_array_of_tables().unwrap().len() <= 8);
    }
}

#[test]
fn interactive_direct_and_relay_sessions_deliver_argv_or_no_seeds() {
    for (mode, seed, solution_seed, checking) in [
        ("relay", "argv", "env", "interactor+checker"),
        ("direct", "none", "none", "checker"),
    ] {
        let f = Fixture::new();
        configure(&f, true, true);
        let problem = fs::read_to_string(f.path("problems/A/problem.toml"))
            .unwrap()
            .replace(",seed='env'", &format!(",seed='{seed}'"))
            .replace(
                "solution_seed='env'",
                &format!("solution_seed='{solution_seed}'"),
            )
            .replace(
                "checking='interactor+checker'",
                &format!("checking='{checking}'\nmode='{mode}'\nidle_s=0"),
            );
        f.write("problems/A/problem.toml", &problem);
        f.program(
            "int.py",
            &INTERACTOR.replace(
                "os.environ['CPF_SEED_INTERACTOR']",
                if seed == "argv" {
                    "sys.argv[-1]"
                } else {
                    "'0'"
                },
            ),
        );
        let assertion = if seed == "argv" {
            "assert os.environ['CPF_SEED_SOLUTION'] == '1733034929431036035'\n"
        } else {
            "assert 'CPF_SEED_SOLUTION' not in os.environ\n"
        };
        let solution = SOLUTION.replace(
            "g = int(input())",
            &format!("assert len(sys.argv) == 1\n{assertion}g = int(input())"),
        );
        f.program("main.py", &solution);
        f.program("brute.py", &solution);
        let Some(report) = f.search(&["--seed", "0", "--iterations", "1"], 0) else {
            continue;
        };
        assert_eq!(report["stress"]["runs"], "8");
        assert_eq!(report["stress"]["classes"][0]["class"], "passed");
        let directory = f
            .path(".cpforge/runs")
            .join(report["job"]["id"].as_str().unwrap());
        assert_eq!(
            fs::read_dir(directory.join("iterations")).unwrap().count(),
            0
        );
    }
}

#[test]
fn shrunk_child_preserves_every_delivered_seed_and_best_session_run() {
    let f = Fixture::new();
    configure(&f, true, true);
    let interpreter = if cfg!(windows) { "python" } else { "python3" };
    f.write("cpforge.toml", &format!("schema=1\n[languages.sized_generator]\nsources=['gen.py']\nbuild=false\n[languages.sized_generator.run]\nargv=['{interpreter}', '{{source}}', '{{size}}']\n"));
    let problem = f.path("problems/A/problem.toml");
    let mut text = fs::read_to_string(&problem).unwrap().replace(
        "sources = ['gen.py'], language = 'python'",
        "sources = ['gen.py'], language = 'sized_generator'",
    );
    text.push_str("size={min=1,max=2}\nshrink=true\nshrink_seeds=1\n");
    fs::write(problem, text).unwrap();
    // Encoding both arguments in one integer keeps the ordinary validator and
    // interactor intact. Only the candidate follow-up checker rejects it.
    f.program(
        "gen.py",
        "import sys\nprint(int(sys.argv[1])*10**20+int(sys.argv[-1]))\n",
    );
    f.program("checker.py", r#"import pathlib,sys
size,seed=divmod(int(pathlib.Path(sys.argv[1]).read_text()),10**20)
reject='brute_checker' not in sys.argv[2] and (size==2 or seed!=0)
pathlib.Path(sys.argv[4]).write_text("<result outcome='"+('wrong-answer' if reject else 'accepted')+"'/>")
sys.exit(1 if reject else 0)
"#);
    let Some(doc) = f.search(&["--seed", "0", "--iterations", "1"], 1) else {
        return;
    };
    let shrink = &doc["stress"]["shrink"];
    assert_eq!(shrink["attempts"], 2);
    assert_eq!(shrink["best_attempt"], 1);
    assert_eq!(shrink["publication"]["kind"], "promoted");
    let id = shrink["original"].as_str().unwrap();
    let child_id = shrink["saved"].as_str().unwrap();
    let path = failure_dir(&f, child_id);
    let manifest = super::verify_failure(&path);
    let generator_seed = shrink["to"]["seed"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert_ne!(generator_seed, 0);
    assert_eq!(
        manifest["seeds"]["generator"].as_str(),
        Some(generator_seed.to_string().as_str())
    );
    assert_eq!(manifest["shrink"]["attempt"].as_str(), Some("1"));
    assert_eq!(manifest["shape"].as_str(), Some("interactive"));
    let mut seeds = Vec::new();
    for role in ["interactor", "solution"] {
        let expected =
            cpforge::jobs::engine::stress::derived_seed(role, generator_seed).to_string();
        assert_eq!(manifest["seeds"][role].as_str(), Some(expected.as_str()));
        seeds.push(expected);
    }
    let job = f
        .jobs()
        .into_iter()
        .find(|job| job.file_name().unwrap() == doc["job"]["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(manifest["run"].as_array_of_tables().unwrap().len(), 8);
    for run in manifest["run"].as_array_of_tables().unwrap() {
        let role = run["role"].as_str().unwrap();
        let spec: Value = serde_json::from_slice(
            &fs::read(
                job.join("shrink")
                    .join(format!("1.{role}"))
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
    for binaries in [false, true] {
        let replay = replay_seeds(&f, id, binaries, 1, [&seeds[0], &seeds[1]]);
        assert_eq!(replay["stress"]["replay"]["requested"], id);
        assert_eq!(replay["stress"]["replay"]["resolved"], child_id);
    }
}

#[test]
fn transcript_playback_of_saved_candidate_survives_source_job_pruning() {
    for preserved in [false, true] {
        let f = Fixture::new();
        configure(&f, false, false);
        f.program("main.py", "input()\ninput()\nprint(-1,flush=True)\n");
        let Some(saved) = f.search(&["--seed", "37", "--iterations", "1"], 1) else {
            return;
        };
        let id = failure_id(&saved);
        let manifest = verify_failure(&failure_dir(&f, id));
        let source_meta = fs::read(
            failure_dir(&f, id)
                .join("transcript")
                .join("candidate")
                .join("meta.json"),
        )
        .unwrap();
        fs::remove_dir_all(
            f.path(".cpforge/runs")
                .join(saved["job"]["id"].as_str().unwrap()),
        )
        .unwrap();
        for name in ["gen.py", "brute.py", "int.py", "checker.py", "val.py"] {
            fs::remove_file(f.path("problems/A").join(name)).unwrap();
        }
        if preserved {
            fs::remove_file(f.path("problems/A/main.py")).unwrap();
        }
        let mut args = vec!["stress", "--replay-transcript", id, "--json"];
        if preserved {
            args.push("--replay-binaries");
        }
        let output = f.run(&args, 0);
        let report = wire::read::read_json(&output.stdout).unwrap();
        wire::read::read_document_kind(&output.stdout).unwrap();
        assert_eq!(report["result"]["verdict"], "diagnostic");
        assert_eq!(report["result"]["pre_delivery_exit"]["code"], 0);
        assert_eq!(report["replay"]["outcome"], "matched");
        assert_eq!(report["replay"]["termination_matches"], true);
        assert_eq!(report["replay"]["source"]["failure"], id);
        assert_eq!(report["replay"]["source"]["run"], "0.candidate");
        assert_eq!(report["replay"]["source"]["kind"], "failure");
        assert!(report["replay"]["source"]["job"].is_null());
        assert!(report["replay"]["source"]["test"].is_null());
        assert_eq!(report["stress"]["mode"], "replay_transcript");
        assert_eq!(report["stress"]["stop"]["reason"], "replay_transcript");
        assert_eq!(
            report["stress"]["seeds"]["start"].as_str(),
            manifest["seeds"]["generator"].as_str()
        );
        assert_eq!(report["stress"]["seeds"]["start"], "37");
        assert!(report["stress"]["seeds"]["last"].is_null());
        for field in ["budget", "replay", "shrink", "cleanup_failed"] {
            assert!(report["stress"][field].is_null(), "{field}");
        }
        for field in [
            "runs",
            "captured_bytes",
            "binaries_bytes",
            "failures_dropped",
        ] {
            assert_eq!(report["stress"][field], "0", "{field}");
        }
        for field in ["admitted", "retired", "not_saved"] {
            assert_eq!(report["stress"]["iterations"][field], "0", "{field}");
        }
        for field in ["saved", "promoted"] {
            assert_eq!(report["stress"]["iterations"][field], 0, "{field}");
        }
        for field in ["classes", "failures", "timing"] {
            assert_eq!(report["stress"][field], serde_json::json!([]), "{field}");
        }
        for field in ["tests", "aggregates", "roles", "hooks"] {
            assert_eq!(report[field], serde_json::json!([]), "{field}");
        }
        assert!(report["fact"].is_null());
        assert_eq!(report["executions"].as_array().unwrap().len(), 1);
        assert_eq!(report["executions"][0]["role"]["kind"], "raw");
        let job = f.path(report["job"]["dir"].as_str().unwrap());
        assert_eq!(
            fs::read(job.join("inputs").join("transcript").join("meta.json")).unwrap(),
            source_meta
        );
        let run = report["executions"][0]["run"].as_str().unwrap();
        let meta = fs::read(job.join(run).join("transcript").join("meta.json")).unwrap();
        assert_eq!(wire::read::read_json(&meta).unwrap()["mode"], "playback");
        assert!(serde_json::to_vec(&report["replay"]).unwrap().len() <= 2048);
    }
}

#[test]
fn saved_failure_replays_current_interactor_after_source_job_pruning() {
    let f = Fixture::new();
    configure(&f, false, false);
    f.program("main.py", "input()\ninput()\nprint(-1,flush=True)\n");
    let Some(source) = f.search(&["--seed", "0", "--iterations", "1"], 1) else {
        return;
    };
    let failure = failure_id(&source).to_owned();
    fs::remove_dir_all(
        f.path(".cpforge/runs")
            .join(source["job"]["id"].as_str().unwrap()),
    )
    .unwrap();
    fs::remove_file(f.path("problems/A/main.py")).unwrap();
    for eager in [false, true] {
        let mut args = vec!["interactor-test", "--replay-transcript", &failure, "--json"];
        if eager {
            args.push("--eager");
        }
        let output = f.run(&args, 0);
        let report = wire::read::read_json(&output.stdout).unwrap();
        assert_eq!(report["schema"], 4);
        assert_eq!(report["replay"]["side"], "interactor");
        assert_eq!(report["replay"]["source"]["kind"], "failure");
        assert_eq!(report["replay"]["source"]["failure"], failure);
        assert_eq!(report["replay"]["source"]["run"], "0.candidate_interactor");
        assert_eq!(report["replay"]["outcome"], "matched");
        assert_eq!(report["replay"]["judge"]["matches"], true);
        assert_eq!(report["replay"]["termination_matches"], true);
        assert_eq!(report["tests"], serde_json::json!([]));
        assert!(report["stress"].is_null());
    }
}

#[test]
fn judge_time_in_interactive_stress_changes_only_candidate_deadline() {
    let f = Fixture::new();
    configure(&f, true, true);
    f.write("cpforge.toml", "schema=1\n[run]\ndeadline_s=3\n");
    let problem = f.path("problems/A/problem.toml");
    let mut text = fs::read_to_string(&problem).unwrap();
    text.push_str("\n[problem.limits]\ntime_ms=1000\n");
    f.write("problems/A/problem.toml", &text);
    f.program("main.py", "input()\ninput()\nprint(-1,flush=True)\n");
    let Some(report) = f.search(
        &[
            "--iterations=1",
            "--seed=0",
            "--judge-time=enforce",
            "--judge-memory=off",
        ],
        1,
    ) else {
        return;
    };
    let job = f
        .path(".cpforge/runs")
        .join(report["job"]["id"].as_str().unwrap());
    let mut roles = Vec::new();
    for run in report["stress"]["failures"][0]["runs"].as_array().unwrap() {
        let role = run["role"].as_str().unwrap();
        roles.push(role);
        let record = job.join(run["record"]["path"].as_str().unwrap());
        let spec: Value =
            serde_json::from_slice(&fs::read(record.parent().unwrap().join("spec.json")).unwrap())
                .unwrap();
        let expected = match role {
            "candidate" => "1000000",
            "candidate_interactor" | "brute_interactor" => "4000000",
            _ => "3000000",
        };
        assert_eq!(spec["wall_deadline_us"], expected, "{role}: {spec}");
        assert_eq!(spec["limits"], serde_json::json!([]));
    }
    for role in [
        "candidate",
        "brute",
        "generator",
        "validator",
        "candidate_interactor",
        "brute_interactor",
        "brute_checker",
    ] {
        assert!(roles.contains(&role), "{roles:?}");
    }
}
