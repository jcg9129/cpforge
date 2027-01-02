use super::*;
use crate::{
    report as r,
    supervisor::{self as p, session as c},
};

fn push(events: &mut Vec<c::Event>, fact: c::Fact) -> u32 {
    let seq = events.len() as u32;
    let decision_pos = match &fact {
        c::Fact::ValidationDone { role, .. } => events
            .iter()
            .find_map(|e| {
                matches!(e.fact, c::Fact::RootExited { role: r, .. } if r == *role)
                    .then_some(e.obs_seq)
            })
            .unwrap(),
        c::Fact::AuthorityComplete { .. } => events.last().unwrap().decision_pos,
        _ => u64::from(seq),
    };
    events.push(c::Event {
        obs_seq: u64::from(seq),
        decision_pos,
        fact,
    });
    seq
}
fn base(verdict: r::SessionVerdict) -> r::Session {
    r::Session {
        persistent: None,
        policy: r::SessionPolicy::InteractiveV7,
        checking: r::InteractiveChecking::Interactor,
        mode: r::InteractiveMode::Relay,
        verdict,
        decided_by: r::SessionDecision::Invariant {
            rule: "emission".into(),
        },
        facts: Vec::new(),
        deadlines: r::SessionDeadlines {
            solution_us: 1000000,
            interactor_us: 2000000,
            session_us: 3000000,
            peer_allowance_us: 1000000,
            idle_us: None,
        },
        directions: Vec::new(),
        transcript: r::SessionTranscript::Removed { format: None },
        seeds: r::SessionSeeds {
            solution: r::SessionSeed::None,
            interactor: r::SessionSeed::Env { value: 42 },
        },
        early_reader_close: false,
        sigpipe_normalised: false,
        timing: r::SessionTiming {
            elapsed_us: 123,
            solution_cpu_us: None,
            interactor_cpu_us: None,
        },
        idle: None,
    }
}
fn closed(verdict: r::SessionVerdict, signal: bool, peer: bool) -> r::Session {
    use c::{AuthorityResult as A, Fact as F, Role, ValidationResult as V};
    let mut session = base(verdict.clone());
    let events = &mut session.facts;
    push(events, F::Started { role: Role::S });
    push(events, F::Started { role: Role::I });
    let cause = match verdict {
        r::SessionVerdict::WallDeadline => Some(if peer {
            c::StopCause::PeerAllowanceExpired
        } else {
            c::StopCause::OwnLimit(c::OwnLimit::Wall)
        }),
        r::SessionVerdict::MemoryLimit => Some(c::StopCause::OwnLimit(c::OwnLimit::Memory)),
        r::SessionVerdict::OutputBudget => {
            Some(c::StopCause::OwnLimit(c::OwnLimit::DialogueOutput))
        }
        r::SessionVerdict::SessionLimit => Some(c::StopCause::SessionLimit),
        r::SessionVerdict::Idle => Some(c::StopCause::Idle),
        _ => None,
    };
    let decision = match verdict {
        r::SessionVerdict::Cancelled => Some(r::SessionDecision::Cancelled {
            fact: push(events, F::CancelRequested),
        }),
        r::SessionVerdict::Infrastructure => Some(r::SessionDecision::Infrastructure {
            fact: push(
                events,
                F::Infrastructure {
                    detail: c::InfrastructureDetail::new(
                        c::InfrastructureKind::Supervisor,
                        "failure",
                    ),
                    suppressed: 0,
                },
            ),
        }),
        _ => None,
    };
    let stop = cause.map(|cause| {
        push(
            events,
            F::StopRequested {
                role: Role::S,
                cause,
            },
        )
    });
    let exit = push(
        events,
        F::RootExited {
            role: Role::S,
            status: if verdict == r::SessionVerdict::CpuTimeLimit {
                p::Termination::Signalled {
                    signal: 24,
                    core_dumped: false,
                }
            } else if verdict == r::SessionVerdict::RuntimeError {
                if signal {
                    p::Termination::Signalled {
                        signal: 9,
                        core_dumped: false,
                    }
                } else {
                    p::Termination::Exited { code: 1 }
                }
            } else {
                p::Termination::Exited { code: 0 }
            },
            provenance: stop.map_or(c::Provenance::Natural, |v| {
                c::Provenance::Stopped(u64::from(v))
            }),
            memory_limit: false,
            cpu_limit: (verdict == r::SessionVerdict::CpuTimeLimit).then_some(
                p::CpuLimitEvidence {
                    signal: 24,
                    cpu_us: 2_000_000,
                },
            ),
        },
    );
    push(
        events,
        F::CleanupResult {
            role: Role::S,
            cleanup: p::Cleanup::Confirmed,
        },
    );
    push(
        events,
        F::RootExited {
            role: Role::I,
            status: p::Termination::Exited {
                code: match verdict {
                    r::SessionVerdict::Rejected {
                        fail: r::JudgeFail::WrongAnswer,
                        ..
                    } => 1,
                    r::SessionVerdict::Rejected {
                        fail: r::JudgeFail::PresentationError,
                        ..
                    } => 2,
                    r::SessionVerdict::Scored { .. } => 7,
                    _ => 0,
                },
            },
            provenance: c::Provenance::Natural,
            memory_limit: false,
            cpu_limit: None,
        },
    );
    push(
        events,
        F::CleanupResult {
            role: Role::I,
            cleanup: if matches!(verdict, r::SessionVerdict::Unchecked { .. }) {
                p::Cleanup::Unverified {
                    reason: p::UnverifiedReason::NamespaceUnknown,
                }
            } else {
                p::Cleanup::Confirmed
            },
        },
    );
    let result = match verdict {
        r::SessionVerdict::Rejected { fail, .. } => V::Ok(A::Failed { kind: fail }),
        r::SessionVerdict::Scored { raw, scale, .. } => V::Ok(A::Scored { raw, scale }),
        r::SessionVerdict::CheckerFailed { class, reason, .. } => V::Failed { class, reason },
        r::SessionVerdict::Unchecked { .. } => V::Unverified,
        _ => V::Ok(A::Passed),
    };
    let validation = push(
        events,
        F::ValidationDone {
            role: Role::I,
            outcome: result.clone(),
        },
    );
    let authority = match result {
        V::Ok(result @ (A::Passed | A::Scored { .. })) => {
            Some(push(events, F::AuthorityComplete { result }))
        }
        _ => None,
    };
    session.decided_by = decision.unwrap_or_else(|| match verdict {
        r::SessionVerdict::Passed | r::SessionVerdict::Scored { .. } => {
            r::SessionDecision::Authority {
                fact: authority.unwrap(),
            }
        }
        r::SessionVerdict::Rejected { .. }
        | r::SessionVerdict::CheckerFailed { .. }
        | r::SessionVerdict::Unchecked { .. } => r::SessionDecision::Decisive { fact: validation },
        r::SessionVerdict::RuntimeError | r::SessionVerdict::CpuTimeLimit => {
            r::SessionDecision::Decisive { fact: exit }
        }
        r::SessionVerdict::InternalPolicyError => r::SessionDecision::Invariant {
            rule: "emission".into(),
        },
        _ => r::SessionDecision::Decisive {
            fact: stop.unwrap(),
        },
    });
    if verdict == r::SessionVerdict::InternalPolicyError {
        session.facts.pop();
    }
    session
}
pub(super) fn vectors() -> Vec<r::Session> {
    use r::{JudgeFail as F, JudgeRole as R, SessionVerdict as V};
    let mut values = vec![
        closed(V::Passed, false, false),
        closed(
            V::Rejected {
                fail: F::WrongAnswer,
                role: R::Interactor,
            },
            false,
            false,
        ),
        closed(
            V::Rejected {
                fail: F::PresentationError,
                role: R::Interactor,
            },
            false,
            false,
        ),
        closed(
            V::Scored {
                raw: r::Score::parse("12.5").unwrap(),
                scale: r::Score::parse("100").unwrap(),
                role: R::Interactor,
            },
            false,
            false,
        ),
        closed(V::WallDeadline, false, false),
        closed(V::WallDeadline, false, true),
        closed(V::OutputBudget, false, false),
        closed(V::RuntimeError, true, false),
        closed(V::RuntimeError, false, false),
        closed(V::SessionLimit, false, false),
        closed(V::Idle, false, false),
        closed(
            V::CheckerFailed {
                class: r::JudgeFailClass::ReportInvalid,
                role: R::Interactor,
                reason: r::JudgeReason::ReportMalformed,
            },
            false,
            false,
        ),
        closed(
            V::Unchecked {
                reason: r::SessionUnchecked::CheckingUnverified,
            },
            false,
            false,
        ),
        closed(V::Cancelled, false, false),
        closed(V::Infrastructure, false, false),
        closed(V::InternalPolicyError, false, false),
    ];
    let mut skipped = values[1].clone();
    skipped.checking = r::InteractiveChecking::InteractorChecker;
    push(
        &mut skipped.facts,
        c::Fact::CheckerSkipped {
            reason: c::CheckerSkipReason::NotEligible,
        },
    );
    values.push(skipped);
    let mut unstarted = base(V::Infrastructure);
    for role in [c::Role::S, c::Role::I] {
        push(
            &mut unstarted.facts,
            c::Fact::NotStarted {
                role,
                reason: c::StartFailure {
                    kind: c::StartFailureKind::CreateFailed,
                    code: -1,
                    text: c::BoundedText::new("creation failed"),
                },
            },
        );
    }
    let seq = push(
        &mut unstarted.facts,
        c::Fact::Infrastructure {
            detail: c::InfrastructureDetail::new(
                c::InfrastructureKind::NotStarted,
                "creation failed",
            ),
            suppressed: 1,
        },
    );
    unstarted.decided_by = r::SessionDecision::Infrastructure { fact: seq };
    values.push(unstarted);
    let mut pair = base(V::Cancelled);
    pair.checking = r::InteractiveChecking::Checker;
    push(&mut pair.facts, c::Fact::CancelRequested);
    pair.decided_by = r::SessionDecision::Transferred {
        role: r::SessionRole::Solution,
    };
    values.push(pair);
    let mut checker = values[0].clone();
    checker.facts.pop();
    checker.checking = r::InteractiveChecking::Checker;
    checker.verdict = V::Cancelled;
    checker.decided_by = r::SessionDecision::Transferred {
        role: r::SessionRole::Checker,
    };
    push(&mut checker.facts, c::Fact::CancelRequested);
    values.push(checker);
    values.push(closed(V::MemoryLimit, false, false));
    values.push(closed(V::CpuTimeLimit, false, false));
    values
}
/// Replace each string leaf in turn with Serde's alternative unit-enum form.
/// This covers every enum token in the positive vectors, including tagged kinds,
/// and also ensures that other schema strings never accept objects.
pub(super) fn object_string_vectors(
    original: &serde_json::Value,
) -> Vec<(String, serde_json::Value)> {
    use serde_json::Value as Json;
    let mut vectors = Vec::new();
    match original {
        Json::String(token) => {
            let mut object = serde_json::Map::new();
            object.insert(token.clone(), Json::Null);
            vectors.push((String::new(), Json::Object(object)));
        }
        Json::Object(fields) => {
            for (key, value) in fields {
                for (path, replacement) in object_string_vectors(value) {
                    let mut invalid = original.clone();
                    invalid[key] = replacement;
                    vectors.push((format!("/{key}{path}"), invalid));
                }
            }
        }
        Json::Array(values) => {
            for (index, value) in values.iter().enumerate() {
                for (path, replacement) in object_string_vectors(value) {
                    let mut invalid = original.clone();
                    invalid[index] = replacement;
                    vectors.push((format!("/{index}{path}"), invalid));
                }
            }
        }
        _ => {}
    }
    vectors
}

pub(super) fn reject_fixture_object_strings<T>(
    bytes: &[u8],
    reader: impl Fn(&serde_json::Value) -> Result<T>,
) {
    for original in read::read_json(bytes).unwrap().as_array().unwrap() {
        assert!(
            reader(original).is_ok(),
            "invalid positive vector: {original}"
        );
        for (path, invalid) in object_string_vectors(original) {
            assert!(reader(&invalid).is_err(), "{path}: {invalid}");
        }
    }
}

#[test]
fn session_and_fact_string_tokens_reject_externally_tagged_objects() {
    // All verdicts, decisions, transcript/seed variants, direction fields and
    // all ten fact payloads, including both nested authority-result locations.
    for bytes in [
        include_bytes!("fixtures/session_vectors.json").as_slice(),
        include_bytes!("fixtures/session_size_vectors.json").as_slice(),
    ] {
        reject_fixture_object_strings(bytes, read::read_session);
    }
    let original_session = read::read_json(&encode_session(&vectors()[0]).unwrap()).unwrap();
    for original in read::read_json(include_bytes!("fixtures/session_fact_vectors.json"))
        .unwrap()
        .as_array()
        .unwrap()
    {
        assert!(read::read_session_fact(original).is_ok());
        for (path, invalid) in object_string_vectors(original) {
            assert!(
                read::read_session_fact(&invalid).is_err(),
                "{path}: {invalid}"
            );
            let mut session = original_session.clone();
            session["facts"] = serde_json::json!([invalid]);
            assert!(read::read_session(&session).is_err(), "{path}: {session}");
        }
    }
}

#[test]
fn unknown_nested_session_members_remain_forward_compatible() {
    let mut value = read::read_json(&encode_session(&max_session()).unwrap()).unwrap();
    for key in ["verdict", "decided_by", "transcript", "idle"] {
        value[key]["future"] = serde_json::json!({"arbitrary": [null, true, "token"]});
    }
    value["directions"][0]["future"] = true.into();
    value["facts"][0]["future"] = true.into();
    assert!(read::read_session(&value).is_ok());
}

#[test]
fn every_session_verdict_decision_and_fact_has_an_encoder_vector() {
    // J-R05: all ten fact kinds, encoder/decoder vectors and the Python oracle.
    let values = vectors();
    let bytes = encode(&checked_array(&values, 32, session::session).unwrap());
    assert_eq!(bytes, include_bytes!("fixtures/session_vectors.json"));
    for (original, value) in values
        .iter()
        .zip(read::read_json(&bytes).unwrap().as_array().unwrap())
    {
        assert!(original.facts.len() <= 17);
        let decoded = read::read_session(value).unwrap();
        assert_eq!(*original, decoded);
        assert_eq!(
            encode_session(original).unwrap(),
            encode_session(&decoded).unwrap()
        );
    }
}

pub(super) fn fact_vectors() -> Vec<c::Event> {
    use c::{AuthorityResult as A, Fact as F, Role, ValidationResult as V};
    let text = c::BoundedText::new(&"\0\n\"\\🦀".repeat(1000));
    let mut facts = vec![
        F::Started { role: Role::S },
        F::Started { role: Role::I },
        F::Started {
            role: Role::Checker,
        },
        F::CancelRequested,
    ];
    for reason in [
        c::CheckerSkipReason::NotEligible,
        c::CheckerSkipReason::Cancelled,
    ] {
        facts.push(F::CheckerSkipped { reason });
    }
    for kind in [
        c::StartFailureKind::Unsupported,
        c::StartFailureKind::CancelledBeforeStart,
        c::StartFailureKind::Worker,
        c::StartFailureKind::CleanupCapacity,
        c::StartFailureKind::UnsupportedLimit,
        c::StartFailureKind::InvalidLimit,
        c::StartFailureKind::Limit,
        c::StartFailureKind::CreateFailed,
        c::StartFailureKind::Setup,
        c::StartFailureKind::RetentionBudget,
        c::StartFailureKind::SpecTooLarge,
    ] {
        facts.push(F::NotStarted {
            role: Role::I,
            reason: c::StartFailure {
                kind,
                code: i32::MIN,
                text: text.clone(),
            },
        });
    }
    for cause in [
        c::StopCause::OwnLimit(c::OwnLimit::Wall),
        c::StopCause::OwnLimit(c::OwnLimit::DialogueOutput),
        c::StopCause::OwnLimit(c::OwnLimit::Memory),
        c::StopCause::PeerAllowanceExpired,
        c::StopCause::SessionLimit,
        c::StopCause::Idle,
        c::StopCause::Teardown(c::Teardown::PeerDecided),
        c::StopCause::Teardown(c::Teardown::Cancel),
        c::StopCause::Teardown(c::Teardown::Infrastructure),
    ] {
        facts.push(F::StopRequested {
            role: Role::I,
            cause,
        });
    }
    for status in [
        p::Termination::Exited {
            code: i64::from(i32::MIN),
        },
        p::Termination::Exited {
            code: i64::from(u32::MAX),
        },
        p::Termination::Exited { code: 0xc0000005 },
        p::Termination::Exited { code: 0xc000001d },
        p::Termination::Exited { code: 0xc0000094 },
        p::Termination::Exited { code: 0xc00000fd },
        p::Termination::Signalled {
            signal: i32::MIN,
            core_dumped: false,
        },
        p::Termination::Unknown,
    ] {
        for provenance in [
            c::Provenance::Natural,
            c::Provenance::Stopped(u64::from(u32::MAX)),
        ] {
            facts.push(F::RootExited {
                role: Role::I,
                status,
                provenance,
                memory_limit: false,
                cpu_limit: None,
            });
        }
    }
    for cleanup in [
        p::Cleanup::Released,
        p::Cleanup::Confirmed,
        p::Cleanup::Incomplete {
            survivors: u32::MAX,
        },
    ] {
        facts.push(F::CleanupResult {
            role: Role::I,
            cleanup,
        });
    }
    for reason in [
        p::UnverifiedReason::NamespaceUnknown,
        p::UnverifiedReason::ProcFiltered,
        p::UnverifiedReason::Io,
        p::UnverifiedReason::RootNotObserved,
        p::UnverifiedReason::ObserverFailed,
        p::UnverifiedReason::Malformed,
        p::UnverifiedReason::ScanIncomplete,
        p::UnverifiedReason::Unsupported,
        p::UnverifiedReason::InfoFailed,
        p::UnverifiedReason::Truncated,
        p::UnverifiedReason::QueryFailed,
    ] {
        facts.push(F::CleanupResult {
            role: Role::I,
            cleanup: p::Cleanup::Unverified { reason },
        });
    }
    for result in [
        A::Passed,
        A::Failed {
            kind: r::JudgeFail::WrongAnswer,
        },
        A::Failed {
            kind: r::JudgeFail::PresentationError,
        },
        A::Scored {
            raw: r::Score::parse("999999999.999999999").unwrap(),
            scale: r::Score::parse("1000000000").unwrap(),
        },
    ] {
        facts.push(F::ValidationDone {
            role: Role::I,
            outcome: V::Ok(result.clone()),
        });
        facts.push(F::AuthorityComplete { result });
    }
    for (class, reason) in [
        (
            r::JudgeFailClass::DeclaredFail,
            r::JudgeReason::DeclaredFail,
        ),
        (
            r::JudgeFailClass::ReportInvalid,
            r::JudgeReason::ReportUndecodable,
        ),
        (
            r::JudgeFailClass::ProtocolUnsupported,
            r::JudgeReason::OutcomeUnsupported,
        ),
        (
            r::JudgeFailClass::ArtefactInvalid,
            r::JudgeReason::ToutNotRegular,
        ),
    ] {
        facts.push(F::ValidationDone {
            role: Role::I,
            outcome: V::Failed { class, reason },
        });
    }
    facts.push(F::ValidationDone {
        role: Role::I,
        outcome: V::Unverified,
    });
    facts.push(F::ValidationDone {
        role: Role::I,
        outcome: V::NotRead,
    });
    for kind in [
        c::InfrastructureKind::NotStarted,
        c::InfrastructureKind::UnknownTermination,
        c::InfrastructureKind::CleanupIncomplete,
        c::InfrastructureKind::Transport,
        c::InfrastructureKind::Supervisor,
        c::InfrastructureKind::JudgeExtraction,
    ] {
        facts.push(F::Infrastructure {
            detail: c::InfrastructureDetail {
                kind,
                text: text.clone(),
            },
            suppressed: u32::MAX,
        });
    }
    facts
        .into_iter()
        .map(|fact| c::Event {
            obs_seq: u64::from(u32::MAX),
            decision_pos: u64::from(u32::MAX),
            fact,
        })
        .collect()
}
#[test]
fn exhaustive_fact_payload_vectors_and_bounds() {
    // J-R19: maximal payloads and escaped text bounds.
    let values = fact_vectors();
    assert_eq!(
        encode(&checked_array(&values, 128, session::fact).unwrap()),
        include_bytes!("fixtures/session_fact_vectors.json")
    );
    for original in values {
        let bytes = encode_session_fact(&original).unwrap();
        let value = read::read_json(&bytes).unwrap();
        assert_eq!(
            encode_session_fact(&read::read_session_fact(&value).unwrap()).unwrap(),
            bytes
        );
        let text = match &original.fact {
            c::Fact::NotStarted { reason, .. } => Some(&reason.text),
            c::Fact::Infrastructure { detail, .. } => Some(&detail.text),
            _ => None,
        };
        let escaped = text.map_or(0, |v| {
            assert!(v.truncated);
            let escaped = serde_json::to_string(v.as_str()).unwrap().len() - 2;
            assert!(escaped <= 256);
            // Appending the next character would cross the escaped cap.
            assert!(
                serde_json::to_string(&format!("{}\0", v.as_str()))
                    .unwrap()
                    .len()
                    - 2
                    > 256
            );
            escaped
        });
        assert!(bytes.len() - escaped <= 512);
    }
}

#[test]
fn unknown_kinds_missing_members_and_noncanonical_scores_are_rejected() {
    // J-R21: canonical fixed-point scores.
    let mut fact = read::read_json(&encode_session_fact(&fact_vectors()[0]).unwrap()).unwrap();
    for unknown in ["future", "ValidationDone", "authority", "", "started "] {
        fact["kind"] = unknown.into();
        assert!(read::read_session_fact(&fact).is_err());
    }
    let original = read::read_json(&encode_session(&vectors()[3]).unwrap()).unwrap();
    for bad in [
        "00",
        "01",
        "1.0",
        "1.230",
        "0.000000000",
        "-0",
        "+1",
        "1e1",
        "1.",
        ".1",
        "1.1234567891",
        "99999999999999.999999999",
    ] {
        let mut v = original.clone();
        v["verdict"]["raw"] = bad.into();
        assert!(read::read_session(&v).is_err(), "{bad}");
        let mut event = serde_json::json!({"kind":"authority_complete","obs_seq":0,"decision_pos":0,"result":{"kind":"scored","raw":bad,"scale":"1000000000"}});
        assert!(read::read_session_fact(&event).is_err(), "{bad}");
        event["kind"] = "validation_done".into();
        event["role"] = "interactor".into();
        event["outcome"] = serde_json::json!({"kind":"ok", "result": event["result"].clone()});
        assert!(read::read_session_fact(&event).is_err(), "{bad}");
    }
    for value in ["0", "1", "0.000000001", "999999999.999999999", "1000000000"] {
        let fact = serde_json::json!({"kind":"authority_complete","obs_seq":0,"decision_pos":0,"result":{"kind":"scored","raw":value,"scale":"1000000000"}});
        assert!(read::read_session_fact(&fact).is_ok());
    }
    for key in original.as_object().unwrap().keys() {
        // Legacy sessions predate this nullable schema-2 extension.
        if key == "persistent" {
            continue;
        }
        let mut v = original.clone();
        v.as_object_mut().unwrap().remove(key);
        assert!(read::read_session(&v).is_err(), "{key}");
    }
    for (parent, child) in [
        ("deadlines", "idle_us"),
        ("timing", "solution_cpu_us"),
        ("seeds", "solution"),
        ("verdict", "role"),
        ("decided_by", "fact"),
    ] {
        let mut v = original.clone();
        v[parent].as_object_mut().unwrap().remove(child);
        assert!(read::read_session(&v).is_err(), "{parent}.{child}");
    }
    for parent in ["verdict", "decided_by", "transcript"] {
        let mut v = original.clone();
        v[parent]["kind"] = "future".into();
        assert!(read::read_session(&v).is_err());
    }
    let mut future = original.clone();
    future["future_member"] = true.into();
    assert!(read::read_session(&future).is_ok()); // §3.5
    let mut v = original.clone();
    v["facts"] = serde_json::json!(vec![
        serde_json::json!({"kind":"cancel_requested","obs_seq":0,"decision_pos":0});
        18
    ]);
    assert!(read::read_session(&v).is_err());
    let mut fact = serde_json::json!({"kind":"infrastructure","obs_seq":0,"decision_pos":0,"detail":{"kind":"judge_extraction","text":{"text":"x".repeat(257),"truncated":true}},"suppressed":0});
    assert!(read::read_session_fact(&fact).is_err());
    fact["detail"]["text"]["text"] = "\0".repeat(43).into();
    assert!(read::read_session_fact(&fact).is_err());
    for outcome in [
        serde_json::json!({"kind":"ok","result":{"kind":"unverified"}}),
        serde_json::json!({"kind":"failed","class":"crashed","reason":"signal"}),
        serde_json::json!({"kind":"checking_interrupted"}),
    ] {
        let fact = serde_json::json!({"kind":"validation_done","obs_seq":0,"decision_pos":0,"role":"interactor","outcome":outcome});
        assert!(read::read_session_fact(&fact).is_err());
    }
}

fn execution(coverage: r::Coverage, class: Option<r::RunClass>) -> r::ExecutionResult {
    r::ExecutionResult {
        coverage,
        class,
        invariant: None,
    }
}
#[test]
fn interactive_mapping_rows_i01_through_i20() {
    use r::{Coverage as C, RunClass as K, SessionVerdict as V, TestVerdict as T};
    let scoring = r::Scoring::Points {
        scale: r::Score::parse("100").unwrap(),
        aggregation: r::Aggregation::Sum,
    };
    let normal = execution(C::Started, Some(K::ExitedZero));
    let values = vectors();
    // J-I03–J-I17: reduced verdicts are constructed inputs, never computed here.
    let expected = [
        T::Passed,
        T::WrongAnswer,
        T::PresentationError,
        T::Scored,
        T::WallDeadline,
        T::WallDeadline,
        T::OutputBudget,
        T::Signal,
        T::NonzeroExit,
        T::SessionLimit,
        T::Idle,
        T::CheckerFailed,
        T::Unchecked,
        T::Cancelled,
        T::Infrastructure,
        T::InternalError {
            invariant: r::Invariant::InternalPolicyError,
        },
    ];
    for (index, expected) in expected.iter().enumerate() {
        let class = match index {
            7 => K::Signal {
                signal: 9,
                core_dumped: false,
            },
            8 => K::NonzeroExit { code: 1 },
            // A successful session can preserve a teardown signal as evidence.
            0 => K::Signal {
                signal: 15,
                core_dumped: false,
            },
            _ => K::ExitedZero,
        };
        let solution = execution(C::Started, Some(class.clone()));
        for scoring in [scoring, r::Scoring::PassFail] {
            let outcome = r::project_interactive_outcome(&r::InteractiveProjectionInput {
                test: "a",
                solution: &solution,
                interactor: &normal,
                solution_status: Some(match index {
                    7 => p::Termination::Signalled {
                        signal: 9,
                        core_dumped: false,
                    },
                    8 => p::Termination::Exited { code: 1 },
                    _ => p::Termination::Exited { code: 0 },
                }),
                checker: None,
                reduced: &values[index].verdict,
                scoring,
            });
            assert_eq!(&outcome.verdict, expected);
            assert_eq!(outcome.class, Some(class.clone()));
            assert_eq!(outcome.check, None);
            assert!(!outcome.diagnostic);
            let points = match index {
                0 => r::Score::parse("100"),
                3 => r::Score::parse("12.5"),
                1..=10 => r::Score::new(0),
                _ => None,
            };
            assert_eq!(
                outcome.score,
                if scoring == r::Scoring::PassFail {
                    None
                } else {
                    points
                }
            );
            let result = r::job_verdict(&r::JobInput {
                playback: false,
                kind: r::JobKind::Test,
                scoring,
                build: None,
                roles: &[],
                primary: &[],
                tests: std::slice::from_ref(&outcome.verdict),
                selected_tests: 1,
                internal_before_freeze: outcome.internal.as_ref(),
                internal_after_freeze: None,
            });
            if index == 15 {
                assert_eq!(
                    result.internal.as_ref().unwrap().locus,
                    r::InternalLocus::Test { test: "a".into() }
                );
                assert_eq!(result.verdict, r::JobVerdict::InternalError);
                assert_eq!(
                    crate::exit::exit_status(&crate::exit::ExitInputs {
                        verdict: Some(result.verdict),
                        ..Default::default()
                    }) as u8,
                    70
                );
            }
        }
    }
    let late_class = execution(C::Started, Some(K::WallDeadline));
    let runtime = r::project_interactive_outcome(&r::InteractiveProjectionInput {
        test: "a",
        solution: &late_class,
        interactor: &normal,
        solution_status: Some(p::Termination::Signalled {
            signal: 9,
            core_dumped: false,
        }),
        checker: None,
        reduced: &V::RuntimeError,
        scoring,
    });
    assert_eq!(runtime.verdict, T::Signal);
    assert_eq!(runtime.class, Some(K::WallDeadline));
    // J-I01, I02; input_not_validated is already settled by B3–B7 (§2.12).
    for reason in [
        r::SkipReason::Cancelled,
        r::SkipReason::BuildNotSucceeded,
        r::SkipReason::AdmissionClosed,
        r::SkipReason::SubmitNotSucceeded,
    ] {
        let skipped = execution(C::Skipped { reason }, None);
        let outcome = r::project_interactive_outcome(&r::InteractiveProjectionInput {
            test: "a",
            solution: &skipped,
            interactor: &skipped,
            solution_status: None,
            checker: None,
            reduced: &V::InternalPolicyError,
            scoring,
        });
        assert_eq!(
            outcome.verdict,
            if reason == r::SkipReason::Cancelled {
                T::Cancelled
            } else {
                T::NotRun { reason }
            }
        );
        assert_eq!(outcome.score, None);
        assert_eq!(outcome.internal, None);
    }
    // J-I19, I20: cancellation snapshots bypass even an invariant verdict input.
    let transferred = execution(C::Transferred, Some(K::Cancelled));
    for pair in [true, false] {
        let solution = if pair { &transferred } else { &normal };
        let outcome = r::project_interactive_outcome(&r::InteractiveProjectionInput {
            test: "a",
            solution,
            interactor: solution,
            solution_status: None,
            checker: (!pair).then_some(&transferred),
            reduced: &V::InternalPolicyError,
            scoring,
        });
        assert_eq!(outcome.verdict, T::Cancelled);
        assert_eq!(outcome.score, None);
        assert_eq!(outcome.internal, None);
        assert_eq!(
            outcome.transferred,
            Some(r::SessionDecision::Transferred {
                role: if pair {
                    r::SessionRole::Solution
                } else {
                    r::SessionRole::Checker
                }
            })
        );
    }
    assert!(matches!(
        values[18].facts.as_slice(),
        [c::Event {
            fact: c::Fact::CancelRequested,
            ..
        }]
    ));
    assert_eq!(
        values[18].decided_by,
        r::SessionDecision::Transferred {
            role: r::SessionRole::Solution
        }
    );
    assert_eq!(
        values[19].decided_by,
        r::SessionDecision::Transferred {
            role: r::SessionRole::Checker
        }
    );
    // J-I18 is a coverage projection, not a checker start decision.
    let facts = [
        c::Fact::Started {
            role: c::Role::Checker,
        },
        c::Fact::NotStarted {
            role: c::Role::Checker,
            reason: c::StartFailure {
                kind: c::StartFailureKind::Worker,
                code: 0,
                text: c::BoundedText::new("worker"),
            },
        },
        c::Fact::CheckerSkipped {
            reason: c::CheckerSkipReason::NotEligible,
        },
        c::Fact::CheckerSkipped {
            reason: c::CheckerSkipReason::Cancelled,
        },
    ];
    let coverages = [
        C::Started,
        C::NotStarted {
            reason: r::NotStartedReason::Worker,
        },
        C::Skipped {
            reason: r::SkipReason::NotEligible,
        },
        C::Skipped {
            reason: r::SkipReason::Cancelled,
        },
    ];
    for (fact, coverage) in facts.iter().zip(coverages) {
        assert_eq!(r::session_checker_coverage(fact), Some(coverage));
    }
    assert!(
        values[0]
            .facts
            .iter()
            .all(|e| r::session_checker_coverage(&e.fact).is_none())
    );
}

/// Serialized field envelopes: seventeen independent maximal fact slots, rather
/// than a claim that all maxima arise together in a coordinator's closed record.
pub(super) fn max_session() -> r::Session {
    let mut v = base(r::SessionVerdict::CheckerFailed {
        class: r::JudgeFailClass::ProtocolUnsupported,
        role: r::JudgeRole::Interactor,
        reason: r::JudgeReason::PeerAllowanceExpired,
    });
    v.checking = r::InteractiveChecking::InteractorChecker;
    v.decided_by = r::SessionDecision::Invariant {
        rule: "x".repeat(32),
    };
    let largest = fact_vectors()
        .into_iter()
        .max_by_key(|f| encode_session_fact(f).unwrap().len())
        .unwrap();
    v.facts = (0..17)
        .map(|seq| c::Event {
            obs_seq: seq,
            decision_pos: seq,
            fact: largest.fact.clone(),
        })
        .collect();
    v.deadlines = r::SessionDeadlines {
        solution_us: u64::MAX,
        interactor_us: u64::MAX,
        session_us: u64::MAX,
        peer_allowance_us: u64::MAX,
        idle_us: Some(u64::MAX),
    };
    v.directions = [r::SessionDirectionName::SToI, r::SessionDirectionName::IToS]
        .into_iter()
        .map(|direction| r::SessionDirection {
            direction,
            read: Some(u64::MAX),
            forwarded: Some(u64::MAX),
            discarded_over_cap: Some(u64::MAX),
            delivery_incomplete: Some(u64::MAX),
            unread: r::SessionUnread::Unknown,
            queue_bytes: u64::MAX,
            queue_records: u32::MAX,
            end: r::SessionDirectionEnd::SinkGone,
        })
        .collect();
    v.transcript = r::SessionTranscript::Failed {
        format: Some(u32::MAX),
        error: "\"".repeat(129),
        at_offset: u64::MAX,
    };
    v.seeds = r::SessionSeeds {
        solution: r::SessionSeed::Argv { value: u64::MAX },
        interactor: r::SessionSeed::Env { value: u64::MAX },
    };
    v.timing = r::SessionTiming {
        elapsed_us: u64::MAX,
        solution_cpu_us: Some(u64::MAX),
        interactor_cpu_us: Some(u64::MAX),
    };
    v.idle = Some(r::SessionIdle {
        limit_us: u64::MAX,
        elapsed_us: u64::MAX,
        read: vec![u64::MAX; 2],
        forwarded: vec![u64::MAX; 2],
        queued: vec![u64::MAX; 2],
    });
    v
}
#[test]
fn session_maxima_and_optional_variants_fit_the_contract_bounds() {
    // J-R20: the existing seventeen-slot serialized envelope.
    let mut values = vec![max_session()];
    for transcript in [
        r::SessionTranscript::Complete {
            format: Some(u32::MAX),
            dir: "r99999/transcript".into(),
        },
        r::SessionTranscript::Gapped {
            format: Some(u32::MAX),
            dir: "r99999/transcript".into(),
            gaps: u32::MAX,
            dropped_records: u64::MAX,
            dropped_bytes: u64::MAX,
        },
        r::SessionTranscript::Removed { format: None },
    ] {
        let mut v = max_session();
        v.transcript = transcript;
        values.push(v);
    }
    let mut direct = max_session();
    direct.mode = r::InteractiveMode::Direct;
    direct.transcript = r::SessionTranscript::Unavailable { format: None };
    direct.idle = None;
    for d in &mut direct.directions {
        d.read = None;
        d.forwarded = None;
        d.discarded_over_cap = None;
        d.delivery_incomplete = None;
    }
    values.push(direct);
    let bytes = encode(&checked_array(&values, 5, session::session).unwrap());
    assert_eq!(bytes, include_bytes!("fixtures/session_size_vectors.json"));
    for v in values {
        let bytes = encode_session(&v).unwrap();
        assert!(bytes.len() <= 19130);
        let decoded = read::read_session(&read::read_json(&bytes).unwrap()).unwrap();
        assert_eq!(encode_session(&decoded).unwrap(), bytes);
        let facts = encode(&checked_array(&v.facts, 17, session::fact).unwrap());
        assert!(facts.len() <= 13074 && facts.len() <= 16384);
        assert_eq!(v.facts.len(), 17);
        assert!(encode(&judging::serialized(&v.idle).unwrap()).len() <= 243);
        for direction in &v.directions {
            assert!(encode(&judging::serialized(direction).unwrap()).len() <= 353);
        }
    }
}
#[test]
fn interactive_schema_emits_session_and_batch_keeps_null() {
    let mut report = tests::passing();
    let batch = encode_report_data(&report).unwrap();
    assert!(read::read_json(&batch).unwrap()["tests"][0]["session"].is_null());
    report.details.shape = Some(ReportShape {
        judges: 1,
        interactive: true,
        ..Default::default()
    });
    let session = vectors().remove(0);
    report.tests[0].session = Some(Box::new(session.clone()));
    report.tests[0].check = None;
    report.tests[0].judges = vec![r::Judge {
        name: None,
        role: r::JudgeRole::Interactor,
        execution: 0,
        profile: r::JudgeProfile::Testlib,
        result: Some(r::JudgeResult::Passed),
        message: None,
        stderr: None,
        report: None,
    }];
    let fixture = tests::ready_support::Fixture::new();
    report.target = Some(fixture.target("python", ""));
    report.details.target = Some(crate::jobs::engine::Target {
        judge_limits: None,
        debug: None,
        pattern: None,
        name: Some("solution".into()),
        language: Some("python".into()),
        profile: None,
        build_free: true,
        compare: None,
        check: Some(r::CheckConfig {
            run_twice: None,
            kind: r::CheckMode::Interactive,
            interactive: Some(r::InteractiveConfig {
                persistent: false,
                checking: session.checking,
                mode: session.mode,
                idle_us: None,
                early_reader_close: false,
                interactor_allowance_us: 1000000,
                peer_allowance_us: 1000000,
                solution_seed: r::SeedMode::None,
                interactor_seed: r::SeedMode::Env,
            }),
            ..Default::default()
        }),
        io: None,
        run_deadline: None,
        published_limits: None,
        local_limits: Vec::new(),
    });
    report.details.problem.as_mut().unwrap().kind = "interactive".into();
    report.comparator = None;
    report.tests[0].execution_count = 2;
    report.tests[0].judges[0].execution = 1;
    // Pair admission is associated with the frozen test, including skipped runs.
    report.executions[0]
        .plan
        .set_test(Some(report.tests[0].frozen.clone()));
    let mut interactor = report.executions[0].clone();
    interactor.plan = crate::jobs::engine::wire_fixture_plan(
        1,
        crate::jobs::engine::Role::Interactor { test: "a".into() },
    );
    interactor
        .plan
        .set_test(Some(report.tests[0].frozen.clone()));
    interactor.plan.stage = crate::jobs::engine::Stage::Interactor;
    interactor.run = Some(crate::jobs::engine::wire_fixture_run(1));
    interactor.spec.as_mut().unwrap().path =
        Some(std::path::PathBuf::from("r00001").join("spec.json"));
    interactor.record.as_mut().unwrap().path =
        Some(std::path::PathBuf::from("r00001").join("record.json"));
    report.executions.push(interactor);
    report.result.counts.primary.planned = 2;
    report.result.counts.primary.started = 2;
    report.result.counts.by_class.exited_zero = 2;
    for diagnostic in [false, true] {
        report.tests[0].check = Some(r::CheckOutcome {
            kind: r::CheckKind::Passed,
            diagnostic,
        });
        assert!(encode_report_data(&report).is_err());
    }
    report.tests[0].check = None;
    let bytes = encode_report_data(&report).unwrap();
    assert_eq!(bytes, include_bytes!("fixtures/interactive_report.json"));
    assert_eq!(
        read::read_document_kind(&bytes).unwrap(),
        r::DocumentKind::JobReport
    );
    let mut value = read::read_json(&bytes).unwrap();
    assert_eq!(
        read::read_session(&value["tests"][0]["session"]).unwrap(),
        session
    );
    assert_eq!(value["tests"][0]["diagnostic"], false);
    for reproduced in [false, true] {
        let mut rerun = Box::new(report.clone());
        rerun.details.fact = None;
        rerun.tests[0].rerun = Some(r::TestRerun {
            of_test: "a".into(),
            reproduced: Some(reproduced),
            ..max_rerun()
        });
        let encoded = encode_report_data(&rerun).unwrap();
        assert!(read::read_document_kind(&encoded).is_ok());
        let decoded = read::read_json(&encoded).unwrap();
        assert_eq!(
            read::read_rerun(&decoded["tests"][0]["rerun"]).unwrap(),
            *rerun.tests[0].rerun.as_ref().unwrap()
        );
        assert!(decoded["tests"][0]["session"].get("rerun").is_none());
        rerun.details.fact = report.details.fact.clone();
        assert!(encode_report_data(&rerun).is_err());
    }
    // Declared-solution jobs retain the test report shape but publish no fact.
    let mut declared = Box::new(report.clone());
    declared.details.target.as_mut().unwrap().name = Some("good-1".into());
    declared.details.fact = None;
    let declared_bytes = encode_report_data(&declared).unwrap();
    let mut expected = value.clone();
    expected["target"]["name"] = "good-1".into();
    expected["fact"] = serde_json::Value::Null;
    assert_eq!(read::read_json(&declared_bytes).unwrap(), expected);
    assert_eq!(
        read::read_document_kind(&declared_bytes).unwrap(),
        r::DocumentKind::JobReport
    );
    // Null needs no additional reservation; the ordinary fact object is larger.
    assert!(declared_bytes.len() < bytes.len());
    let mut diagnostic = value.clone();
    diagnostic["tests"][0]["diagnostic"] = true.into();
    assert!(read::read_document_kind(&serde_json::to_vec(&diagnostic).unwrap()).is_err());
    let mut absent = value.clone();
    absent["tests"][0]["session"] = serde_json::Value::Null;
    assert!(read::read_document_kind(&serde_json::to_vec(&absent).unwrap()).is_err());
    let mut wrong_mode = value.clone();
    wrong_mode["target"]["check"]["interactive"]["mode"] = "direct".into();
    assert!(read::read_document_kind(&serde_json::to_vec(&wrong_mode).unwrap()).is_err());
    value["tests"][0]["session"]["facts"][0]["kind"] = "unknown".into();
    assert!(read::read_document_kind(&serde_json::to_vec(&value).unwrap()).is_err());

    // Even an unadmitted interactive pair cannot carry comparison evidence.
    report.tests[0].session = None;
    assert!(encode_report_data(&report).is_err());
    report.tests[0].class = None;
    report.tests[0].verdict = Some(r::TestVerdict::Cancelled);
    report.tests[0].judges[0].result = None;
    for execution in &mut report.executions {
        execution.run = None;
        execution.program = None;
        execution.spec = None;
        execution.record = None;
        execution.summary = None;
        execution.evidence = None;
        execution.result = r::ExecutionResult {
            coverage: r::Coverage::Skipped {
                reason: r::SkipReason::Cancelled,
            },
            class: None,
            invariant: None,
        };
    }
    report.result.verdict = r::JobVerdict::Cancelled;
    report.result.primary_verdict = r::JobVerdict::Cancelled;
    report.result.cancellation = Some(crate::jobs::engine::Cancellation {
        requested_at: std::time::Duration::ZERO,
        source: crate::jobs::engine::CancelSource::Api,
        phase: crate::jobs::engine::CancelPhase::Primary,
    });
    report.result.counts = r::coverage_counts(
        &report
            .executions
            .iter()
            .map(|e| e.result.clone())
            .collect::<Vec<_>>(),
        &[],
        &[r::TestVerdict::Cancelled],
    );
    report.result.partial = report.result.counts.partial;
    report.details.pre_delivery_exit.code = 6;
    report.details.fact.as_mut().unwrap().outcome =
        crate::jobs::engine::FactOutcome::NotAttempted {
            reason: "not_completed",
        };
    let skipped = encode_report_data(&report).unwrap();
    assert!(read::read_document_kind(&skipped).is_ok());
    let mut seeded = Box::new(report.clone());
    seeded.details.fact = None;
    seeded.tests[0].rerun = Some(r::TestRerun {
        of_test: "a".into(),
        reproduced: None,
        ..max_rerun()
    });
    let encoded = encode_report_data(&seeded).unwrap();
    assert!(read::read_document_kind(&encoded).is_ok());
    let mut invalid = read::read_json(&encoded).unwrap();
    invalid["tests"][0]["rerun"]["reproduced"] = false.into();
    assert!(read::read_document_kind(&serde_json::to_vec(&invalid).unwrap()).is_err());
    let mut skipped = read::read_json(&skipped).unwrap();
    skipped["tests"][0]["diagnostic"] = true.into();
    assert!(read::read_document_kind(&serde_json::to_vec(&skipped).unwrap()).is_err());
    report.tests[0].check = Some(r::CheckOutcome {
        kind: r::CheckKind::Passed,
        diagnostic: false,
    });
    assert!(encode_report_data(&report).is_err());
}

#[test]
fn interactive_encoder_guard_rejects_diagnostics_without_a_check() {
    // TestReport currently derives diagnostic from its optional CheckOutcome.
    // Exercise the encoder's independent field guard as well, so a null check
    // can never exempt diagnostic: true from the §2.12 restriction.
    for has_session in [false, true] {
        for has_check in [false, true] {
            for diagnostic in [false, true] {
                assert_eq!(
                    schema::interactive_test_fields(has_session, has_check, diagnostic).is_ok(),
                    !has_session || (!has_check && !diagnostic)
                );
            }
        }
    }
}

pub(super) fn max_rerun() -> r::TestRerun {
    r::TestRerun {
        of_job: "9".repeat(17) + "-" + &"f".repeat(16),
        of_index: u32::MAX,
        of_test: "x".repeat(64),
        reproduced: Some(false),
    }
}

#[test]
fn test_rerun_round_trip_requires_all_members_and_canonical_bounds() {
    let values: Vec<_> = [None, Some(false), Some(true)]
        .into_iter()
        .map(|reproduced| r::TestRerun {
            reproduced,
            ..max_rerun()
        })
        .collect();
    let bytes = encode(&checked_array(&values, 3, session::rerun).unwrap());
    assert_eq!(bytes, include_bytes!("fixtures/rerun_vectors.json"));
    for reproduced in [None, Some(false), Some(true)] {
        let original = r::TestRerun {
            reproduced,
            ..max_rerun()
        };
        let value = read::read_json(&encode(&session::rerun(&original).unwrap())).unwrap();
        assert_eq!(read::read_rerun(&value).unwrap(), original);
        for key in ["of_job", "of_index", "of_test", "reproduced"] {
            let mut absent = value.clone();
            absent.as_object_mut().unwrap().remove(key);
            assert!(read::read_rerun(&absent).is_err(), "{key}");
        }
        for (key, invalid) in [
            ("of_job", serde_json::json!("../job")),
            ("of_index", serde_json::json!("1")),
            ("of_index", serde_json::json!(-1)),
            ("of_index", serde_json::json!(u64::from(u32::MAX) + 1)),
            ("of_test", serde_json::json!("x".repeat(65))),
            ("reproduced", serde_json::json!("true")),
        ] {
            let mut invalid_value = value.clone();
            invalid_value[key] = invalid;
            assert!(read::read_rerun(&invalid_value).is_err(), "{key}");
        }
        let mut future = value;
        future["future"] = true.into();
        assert_eq!(read::read_rerun(&future).unwrap(), original);
    }
    let session = encode_session(&max_session()).unwrap();
    let rerun = encode(&session::rerun(&max_rerun()).unwrap());
    assert!(session.len() + rerun.len() <= 19295);
    assert!(read::read_json(&session).unwrap().get("rerun").is_none());
    // The entry has the s=1 allowance even if the session did not start.
    let mut test = tests::passing().tests.remove(0);
    test.check = None;
    test.class = None;
    test.verdict = Some(r::TestVerdict::NotRun {
        reason: r::SkipReason::InputNotValidated,
    });
    test.rerun = Some(r::TestRerun {
        of_test: test.frozen.id.to_string(),
        reproduced: None,
        ..max_rerun()
    });
    let bytes = encode(&schema::test(&test).unwrap());
    assert!(
        bytes.len()
            <= ReportShape {
                interactive: true,
                ..Default::default()
            }
            .test_bound()
            .unwrap()
    );
    test.rerun.as_mut().unwrap().reproduced = Some(false);
    assert!(schema::test(&test).is_err());
    test.session = Some(Box::new(max_session()));
    assert!(schema::test(&test).is_ok());
    test.rerun.as_mut().unwrap().reproduced = None;
    assert!(schema::test(&test).is_err());
}

#[test]
fn transcript_format_is_explicit_and_legacy_statuses_remain_diagnostic() {
    for format in [None, Some(1), Some(2), Some(u32::MAX)] {
        let mut session = base(r::SessionVerdict::Passed);
        session.transcript = r::SessionTranscript::Complete {
            format,
            dir: "r00002/transcript".into(),
        };
        let bytes = encode_session(&session).unwrap();
        let value = read::read_json(&bytes).unwrap();
        assert_eq!(
            value["transcript"]["format"],
            serde_json::to_value(format).unwrap()
        );
        assert_eq!(read::read_session(&value).unwrap(), session);
    }
    let mut session = base(r::SessionVerdict::Passed);
    session.transcript = r::SessionTranscript::Complete {
        format: None,
        dir: "r00002/transcript".into(),
    };
    let mut legacy = read::read_json(&encode_session(&session).unwrap()).unwrap();
    legacy["transcript"]
        .as_object_mut()
        .unwrap()
        .remove("format");
    assert_eq!(read::read_session(&legacy).unwrap(), session);
    for invalid in [
        serde_json::json!(-1),
        serde_json::json!(4294967296_u64),
        serde_json::json!("2"),
        serde_json::json!({"value": 2}),
    ] {
        let mut value = legacy.clone();
        value["transcript"]["format"] = invalid;
        assert!(read::read_session(&value).is_err());
    }
    for transcript in [
        r::SessionTranscript::Removed { format: Some(2) },
        r::SessionTranscript::Unavailable { format: Some(2) },
    ] {
        session.transcript = transcript;
        assert!(encode_session(&session).is_err());
    }
}
