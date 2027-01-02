//! Two-pass references and role evidence use the ordinary canonical writer.
use super::*;
use crate::{jobs::engine as e, report as r, supervisor as p};
use sha2::{Digest, Sha256};
use std::sync::Arc;

const SCRIPT: &[u8] = b"#!/bin/sh\nprintf '<result outcome=\"accepted\"/>' > \"$4\"\n";

fn report(bridge: bool, checker: bool) -> e::ReportData {
    let fixture = tests::ready_support::Fixture::new();
    let mut data = tests::passing();
    data.target = Some(fixture.target("python", ""));
    data.details.problem.as_mut().unwrap().kind = "run_twice".into();
    data.details.target = Some(e::Target {
        judge_limits: None,
        debug: None,
        pattern: None,
        name: Some("solution".into()),
        language: Some("python".into()),
        profile: None,
        build_free: true,
        compare: Some(crate::config::Comparator::Tokens),
        check: Some(r::CheckConfig {
            kind: if checker {
                r::CheckMode::Checker
            } else {
                r::CheckMode::Compare
            },
            run_twice: Some(r::RunTwiceConfig {
                bridge,
                checker_run1: checker,
            }),
            ..Default::default()
        }),
        io: None,
        run_deadline: None,
        published_limits: None,
        local_limits: Vec::new(),
    });
    data.details.shape = Some(ReportShape {
        judges: u8::from(bridge) + u8::from(checker),
        ..Default::default()
    });
    let mut roles = vec![e::Role::Pass {
        test: "a".into(),
        pass: 1,
    }];
    if bridge {
        roles.push(e::Role::Bridge { test: "a".into() });
    }
    roles.push(e::Role::Pass {
        test: "a".into(),
        pass: 2,
    });
    if checker {
        roles.push(e::Role::Checker { test: "a".into() });
    }
    let template = data.executions[0].clone();
    data.executions = roles
        .into_iter()
        .enumerate()
        .map(|(index, role)| {
            let index = index as u32;
            let mut execution = template.clone();
            execution.plan = e::wire_fixture_plan(index, role);
            execution.plan.stage = match execution.plan.role {
                e::Role::Bridge { .. } => e::Stage::Bridge,
                e::Role::Checker { .. } => e::Stage::Checker,
                _ => e::Stage::Run,
            };
            match execution.plan.role {
                e::Role::Bridge { .. } => execution.program = Some("bridge".into()),
                e::Role::Checker { .. } => execution.program = Some("checker".into()),
                _ => {}
            }
            execution.run = Some(e::wire_fixture_run(index));
            let dir = std::path::PathBuf::from(format!("r{index:05}"));
            execution.spec.as_mut().unwrap().path = Some(dir.join("spec.json"));
            execution.record.as_mut().unwrap().path = Some(dir.join("record.json"));
            let mut summary = tests::small_summary();
            summary.observation.capture_files[0] = Some(dir.join("out").join("stdout"));
            let e::ExecutionRecord::Started(root) = Arc::make_mut(&mut summary.record) else {
                unreachable!()
            };
            root.stdout = Some(p::StreamCapture {
                observed: 0,
                retained: Vec::new(),
                stored: 0,
                forwarded: 0,
                eof: true,
                exceeded_at: None,
                losses: Vec::new(),
                sink: Some(dir.join("out").join("stdout")),
            });
            execution.evidence = Some(summary.record.clone());
            execution.summary = Some(Arc::new(summary));
            execution
        })
        .collect();
    let test = &mut data.tests[0];
    test.passes = Some(e::Passes {
        run1: 0,
        bridge: bridge.then_some(1),
        run2: if bridge { 2 } else { 1 },
    });
    test.execution_count = data.executions.len() as u32;
    test.frozen.input.sha256 = Sha256::digest(b"").into();
    if let crate::tests_store::FrozenAnswer::Present { sha256, .. } = &mut test.frozen.answer {
        *sha256 = Sha256::digest(b"").into();
    }
    for execution in &data.executions {
        let (role, name) = match execution.plan.role {
            e::Role::Bridge { .. } => (r::JudgeRole::Bridge, "bridge"),
            e::Role::Checker { .. } => (r::JudgeRole::Checker, "checker"),
            _ => continue,
        };
        test.judges.push(r::Judge {
            role,
            name: None,
            execution: execution.plan.index,
            profile: r::JudgeProfile::Testlib,
            result: Some(r::JudgeResult::Passed),
            message: None,
            stderr: None,
            report: Some(r::JudgeReport {
                path: Some(format!("r{:05}/judge/report", execution.plan.index)),
                bytes: 28,
                encoding: Some(r::JudgeEncoding::Utf8),
            }),
        });
        let mut hash = Sha256::new();
        hash.update(1_u64.to_le_bytes());
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update(0_u64.to_le_bytes());
        let digest: [u8; 32] = hash.finalize().into();
        let mut content = Sha256::new();
        content.update(1_u64.to_le_bytes());
        content.update((name.len() as u64).to_le_bytes());
        content.update(name.as_bytes());
        content.update((SCRIPT.len() as u64).to_le_bytes());
        content.update(SCRIPT);
        data.details.roles.push(r::RoleReport {
            role: if role == r::JudgeRole::Bridge {
                r::RoleName::Bridge
            } else {
                r::RoleName::Checker
            },
            name: None,
            profile: Some(r::JudgeProfile::Testlib),
            origin: r::RoleOrigin::Prebuilt {
                program: r::JudgeText::new(name.as_bytes(), 128),
            },
            build: None,
            provenance: r::RoleProvenance::Declared,
            capture: r::RoleCapture {
                checked: true,
                sources: vec![r::JudgeText::new(name.as_bytes(), 128)],
                sources_dropped: 0,
                support_files: Vec::new(),
                support_files_dropped: 0,
                counts: [1, 0],
                bytes: SCRIPT.len() as u64,
                lists_sha256: digest,
                content_sha256: content.finalize().into(),
            },
        });
    }
    data.details.roles.sort_by_key(|r| r.role);
    data.result.counts.primary.planned = data.executions.len() as u32;
    data.result.counts.primary.started = data.executions.len() as u32;
    data.result.counts.by_class.exited_zero = data.executions.len() as u32;
    data
}

#[test]
fn two_pass_wire_vectors_round_trip_on_both_platform_encodings() {
    let reports = [(false, false), (true, false), (true, true)].map(|(b, c)| report(b, c));
    assert_eq!(
        encode(&Value::Array(
            reports
                .iter()
                .map(|r| report_value(r, None).unwrap())
                .collect()
        )),
        include_bytes!("fixtures/run_twice_reports.json")
    );
    for mut data in reports {
        for platform in ["unix", "windows"] {
            data.platform = platform;
            let bytes = encode_report_data(&data).unwrap();
            let value = read::read_json(&bytes).unwrap();
            read::validate_job_source(&value, bytes.len()).unwrap();
            let check = read::read_check_config(&value["target"]["check"]).unwrap();
            assert_eq!(
                check,
                *data
                    .details
                    .target
                    .as_ref()
                    .unwrap()
                    .check
                    .as_ref()
                    .unwrap()
            );
            for judge in value["tests"][0]["judges"].as_array().unwrap() {
                read::read_judge(judge).unwrap();
            }
            let hash_config = encode_judge_fingerprint_config(&check).unwrap();
            let hash_config: serde_json::Value = serde_json::from_slice(&hash_config).unwrap();
            assert_eq!(
                hash_config["run_twice"],
                value["target"]["check"]["run_twice"]
            );
            assert!(hash_config.get("display").is_none());
        }
    }
}

#[test]
fn pass_references_reject_wrong_stage_order_range_identity_and_shape() {
    let data = report(true, true);
    let bytes = encode_report_data(&data).unwrap();
    let original = read::read_json(&bytes).unwrap();
    for pointer in [
        "/tests/0/passes/run1",
        "/tests/0/passes/run2",
        "/tests/0/passes/bridge",
        "/tests/0/executions/first",
        "/tests/0/executions/count",
    ] {
        let mut value = original.clone();
        *value.pointer_mut(pointer).unwrap() = serde_json::json!(99);
        assert!(
            read::validate_job_source(&value, bytes.len()).is_err(),
            "{pointer}"
        );
    }
    for (pointer, replacement) in [
        ("/executions/0/index", serde_json::json!(99)),
        ("/executions/0/role/pass", serde_json::json!(2)),
        ("/executions/1/role/test", serde_json::json!("other")),
        ("/tests/0/judges/0/role", serde_json::json!("checker")),
        ("/tests/0/solution", serde_json::json!(2)),
        ("/tests/0/passes", serde_json::Value::Null),
        ("/target/check/run_twice/bridge", serde_json::json!(false)),
        ("/problem/kind", serde_json::json!("batch")),
    ] {
        let mut value = original.clone();
        *value.pointer_mut(pointer).unwrap() = replacement;
        assert!(
            read::validate_job_source(&value, bytes.len()).is_err(),
            "{pointer}"
        );
    }
    let mut invalid = data;
    invalid.tests[0].passes.as_mut().unwrap().run2 = 0;
    assert!(encode_report_data(&invalid).is_err());
}

#[test]
fn maximal_pass_references_fit_the_amended_delta() {
    let refs = obj([
        ("solution", Value::Null),
        (
            "passes",
            obj([
                ("run1", n(u32::MAX)),
                ("bridge", n(u32::MAX)),
                ("run2", n(u32::MAX)),
            ]),
        ),
    ]);
    assert!(encode(&refs).len() <= 256);
    let shape = ReportShape {
        validator: true,
        judges: 2,
        ..Default::default()
    };
    assert_eq!(shape.test_bound().unwrap(), 28672);
    assert_eq!(
        report_reservation(5004, 1000, 0, Some(shape)).unwrap(),
        170401792
    );
    let bridge = r::Judge {
        role: r::JudgeRole::Bridge,
        name: None,
        execution: u32::MAX,
        profile: r::JudgeProfile::Testlib,
        result: Some(r::JudgeResult::JudgeFailed {
            class: r::JudgeFailClass::ProtocolUnsupported,
            reason: r::JudgeReason::PointsNotEnabled,
        }),
        message: Some(r::JudgeText::new(&[b'"'; 4096], 4096)),
        stderr: Some(r::JudgeText::new(&[b'"'; 1024], 1024)),
        report: Some(r::JudgeReport {
            path: Some("r99999/judge/report".into()),
            bytes: 65536,
            encoding: Some(r::JudgeEncoding::Windows1251),
        }),
    };
    let encoded = encode(&judging::judge(&bridge).unwrap());
    assert!(encoded.len() <= 11264);
    assert_eq!(
        read::read_judge(&read::read_json(&encoded).unwrap()).unwrap(),
        bridge
    );
}

#[test]
fn pass_and_bridge_run_events_preserve_stage_and_role() {
    for (stage, role) in [
        (
            e::Stage::Build,
            e::Role::RoleBuild {
                role: r::RoleName::Bridge,
            },
        ),
        (
            e::Stage::Run,
            e::Role::Pass {
                test: "x".repeat(64),
                pass: 1,
            },
        ),
        (
            e::Stage::Bridge,
            e::Role::Bridge {
                test: "x".repeat(64),
            },
        ),
        (
            e::Stage::Run,
            e::Role::Pass {
                test: "x".repeat(64),
                pass: 2,
            },
        ),
    ] {
        let event = e::Event {
            seq: u64::MAX,
            payload: e::EventPayload::RunStarted {
                persistent: None,
                run: e::wire_fixture_run(99999),
                execution: u32::MAX,
                stage,
                role: role.clone(),
                digest: Some([0xff; 32]),
            },
        };
        let bytes = encode_event(&event).unwrap();
        assert!(bytes.len() < 400);
        read::validate_run_started(&bytes).unwrap();
        let value = read::read_json(&bytes).unwrap();
        assert_eq!(read::read_execution_role(&value["role"]).unwrap(), role);
        assert_eq!(read::read_stage(&value["stage"]).unwrap(), stage);
    }
}
