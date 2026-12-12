use super::*;
use crate::{report as r, supervisor as p};

fn cpu_limit(installed: bool) -> p::InstalledLimit {
    p::InstalledLimit {
        configured: p::LocalLimit::CpuTime { seconds: 2 },
        inherited: Some((4, 5)),
        normalised: 2,
        installed: installed.then_some(2),
        effective_soft: installed.then_some(2),
        effective_hard: installed.then_some(3),
        mechanism: "rlimit_cpu",
        swap: None,
        outer: p::OuterRestriction::None,
    }
}

#[test]
fn cpu_pids_limits_evidence_and_notes_match_independent_vectors() {
    let mut vectors = Vec::new();
    for cpu in [true, false] {
        for installed in [false, true] {
            let limit = if cpu {
                cpu_limit(installed)
            } else {
                p::InstalledLimit {
                    configured: p::LocalLimit::CgroupPids { tasks: 4 },
                    inherited: None,
                    normalised: 4,
                    installed: installed.then_some(4),
                    effective_soft: None,
                    effective_hard: None,
                    mechanism: "cgroup_pids_max",
                    swap: None,
                    outer: p::OuterRestriction::Unknown,
                }
            };
            vectors.push(run::limit(&limit, true).unwrap());
        }
    }
    for signal in [24, 9] {
        let evidence = p::CpuLimitEvidence {
            signal,
            cpu_us: 2_000_000,
        };
        let value = run::cpu_evidence(evidence);
        assert_eq!(
            run::read_cpu_evidence(&read::read_json(&encode(&value)).unwrap()).unwrap(),
            Some(evidence)
        );
        vectors.push(value);
    }
    for scope in [p::PidsScope::Local, p::PidsScope::Hierarchical] {
        for provisional in [false, true] {
            vectors.push(run::note(p::Note::PidsLimitHit {
                count: 1,
                scope,
                provisional,
            }));
        }
    }
    for signal in [24, 9] {
        let event = p::session::Event {
            obs_seq: 2,
            decision_pos: 2,
            fact: p::session::Fact::RootExited {
                role: p::session::Role::S,
                status: p::Termination::Signalled {
                    signal,
                    core_dumped: false,
                },
                provenance: p::session::Provenance::Natural,
                memory_limit: false,
                cpu_limit: Some(p::CpuLimitEvidence {
                    signal,
                    cpu_us: 2_000_000,
                }),
            },
        };
        let bytes = encode_session_fact(&event).unwrap();
        let value = read::read_json(&bytes).unwrap();
        assert_eq!(read::read_session_fact(&value).unwrap(), event);
        for pointer in ["/cpu_limit", "/cpu_limit/signal", "/cpu_limit/cpu_us"] {
            let mut invalid = value.clone();
            *invalid.pointer_mut(pointer).unwrap() = serde_json::json!(true);
            assert!(read::read_session_fact(&invalid).is_err());
        }
        for (key, invalid) in [
            (
                "status",
                serde_json::json!({"kind":"exited","code":0,"ntstatus":null}),
            ),
            (
                "status",
                serde_json::json!({"kind":"signalled","signal":11,"core_dumped":false}),
            ),
            ("provenance", serde_json::json!({"kind":"stopped","by":1})),
        ] {
            let mut invalid_event = value.clone();
            invalid_event[key] = invalid;
            assert!(read::read_session_fact(&invalid_event).is_err());
        }
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove("cpu_limit");
        assert!(read::read_session_fact(&missing).is_err());
        vectors.push(session::fact(&event).unwrap());
    }
    assert_eq!(
        encode(&Value::Array(vectors)),
        include_bytes!("fixtures/resource_vectors.json")
    );
}

#[test]
fn effective_cpu_fields_and_run_evidence_cannot_contradict_installation() {
    for installed in [false, true] {
        let mut limit = cpu_limit(installed);
        run::limit(&limit, true).unwrap();
        limit.effective_hard = Some(4);
        assert!(run::limit(&limit, true).is_err());
    }
    let mut summary = tests::small_summary();
    let e::ExecutionRecord::Started(root) = std::sync::Arc::make_mut(&mut summary.record) else {
        unreachable!()
    };
    root.status = p::Termination::Signalled {
        signal: 24,
        core_dumped: false,
    };
    root.cpu_limit = Some(p::CpuLimitEvidence {
        signal: 24,
        cpu_us: 2_000_000,
    });
    assert!(run::started(root).is_err());
    root.limits = vec![cpu_limit(true)];
    run::started(root).unwrap();
    for (signal, usage, valid) in [
        (24, 1_899_999, false),
        (24, 1_900_000, true),
        (24, 1_999_749, true),
        (9, 1_999_999, false),
        (9, 2_000_000, true),
    ] {
        root.status = p::Termination::Signalled {
            signal,
            core_dumped: false,
        };
        root.cpu_limit = Some(p::CpuLimitEvidence {
            signal,
            cpu_us: usage,
        });
        assert_eq!(
            run::started(root).is_ok(),
            valid,
            "signal={signal}, usage={usage}"
        );
    }
    root.status = p::Termination::Signalled {
        signal: 24,
        core_dumped: false,
    };
    root.cpu_limit.as_mut().unwrap().signal = 24;
    root.cpu_limit.as_mut().unwrap().cpu_us = 1_899_999;
    assert!(run::started(root).is_err());
    root.cpu_limit.as_mut().unwrap().cpu_us = 2_000_000;
    root.stop_trigger = Some(p::StopTrigger::WallDeadline);
    assert!(run::started(root).is_err());
}

#[test]
fn memory_and_pids_evidence_keep_both_reserved_note_slots() {
    let evidence = vec![
        run::note(p::Note::OomKillObserved { count: 1, oom: 1 }),
        run::note(p::Note::PidsLimitHit {
            count: 1,
            scope: p::PidsScope::Hierarchical,
            provisional: true,
        }),
    ];
    let mut notes: Vec<_> = (0..16)
        .map(|index| s(format!("ordinary_{index}")))
        .collect();
    notes.extend(evidence.clone());
    let (retained, dropped) = run::bounded_evidence_notes(notes, evidence.clone());
    assert_eq!(retained.len(), 16);
    assert_eq!(encode(&dropped), b"2");
    assert!(evidence.iter().all(|note| retained.contains(note)));
    let zero = p::Note::PidsLimitHit {
        count: 0,
        scope: p::PidsScope::Local,
        provisional: false,
    };
    assert!(run::validate_memory_notes(&[zero]).is_err());
    let hit = p::Note::PidsLimitHit {
        count: 1,
        scope: p::PidsScope::Local,
        provisional: false,
    };
    assert!(run::validate_memory_notes(&[hit, hit]).is_err());
    let mut summary = tests::small_summary();
    let e::ExecutionRecord::Started(root) = std::sync::Arc::make_mut(&mut summary.record) else {
        unreachable!()
    };
    root.notes = vec![hit];
    summary.class = r::RunClass::ExitedZero;
    assert_eq!(
        read::read_json(&encode_run_summary(&summary).unwrap()).unwrap()["class"]["kind"],
        "exited_zero"
    );
}
