//! Replay only the current interactor, preserving its input and judging policy.
use super::*;

fn original(f: &Fixture) -> Value {
    f.language("echo", "wa", "accepted", "");
    f.report(1, &[])
}
pub(super) fn replay(
    f: &Fixture,
    source: &Value,
    suffix: &str,
    eager: bool,
    code: i32,
) -> (Value, Output) {
    let selector = format!("{}/{suffix}", source["job"]["id"].as_str().unwrap());
    let mut args = vec![
        "interactor-test",
        "--replay-transcript",
        &selector,
        "--json",
    ];
    if eager {
        args.push("--eager");
    }
    let output = f.run(&args, &[]);
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    let report: Value = wire::read::read_json(&output.stdout).unwrap();
    assert_eq!(report["schema"], 2);
    let mut retained = report.clone();
    retained.as_object_mut().unwrap().remove("persistence");
    wire::read::read_document_kind(&serde_json::to_vec(&retained).unwrap()).unwrap();
    assert_eq!(report["tests"], serde_json::json!([]));
    assert!(report["fact"].is_null());
    assert_eq!(report["replay"]["side"], "interactor");
    (report, output)
}

#[test]
fn matched_paced_and_eager_replays_select_test_or_interactor_run_and_use_fresh_paths() {
    let f = Fixture::new();
    let source = original(&f);
    let index = source["tests"][0]["judges"][0]["execution"]
        .as_u64()
        .unwrap() as usize;
    let run = source["executions"][index]["run"].as_str().unwrap();
    // Only frozen input/answer and the current interactor are needed.
    fs::remove_file(f.path("problems/A/main.sol")).unwrap();
    fs::remove_file(f.path("problems/A/tests/a.in")).unwrap();
    fs::remove_file(f.path("problems/A/tests/a.ans")).unwrap();
    for eager in [false, true] {
        let (report, output) = replay(&f, &source, if eager { run } else { "a" }, eager, 0);
        assert_eq!(report["result"]["verdict"], "diagnostic");
        assert_eq!(report["replay"]["outcome"], "matched");
        assert_eq!(report["replay"]["termination_matches"], true);
        assert_eq!(report["replay"]["judge"]["matches"], true);
        assert_eq!(report["replay"]["judge"]["recorded"]["kind"], "rejected");
        let execution = report["replay"]["execution"].as_u64().unwrap() as usize;
        assert_eq!(
            report["executions"][execution]["role"],
            serde_json::json!({"kind":"interactor","test":"a"})
        );
        assert_ne!(report["job"]["id"], source["job"]["id"]);
        let meta: Value = serde_json::from_slice(
            &fs::read(f.run_path(&report, execution).join("transcript/meta.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(meta["mode"], "playback");
        assert_eq!(meta["side"], "interactor");
        assert_eq!(meta["complete"], true);
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("transcript playback (interactor, diagnostic heuristic)")
        );
    }
}

#[test]
fn changed_verdict_is_a_judge_mismatch_even_when_output_matches() {
    for original_passed in [false, true] {
        let f = Fixture::new();
        let source = if original_passed {
            // The checker makes this a failed session while I itself passes.
            f.language("echo", "accepted", "wa", "");
            f.problem("interactor+checker", "", "");
            f.report(1, &[])
        } else {
            original(&f)
        };
        f.language(
            "echo",
            if original_passed { "wa" } else { "accepted" },
            "accepted",
            "",
        );
        let (report, _) = replay(&f, &source, "a", false, 1);
        assert_eq!(report["replay"]["outcome"], "matched");
        assert_eq!(
            report["replay"]["judge"]["actual"]["kind"],
            if original_passed {
                "rejected"
            } else {
                "passed"
            }
        );
        assert_eq!(report["replay"]["judge"]["matches"], false);
        assert_eq!(report["replay"]["termination_matches"], false);
    }
}

#[test]
fn changed_interactor_bytes_report_the_first_output_offset() {
    let f = Fixture::new();
    let source = original(&f);
    let config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
    let fixture = serde_json::to_string(&fixture_path().to_string_lossy()).unwrap();
    f.write(
        "cpforge.toml",
        &config.replace(
            &format!("argv = [{fixture}, 'judge', 'interactor', 'wa']"),
            "argv = ['python3', '{source}']",
        ),
    );
    f.write("problems/A/interactor.int", "import sys,pathlib\nassert pathlib.Path(sys.argv[1]).read_text() == 'input\\n'\nassert pathlib.Path(sys.argv[2]).read_bytes() == b''\nassert pathlib.Path(sys.argv[3]).read_text() == 'answer\\n'\nprint('helxo',flush=True)\nsys.stdin.read()\npathlib.Path(sys.argv[4]).write_text(\"<result outcome='wrong-answer'/>\")\nsys.exit(1)\n");
    let (report, _) = replay(&f, &source, "a", false, 1);
    assert_eq!(report["replay"]["outcome"], "diverged");
    assert_eq!(report["replay"]["offset"], "3");
    assert_eq!(report["replay"]["expected_byte"], u64::from(b'l'));
    assert_eq!(report["replay"]["actual_byte"], u64::from(b'x'));
}

#[test]
fn missing_recorded_input_refuses_before_admission_and_case_selection_conflicts() {
    let f = Fixture::new();
    let source = original(&f);
    fs::remove_file(
        f.path(source["job"]["dir"].as_str().unwrap())
            .join("inputs/a.in"),
    )
    .unwrap();
    let selector = format!("{}/a", source["job"]["id"].as_str().unwrap());
    let before = fs::read_dir(f.path(".cpforge/runs")).unwrap().count();
    let output = f.run(&["interactor-test", "--replay-transcript", &selector], &[]);
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("interactor playback needs the recorded test input")
    );
    assert_eq!(
        fs::read_dir(f.path(".cpforge/runs")).unwrap().count(),
        before
    );
    for extra in [
        vec!["--case", "a"],
        vec!["--rerun", "x"],
        vec!["--jobs", "2"],
        vec!["--watch"],
        vec!["--replay-binaries"],
    ] {
        let mut args = vec!["interactor-test", "--replay-transcript", &selector];
        args.extend(extra);
        assert_eq!(f.run(&args, &[]).status.code(), Some(2));
    }
    assert_eq!(
        f.run(&["interactor-test", "--eager"], &[]).status.code(),
        Some(2)
    );
}

#[test]
fn repeated_test_selector_is_ambiguous_but_interactor_run_selects_one_occurrence() {
    let f = Fixture::new();
    f.language("echo", "wa", "accepted", "");
    let output = f.run(&["test", "--json", "--case", "a", "--case", "a"], &[]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let source: Value = serde_json::from_slice(&output.stdout).unwrap();
    let selector = format!("{}/a", source["job"]["id"].as_str().unwrap());
    let output = f.run(&["interactor-test", "--replay-transcript", &selector], &[]);
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("ambiguous"));
    let index = source["tests"][1]["judges"][0]["execution"]
        .as_u64()
        .unwrap() as usize;
    let run = source["executions"][index]["run"].as_str().unwrap();
    assert_eq!(
        replay(&f, &source, run, false, 0).0["replay"]["judge"]["matches"],
        true
    );
}
