//! Selector and untrusted-source checks against real retained session reports.
use super::*;
use cpforge::storage::transcripts::{self, Origin};

fn selector(report: &Value, suffix: &str) -> String {
    format!("{}/{suffix}", report["job"]["id"].as_str().unwrap())
}
fn load(
    f: &Fixture,
    report: &Value,
    suffix: &str,
) -> Result<Box<transcripts::Source>, transcripts::Error> {
    transcripts::load_test(&f.0, "local:A", &selector(report, suffix))
}
fn refuses(f: &Fixture, report: &Value, suffix: &str, code: i32) {
    let before = fs::read(f.path(".cpforge/job-seq")).unwrap();
    let selector = selector(report, suffix);
    let out = f.run(&["test", "--replay-transcript", &selector, "--json"], &[]);
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    assert_eq!(fs::read(f.path(".cpforge/job-seq")).unwrap(), before);
}

fn solution_run(report: &Value, index: usize) -> &str {
    let execution = report["tests"][index]["solution"].as_u64().unwrap() as usize;
    report["executions"][execution]["run"].as_str().unwrap()
}

#[test]
fn retained_failed_session_resolves_by_test_or_solution_run() {
    let f = Fixture::new();
    f.language("echo", "wa", "accepted", "");
    let report = f.report(1, &[]);
    let by_test = load(&f, &report, "a").unwrap();
    let run = solution_run(&report, 0);
    let by_run = load(&f, &report, run).unwrap();
    assert_eq!(by_test.origin, by_run.origin);
    assert_eq!(by_test.transcript.digest(), by_run.transcript.digest());
    assert_eq!(
        by_test.origin,
        Origin::Job {
            job: report["job"]["id"].as_str().unwrap().into(),
            test: "a".into(),
            run: run.into(),
        }
    );
    assert_eq!(load(&f, &report, "missing").unwrap_err().exit_code(), 7);
    assert_eq!(
        transcripts::load_test(&f.0, "local:B", &selector(&report, "a"))
            .unwrap_err()
            .exit_code(),
        7
    );
    let job = f.path(report["job"]["dir"].as_str().unwrap());
    fs::remove_dir_all(job).unwrap();
    assert_eq!(load(&f, &report, "a").unwrap_err().exit_code(), 7);
    // The verified value owns all four source files independently of retention.
    assert_eq!(by_test.transcript.digest(), by_run.transcript.digest());
}

#[test]
fn repeated_test_ids_remain_ambiguous_when_only_one_trace_is_retained() {
    let f = Fixture::new();
    f.language("echo", "wa", "accepted", "");
    let output = f.run(&["test", "--case", "a", "--case", "a", "--json"], &[]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let runs = [solution_run(&report, 0), solution_run(&report, 1)];
    for run in runs {
        assert!(load(&f, &report, run).is_ok());
    }
    let trace = report["tests"][0]["session"]["transcript"]["dir"]
        .as_str()
        .unwrap();
    let trace = trace.split('/').fold(
        f.path(report["job"]["dir"].as_str().unwrap()),
        |path, part| path.join(part),
    );
    fs::remove_dir_all(trace).unwrap();
    let error = load(&f, &report, "a").unwrap_err();
    assert_eq!(error.exit_code(), 7);
    for run in runs {
        assert!(error.to_string().contains(run), "{error}");
    }
    refuses(&f, &report, "a", 7);
    assert_eq!(load(&f, &report, runs[0]).unwrap_err().exit_code(), 7);
    assert!(load(&f, &report, runs[1]).is_ok());
}

#[test]
fn source_eligibility_precedes_payload_opening_and_malformed_payload_is_workspace_error() {
    for (scenario, code) in [("accepted", 0), ("chatty-wa", 1)] {
        let f = Fixture::new();
        f.language("echo", scenario, "accepted", "");
        let report = f.report(code, &[]);
        assert_eq!(load(&f, &report, "a").unwrap_err().exit_code(), 7);
    }
    let f = Fixture::new();
    f.language("echo", "wa", "accepted", "");
    let report = f.report(1, &[]);
    let trace = f.run_path(&report, 1).join("transcript");
    let path = trace.join("meta.json");
    let original = fs::read(&path).unwrap();
    let mut meta: Value = serde_json::from_slice(&original).unwrap();
    for (field, value, code) in [
        ("schema", Value::from(1), 7),
        ("mode", Value::from("playback"), 7),
        ("complete", Value::from(false), 7),
        ("s_sha256", Value::from("0".repeat(64)), 8),
        ("extra", Value::Null, 8),
    ] {
        meta[field] = value;
        fs::write(&path, serde_json::to_vec(&meta).unwrap()).unwrap();
        assert_eq!(
            load(&f, &report, "a").unwrap_err().exit_code(),
            code,
            "{field}"
        );
        refuses(&f, &report, "a", i32::from(code));
        meta = serde_json::from_slice(&original).unwrap();
    }
    fs::write(&path, &original).unwrap();
    fs::remove_file(trace.join("i_to_s.bin")).unwrap();
    assert_eq!(load(&f, &report, "a").unwrap_err().exit_code(), 7);
}

#[test]
fn authoritative_failed_gapped_and_removed_statuses_refuse_even_with_complete_payloads() {
    let f = Fixture::new();
    f.language("echo", "wa", "accepted", "");
    let report = f.report(1, &[]);
    let path = f
        .path(report["job"]["dir"].as_str().unwrap())
        .join("report.json");
    let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let directory = original["tests"][0]["session"]["transcript"]["dir"]
        .as_str()
        .unwrap();
    for status in [
        serde_json::json!({"kind":"failed","format":2,"error":"write failed","at_offset":"0"}),
        serde_json::json!({"kind":"gapped","format":2,"dir":directory,"gaps":1,"dropped_records":"1","dropped_bytes":"0"}),
        serde_json::json!({"kind":"removed","format":null}),
        serde_json::json!({"kind":"complete","format":1,"dir":directory}),
    ] {
        let mut changed = original.clone();
        changed["tests"][0]["session"]["transcript"] = status;
        fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
        assert_eq!(load(&f, &report, "a").unwrap_err().exit_code(), 7);
    }
    fs::write(&path, serde_json::to_vec(&original).unwrap()).unwrap();
    assert!(load(&f, &report, "a").is_ok());
}

#[test]
fn direct_sessions_have_no_eligible_playback_transcript() {
    let f = Fixture::new();
    f.language("echo", "wa", "accepted", "");
    f.problem("interactor", "", "mode = 'direct'");
    let report = f.report(1, &[]);
    assert_eq!(report["tests"][0]["session"]["mode"], "direct");
    assert_eq!(load(&f, &report, "a").unwrap_err().exit_code(), 7);
}

#[test]
fn source_checks_finalized_solution_and_interactor_status_against_session_facts() {
    let f = Fixture::new();
    f.language("echo", "wa", "accepted", "");
    let report = f.report(1, &[]);
    let path = f
        .path(report["job"]["dir"].as_str().unwrap())
        .join("report.json");
    let original: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let solution = original["tests"][0]["solution"].as_u64().unwrap() as usize;
    let interactor = original["tests"][0]["judges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|judge| judge["role"] == "interactor")
        .unwrap()["execution"]
        .as_u64()
        .unwrap() as usize;
    for index in [solution, interactor] {
        let mut changed = original.clone();
        changed["executions"][index]["summary"]["execution"]["status"] =
            serde_json::json!({"kind":"exited","code":99,"ntstatus":null});
        fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
        let error = load(&f, &report, "a").unwrap_err();
        assert_eq!(error.exit_code(), 8);
        assert!(
            error.to_string().contains("finalized root status"),
            "{error}"
        );
    }
    let mut changed = original.clone();
    let other_run = original["executions"][solution]["run"].as_str().unwrap();
    changed["tests"][0]["session"]["transcript"]["dir"] = format!("{other_run}/transcript").into();
    fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
    let error = load(&f, &report, "a").unwrap_err();
    assert_eq!(error.exit_code(), 8);
    assert!(
        error.to_string().contains("selected interactor run"),
        "{error}"
    );
}

#[test]
fn source_payload_links_are_workspace_errors() {
    use std::os::unix::fs::symlink;

    let f = Fixture::new();
    f.language("echo", "wa", "accepted", "");
    let report = f.report(1, &[]);
    let directory = report["tests"][0]["session"]["transcript"]["dir"]
        .as_str()
        .unwrap()
        .split('/')
        .fold(
            f.path(report["job"]["dir"].as_str().unwrap()),
            |path, part| path.join(part),
        );
    for name in ["meta.json", "events.jsonl", "s_to_i.bin", "i_to_s.bin"] {
        let path = directory.join(name);
        let retained = directory.join("retained-file");
        fs::rename(&path, &retained).unwrap();
        symlink("retained-file", &path).unwrap();
        assert_eq!(load(&f, &report, "a").unwrap_err().exit_code(), 8);
        fs::remove_file(&path).unwrap();
        fs::rename(&retained, &path).unwrap();
    }
    assert!(load(&f, &report, "a").is_ok());
}

#[test]
fn unadmitted_occurrence_refuses_without_preventing_another_source_selection() {
    let f = Fixture::new();
    f.language("echo", "wa", "accepted", "");
    f.problem(
        "interactor",
        "validator = { sources = ['validator.val'], language = 'val', profile = 'simple' }",
        "",
    );
    let config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
    let fixture = serde_json::to_string(&fixture_path().to_string_lossy()).unwrap();
    let code = serde_json::to_string("import pathlib,sys;sys.exit(0 if pathlib.Path(sys.argv[1]).read_bytes()==b'input\\n' else 1)").unwrap();
    f.write(
        "cpforge.toml",
        &config.replace(
            &format!("argv = [{fixture}, 'judge', 'validator', 'accepted']"),
            &format!("argv = ['python3', '-c', {code}]"),
        ),
    );
    f.append("problems/A/tests.toml", "\n[[test]]\nid='b'\ninput='tests/b.in'\nanswer='tests/b.ans'\norigin='custom'\nenabled=true\n");
    f.write("problems/A/tests/a.in", "invalid\n");
    f.write("problems/A/tests/b.in", "input\n");
    f.write("problems/A/tests/b.ans", "answer\n");
    let report = f.report(5, &[]);
    assert!(report["tests"][0]["session"].is_null());
    let error = load(&f, &report, "a").unwrap_err();
    assert_eq!(error.exit_code(), 7);
    assert!(
        error.to_string().contains("no admitted solution run"),
        "{error}"
    );
    let second_run = solution_run(&report, 1);
    assert!(load(&f, &report, "b").is_ok());
    assert!(load(&f, &report, second_run).is_ok());
    let selector = selector(&report, "a");
    let out = f.run(&["test", "--replay-transcript", &selector, "--json"], &[]);
    assert_eq!(out.status.code(), Some(7), "{out:?}");
    let repeated = f.run(&["test", "--case", "a", "--case", "a", "--json"], &[]);
    assert_eq!(repeated.status.code(), Some(5), "{repeated:?}");
    let report: Value = serde_json::from_slice(&repeated.stdout).unwrap();
    let error = load(&f, &report, "a").unwrap_err();
    assert_eq!(error.exit_code(), 7);
    assert!(error.to_string().contains("ambiguous"), "{error}");
    assert!(
        error.to_string().contains("2 session occurrence(s)"),
        "{error}"
    );
}

#[test]
fn suffix_collision_between_test_id_and_another_solution_run_refuses_before_admission() {
    let f = Fixture::new();
    f.language("echo", "wa", "accepted", "");
    let catalog = fs::read_to_string(f.path("problems/A/tests.toml")).unwrap();
    f.write(
        "problems/A/tests.toml",
        &catalog.replace("id = 'a'", "id = 'r00002'"),
    );
    f.append("problems/A/tests.toml", "\n[[test]]\nid='b'\ninput='tests/b.in'\nanswer='tests/b.ans'\norigin='custom'\nenabled=true\n");
    f.write("problems/A/tests/b.in", "input\n");
    f.write("problems/A/tests/b.ans", "answer\n");
    let report = f.report(1, &[]);
    let error = load(&f, &report, "r00002").unwrap_err();
    assert_eq!(error.exit_code(), 7);
    for run in ["r00000", "r00002"] {
        assert!(error.to_string().contains(run), "{error}");
    }
    refuses(&f, &report, "r00002", 7);
    for suffix in ["r00000", "b"] {
        let selector = selector(&report, suffix);
        let out = f.run(&["test", "--replay-transcript", &selector, "--json"], &[]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        let replay: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            replay["replay"]["source"]["run"],
            if suffix == "b" { "r00002" } else { "r00000" }
        );
    }
}
