//! Recorded-seed reruns through real connected fixture processes.
use super::*;

fn id(report: &Value) -> &str {
    report["job"]["id"].as_str().unwrap()
}
fn rerun(f: &Fixture, original: &Value, code: i32, extra: &[&str]) -> (Value, Output) {
    let mut args = vec!["test", "--rerun", id(original), "--json"];
    args.extend_from_slice(extra);
    let output = f.run(&args, &[]);
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    wire::read::read_document_kind(&output.stdout).unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["outcome"], "finished");
    assert!(report["fact"].is_null());
    assert_eq!(report["hooks"], serde_json::json!([]));
    let persisted = fs::read(
        f.path(report["job"]["dir"].as_str().unwrap())
            .join("report.json"),
    )
    .unwrap();
    let mut expected = report.clone();
    expected.as_object_mut().unwrap().remove("persistence");
    assert_eq!(
        serde_json::from_slice::<Value>(&persisted).unwrap(),
        expected
    );
    (report, output)
}
pub(super) fn refuse(f: &Fixture, args: &[&str], code: i32) {
    let sequence = fs::read(f.path(".cpforge/job-seq")).unwrap();
    let jobs = fs::read_dir(f.path(".cpforge/runs")).map_or(0, |e| e.count());
    let output = f.run(args, &[]);
    assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
    assert_eq!(fs::read(f.path(".cpforge/job-seq")).unwrap(), sequence);
    assert_eq!(
        fs::read_dir(f.path(".cpforge/runs")).map_or(0, |e| e.count()),
        jobs
    );
}
fn facts(f: &Fixture) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    let mut directories = vec![f.path(".cpforge/facts")];
    while let Some(directory) = directories.pop() {
        let Ok(entries) = fs::read_dir(directory) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                directories.push(path);
            } else {
                files.insert(path.clone(), fs::read(path).unwrap());
            }
        }
    }
    files
}
fn fail(f: &Fixture) -> Value {
    f.language("echo", "wa", "accepted", "");
    f.report(1, &[])
}
fn seed_mode(f: &Fixture, mode: &str) {
    f.problem("interactor", "", "solution_seed = 'env'");
    let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    f.write(
        "problems/A/problem.toml",
        &problem.replace(
            "profile = 'testlib'",
            &format!("profile = 'testlib', seed = '{mode}'"),
        ),
    );
}
fn second_case(f: &Fixture) {
    f.append("problems/A/tests.toml", "\n[[test]]\nid = 'b'\ninput = 'tests/b.in'\nanswer = 'tests/b.ans'\norigin = 'custom'\nenabled = true\n");
    f.write("problems/A/tests/b.in", "input\n");
    f.write("problems/A/tests/b.ans", "answer\n");
}

#[test]
fn recorded_odd_env_and_argv_seeds_reproduce_and_publish_no_fact_or_hook() {
    for mode in ["env", "argv"] {
        let f = Fixture::new();
        f.language("echo", &format!("seed-odd-{mode}"), "accepted", "");
        seed_mode(&f, mode);
        // Bound random sampling; every original is a real recorded session.
        let original = (0..128)
            .find_map(|_| {
                let output = f.run(&["test", "--json"], &[]);
                let report: Value = serde_json::from_slice(&output.stdout).unwrap();
                assert!(matches!(output.status.code(), Some(0 | 1)), "{output:?}");
                (report["tests"][0]["session"]["verdict"]["kind"] == "rejected").then_some(report)
            })
            .expect("OS seeds did not supply an odd value in 128 sessions");
        assert_eq!(
            original["tests"][0]["session"]["seeds"]["interactor"]["value"]
                .as_str()
                .unwrap()
                .parse::<u64>()
                .unwrap()
                % 2,
            1
        );
        let fact = facts(&f);
        // Enabling a trusted hook only after the original makes any rerun hook
        // execution observable without changing judge configuration.
        f.append("cpforge.toml", "\n[commands.h]\nargv = ['sh', '-c', 'touch \"$1/hook-ran\"', 'sh', '{workspace}']\n[hooks]\nafter_test = ['h']\n");
        let root = serde_json::to_string(f.0.to_str().unwrap()).unwrap();
        f.write(
            "user/cpforge/config.toml",
            &format!("schema = 1\n[hooks]\nenabled = true\ntrusted_workspaces = [{root}]\n"),
        );
        let (report, output) = rerun(&f, &original, 1, &[]);
        assert!(!report["fingerprints"].is_null());
        assert_eq!(report["fingerprints"], original["fingerprints"]);
        assert_eq!(
            report["tests"][0]["session"]["seeds"],
            original["tests"][0]["session"]["seeds"]
        );
        assert_eq!(
            report["tests"][0]["rerun"],
            serde_json::json!({"of_job": id(&original), "of_index": 0, "of_test": "a", "reproduced": true})
        );
        assert!(String::from_utf8_lossy(&output.stderr).contains(" | reproduced"));
        assert!(!f.path("hook-ran").exists());
        assert_eq!(facts(&f), fact);
        for (execution, variable, role) in [
            (0, "CPF_SEED_SOLUTION", "solution"),
            (1, "CPF_SEED_INTERACTOR", "interactor"),
        ] {
            let spec: Value = serde_json::from_slice(
                &fs::read(f.run_path(&report, execution).join("spec.json")).unwrap(),
            )
            .unwrap();
            let seed = report["tests"][0]["session"]["seeds"][role]["value"]
                .as_str()
                .unwrap();
            let received = spec["env"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["name"]["utf8"] == variable);
            if role == "solution" || mode == "env" {
                assert_eq!(received.unwrap()["value"]["utf8"], seed);
            } else {
                assert!(received.is_none());
                assert_eq!(
                    spec["args"].as_array().unwrap().last().unwrap()["utf8"],
                    seed
                );
            }
        }
        // Only the named report is needed; its own source link is not read.
        fs::remove_file(
            f.path(original["job"]["dir"].as_str().unwrap())
                .join("report.json"),
        )
        .unwrap();
        let (again, _) = rerun(&f, &report, 1, &[]);
        assert_eq!(again["tests"][0]["rerun"]["of_job"], id(&report));
        assert_eq!(
            again["tests"][0]["session"]["seeds"],
            original["tests"][0]["session"]["seeds"]
        );
    }
}

#[test]
fn external_marker_changes_verdict_without_changing_seeds() {
    let f = Fixture::new();
    let marker = f.path("marker");
    f.write("marker", "A");
    f.language(
        "echo",
        &format!("marker:{}", marker.display()),
        "accepted",
        "",
    );
    seed_mode(&f, "env");
    let original = f.report(1, &[]);
    f.write("marker", "B");
    let (report, output) = rerun(&f, &original, 0, &[]);
    assert_eq!(verdict(&report), "passed");
    assert_eq!(report["tests"][0]["rerun"]["reproduced"], false);
    assert_eq!(
        report["tests"][0]["session"]["seeds"],
        original["tests"][0]["session"]["seeds"]
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("not reproduced (was rejected)"));
}

#[test]
fn validator_rejection_and_failed_build_leave_rerun_uncompared() {
    for scenario in ["validator", "build"] {
        let f = Fixture::new();
        let original = fail(&f);
        if scenario == "validator" {
            f.problem(
                "interactor",
                "validator = { sources = ['validator.val'], language = 'val', profile = 'simple' }",
                "",
            );
            let config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
            f.write(
                "cpforge.toml",
                &config.replace("'validator', 'accepted'", "'validator', 'invalid'"),
            );
        } else {
            f.append("cpforge.toml", "\n[languages.failing]\nextensions = ['fail']\nartifacts = { file = 'judge' }\n[languages.failing.build]\nargv = ['sh', '-c', 'exit 1']\n[languages.failing.run]\nargv = ['{artifact}']\n");
            let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
            f.write(
                "problems/A/problem.toml",
                &problem.replace("language = 'int'", "language = 'failing'"),
            );
        }
        let (report, output) = rerun(
            &f,
            &original,
            if scenario == "validator" { 5 } else { 3 },
            &[],
        );
        if scenario == "validator" {
            // §2.12 applies B6 before the pair's skipped coverage: the
            // validator failure decides the verdict even without a session.
            assert_eq!(verdict(&report), "checker_failed");
            assert_eq!(report["tests"][0]["validation"]["outcome"], "invalid");
            assert_eq!(report["executions"][0]["role"]["kind"], "validator");
            assert_eq!(report["executions"][0]["coverage"]["kind"], "started");
            assert_eq!(
                report["executions"][0]["summary"]["class"]["kind"],
                "nonzero_exit"
            );
            assert_eq!(report["executions"][0]["summary"]["class"]["code"], 1);
            for (execution, role) in report["executions"].as_array().unwrap()[1..]
                .iter()
                .zip(["test", "interactor"])
            {
                assert_eq!(execution["role"]["kind"], role);
                assert_eq!(execution["coverage"]["kind"], "skipped");
                assert_eq!(execution["coverage"]["reason"], "input_not_validated");
                assert!(execution["run"].is_null());
            }
            assert_eq!(report["executions"].as_array().unwrap().len(), 3);
        } else {
            assert_eq!(verdict(&report), "not_run");
        }
        assert!(report["tests"][0]["session"].is_null());
        assert!(report["tests"][0]["rerun"]["reproduced"].is_null());
        assert_eq!(report["tests"][0]["rerun"]["of_job"], id(&original));
        assert!(String::from_utf8_lossy(&output.stderr).contains("not compared"));
    }
}

#[test]
fn duplicates_disabled_entries_and_case_narrowing_keep_original_order() {
    let f = Fixture::new();
    f.language("echo", "wa", "accepted", "");
    second_case(&f);
    let output = f.run(
        &[
            "test", "--case", "b", "--case", "a", "--case", "a", "--json",
        ],
        &[],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let original: Value = serde_json::from_slice(&output.stdout).unwrap();
    wire::read::read_document_kind(&output.stdout).unwrap();
    assert_eq!(original["tests"].as_array().unwrap().len(), 3);
    let original_dir = f.path(original["job"]["dir"].as_str().unwrap());
    assert_eq!(
        fs::read(original_dir.join("inputs").join("a.ans")).unwrap(),
        b"answer\n"
    );
    assert_eq!(
        fs::read(
            original_dir
                .join("inputs")
                .join("repeats")
                .join("2")
                .join("a.ans")
        )
        .unwrap(),
        b"answer\n"
    );
    for (test, expected) in original["tests"].as_array().unwrap().iter().zip([0, 2, 4]) {
        assert_eq!(test["executions"]["first"], expected);
        assert_eq!(test["executions"]["count"], 2);
    }

    let catalog = fs::read_to_string(f.path("problems/A/tests.toml")).unwrap();
    f.write(
        "problems/A/tests.toml",
        &catalog.replace("enabled = true", "enabled = false"),
    );
    f.append(
        "cpforge.toml",
        "\n[languages.sol.profiles.p.run]\ndeadline_s = '3s'\n",
    );
    for (cases, indices) in [
        (&[][..], &[0, 1, 2][..]),
        (&["--case", "a"][..], &[1, 2][..]),
        (&["--case", "a", "--case", "b"][..], &[0, 1, 2][..]),
    ] {
        let mut extra = vec!["--profile", "p", "--deadline", "2s"];
        extra.extend_from_slice(cases);
        let (report, _) = rerun(&f, &original, 1, &extra);
        assert_eq!(report["target"]["profile"], "p");
        assert_eq!(report["tests"].as_array().unwrap().len(), indices.len());
        for (test, index) in report["tests"].as_array().unwrap().iter().zip(indices) {
            assert_eq!(test["rerun"]["of_index"], *index);
            assert_eq!(test["id"], original["tests"][*index as usize]["id"]);
            assert_eq!(test["rerun"]["reproduced"], true);
            assert_eq!(test["session"]["deadlines"]["solution_us"], "2000000");
            assert_eq!(
                test["session"]["seeds"],
                original["tests"][*index as usize]["session"]["seeds"]
            );
        }
    }
    // Events have the ordinary test-job stream and final report.
    let output = f.run(
        &["test", "--rerun", id(&original), "--case", "a", "--events"],
        &[],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let lines: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines[0]["document"], "event_stream");
    assert_eq!(lines[1]["event"], "job_started");
    assert_eq!(lines[lines.len() - 2]["event"], "job_finished");
    assert_eq!(lines.last().unwrap()["event"], "report");
    assert!(lines.last().unwrap()["report"]["fact"].is_null());
}

#[test]
fn malformed_ids_repeated_case_and_every_catalog_subcommand_are_usage_errors() {
    let f = Fixture::new();
    let job = "20260101000000000-0123456789abcdef";
    for invalid in [
        "../bad",
        "a",
        "20260101000000000-0123456789abcdeF",
        "20260101000000000-0123456789abcdef/x",
    ] {
        refuse(&f, &["test", "--rerun", invalid], 2);
    }
    refuse(
        &f,
        &[
            "test", "--rerun", job, "--case", "a", "--case", "a", "--json",
        ],
        2,
    );
    for subcommand in [
        &["ls"][..],
        &["add", "--input", "missing"],
        &["register", "missing"],
        &["enable", "a"],
        &["disable", "a"],
    ] {
        let mut args = vec!["test", "--rerun", job];
        args.extend_from_slice(subcommand);
        refuse(&f, &args, 2);
    }
}

#[test]
fn noninteractive_and_each_changed_seed_declaration_refuse_before_admission() {
    for scenario in [
        "batch",
        "solution",
        "interactor-env",
        "interactor-argv",
        "interactor-none",
    ] {
        let f = Fixture::new();
        f.language(
            "echo",
            if scenario == "interactor-argv" {
                "wa-argv"
            } else {
                "wa"
            },
            "accepted",
            "",
        );
        seed_mode(
            &f,
            if scenario == "interactor-argv" {
                "argv"
            } else {
                "env"
            },
        );
        let original = f.report(1, &[]);
        assert_eq!(
            original["tests"][0]["session"]["verdict"]["kind"],
            "rejected"
        );
        let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
        if scenario == "batch" {
            f.write("problems/A/problem.toml", "schema = 1\n[problem]\nid = 'local:A'\nkind = 'batch'\n[config]\nlanguage = 'sol'\n");
        } else {
            let changed = match scenario {
                "solution" => problem.replace("solution_seed = 'env'", "solution_seed = 'none'"),
                "interactor-env" => problem.replace("seed = 'env' }", "seed = 'argv' }"),
                "interactor-argv" => problem.replace("seed = 'argv' }", "seed = 'env' }"),
                _ => problem.replace(", seed = 'env'", ""),
            };
            f.write("problems/A/problem.toml", &changed);
        }
        refuse(&f, &["test", "--rerun", id(&original), "--json"], 7);
    }
}

#[test]
fn missing_invalid_unreadable_and_ineligible_reports_refuse_before_admission() {
    for scenario in [
        "missing",
        "invalid",
        "unreadable",
        "unfinished",
        "oversized",
        "no-eligible",
        "interactor-test",
        "other-problem",
        "other-command",
    ] {
        let f = Fixture::new();
        let original = if scenario == "no-eligible" {
            f.report(0, &[])
        } else if scenario == "interactor-test" {
            f.language("echo", "wa", "accepted", "");
            f.declare(&[], &["sol"]);
            f.interactor_test(0, &[], &[]);
            f.reports().remove(0)
        } else if scenario == "other-command" {
            f.append(
                "cpforge.toml",
                "\n[commands.noop]\nargv = ['sh', '-c', 'exit 0']\n",
            );
            let output = f.run(&["cmd", "noop", "--json"], &[]);
            assert_eq!(output.status.code(), Some(0), "{output:?}");
            serde_json::from_slice(&output.stdout).unwrap()
        } else if scenario == "other-problem" {
            for name in [
                "main.sol",
                "interactor.int",
                "checker.chk",
                "validator.val",
                "tests.toml",
                "tests/a.in",
                "tests/a.ans",
            ] {
                let source = f.path(&format!("problems/A/{name}"));
                let dest = f.path(&format!("problems/B/{name}"));
                fs::create_dir_all(dest.parent().unwrap()).unwrap();
                fs::copy(source, dest).unwrap();
            }
            let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
            f.write(
                "problems/B/problem.toml",
                &problem.replace("local:A", "local:B"),
            );
            f.language("echo", "wa", "accepted", "");
            let output = f.run_for("B", &["test", "--json"], &[]);
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            serde_json::from_slice(&output.stdout).unwrap()
        } else {
            fail(&f)
        };
        let path = f
            .path(original["job"]["dir"].as_str().unwrap())
            .join("report.json");
        match scenario {
            "missing" => fs::remove_file(&path).unwrap(),
            "invalid" => fs::write(&path, b"{invalid").unwrap(),
            "oversized" => fs::File::create(&path)
                .unwrap()
                .set_len(136 * 1024 * 1024 + 1)
                .unwrap(),
            "unreadable" => {
                fs::remove_file(&path).unwrap();
                fs::create_dir(&path).unwrap();
            }
            "unfinished" => {
                let mut invalid = original.clone();
                invalid["outcome"] = "refused".into();
                fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
            }
            _ => {}
        }
        refuse(&f, &["test", "--rerun", id(&original), "--json"], 8);
    }
}

#[test]
fn malformed_json_reports_refuse_before_admission_even_outside_case_selection() {
    let f = Fixture::new();
    second_case(&f);
    let original = fail(&f);
    let path = f
        .path(original["job"]["dir"].as_str().unwrap())
        .join("report.json");
    let persisted: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for (pointer, replacement) in [
        ("/cpf_version", Value::Null),
        ("/timing", Value::Null),
        ("/cpf_version", serde_json::json!(42)),
        ("/workspace/head", Value::Null),
        ("/timing/duration_us", serde_json::json!(0)),
        ("/result/counts/primary/started", Value::Null),
        ("/executions/0/summary/stdout/losses", Value::Null),
        ("/tests/1/origin", serde_json::json!([])),
        ("/schema", serde_json::json!(3)),
    ] {
        let mut invalid = persisted.clone();
        *invalid.pointer_mut(pointer).unwrap() = replacement;
        fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
        refuse(
            &f,
            &["test", "--rerun", id(&original), "--case", "a", "--json"],
            8,
        );
    }
    // A valid original with the same selection still runs successfully.
    fs::write(&path, serde_json::to_vec(&persisted).unwrap()).unwrap();
    let (report, _) = rerun(&f, &original, 1, &["--case", "a"]);
    assert_eq!(report["tests"].as_array().unwrap().len(), 1);
}

#[test]
fn missing_unhealthy_changed_tests_and_nonmatching_cases_refuse_before_admission() {
    for scenario in [
        "missing",
        "input",
        "answer",
        "input-missing",
        "answer-directory",
        "case",
        "ineligible-case",
    ] {
        let f = Fixture::new();
        let original = fail(&f);
        let mut cases = Vec::new();
        match scenario {
            "missing" => f.write("problems/A/tests.toml", "schema = 1\n"),
            "input" => f.write("problems/A/tests/a.in", "changed\n"),
            "answer" => f.write("problems/A/tests/a.ans", "changed\n"),
            "input-missing" => fs::remove_file(f.path("problems/A/tests/a.in")).unwrap(),
            "answer-directory" => {
                fs::remove_file(f.path("problems/A/tests/a.ans")).unwrap();
                fs::create_dir(f.path("problems/A/tests/a.ans")).unwrap();
            }
            "case" => cases.extend_from_slice(&["--case", "absent"]),
            _ => {
                second_case(&f);
                cases.extend_from_slice(&["--case", "b"]);
            }
        }
        let mut args = vec!["test", "--rerun", id(&original), "--json"];
        args.extend_from_slice(&cases);
        refuse(&f, &args, 8);
    }
}

#[test]
fn partial_scores_and_judge_failures_keep_ordinary_test_status() {
    for (scenario, score, code) in [("points", true, 1), ("fail", false, 5)] {
        let f = Fixture::new();
        f.language("echo", scenario, "accepted", "");
        if score {
            f.problem("interactor", "scoring = { points = true, scale = 1 }", "");
        }
        let original = f.report(code, &[]);
        let (report, _) = rerun(&f, &original, code, &[]);
        assert_eq!(report["tests"][0]["rerun"]["reproduced"], true);
        assert_eq!(
            report["tests"][0]["verdict"],
            original["tests"][0]["verdict"]
        );
    }
    let f = Fixture::new();
    f.problem("interactor", "scoring = { points = true, scale = 1 }", "");
    let original = f.report(0, &[]);
    refuse(&f, &["test", "--rerun", id(&original), "--json"], 8);
}
