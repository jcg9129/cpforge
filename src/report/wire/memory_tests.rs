use super::*;
use crate::{report as r, supervisor as p};

#[test]
fn memory_measurements_limits_triggers_and_notes_use_final_wire_forms() {
    let mut vectors = Vec::new();
    for (scope, aggregation, method, sampling) in [
        (
            p::Scope::Cgroup,
            p::Aggregation::CgroupPeak,
            "cgroup_memory_peak",
            None,
        ),
        (
            p::Scope::Root,
            p::Aggregation::MaxOfProcesses,
            "rusage_lifetime_max_phys_footprint",
            Some(p::Sampling {
                interval_us: 10_000,
                samples: u64::MAX,
                incomplete_samples: u64::MAX,
            }),
        ),
        (
            p::Scope::Root,
            p::Aggregation::MaxOfProcesses,
            "sampled_phys_footprint",
            Some(p::Sampling {
                interval_us: 10_000,
                samples: 1,
                incomplete_samples: 0,
            }),
        ),
    ] {
        let mut measurement = p::Measurement {
            kind: p::MetricKind::PeakMemory,
            value: Some(u64::MAX),
            unit: p::Unit::Bytes,
            scope,
            aggregation,
            completeness: if method == "sampled_phys_footprint" {
                p::Completeness::Partial
            } else {
                p::Completeness::Final
            },
            method,
            reason: (method == "sampled_phys_footprint").then(|| "sampled".into()),
            sampling,
        };
        let encoded = run::measurement(&measurement, false).unwrap();
        let value = read::read_json(&encode(&encoded)).unwrap();
        vectors.push(encoded);
        assert_eq!(value["kind"], "peak_memory");
        assert_eq!(value["method"], method);
        assert_eq!(value["sampling"].is_null(), sampling.is_none());
        if let Some(sample) = &mut measurement.sampling {
            sample.interval_us = 9999;
            assert!(run::measurement(&measurement, false).is_err());
        }
    }
    for (configured, mechanism, swap) in [
        (
            p::LocalLimit::CgroupMemory { bytes: 4097 },
            "cgroup_memory_max",
            Some(p::SwapLimit::Zero),
        ),
        (
            p::LocalLimit::CgroupMemory { bytes: 4097 },
            "cgroup_memory_max",
            Some(p::SwapLimit::NotLimited),
        ),
        (
            p::LocalLimit::SampledMemory { bytes: 4097 },
            "sampled_phys_footprint",
            None,
        ),
    ] {
        let limit = p::InstalledLimit {
            configured,
            inherited: None,
            effective_soft: None,
            effective_hard: None,
            normalised: 8192,
            installed: Some(8192),
            mechanism,
            swap,
            outer: if matches!(configured, p::LocalLimit::SampledMemory { .. }) {
                p::OuterRestriction::None
            } else {
                p::OuterRestriction::Unknown
            },
        };
        let encoded = run::limit(&limit, true).unwrap();
        let value = read::read_json(&encode(&encoded)).unwrap();
        vectors.push(encoded);
        assert_eq!(value["mechanism"], mechanism);
        assert_eq!(value["normalised"], "8192");
        assert_eq!(value["swap"].is_null(), swap.is_none());
    }
    assert_eq!(
        encode(&run::trigger(p::StopTrigger::MemorySampleLimit {
            bytes: u64::MAX
        })),
        br#"{"kind":"memory_sample_limit","bytes":"18446744073709551615"}"#
    );
    assert_eq!(
        encode(&run::note(p::Note::OomKillObserved { count: 1, oom: 0 })),
        br#"{"kind":"oom_kill_observed","count":"1","oom":"0"}"#
    );
    assert_eq!(
        encode(&run::note(p::Note::MemoryEventsUnreadable)),
        br#""memory_events_unreadable""#
    );
    vectors.push(run::trigger(p::StopTrigger::MemorySampleLimit {
        bytes: u64::MAX,
    }));
    vectors.push(run::note(p::Note::OomKillObserved { count: 1, oom: 0 }));
    for note in [
        p::Note::MemoryEventsUnavailable,
        p::Note::MemoryEventsUnreadable,
    ] {
        vectors.push(run::note(note));
    }
    assert_eq!(
        encode(&Value::Array(vectors)),
        include_bytes!("fixtures/memory_vectors.json")
    );
}

#[test]
fn memory_evidence_keeps_a_reserved_note_slot() {
    let mut summary = tests::small_summary();
    let record = std::sync::Arc::make_mut(&mut summary.record);
    let e::ExecutionRecord::Started(root) = record else {
        unreachable!()
    };
    root.notes = vec![p::Note::OomKillObserved { count: 3, oom: 2 }];
    summary.class = r::RunClass::MemoryLimit;
    let value = read::read_json(&encode_run_summary(&summary).unwrap()).unwrap();
    assert_eq!(value["class"]["kind"], "memory_limit");
    assert!(
        value["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|note| note["kind"] == "oom_kill_observed")
    );
    assert!(value["notes"].as_array().unwrap().len() <= 16);

    // With no run cgroup there is no evidence note and all ordinary slots remain.
    assert_eq!(p::MemoryEvidence::NoCgroup.note(), None);
    for count in [16, 17] {
        let notes = (0..count)
            .map(|index| s(format!("ordinary_{index}")))
            .collect();
        let (retained, dropped) = run::bounded_notes(notes, None);
        assert_eq!(retained.len(), 16);
        assert_eq!(encode(&dropped), if count == 16 { b"0" } else { b"1" });
    }

    // Exercise the collector's full capacity directly, without constructing
    // an oversized execution record. Ordinary notes are opaque wire tokens.
    for note in [
        p::Note::OomKillObserved { count: 3, oom: 2 },
        p::Note::MemoryEventsUnavailable,
        p::Note::MemoryEventsUnreadable,
    ] {
        for position in [0, 8, 16] {
            let evidence = run::note(note);
            let mut notes: Vec<_> = (0..16)
                .map(|index| s(format!("ordinary_{index}")))
                .collect();
            notes.insert(position, evidence.clone());
            let (retained, dropped) = run::bounded_notes(notes, Some(evidence.clone()));
            assert_eq!(retained.len(), 16);
            assert_eq!(retained[position.min(15)], evidence);
            assert_eq!(encode(&dropped), b"1");
        }
    }
}

#[test]
fn root_memory_boolean_is_required_and_strict() {
    use p::session::{Event, Fact, Provenance, Role};
    let event = Event {
        obs_seq: 2,
        decision_pos: 2,
        fact: Fact::RootExited {
            role: Role::S,
            status: p::Termination::Exited { code: 0 },
            provenance: Provenance::Natural,
            memory_limit: true,
            cpu_limit: None,
        },
    };
    let bytes = encode_session_fact(&event).unwrap();
    assert_eq!(
        read::read_session_fact(&read::read_json(&bytes).unwrap()).unwrap(),
        event
    );
    for invalid in [
        serde_json::Value::Null,
        serde_json::json!("true"),
        serde_json::json!(1),
    ] {
        let mut value = read::read_json(&bytes).unwrap();
        value["memory_limit"] = invalid;
        assert!(read::read_session_fact(&value).is_err());
    }
    let mut value = read::read_json(&bytes).unwrap();
    value.as_object_mut().unwrap().remove("memory_limit");
    assert!(read::read_session_fact(&value).is_err());
}

#[test]
fn amended_report_reservation_thresholds() {
    assert_eq!(REPORT_RESERVATION_CAP, 285_212_672);
    assert_eq!(
        report_reservation(9_430, 9_430, 9_430, None).unwrap(),
        285_189_120
    );
    assert!(report_reservation(10_001, 10_001, 10_001, None).is_err());
    let shape = ReportShape {
        validator: true,
        judges: 2,
        interactive: true,
        persistent: false,
        output_file: false,
        overrides: false,
        named_roles: 0,
        groups: 0,
        group_members: 0,
    };
    // Exercise equality at the cap as well as the first aggregate over it.
    assert_eq!(
        report_reservation(8373, 1000, 4, Some(shape)).unwrap(),
        285_212_672
    );
    assert!(report_reservation(8373, 1000, 5, Some(shape)).is_err());
}

#[test]
fn root_exit_with_memory_boolean_fits_the_amended_maximum() {
    use p::session::{Event, Fact, Provenance, Role};
    let event = Event {
        obs_seq: u64::from(u32::MAX),
        decision_pos: u64::from(u32::MAX),
        fact: Fact::RootExited {
            role: Role::I,
            status: p::Termination::Exited { code: 0xc0000094 },
            provenance: Provenance::Stopped(u64::from(u32::MAX)),
            memory_limit: false,
            cpu_limit: None,
        },
    };
    assert!(encode_session_fact(&event).unwrap().len() <= 317);
}

#[test]
fn unavailable_memory_measurements_and_invalid_evidence_notes() {
    for reason in [
        "not_delegated",
        "interface_unavailable",
        "accounting_failed",
        "cleanup_not_confirmed",
        "unsupported_platform",
    ] {
        let measurement = p::Measurement {
            kind: p::MetricKind::PeakMemory,
            value: None,
            unit: p::Unit::Bytes,
            scope: p::Scope::Cgroup,
            aggregation: p::Aggregation::CgroupPeak,
            completeness: p::Completeness::Partial,
            method: "cgroup_memory_peak",
            reason: Some(reason.into()),
            sampling: None,
        };
        let value =
            read::read_json(&encode(&run::measurement(&measurement, false).unwrap())).unwrap();
        assert!(value["value"].is_null());
        assert_eq!(value["reason"], reason);
    }
    for notes in [
        vec![p::Note::OomKillObserved { count: 0, oom: 1 }],
        vec![
            p::Note::OomKillObserved { count: 1, oom: 1 },
            p::Note::MemoryEventsUnreadable,
        ],
    ] {
        assert!(run::validate_memory_notes(&notes).is_err());
    }
}

#[test]
fn run_classification_uses_only_the_frozen_local_memory_evidence() {
    use p::MemoryEvidence as M;
    for status in [
        p::Termination::Exited { code: 0 },
        p::Termination::Signalled {
            signal: 9,
            core_dumped: false,
        },
    ] {
        for evidence in [
            M::NoCgroup,
            M::EventsUnavailable,
            M::EventsUnreadable,
            M::LocalEvents {
                oom: 0,
                oom_kill: 0,
            },
            M::LocalEvents {
                oom: 1,
                oom_kill: 0,
            },
            M::LocalEvents {
                oom: 0,
                oom_kill: 1,
            },
            M::LocalEvents {
                oom: 1,
                oom_kill: 1,
            },
        ] {
            let mut summary = tests::small_summary();
            let e::ExecutionRecord::Started(root) = std::sync::Arc::make_mut(&mut summary.record)
            else {
                unreachable!()
            };
            root.status = status;
            root.notes = evidence.note().into_iter().collect();
            let input = r::RunInput::from_root(root, false, [p::Exceed::Discard; 2]);
            assert_eq!(input.memory_limit, evidence.memory_limit());
            let expected = if evidence.memory_limit() {
                r::RunClass::MemoryLimit
            } else if matches!(status, p::Termination::Exited { .. }) {
                r::RunClass::ExitedZero
            } else {
                r::RunClass::Signal {
                    signal: 9,
                    core_dumped: false,
                }
            };
            assert_eq!(r::classify_run(&input), expected);
            run::validate_memory_notes(&root.notes).unwrap();
        }
    }
}
