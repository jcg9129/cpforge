//! Encoder constructions paired with independent stdlib reconstructions.
use super::*;
use crate::{jobs::engine as e, report as r, supervisor as p};
use std::path::{Path, PathBuf};

fn assert_vectors(values: &[Value], golden: &[u8]) {
    assert_eq!(encode(&Value::Array(values.to_vec())), golden);
}

#[test]
fn producerless_reservations_and_prune_warnings_have_encoder_vectors() {
    let mut summary = super::tests::small_summary();
    let e::ExecutionRecord::Started(root) = std::sync::Arc::make_mut(&mut summary.record) else {
        unreachable!()
    };
    root.timing.observer = p::ObserverKind::ProcessHandle;
    let summary = read::read_json(&encode_run_summary(&summary).unwrap()).unwrap();
    let values = vec![
        run::not_started(&e::StartFailure {
            reason: r::NotStartedReason::ContainmentUnavailable,
            api: None,
            os_error: None,
            invalid_limit: None,
        })
        .unwrap(),
        run::cause(&r::InfrastructureCause::SupervisorError {
            error: r::SupervisorErrorKind::PipeRead,
        }),
        run::cause(&r::InfrastructureCause::SupervisorError {
            error: r::SupervisorErrorKind::Accounting,
        }),
        run::cleanup(p::Cleanup::Unverified {
            reason: p::UnverifiedReason::QueryFailed,
        }),
        s(summary["timing"]["observer"].as_str().unwrap()),
    ];
    assert_vectors(&values, include_bytes!("fixtures/reserved_vectors.json"));
    let warnings = ["test_dir_kept", "test_dir_lost"].map(|detail| Warning {
        kind: WarningKind::Prune { job: None, detail },
        message: "test directory cleanup".into(),
    });
    let values: Vec<_> = warnings
        .iter()
        .map(|v| schema::warning(v).unwrap())
        .collect();
    assert_vectors(&values, include_bytes!("fixtures/prune_vectors.json"));
    let mut report = super::tests::passing();
    report.details.warnings = warnings.to_vec();
    let bytes = encode_report_data(&report).unwrap();
    read::validate_job_source(&read::read_json(&bytes).unwrap(), bytes.len()).unwrap();
}

#[test]
fn cache_provenance_build_vectors() {
    let mut values = Vec::new();
    for (hit, digest) in [
        (None, None),
        (Some(false), None),
        (Some(false), Some("file")),
        (Some(false), Some("tree")),
        (Some(true), Some("file")),
        (Some(true), Some("tree")),
    ] {
        let build = e::BuildReport {
            execution: if hit == Some(true) { None } else { Some(0) },
            cache: hit.map(|hit| r::BuildCache {
                hit,
                key: "f".repeat(64),
                source_job: hit.then(|| super::tests::identity().id.as_str().to_owned()),
            }),
            artifact_digest: digest.map(|kind| r::ArtifactDigest {
                kind,
                sha256: "0".repeat(64),
                bytes: u64::MAX,
            }),
            build_id: Some(crate::build::BuildId::new("b00000").unwrap()),
            output_root: Some(PathBuf::from("builds").join("b00000")),
            result: r::BuildResult::Succeeded,
            artifacts: vec!["program".into()],
        };
        values.push(schema::build(&build, Path::new(".")).unwrap());
    }
    assert_vectors(&values, include_bytes!("fixtures/cache_vectors.json"));
}

#[test]
fn stress_save_and_replay_encoder_vectors() {
    use e::stress::*;
    let id = FailureId::parse("f-0123456789abcdef0123456789abcdef-0-0").unwrap();
    let mut outcomes = vec![None];
    for binaries in [Binaries::All, Binaries::Partial, Binaries::None] {
        outcomes.push(Some((SaveOutcome::Promoted, binaries)));
    }
    for reason in [
        NotPromotedReason::Exists,
        NotPromotedReason::LockBusy,
        NotPromotedReason::ProblemChanged,
        NotPromotedReason::PathBlocked,
        NotPromotedReason::CrossFilesystem,
        NotPromotedReason::Unsupported,
        NotPromotedReason::Io,
    ] {
        outcomes.push(Some((SaveOutcome::Staged(reason), Binaries::None)));
    }
    for reason in [
        NotSavedReason::Replay,
        NotSavedReason::ResourcesHeld,
        NotSavedReason::Io,
        NotSavedReason::RetentionBudget,
        NotSavedReason::ManifestTooLarge,
    ] {
        outcomes.push(Some((SaveOutcome::NotSaved(reason), Binaries::None)));
    }
    let mut values = Vec::new();
    let mut data = super::tests::passing();
    data.problem.as_mut().unwrap().dir = data.workspace.join("problems").join("a");
    data.details.problem.as_mut().unwrap().dir = data.problem.as_ref().unwrap().dir.clone();
    let mut cases: Vec<_> = outcomes
        .into_iter()
        .map(|outcome| {
            let replay = matches!(
                outcome,
                Some((SaveOutcome::NotSaved(NotSavedReason::Replay), _))
            );
            (outcome, replay, false, replay)
        })
        .collect();
    for binaries in [false, true] {
        cases.push((
            Some((
                SaveOutcome::NotSaved(NotSavedReason::Replay),
                Binaries::None,
            )),
            true,
            binaries,
            false,
        ));
    }
    for (outcome, replay, binaries, from_input) in cases {
        let mut report = StressReport::new(if replay {
            Schedule::Replay {
                iteration: 0,
                seed: 7,
            }
        } else {
            Schedule::Search {
                start_seed: 7,
                budget: SearchBudget {
                    iterations: 1,
                    time: std::time::Duration::from_secs(1),
                },
                keep_going: false,
            }
        });
        report.stop = Stop {
            reason: if replay {
                StopReason::Replay
            } else {
                StopReason::Iterations
            },
            iteration: Some(0),
        };
        report.counters.admitted = 1;
        report.counters.retired = 1;
        report.counters.runs_started = 1;
        let class = if outcome.is_some() {
            IterationClass::CandidateFailure
        } else {
            IterationClass::Passed
        };
        let index = IterationClass::ALL
            .iter()
            .position(|value| *value == class)
            .unwrap();
        report.counters.classes[index] = 1;
        report.classes[index] = Some(ClassAggregate {
            first: (0, 7),
            diagnostics: vec![],
            diagnostics_dropped: 0,
        });
        report.timing[BatchRole::Candidate.index()] = RoleTiming {
            runs: 1,
            wall: Some([2, 2, 2]),
        };
        if let Some((saved, binaries)) = outcome {
            report.counters.saved = u64::from(!matches!(saved, SaveOutcome::NotSaved(_)));
            report.counters.promoted = u64::from(saved == SaveOutcome::Promoted);
            report.counters.not_saved = u64::from(matches!(saved, SaveOutcome::NotSaved(_)));
            let mut settled = SettledRun::unavailable(
                IterationRunId {
                    shrink: false,
                    iteration: 0,
                    role: BatchRole::Candidate,
                },
                None,
            );
            settled.record = e::ArtifactRef {
                digest: Some([0xff; 32]),
                path: Some(
                    PathBuf::from("iterations")
                        .join("0.candidate")
                        .join("record.json"),
                ),
                error: None,
            };
            report.failures.push(FailureRef {
                id: id.clone(),
                seed: 7,
                decision: BatchDecision {
                    class: IterationClass::CandidateFailure,
                    role: Some(BatchRole::Candidate),
                    reason: "wrong_answer",
                    invariant: false,
                },
                saved,
                binaries,
                runs: vec![(BatchRole::Candidate, r::RunClass::ExitedZero)],
                records: vec![settled],
            });
        }
        if replay {
            report.replay = Some(ReplayReport {
                of: format!("{id}-s"),
                requested: id.to_string(),
                original_class: "candidate_failure".into(),
                reproduced: from_input,
                from_input,
                binaries,
            });
        }
        values.push(stress::stress(&report, &data).unwrap());
        let mut full = data.clone();
        full.command = r::JobKind::Stress;
        full.job.kind = r::JobKind::Stress;
        full.details.fact = None;
        full.executions.clear();
        full.tests.clear();
        full.aggregates.clear();
        full.result.counts = r::Counts::default();
        if outcome.is_some() {
            full.result.verdict = r::JobVerdict::WrongAnswer;
            full.result.primary_verdict = r::JobVerdict::WrongAnswer;
            full.details.pre_delivery_exit.code = 1;
        }
        full.details.stress = Some(Box::new(report));
        let bytes = encode_report_data(&full).unwrap();
        let mut parsed = read::read_json(&bytes).unwrap();
        read::validate_job_source(&parsed, bytes.len()).unwrap();
        if matches!(outcome, Some((SaveOutcome::NotSaved(_), _))) {
            parsed["stress"]["failures"][0]["saved"]["reason"] = "cap".into();
            assert!(read::validate_job_source(&parsed, bytes.len()).is_err());
        }
    }
    assert_vectors(&values, include_bytes!("fixtures/stress_vectors.json"));
}

#[test]
fn capture_and_config_document_goldens() {
    let id = super::tests::identity();
    let mut configs = vec![encode_config_show("unix", &ConfigValue::Table(vec![])).unwrap()];
    configs.push(
        encode_config_show(
            "unix",
            &ConfigValue::Table(vec![
                ("integer".into(), ConfigValue::Integer(i64::MIN)),
                ("count".into(), ConfigValue::U32(u32::MAX)),
                ("float".into(), ConfigValue::Float(-0.0)),
                ("boolean".into(), ConfigValue::Boolean(true)),
                ("string".into(), ConfigValue::String("é\n".into())),
                ("native".into(), ConfigValue::Native("a\n".into())),
                (
                    "array".into(),
                    ConfigValue::Array(vec![
                        ConfigValue::Null,
                        ConfigValue::String("value".into()),
                        ConfigValue::Table(vec![]),
                    ]),
                ),
            ]),
        )
        .unwrap(),
    );
    let values = configs.into_iter().map(Value::Verbatim).collect::<Vec<_>>();
    assert_vectors(
        &values,
        include_bytes!("fixtures/config_show_documents.json"),
    );
    let minimal = encode_capture_manifest(
        "unix",
        &id.id,
        &crate::jobs::CaptureCheck::Checked,
        &[],
        &[],
        &[0; 32],
        &[],
        &[],
    )
    .unwrap();
    let maximal = encode_capture_manifest(
        "unix",
        &id.id,
        &crate::jobs::CaptureCheck::Unchecked {
            reasons: vec![crate::jobs::CaptureCheckReason::ShellStage],
        },
        &["é".into()],
        &["a\n".into()],
        &[0xff; 32],
        &[r::CaptureRole {
            role: r::RoleName::Checker,
            name: Some("special".into()),
            files: vec!["checker.py".into()],
        }],
        &[crate::storage::outputs::Output {
            test: crate::names::Identifier::new("a").unwrap(),
            path: "a.out".into(),
            budget: u64::MAX,
            state: r::SubmittedOutput::Captured {
                bytes: u64::MAX,
                sha256: [0xff; 32],
                path: "inputs/outputs/a.out".into(),
            },
        }],
    )
    .unwrap();
    assert_vectors(
        &[Value::Verbatim(minimal), Value::Verbatim(maximal)],
        include_bytes!("fixtures/capture_manifest_documents.json"),
    );
}

#[test]
fn stress_failure_listing_document_goldens() {
    use crate::storage::stress_failures::{Entry, Failure};
    let id = "f-0123456789abcdef0123456789abcdef-0-0";
    let entries = vec![
        Entry {
            name: id.into(),
            state: "valid",
            detail: None,
            failure: Some(Box::new(Failure {
                id: id.into(),
                class: "candidate_failure".into(),
                role: "candidate".into(),
                reason: "wrong_answer".into(),
                iteration: 0,
                seed: u64::MAX,
                interactor_seed: None,
                solution_seed: None,
                shape: "batch".into(),
                created_at: "2026-11-23T10:15:00.000Z".into(),
                binaries: "all",
                os: "linux".into(),
                arch: "x86_64".into(),
                answer: None,
                files: vec![],
                shrunk_from: None,
                interactor_result: None,
                interactor_class: None,
            })),
        },
        Entry {
            name: "bad".into(),
            state: "malformed",
            detail: Some("invalid manifest".into()),
            failure: None,
        },
    ];
    let minimal = encode_stress_failures("unix", "local:p", &[], 0);
    let maximal = encode_stress_failures("unix", "local:p", &entries, u32::MAX);
    assert_vectors(
        &[Value::Verbatim(minimal), Value::Verbatim(maximal)],
        include_bytes!("fixtures/stress_failures_documents.json"),
    );
}

#[test]
fn inactive_run_twice_is_required_and_null() {
    let config = r::CheckConfig::default();
    let bytes = encode(&judging::config(&config).unwrap());
    let mut value = read::read_json(&bytes).unwrap();
    assert!(value.get("run_twice").unwrap().is_null());
    assert_eq!(read::read_check_config(&value).unwrap(), config);
    value.as_object_mut().unwrap().remove("run_twice");
    assert!(read::read_check_config(&value).is_err());
}
