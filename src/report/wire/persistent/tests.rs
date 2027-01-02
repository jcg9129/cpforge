use super::*;

fn report() -> Json {
    serde_json::from_slice(include_bytes!("../fixtures/persistent_report.json")).unwrap()
}

#[test]
fn schema2_membership_passes_the_reader_used_by_fsck() {
    let value = report();
    validate(&value).unwrap();
    read::validate_job_source(&value, serde_json::to_vec(&value).unwrap().len()).unwrap();
    assert!(matches!(
        read::read_execution_role(&value["executions"][0]["role"]).unwrap(),
        e::Role::Session { session: 0 }
    ));
}

#[test]
fn membership_indices_ranges_positions_and_totals_are_cross_checked() {
    let original = report();
    let mutations: &[fn(&mut Json)] = &[
        |v| v["sessions"][0]["index"] = 1.into(),
        |v| v["sessions"][0]["solution"] = 1.into(),
        |v| v["sessions"][0]["solution"] = 100.into(),
        |v| v["sessions"][0]["tests"] = json!(["a", "a"]),
        |v| v["sessions"][0]["tests"] = json!(["b"]),
        |v| v["sessions"][0]["ended_by"] = "b".into(),
        |v| v["sessions"][0]["ended_by"] = "a".into(),
        |v| v["sessions"][0]["unconsumed"] = "1".into(),
        |v| v["tests"][0]["solution"] = 1.into(),
        |v| v["tests"][0]["executions"] = json!({"first":0,"count":2}),
        |v| v["tests"][0]["session"]["persistent"]["position"] = 1.into(),
        |v| v["tests"][0]["session"]["persistent"]["session"] = 1.into(),
        |v| v["tests"][0]["session"]["persistent"]["unconsumed"] = "01".into(),
        |v| v["tests"][0]["session"] = Json::Null,
        |v| v["target"]["check"]["interactive"]["persistent"] = false.into(),
        |v| v["executions"][0]["stage"] = "checker".into(),
    ];
    for (index, mutate) in mutations.iter().enumerate() {
        let mut invalid = original.clone();
        mutate(&mut invalid);
        assert!(validate(&invalid).is_err(), "mutation {index}: {invalid}");
    }
}

#[test]
fn schema1_refuses_each_new_member_even_when_inactive() {
    let original: Json =
        serde_json::from_slice(include_bytes!("../fixtures/schema1_passing.json")).unwrap();
    validate(&original).unwrap();
    let mutations: &[fn(&mut Json)] = &[
        |v| v["sessions"] = json!([]),
        |v| v["target"]["check"]["interactive"] = json!({"persistent":false}),
        |v| v["tests"][0]["session"] = json!({"persistent":null}),
        |v| v["tests"][0]["verdict"] = json!({"kind":"not_run","reason":"session_ended"}),
        |v| v["executions"][0]["role"] = json!({"kind":"session","session":0}),
    ];
    for mutate in mutations {
        let mut invalid = original.clone();
        mutate(&mut invalid);
        assert_eq!(
            validate(&invalid),
            Err(Error("persistent members require report schema 2"))
        );
    }
}

#[test]
fn persistent_target_still_requires_relay_and_interactor_authority() {
    let mut value = report()["target"]["check"].clone();
    super::super::judging::read_check_config(&value).unwrap();
    value["interactive"]["mode"] = "direct".into();
    assert!(super::super::judging::read_check_config(&value).is_err());
    value["interactive"]["mode"] = "relay".into();
    value["interactive"]["checking"] = "checker".into();
    assert!(super::super::judging::read_check_config(&value).is_err());
}

#[test]
fn ordered_membership_and_session_ended_distinguish_global_admission_closure() {
    let mut value = report();
    let mut second = value["tests"][0].clone();
    second["id"] = "b".into();
    second["executions"] = json!({"first":2,"count":1});
    second["session"]["persistent"]["position"] = 1.into();
    value["tests"].as_array_mut().unwrap().push(second);
    let mut interactor = value["executions"][1].clone();
    interactor["index"] = 2.into();
    interactor["role"]["test"] = "b".into();
    value["executions"].as_array_mut().unwrap().push(interactor);
    value["sessions"][0]["tests"] = json!(["a", "b"]);
    validate(&value).unwrap();
    let mut invalid = value.clone();
    invalid["sessions"][0]["tests"] = json!(["b", "a"]);
    assert!(validate(&invalid).is_err());
    value["sessions"][0]["ended_by"] = "a".into();
    value["tests"][0]["verdict"] = json!({"kind":"wrong_answer"});
    value["tests"][1]["verdict"] = json!({"kind":"not_run","reason":"session_ended"});
    value["tests"][1]["session"] = Json::Null;
    value["executions"][2]["coverage"] = json!({"kind":"skipped","reason":"session_ended"});
    validate(&value).unwrap();
    value["tests"][0]["verdict"] = json!({"kind":"cancelled"});
    assert!(validate(&value).is_err());
    value["tests"][1]["verdict"]["reason"] = "admission_closed".into();
    value["executions"][2]["coverage"]["reason"] = "admission_closed".into();
    validate(&value).unwrap();
}

#[test]
fn test_encoding_uses_shared_solution_outside_its_execution_range() {
    let value = report();
    let mut test = super::super::tests::passing().tests.remove(0);
    test.check = None;
    test.first_execution = 1;
    test.execution_count = 1;
    test.session = Some(Box::new(
        super::super::session::read_session(&value["tests"][0]["session"]).unwrap(),
    ));
    let sessions: Vec<r::PersistentSession> =
        serde_json::from_value(value["sessions"].clone()).unwrap();
    let encoded = super::super::schema::test_in_session(&test, &sessions).unwrap();
    let decoded = read::read_json(&super::super::value::encode(&encoded)).unwrap();
    assert_eq!(decoded["solution"], 0);
    assert_eq!(decoded["executions"]["first"], 1);
}

#[test]
fn persistent_metadata_and_membership_fit_reserved_rows_at_maximal_values() {
    let mut session = super::super::session_tests::max_session();
    session.checking = r::InteractiveChecking::Interactor;
    session.persistent = Some(r::PersistentParticipation {
        session: u32::MAX,
        position: u32::MAX,
        unconsumed: u64::MAX,
        s_cpu_us: Some(u64::MAX),
        s_wall_us: Some(u64::MAX),
    });
    let metadata = serde_json::to_vec(session.persistent.as_ref().unwrap()).unwrap();
    assert!(metadata.len() + 18 <= 256);
    let session = super::super::session::encode_session(&session).unwrap();
    let rerun = serde_json::to_vec(&super::super::session_tests::max_rerun()).unwrap();
    assert!(session.len() + rerun.len() <= 19 * 1024);
    let membership = r::PersistentSession {
        index: u32::MAX,
        solution: u32::MAX,
        tests: (0..1000)
            .map(|i| format!("{i:04}{}", "x".repeat(60)))
            .collect(),
        ended_by: Some(format!("0999{}", "x".repeat(60))),
        unconsumed: u64::MAX,
    };
    let encoded = sessions(&[membership]).unwrap();
    assert!(super::super::value::encode(&encoded).len() <= 100_258);
}

#[test]
fn legacy_interactive_reports_remain_readable_without_new_members() {
    let mut value: Json =
        serde_json::from_slice(include_bytes!("../fixtures/interactive_report.json")).unwrap();
    value.as_object_mut().unwrap().remove("sessions");
    value["target"]["check"]["interactive"]
        .as_object_mut()
        .unwrap()
        .remove("persistent");
    value["tests"][0]["session"]
        .as_object_mut()
        .unwrap()
        .remove("persistent");
    value["target"].as_object_mut().unwrap().remove("debug");
    for version in [1, 2] {
        value["schema"] = version.into();
        let bytes = serde_json::to_vec(&value).unwrap();
        read::read_document_kind(&bytes).unwrap();
        read::validate_job_source(&value, bytes.len()).unwrap();
    }
}

#[test]
fn preparation_failure_has_no_case_participation_and_is_not_an_accepted_case() {
    for verdict in ["cancelled", "infrastructure", "checker_failed"] {
        let mut value = report();
        value["tests"][0]["session"] = Json::Null;
        value["tests"][0]["verdict"] = json!({"kind":verdict});
        value["sessions"][0]["ended_by"] = "a".into();
        // A preparation failure must not erase actual I admission.
        assert!(validate(&value).is_err());
        value["executions"][1]["coverage"] = json!({"kind":"not_started","reason":"setup"});
        validate(&value).unwrap();
    }
}

// Exercise both sides of publication, including the full fsck/source reader.
fn engine_report() -> e::ReportData {
    let vector = report();
    let mut data = super::super::tests::passing();
    data.comparator = None;
    let fixture = super::super::tests::ready_support::Fixture::new();
    data.target = Some(fixture.target("python", ""));
    data.details.problem.as_mut().unwrap().kind = "interactive".into();
    data.details.target = Some(e::Target {
        judge_limits: None,
        debug: None,
        pattern: None,
        name: Some("solution".into()),
        language: Some("python".into()),
        profile: None,
        build_free: true,
        compare: None,
        check: Some(read::read_check_config(&vector["target"]["check"]).unwrap()),
        io: None,
        run_deadline: None,
        published_limits: None,
        local_limits: Vec::new(),
    });
    data.details.shape = Some(super::super::ReportShape {
        interactive: true,
        persistent: true,
        ..Default::default()
    });
    data.details.sessions = serde_json::from_value(vector["sessions"].clone()).unwrap();
    data.tests[0].check = None;
    data.tests[0].first_execution = 1;
    data.tests[0].session = Some(Box::new(
        read::read_session(&vector["tests"][0]["session"]).unwrap(),
    ));
    data.executions[0].plan = e::wire_fixture_plan(0, e::Role::Session { session: 0 });
    let mut interactor = data.executions[0].clone();
    interactor.plan = e::wire_fixture_plan(1, e::Role::Interactor { test: "a".into() });
    interactor.plan.stage = e::Stage::Interactor;
    interactor.plan.set_test(Some(data.tests[0].frozen.clone()));
    interactor.run = Some(e::wire_fixture_run(1));
    interactor.spec.as_mut().unwrap().path = Some("r00001/spec.json".into());
    interactor.record.as_mut().unwrap().path = Some("r00001/record.json".into());
    data.executions.push(interactor);
    data.result.counts.primary.planned = 2;
    data.result.counts.primary.started = 2;
    data.result.counts.by_class.exited_zero = 2;
    data
}

#[test]
fn persistent_publication_and_full_reader_agree_on_case_admission() {
    let started = engine_report();
    let bytes = super::super::encode_report_data(&started).unwrap();
    read::validate_job_source(&read::read_json(&bytes).unwrap(), bytes.len()).unwrap();
    for verdict in [
        r::TestVerdict::Infrastructure,
        r::TestVerdict::Cancelled,
        r::TestVerdict::CheckerFailed,
        r::TestVerdict::NotRun {
            reason: r::SkipReason::AdmissionClosed,
        },
    ] {
        let mut data = started.clone();
        data.tests[0].session = None;
        data.tests[0].verdict = Some(verdict);
        data.details.sessions[0].ended_by = Some("a".into());
        // A started I always needs participation, even for a not-run verdict.
        assert!(super::super::encode_report_data(&data).is_err());
        data.executions[1].result.coverage = r::Coverage::Skipped {
            reason: r::SkipReason::AdmissionClosed,
        };
        data.executions[1].summary = None;
        let bytes = super::super::encode_report_data(&data).unwrap();
        let value = read::read_json(&bytes).unwrap();
        read::validate_job_source(&value, bytes.len()).unwrap();
        assert!(value["tests"][0]["session"].is_null());
    }
}

#[test]
fn session_ended_member_round_trips_with_null_session_and_shared_solution() {
    let mut data = engine_report();
    data.details.sessions[0].tests.push("b".into());
    data.details.sessions[0].ended_by = Some("a".into());
    data.tests[0].verdict = Some(r::TestVerdict::WrongAnswer);
    let mut second = data.tests[0].clone();
    second.frozen.id = crate::names::Identifier::new("b").unwrap();
    second.first_execution = 2;
    second.session = None;
    second.class = None;
    second.verdict = Some(r::TestVerdict::NotRun {
        reason: r::SkipReason::SessionEnded,
    });
    let mut interactor = data.executions[1].clone();
    interactor.plan = e::wire_fixture_plan(2, e::Role::Interactor { test: "b".into() });
    interactor.plan.stage = e::Stage::Interactor;
    interactor.plan.set_test(Some(second.frozen.clone()));
    interactor.run = None;
    interactor.program = None;
    interactor.spec = None;
    interactor.record = None;
    interactor.summary = None;
    interactor.evidence = None;
    interactor.result.coverage = r::Coverage::Skipped {
        reason: r::SkipReason::SessionEnded,
    };
    interactor.result.class = None;
    data.tests.push(second);
    data.executions.push(interactor);
    data.result.counts.primary.planned = 3;
    let bytes = super::super::encode_report_data(&data).unwrap();
    let value = read::read_json(&bytes).unwrap();
    read::validate_job_source(&value, bytes.len()).unwrap();
    assert!(value["tests"][1]["session"].is_null());
    assert_eq!(value["tests"][1]["solution"], 0);
}
