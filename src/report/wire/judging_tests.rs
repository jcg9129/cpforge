use super::*;
use crate::report as r;

fn judge(result: Option<r::JudgeResult>) -> r::Judge {
    let read = !matches!(
        result,
        None | Some(
            r::JudgeResult::Unverified
                | r::JudgeResult::NotRead { .. }
                | r::JudgeResult::JudgeFailed {
                    class: r::JudgeFailClass::Crashed,
                    ..
                }
        )
    );
    r::Judge {
        name: None,
        role: r::JudgeRole::Checker,
        execution: 1,
        profile: r::JudgeProfile::Testlib,
        message: read.then(|| r::JudgeText::new(b"message", 4096)),
        stderr: result
            .as_ref()
            .map(|_| r::JudgeText::new(b"diagnostic", 1024)),
        report: read.then_some(r::JudgeReport {
            path: Some("r00001/judge/report".into()),
            bytes: 64,
            encoding: Some(r::JudgeEncoding::Utf8),
        }),
        result,
    }
}
#[test]
fn all_batch_evidence_encoder_vectors_round_trip() {
    use r::{JudgeFail as F, JudgeFailClass as C, JudgeReason as R, JudgeResult as J};
    let score = r::Score::parse("12.5").unwrap();
    let scale = r::Score::parse("100").unwrap();
    let results = [
        Some(J::Passed),
        Some(J::Rejected {
            fail: F::WrongAnswer,
        }),
        Some(J::Rejected {
            fail: F::PresentationError,
        }),
        Some(J::JudgeFailed {
            class: C::Crashed,
            reason: R::Signal,
        }),
        Some(J::Scored { raw: score, scale }),
        Some(J::Unverified),
        Some(J::NotRead {
            reason: r::JudgeNotRead::Stopped,
        }),
        Some(J::NotRead {
            reason: r::JudgeNotRead::CleanupIncomplete,
        }),
        Some(J::NotRead {
            reason: r::JudgeNotRead::ExtractionFailed,
        }),
        None,
    ];
    let judges: Vec<_> = results.into_iter().map(judge).collect();
    let bytes = encode(&array(&judges, |v| judging::judge(v).unwrap()));
    assert_eq!(bytes, include_bytes!("fixtures/batch_judges.json"));
    for (original, value) in judges
        .iter()
        .zip(read::read_json(&bytes).unwrap().as_array().unwrap())
    {
        assert_eq!(*original, read::read_judge(value).unwrap());
        assert_eq!(
            encode(&judging::judge(original).unwrap()),
            encode(&judging::judge(&read::read_judge(value).unwrap()).unwrap())
        );
    }
    let validations: Vec<_> = [
        r::ValidationOutcome::Valid,
        r::ValidationOutcome::Invalid,
        r::ValidationOutcome::ValidationFailed,
        r::ValidationOutcome::ValidatorFailed,
        r::ValidationOutcome::NotRun,
    ]
    .into_iter()
    .map(|outcome| r::Validation {
        execution: 0,
        profile: r::JudgeProfile::Simple,
        outcome,
        stderr: None,
    })
    .collect();
    let bytes = encode(&array(&validations, |v| judging::validation(v).unwrap()));
    assert_eq!(bytes, include_bytes!("fixtures/batch_validation.json"));
    for (original, value) in validations
        .iter()
        .zip(read::read_json(&bytes).unwrap().as_array().unwrap())
    {
        assert_eq!(*original, read::read_validation(value).unwrap());
    }
    let scores = [
        r::AggregateScore::Points {
            aggregation: r::Aggregation::Sum,
            value: score,
            max: scale,
            full: false,
            selection: None,
            groups: None,
        },
        r::AggregateScore::Incomplete {
            aggregation: r::Aggregation::Min,
            missing: 1,
            selection: None,
            groups: None,
            full: None,
        },
        r::AggregateScore::NoTests {
            selection: None,
            groups: None,
        },
    ];
    let bytes = encode(&judging::serialized(&scores).unwrap());
    assert_eq!(bytes, include_bytes!("fixtures/batch_scores.json"));
    for (original, value) in scores
        .iter()
        .zip(read::read_json(&bytes).unwrap().as_array().unwrap())
    {
        assert_eq!(*original, read::read_aggregate_score(value).unwrap());
    }
}
#[test]
fn judged_report_encoder_vector_and_reader() {
    let mut report = tests::passing();
    report.details.shape = Some(ReportShape {
        judges: 1,
        ..ReportShape::default()
    });
    report.tests[0].judges = vec![judge(Some(r::JudgeResult::Scored {
        raw: r::Score::parse("12.5").unwrap(),
        scale: r::Score::parse("100").unwrap(),
    }))];
    report.tests[0].check = Some(r::CheckOutcome {
        kind: r::CheckKind::Judged {
            outcome: Box::new(r::JudgedCheck::Scored {
                raw: r::Score::parse("12.5").unwrap(),
                scale: r::Score::parse("100").unwrap(),
                role: r::JudgeRole::Checker,
            }),
        },
        diagnostic: false,
    });
    report.tests[0].score = r::Score::parse("12.5");
    report.tests[0].verdict = Some(r::TestVerdict::Scored);
    report.result.verdict = r::JobVerdict::Scored;
    report.result.primary_verdict = r::JobVerdict::Scored;
    report.result.counts.by_verdict.passed = 0;
    report.result.counts.by_verdict.scored = 1;
    report.details.pre_delivery_exit.code = 1;
    report.details.score = Some(r::AggregateScore::Points {
        aggregation: r::Aggregation::Sum,
        value: r::Score::parse("12.5").unwrap(),
        max: r::Score::parse("100").unwrap(),
        full: false,
        selection: None,
        groups: None,
    });
    let bytes = encode_report_data(&report).unwrap();
    assert_eq!(bytes, include_bytes!("fixtures/batch_scored_report.json"));
    assert_eq!(
        read::read_document_kind(&bytes).unwrap(),
        r::DocumentKind::JobReport
    );
    let parsed = read::read_json(&bytes).unwrap();
    assert_eq!(
        read::read_judged_check(&parsed["tests"][0]["check"]).unwrap(),
        match &report.tests[0].check.as_ref().unwrap().kind {
            r::CheckKind::Judged { outcome } => *outcome.clone(),
            _ => unreachable!(),
        }
    );
}
/// A capped head of `byte` whose full value is maximally long (`len` at
/// `u64::MAX`), so every member of the summary is at its serialized maximum.
fn maximal_text(byte: u8, cap: usize) -> r::JudgeText {
    r::JudgeText {
        head: vec![byte; cap],
        len: u64::MAX,
        sha256: [0xff; 32],
    }
}
#[test]
fn maximum_judge_message_and_diagnostic_fit_shape_and_reservation() {
    let mut vectors = Vec::new();
    for byte in [b'"', b'\\', 0] {
        let mut evidence = judge(Some(r::JudgeResult::JudgeFailed {
            class: r::JudgeFailClass::ProtocolUnsupported,
            reason: r::JudgeReason::PeerAllowanceExpired,
        }));
        evidence.role = r::JudgeRole::Interactor;
        evidence.execution = u32::MAX;
        evidence.report = Some(r::JudgeReport {
            path: Some("r99999/judge/report".into()),
            bytes: 65_536,
            encoding: Some(r::JudgeEncoding::Windows1251),
        });
        evidence.message = Some(maximal_text(byte, 4096));
        evidence.stderr = Some(maximal_text(byte, 1024));
        let value = judging::judge(&evidence).unwrap();
        let encoded = encode(&value);
        // Table sums of report §3.7.1, below the 11 KiB and 2.5 KiB bounds.
        assert!(encoded.len() <= 10_928, "{}", encoded.len());
        assert_eq!(
            read::read_judge(&read::read_json(&encoded).unwrap()).unwrap(),
            evidence
        );
        let validation = r::Validation {
            execution: u32::MAX,
            profile: r::JudgeProfile::Testlib,
            outcome: r::ValidationOutcome::ValidationFailed,
            stderr: Some(maximal_text(byte, 1024)),
        };
        let validation_value = judging::validation(&validation).unwrap();
        assert!(encode(&validation_value).len() <= 2_321);
        assert_eq!(
            read::read_validation(&read::read_json(&encode(&validation_value)).unwrap()).unwrap(),
            validation
        );
        vectors.push(value);
        vectors.push(validation_value);
        let mut report = tests::passing();
        report.tests[0].judges = vec![evidence];
        report.tests[0].validation = Some(validation);
        let shape = ReportShape {
            validator: true,
            judges: 1,
            ..ReportShape::default()
        };
        assert!(
            encode(&schema::test(&report.tests[0]).unwrap()).len() <= shape.test_bound().unwrap()
        );
        let bound = shaped_report_bound(3003, 1000, 0, shape).unwrap();
        assert_eq!(
            report_reservation(3003, 1000, 0, Some(shape)).unwrap(),
            2 * bound as u64
        );
        assert!(shaped_report_bound(3006, 1001, 0, shape).is_err());
    }
    assert_eq!(
        encode(&Value::Array(vectors)),
        include_bytes!("fixtures/batch_size_vectors.json")
    );
}
#[test]
fn invalid_judging_members_are_rejected() {
    for value in [
        serde_json::json!({"kind":"scored","raw":"01","scale":"100"}),
        serde_json::json!({"kind":"scored","raw":"101","scale":"100"}),
        serde_json::json!({"kind":"judge_failed","class":"wrong_answer","reason":"signal"}),
    ] {
        assert!(read::read_judge_result(&value).is_err());
    }
    assert!(read::read_aggregate_score(&serde_json::json!({"kind":"points","aggregation":"sum","value":"1","max":"2","full":true})).is_err());
    let mut value =
        read::read_json(include_bytes!("fixtures/batch_judges.json")).unwrap()[0].clone();
    value["message"]["truncated"] = true.into();
    assert!(read::read_judge(&value).is_err());
    let judges = read::read_json(include_bytes!("fixtures/batch_judges.json")).unwrap();
    // An eligible head in base64, and a hash that does not cover a whole value.
    let mut value = judges[0].clone();
    value["message"]["head"] = serde_json::json!({"bytes_b64": "bWVzc2FnZQ=="});
    assert!(read::read_judge(&value).is_err());
    let mut value = judges[0].clone();
    value["stderr"]["sha256"] = "f".repeat(64).into();
    assert!(read::read_judge(&value).is_err());
    // A failed extraction never names an extracted copy.
    let mut value = judges[8].clone();
    value["report"] = serde_json::json!({"path":"r00001/judge/report","bytes":"0","encoding":null});
    assert!(read::read_judge(&value).is_err());
    value["report"]["path"] = serde_json::Value::Null;
    assert!(read::read_judge(&value).is_ok());
    let mut report = read::read_json(include_bytes!("fixtures/passing.json")).unwrap();
    report["tests"][0]["check"] = serde_json::json!({"kind":"unchecked","reason":"not_verified"});
    assert!(read::read_document_kind(&serde_json::to_vec(&report).unwrap()).is_err());
    report["tests"][0]["check"] =
        serde_json::json!({"kind":"unchecked","reason":"checking_unverified"});
    assert!(read::read_document_kind(&serde_json::to_vec(&report).unwrap()).is_ok());
    report["tests"][0].as_object_mut().unwrap().remove("judges");
    assert!(read::read_document_kind(&serde_json::to_vec(&report).unwrap()).is_err());
}

#[test]
fn grouped_metadata_vectors_fit_the_amended_size_rows() {
    let vectors = read::read_json(include_bytes!("fixtures/subtask_size_vectors.json")).unwrap();
    let role = read::read_role(&vectors["role"]).unwrap();
    assert_eq!(
        read::read_json(&encode(&roles::role(&role).unwrap())).unwrap(),
        vectors["role"]
    );
    assert!(encode(&roles::role(&role).unwrap()).len() <= 22 * 1024);
    let judge = read::read_judge(&vectors["judge"]).unwrap();
    assert_eq!(
        read::read_json(&encode(&judging::judge(&judge).unwrap())).unwrap(),
        vectors["judge"]
    );
    assert!(encode(&judging::judge(&judge).unwrap()).len() <= 11 * 1024);
    judging::read_override(&vectors["override"]).unwrap();
    assert!(serde_json::to_vec(&vectors["override"]).unwrap().len() <= 1024);
    let group: r::GroupScore = serde_json::from_value(vectors["group"].clone()).unwrap();
    let size = serde_json::to_vec(&group).unwrap().len();
    assert!(size <= 5 * 1024 + 12 * group.tests.len());
    for vector in vectors["bounds"].as_array().unwrap() {
        let shape = ReportShape {
            validator: vector["validator"].as_bool().unwrap(),
            judges: vector["judges"].as_u64().unwrap() as u8,
            interactive: vector["interactive"].as_bool().unwrap(),
            persistent: false,
            output_file: vector["output_file"].as_bool().unwrap(),
            overrides: vector["overrides"].as_bool().unwrap(),
            named_roles: vector["named_roles"].as_u64().unwrap() as u8,
            groups: vector["groups"].as_u64().unwrap() as u8,
            group_members: vector["group_members"].as_u64().unwrap() as usize,
        };
        let (planned, tests, aggregates) = (
            vector["planned"].as_u64().unwrap() as usize,
            vector["tests"].as_u64().unwrap() as usize,
            vector["aggregates"].as_u64().unwrap() as usize,
        );
        assert_eq!(
            shaped_report_bound(planned, tests, aggregates, shape).unwrap() as u64,
            vector["bound"].as_u64().unwrap()
        );
        assert_eq!(
            report_reservation(planned, tests, aggregates, Some(shape)).unwrap(),
            vector["reservation"].as_u64().unwrap()
        );
    }
    let mut report = read::read_json(include_bytes!("fixtures/passing.json")).unwrap();
    report["target"]["check"]["scoring"] = serde_json::json!({"kind":"groups"});
    report["tests"][0]["score"] = "1".into();
    assert!(judging::validate_members(&report).is_err());
}

#[test]
fn grouped_reports_require_aggregates_for_nonempty_and_empty_selections() {
    let groups = [score_group("g", &["a"], &[])];
    for scoring in group_scoring_modes() {
        for selected in [true, false] {
            let valid = group_report(scoring, &groups, selected);
            read::read_document_kind(&serde_json::to_vec(&valid).unwrap()).unwrap();

            let mut invalid = valid.clone();
            invalid["result"]["score"] = serde_json::Value::Null;
            assert!(read::read_document_kind(&serde_json::to_vec(&invalid).unwrap()).is_err());

            // A non-group aggregate cannot stand in for the required rows.
            let mut invalid = valid.clone();
            invalid["result"]["score"]["groups"] = serde_json::Value::Null;
            invalid["result"]["score"]["selection"] = serde_json::Value::Null;
            if selected {
                invalid["result"]["score"]["aggregation"] = "sum".into();
            }
            assert!(read::read_document_kind(&serde_json::to_vec(&invalid).unwrap()).is_err());

            for aggregation in [r::Aggregation::Sum, r::Aggregation::Min] {
                let mut invalid = valid.clone();
                let non_group = match scoring {
                    r::Scoring::Groups => r::Scoring::PassFail,
                    r::Scoring::Points { scale, .. } => r::Scoring::Points { scale, aggregation },
                    _ => unreachable!(),
                };
                invalid["target"]["check"]["scoring"] = serde_json::to_value(non_group).unwrap();
                assert!(read::read_document_kind(&serde_json::to_vec(&invalid).unwrap()).is_err());
            }
        }
    }
}

#[test]
fn grouped_incomplete_totals_require_support_and_exact_selected_missing_counts() {
    let complete = [score_group("g", &["a"], &[])];
    let cut = [score_group("g", &["a", "b"], &[])];
    let dependency = [
        score_group("gate", &["b"], &[]),
        score_group("dependent", &["a"], &["gate"]),
    ];
    for scoring in group_scoring_modes() {
        let valid = group_report(scoring, &complete, true);
        // Full rows cannot produce an incomplete total, regardless of count.
        for missing in [0, 1] {
            let mut invalid = valid.clone();
            make_incomplete(&mut invalid, missing);
            assert!(read::read_aggregate_score(&invalid["result"]["score"]).is_err());
        }

        // A cut group alone is excluded from the total, not counted incomplete.
        let mut invalid = group_report(scoring, &cut, true);
        read::read_document_kind(&serde_json::to_vec(&invalid).unwrap()).unwrap();
        make_incomplete(&mut invalid, 0);
        assert!(read::read_aggregate_score(&invalid["result"]["score"]).is_err());

        // A counted group depending on an untouched group legitimately gives
        // an incomplete total with no missing selected fractions (N0-G06).
        let valid_dependency = group_report(scoring, &dependency, true);
        assert_eq!(valid_dependency["result"]["score"]["missing"], 0);
        read::read_document_kind(&serde_json::to_vec(&valid_dependency).unwrap()).unwrap();
        let mut invalid = valid_dependency;
        invalid["result"]["score"]["missing"] = 1.into();
        read::read_aggregate_score(&invalid["result"]["score"]).unwrap();
        assert!(read::read_document_kind(&serde_json::to_vec(&invalid).unwrap()).is_err());

        // Selected score-less evidence must belong to an incomplete row.
        let mut missing = valid;
        missing["tests"][0]["answer"] = "absent".into();
        missing["tests"][0]["answer_sha256"] = serde_json::Value::Null;
        missing["tests"][0]["check"] = serde_json::json!({"kind":"unchecked","reason":"no_answer"});
        missing["tests"][0]["verdict"] = serde_json::json!({"kind":"unchecked"});
        missing["tests"][0]["score"] = serde_json::Value::Null;
        for key in ["verdict", "primary_verdict"] {
            missing["result"][key] = "unchecked".into();
        }
        missing["result"]["pre_delivery_exit"]["code"] = 4.into();
        missing["result"]["counts"]["by_verdict"]["passed"] = 0.into();
        missing["result"]["counts"]["by_verdict"]["unchecked"] = 1.into();
        assert!(read::read_document_kind(&serde_json::to_vec(&missing).unwrap()).is_err());
        make_incomplete(&mut missing, 1);
        missing["result"]["score"]["groups"][0]["state"] = "incomplete".into();
        missing["result"]["score"]["groups"][0]
            .as_object_mut()
            .unwrap()
            .remove("value");
        read::read_document_kind(&serde_json::to_vec(&missing).unwrap()).unwrap();

        let mut missing_dependency = group_report(scoring, &dependency, true);
        missing_dependency["tests"] = missing["tests"].clone();
        for key in ["verdict", "primary_verdict", "pre_delivery_exit", "counts"] {
            missing_dependency["result"][key] = missing["result"][key].clone();
        }
        missing_dependency["result"]["score"]["missing"] = 1.into();
        read::read_document_kind(&serde_json::to_vec(&missing_dependency).unwrap()).unwrap();
        missing_dependency["result"]["score"]["missing"] = 0.into();
        read::read_aggregate_score(&missing_dependency["result"]["score"]).unwrap();
        assert!(
            read::read_document_kind(&serde_json::to_vec(&missing_dependency).unwrap()).is_err()
        );

        // The aggregate shape alone permits one missing test, but this
        // complete selection cannot claim an incomplete row with full evidence.
        let mut invalid = group_report(scoring, &complete, true);
        invalid["result"]["score"] = missing["result"]["score"].clone();
        read::read_aggregate_score(&invalid["result"]["score"]).unwrap();
        assert!(read::read_document_kind(&serde_json::to_vec(&invalid).unwrap()).is_err());
    }
}

fn score_group(name: &str, tests: &[&str], requires: &[&str]) -> r::ScoreGroup {
    r::ScoreGroup {
        name: name.into(),
        points: 1,
        policy: r::GroupPolicy::Min,
        tests: tests.iter().map(|s| (*s).into()).collect(),
        requires: requires.iter().map(|s| (*s).into()).collect(),
    }
}

fn group_scoring_modes() -> [r::Scoring; 2] {
    [
        r::Scoring::Groups,
        r::Scoring::Points {
            scale: r::Score::parse("100").unwrap(),
            aggregation: r::Aggregation::Groups,
        },
    ]
}

fn group_report(
    scoring: r::Scoring,
    groups: &[r::ScoreGroup],
    selected: bool,
) -> serde_json::Value {
    let mut report = read::read_json(include_bytes!("fixtures/passing.json")).unwrap();
    let points = matches!(scoring, r::Scoring::Points { .. });
    let test_score = points.then(|| r::Score::parse("100").unwrap());
    let selected_tests = [("a", &r::TestVerdict::Passed, test_score)];
    let score = r::aggregate_groups(
        scoring,
        groups,
        if selected { &selected_tests } else { &[] },
    )
    .unwrap();
    report["target"] = serde_json::json!({
        "name": "solution", "language": "python", "profile": null,
        "build_free": true, "compare": if points { serde_json::Value::Null } else { serde_json::json!({"kind":"tokens"}) },
        "check": r::CheckConfig {
            run_twice: None,
            kind: if points { r::CheckMode::Checker } else { r::CheckMode::Compare },
            scoring,
            ..r::CheckConfig::default()
        },
        "io": null, "run_deadline": null, "published_limits": null, "local_limits": []
    });
    report["fingerprints"] = serde_json::json!({
        "source": "0".repeat(64), "tests": "0".repeat(64), "judge": "0".repeat(64)
    });
    report["result"]["score"] = serde_json::to_value(&score).unwrap();
    if selected {
        report["tests"][0]["score"] = serde_json::to_value(test_score).unwrap();
        if points {
            report["tests"][0]["check_override"] =
                serde_json::json!({"kind":"compare","compare":{"kind":"tokens"}});
            for key in ["verdict", "primary_verdict"] {
                report["result"][key] = "scored".into();
            }
            report["result"]["pre_delivery_exit"]["code"] =
                if matches!(score, r::AggregateScore::Points { full: true, .. }) {
                    0.into()
                } else {
                    1.into()
                };
        }
    } else {
        report["tests"] = serde_json::json!([]);
        report["executions"] = serde_json::json!([]);
        for key in ["verdict", "primary_verdict"] {
            report["result"][key] = "no_tests".into();
        }
        report["result"]["pre_delivery_exit"]["code"] = 4.into();
        report["result"]["counts"]["tests"] = 0.into();
        for counts in ["primary", "by_verdict", "by_class"] {
            for value in report["result"]["counts"][counts]
                .as_object_mut()
                .unwrap()
                .values_mut()
            {
                *value = 0.into();
            }
        }
    }
    report
}

fn make_incomplete(report: &mut serde_json::Value, missing: u32) {
    let score = &mut report["result"]["score"];
    *score = serde_json::json!({
        "kind":"incomplete", "aggregation":"groups", "missing":missing, "full":false,
        "selection":score["selection"], "groups":score["groups"]
    });
}

#[test]
fn batch_check_configs_round_trip() {
    let mut configs = vec![r::CheckConfig::default()];
    for aggregation in [r::Aggregation::Sum, r::Aggregation::Min] {
        configs.push(r::CheckConfig {
            run_twice: None,
            kind: r::CheckMode::Checker,
            answer: r::AnswerPolicy::None,
            scoring: r::Scoring::Points {
                scale: r::Score::parse("100").unwrap(),
                aggregation,
            },
            display: r::DisplayProfile::JudgeCf,
            interactive: None,
        });
    }
    let bytes = encode(&array(&configs, |v| judging::config(v).unwrap()));
    assert_eq!(bytes, include_bytes!("fixtures/batch_check_configs.json"));
    for (original, value) in configs
        .iter()
        .zip(read::read_json(&bytes).unwrap().as_array().unwrap())
    {
        assert_eq!(*original, read::read_check_config(value).unwrap());
    }
}

#[test]
fn judged_check_variants_encoder_vectors_and_round_trips() {
    use r::{CheckingUnchecked as U, JudgeFail as F, JudgeRole as R, JudgedCheck as C};
    let checks = [
        C::Rejected {
            fail: F::WrongAnswer,
            role: R::Checker,
        },
        C::Rejected {
            fail: F::PresentationError,
            role: R::Interactor,
        },
        C::Scored {
            raw: r::Score::parse("12.5").unwrap(),
            scale: r::Score::parse("100").unwrap(),
            role: R::Checker,
        },
        C::JudgeFailed {
            class: r::JudgeFailClass::TestDataError,
            role: R::Validator,
            reason: r::JudgeReason::InvalidInput,
        },
        C::Unchecked {
            reason: U::CheckingUnverified,
        },
        C::Unchecked {
            reason: U::CheckingInterrupted,
        },
    ];
    let bytes = encode(&array(&checks, |v| {
        schema::check(&r::CheckKind::Judged {
            outcome: Box::new(v.clone()),
        })
        .unwrap()
    }));
    assert_eq!(bytes, include_bytes!("fixtures/batch_checks.json"));
    for (original, value) in checks
        .iter()
        .zip(read::read_json(&bytes).unwrap().as_array().unwrap())
    {
        assert_eq!(*original, read::read_judged_check(value).unwrap());
    }
}

#[test]
fn supplied_judge_fingerprint_validates_wire_form_without_recomputing() {
    let mut value: serde_json::Value =
        serde_json::from_slice(include_bytes!("fixtures/passing.json")).unwrap();
    value["fingerprints"] =
        serde_json::json!({"source": "0".repeat(64), "tests": "1".repeat(64), "judge": null});
    for valid in [
        serde_json::Value::Null,
        serde_json::Value::String("a".repeat(64)),
        serde_json::Value::String("0".repeat(64)),
    ] {
        value["fingerprints"]["judge"] = valid;
        judging::validate_members(&value).unwrap();
    }
    for invalid in [
        serde_json::json!("A".repeat(64)),
        serde_json::json!("g".repeat(64)),
        serde_json::json!("a".repeat(63)),
        serde_json::json!("a".repeat(65)),
        serde_json::json!(1),
    ] {
        value["fingerprints"]["judge"] = invalid;
        assert!(judging::validate_members(&value).is_err());
    }
}

#[test]
fn all_six_failure_classes_round_trip() {
    use r::{JudgeFailClass as C, JudgeReason as R};
    let rows = [
        (C::DeclaredFail, R::DeclaredFail, "declared_fail"),
        (
            C::ProtocolUnsupported,
            R::ExitUnsupported,
            "protocol_unsupported",
        ),
        (C::ReportInvalid, R::ReportMalformed, "report_invalid"),
        (C::ArtefactInvalid, R::ToutMissing, "artefact_invalid"),
        (C::Crashed, R::Signal, "crashed"),
        (C::TestDataError, R::ValidationFailed, "test_data_error"),
    ];
    assert_eq!(rows.len(), 6);
    for (class, reason, token) in rows {
        let evidence = r::JudgeResult::JudgeFailed { class, reason };
        let bytes = encode(&judging::serialized(&evidence).unwrap());
        let value = read::read_json(&bytes).unwrap();
        assert_eq!(value["class"], token);
        assert_eq!(read::read_judge_result(&value).unwrap(), evidence);
        // Validator failures live in validation/check, rather than judges[].
        if class != C::TestDataError {
            let mut wrapped = judge(Some(evidence));
            if class == C::ArtefactInvalid {
                wrapped.role = r::JudgeRole::Interactor;
            }
            if class == C::ReportInvalid {
                wrapped.message = None;
            }
            let value = read::read_json(&encode(&judging::judge(&wrapped).unwrap())).unwrap();
            assert_eq!(value["result"]["class"], token);
            assert_eq!(read::read_judge(&value).unwrap(), wrapped);
        }
        let outcome = r::JudgedCheck::JudgeFailed {
            class,
            reason,
            role: match class {
                C::TestDataError => r::JudgeRole::Validator,
                C::ArtefactInvalid => r::JudgeRole::Interactor,
                _ => r::JudgeRole::Checker,
            },
        };
        let bytes = encode(
            &schema::check(&r::CheckKind::Judged {
                outcome: Box::new(outcome.clone()),
            })
            .unwrap(),
        );
        let value = read::read_json(&bytes).unwrap();
        assert_eq!(value["class"], token);
        assert_eq!(read::read_judged_check(&value).unwrap(), outcome);
    }
}

#[test]
fn nanounit_aggregation_and_score_wire_edges() {
    let scale = r::Score::parse("1").unwrap();
    let aggregate = r::aggregate_score(
        r::Scoring::Points {
            scale,
            aggregation: r::Aggregation::Sum,
        },
        &[
            r::Score::parse("0.999999999"),
            r::Score::parse("0.000000001"),
        ],
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        aggregate,
        r::AggregateScore::Points {
            aggregation: r::Aggregation::Sum,
            value: scale,
            max: r::Score::parse("2").unwrap(),
            full: false,
            selection: None,
            groups: None,
        }
    );
    let value = read::read_json(&encode(&judging::serialized(&aggregate).unwrap())).unwrap();
    assert_eq!(value["value"], "1");
    assert_eq!(scale.nanounits(), 1_000_000_000);
    for (text, units) in [
        ("0", 0),
        ("0.000000001", 1),
        ("12.5", 12_500_000_000),
        ("10000000000000", 10_000_000_000_000 * r::Score::UNIT),
        ("99999999999999.999999999", r::Score::MAX),
    ] {
        let score = r::Score::new(units).unwrap();
        assert_eq!(r::Score::parse(text), Some(score));
        let bytes = encode(&judging::serialized(&score).unwrap());
        assert_eq!(bytes, format!("\"{text}\"").as_bytes());
        let decoded: r::Score = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(decoded.nanounits(), units);
    }
    for invalid in ["012", "1.50", "1.", ".5", "-1", "1e3"] {
        let bytes = serde_json::to_vec(invalid).unwrap();
        assert!(
            serde_json::from_slice::<r::Score>(&bytes).is_err(),
            "{invalid}"
        );
    }
    assert!(serde_json::from_slice::<r::Score>(b"12.5").is_err());
}

#[test]
fn display_profiles_change_only_target_check_display() {
    let fixture = tests::ready_support::Fixture::new();
    fixture.write("problem/main.py", "pass\n");
    let mut report = tests::passing();
    report.target = Some(fixture.target("python", ""));
    report.comparator = None;
    report.tests[0].verdict = Some(r::TestVerdict::PresentationError);
    report.tests[0].check = Some(r::CheckOutcome {
        kind: r::CheckKind::Judged {
            outcome: Box::new(r::JudgedCheck::Rejected {
                fail: r::JudgeFail::PresentationError,
                role: r::JudgeRole::Checker,
            }),
        },
        diagnostic: false,
    });
    report.tests[0].judges = vec![judge(Some(r::JudgeResult::Rejected {
        fail: r::JudgeFail::PresentationError,
    }))];
    report.result.verdict = r::JobVerdict::PresentationError;
    report.result.primary_verdict = r::JobVerdict::PresentationError;
    report.result.counts.by_verdict.passed = 0;
    report.result.counts.by_verdict.presentation_error = 1;
    report.details.pre_delivery_exit = crate::jobs::engine::pre_delivery_exit(
        r::JobKind::Test,
        r::JobVerdict::PresentationError,
        None,
        None,
    );
    report.details.roles = vec![r::RoleReport {
        name: None,
        role: r::RoleName::Checker,
        profile: Some(r::JudgeProfile::Testlib),
        origin: r::RoleOrigin::Prebuilt {
            program: r::JudgeText::new(b"checker", 128),
        },
        build: None,
        capture: r::RoleCapture {
            checked: true,
            sources: vec![r::JudgeText::new(b"checker", 128)],
            sources_dropped: 0,
            support_files: Vec::new(),
            support_files_dropped: 0,
            counts: [1, 0],
            bytes: 1,
            lists_sha256: [0; 32],
            content_sha256: [0; 32],
        },
        provenance: r::RoleProvenance::Declared,
    }];
    report.details.shape = Some(ReportShape {
        judges: 1,
        ..ReportShape::default()
    });
    report.tests[0].execution_count = 2;
    report.result.counts.primary.planned = 2;
    report.result.counts.primary.started = 2;
    report.result.counts.by_class.nonzero_exit = 1;
    report.details.target = Some(crate::jobs::engine::Target {
        debug: None,
        pattern: None,
        name: Some("solution".into()),
        language: Some("python".into()),
        profile: None,
        build_free: true,
        compare: None,
        check: None,
        io: None,
        run_deadline: None,
        published_limits: None,
        local_limits: Vec::new(),
    });
    let mut checker = report.executions[0].clone();
    checker.plan = crate::jobs::engine::wire_fixture_plan(
        1,
        crate::jobs::engine::Role::Checker { test: "a".into() },
    );
    checker.plan.stage = crate::jobs::engine::Stage::Checker;
    checker.run = Some(crate::jobs::engine::wire_fixture_run(1));
    checker.spec.as_mut().unwrap().path =
        Some(std::path::PathBuf::from("r00001").join("spec.json"));
    checker.record.as_mut().unwrap().path =
        Some(std::path::PathBuf::from("r00001").join("record.json"));
    let mut summary = tests::small_summary();
    let crate::jobs::engine::ExecutionRecord::Started(root) =
        std::sync::Arc::make_mut(&mut summary.record)
    else {
        unreachable!()
    };
    root.status = crate::supervisor::Termination::Exited { code: 2 };
    summary.class = r::RunClass::NonzeroExit { code: 2 };
    checker.evidence = Some(summary.record.clone());
    checker.summary = Some(std::sync::Arc::new(summary));
    checker.result.class = Some(r::RunClass::NonzeroExit { code: 2 });
    report.executions.push(checker);
    let mut documents = Vec::new();
    // Report §2.8 requires the deciding judge's role; profiles change only
    // the label and retain the presentation-error and judge qualifiers.
    for (profile, expected) in [
        (r::DisplayProfile::Cpf, "PE  presentation error  checker"),
        (
            r::DisplayProfile::JudgeCf,
            "WA  presentation error  checker",
        ),
    ] {
        report.details.target.as_mut().unwrap().check = Some(r::CheckConfig {
            run_twice: None,
            display: profile,
            kind: r::CheckMode::Checker,
            ..r::CheckConfig::default()
        });
        assert_eq!(
            r::render_label(&r::label_for_profile(
                r::LabelSubject::Test {
                    verdict: report.tests[0].verdict.as_ref().unwrap(),
                    class: None,
                    check: report.tests[0].check.as_ref()
                },
                &r::DisplayContext::default(),
                profile,
            )),
            expected
        );
        assert_eq!(report.details.pre_delivery_exit.code, 1);
        let bytes = encode_report_data(&report).unwrap();
        let mut value = read::read_json(&bytes).unwrap();
        assert_eq!(
            value["target"]["check"]["display"],
            if profile == r::DisplayProfile::Cpf {
                "cpf"
            } else {
                "judge_cf"
            }
        );
        value["target"]["check"]["display"] = serde_json::json!("cpf");
        let mut restored = report.clone();
        restored
            .details
            .target
            .as_mut()
            .unwrap()
            .check
            .as_mut()
            .unwrap()
            .display = r::DisplayProfile::Cpf;
        let restored_bytes = encode_report_data(&restored).unwrap();
        assert_eq!(read::read_json(&restored_bytes).unwrap(), value);
        documents.push(restored_bytes);
    }
    assert_eq!(documents[0], documents[1]);
}

#[test]
fn judging_string_tokens_reject_externally_tagged_objects() {
    use super::session_tests::reject_fixture_object_strings as reject;
    reject(
        include_bytes!("fixtures/batch_check_configs.json"),
        read::read_check_config,
    );
    reject(
        include_bytes!("fixtures/interactive_configs.json"),
        read::read_check_config,
    );
    reject(
        include_bytes!("fixtures/batch_checks.json"),
        read::read_judged_check,
    );
    reject(
        include_bytes!("fixtures/batch_judges.json"),
        read::read_judge,
    );
    reject(
        include_bytes!("fixtures/batch_validation.json"),
        read::read_validation,
    );
    reject(
        include_bytes!("fixtures/batch_scores.json"),
        read::read_aggregate_score,
    );
    // Include every JudgeResult variant independently of the containing judge.
    for judge in read::read_json(include_bytes!("fixtures/batch_judges.json"))
        .unwrap()
        .as_array()
        .unwrap()
    {
        if !judge["result"].is_null() {
            for (path, invalid) in session_tests::object_string_vectors(&judge["result"]) {
                assert!(
                    read::read_judge_result(&invalid).is_err(),
                    "{path}: {invalid}"
                );
            }
        }
    }
    let mut future = read::read_json(include_bytes!("fixtures/interactive_configs.json")).unwrap();
    future[0]["interactive"]["future"] = serde_json::json!({"anything": true});
    assert!(read::read_check_config(&future[0]).is_ok());
}
