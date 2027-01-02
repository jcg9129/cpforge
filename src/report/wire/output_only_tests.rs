//! File-set evidence is independent of solution execution coverage.
use super::*;
use crate::{jobs::engine as e, report as r};
use sha2::{Digest, Sha256};

fn outputs() -> Vec<r::SubmittedOutput> {
    vec![
        r::SubmittedOutput::Captured {
            bytes: 0,
            sha256: Sha256::digest(b"").into(),
            path: "inputs/outputs/a.out".into(),
        },
        r::SubmittedOutput::Missing,
        r::SubmittedOutput::TooLarge { bytes: 5 },
        r::SubmittedOutput::IoError { os_error: Some(5) },
    ]
}

fn report(output: r::SubmittedOutput) -> e::ReportData {
    let fixture = tests::ready_support::Fixture::new();
    let mut data = tests::passing();
    let mut target = fixture.target("python", "");
    target.output_only = Some("outputs/{test}.out".into());
    target.build = None;
    data.target = Some(target);
    data.details.problem.as_mut().unwrap().kind = "output_only".into();
    data.details.target = Some(e::Target {
        judge_limits: None,
        debug: None,
        pattern: Some("outputs/{test}.out".into()),
        name: Some("solution".into()),
        language: None,
        profile: None,
        build_free: true,
        compare: Some(crate::config::Comparator::Tokens),
        check: Some(r::CheckConfig::default()),
        io: None,
        run_deadline: None,
        published_limits: None,
        local_limits: Vec::new(),
    });
    data.details.shape = Some(ReportShape {
        output_file: true,
        ..Default::default()
    });
    data.executions.clear();
    let (check, verdict) = r::submitted_outcome(
        &output,
        None,
        None,
        r::Scoring::PassFail,
        &r::Comparison::Outcome(crate::compare::CheckOutcome::Passed),
        true,
        None,
    );
    let job = match verdict {
        r::TestVerdict::Passed => r::JobVerdict::Passed,
        r::TestVerdict::MissingOutput => r::JobVerdict::WrongAnswer,
        r::TestVerdict::OutputRejected => r::JobVerdict::OutputRejected,
        r::TestVerdict::Infrastructure => r::JobVerdict::Infrastructure,
        _ => panic!("unexpected output-only verdict"),
    };
    let test = &mut data.tests[0];
    test.frozen.input.sha256 = Sha256::digest(b"").into();
    if let crate::tests_store::FrozenAnswer::Present { sha256, .. } = &mut test.frozen.answer {
        *sha256 = Sha256::digest(b"").into();
    }
    test.execution_count = 0;
    test.class = None;
    test.check = Some(check);
    test.verdict = Some(verdict.clone());
    test.output_file = Some(r::OutputFile::Submitted {
        state: Box::new(output),
        budget: 4,
    });
    data.result.counts = r::coverage_counts(&[], &[], &[verdict]);
    data.result.verdict = job;
    data.result.primary_verdict = job;
    data.details.pre_delivery_exit.code = crate::exit::exit_status(&crate::exit::ExitInputs {
        verdict: Some(job),
        ..Default::default()
    }) as i64;
    data.details.fact.as_mut().unwrap().outcome = e::FactOutcome::NotAttempted {
        reason: "not_completed",
    };
    // One empty input and present-empty answer, in the tests framing.
    let mut hash = Sha256::new();
    let domain = b"cpf-fp-tests-v1";
    hash.update((domain.len() as u64).to_le_bytes());
    hash.update(domain);
    hash.update(1_u64.to_le_bytes());
    hash.update(1_u64.to_le_bytes());
    hash.update(b"a");
    hash.update(0_u64.to_le_bytes());
    hash.update([1]);
    hash.update(0_u64.to_le_bytes());
    let Some(r::OutputFile::Submitted { state, .. }) = &test.output_file else {
        unreachable!("submitted fixture")
    };
    let source = crate::storage::outputs::fingerprint(
        "outputs/{test}.out",
        4,
        &[crate::storage::outputs::Output {
            test: test.frozen.id.clone(),
            path: "outputs/a.out".into(),
            budget: 4,
            state: state.as_ref().clone(),
        }],
    );
    data.details.fingerprints = Some((source, hash.finalize().into()));
    data.capture = Some(e::CaptureReport::from_sources(
        crate::jobs::CaptureCheck::Checked,
        &[],
    ));
    data.capture.as_mut().unwrap().manifest = Some("inputs/capture.json".into());
    data
}

#[test]
fn file_report_vectors_have_no_solution_or_execution_and_round_trip() {
    let reports: Vec<_> = outputs().into_iter().map(report).collect();
    let values: Vec<_> = reports
        .iter()
        .map(|v| report_value(v, None).unwrap())
        .collect();
    assert_eq!(
        encode(&Value::Array(values)),
        include_bytes!("fixtures/output_only_reports.json")
    );
    for mut data in reports {
        for platform in ["unix", "windows"] {
            data.platform = platform;
            let bytes = encode_report_data(&data).unwrap();
            let mut value = read::read_json(&bytes).unwrap();
            read::validate_job_source(&value, bytes.len()).unwrap();
            assert!(value["tests"][0]["class"].is_null());
            assert!(value["tests"][0]["solution"].is_null());
            assert_eq!(value["result"]["counts"]["tests"], 1);
            let output = read::read_output_file(&value["tests"][0]["output_file"]).unwrap();
            assert_eq!(Some(output), data.tests[0].output_file);
            let source = value["fingerprints"]["source"].clone();
            assert_eq!(
                source.is_null(),
                matches!(
                    data.tests[0].output_file.as_ref(),
                    Some(r::OutputFile::Submitted { state, .. })
                        if matches!(state.as_ref(), r::SubmittedOutput::IoError { .. })
                )
            );
            value["fingerprints"]["source"] = serde_json::json!("invalid");
            assert!(read::validate_job_source(&value, bytes.len()).is_err());
            value["fingerprints"]["source"] = source;
            value["fingerprints"]["tests"] = serde_json::Value::Null;
            assert!(read::validate_job_source(&value, bytes.len()).is_err());
        }
    }
}

#[test]
fn submitted_failures_are_zero_points_and_compare_group_fractions() {
    let scoring = r::Scoring::Points {
        scale: r::Score::parse("100").unwrap(),
        aggregation: r::Aggregation::Sum,
    };
    for output in [
        r::SubmittedOutput::Missing,
        r::SubmittedOutput::TooLarge { bytes: 5 },
    ] {
        for answer in [false, true] {
            let (_, verdict) = r::submitted_outcome(
                &output,
                None,
                None,
                scoring,
                &r::Comparison::NotRun,
                answer,
                None,
            );
            assert_eq!(
                r::test_score(scoring, &verdict, None).unwrap(),
                Some(r::Score::new(0).unwrap())
            );
        }
    }
    assert_eq!(
        report_reservation(
            0,
            10_000,
            0,
            Some(ReportShape {
                output_file: true,
                ..Default::default()
            })
        )
        .unwrap(),
        75_847_680
    );
}

#[test]
fn submitted_output_wire_requires_matching_fields_and_test_identity() {
    for output in outputs() {
        let mut data = report(output);
        let bytes = encode_report_data(&data).unwrap();
        let mut value = read::read_json(&bytes).unwrap();
        value["tests"][0]["solution"] = serde_json::json!(0);
        assert!(read::validate_job_source(&value, bytes.len()).is_err());
        data.tests[0].class = Some(r::RunClass::ExitedZero);
        assert!(encode_report_data(&data).is_err());
    }
}
