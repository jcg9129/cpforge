use super::*;

fn vectors() -> Vec<Json> {
    include_bytes!("../fixtures/playback_vectors.jsonl")
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| super::super::read::read_json(line).unwrap())
        .collect()
}

#[test]
fn independent_replay_vectors_round_trip_in_contract_order_within_two_kib() {
    for line in include_bytes!("../fixtures/playback_vectors.jsonl")
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let value = super::super::read::read_json(line).unwrap();
        let replay = read_transcript_replay(&value).unwrap();
        assert_eq!(encode_transcript_replay(&replay).unwrap(), line);
        assert!(line.len() <= 2048);
        assert_eq!(
            replay.successful(),
            value["outcome"] == "matched" && value["termination_matches"] == true
        );
        let lines = replay.human_lines().join("\n");
        assert!(lines.contains("transcript playback (diagnostic heuristic)"));
        assert!(lines.contains(if replay.eager { "eager" } else { "paced" }));
        assert!(!lines.contains("accepted"));
        assert!(!lines.contains("reproduced"));
        if let Some(d) = replay.diagnostic {
            assert!(lines.contains(d.outcome.token()));
            if let Some(offset) = d.offset {
                assert!(lines.contains(format!("offset {offset}").as_str()));
            }
        } else {
            for field in [
                "outcome",
                "offset",
                "expected_byte",
                "actual_byte",
                "termination_matches",
            ] {
                assert!(value[field].is_null());
            }
        }
    }
}

#[test]
fn replay_reader_rejects_invalid_outcomes_bytes_status_sources_and_nullability() {
    let original = vectors()
        .into_iter()
        .find(|v| v["source"]["kind"] == "job" && v["outcome"] == "diverged")
        .unwrap();
    for (field, replacement) in [
        ("mode", Json::from("session")),
        ("idle_us", Json::from("0")),
        ("outcome", Json::from("reproduced")),
        ("outcome", Json::Null),
        ("offset", Json::from(3)),
        ("offset", Json::from("03")),
        ("offset", Json::from("18446744073709551616")),
        ("expected_byte", Json::from(256)),
        ("actual_byte", Json::from(-1)),
        ("expected_byte", Json::from("100")),
        ("termination_matches", Json::from("true")),
        ("execution", Json::from(-1)),
        ("execution", Json::from("1")),
    ] {
        let mut value = original.clone();
        value[field] = replacement;
        assert!(read_transcript_replay(&value).is_err(), "{field}");
    }
    for (field, replacement) in [
        ("kind", Json::from("other")),
        ("job", Json::from("../job")),
        ("test", Json::from("../test")),
        ("run", Json::from("0.candidate")),
        (
            "failure",
            Json::from("f-0123456789abcdef0123456789abcdef-0-0"),
        ),
        ("transcript_sha256", Json::from("F".repeat(64))),
    ] {
        let mut value = original.clone();
        value["source"][field] = replacement;
        assert!(read_transcript_replay(&value).is_err(), "{field}");
    }
    for field in original.as_object().unwrap().keys() {
        let mut value = original.clone();
        value.as_object_mut().unwrap().remove(field);
        assert!(read_transcript_replay(&value).is_err(), "missing {field}");
    }
}

#[test]
fn maximum_replay_sources_counters_and_transcript_error_fit_section_budget() {
    for mut replay in vectors().iter().map(|v| read_transcript_replay(v).unwrap()) {
        replay.diagnostic = None;
        replay.s_bytes = u64::MAX;
        replay.i_bytes = u64::MAX;
        replay.idle_us = u64::MAX;
        replay.execution = u32::MAX;
        replay.transcript = SessionTranscript::Failed {
            format: Some(2),
            error: "\"".repeat(128),
            at_offset: u64::MAX,
        };
        if let Origin::Job { test, .. } = &mut replay.source {
            *test = "x".repeat(64);
        }
        let bytes = encode_transcript_replay(&replay).unwrap();
        assert!(bytes.len() <= 2048);
        assert!(read_transcript_replay(&super::super::read::read_json(&bytes).unwrap()).is_ok());
    }
}
