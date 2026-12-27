use super::*;
use crate::contests::Phase;

const CF: &[u8] = include_bytes!("fixtures/codeforces.json");
const AC: &str = include_str!("fixtures/atcoder.html");

#[test]
fn codeforces_maps_all_phases_missing_start_and_gym() {
    let source = source("codeforces", false).unwrap();
    assert_eq!(
        source.current_url(),
        "https://codeforces.com/api/contest.list?gym=false"
    );
    let entries = source.parse(CF, false).unwrap();
    assert_eq!(
        entries.iter().map(|entry| entry.phase).collect::<Vec<_>>(),
        [
            Phase::Upcoming,
            Phase::Running,
            Phase::Running,
            Phase::Running,
            Phase::Ended,
            Phase::Upcoming
        ]
    );
    assert_eq!(entries[0].identity, "codeforces:101");
    assert_eq!(entries[0].url, "https://codeforces.com/contest/101");
    assert_eq!(entries[0].duration_seconds, Some(7200));
    assert_eq!(
        entries[0]
            .start
            .as_ref()
            .unwrap()
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_second(),
        1800000000
    );
    assert_eq!(entries[5].start, None);
    assert!(entries.iter().all(|entry| entry.fetchable));
    let gym = super::source("codeforces", true).unwrap();
    assert!(gym.current_url().ends_with("gym=true"));
    let entries = gym
        .parse(include_bytes!("fixtures/gym.json"), false)
        .unwrap();
    assert_eq!(entries[0].identity, "codeforces:gym100001");
    assert_eq!(entries[0].url, "https://codeforces.com/gym/100001");
}

#[test]
fn codeforces_api_errors_keep_class_and_bound_comment() {
    let source = source("codeforces", false).unwrap();
    let error = source
        .parse(include_bytes!("fixtures/failed.json"), false)
        .unwrap_err();
    assert_eq!(
        (error.failure.class, error.failure.reason),
        ("parser_failure", "metadata")
    );
    assert_eq!(error.detail.as_deref(), Some("Synthetic API failure"));
    let error = source
        .parse(
            serde_json::json!({"status":"FAILED", "comment":"x".repeat(500)})
                .to_string()
                .as_bytes(),
            false,
        )
        .unwrap_err();
    assert_eq!(error.detail.unwrap().chars().count(), 200);
    for (from, to) in [
        ("BEFORE", "UNKNOWN"),
        ("\"id\":101", "\"id\":0"),
        ("7200", "-1"),
    ] {
        let invalid = String::from_utf8(CF.to_vec()).unwrap().replace(from, to);
        assert_eq!(
            source
                .parse(invalid.as_bytes(), false)
                .unwrap_err()
                .failure
                .reason,
            "metadata"
        );
    }
}

#[test]
fn atcoder_tables_offset_canonical_url_duration_and_archive() {
    let source = source("atcoder", false).unwrap();
    let entries = source.parse(AC.as_bytes(), false).unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].identity, "atcoder:running1");
    assert_eq!(entries[0].title, "Running Contest");
    assert_eq!(entries[0].url, "https://atcoder.jp/contests/running1/tasks");
    assert_eq!(entries[0].start.as_deref(), Some("2026-12-27T12:00:00Z"));
    assert_eq!(entries[1].duration_seconds, Some(432900));
    assert_eq!(
        entries.iter().map(|entry| entry.phase).collect::<Vec<_>>(),
        [Phase::Running, Phase::Upcoming, Phase::Ended]
    );
    assert!(entries[0].fetchable && !entries[1].fetchable && entries[2].fetchable);
    let no_running = AC.replacen("contest-table-action", "ignored-action", 1);
    assert_eq!(source.parse(no_running.as_bytes(), false).unwrap().len(), 2);
    let archive = source
        .parse(include_bytes!("fixtures/archive.html"), true)
        .unwrap();
    assert_eq!(archive[0].phase, Phase::Ended);
    assert_eq!(archive[0].start.as_deref(), Some("2026-01-01T18:04:05Z"));
    assert!(
        source
            .parse(include_bytes!("fixtures/archive-end.html"), true)
            .unwrap()
            .is_empty()
    );
    assert!(
        source
            .parse(b"<table><tbody></tbody></table>", true)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn malformed_atcoder_rows_are_member_failures() {
    let source = source("atcoder", false).unwrap();
    for (from, to) in [
        ("2026-12-27 21:00:00+0900", "bad time"),
        ("2026-12-27 21:00:00+0900", "2026-02-30 21:00:00+0900"),
        ("02:30", "02:60"),
        ("02:30", "bad duration"),
        ("02:30", "999999999999999999:00"),
        ("/contests/running1", "/contests/INVALID"),
        ("/contests/running1", "/wrong/running1"),
        (
            "Running   Contest </a>",
            "Running Contest </a><a href='/contests/another'>Other</a>",
        ),
    ] {
        let error = source
            .parse(AC.replace(from, to).as_bytes(), false)
            .unwrap_err();
        assert_eq!(
            (error.failure.class, error.failure.reason),
            ("parser_failure", "member"),
            "{from} -> {to}"
        );
    }
}

#[test]
fn listing_policy_uses_shared_challenge_markers_and_endpoint_limits() {
    for site in ["atcoder", "codeforces"] {
        let source = source(site, false).unwrap();
        let url = source.current_url();
        let policy = Request {
            source: source.as_ref(),
            url: &url,
        };
        let failure = policy
            .body(
                200,
                &HeaderMap::new(),
                b"<title>Just a moment</title><form id='challenge-form'></form>",
            )
            .unwrap_err();
        assert_eq!(failure.class, "challenge");
        let expected = if site == "codeforces" {
            16 * 1024 * 1024
        } else {
            crate::http::body::DECODED_CAP
        };
        assert_eq!(policy.body_limits().1, expected);
        assert!(policy.redirect(&Url::parse(&url).unwrap()).is_ok());
        assert_eq!(
            policy
                .redirect(&Url::parse(&format!("https://{}/login", source.host().name())).unwrap())
                .unwrap_err()
                .class,
            "auth_required"
        );
        assert!(
            policy
                .redirect(&Url::parse(&format!("https://{}/other", source.host().name())).unwrap())
                .is_err()
        );
    }
}
