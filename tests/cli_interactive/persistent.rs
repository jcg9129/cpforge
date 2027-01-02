//! Persistent acceptance cases through CLI admission, publication and fsck.
use super::*;

fn fixture(solution: &str, scenarios: &[&str]) -> Fixture {
    let f = Fixture::new();
    fs::create_dir_all(f.markers()).unwrap();
    f.language(solution, "persistent", "accepted", "");
    f.problem(
        "interactor", "",
        "mode = 'relay'\npersistent = true\nsolution_seed = 'env'\npeer_allowance_s = '100ms'\ninteractor_allowance_s = '1s'",
    );
    let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    f.write(
        "problems/A/problem.toml",
        &problem.replace("profile = 'testlib'", "profile = 'testlib', seed = 'env'"),
    );
    let mut catalog = "schema = 1\n".to_owned();
    for (position, scenario) in scenarios.iter().enumerate() {
        let id = ["a", "b", "c"][position];
        catalog.push_str(&format!("[[test]]\nid = '{id}'\ninput = 'tests/{id}.in'\nanswer = 'tests/{id}.ans'\norigin = 'custom'\nenabled = true\n"));
        let input = if position == 0 {
            format!(
                "{scenario}\n{}\n",
                f.markers().join("case-one-ended").display()
            )
        } else {
            format!("{scenario}\n")
        };
        f.write(&format!("problems/A/tests/{id}.in"), &input);
        f.write(&format!("problems/A/tests/{id}.ans"), "answer\n");
    }
    f.write("problems/A/tests.toml", &catalog);
    if matches!(solution, "persistent-extra" | "persistent-crash-between") {
        let config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
        let marker =
            serde_json::to_string(&f.markers().join("case-one-ended").to_string_lossy()).unwrap();
        f.write(
            "cpforge.toml",
            &config.replace(
                &format!("'session-solution', '{solution}']"),
                &format!("'session-solution', '{solution}', {marker}]"),
            ),
        );
    }
    f
}

fn assert_membership(report: &Value, ids: &[&str]) {
    assert_eq!(report["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(report["sessions"][0]["tests"], serde_json::json!(ids));
    let solution = report["sessions"][0]["solution"].as_u64().unwrap() as usize;
    assert_eq!(
        report["executions"][solution]["role"],
        serde_json::json!({"kind":"session", "session":0})
    );
    for (position, test) in report["tests"].as_array().unwrap().iter().enumerate() {
        assert_eq!(test["solution"], solution);
        assert!(test["executions"]["first"].as_u64().unwrap() > solution as u64);
        if !test["session"].is_null() {
            assert_eq!(test["session"]["persistent"]["position"], position);
        }
    }
}

#[test]
fn three_cases_use_one_solution_process_and_fsck_accepts_the_job() {
    let f = fixture("persistent", &["accepted"; 3]);
    let report = f.report(0, &[]);
    assert_membership(&report, &["a", "b", "c"]);
    assert!(report["sessions"][0]["ended_by"].is_null());
    assert_eq!(report["executions"].as_array().unwrap().len(), 4);
    let stderr = fs::read_to_string(f.run_path(&report, 0).join("out/stderr")).unwrap();
    let pids: Vec<_> = stderr
        .lines()
        .filter_map(|s| s.strip_prefix("persistent pid="))
        .map(|s| s.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(pids.len(), 3);
    assert!(pids.iter().all(|pid| *pid == pids[0]));
    let output = f.run(&["fsck"], &[]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains(&format!(
            "{}/report.json: valid schema 4",
            report["job"]["dir"].as_str().unwrap()
        )),
        "{text}"
    );
    assert!(!text.contains("malformed"), "{text}");
}

#[test]
fn rejection_boundary_output_and_solution_failures_end_the_ordered_session() {
    for (solution, scenarios, expected, ending, code) in [
        (
            "persistent",
            ["accepted", "wa", "accepted"],
            ["passed", "wrong_answer", "not_run"],
            "b",
            1,
        ),
        (
            "persistent-extra",
            ["accepted"; 3],
            ["wrong_answer", "not_run", "not_run"],
            "a",
            1,
        ),
        (
            "persistent-crash-between",
            ["accepted"; 3],
            ["nonzero_exit", "not_run", "not_run"],
            "a",
            1,
        ),
        (
            "persistent-final-nonzero",
            ["accepted"; 3],
            ["passed", "passed", "nonzero_exit"],
            "c",
            1,
        ),
    ] {
        let f = fixture(solution, &scenarios);
        let report = f.report(code, &[]);
        assert_membership(&report, &["a", "b", "c"]);
        assert_eq!(report["sessions"][0]["ended_by"], ending);
        for (test, verdict) in report["tests"].as_array().unwrap().iter().zip(expected) {
            assert_eq!(test["verdict"]["kind"], verdict, "{report}");
            if verdict == "not_run" {
                assert_eq!(test["verdict"]["reason"], "session_ended");
            }
        }
        if solution == "persistent-extra" {
            assert_eq!(report["sessions"][0]["unconsumed"], "4");
            assert_eq!(
                report["tests"][0]["judges"][0]["message"]["head"]["utf8"],
                "solution wrote 4 bytes after the case ended"
            );
            fs::remove_file(f.markers().join("case-one-ended")).unwrap();
            let output = f.run(&["test"], &[]);
            let text = String::from_utf8_lossy(&output.stderr);
            assert!(
                text.contains("solution wrote 4 bytes after the case ended"),
                "{text}"
            );
        }
    }
}

#[test]
fn each_case_gets_a_fresh_wall_deadline() {
    let f = fixture("persistent", &["accepted", "hold", "accepted"]);
    let output = f.run(&["test", "--deadline", "500ms", "--json"], &[]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    wire::read::read_document_kind(&output.stdout).unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["tests"][0]["verdict"]["kind"], "passed");
    assert_eq!(report["tests"][1]["verdict"]["kind"], "wall_deadline");
    assert_eq!(report["tests"][2]["verdict"]["reason"], "session_ended");
}

#[test]
fn sigint_in_case_two_preserves_the_finished_first_case() {
    use std::os::unix::process::ExitStatusExt;
    let f = fixture("persistent-cancel", &["accepted"; 3]);
    let output = f.run(&["test"], &[]);
    assert_eq!(output.status.signal(), Some(libc::SIGINT), "{output:?}");
    let directories: Vec<_> = fs::read_dir(f.path(".cpforge/runs")).unwrap().collect();
    assert_eq!(directories.len(), 1);
    let path = directories[0].as_ref().unwrap().path().join("report.json");
    let report = wire::read::read_job_report(&path).unwrap();
    assert_eq!(report["tests"][0]["verdict"]["kind"], "passed");
    assert_eq!(report["tests"][1]["verdict"]["kind"], "cancelled");
    assert_eq!(report["tests"][2]["verdict"]["reason"], "admission_closed");
}

#[test]
fn declared_good_and_bad_solutions_each_run_a_persistent_session() {
    let f = fixture("persistent", &["accepted"; 3]);
    f.solution_language("bad", "persistent-final-nonzero");
    f.declare(&["sol"], &["bad"]);
    let output = f.interactor_test(0, &[], &[]);
    let reports = f.reports();
    assert_eq!(reports.len(), 2);
    for report in &reports {
        assert_membership(report, &["a", "b", "c"]);
    }
    assert_eq!(reports[0]["result"]["verdict"], "passed");
    assert_eq!(reports[1]["tests"][2]["verdict"]["kind"], "nonzero_exit");
    assert!(String::from_utf8_lossy(&output.stderr).contains("2 met"));
}

#[test]
fn incompatible_checking_is_refused_before_creating_a_job() {
    let f = fixture("persistent", &["accepted"; 3]);
    f.problem("checker", "", "persistent = true");
    rerun::refuse(&f, &["test", "--json"], 7);
    assert!(
        fs::read_to_string(f.path("stderr"))
            .unwrap()
            .contains("check.interactive.persistent")
    );
}

fn rerun_session(f: &Fixture, original: &Value, code: i32, cases: &[&str]) -> Value {
    let mut args = vec![
        "test",
        "--rerun",
        original["job"]["id"].as_str().unwrap(),
        "--json",
    ];
    args.extend_from_slice(cases);
    let output = f.run(&args, &[]);
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    wire::read::read_document_kind(&output.stdout).unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report["fact"].is_null());
    assert_eq!(report["hooks"], serde_json::json!([]));
    report
}

#[test]
fn rerun_uses_recorded_membership_order_and_seeds_including_the_accepted_prefix() {
    for interactor_seed in ["env", "argv"] {
        let f = fixture("persistent", &["accepted", "wa", "accepted"]);
        let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
        f.write(
            "problems/A/problem.toml",
            &problem.replace(", seed = 'env'", &format!(", seed = '{interactor_seed}'")),
        );
        let original = f.report(1, &[]);
        // Catalog reordering does not alter a recorded session's membership.
        let catalog = fs::read_to_string(f.path("problems/A/tests.toml")).unwrap();
        let mut entries: Vec<_> = catalog.split("[[test]]").skip(1).collect();
        entries.reverse();
        f.write(
            "problems/A/tests.toml",
            &format!("schema = 1\n[[test]]{}", entries.join("[[test]]")),
        );
        let report = rerun_session(&f, &original, 1, &[]);
        assert_membership(&report, &["a", "b", "c"]);
        for position in 0..2 {
            assert_eq!(
                report["tests"][position]["session"]["seeds"],
                original["tests"][position]["session"]["seeds"]
            );
            assert_eq!(report["tests"][position]["rerun"]["of_index"], position);
            assert_eq!(report["tests"][position]["rerun"]["reproduced"], true);
        }
        assert_eq!(report["tests"][2]["verdict"]["reason"], "session_ended");
        assert_eq!(report["tests"][2]["rerun"]["of_index"], 2);
        assert!(report["tests"][2]["rerun"]["reproduced"].is_null());
        // A selector builds a shorter session, still in original order.
        let shorter = rerun_session(&f, &original, 1, &["--case", "b", "--case", "a"]);
        assert_membership(&shorter, &["a", "b"]);
        assert_eq!(
            shorter["tests"][0]["session"]["seeds"],
            original["tests"][0]["session"]["seeds"]
        );
        // An originally unstarted I has no seed to reproduce; its new session
        // shares the recorded S seed and generates its first I seed normally.
        let suffix = rerun_session(&f, &original, 0, &["--case", "c"]);
        assert_membership(&suffix, &["c"]);
        assert_eq!(
            suffix["tests"][0]["session"]["seeds"]["solution"],
            original["tests"][0]["session"]["seeds"]["solution"]
        );
        assert_eq!(
            suffix["tests"][0]["session"]["seeds"]["interactor"]["kind"],
            interactor_seed
        );
        assert_eq!(suffix["tests"][0]["rerun"]["reproduced"], false);
    }
}

#[test]
fn accepted_persistent_jobs_can_be_rerun_and_mode_changes_are_refused() {
    let f = fixture("persistent", &["accepted"; 3]);
    let original = f.report(0, &[]);
    let report = rerun_session(&f, &original, 0, &[]);
    assert_membership(&report, &["a", "b", "c"]);
    for position in 0..3 {
        assert_eq!(
            report["tests"][position]["session"]["seeds"],
            original["tests"][position]["session"]["seeds"]
        );
        assert_eq!(report["tests"][position]["rerun"]["reproduced"], true);
    }
    let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    f.write(
        "problems/A/problem.toml",
        &problem.replace("persistent = true", "persistent = false"),
    );
    rerun::refuse(
        &f,
        &[
            "test",
            "--rerun",
            original["job"]["id"].as_str().unwrap(),
            "--json",
        ],
        7,
    );
}

#[test]
fn duplicate_session_members_are_refused_before_admission() {
    let f = fixture("persistent", &["accepted"; 3]);
    rerun::refuse(&f, &["test", "--case", "a", "--case", "a", "--json"], 7);
    assert!(!f.path(".cpforge/runs").exists());
}

#[test]
fn rerun_recovers_the_shared_seed_when_the_first_validator_prevented_all_cases() {
    let f = fixture("persistent", &["input"; 3]);
    let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    f.write("problems/A/problem.toml", &problem.replace(
        "[check.interactive]",
        "validator = { sources = ['validator.val'], language = 'val', profile = 'simple' }\n[check.interactive]",
    ));
    // Validator fixtures deliberately require the exact input bytes.
    for id in ["a", "b", "c"] {
        f.write(&format!("problems/A/tests/{id}.in"), "input\n");
    }
    let config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
    f.write(
        "cpforge.toml",
        &config.replace(
            "'judge', 'validator', 'accepted'",
            "'judge', 'validator', 'invalid'",
        ),
    );
    let original = f.report(5, &[]);
    assert!(
        original["tests"]
            .as_array()
            .unwrap()
            .iter()
            .all(|test| test["session"].is_null())
    );
    let spec_path = f.run_path(&original, 0).join("spec.json");
    let mut spec: Value = serde_json::from_slice(&fs::read(&spec_path).unwrap()).unwrap();
    let seed = spec["env"]
        .as_array()
        .unwrap()
        .iter()
        .find(|pair| pair["name"]["utf8"] == "CPF_SEED_SOLUTION")
        .unwrap()["value"]["utf8"]
        .clone();
    let rejected = rerun_session(&f, &original, 5, &[]);
    assert_membership(&rejected, &["a", "b", "c"]);
    f.write("cpforge.toml", &config);
    let accepted = rerun_session(&f, &original, 0, &[]);
    assert_membership(&accepted, &["a", "b", "c"]);
    for test in accepted["tests"].as_array().unwrap() {
        assert_eq!(test["session"]["seeds"]["solution"]["value"], seed);
        assert_eq!(test["rerun"]["reproduced"], false);
    }
    let env = spec["env"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|pair| pair["name"]["utf8"] == "CPF_SEED_SOLUTION")
        .unwrap();
    env["value"]["utf8"] = if seed == "0" { "1" } else { "0" }.into();
    fs::write(spec_path, serde_json::to_vec(&spec).unwrap()).unwrap();
    rerun::refuse(
        &f,
        &[
            "test",
            "--rerun",
            original["job"]["id"].as_str().unwrap(),
            "--json",
        ],
        8,
    );
}

#[test]
fn format_three_is_retained_per_failed_case_and_replays_the_interactor() {
    for (solution, scenarios, failed) in [
        ("persistent", ["accepted", "wa", "accepted"], 1),
        ("persistent-extra", ["accepted"; 3], 0),
        ("persistent-final-nonzero", ["accepted"; 3], 2),
    ] {
        let f = fixture(solution, &scenarios);
        let source = f.report(1, &[]);
        for (position, test) in source["tests"].as_array().unwrap().iter().enumerate() {
            if position < failed {
                assert_eq!(test["session"]["transcript"]["kind"], "removed");
                let index = test["judges"][0]["execution"].as_u64().unwrap() as usize;
                assert!(!f.run_path(&source, index).join("transcript").exists());
            }
        }
        let test = &source["tests"][failed];
        assert_eq!(
            test["session"]["transcript"]["kind"], "complete",
            "{source}"
        );
        assert_eq!(test["session"]["transcript"]["format"], 3);
        let path = f
            .path(source["job"]["dir"].as_str().unwrap())
            .join(test["session"]["transcript"]["dir"].as_str().unwrap());
        let meta: Value =
            wire::read::read_json(&fs::read(path.join("meta.json")).unwrap()).unwrap();
        assert_eq!(meta["schema"], 3);
        assert_eq!(
            meta["persistent"],
            serde_json::json!({"session":0,"position":failed})
        );
        assert_eq!(meta["complete"], true);
        let events = fs::read(path.join("events.jsonl")).unwrap();
        let boundary = wire::read::read_json(
            events
                .split(|b| *b == b'\n')
                .rfind(|line| !line.is_empty())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(boundary["kind"], "boundary");
        assert_eq!(
            boundary["unconsumed"],
            test["session"]["persistent"]["unconsumed"]
        );
        for eager in [false, true] {
            let (replay, _) = super::interactor_playback::replay(
                &f,
                &source,
                test["id"].as_str().unwrap(),
                eager,
                0,
            );
            assert_eq!(replay["replay"]["outcome"], "matched");
            assert_eq!(replay["replay"]["judge"]["matches"], true);
        }
        let output = f.run(&["fsck"], &[]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
    }
}

#[test]
fn human_persistent_output_names_members_and_prints_the_shared_summary_once() {
    let f = fixture("persistent", &["accepted", "wa", "accepted"]);
    let output = f.run(&["test"], &[]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let text = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        text.matches("persistent session: 3 cases").count(),
        1,
        "{text}"
    );
    assert!(text.contains("a  OK"), "{text}");
    assert!(text.contains("b  WA"), "{text}");
    let skipped = text
        .lines()
        .find(|line| line.starts_with("c  NOT RUN"))
        .unwrap();
    assert!(skipped.ends_with("session ended"), "{text}");
    assert_eq!(text.matches("shared solution:").count(), 1, "{text}");
    let raw_units = regex::Regex::new(r"\b[0-9]+(?:\.[0-9]+)?\s*(?:ns|us|µs|μs|bytes)\b").unwrap();
    assert!(!raw_units.is_match(&text), "{text}");
}

#[test]
fn solution_playback_refuses_a_persistent_source_after_configuration_becomes_fresh() {
    let f = fixture("persistent", &["accepted", "wa", "accepted"]);
    let source = f.report(1, &[]);
    let problem = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    f.write(
        "problems/A/problem.toml",
        &problem.replace("persistent = true", "persistent = false"),
    );
    for suffix in ["b", "c", "r00000"] {
        let selector = format!("{}/{suffix}", source["job"]["id"].as_str().unwrap());
        rerun::refuse(&f, &["test", "--replay-transcript", &selector, "--json"], 7);
        assert!(fs::read_to_string(f.path("stderr")).unwrap().contains(
            "solution playback is unavailable for persistent sessions: a case depends on earlier cases"
        ));
    }
}

#[test]
fn judge_time_preserves_each_persistent_interactors_local_deadline() {
    for time in [1000, 8000] {
        let f = fixture("persistent", &["accepted"; 3]);
        f.append(
            "problems/A/problem.toml",
            &format!("\n[problem.limits]\ntime_ms={time}\n"),
        );
        f.append(
            "problems/A/problem.toml",
            "\n[config.judge_limits]\ntime='enforce'\nmemory='off'\n",
        );
        let report = f.report(0, &[]);
        assert_membership(&report, &["a", "b", "c"]);
        for test in report["tests"].as_array().unwrap() {
            assert_eq!(
                test["session"]["deadlines"]["solution_us"],
                (time * 1000).to_string()
            );
            assert_eq!(test["session"]["deadlines"]["interactor_us"], "6000000");
        }
        for run in report["executions"].as_array().unwrap() {
            if run["stage"] == "interactor" {
                assert_eq!(run["summary"]["deadline_us"], "6000000");
                assert_eq!(run["over_judge"], serde_json::json!([]));
            }
        }
    }
}
