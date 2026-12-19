use super::*;

#[tokio::test]
async fn si_4_01_gateway_retry_success() {
    outcome(
        vec![Reply::new(502), Reply::new(502), Reply::new(200)],
        ("success", ""),
        None,
    )
    .await;
}
#[tokio::test]
async fn si_4_02_exhausted_gateway_retries() {
    for status in [502, 504, 503] {
        let server = Server::start(vec![Reply::new(status).header("Retry-After", "bad"); 3]).await;
        let mut fixture = Fixture::new(server.address);
        let result = fixture.get().await;
        class(&result, ("network", "status"), &fixture.dispatcher, &server);
        assert_eq!(result.unwrap_err().http_status, Some(status));
        assert_eq!(fixture.dispatcher.wire_requests(), 3);
        assert_eq!(fixture.dispatcher.counts.retries, 2);
        fixture.expiry(Some(("http.t_end", 800)));
        let samples = fixture.samples.lock().unwrap().clone();
        let requests = server.finish(3).await;
        for (index, delay) in [200, 400].into_iter().enumerate() {
            assert!(
                requests[index + 1].arrival >= samples[index]["http.t_end"] + delay,
                "status {status}, retry {}",
                index + 1
            );
        }
    }
}

#[tokio::test]
async fn mixed_retry_responses_use_last_class() {
    for rate_last in [true, false] {
        let replies = if rate_last {
            vec![
                Reply::new(502),
                Reply::new(504),
                Reply::new(429).header("Retry-After", "5"),
            ]
        } else {
            vec![
                Reply::new(429).header("Retry-After", "5"),
                Reply::new(503).header("Retry-After", "5"),
                Reply::new(502),
            ]
        };
        let server = Server::start(replies).await;
        let mut fixture = Fixture::new(server.address);
        let result = fixture.get().await;
        class(
            &result,
            if rate_last {
                ("rate_limited", "")
            } else {
                ("network", "status")
            },
            &fixture.dispatcher,
            &server,
        );
        assert_eq!(fixture.dispatcher.wire_requests(), 3);
        assert_eq!(fixture.dispatcher.counts.retries, 2);
        let expiry = fixture.expiry(Some(if rate_last {
            ("http.t_headers", 500)
        } else {
            ("http.t_end", 800)
        }));
        let failure = result.unwrap_err();
        assert_eq!(failure.http_status, Some(if rate_last { 429 } else { 502 }));
        assert_eq!(failure.retry_at_ms, rate_last.then_some(expiry));
        server.finish(3).await;
    }
}
#[tokio::test]
async fn si_4_03_service_backoff() {
    let server = Server::start(vec![Reply::new(503), Reply::new(200)]).await;
    let mut fixture = Fixture::new(server.address);
    fixture.get().await.unwrap();
    fixture.expiry(None);
    let samples = fixture.samples.lock().unwrap().clone();
    let requests = server.finish(2).await;
    assert!(requests[1].arrival >= samples[0]["http.t_end"] + 200);
}
#[tokio::test]
async fn si_4_04_service_retry_after() {
    let server = Server::start(vec![
        Reply::new(503).header("Retry-After", "5"),
        Reply::new(200),
    ])
    .await;
    let mut fixture = Fixture::new(server.address);
    fixture.get().await.unwrap();
    fixture.expiry(None);
    let samples = fixture.samples.lock().unwrap().clone();
    let requests = server.finish(2).await;
    assert!(requests[1].arrival >= samples[0]["http.t_headers"] + 500);
}
#[tokio::test]
async fn si_4_05_rate_retries() {
    outcome(
        vec![Reply::new(429).header("Retry-After", "5"); 3],
        ("rate_limited", ""),
        Some(("http.t_headers", 500)),
    )
    .await;
}
#[tokio::test]
async fn si_4_06_rate_default() {
    outcome(
        vec![Reply::new(429)],
        ("rate_limited", ""),
        Some(("http.t_headers", 6000)),
    )
    .await;
}
#[tokio::test]
async fn si_4_07_long_retry_after() {
    for status in [429, 503] {
        outcome(
            vec![Reply::new(status).header("Retry-After", "120")],
            ("rate_limited", ""),
            Some(("http.t_headers", 12_000)),
        )
        .await;
    }
}
#[tokio::test]
async fn si_4_08_retry_after_clamp() {
    outcome(
        vec![Reply::new(429).header("Retry-After", "99999")],
        ("rate_limited", ""),
        Some(("http.t_headers", 360_000)),
    )
    .await;
}
#[tokio::test]
async fn si_4_09_http_dates() {
    for date in [
        "Sun, 06 Nov 1994 08:49:37 GMT",
        "Sunday, 06-Nov-94 08:49:37 GMT",
        "Sun Nov  6 08:49:37 1994",
    ] {
        let server = Server::start(vec![
            Reply::new(429).header("Retry-After", date),
            Reply::new(200),
        ])
        .await;
        let mut timing = timing();
        timing.test.wall_offset_ms = Some(Arc::new(std::sync::atomic::AtomicI64::new(
            784_111_747_000 - server::now() as i64,
        )));
        let mut fixture = Fixture::with_timing(server.address, timing);
        fixture.get().await.unwrap();
        fixture.expiry(None);
        let samples = fixture.samples.lock().unwrap().clone();
        assert_eq!(samples.len(), 2);
        // Both clocks advance together; only their epoch differs.
        let seconds = (784_111_777_000_u64 - samples[0]["http.t_headers"]).div_ceil(1000);
        assert!((1..=30).contains(&seconds));
        assert!(samples[1]["http.t_send"] >= samples[0]["http.t_headers"] + seconds * 100);
        server.finish(2).await;
    }
}
fn unusable() -> Vec<Reply> {
    vec![
        Reply::new(429).header("Retry-After", "bad"),
        Reply::new(429).header("Retry-After", "Sun, 06 Nov 1994 08:49:37 GMT"),
        Reply::new(429).header("Retry-After", "00000000001"),
        Reply::new(429)
            .header("Retry-After", "5")
            .header("Retry-After", "5"),
    ]
}
#[tokio::test]
async fn si_4_10_unusable_rate_values() {
    for reply in unusable() {
        outcome(
            vec![reply],
            ("rate_limited", ""),
            Some(("http.t_headers", 6000)),
        )
        .await;
    }
}
#[tokio::test]
async fn si_4_11_unusable_service_values() {
    for mut reply in unusable() {
        reply.status = 503;
        outcome(vec![reply, Reply::new(200)], ("success", ""), None).await;
    }
}
#[tokio::test]
async fn si_4_12_header_challenges() {
    for reply in [
        Reply::new(403),
        Reply::new(503).header("cf-mitigated", "challenge"),
    ] {
        outcome(
            vec![reply],
            ("challenge", ""),
            Some(("http.t_headers", 6000)),
        )
        .await;
    }
}
#[tokio::test]
async fn si_4_13_body_markers_policy() {
    for (body, expected) in [
        (b"challenge".as_slice(), "challenge"),
        (b"login".as_slice(), "auth_required"),
    ] {
        outcome(
            vec![Reply::new(200).body(body.to_vec())],
            (expected, ""),
            Some(("http.t_end", 6000)),
        )
        .await;
    }
}
#[tokio::test]
async fn si_4_14_challenge_keeps_longer_header_cooldown() {
    outcome(
        vec![
            Reply::new(503)
                .header("Retry-After", "120")
                .header("cf-mitigated", "challenge"),
        ],
        ("challenge", ""),
        Some(("http.t_headers", 12_000)),
    )
    .await;
}
#[tokio::test]
async fn si_4_15_rate_precedes_corrupt_body() {
    outcome(
        vec![
            Reply::new(429)
                .header("Retry-After", "30")
                .header("Content-Encoding", "gzip")
                .body(b"corrupt".to_vec());
            3
        ],
        ("rate_limited", ""),
        Some(("http.t_headers", 3000)),
    )
    .await;
}
#[tokio::test]
async fn si_4_16_nonretry_statuses() {
    for (status, class, reason) in [
        (401, "auth_required", ""),
        (404, "not_found", ""),
        (410, "not_found", ""),
        (407, "network", "proxy"),
        (500, "network", "status"),
        (501, "network", "status"),
        (204, "network", "status"),
    ] {
        outcome(vec![Reply::new(status)], (class, reason), None).await;
    }
}
#[tokio::test]
async fn si_4_18_reset_body_retry() {
    let mut reset = Reply::new(200).body(b"partial".to_vec());
    reset.declared_length = Some(1024);
    let server = Server::start(vec![reset, Reply::new(200)]).await;
    let mut fixture = Fixture::new(server.address);
    let response = fixture.get().await.unwrap();
    assert_eq!(response.body, b"page");
    assert_eq!(response.retries, 1);
    assert_eq!(fixture.dispatcher.wire_requests(), 2);
    fixture.expiry(None);
    {
        let diagnostics = &fixture.dispatcher.permits.timing.test.diagnostics;
        let attempts = diagnostics.0.lock().unwrap();
        assert_eq!(attempts.len(), 2);
        assert_eq!(attempts[0].outcome, Some(("network", "transport")));
        assert!(!attempts[0].error_sources.is_empty());
        assert_eq!(attempts[1].outcome, Some(("success", "")));
        assert_eq!(attempts[1].body_received, b"page".len());
        assert!(attempts[1].error_sources.is_empty());
    }
    let requests = server.finish(2).await;
    assert_eq!(requests[0].body_written, b"partial".len());
    assert_ne!(requests[0].connection, requests[1].connection);
    assert!(requests[1].arrival >= fixture.samples.lock().unwrap()[0]["http.t_end"] + 200);
}

#[tokio::test]
async fn diagnostics_preserve_timeout_before_transport_retry() {
    let mut slow = Reply::new(200);
    slow.headers_delay = Duration::from_secs(4);
    let mut closed = Reply::new(200);
    closed.close = true;
    let server = Server::start(vec![slow, closed.clone(), closed]).await;
    let mut fixture = Fixture::new(server.address);
    let result = fixture.get().await;
    class(
        &result,
        ("network", "transport"),
        &fixture.dispatcher,
        &server,
    );
    assert_eq!(fixture.dispatcher.wire_requests(), 3);
    {
        let diagnostics = &fixture.dispatcher.permits.timing.test.diagnostics;
        let attempts = diagnostics.0.lock().unwrap();
        assert_eq!(attempts.len(), 3);
        assert_eq!(attempts[0].outcome, Some(("network", "timeout")));
        assert!(attempts[0].error_sources.is_empty());
        for attempt in &attempts[1..] {
            assert_eq!(attempt.outcome, Some(("network", "transport")));
            assert!(!attempt.error_sources.is_empty());
        }
        assert!(attempts.iter().all(|attempt| attempt.body_received == 0));
    }
    let requests = server.finish(3).await;
    // The timed-out reply's handler still writes after its delay, into a
    // socket the client has closed; macOS can accept that write. The client
    // side already asserts that no attempt received body bytes.
    assert!(
        requests[1..]
            .iter()
            .all(|request| request.body_written == 0)
    );
}
