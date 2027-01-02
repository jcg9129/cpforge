//! Structural maxima use the field maxima in §3.2, including token slots at
//! 32 bytes. This deliberately over-approximates today's shorter enum tokens.
//! The same ordered writer encodes these and the actual engine fixtures below.
use super::*;
use crate::{jobs::engine as e, report as r, supervisor as p};
use std::path::PathBuf;
use std::time::Duration;

fn tok() -> Value {
    s("x".repeat(32))
}
fn txt() -> Value {
    s("\"".repeat(129))
} // exactly 260 serialized bytes
fn max_native(cap: usize, binary: bool) -> Value {
    let bytes = vec![if binary { 0xff } else { b'"' }; cap];
    obj([
        ("head", native::ns(&bytes)),
        ("len", u(u64::MAX)),
        ("truncated", b(true)),
        ("sha256", hex(&[0xff; 32])),
    ])
}
fn repeated(value: &Value, n: usize) -> Value {
    Value::Array(vec![value.clone(); n])
}
fn max_cause() -> Value {
    obj([
        ("kind", s("capture_loss")),
        ("stream", tok()),
        ("loss", tok()),
    ])
}
fn max_class() -> Value {
    obj([
        ("kind", s("infrastructure")),
        ("causes", repeated(&max_cause(), 8)),
        ("causes_dropped", n(u32::MAX)),
    ])
}
fn max_signal() -> Value {
    obj([
        ("kind", s("signal")),
        ("signal", i(i32::MIN)),
        ("name", tok()),
        ("core_dumped", b(false)),
    ])
}
fn max_status() -> Value {
    obj([
        ("kind", s("exited")),
        ("code", i(i32::MIN)),
        ("ntstatus", tok()),
    ])
}
fn max_trigger() -> Value {
    obj([("kind", s("output_budget")), ("stream", tok())])
}
fn max_violation() -> Value {
    obj([
        ("kind", s("output_budget")),
        ("stream", tok()),
        ("offset", u(u64::MAX)),
    ])
}
fn max_cleanup() -> Value {
    obj([("kind", s("unverified")), ("reason", tok())])
}
fn max_execution() -> Value {
    obj([
        ("kind", s("started")),
        ("status", max_status()),
        ("stop_trigger", max_trigger()),
        ("enforced_at_us", u(u64::MAX)),
        ("violations", repeated(&max_violation(), 3)),
        ("cleanup", max_cleanup()),
        ("kill_attempts", n(u32::MAX)),
    ])
}
fn max_loss() -> Value {
    obj([("kind", s("write_error")), ("os_error", i(i32::MIN))])
}
fn max_stream() -> Value {
    obj([
        ("observed", u(u64::MAX)),
        ("stored", u(u64::MAX)),
        ("forwarded", u(u64::MAX)),
        ("eof", b(false)),
        ("complete", b(false)),
        ("exceeded_at", u(u64::MAX)),
        ("losses", repeated(&max_loss(), 6)),
        ("file", s("r99999/out/stdout")),
    ])
}
fn max_measurement() -> Value {
    obj([
        ("kind", tok()),
        ("value", u(u64::MAX)),
        ("unit", tok()),
        ("scope", tok()),
        ("aggregation", tok()),
        ("completeness", tok()),
        ("method", s("x".repeat(34))),
        ("reason", tok()),
        ("sampling", Value::Null),
    ])
}
fn max_sampling() -> Value {
    obj([
        ("interval_us", u(u64::MAX)),
        ("samples", u(u64::MAX)),
        ("incomplete_samples", u(u64::MAX)),
    ])
}
fn max_sampled_measurement() -> Value {
    let mut measurement = max_measurement();
    replace(&mut measurement, "sampling", max_sampling());
    measurement
}
fn max_oom_note() -> Value {
    obj([
        ("kind", tok()),
        ("count", u(u64::MAX)),
        ("oom", u(u64::MAX)),
    ])
}
fn max_limit() -> Value {
    obj([
        ("kind", tok()),
        ("configured", u(u64::MAX)),
        ("installed", u(u64::MAX)),
        ("mechanism", tok()),
        ("effective_soft", u(u64::MAX)),
        ("effective_hard", u(u64::MAX)),
        ("swap", tok()),
        ("outer", obj([("kind", s("known")), ("bytes", u(u64::MAX))])),
        ("normalised", u(u64::MAX)),
        ("inherited_soft", u(u64::MAX)),
        ("inherited_hard", u(u64::MAX)),
    ])
}
fn max_timing() -> Value {
    obj([
        ("setup_us", u(u64::MAX)),
        ("wall_us", u(u64::MAX)),
        ("observer", tok()),
    ])
}
fn max_summary() -> Value {
    obj([
        ("class", max_class()),
        ("execution", max_execution()),
        ("timing", max_timing()),
        ("deadline_us", u(u64::MAX)),
        ("stdout", max_stream()),
        ("stderr", max_stream()),
        (
            "measurements",
            Value::Array(
                std::iter::once(max_sampled_measurement())
                    .chain(std::iter::repeat_with(max_measurement).take(5))
                    .collect(),
            ),
        ),
        ("limits", repeated(&max_limit(), 4)),
        ("supervisor_errors", repeated(&tok(), 8)),
        (
            "notes",
            Value::Array(
                std::iter::once(max_oom_note())
                    .chain(std::iter::once(obj([
                        ("kind", s("pids_limit_hit")),
                        ("count", u(u64::MAX)),
                        ("scope", s("hierarchical")),
                        ("provisional", b(false)),
                    ])))
                    .chain(std::iter::repeat_with(tok).take(14))
                    .collect(),
            ),
        ),
        ("notes_dropped", n(u32::MAX)),
        ("cwd_overflow_bytes", u(u64::MAX)),
        (
            "cpu_limit",
            obj([("signal", i(i32::MIN)), ("cpu_us", u(u64::MAX))]),
        ),
    ])
}
fn max_persist() -> Value {
    obj([
        ("kind", s("io")),
        ("os_error", i(i32::MIN)),
        ("message", txt()),
    ])
}
fn max_reference() -> Value {
    obj([
        ("digest", hex(&[0xff; 32])),
        ("path", s("r99999/record.json")),
        ("error", max_persist()),
    ])
}
fn max_role() -> Value {
    obj([
        ("kind", s("hook")),
        ("name", s("x".repeat(64))),
        ("trigger", tok()),
    ])
}
fn max_coverage() -> Value {
    obj([
        ("kind", s("not_started")),
        (
            "reason",
            obj([
                ("kind", s("create_failed")),
                ("api", tok()),
                ("os_error", i(i32::MIN)),
            ]),
        ),
    ])
}
fn max_entry(binary: bool) -> Value {
    obj([
        ("index", n(u32::MAX)),
        ("stage", tok()),
        ("role", max_role()),
        ("coverage", max_coverage()),
        ("run", s("r99999")),
        ("program", max_native(256, binary)),
        ("spec", max_reference()),
        ("record", max_reference()),
        ("summary", max_summary()),
        ("class", Value::Null),
        ("invariant", tok()),
    ])
}
fn max_aggregate() -> Value {
    obj([
        ("test", s("x".repeat(64))),
        ("iterations", n(u32::MAX)),
        ("succeeded", n(u32::MAX)),
        (
            "wall_us",
            obj([
                ("min", u(u64::MAX)),
                ("median", u(u64::MAX)),
                ("max", u(u64::MAX)),
            ]),
        ),
    ])
}
fn max_warning(binary: bool) -> Value {
    obj([
        ("kind", s("recovery")),
        ("paths", n(u32::MAX)),
        ("first", max_native(128, binary)),
        ("message", txt()),
    ])
}
fn max_hook() -> Value {
    obj([
        ("name", s("x".repeat(64))),
        ("trigger", tok()),
        ("execution", n(u32::MAX)),
        (
            "outcome",
            obj([("kind", s("internal_error")), ("invariant", tok())]),
        ),
    ])
}
fn max_capture(binary: bool) -> Value {
    obj([
        (
            "check",
            obj([("kind", s("unchecked")), ("reasons", repeated(&tok(), 4))]),
        ),
        ("sources", repeated(&max_native(128, binary), 16)),
        ("sources_dropped", n(u32::MAX)),
        ("support_files", repeated(&max_native(128, binary), 16)),
        ("support_files_dropped", n(u32::MAX)),
        (
            "counts",
            obj([("sources", n(u32::MAX)), ("support_files", n(u32::MAX))]),
        ),
        ("bytes", u(u64::MAX)),
        ("lists_sha256", hex(&[0xff; 32])),
        ("manifest", s("inputs/capture.json")),
    ])
}
fn max_build(binary: bool) -> Value {
    obj([
        ("execution", n(u32::MAX)),
        ("build_id", s("b99999")),
        (
            "cache",
            obj([
                ("hit", b(false)),
                ("key", s("f".repeat(64))),
                ("source_job", Value::Null),
            ]),
        ),
        ("artifact_digest", Value::Null),
        ("output_root", s("builds/b99999")),
        (
            "result",
            obj([
                ("kind", s("failed")),
                (
                    "cause",
                    obj([
                        ("kind", s("missing_output")),
                        ("names", repeated(&max_native(128, binary), 16)),
                        ("names_dropped", n(u32::MAX)),
                    ]),
                ),
            ]),
        ),
        ("artifacts", Value::Array(vec![])),
        ("artifacts_dropped", n(0)),
    ])
}
fn max_diagnostic(binary: bool) -> Value {
    obj([
        ("file", max_native(256, binary)),
        ("key", txt()),
        ("line", n(u32::MAX)),
        ("col", n(u32::MAX)),
        ("message", txt()),
    ])
}
fn max_test(class: Value, check: Value) -> Value {
    obj([
        ("id", s("x".repeat(64))),
        ("solution", n(u32::MAX)),
        ("passes", Value::Null),
        ("origin", tok()),
        ("answer", tok()),
        ("input_sha256", hex(&[0xff; 32])),
        ("answer_sha256", hex(&[0xff; 32])),
        (
            "executions",
            obj([("first", n(u32::MAX)), ("count", n(u32::MAX))]),
        ),
        ("class", class),
        ("check", check),
        ("diagnostic", b(false)),
        (
            "verdict",
            obj([("kind", s("internal_error")), ("invariant", tok())]),
        ),
        ("score", Value::Null),
        ("validation", Value::Null),
        ("judges", Value::Array(vec![])),
        ("session", Value::Null),
        ("rerun", Value::Null),
        ("check_override", Value::Null),
        ("output_file", Value::Null),
    ])
}
fn max_diag_check() -> Value {
    let mut fields = vec![
        ("kind", s("failed")),
        ("fail", s("wrong_answer")),
        ("reason", tok()),
        ("diag", Value::Null),
    ];
    // Replace with the longest valid JSON object of exactly the reserved size;
    // this tests the reservation even if current diagnostics use less of it.
    fields[3].1 = obj([("reserved", s("x".repeat(2033)))]); // 2048 bytes
    assert_eq!(encode(&fields[3].1).len(), 2048);
    Value::Object(fields)
}

fn maximal_file_io() -> r::FileIo {
    r::FileIo {
        input: Some(crate::names::PortableComponent::new(format!("{}a", "é".repeat(127))).unwrap()),
        output: Some(
            crate::names::PortableComponent::new(format!("{}b", "é".repeat(127))).unwrap(),
        ),
    }
}
#[test]
fn file_io_structural_maxima_and_ten_thousand_entries_fit_the_shape_formula() {
    let config = maximal_file_io();
    let io = super::io::config(&config).unwrap();
    assert_eq!(encode(&io).len() + 6, 562);
    let collected = super::io::output_file(&r::OutputFile::Collected {
        bytes: u64::MAX,
        sha256: [0xff; 32],
        path: "r99999/out/output".into(),
    })
    .unwrap();
    assert!(encode(&collected).len() + 15 <= 190);
    let mut check = max_diag_check();
    replace(
        &mut check,
        "diag",
        obj([("reserved", s(format!("{}x", "\"".repeat(1016))))]),
    );
    let mut test = max_test(max_signal(), check);
    replace(&mut test, "output_file", collected);
    let class = run::class(&r::RunClass::OutputBudget {
        streams: r::BudgetStreams {
            stdout: true,
            stderr: true,
            output_file: true,
        },
    })
    .unwrap();
    assert!(encode(&class).len() <= 204);
    let vector = obj([("io", io.clone()), ("test", test.clone()), ("class", class)]);
    assert_eq!(
        encode(&vector),
        include_bytes!("fixtures/file_io_size_vectors.json")
    );
    let shape = ReportShape {
        output_file: true,
        ..ReportShape::default()
    };
    assert!(encode(&test).len() < shape.test_bound().unwrap());
    for binary in [false, true] {
        let mut header = max_header(binary);
        let Value::Object(fields) = &mut header else {
            unreachable!()
        };
        let target = &mut fields
            .iter_mut()
            .find(|(key, _)| *key == "target")
            .unwrap()
            .1;
        replace(target, "io", io.clone());
        let actual = encode(&header).len()
            + 10_000
                * (encode(&max_entry(binary)).len()
                    + encode(&test).len()
                    + encode(&max_aggregate()).len())
            + 3 * 9999;
        assert!(actual <= shaped_report_bound(10_000, 10_000, 10_000, shape).unwrap());
    }
}
fn replace(v: &mut Value, key: &str, value: Value) {
    let Value::Object(fields) = v else {
        panic!("object")
    };
    fields.iter_mut().find(|(name, _)| *name == key).unwrap().1 = value;
}
fn max_header(binary: bool) -> Value {
    let report = tests::passing();
    let mut value = super::report_value(
        &report,
        Some(&ReportPersistence::Failed {
            error: e::PersistError::Io {
                os_error: Some(i32::MIN),
            },
            message: "\"".repeat(129),
        }),
    )
    .unwrap();
    replace(&mut value, "workspace", max_native(1024, binary));
    replace(
        &mut value,
        "problem",
        obj([
            ("identity", s(format!("local:{}", "x".repeat(64)))),
            ("name", s("x".repeat(64))),
            ("kind", txt()),
            ("dir", s("x".repeat(75))),
        ]),
    );
    let mut dec_fields = vec![("kind", s("float"))];
    for key in [
        "abs",
        "rel",
        "rel_base",
        "combine",
        "ulps",
        "int_exact",
        "reserved_a",
        "reserved_b",
    ] {
        dec_fields.push((
            key,
            obj([("text", s("x".repeat(32))), ("bits", s("f".repeat(16)))]),
        ));
    }
    replace(
        &mut value,
        "target",
        obj([
            ("kind", s("program")),
            ("pattern", Value::Null),
            ("name", s("x".repeat(64))),
            ("language", s("x".repeat(64))),
            ("profile", s("x".repeat(64))),
            ("debug", Value::Null),
            ("build_free", b(false)),
            ("compare", Value::Object(dec_fields)),
            ("check", max_check_config()),
            ("io", Value::Null),
            (
                "run_deadline",
                obj([("us", u(u64::MAX)), ("source", tok())]),
            ),
            (
                "published_limits",
                obj([("time_ms", n(u32::MAX)), ("memory_bytes", u(u64::MAX))]),
            ),
            ("local_limits", repeated(&max_limit(), 4)),
        ]),
    );
    replace(&mut value, "capture", max_capture(binary));
    replace(
        &mut value,
        "fingerprints",
        obj([
            ("source", hex(&[0xff; 32])),
            ("tests", hex(&[0xff; 32])),
            ("judge", hex(&[0xff; 32])),
        ]),
    );
    replace(&mut value, "build", max_build(binary));
    let roles: Vec<_> = [
        crate::report::RoleName::Checker,
        crate::report::RoleName::Validator,
        crate::report::RoleName::Interactor,
    ]
    .into_iter()
    .map(|name| {
        let mut role = super::roles_tests::maximal_role(if binary { 0xff } else { b'"' });
        role.role = name;
        role
    })
    .collect();
    replace(
        &mut value,
        "roles",
        super::roles::roles(&roles, false).unwrap(),
    );
    replace(&mut value, "executions", Value::Array(vec![]));
    replace(&mut value, "tests", Value::Array(vec![]));
    replace(&mut value, "aggregates", Value::Array(vec![]));
    let mut result = super::schema::result(&report.result, &report.details).unwrap();
    replace(&mut result, "verdict", tok());
    replace(&mut result, "primary_verdict", tok());
    replace(&mut result, "partial", b(false));
    replace(
        &mut result,
        "cancellation",
        obj([
            ("requested_at_us", u(u64::MAX)),
            ("source", tok()),
            ("phase", tok()),
        ]),
    );
    replace(
        &mut result,
        "pre_delivery_exit",
        obj([("code", i(i32::MIN)), ("reraise", tok())]),
    );
    replace(&mut result, "counts", max_counts());
    replace(
        &mut result,
        "internal",
        obj([
            ("invariant", tok()),
            (
                "locus",
                obj([("kind", s("test")), ("test", s("x".repeat(64)))]),
            ),
            ("message", txt()),
        ]),
    );
    replace(
        &mut result,
        "score",
        obj([
            ("kind", tok()),
            ("aggregation", tok()),
            ("value", max_score()),
            ("max", max_score()),
            ("full", b(false)),
        ]),
    );
    replace(&mut value, "result", result);
    replace(
        &mut value,
        "fact",
        obj([
            (
                "outcome",
                obj([
                    ("kind", s("not_published")),
                    ("reason", tok()),
                    ("message", txt()),
                ]),
            ),
            ("warnings", repeated(&tok(), 2)),
        ]),
    );
    replace(&mut value, "hooks", repeated(&max_hook(), 32));
    replace(&mut value, "hooks_dropped", n(u32::MAX));
    replace(&mut value, "warnings", repeated(&max_warning(binary), 24));
    replace(&mut value, "warnings_dropped", n(u32::MAX));
    replace(&mut value, "cpf_version", s("x".repeat(32)));
    replace(&mut value, "command", tok());
    replace(&mut value, "events", obj([("dropped", u(u64::MAX))]));
    replace(
        &mut value,
        "timing",
        obj([
            ("started_at", s("9999-12-31T23:59:59.999Z")),
            ("finished_at", s("9999-12-31T23:59:59.999Z")),
            ("duration_us", u(u64::MAX)),
        ]),
    );
    value
}
/// Fourteen integer digits and nine fractional digits (report §3.2 `score`).
fn max_score() -> Value {
    s(format!("{}.{}", "9".repeat(14), "9".repeat(9)))
}
/// All interactive fields are present, including optional idle evidence.
// The required inactive run_twice member adds 17 bytes, within the
// preserved conservative header allowance (120954 bytes).
fn max_check_config() -> Value {
    obj([
        ("kind", tok()),
        ("answer", tok()),
        (
            "scoring",
            obj([
                ("kind", tok()),
                ("scale", max_score()),
                ("aggregation", tok()),
            ]),
        ),
        ("display", tok()),
        (
            "interactive",
            obj([
                ("checking", tok()),
                ("mode", tok()),
                ("persistent", b(false)),
                ("idle_us", u(u64::MAX)),
                ("early_reader_close", b(false)),
                ("interactor_allowance_us", u(u64::MAX)),
                ("peer_allowance_us", u(u64::MAX)),
                ("solution_seed", tok()),
                ("interactor_seed", tok()),
            ]),
        ),
        ("run_twice", Value::Null),
    ])
}
fn max_counts() -> Value {
    fn fill(v: &mut Value) {
        match v {
            Value::Number(v) => *v = i64::from(u32::MAX),
            Value::Object(fields) => {
                for (_, v) in fields {
                    fill(v)
                }
            }
            _ => {}
        }
    }
    let mut value = super::schema::counts(r::Counts::default());
    fill(&mut value);
    value
}
fn row(name: &str, value: &Value, sum: usize, bound: usize) {
    row_size(name, encode(value).len(), sum, bound);
}
fn row_size(name: &str, actual: usize, sum: usize, bound: usize) {
    let oracle = format!("{name}: {actual} <= table {sum} <= bound {bound}");
    assert!(
        include_str!("fixtures/bounds.txt")
            .lines()
            .any(|line| line.ends_with(&oracle)),
        "size differs from the independent oracle: {oracle}"
    );
    eprintln!(
        "{name}: serialized={actual}, table={sum}, bound={bound}, table slack={}",
        sum as i64 - actual as i64
    );
    assert!(actual <= sum, "{name}: {actual} > table sum {sum}");
    assert!(actual <= bound, "{name}: {actual} > bound {bound}");
}
#[test]
fn every_arithmetic_row_in_both_native_forms() {
    for binary in [false, true] {
        row("Cause", &max_cause(), 129, 129);
        row("class", &max_class(), 1122, 1122);
        row("non-infrastructure class", &max_signal(), 169, 169);
        row("execution summary", &max_execution(), 804, 804);
        row("stream", &max_stream(), 608, 608);
        row("Sampling", &max_sampling(), 115, 115);
        row("Measurement", &max_sampled_measurement(), 475, 475);
        row("Measurement null sampling", &max_measurement(), 364, 364);
        row("OomKillObserved", &max_oom_note(), 103, 103);
        row("InstalledLimit", &max_limit(), 482, 482);
        row("RunSummary", &max_summary(), 8749, 9 * 1024);
        row("Ref", &max_reference(), 451, 451);
        row("executions entry", &max_entry(binary), 10826, 11 * 1024);
        row(
            "tests entry with diagnostic",
            &max_test(max_signal(), max_diag_check()),
            3037,
            3 * 1024 + 512,
        );
        row(
            "tests entry infrastructure",
            &max_test(max_class(), kind("passed")),
            3037,
            3 * 1024 + 512,
        );
        row("aggregate", &max_aggregate(), 224, 256);
        row("warning", &max_warning(binary), 741, 768);
        row("hook", &max_hook(), 244, 244);
        row("capture", &max_capture(binary), 13311, 13311);
        row("build", &max_build(binary), 7176, 7176);
        row(
            "report header",
            &max_header(binary),
            120967,
            REPORT_HEADER_BOUND,
        );
        // Every shape uses the same header allowance.
        assert!(encode(&max_header(binary)).len() <= REPORT_HEADER_BOUND);
        row("Diagnostic", &max_diagnostic(binary), 1237, 1237);
        let mut refusal = super::refusal_value(&tests::refusal()).unwrap();
        let header = max_header(binary);
        let Value::Object(header) = header else {
            unreachable!()
        };
        for (key, value) in header {
            if matches!(
                key,
                "job"
                    | "workspace"
                    | "problem"
                    | "result"
                    | "warnings"
                    | "warnings_dropped"
                    | "events"
                    | "timing"
                    | "persistence"
            ) {
                replace(&mut refusal, key, value);
            }
        }
        replace(
            &mut refusal,
            "refusal",
            obj([
                ("class", tok()),
                (
                    "error",
                    obj([
                        ("kind", tok()),
                        ("message", txt()),
                        ("path", max_native(256, binary)),
                    ]),
                ),
                ("diagnostics", repeated(&max_diagnostic(binary), 64)),
                ("diagnostics_dropped", n(u32::MAX)),
            ]),
        );
        row("refusal", &refusal, 104018, REFUSAL_BOUND);
        let event = obj([
            ("event", s("run_finished")),
            ("seq", u(u64::MAX)),
            ("run", s("r99999")),
            ("summary", max_summary()),
        ]);
        row("run_finished event", &event, 8848, 9 * 1024);
        let event = obj([
            ("event", s("output_chunk")),
            ("seq", u(u64::MAX)),
            ("run", s("r99999")),
            ("stream", tok()),
            ("bytes", native::raw(&[0xff; 4096])),
        ]);
        row("output_chunk event", &event, 5621, 8 * 1024);
    }
}
/// About 110 MB, so it runs once per CI job: in the default-feature pass, and
/// not again under `--all-features`.
#[test]
#[cfg_attr(
    feature = "storage-test-hooks",
    ignore = "large fixture; covered by the default-feature run"
)]
fn ten_thousand_full_structural_entries_fit_reserved_report() {
    // A single buffer holds the final event envelope with the report inside
    // it, so the report bytes are never copied. Each entry goes through the
    // canonical writer once before its bytes are repeated.
    const ENVELOPE: &[u8] = b"{\"event\":\"report\",\"report\":";
    let probe = encode(&obj([("event", s("report")), ("report", Value::Null)]));
    assert_eq!(&probe[..ENVELOPE.len()], ENVELOPE);
    let header = max_header(false);
    let Value::Object(fields) = header else {
        unreachable!()
    };
    let bound = report_bound(10_000, 10_000, 10_000).unwrap();
    let mut bytes = Vec::with_capacity(ENVELOPE.len() + bound + 1);
    bytes.extend_from_slice(ENVELOPE);
    let start = bytes.len();
    bytes.push(b'{');
    for (j, (key, value)) in fields.into_iter().enumerate() {
        if j > 0 {
            bytes.push(b',');
        }
        bytes.extend(encode(&s(key)));
        bytes.push(b':');
        let entry = match key {
            "executions" => Some(max_entry(false)),
            "tests" => Some(max_test(max_signal(), max_diag_check())),
            "aggregates" => Some(max_aggregate()),
            _ => None,
        };
        if let Some(entry) = entry {
            let entry = encode(&entry);
            bytes.push(b'[');
            for j in 0..10_000 {
                if j > 0 {
                    bytes.push(b',');
                }
                bytes.extend_from_slice(&entry);
            }
            bytes.push(b']');
        } else {
            bytes.extend(encode(&value));
        }
    }
    bytes.push(b'}');
    let len = bytes.len() - start;
    let table = 120954 + 14344 * 10_000;
    eprintln!("10000 executions: serialized={len}, table={table}, reserved={bound}");
    assert!(len <= table);
    assert!(len <= bound);
    bytes.push(b'}');
    assert_eq!(bytes.len(), len + 28);
    assert_eq!(bytes.len() + 1, len + 29);
}

#[test]
fn actual_engine_values_fill_every_available_cap() {
    let mut summary = tests::small_summary();
    summary.deadline = Duration::from_micros(u64::MAX);
    summary.cwd_overflow_bytes = Some(u64::MAX);
    summary.class = r::RunClass::Infrastructure {
        causes: r::InfrastructureCauses::new([
            r::InfrastructureCause::NotStarted {
                reason: r::NotStartedReason::ContainmentUnavailable,
            },
            r::InfrastructureCause::StatusUnknown,
            r::InfrastructureCause::CleanupIncomplete {
                survivors: u32::MAX,
            },
            r::InfrastructureCause::SupervisorError {
                error: r::SupervisorErrorKind::Register,
            },
            r::InfrastructureCause::SupervisorError {
                error: r::SupervisorErrorKind::Wait,
            },
            r::InfrastructureCause::SupervisorError {
                error: r::SupervisorErrorKind::PipeRead,
            },
            r::InfrastructureCause::SupervisorError {
                error: r::SupervisorErrorKind::Kill,
            },
            r::InfrastructureCause::SupervisorError {
                error: r::SupervisorErrorKind::Reap,
            },
            r::InfrastructureCause::SupervisorError {
                error: r::SupervisorErrorKind::Worker,
            },
        ]),
    };
    let record = std::sync::Arc::make_mut(&mut summary.record);
    let e::ExecutionRecord::Started(root) = record else {
        unreachable!()
    };
    let capture = p::StreamCapture {
        observed: u64::MAX,
        retained: vec![],
        stored: u64::MAX,
        forwarded: u64::MAX,
        eof: false,
        exceeded_at: Some(u64::MAX),
        losses: vec![
            p::CaptureLoss::BudgetDiscard,
            p::CaptureLoss::WriteError(i32::MIN),
            p::CaptureLoss::WriteStalled,
            p::CaptureLoss::NoEofBeforeDrainDeadline,
            p::CaptureLoss::PipeRead(i32::MIN),
            p::CaptureLoss::ForwardIncomplete,
        ],
        sink: None,
    };
    root.stdout = Some(capture.clone());
    root.stderr = Some(capture);
    root.status = p::Termination::Exited { code: 0xc0000005 };
    root.stop_trigger = Some(p::StopTrigger::OutputBudget(p::Stream::Stdout));
    root.enforced_at = Some(Duration::from_micros(u64::MAX));
    root.violations = vec![
        p::Violation::WallDeadline {
            observed_by: root.timing.create_end,
        },
        p::Violation::OutputBudget {
            stream: p::Stream::Stdout,
            offset: u64::MAX,
        },
        p::Violation::OutputBudget {
            stream: p::Stream::Stderr,
            offset: u64::MAX,
        },
    ];
    root.termination.cleanup = p::Cleanup::Unverified {
        reason: p::UnverifiedReason::NamespaceUnknown,
    };
    root.termination.attempts = vec![
        p::KillAttempt {
            at: Duration::from_micros(u64::MAX),
            method: "cgroup_recursive_kill",
            result: Err(i32::MIN),
        };
        8
    ];
    root.timing.setup = Duration::from_micros(u64::MAX);
    root.timing.wall = Some(Duration::from_micros(u64::MAX));
    root.measurements = [
        p::MetricKind::PeakMemory,
        p::MetricKind::PeakRss,
        p::MetricKind::PeakWorkingSet,
        p::MetricKind::PeakJobCommit,
        p::MetricKind::CpuTime,
        p::MetricKind::ProcessLifetime,
    ]
    .into_iter()
    .map(|kind| p::Measurement {
        sampling: (kind == p::MetricKind::PeakMemory).then_some(p::Sampling {
            interval_us: 10_000,
            samples: u64::MAX,
            incomplete_samples: u64::MAX,
        }),
        kind,
        value: Some(u64::MAX),
        unit: if kind == p::MetricKind::PeakMemory {
            p::Unit::Bytes
        } else {
            p::Unit::Microseconds
        },
        scope: if kind == p::MetricKind::PeakMemory {
            p::Scope::Root
        } else {
            p::Scope::RootAndWaitedDescendants
        },
        aggregation: p::Aggregation::MaxOfProcesses,
        completeness: if kind == p::MetricKind::PeakMemory {
            p::Completeness::Final
        } else {
            p::Completeness::Partial
        },
        method: if kind == p::MetricKind::PeakMemory {
            "rusage_lifetime_max_phys_footprint"
        } else {
            "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"
        },
        reason: (kind != p::MetricKind::PeakMemory).then(|| "cleanup_not_confirmed".into()),
    })
    .collect();
    root.limits = vec![
        p::InstalledLimit {
            configured: p::LocalLimit::AddressSpace { bytes: 1 << 40 },
            inherited: Some((u64::MAX, u64::MAX)),
            normalised: 1 << 40,
            installed: Some(1 << 40),
            effective_soft: None,
            effective_hard: None,
            swap: None,
            mechanism: "setrlimit RLIMIT_AS",
            outer: p::OuterRestriction::None,
        },
        p::InstalledLimit {
            configured: p::LocalLimit::CgroupMemory { bytes: 1 << 40 },
            inherited: None,
            normalised: 1 << 40,
            installed: Some(1 << 40),
            effective_soft: None,
            effective_hard: None,
            swap: Some(p::SwapLimit::Zero),
            mechanism: "cgroup_memory_max",
            outer: p::OuterRestriction::Unknown,
        },
        p::InstalledLimit {
            configured: p::LocalLimit::CgroupPids { tasks: 4_194_304 },
            inherited: None,
            normalised: 4_194_304,
            installed: Some(4_194_304),
            effective_soft: None,
            effective_hard: None,
            swap: None,
            mechanism: "cgroup_pids_max",
            outer: p::OuterRestriction::Unknown,
        },
        p::InstalledLimit {
            configured: p::LocalLimit::CpuTime { seconds: 86_400 },
            inherited: Some((u64::MAX, u64::MAX)),
            normalised: 86_400,
            installed: Some(86_400),
            effective_soft: Some(86_400),
            effective_hard: Some(86_401),
            swap: None,
            mechanism: "rlimit_cpu",
            outer: p::OuterRestriction::None,
        },
    ];
    root.errors = vec![
        p::SupervisorError::Register(i32::MIN),
        p::SupervisorError::Wait(i32::MIN),
        p::SupervisorError::Kill(i32::MIN),
        p::SupervisorError::Reap,
        p::SupervisorError::ReapTimeout,
    ];
    root.notes = vec![
        p::Note::PidsLimitHit {
            count: u64::MAX,
            scope: p::PidsScope::Hierarchical,
            provisional: true,
        },
        p::Note::ObserverFallback,
        p::Note::Transferred,
        p::Note::DeadlineGrace,
        p::Note::LimitLowered,
        p::Note::LateTrigger(p::StopTrigger::Cancelled),
        p::Note::OomKillObserved {
            count: u64::MAX,
            oom: u64::MAX,
        },
    ];
    summary.notes = vec![
        r::RunNote::CleanupUnverified,
        r::RunNote::CwdOverflow,
        r::RunNote::TruncatedStdout,
        r::RunNote::TruncatedStderr,
    ];
    summary.observation.capture_files = [
        Some(PathBuf::from("r99999/out/stdout")),
        Some(PathBuf::from("r99999/out/stderr")),
    ];
    let encoded = encode_run_summary(&summary).unwrap();
    assert!(encoded.len() <= 8749);
    let parsed = read::read_json(&encoded).unwrap();
    assert_eq!(parsed["measurements"].as_array().unwrap().len(), 6);
    assert_eq!(
        parsed["measurements"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| !m["sampling"].is_null())
            .count(),
        1
    );
    assert_eq!(parsed["limits"].as_array().unwrap().len(), 4);
    assert_eq!(parsed["stdout"]["losses"].as_array().unwrap().len(), 6);
    assert!(
        parsed["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note["kind"] == "oom_kill_observed")
    );
    let mut execution = tests::passing().executions.remove(0);
    execution.result.class = Some(summary.class.clone());
    execution.evidence = Some(summary.record.clone());
    execution.summary = Some(std::sync::Arc::new(summary.clone()));
    assert!(encode(&run::execution(&execution).unwrap()).len() <= 10826);
    let spec = e::ArtifactRef {
        digest: Some([0xff; 32]),
        path: Some("r00000/spec.json".into()),
        error: None,
    };
    assert!(
        encode_record(&Record {
            platform: "unix",
            spec: &spec,
            execution: summary.record.as_ref(),
        })
        .unwrap()
        .len()
            <= 64 * 1024
    );
    // Unmeasured reasons replace a successful overflow and keep schema 1's
    // token and summary bounds, including alongside all other policy notes.
    summary.cwd_overflow_bytes = None;
    for note in [
        r::RunNote::CwdUnmeasuredTimeout,
        r::RunNote::CwdUnmeasuredIo,
        r::RunNote::CwdUnmeasuredCancelled,
    ] {
        summary.notes[1] = note;
        assert!(note.wire_token().len() <= 32);
        assert!(encode_run_summary(&summary).unwrap().len() <= 8749);
    }
    // Both native representations are exercised through the actual build and
    // capture adapters, in addition to the conservative structural maxima.
    for name in ["\"".repeat(512), "\n".repeat(512)] {
        let build = e::BuildReport {
            execution: Some(u32::MAX),
            cache: None,
            artifact_digest: None,
            build_id: Some(crate::build::BuildId::new("b99999").unwrap()),
            output_root: Some(std::path::PathBuf::from("builds").join("b99999")),
            result: r::BuildResult::Failed {
                cause: r::BuildCause::MissingOutput {
                    names: vec![name.clone().into(); 20],
                    names_dropped: 3,
                },
            },
            artifacts: vec![],
        };
        let value = super::schema::build(&build, std::path::Path::new(".")).unwrap();
        assert!(encode(&value).len() <= 7176);
        let capture = e::CaptureReport {
            outputs: Vec::new(),
            check: crate::jobs::CaptureCheck::Unchecked {
                reasons: vec![crate::jobs::CaptureCheckReason::ShellStage; 4],
            },
            sources: vec![name.clone().into(); 20],
            support_files: vec![name.into(); 20],
            sources_dropped: 0,
            support_files_dropped: 0,
            counts: [20, 20],
            bytes: u64::MAX,
            lists_sha256: [0xff; 32],
            manifest: Some("inputs/capture.json".into()),
        };
        let value = super::schema::capture(&capture).unwrap();
        assert!(encode(&value).len() <= 13311);
    }
}

/// R-S04 through the real encoder: every capped list full, every `u64` at
/// its maximum, `"`-heavy diagnostics and cleanup paths. A batch failure ref
/// has five runs, so the eight-run table row is an upper bound here.
#[test]
fn actual_stress_member_at_its_caps_fits_its_row_and_rejects_more() {
    use e::stress::{
        BatchDecision, BatchRole, Binaries, ClassAggregate, CleanupFailure, FailureId, FailureRef,
        IterationClass, IterationRunId, NotPromotedReason, RoleTiming, SaveOutcome, Schedule,
        SearchBudget, SettledRun, Stop, StopReason, StressCounters, StressDiagnostic, StressReport,
    };
    let class = r::RunClass::Infrastructure {
        causes: r::InfrastructureCauses::new([
            r::InfrastructureCause::NotStarted {
                reason: r::NotStartedReason::ContainmentUnavailable,
            },
            r::InfrastructureCause::StatusUnknown,
            r::InfrastructureCause::CleanupIncomplete {
                survivors: u32::MAX,
            },
            r::InfrastructureCause::SupervisorError {
                error: r::SupervisorErrorKind::Register,
            },
            r::InfrastructureCause::SupervisorError {
                error: r::SupervisorErrorKind::Wait,
            },
            r::InfrastructureCause::SupervisorError {
                error: r::SupervisorErrorKind::PipeRead,
            },
            r::InfrastructureCause::SupervisorError {
                error: r::SupervisorErrorKind::Kill,
            },
            r::InfrastructureCause::SupervisorError {
                error: r::SupervisorErrorKind::Reap,
            },
            r::InfrastructureCause::SupervisorError {
                error: r::SupervisorErrorKind::Worker,
            },
        ]),
    };
    let decision = BatchDecision {
        class: IterationClass::CandidateFailure,
        role: Some(BatchRole::Candidate),
        reason: "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
        invariant: false,
    };
    let diagnostic = StressDiagnostic {
        iteration: u64::MAX,
        seed: u64::MAX,
        decision,
        source: "compare_diag",
        text: r::JudgeText::new(&[b'"'; 4096], 1024),
    };
    let records = BatchRole::TWO_PASS
        .into_iter()
        .map(|role| {
            let mut settled = SettledRun::unavailable(
                IterationRunId {
                    shrink: false,
                    iteration: u64::MAX,
                    role,
                },
                Some([0xff; 32]),
            );
            settled.record.digest = Some([0xff; 32]);
            settled.record.error = Some(e::PersistError::Io {
                os_error: Some(i32::MIN),
            });
            settled
        })
        .collect::<Vec<_>>();
    let failure = FailureRef {
        id: FailureId {
            shrunk: false,
            epoch: crate::storage::job::Epoch::parse(&"f".repeat(32)).unwrap(),
            sequence: u64::MAX,
            iteration: u64::MAX,
        },
        seed: u64::MAX,
        decision,
        saved: SaveOutcome::Staged(NotPromotedReason::Io),
        binaries: Binaries::None,
        runs: BatchRole::TWO_PASS
            .into_iter()
            .map(|role| (role, class.clone()))
            .collect(),
        records,
    };
    let aggregate = ClassAggregate {
        first: (u64::MAX, u64::MAX),
        diagnostics: vec![diagnostic.clone(); 16],
        diagnostics_dropped: u32::MAX,
    };
    let mut report = StressReport {
        over_judge: (0..16)
            .map(|_| e::stress::JudgeObservation {
                iteration: u64::MAX.to_string(),
                role: "candidate_run2".into(),
                over_judge: vec![
                    crate::judge_limits::OverJudge {
                        kind: "memory".into(),
                        measured: u64::MAX.to_string(),
                        limit: (u64::MAX - 1).to_string(),
                        basis: "x".repeat(128),
                    };
                    2
                ],
            })
            .collect(),
        over_judge_runs: u64::MAX,
        over_judge_dropped: u64::MAX - 16,
        judge_memory_measured: None,
        shrink: Some(e::stress::ShrinkReport {
            attempts: 1000,
            budget: e::stress::ShrinkBudget {
                attempts: 1000,
                time: Duration::from_micros(u64::MAX),
                extra_seeds: 64,
            },
            from: e::stress::ShrinkTuple {
                seed: u64::MAX,
                size: i64::MAX as u64,
                bytes: u64::MAX,
            },
            to: e::stress::ShrinkTuple {
                seed: u64::MAX,
                size: i64::MAX as u64 - 1,
                bytes: u64::MAX,
            },
            stop: "admission_closed",
            elapsed: Duration::from_micros(u64::MAX),
            original: failure.id.clone(),
            best_attempt: Some(999),
            original_path: PathBuf::from("problems")
                .join("p".repeat(64))
                .join("stress")
                .join("failures")
                .join(failure.id.to_string()),
            original_binaries: Binaries::None,
            publication: e::stress::SaveOutcome::Staged(e::stress::NotPromotedReason::Io),
            publication_path: PathBuf::from("shrink").join("999.generator"),
            publication_binaries: e::stress::Binaries::None,
        }),
        interactive: false,
        two_pass: true,
        replay: None,
        binaries_bytes: 256 << 20,
        schedule: Schedule::Search {
            start_seed: 1,
            budget: SearchBudget {
                iterations: u64::MAX,
                time: Duration::from_micros(u64::MAX),
            },
            keep_going: true,
        },
        stop: Stop {
            reason: StopReason::AdmissionClosed,
            iteration: Some(u64::MAX),
        },
        counters: StressCounters {
            admitted: u64::MAX,
            retired: u64::MAX,
            runs_admitted: u64::MAX,
            runs_started: u64::MAX,
            captured_bytes: u64::MAX,
            classes: [u64::MAX; 8],
            failing: u64::MAX,
            saved: u64::from(u32::MAX),
            promoted: u64::from(u32::MAX),
            not_saved: u64::MAX,
            failures_dropped: u64::MAX,
        },
        classes: std::array::from_fn(|_| Some(aggregate.clone())),
        timing: std::array::from_fn(|index| {
            if BatchRole::TWO_PASS.iter().any(|role| role.index() == index) {
                RoleTiming {
                    runs: u64::MAX,
                    wall: Some([u64::MAX; 3]),
                }
            } else {
                RoleTiming::default()
            }
        }),
        failures: vec![failure.clone(); 20],
        cleanup_failed: CleanupFailure {
            paths: vec![PathBuf::from("\"".repeat(256)); 16],
            paths_dropped: u32::MAX,
        },
    };
    let data = tests::passing();
    let encoded = encode(&super::stress::stress(&report, &data).unwrap());
    assert!(encoded.len() <= 704 * 1024, "{}", encoded.len());
    let parsed = read::read_json(&encoded).unwrap();
    assert_eq!(parsed["classes"].as_array().unwrap().len(), 8);
    assert_eq!(parsed["failures"].as_array().unwrap().len(), 20);
    assert_eq!(parsed["timing"].as_array().unwrap().len(), 10);
    assert_eq!(parsed["failures"][0]["runs"].as_array().unwrap().len(), 10);
    assert_eq!(parsed["iterations"]["retired"], u64::MAX.to_string());
    assert_eq!(parsed["seeds"]["last"], u64::MAX.to_string());
    assert_eq!(parsed["over_judge"].as_array().unwrap().len(), 16);
    report.over_judge.push(report.over_judge[0].clone());
    assert!(super::stress::stress(&report, &data).is_err());
    report.over_judge.pop();
    // Over-cap input is refused, never truncated.
    report.failures.push(failure);
    assert!(super::stress::stress(&report, &data).is_err());
    report.failures.pop();
    report.cleanup_failed.paths.push(PathBuf::from("x"));
    assert!(super::stress::stress(&report, &data).is_err());
    report.cleanup_failed.paths.pop();
    if let Some(aggregate) = &mut report.classes[0] {
        aggregate.diagnostics.push(diagnostic);
    }
    assert!(super::stress::stress(&report, &data).is_err());
    report.classes[0] = Some(aggregate);
    report.counters.saved = u64::from(u32::MAX) + 1;
    assert!(super::stress::stress(&report, &data).is_err());
}

fn maximal_submission(binary: bool) -> Value {
    // Use maximal token slots even for current shorter discriminants. As in
    // other bound vectors, summaries reserve u64::MAX and the longer false
    // spelling independently. This is a structural reservation, not a manifest.
    let native = |cap| {
        let mut value = max_native(cap, binary);
        if let Value::Object(fields) = &mut value {
            fields
                .iter_mut()
                .find(|(key, _)| *key == "truncated")
                .unwrap()
                .1 = b(false);
        }
        value
    };
    let file = obj([
        ("path", native(128)),
        ("sha256", hex(&[0xff; 32])),
        ("bytes", u(u64::MAX)),
    ]);
    // Report §§3.2–3.3: base64's 4*ceil(128/3) + 16 native head
    // is smaller than escaped UTF-8's 2*128 + 11. The §3.7 file-entry
    // allowance is 521 bytes, including the older native-summary slack.
    assert_eq!(encode(&file).len(), if binary { 436 } else { 515 });
    assert!(encode(&file).len() <= 521);
    obj([
        ("target_kind", tok()),
        ("files_pattern", native(1024)),
        ("mode", tok()),
        ("id", s("v-20261124T153012345Z-1a2b3c4d")),
        (
            "publication",
            obj([("kind", tok()), ("reason", tok()), ("message", txt())]),
        ),
        (
            "preparation",
            obj([("kind", tok()), ("reason", tok()), ("path", native(128))]),
        ),
        ("path", native(1024)),
        ("primary", native(128)),
        ("files", repeated(&file, 16)),
        ("files_count", n(u32::MAX)),
        ("bytes", u(u64::MAX)),
        ("inputs_sha256", hex(&[0xff; 32])),
        ("tested", b(false)),
        (
            "tool_version",
            obj([("kind", tok()), ("line", native(256))]),
        ),
        ("judge", s("x".repeat(64))),
        ("submit_url", native(512)),
        (
            "clipboard",
            obj([("kind", tok()), ("reason", tok()), ("message", txt())]),
        ),
        (
            "test_check",
            obj([("kind", tok()), ("reasons", repeated(&tok(), 4))]),
        ),
        (
            "external_dir",
            obj([("path", native(1024)), ("state", tok())]),
        ),
    ])
}
#[test]
fn submission_structural_maximum_fits_twenty_kib() {
    let value = maximal_submission(false);
    assert_eq!(encode(&value).len(), 19_066);
    bounded(&value, 20 * 1024).unwrap();
}

#[test]
fn document_kind_maxima_and_submit_reservation() {
    for binary in [false, true] {
        let submission = maximal_submission(binary);
        let mut submit_header = max_header(binary);
        replace(&mut submit_header, "command", s("submit_prep"));
        let Value::Object(fields) = &mut submit_header else {
            unreachable!()
        };
        let job = &mut fields.iter_mut().find(|(key, _)| *key == "job").unwrap().1;
        replace(job, "kind", s("submit"));
        let target = &mut fields
            .iter_mut()
            .find(|(key, _)| *key == "target")
            .unwrap()
            .1;
        replace(target, "io", super::io::config(&maximal_file_io()).unwrap());
        replace(&mut submit_header, "submission", submission.clone());
        assert!(encode(&submit_header).len() <= 177 * 1024);
        let mut stress_header = max_header(binary);
        replace(&mut stress_header, "command", s("stress"));
        let Value::Object(fields) = &mut stress_header else {
            unreachable!()
        };
        let job = &mut fields.iter_mut().find(|(key, _)| *key == "job").unwrap().1;
        replace(job, "kind", s("stress"));
        let roles: Vec<_> = [
            r::RoleName::Checker,
            r::RoleName::Validator,
            r::RoleName::Interactor,
            r::RoleName::Generator,
            r::RoleName::Brute,
        ]
        .into_iter()
        .map(|name| {
            let mut role = super::roles_tests::maximal_role(if binary { 0xff } else { b'"' });
            role.role = name;
            if matches!(name, r::RoleName::Generator | r::RoleName::Brute) {
                role.profile = None;
                role.provenance = r::RoleProvenance::Built {
                    header: r::Header::NotApplicable,
                };
            }
            role
        })
        .collect();
        replace(
            &mut stress_header,
            "roles",
            super::roles::roles(&roles, true).unwrap(),
        );
        let warning = e::WireWarning {
            kind: e::WarningKind::Persist {
                artefact: "cleanup_log",
                run: "18446744073709551615.candidate_interactor".into(),
                error: e::PersistError::Io {
                    os_error: Some(i32::MIN),
                },
            },
            message: "\"".repeat(129),
        };
        let persist = super::schema::warning(&warning).unwrap();
        replace(&mut stress_header, "warnings", repeated(&persist, 24));
        assert!(encode(&stress_header).len() <= 160 * 1024);
        let error = document(
            "error",
            "windows",
            vec![
                ("command", tok()),
                ("class", tok()),
                ("exit", i(i32::MIN)),
                (
                    "error",
                    obj([
                        ("kind", tok()),
                        ("message", txt()),
                        ("path", max_native(256, binary)),
                    ]),
                ),
                ("diagnostics", repeated(&max_diagnostic(binary), 64)),
                ("diagnostics_dropped", n(u32::MAX)),
            ],
        )
        .unwrap();
        let bytes = bounded(&error, 80 * 1024).unwrap();
        let parsed = read::read_json(&bytes).unwrap();
        assert_eq!(parsed["diagnostics"].as_array().unwrap().len(), 64);
        let submit = document(
            "submit",
            "windows",
            vec![
                ("problem", s(format!("local:{}", "x".repeat(64)))),
                ("submission", submission),
                ("warnings", repeated(&max_warning(binary), 24)),
                ("warnings_dropped", n(u32::MAX)),
            ],
        )
        .unwrap();
        let bytes = bounded(&submit, 39 * 1024).unwrap();
        assert_eq!(
            read::read_json(&bytes).unwrap()["warnings"]
                .as_array()
                .unwrap()
                .len(),
            24
        );
        let entry = obj([
            ("name", max_native(256, binary)),
            ("state", tok()),
            ("detail", txt()),
            (
                "id",
                s(format!(
                    "f-{}-18446744073709551615-18446744073709551615-s",
                    "f".repeat(32)
                )),
            ),
            ("class", tok()),
            ("role", tok()),
            ("reason", tok()),
            ("iteration", u(u64::MAX)),
            ("seed", u(u64::MAX)),
            ("shape", tok()),
            ("created_at", s("9999-12-31T23:59:59.999Z")),
            ("binaries", tok()),
        ]);
        bounded(&entry, 1536).unwrap();
        let failures = document(
            "stress_failures",
            "windows",
            vec![
                ("problem", s(format!("local:{}", "x".repeat(64)))),
                ("entries", repeated(&entry, 10_000)),
                ("entries_dropped", n(u32::MAX)),
            ],
        )
        .unwrap();
        let bytes = bounded(&failures, 14 * 1024 * 1024).unwrap();
        let parsed = read::read_json(&bytes).unwrap();
        assert_eq!(parsed["entries"].as_array().unwrap().len(), 10_000);
        assert_eq!(parsed["entries"][9_999]["seed"], u64::MAX.to_string());
    }
    let mut data = tests::passing();
    data.command = r::JobKind::Submit;
    let ordinary = report_bound(1, 1, 0).unwrap();
    assert_eq!(
        super::report_data_bound(&data).unwrap(),
        ordinary + 17 * 1024
    );
    let reservation =
        report_reservation(1, 1, 0, None).unwrap() + 2 * SUBMIT_HEADER_ALLOWANCE as u64;
    assert_eq!(
        reservation,
        2 * super::report_data_bound(&data).unwrap() as u64
    );
    // §3.7.2: submit header, execution and amended test-row allowances.
    assert_eq!(reservation, 392_192);
    let shape = ReportShape {
        output_file: true,
        ..ReportShape::default()
    };
    let reservation =
        2 * (shaped_report_bound(10_000, 9997, 0, shape).unwrap() + SUBMIT_HEADER_ALLOWANCE) as u64;
    assert_eq!(reservation, 301_139_840);
    assert!(reservation > REPORT_RESERVATION_CAP);
    assert!(report_reservation(10_000, 9997, 0, Some(shape)).is_err());
}

pub(super) fn maximal_interactive_test(shape: ReportShape, binary: bool) -> Value {
    assert!(shape.interactive);
    let mut value = max_test(max_signal(), Value::Null);
    replace(&mut value, "score", max_score());
    replace(
        &mut value,
        "rerun",
        session::rerun(&session_tests::max_rerun()).unwrap(),
    );
    replace(
        &mut value,
        "session",
        session::session(&session_tests::max_session()).unwrap(),
    );
    let fixtures = read::read_json(include_bytes!("fixtures/batch_size_vectors.json")).unwrap();
    let fixtures = fixtures.as_array().unwrap();
    let index = if binary { 4 } else { 0 };
    let judge = judging::judge(&read::read_judge(&fixtures[index]).unwrap()).unwrap();
    replace(
        &mut value,
        "judges",
        repeated(&judge, usize::from(shape.judges)),
    );
    if shape.validator {
        replace(
            &mut value,
            "validation",
            judging::validation(&read::read_validation(&fixtures[index + 1]).unwrap()).unwrap(),
        );
    }
    value
}
#[test]
fn serialized_session_rows_and_interactive_shapes_fit_bounds() {
    let session = session::session(&session_tests::max_session()).unwrap();
    let parsed = read::read_json(&encode(&session)).unwrap();
    let fields =
        |key: &str| -> Value { Value::Verbatim(serde_json::to_vec(&parsed[key]).unwrap()) };
    row("session facts", &fields("facts"), 13074, 16384);
    row(
        "Direction",
        &judging::serialized(&session_tests::max_session().directions[0]).unwrap(),
        353,
        353,
    );
    // The base table reserves a full token for kind, not just today's
    // "failed" spelling. §3.7.2a adds 32 bytes for the nullable u32 format.
    let mut transcript = parsed["transcript"].clone();
    transcript["kind"] = "x".repeat(32).into();
    row(
        "transcript",
        &Value::Verbatim(serde_json::to_vec(&transcript).unwrap()),
        347 + 32,
        379,
    );
    // The session row also pays for a set rerun, whose null member is in
    // the base entry. Count both values in the independent oracle row.
    row_size(
        "session",
        encode(&session).len()
            + encode(&session::rerun(&session_tests::max_rerun()).unwrap()).len(),
        19295,
        19456,
    );
    for binary in [false, true] {
        for validator in [false, true] {
            for judges in [1, 2] {
                let shape = ReportShape {
                    validator,
                    judges,
                    interactive: true,
                    persistent: false,
                    output_file: false,
                    overrides: false,
                    named_roles: 0,
                    groups: 0,
                    group_members: 0,
                };
                let test = maximal_interactive_test(shape, binary);
                let entry = max_entry(binary);
                assert!(encode(&test).len() < shape.test_bound().unwrap());
                // Write a complete maximal plan to a counting sink. Entries pass
                // through the canonical writer once, then the identical bytes
                // are emitted for each planned slot, including every comma.
                let Value::Object(header) = max_header(binary) else {
                    unreachable!()
                };
                let mut sink = CountBytes(0);
                use std::io::Write;
                sink.write_all(b"{").unwrap();
                let n = ((136 * 1024 * 1024
                    - REPORT_HEADER_BOUND
                    - shape.test_bound().unwrap() * 1000)
                    / EXECUTION_ALLOWANCE)
                    .min(10_000);
                for (index, (key, value)) in header.into_iter().enumerate() {
                    if index != 0 {
                        sink.write_all(b",").unwrap();
                    }
                    sink.write_all(&encode(&s(key))).unwrap();
                    sink.write_all(b":").unwrap();
                    let population = match key {
                        "executions" => Some((&entry, n)),
                        "tests" => Some((&test, 1000)),
                        _ => None,
                    };
                    if let Some((item, count)) = population {
                        let bytes = encode(item);
                        sink.write_all(b"[").unwrap();
                        for index in 0..count {
                            if index != 0 {
                                sink.write_all(b",").unwrap();
                            }
                            sink.write_all(&bytes).unwrap();
                        }
                        sink.write_all(b"]").unwrap();
                    } else {
                        sink.write_all(&encode(&value)).unwrap();
                    }
                }
                sink.write_all(b"}").unwrap();
                let bound = shaped_report_bound(n, 1000, 0, shape).unwrap();
                assert!(sink.0 <= bound);
                assert_eq!(
                    report_reservation(n, 1000, 0, Some(shape)).unwrap(),
                    2 * bound as u64
                );
            }
        }
    }
}
/// Avoid retaining a second large report buffer in a size-only fixture.
#[derive(Debug)]
struct CountBytes(usize);
impl std::io::Write for CountBytes {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn debug_and_judge_evidence_fit_the_existing_header_allowance() {
    let evidence = crate::report::debug::DebugReport {
        unapplied_inherited_limits: [
            "address_space",
            "cgroup_memory",
            "sampled_memory",
            "job_commit",
            "cpu_time",
            "deadline_s",
        ]
        .map(str::to_owned)
        .to_vec(),
        safety_deadline: false,
        findings: (0..16)
            .map(|_| crate::report::debug::SanitizerFinding {
                execution: Some(u32::MAX),
                iteration: None,
                sanitizer: crate::report::debug::Sanitizer::UndefinedBehaviorSanitizer,
                message: "\"".repeat(512),
                location: Some("\"".repeat(512)),
            })
            .collect(),
        findings_dropped: u32::MAX,
    };
    for binary in [false, true] {
        let mut header = max_header(binary);
        let Value::Object(fields) = &mut header else {
            unreachable!()
        };
        let target = &mut fields.iter_mut().find(|(k, _)| *k == "target").unwrap().1;
        replace(
            target,
            "debug",
            super::judging::serialized(&evidence).unwrap(),
        );
        let mut policy = crate::config::judge_limits::Policy::compose(
            &crate::config::compose(&[], crate::config::Platform::host()),
            "python",
            None,
        );
        policy.debug = true;
        policy.time.mode = crate::config::judge_limits::Mode::Off;
        policy.memory.mode = crate::config::judge_limits::Mode::Off;
        policy.time.source = "\u{1}".repeat(512);
        policy.memory.source = policy.time.source.clone();
        policy.time_ms = Some(u64::from(u32::MAX));
        policy.memory_bytes = Some(u64::MAX);
        policy.local_deadline_ms = Some(u64::MAX);
        let Value::Object(target_fields) = target else {
            unreachable!()
        };
        target_fields.push(("judge_limits", super::judging::serialized(&policy).unwrap()));
        assert!(encode(&header).len() <= REPORT_HEADER_BOUND);
    }
}

#[test]
fn judge_observations_fit_existing_execution_and_single_pass_test_rows() {
    let over = vec![
        crate::judge_limits::OverJudge {
            kind: "time".into(),
            measured: u64::MAX.to_string(),
            limit: (u64::MAX - 1).to_string(),
            basis: "wall_fallback".into(),
        },
        crate::judge_limits::OverJudge {
            kind: "memory".into(),
            measured: u64::MAX.to_string(),
            limit: (u64::MAX - 1).to_string(),
            basis: "x".repeat(128),
        },
    ];
    for binary in [false, true] {
        let mut entry = max_entry(binary);
        let Value::Object(fields) = &mut entry else {
            unreachable!()
        };
        fields.push(("over_judge", super::judging::serialized(&over).unwrap()));
        assert!(encode(&entry).len() <= EXECUTION_ALLOWANCE);
        let mut test = max_test(max_class(), kind("passed"));
        let Value::Object(fields) = &mut test else {
            unreachable!()
        };
        fields.push(("over_judge", super::judging::serialized(&over).unwrap()));
        assert!(encode(&test).len() <= ReportShape::default().test_bound().unwrap());
    }
}
