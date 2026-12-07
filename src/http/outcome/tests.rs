use super::*;
use reqwest::header::HeaderValue;

fn headers(values: &[&str]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for value in values {
        headers.append(RETRY_AFTER, HeaderValue::from_str(value).unwrap());
    }
    headers
}

#[test]
fn retry_after_delta_bounds_and_repeated_values() {
    for (value, expected) in [
        ("0", Some(0)),
        ("\t 5 \t", Some(5)),
        ("2147483647", Some(2_147_483_647)),
        ("2147483648", None),
        ("00000000001", None),
        ("-1", None),
        ("+1", None),
        ("1.0", None),
        ("", None),
        ("5, 5", None),
    ] {
        assert_eq!(retry_after(&headers(&[value]), 0), expected, "{value}");
    }
    assert_eq!(retry_after(&headers(&["5", "5"]), 0), None);
}

#[test]
fn three_http_dates_round_up_and_reject_invalid_dates() {
    let date = epoch(1994, 11, 6).unwrap() * 1000 + (8 * 3600 + 49 * 60 + 37) * 1000;
    for value in [
        "Sun, 06 Nov 1994 08:49:37 GMT",
        "Sunday, 06-Nov-94 08:49:37 GMT",
        "Sun Nov  6 08:49:37 1994",
    ] {
        assert_eq!(retry_after(&headers(&[value]), date - 29_001), Some(30));
        assert_eq!(retry_after(&headers(&[value]), date), None);
        assert_eq!(retry_after(&headers(&[value]), date + 1), None);
    }
    for value in [
        "Sun, 31 Feb 2094 08:49:37 GMT",
        "Sun, 06 Nov 10000 08:49:37 GMT",
        "Sun, 06 Nov 2094 24:49:37 GMT",
        "Sun, 06 Nov 2094 08:49:37 UTC",
        "nonsense",
    ] {
        assert_eq!(retry_after(&headers(&[value]), date), None);
    }
    assert_eq!(epoch(1970, 1, 1), Some(0));
    assert_eq!(epoch(2000, 2, 29), Some(951_782_400));
    assert_eq!(epoch(2100, 2, 29), None);
}

#[test]
fn ordered_outcomes_and_expiry_terms() {
    let timing = Timing::default();
    for (status, values, class, retry, backoff, expiry) in [
        (502, vec![], "network", true, true, None),
        (504, vec![], "network", true, true, None),
        (503, vec![], "network", true, true, None),
        (503, vec!["bad"], "network", true, true, None),
        (503, vec!["5"], "rate_limited", true, false, Some(6000)),
        (429, vec!["5"], "rate_limited", true, false, Some(6000)),
        (429, vec![], "rate_limited", false, false, Some(61_000)),
        (
            429,
            vec!["120"],
            "rate_limited",
            false,
            false,
            Some(121_000),
        ),
        (
            503,
            vec!["120"],
            "rate_limited",
            false,
            false,
            Some(121_000),
        ),
        (
            429,
            vec!["99999"],
            "rate_limited",
            false,
            false,
            Some(3_601_000),
        ),
        (403, vec![], "challenge", false, false, Some(61_000)),
        (401, vec![], "auth_required", false, false, None),
        (404, vec![], "not_found", false, false, None),
        (410, vec![], "not_found", false, false, None),
        (407, vec![], "network", false, false, None),
        (500, vec![], "network", false, false, None),
        (501, vec![], "network", false, false, None),
        (204, vec![], "network", false, false, None),
    ] {
        let info = Headers::new(status, &headers(&values), 1000, &timing);
        assert_eq!(info.expiry, expiry, "{status}");
        let (failure, actual_retry, actual_backoff) = info.classify(status, 1000).unwrap();
        assert_eq!(
            (failure.class, actual_retry, actual_backoff),
            (class, retry, backoff)
        );
    }
    for status in [200, 301, 302, 303, 304, 307, 308] {
        assert!(
            Headers::new(status, &HeaderMap::new(), 0, &timing)
                .classify(status, 0)
                .is_none()
        );
    }
}

#[test]
fn challenge_precedes_rate_and_keeps_the_longer_cooldown() {
    let timing = Timing::default();
    for (status, value, expiry) in [
        (503, "120", 121_000),
        (503, "5", 61_000),
        (200, "120", 61_000),
        (429, "99999", 3_601_000),
    ] {
        let mut headers = headers(&[value]);
        headers.insert("cf-mitigated", HeaderValue::from_static("challenge"));
        let info = Headers::new(status, &headers, 1000, &timing);
        assert_eq!(info.expiry, Some(expiry));
        let (failure, retry, _) = info.classify(status, 0).unwrap();
        assert_eq!(failure.class, "challenge");
        assert!(!retry);
    }
}
