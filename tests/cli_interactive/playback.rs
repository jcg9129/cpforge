//! Complete playback commands, including diagnostic reduction and delivery.
use super::*;

fn source(f: &Fixture) -> Value {
    f.language("echo", "wa", "accepted", "");
    f.report(1, &[])
}
fn selector(source: &Value, suffix: &str) -> String {
    format!("{}/{suffix}", source["job"]["id"].as_str().unwrap())
}
fn playback(
    f: &Fixture,
    source: &Value,
    suffix: &str,
    code: i32,
    extra: &[&str],
) -> (Value, Output) {
    let selector = selector(source, suffix);
    let mut args = vec!["test", "--replay-transcript", &selector, "--json"];
    args.extend_from_slice(extra);
    let output = f.run(&args, &[]);
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    wire::read::read_document_kind(&output.stdout).unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report["tests"].as_array().unwrap().is_empty());
    assert!(report["fact"].is_null());
    assert!(report["result"]["score"].is_null());
    assert_eq!(report["roles"], serde_json::json!([]));
    assert_eq!(report["replay"]["source"]["job"], source["job"]["id"]);
    assert_eq!(report["replay"]["source"]["test"], "a");
    assert!(serde_json::to_vec(&report["replay"]).unwrap().len() <= 2048);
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
fn script(f: &Fixture, steps: &[&str]) {
    let config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
    let fixture = serde_json::to_string(&fixture_path().to_string_lossy()).unwrap();
    let argv = std::iter::once(fixture.clone())
        .chain(
            steps
                .iter()
                .map(|step| serde_json::to_string(step).unwrap()),
        )
        .collect::<Vec<_>>()
        .join(", ");
    f.write(
        "cpforge.toml",
        &config.replace(
            &format!("argv = [{fixture}, 'session-solution', 'echo']"),
            &format!("argv = [{argv}]"),
        ),
    );
}

#[test]
fn playback_runs_by_test_or_solution_id_and_preserves_current_binary_without_judges() {
    for preserved in [false, true] {
        let f = Fixture::new();
        let original = source(&f);
        let index = original["tests"][0]["solution"].as_u64().unwrap() as usize;
        let run = original["executions"][index]["run"].as_str().unwrap();
        // Playback selects only the retained report; no current tests or judge files are needed.
        fs::remove_file(f.path("problems/A/tests.toml")).unwrap();
        fs::remove_file(f.path("problems/A/interactor.int")).unwrap();
        fs::remove_file(f.path("problems/A/checker.chk")).unwrap();
        if preserved {
            fs::remove_file(f.path("problems/A/main.sol")).unwrap();
        }
        for eager in [false, true] {
            let mut extra = Vec::new();
            if preserved {
                extra.push("--replay-binaries");
            }
            if eager {
                extra.push("--eager");
            }
            let (report, output) =
                playback(&f, &original, if eager { run } else { "a" }, 0, &extra);
            assert_eq!(report["result"]["verdict"], "diagnostic");
            assert_eq!(report["result"]["primary_verdict"], "diagnostic");
            assert_eq!(report["replay"]["outcome"], "matched");
            assert_eq!(report["replay"]["termination_matches"], true);
            assert_eq!(report["replay"]["source"]["run"], run);
            assert_eq!(report["replay"]["eager"], eager);
            let executions = report["executions"].as_array().unwrap();
            assert_eq!(executions.len(), 1);
            assert_eq!(executions[0]["role"]["kind"], "raw");
            let trace = f.run_path(&report, 0).join("transcript");
            let meta: Value =
                serde_json::from_slice(&fs::read(trace.join("meta.json")).unwrap()).unwrap();
            assert_eq!(meta["mode"], "playback");
            assert_eq!(
                fs::read(
                    f.path(report["job"]["dir"].as_str().unwrap())
                        .join("inputs")
                        .join("transcript")
                        .join("meta.json")
                )
                .unwrap(),
                fs::read(
                    f.run_path(&original, 1)
                        .join("transcript")
                        .join("meta.json")
                )
                .unwrap()
            );
            let text = String::from_utf8_lossy(&output.stderr);
            assert!(
                text.contains("transcript playback (diagnostic heuristic)"),
                "{text}"
            );
            assert!(!text.contains("tests passed"), "{text}");
        }
    }
}

#[test]
fn byte_outcomes_and_separate_termination_comparison_choose_exit_status() {
    let hello = [
        "read-exactly:6",
        "write:stdout:1:h",
        "write:stdout:1:e",
        "write:stdout:2:l",
        "write:stdout:1:o",
        "write-hex:stdout:1:0a",
        // Unlike drain-stdin, echo prints nothing once the recorded input is
        // exhausted, so the replayed output can match the source exactly.
        "echo",
    ];
    for (steps, outcome, offset, expected, actual, termination) in [
        (
            [hello.as_slice(), &["exit:7"]].concat(),
            "matched",
            None,
            None,
            None,
            false,
        ),
        (
            vec!["read-exactly:6", "write:stdout:1:x", "write:stdout:20:x"],
            "diverged",
            Some("0"),
            Some(104),
            Some(120),
            true,
        ),
        (
            vec!["read-exactly:6", "write:stdout:1:h"],
            "premature_eof",
            Some("1"),
            Some(101),
            None,
            true,
        ),
        (
            [hello.as_slice(), &["write:stdout:1:x"]].concat(),
            "extra_output",
            Some("6"),
            None,
            Some(120),
            true,
        ),
        (vec!["hold"], "stalled", None, None, None, false),
    ] {
        let f = Fixture::new();
        let original = source(&f);
        script(&f, &steps);
        let (report, _) = playback(&f, &original, "a", 1, &[]);
        let replay = &report["replay"];
        assert_eq!(report["result"]["verdict"], "diagnostic");
        assert_eq!(replay["outcome"], outcome);
        assert_eq!(replay["offset"].as_str(), offset);
        assert_eq!(replay["expected_byte"].as_u64(), expected);
        assert_eq!(replay["actual_byte"].as_u64(), actual);
        assert_eq!(replay["termination_matches"], termination);
        assert_eq!(report["result"]["pre_delivery_exit"]["code"], 1);
    }
}

#[test]
fn failed_solution_build_keeps_source_and_null_diagnostic_fields() {
    let f = Fixture::new();
    let original = source(&f);
    let config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
    f.write(
        "cpforge.toml",
        &config.replacen("build = false", "artifacts = { file = 'solution' }", 1),
    );
    f.append(
        "cpforge.toml",
        "\n[languages.sol.build]\nargv = ['sh', '-c', 'exit 1']\n",
    );
    let (report, _) = playback(&f, &original, "a", 3, &[]);
    assert_eq!(report["result"]["verdict"], "build_failed");
    for field in [
        "outcome",
        "offset",
        "expected_byte",
        "actual_byte",
        "termination_matches",
    ] {
        assert!(report["replay"][field].is_null(), "{field}");
    }
    let execution = report["replay"]["execution"].as_u64().unwrap() as usize;
    assert!(report["executions"][execution]["run"].is_null());
}

#[test]
fn playback_transcript_reservation_refusal_keeps_source_and_null_diagnostics() {
    let f = Fixture::new();
    let original = source(&f);
    let config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
    f.write(
        "cpforge.toml",
        &config.replace(
            "deadline_s = '5s'",
            "deadline_s = '5s'\nstdout_cap = 1024\nstderr_cap = 1024",
        ),
    );
    // Enough for source copies, report and stream allowances, but less than
    // the separately required 69,273,600-byte playback trace reservation.
    f.append("cpforge.toml", "\n[retention]\njob_bytes = '64MiB'\n");
    let (report, _) = playback(&f, &original, "a", 10, &[]);
    assert_eq!(report["result"]["verdict"], "infrastructure");
    let execution = report["replay"]["execution"].as_u64().unwrap() as usize;
    assert_eq!(
        report["executions"][execution]["coverage"]["kind"],
        "not_started"
    );
    assert_eq!(
        report["executions"][execution]["coverage"]["reason"]["kind"],
        "retention_budget"
    );
    for field in [
        "outcome",
        "offset",
        "expected_byte",
        "actual_byte",
        "termination_matches",
    ] {
        assert!(report["replay"][field].is_null(), "{field}");
    }
    assert_eq!(report["replay"]["s_bytes"], "0");
    assert_eq!(report["replay"]["i_bytes"], "0");
    assert_eq!(report["replay"]["transcript"]["kind"], "unavailable");
    assert!(!f.run_path(&report, execution).join("transcript").exists());
    assert!(
        f.path(report["job"]["dir"].as_str().unwrap())
            .join("inputs")
            .join("transcript")
            .join("meta.json")
            .is_file()
    );
}

#[test]
fn playback_events_use_ordinary_run_events_and_a_diagnostic_final_report() {
    let f = Fixture::new();
    let original = source(&f);
    let selector = selector(&original, "a");
    let output = f.run(
        &["test", "--replay-transcript", &selector, "--events=output"],
        &[],
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let events: Vec<Value> = output
        .stdout
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    assert_eq!(
        events
            .iter()
            .filter(|e| e["event"] == "run_started")
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e["event"] == "run_finished")
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .find(|e| e["event"] == "job_finished")
            .unwrap()["verdict"],
        "diagnostic"
    );
    let report = &events.iter().find(|e| e["event"] == "report").unwrap()["report"];
    assert_eq!(report["replay"]["outcome"], "matched");
    assert_eq!(report["tests"], serde_json::json!([]));
    assert!(report["fact"].is_null());
}

#[test]
fn preserved_validated_artifact_runs_after_sources_are_removed() {
    let f = Fixture::new();
    f.language("echo", "wa", "accepted", "");
    let config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
    let fixture = serde_json::to_string(&fixture_path().to_string_lossy()).unwrap();
    f.write(
        "cpforge.toml",
        &config
            .replacen("build = false", "artifacts = { file = 'solution' }", 1)
            .replace(
                &format!("argv = [{fixture}, 'session-solution', 'echo']"),
                "argv = ['{artifact}', 'session-solution', 'echo']",
            ),
    );
    f.append(
        "cpforge.toml",
        "\n[languages.sol.build]\nargv = ['cp', '{sources}', '{artifact}']\n",
    );
    let original = f.report(1, &[]);
    assert_eq!(original["build"]["result"]["kind"], "succeeded");
    for name in ["main.sol", "interactor.int", "checker.chk"] {
        fs::remove_file(f.path("problems/A").join(name)).unwrap();
    }
    let (report, _) = playback(&f, &original, "a", 0, &["--replay-binaries"]);
    assert_eq!(report["executions"].as_array().unwrap().len(), 1);
    assert_eq!(report["replay"]["outcome"], "matched");
    assert!(report["build"].is_null());
    let copy = f
        .path(report["job"]["dir"].as_str().unwrap())
        .join("inputs")
        .join("bin")
        .join("solution")
        .join("solution");
    assert_eq!(fs::read(copy).unwrap(), fs::read(fixture_path()).unwrap());
}

#[test]
fn preserved_captured_solution_corruption_refuses_before_job_admission() {
    let f = Fixture::new();
    let original = source(&f);
    let path = f
        .path(original["job"]["dir"].as_str().unwrap())
        .join("inputs")
        .join("src")
        .join("main.sol");
    let mut bytes = fs::read(&path).unwrap();
    bytes.push(0);
    fs::write(path, bytes).unwrap();
    let selector = selector(&original, "a");
    let sequence = fs::read(f.path(".cpforge/job-seq")).unwrap();
    let output = f.run(
        &[
            "test",
            "--replay-transcript",
            &selector,
            "--replay-binaries",
            "--json",
        ],
        &[],
    );
    assert_eq!(output.status.code(), Some(8), "{output:?}");
    assert_eq!(fs::read(f.path(".cpforge/job-seq")).unwrap(), sequence);
    assert!(String::from_utf8_lossy(&output.stderr).contains("fingerprint mismatch"));
}

fn python_source(f: &Fixture) -> Value {
    f.language("echo", "wa", "accepted", "");
    let config = fs::read_to_string(f.path("cpforge.toml")).unwrap();
    let fixture = serde_json::to_string(&fixture_path().to_string_lossy()).unwrap();
    f.write(
        "cpforge.toml",
        &config.replace(
            &format!("argv = [{fixture}, 'session-solution', 'echo']"),
            "argv = ['python3', '{sources}']",
        ),
    );
    f.write("problems/A/main.sol", "import sys\nfor line in sys.stdin.buffer:\n    sys.stdout.buffer.write(line)\n    sys.stdout.buffer.flush()\n");
    f.report(1, &[])
}

fn solution_spec(f: &Fixture, report: &Value) -> (usize, PathBuf, Value) {
    let index = report["tests"][0]["solution"].as_u64().unwrap() as usize;
    let path = f.run_path(report, index).join("spec.json");
    let spec = wire::read::read_json(&fs::read(&path).unwrap()).unwrap();
    (index, path, spec)
}

fn assert_preserved_refusal(f: &Fixture, source: &Value, code: i32, message: &str) {
    let selector = selector(source, "a");
    let sequence = fs::read(f.path(".cpforge/job-seq")).unwrap();
    let output = f.run(
        &[
            "test",
            "--replay-transcript",
            &selector,
            "--replay-binaries",
            "--json",
        ],
        &[],
    );
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert_eq!(fs::read(f.path(".cpforge/job-seq")).unwrap(), sequence);
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(message),
        "{output:?}"
    );
}

fn make_legacy_spec(f: &Fixture, report: &mut Value) {
    rewrite_spec(f, report, |spec| {
        for field in ["os", "arch"] {
            spec.as_object_mut().unwrap().remove(field);
        }
    });
}

/// Rewrite the selected solution spec and keep every digest consistent, so
/// only the edited evidence (not integrity) decides the outcome.
fn rewrite_spec(f: &Fixture, report: &mut Value, edit: impl FnOnce(&mut Value)) {
    use sha2::{Digest, Sha256};
    let (index, path, mut spec) = solution_spec(f, report);
    edit(&mut spec);
    let digest = persisted_spec_digest(&spec);
    fs::write(path, serde_json::to_vec(&spec).unwrap()).unwrap();
    let record_path = f.run_path(report, index).join("record.json");
    let mut record = wire::read::read_json(&fs::read(&record_path).unwrap()).unwrap();
    record["spec"]["digest"] = digest.clone().into();
    let record_bytes = serde_json::to_vec(&record).unwrap();
    report["executions"][index]["spec"]["digest"] = digest.into();
    report["executions"][index]["record"]["digest"] =
        format!("{:x}", Sha256::digest(&record_bytes)).into();
    fs::write(record_path, record_bytes).unwrap();
    let mut persisted = report.clone();
    persisted.as_object_mut().unwrap().remove("persistence");
    fs::write(
        f.path(report["job"]["dir"].as_str().unwrap())
            .join("report.json"),
        serde_json::to_vec(&persisted).unwrap(),
    )
    .unwrap();
}

#[test]
fn preserved_python_solution_replays_from_its_recorded_host_after_source_removal() {
    let f = Fixture::new();
    let original = python_source(&f);
    let (_, _, spec) = solution_spec(&f, &original);
    assert_eq!(spec["os"], std::env::consts::OS);
    assert_eq!(spec["arch"], std::env::consts::ARCH);
    fs::remove_file(f.path("problems/A/main.sol")).unwrap();
    let (report, _) = playback(&f, &original, "a", 0, &["--replay-binaries"]);
    assert_eq!(report["replay"]["outcome"], "matched");
    assert_eq!(report["replay"]["termination_matches"], true);
    assert_eq!(report["executions"].as_array().unwrap().len(), 1);
    assert!(report["build"].is_null());
}

#[test]
fn preserved_python_foreign_host_and_legacy_specs_refuse_before_admission() {
    let f = Fixture::new();
    let pristine = python_source(&f);
    for field in ["os", "arch"] {
        let mut foreign = pristine.clone();
        rewrite_spec(&f, &mut foreign, |spec| {
            spec[field] = "different-host".into()
        });
        assert_preserved_refusal(&f, &foreign, 7, "OS/architecture does not match");
        let mut host = pristine.clone();
        rewrite_spec(&f, &mut host, |spec| {
            spec[field] = match field {
                "os" => std::env::consts::OS,
                _ => std::env::consts::ARCH,
            }
            .into()
        });
    }
    let mut original = pristine;
    make_legacy_spec(&f, &mut original);
    assert_preserved_refusal(&f, &original, 7, "job predates OS/architecture recording");
}

#[test]
fn preserved_solution_spec_is_bounded_and_digest_verified_before_admission() {
    let f = Fixture::new();
    let original = python_source(&f);
    let (_, path, spec) = solution_spec(&f, &original);
    let mut corrupt = spec.clone();
    corrupt["args"][0] = serde_json::json!({"utf8": "different-source"});
    fs::write(&path, serde_json::to_vec(&corrupt).unwrap()).unwrap();
    assert_preserved_refusal(&f, &original, 8, "spec digest mismatch");
    fs::write(&path, vec![b' '; 256 * 1024 + 1]).unwrap();
    assert_preserved_refusal(&f, &original, 8, "spec exceeds 256 KiB");
    let duplicate = serde_json::to_string(&spec)
        .unwrap()
        .replacen("{", "{\"schema\":1,", 1);
    fs::write(&path, duplicate).unwrap();
    assert_preserved_refusal(&f, &original, 8, "invalid JSON");
}

#[test]
fn legacy_native_solution_still_replays_with_matching_headers() {
    let f = Fixture::new();
    let mut original = source(&f);
    make_legacy_spec(&f, &mut original);
    let (report, _) = playback(&f, &original, "a", 0, &["--replay-binaries"]);
    assert_eq!(report["replay"]["outcome"], "matched");
}

#[test]
fn failing_test_job_colors_only_stderr_and_obeys_explicit_and_auto_choices() {
    let f = Fixture::new();
    f.language("echo", "wa", "accepted", "");
    for (choice, no_color, expected) in [
        ("always", "", true),
        ("always", "1", true),
        ("never", "", false),
        ("auto", "", false),
        ("auto", "1", false),
    ] {
        let output = f.run(
            &["test", "--color", choice, "--json"],
            &[("NO_COLOR", no_color), ("TERM", "xterm")],
        );
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(output.stderr.contains(&0x1b), expected, "{output:?}");
        if expected {
            assert!(String::from_utf8_lossy(&output.stderr).contains("\x1b[31mWA\x1b[0m"));
        }
        assert!(!output.stdout.contains(&0x1b));
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        let persisted = fs::read(
            f.path(report["job"]["dir"].as_str().unwrap())
                .join("report.json"),
        )
        .unwrap();
        assert!(!persisted.contains(&0x1b));
    }
}
