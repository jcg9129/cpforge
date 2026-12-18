use super::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Read;

fn fixture() -> Value {
    serde_json::from_slice(include_bytes!(
        "../../../report/wire/fixtures/transcript_vectors.json"
    ))
    .unwrap()
}
fn files(vector: &mut Value) -> [Vec<u8>; 4] {
    let mut events = Vec::new();
    for (seq, event) in vector["events"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        event["seq"] = seq.to_string().into();
        events.extend(serde_json::to_vec(event).unwrap());
        events.push(b'\n');
    }
    vector["meta"]["events"] = vector["events"]
        .as_array()
        .unwrap()
        .len()
        .to_string()
        .into();
    vector["meta"]["events_sha256"] = format!("{:x}", Sha256::digest(&events)).into();
    [
        serde_json::to_vec(&vector["meta"]).unwrap(),
        events,
        b"abcdef".to_vec(),
        b"UVWX".to_vec(),
    ]
}
fn read(files: &[Vec<u8>; 4], evidence: &Evidence) -> Result<VerifiedTranscript, SourceError> {
    let [meta, events, expected, input] = files;
    VerifiedTranscript::read(
        [
            &mut meta.as_slice(),
            &mut events.as_slice(),
            &mut expected.as_slice(),
            &mut input.as_slice(),
        ],
        evidence,
    )
}
fn verified() -> Arc<VerifiedTranscript> {
    Arc::new(read(&files(&mut fixture()), &Evidence::default()).unwrap())
}

#[test]
fn interactor_mirrors_forward_prefixes_and_gates_on_preceding_interactor_reads() {
    let solution = verified();
    let mirrored = Arc::new(solution.for_interactor().unwrap());
    assert_eq!(mirrored.side(), Side::Interactor);
    assert_eq!(mirrored.digest(), solution.digest());
    assert_eq!(mirrored.lengths(), solution.lengths());
    assert_eq!(
        mirrored.recorded_termination(),
        Termination::Exited { code: 0 }
    );
    let mut paced = Playback::new(mirrored.clone(), false);
    assert_eq!(paced.feed(), Feed::Wait);
    paced.observe(b"UVW");
    assert_eq!(paced.feed(), Feed::Wait);
    paced.observe(b"X");
    assert_eq!(paced.feed(), Feed::Bytes(b"ab"));
    paced.advance(1).unwrap();
    assert_eq!(paced.feed(), Feed::Bytes(b"b"));
    paced.advance(1).unwrap();
    assert_eq!(paced.feed(), Feed::Bytes(b"c"));
    paced.advance(1).unwrap();
    assert_eq!(paced.feed(), Feed::Close);
    paced.close();
    assert_eq!(paced.counts(), [3, 4]);
    let diagnostic = paced.finish(Termination::Exited { code: 0 });
    assert!(diagnostic.successful());
    assert_eq!((diagnostic.s_bytes, diagnostic.i_bytes), (3, 4));
    let mut eager = Playback::new(mirrored, true);
    assert_eq!(eager.feed(), Feed::Bytes(b"ab"));
    eager.observe(b"UV!X");
    let diagnostic = eager.finish(Termination::Exited { code: 1 });
    assert_eq!(diagnostic.outcome, Outcome::Diverged);
    assert_eq!(diagnostic.offset, Some(2));
    assert_eq!(diagnostic.expected_byte, Some(b'W'));
    assert_eq!(diagnostic.actual_byte, Some(b'!'));
    assert_eq!(diagnostic.termination_matches, Some(false));
}
fn status() -> Termination {
    Termination::Signalled {
        signal: 15,
        core_dumped: false,
    }
}

#[test]
fn validates_independent_transport_vector_and_available_session_evidence() {
    let files = files(&mut fixture());
    let evidence = Evidence {
        termination: [Some(status()), Some(Termination::Exited { code: 0 })],
        read: [Some(6), Some(4)],
        forwarded: [Some(3), Some(4)],
    };
    let source = read(&files, &evidence).unwrap();
    assert_eq!(source.digest(), <[u8; 32]>::from(Sha256::digest(&files[0])));
    assert_eq!(source.lengths(), files.each_ref().map(|v| v.len() as u64));
    assert_eq!(source.prefixes.len(), 3);
    assert_eq!(source.recorded_termination(), status());
    assert_eq!(source.idle(), Duration::from_secs(1));
    for evidence in [
        Evidence {
            termination: [Some(Termination::Exited { code: 0 }), None],
            ..Evidence::default()
        },
        Evidence {
            read: [Some(5), None],
            ..Evidence::default()
        },
        Evidence {
            forwarded: [None, Some(3)],
            ..Evidence::default()
        },
    ] {
        assert_eq!(read(&files, &evidence).unwrap_err().exit_code(), 8);
    }
}

#[test]
fn complete_broken_pipe_evidence_keeps_only_accepted_prefixes_playable() {
    let mut vector = fixture();
    // I's final raw byte was read but its write failed. This is complete
    // transport evidence, even though that byte was never delivered.
    vector["events"][8] = json!({
        "seq":"8", "at_us":"0", "kind":"write_failed", "direction":"i_to_s",
        "offset":"3", "os_error":32
    });
    vector["events"][9]["offset"] = "3".into();
    vector["events"][9]["reason"] = "broken_pipe".into();
    vector["meta"]["i_forwarded"] = "3".into();
    let source = Arc::new(read(&files(&mut vector), &Evidence::default()).unwrap());
    for eager in [false, true] {
        let mut playback = Playback::new(source.clone(), eager);
        if !eager {
            assert_eq!(playback.feed(), Feed::Wait);
            playback.observe(b"abcdef");
        }
        assert_eq!(playback.feed(), Feed::Bytes(b"U"));
        playback.advance(1).unwrap();
        assert_eq!(playback.feed(), Feed::Bytes(b"VW"));
        playback.advance(2).unwrap();
        assert_eq!(playback.feed(), Feed::Close);
        assert_eq!(playback.finish(status()).i_bytes, 3);
    }
}

#[test]
fn old_incomplete_and_playback_sources_are_ineligible() {
    for (field, value) in [
        ("schema", json!(1)),
        ("complete", json!(false)),
        ("mode", json!("playback")),
    ] {
        let mut vector = fixture();
        vector["meta"][field] = value;
        assert_eq!(
            read(&files(&mut vector), &Evidence::default())
                .unwrap_err()
                .exit_code(),
            7
        );
    }
}

#[test]
fn malformed_meta_fields_and_scalar_encodings_are_workspace_errors() {
    for (field, value) in [
        ("schema", json!("2")),
        ("mode", json!("other")),
        ("complete", json!("true")),
        ("events", json!(13)),
        ("s_read", json!("06")),
        ("s_read", json!("18446744073709551616")),
        ("i_read", json!("1048577")),
        ("events", json!("131073")),
        ("idle_us", json!("0")),
        ("idle_us", json!(-1)),
        ("s_sha256", json!("A".repeat(64))),
        ("s_forwarded", json!("4")),
        ("extra", json!(null)),
    ] {
        let mut vector = fixture();
        let mut data = files(&mut vector);
        vector["meta"][field] = value;
        data[0] = serde_json::to_vec(&vector["meta"]).unwrap();
        assert_eq!(
            read(&data, &Evidence::default()).unwrap_err().exit_code(),
            8,
            "{field}"
        );
    }
    let mut data = files(&mut fixture());
    let meta = String::from_utf8(data[0].clone()).unwrap();
    data[0] = meta.replacen('{', "{\"schema\":2,", 1).into_bytes();
    assert_eq!(
        read(&data, &Evidence::default()).unwrap_err().exit_code(),
        8
    );
}

#[test]
fn verifies_all_raw_lengths_and_hashes_including_unforwarded_bytes() {
    for index in 1..4 {
        let mut data = files(&mut fixture());
        data[index][0] ^= 1;
        assert_eq!(
            read(&data, &Evidence::default()).unwrap_err().exit_code(),
            8
        );
        let mut data = files(&mut fixture());
        data[index].pop();
        assert_eq!(
            read(&data, &Evidence::default()).unwrap_err().exit_code(),
            8
        );
    }
    let mut vector = fixture();
    vector["meta"]["s_read"] = "5".into();
    assert_eq!(
        read(&files(&mut vector), &Evidence::default())
            .unwrap_err()
            .exit_code(),
        8
    );
}

#[test]
fn rejects_invalid_transport_ranges_gates_enums_and_terminal_fields() {
    for (index, field, value) in [
        (0, "offset", json!("1")),
        (0, "bytes", json!(0)),
        (0, "bytes", json!(65537)),
        (0, "bytes", json!("6")),
        (0, "direction", json!(null)),
        (0, "direction", json!("solution")),
        (0, "kind", json!("other")),
        (0, "unknown", json!(0)),
        (0, "at_us", json!("1")),
        (2, "s_observed", json!("5")),
        (2, "s_delivered", json!("1")),
        (3, "offset", json!("1")),
        (3, "bytes", json!(5)),
        (4, "offset", json!("1")),
        (4, "s_delivered", json!("3")),
        (6, "offset", json!("3")),
        (7, "side", json!("checker")),
        (7, "direction", json!("i_to_s")),
        (
            7,
            "termination",
            json!({"kind":"exited","code":0,"ntstatus":null,"extra":0}),
        ),
        (
            7,
            "termination",
            json!({"kind":"exited","code":4294967296_u64,"ntstatus":null}),
        ),
        (7, "termination", json!({"kind":"unknown","code":0})),
        (
            7,
            "termination",
            json!({"kind":"signalled","signal":2147483648_u64,"core_dumped":false}),
        ),
        (9, "reason", json!("exit")),
        (9, "offset", json!("3")),
        (9, "s_observed", json!("3")),
        (9, "s_delivered", json!("2")),
    ] {
        let mut vector = fixture();
        vector["events"][index][field] = value;
        assert_eq!(
            read(&files(&mut vector), &Evidence::default())
                .unwrap_err()
                .exit_code(),
            8,
            "event {index}: {field}"
        );
    }
}

#[test]
fn rejects_missing_duplicate_and_misordered_terminal_observations() {
    for index in [7, 9, 11, 12] {
        let mut vector = fixture();
        vector["events"].as_array_mut().unwrap().remove(index);
        assert!(read(&files(&mut vector), &Evidence::default()).is_err());
    }
    for index in [6, 7, 9, 10, 11, 12] {
        let mut vector = fixture();
        let event = vector["events"][index].clone();
        vector["events"].as_array_mut().unwrap().push(event);
        assert!(read(&files(&mut vector), &Evidence::default()).is_err());
    }
    let mut vector = fixture();
    vector["events"].as_array_mut().unwrap().swap(8, 9);
    assert!(read(&files(&mut vector), &Evidence::default()).is_err());
    let mut vector = fixture();
    vector["events"].as_array_mut().unwrap().swap(0, 10);
    assert!(read(&files(&mut vector), &Evidence::default()).is_err());
}

#[test]
fn rejects_nonconsecutive_sequences_duplicate_members_gaps_and_long_lines() {
    for replacement in [
        b"{\"seq\":\"0\",\"seq\":\"0\"}\n".to_vec(),
        serde_json::to_vec(&json!({"seq":"0","at_us":"0","kind":"gap","direction":"s_to_i","first":"0","last":"0","records":"1","bytes":"0"})).unwrap(),
        vec![b' '; 513],
    ] {
        let mut vector = fixture();
        let mut data = files(&mut vector);
        data[1] = replacement;
        vector["meta"]["events_sha256"] = format!("{:x}", Sha256::digest(&data[1])).into();
        data[0] = serde_json::to_vec(&vector["meta"]).unwrap();
        assert!(read(&data, &Evidence::default()).is_err());
    }
    let mut vector = fixture();
    let mut data = files(&mut vector);
    let events = String::from_utf8(data[1].clone()).unwrap();
    data[1] = events
        .replacen("\"seq\":\"1\"", "\"seq\":\"2\"", 1)
        .into_bytes();
    vector["meta"]["events_sha256"] = format!("{:x}", Sha256::digest(&data[1])).into();
    data[0] = serde_json::to_vec(&vector["meta"]).unwrap();
    assert!(read(&data, &Evidence::default()).is_err());
}

#[test]
fn reader_stops_at_meta_cap_before_reading_payloads() {
    struct Unexpected;
    impl Read for Unexpected {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            panic!("payload must not be opened after an oversized meta");
        }
    }
    let mut meta = std::io::repeat(b' ');
    let error = VerifiedTranscript::read(
        [&mut meta, &mut Unexpected, &mut Unexpected, &mut Unexpected],
        &Evidence::default(),
    )
    .unwrap_err();
    assert_eq!(error.exit_code(), 8);
}

#[test]
fn successful_prefix_gates_use_observed_output_and_keep_partial_write_suffixes() {
    let source = verified();
    let mut playback = Playback::new(source.clone(), false);
    assert_eq!(playback.feed(), Feed::Wait);
    playback.observe(b"abc");
    assert_eq!(playback.feed(), Feed::Wait);
    playback.observe(b"def");
    assert_eq!(playback.feed(), Feed::Bytes(b"U"));
    assert!(playback.advance(2).is_err());
    playback.advance(1).unwrap();
    assert_eq!(playback.feed(), Feed::Bytes(b"VW"));
    playback.advance(1).unwrap();
    assert_eq!(playback.feed(), Feed::Bytes(b"W"));
    playback.advance(1).unwrap();
    assert_eq!(playback.feed(), Feed::Bytes(b"X"));
    playback.advance(1).unwrap();
    assert_eq!(playback.feed(), Feed::Close);
    playback.close();
    assert_eq!(playback.feed(), Feed::Closed);
    assert!(playback.finish(status()).successful());
    assert_eq!(playback.finish(status()).i_bytes, 4);
}

#[test]
fn eager_ignores_gates_and_never_feeds_the_raw_unforwarded_suffix() {
    let mut vector = fixture();
    vector["events"].as_array_mut().unwrap().remove(8);
    vector["events"][8]["offset"] = "3".into();
    vector["events"][8]["reason"] = "broken_pipe".into();
    vector["meta"]["i_forwarded"] = "3".into();
    let source = Arc::new(read(&files(&mut vector), &Evidence::default()).unwrap());
    let mut playback = Playback::new(source.clone(), true);
    assert_eq!(playback.feed(), Feed::Bytes(b"U"));
    playback.advance(1).unwrap();
    assert_eq!(playback.feed(), Feed::Bytes(b"VW"));
    playback.advance(1).unwrap();
    assert_eq!(playback.feed(), Feed::Bytes(b"W"));
    playback.advance(1).unwrap();
    assert_eq!(playback.feed(), Feed::Close);
    playback.close();
    playback.observe(b"abcdef");
    let diagnostic = playback.finish(status());
    assert!(diagnostic.successful());
    assert_eq!(diagnostic.i_bytes, 3);
}

#[test]
fn close_has_its_own_gate_and_does_not_follow_interactor_exit() {
    let mut vector = fixture();
    // All input forwards are eligible at zero; only the close waits for S.
    let events = vector["events"].as_array_mut().unwrap();
    let solution_read = events.remove(0);
    // Keep S forwards after its read, but release I's three prefixes first.
    events.retain(|event| event["direction"] != "s_to_i");
    for event in &mut *events {
        if matches!(event["kind"].as_str(), Some("forward" | "close")) {
            event["s_observed"] = "0".into();
            event["s_delivered"] = "0".into();
        }
    }
    let close = events.iter().position(|e| e["kind"] == "close").unwrap();
    events.insert(close, solution_read);
    events[close + 1]["s_observed"] = "6".into();
    events.push(json!({"seq":"0","at_us":"0","kind":"close","direction":"s_to_i","offset":"0","reason":"teardown","s_observed":"6","s_delivered":"0"}));
    vector["meta"]["s_forwarded"] = "0".into();
    let source = Arc::new(read(&files(&mut vector), &Evidence::default()).unwrap());
    let mut playback = Playback::new(source.clone(), false);
    for bytes in [1, 2, 1] {
        playback.advance(bytes).unwrap();
    }
    assert_eq!(playback.feed(), Feed::Wait);
    playback.observe(b"abcdef");
    assert_eq!(playback.feed(), Feed::Close);
}

#[test]
fn compares_every_raw_solution_byte_and_keeps_the_first_mismatch() {
    let source = verified();
    let mut playback = Playback::new(source.clone(), true);
    assert!(!playback.observe(b"abcd"));
    assert!(playback.observe(b"Xfmore"));
    assert_eq!(playback.feed(), Feed::Close);
    assert!(!playback.observe(b"later"));
    playback.idle_stop();
    let diagnostic = playback.finish(status());
    assert_eq!(diagnostic.outcome, Outcome::Diverged);
    assert_eq!(diagnostic.offset, Some(4));
    assert_eq!(diagnostic.expected_byte, Some(b'e'));
    assert_eq!(diagnostic.actual_byte, Some(b'X'));
    assert_eq!(diagnostic.s_bytes, 15);
    assert!(!diagnostic.successful());
}

#[test]
fn output_outcomes_and_termination_comparison_are_independent() {
    let source = verified();
    for (output, idle, outcome, offset, expected, actual) in [
        (&b"abcdef"[..], false, Outcome::Matched, None, None, None),
        (
            &b"abc"[..],
            false,
            Outcome::PrematureEof,
            Some(3),
            Some(b'd'),
            None,
        ),
        (
            &b"abcdefZlater"[..],
            true,
            Outcome::ExtraOutput,
            Some(6),
            None,
            Some(b'Z'),
        ),
        (&b"abc"[..], true, Outcome::Stalled, None, None, None),
        (&b"abcdef"[..], true, Outcome::Stalled, None, None, None),
    ] {
        let mut playback = Playback::new(source.clone(), true);
        playback.observe(output);
        if idle {
            playback.idle_stop();
        }
        let result = playback.finish(Termination::Exited { code: 0 });
        assert_eq!(
            (
                result.outcome,
                result.offset,
                result.expected_byte,
                result.actual_byte
            ),
            (outcome, offset, expected, actual)
        );
        assert_eq!(result.termination_matches, Some(false));
        assert_eq!(
            playback.finish(Termination::Unknown).termination_matches,
            None
        );
    }
    let mut vector = fixture();
    vector["meta"]["idle_us"] = Value::Null;
    let source = read(&files(&mut vector), &Evidence::default()).unwrap();
    assert_eq!(source.idle(), Duration::from_secs(1));
    assert_eq!(
        TRANSCRIPT_RESERVATION,
        2 * (1024 * 1024 + (65_536 + 64 + 1) * 512) + 1024
    );
}

fn persistent_fixture() -> Value {
    serde_json::from_slice(include_bytes!(
        "../../../report/wire/fixtures/persistent_transcript_vectors.json"
    ))
    .unwrap()
}
fn read_interactor(files: &[Vec<u8>; 4]) -> Result<VerifiedTranscript, SourceError> {
    let [meta, events, solution, interactor] = files;
    VerifiedTranscript::read_interactor(
        [
            &mut meta.as_slice(),
            &mut events.as_slice(),
            &mut solution.as_slice(),
            &mut interactor.as_slice(),
        ],
        &Evidence::default(),
    )
}

#[test]
fn persistent_case_replays_only_the_fresh_interactor_and_closes_at_boundary() {
    let files = files(&mut persistent_fixture());
    assert!(matches!(
        read(&files, &Evidence::default()),
        Err(SourceError::Ineligible(_))
    ));
    let source = Arc::new(read_interactor(&files).unwrap());
    assert_eq!(source.side(), Side::Interactor);
    assert_eq!(source.persistent(), Some((0, 1, 4)));
    assert_eq!(source.close_reason, "boundary");
    assert_eq!(
        source.recorded_termination(),
        Termination::Exited { code: 0 }
    );
    let mut playback = Playback::new(source, false);
    assert_eq!(playback.feed(), Feed::Wait);
    playback.observe(b"UVWX");
    assert_eq!(playback.feed(), Feed::Bytes(b"ab"));
    playback.advance(2).unwrap();
    assert_eq!(playback.feed(), Feed::Bytes(b"c"));
    playback.advance(1).unwrap();
    assert_eq!(playback.feed(), Feed::Close);
    playback.close();
    assert!(
        playback
            .finish(Termination::Exited { code: 0 })
            .successful()
    );
}

#[test]
fn persistent_reader_rejects_missing_duplicate_misdirected_and_inconsistent_boundaries() {
    for mutation in 0..9 {
        let mut vector = persistent_fixture();
        let events = vector["events"].as_array_mut().unwrap();
        match mutation {
            0 => {
                events.pop();
            }
            1 => {
                events.push(events.last().unwrap().clone());
            }
            2 => events.last_mut().unwrap()["direction"] = "i_to_s".into(),
            3 => events.last_mut().unwrap()["unconsumed"] = "2".into(),
            4 => events.last_mut().unwrap()["unconsumed"] = "7".into(),
            5 => events.last_mut().unwrap()["offset"] = "4".into(),
            6 => events.last_mut().unwrap()["s_observed"] = "5".into(),
            7 => {
                events.remove(9);
            }
            8 => {
                events.remove(7);
            }
            _ => unreachable!(),
        }
        assert!(
            read_interactor(&files(&mut vector)).is_err(),
            "mutation {mutation}"
        );
    }
    for persistent in [
        json!(null),
        json!({"session": 0}),
        json!({"session": "0", "position": 1}),
        json!({"session": 0, "position": 1, "extra": 0}),
    ] {
        let mut vector = persistent_fixture();
        vector["meta"]["persistent"] = persistent;
        assert!(read_interactor(&files(&mut vector)).is_err());
    }
}
