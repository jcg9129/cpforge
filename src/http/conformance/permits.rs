use super::*;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

#[tokio::test]
async fn si_3_05_header_state_is_valid_at_write() {
    for seconds in [None, Some(3600)] {
        let mut reply = Reply::new(if seconds.is_some() { 429 } else { 200 });
        reply.headers_delay = Duration::from_millis(500);
        if let Some(seconds) = seconds {
            reply = reply.header("Retry-After", &seconds.to_string());
        }
        let server = Server::start(vec![reply]).await;
        let mut fixture = Fixture::new(server.address);
        let base = fixture.directory.0.clone();
        let captured: Arc<Mutex<Option<toml_edit::DocumentMut>>> = Arc::default();
        let capture = captured.clone();
        fixture.dispatcher.permits.timing.test.barrier = Some(Arc::new(move |point| {
            if point == "http.after_header_write" {
                *capture.lock().unwrap() = Some(
                    fs::read_to_string(base.join("http").join("cses.fi.next"))
                        .unwrap()
                        .parse()
                        .unwrap(),
                );
            }
        }));
        let result = fixture.get().await;
        class(
            &result,
            if seconds.is_some() {
                ("rate_limited", "")
            } else {
                ("success", "")
            },
            &fixture.dispatcher,
            &server,
        );
        {
            let samples = fixture.samples.lock().unwrap();
            let sample = &samples[0];
            let captured = captured.lock().unwrap();
            let state = captured.as_ref().unwrap();
            let written = number(state, "written_at_ms");
            let next = number(state, "next_allowed_at_ms");
            assert_eq!(written, sample["http.t_wh"]);
            assert!(written >= sample["http.t_headers"]);
            assert_eq!(
                state["pending"]["since_ms"].as_integer().unwrap() as u64,
                sample["http.t_start"]
            );
            assert!(
                sample["http.t_start"] <= written && written <= next && next <= written + 369_200
            );
            assert_eq!(
                next,
                seconds.map_or(written + 100, |s| (sample["http.t_headers"] + s * 100)
                    .max(written + 100))
            );
        }
        server.finish(1).await;
    }
}
#[tokio::test]
async fn si_3_06_delayed_writes_refresh_spacing() {
    for point in ["http.before_header_write", "http.before_outcome_write"] {
        let server = Server::start(vec![Reply::new(200), Reply::new(200)]).await;
        let mut fixture = Fixture::new(server.address);
        fixture.dispatcher.permits.timing.test.barrier = Some(Arc::new(move |name| {
            if name == point {
                std::thread::sleep(Duration::from_millis(100));
            }
        }));
        fixture.get().await.unwrap();
        fixture.expiry(None);
        fixture.get().await.unwrap();
        fixture.expiry(None);
        let samples = fixture.samples.lock().unwrap().clone();
        for sample in &samples {
            let (write, origin) = if point == "http.before_header_write" {
                ("http.t_wh", "http.t_headers")
            } else {
                ("http.t_wo", "http.t_end")
            };
            assert!(sample[write] >= sample[origin] + 100);
        }
        let requests = server.finish(2).await;
        assert!(requests[1].arrival >= samples[0]["http.t_wo"] + 100);
    }
}
#[tokio::test]
async fn si_3_08_corrupt_rate_body_still_persists_at_headers() {
    let reply = Reply::new(429)
        .header("Retry-After", "30")
        .header("Content-Encoding", "gzip")
        .body(b"corrupt".to_vec());
    let server = Server::start(vec![reply; 3]).await;
    let mut fixture = Fixture::new(server.address);
    let base = fixture.directory.0.clone();
    let snapshots: Arc<Mutex<Vec<toml_edit::DocumentMut>>> = Arc::default();
    let capture = snapshots.clone();
    fixture.dispatcher.permits.timing.test.barrier = Some(Arc::new(move |point| {
        if point == "http.after_header_write" {
            capture.lock().unwrap().push(
                fs::read_to_string(base.join("http").join("cses.fi.next"))
                    .unwrap()
                    .parse()
                    .unwrap(),
            );
        }
    }));
    class(
        &fixture.get().await,
        ("rate_limited", ""),
        &fixture.dispatcher,
        &server,
    );
    fixture.expiry(Some(("http.t_headers", 3000)));
    {
        let samples = fixture.samples.lock().unwrap();
        for (snapshot, sample) in snapshots.lock().unwrap().iter().zip(samples.iter()) {
            assert!(number(snapshot, "next_allowed_at_ms") >= sample["http.t_headers"] + 3000);
        }
    }
    server.finish(3).await;
}
#[tokio::test]
async fn si_3_11_failed_reservation_sends_nothing() {
    let server = Server::start(vec![]).await;
    let mut fixture = Fixture::new(server.address);
    fixture.dispatcher.permits.timing.test.fail_writes = Some(Arc::new(AtomicBool::new(true)));
    class(
        &fixture.get().await,
        ("network", "permit"),
        &fixture.dispatcher,
        &server,
    );
    assert_eq!(fixture.dispatcher.wire_requests(), 0);
    assert_eq!(server.trace.lock().unwrap().connections, 0);
    server.finish(0).await;
}
#[tokio::test]
async fn si_3_12_failed_outcome_blocks_host_and_sync_warns() {
    for sync_only in [false, true] {
        let server = Server::start(vec![Reply::new(200)]).await;
        let mut fixture = Fixture::new(server.address);
        let failed = Arc::new(AtomicBool::new(false));
        if sync_only {
            fixture.dispatcher.permits.timing.test.fail_sync = true;
        } else {
            fixture.dispatcher.permits.timing.test.fail_writes = Some(failed.clone());
            fixture.dispatcher.permits.timing.test.barrier = Some(Arc::new(move |point| {
                if point == "http.after_classify" {
                    failed.store(true, Ordering::SeqCst);
                }
            }));
        }
        fixture.get().await.unwrap();
        if sync_only {
            assert!(!fixture.dispatcher.permits.take_warnings().is_empty());
            assert!(fixture.directory.state(Host::Cses).get("pending").is_none());
        } else {
            class(
                &fixture.get().await,
                ("network", "permit"),
                &fixture.dispatcher,
                &server,
            );
            assert_eq!(
                fixture.directory.state(Host::Cses)["pending"]["kind"].as_str(),
                Some("body")
            );
            let since = fixture.directory.state(Host::Cses)["pending"]["since_ms"]
                .as_integer()
                .unwrap() as u64;
            let mut next = processes::Worker::start(
                &fixture.directory,
                server.address,
                "recovery",
                Host::Cses,
                1,
                "normal",
                10,
            );
            let result = next.wait().await;
            assert_eq!(result["results"][0]["class"], "rate_limited");
            assert_eq!(
                result["results"][0]["retry_at"].as_u64(),
                Some(since + 9000)
            );
            assert_eq!(result["wire"], 0);
        }
        server.finish(1).await;
    }
}
#[tokio::test]
async fn si_3_13_cancellation_before_and_after_headers() {
    for after_headers in [false, true] {
        let mut reply = Reply::new(429).header("Retry-After", "30");
        if !after_headers {
            reply.headers_delay = Duration::from_millis(500);
        }
        let server = Server::start(vec![reply]).await;
        let mut fixture = Fixture::new(server.address);
        let cancel = CancelToken::new();
        if after_headers {
            let token = cancel.clone();
            fixture.dispatcher.permits.timing.test.barrier = Some(Arc::new(move |point| {
                if point == "http.after_header_write" {
                    token.cancel();
                }
            }));
        }
        let trigger = cancel.clone();
        let trace = server.trace.clone();
        let task = tokio::spawn(async move {
            if !after_headers {
                tokio::time::timeout(Duration::from_secs(2), async {
                    while trace.lock().unwrap().requests.is_empty() {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .expect("request arrival watchdog");
                tokio::time::sleep(Duration::from_millis(100)).await;
                trigger.cancel();
            }
        });
        let result = fixture
            .dispatcher
            .get(
                Host::Cses,
                "https://cses.fi/task/1",
                &Identity,
                None,
                &cancel,
            )
            .await;
        class(&result, ("cancelled", ""), &fixture.dispatcher, &server);
        task.await.unwrap();
        fixture.expiry(Some(if after_headers {
            ("http.t_headers", 3000)
        } else {
            ("http.t_start", 9000)
        }));
        server.finish(1).await;
    }
}
fn seed(directory: &Directory, written: u64, next: u64) {
    fs::create_dir_all(directory.0.join("http")).unwrap();
    fs::write(
        directory.0.join("http").join("cses.fi.next"),
        format!("schema = 1\nwritten_at_ms = {written}\nnext_allowed_at_ms = {next}\n"),
    )
    .unwrap();
}
#[tokio::test]
async fn si_3_14_malformed_future_and_unreadable_states() {
    for bytes in ["broken", "schema = 99\n", "invalid-duration", "directory"] {
        let server = Server::start(vec![]).await;
        let mut fixture = Fixture::new(server.address);
        let path = fixture.directory.0.join("http").join("cses.fi.next");
        fs::create_dir(fixture.directory.0.join("http")).unwrap();
        if bytes == "directory" {
            fs::create_dir(&path).unwrap();
        } else if bytes == "invalid-duration" {
            let now = server::now();
            fs::write(
                &path,
                format!(
                    "schema = 1\nwritten_at_ms = {now}\nnext_allowed_at_ms = {}\n",
                    now + 1_080_000
                ),
            )
            .unwrap();
        } else {
            fs::write(&path, bytes).unwrap();
        }
        let before = server::now();
        let result = fixture.get().await;
        if bytes == "schema = 99\n" {
            class(
                &result,
                ("network", "permit_state"),
                &fixture.dispatcher,
                &server,
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
        } else if bytes == "directory" {
            class(&result, ("network", "permit"), &fixture.dispatcher, &server);
        } else {
            class(&result, ("rate_limited", ""), &fixture.dispatcher, &server);
            let state = fixture.directory.state(Host::Cses);
            let written = number(&state, "written_at_ms");
            let next = number(&state, "next_allowed_at_ms");
            assert!(written >= before);
            assert!(next >= before + 9000 && next <= server::now() + 9000);
            assert_eq!(result.unwrap_err().retry_at_ms, Some(next));
            assert!(state.get("pending").is_none());
        }
        assert_eq!(fixture.dispatcher.wire_requests(), 0);
        assert_eq!(server.trace.lock().unwrap().connections, 0);
        server.finish(0).await;
    }
}
#[tokio::test]
async fn si_3_16_wall_clock_rollback_and_forward() {
    for offset in [-300, -172_800_000, 180_000] {
        let server = Server::start(vec![]).await;
        let mut fixture = Fixture::new(server.address);
        // Place the write ahead of the real clock to avoid startup jitter at the
        // one-second rollback threshold (scaled to 100 ms).
        let written = server::now() + 100;
        seed(&fixture.directory, written, written + 360_000);
        fixture.dispatcher.permits.timing.test.wall_offset_ms =
            Some(Arc::new(AtomicI64::new(offset)));
        let before = server::now().saturating_add_signed(offset);
        let result = fixture.get().await;
        class(&result, ("rate_limited", ""), &fixture.dispatcher, &server);
        let expiry = result.unwrap_err().retry_at_ms.unwrap();
        if offset < 0 {
            assert!(
                expiry >= before + 360_000
                    && expiry <= server::now().saturating_add_signed(offset) + 360_000
            );
        } else {
            assert_eq!(expiry, written + 360_000);
        }
        server.finish(0).await;
    }
}
#[tokio::test]
async fn si_3_17_persisted_cooldown_threshold() {
    for milliseconds in [6100, 5900] {
        let expected = usize::from(milliseconds == 5900);
        let server = Server::start(vec![Reply::new(200); expected]).await;
        let mut fixture = Fixture::new(server.address);
        let written = server::now();
        let next = written + milliseconds;
        seed(&fixture.directory, written, next);
        let result = fixture.get().await;
        if expected == 0 {
            class(&result, ("rate_limited", ""), &fixture.dispatcher, &server);
            assert_eq!(result.unwrap_err().retry_at_ms, Some(next));
        } else {
            result.unwrap();
        }
        let requests = server.finish(expected).await;
        if expected == 1 {
            assert!(requests[0].arrival >= next);
        }
    }
}
#[tokio::test]
async fn si_3_18_cancel_spacing_wait() {
    let server = Server::start(vec![]).await;
    let mut fixture = Fixture::new(server.address);
    let written = server::now();
    seed(&fixture.directory, written, written + 3000);
    let cancel = CancelToken::new();
    let trigger = cancel.clone();
    let task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        trigger.cancel();
    });
    let start = Instant::now();
    let result = fixture
        .dispatcher
        .get(
            Host::Cses,
            "https://cses.fi/task/1",
            &Identity,
            None,
            &cancel,
        )
        .await;
    class(&result, ("cancelled", ""), &fixture.dispatcher, &server);
    assert!(start.elapsed() < Duration::from_millis(500));
    task.await.unwrap();
    assert_eq!(fixture.dispatcher.wire_requests(), 0);
    assert_eq!(
        number(&fixture.directory.state(Host::Cses), "next_allowed_at_ms"),
        written + 3000
    );
    server.finish(0).await;
}
#[tokio::test]
async fn si_2_25_budget_is_absolute_and_sticky() {
    // 502 backoffs are 200, 400 and 800 ms. Three logical requests reach
    // the fixed deadline during the third request's retry wait.
    let server = Server::start(vec![Reply::new(502); 20]).await;
    let mut fixture = Fixture::new(server.address);
    let start = Instant::now();
    fixture
        .dispatcher
        .set_test_deadline(start + Duration::from_secs(3));
    let mut logical = 0;
    let result = loop {
        logical += 1;
        assert!(logical <= 5, "time budget did not stop requests");
        let result = fixture.get().await;
        if result.as_ref().is_err_and(|error| error.reason == "budget") {
            break result;
        }
    };
    class(&result, ("network", "budget"), &fixture.dispatcher, &server);
    class(
        &fixture.get().await,
        ("network", "budget"),
        &fixture.dispatcher,
        &server,
    );
    assert!(start.elapsed() < Duration::from_millis(3400));
    let samples = fixture.samples.lock().unwrap().clone();
    let first = samples[0]["http.t_start"];
    // Sites §4.2 permits expiry after reservation and before send. Such an
    // attempt has t_start/outcome samples, but no t_send (§10.3).
    for sample in &samples {
        if let Some(sent) = sample.get("http.t_send") {
            assert!(*sent < first + 3000, "send after budget: {sample:?}");
        }
    }
    let expected = fixture.dispatcher.wire_requests() as usize;
    assert_eq!(
        samples
            .iter()
            .filter(|sample| sample.contains_key("http.t_send"))
            .count(),
        expected,
        "every wire request must retain its send sample: {samples:?}"
    );
    assert!((1..=7).contains(&expected));
    server.finish_partial(expected).await;
}
#[tokio::test(start_paused = true)]
async fn binary_replay_budget_allows_work_between_requests_and_still_expires() {
    let directory = Directory::new();
    let mut timing = crate::http::test_hooks::replay_timing(Timing::default());
    timing.test.clock = Some((server::now(), Instant::now()));
    let replay = Replay::new(
        [1, 2]
            .into_iter()
            .map(|number| Exchange {
                method: reqwest::Method::GET,
                request_body: Vec::new(),
                request_language: None,
                url: format!("https://cses.fi/task/{number}"),
                conditional: false,
                status: 200,
                headers: HeaderMap::new(),
                body: b"page".to_vec(),
            })
            .collect(),
    );
    let mut dispatcher = Dispatcher::new(PermitStore::new(directory.0.clone(), timing))
        .with_test_transport(Transport::replay(replay.clone()).unwrap());
    let cancel = CancelToken::new();
    dispatcher
        .get(
            Host::Cses,
            "https://cses.fi/task/1",
            &Identity,
            None,
            &cancel,
        )
        .await
        .unwrap();
    // Simulate durable work or runner scheduling beyond the old 9 s budget.
    tokio::time::advance(Duration::from_secs(10)).await;
    dispatcher
        .get(
            Host::Cses,
            "https://cses.fi/task/2",
            &Identity,
            None,
            &cancel,
        )
        .await
        .unwrap();
    // The larger budget is still absolute across logical requests and sticky.
    tokio::time::advance(Duration::from_secs(90)).await;
    for _ in 0..2 {
        let error = dispatcher
            .get(
                Host::Cses,
                "https://cses.fi/task/3",
                &Identity,
                None,
                &cancel,
            )
            .await
            .unwrap_err();
        assert_eq!((error.class, error.reason), ("network", "budget"));
    }
    replay.assert_finished(dispatcher.wire_requests());
}

#[tokio::test]
async fn h2_refusal_records_connection_without_wire_request() {
    let server = Server::with_alpn(vec![], b"h2").await;
    let mut fixture = Fixture::new(server.address);
    class(
        &fixture.get().await,
        ("network", "tls"),
        &fixture.dispatcher,
        &server,
    );
    assert_eq!(fixture.dispatcher.wire_requests(), 0);
    assert_eq!(server.trace.lock().unwrap().connections, 1);
    fixture.expiry(None);
    server.finish(0).await;
}

#[test]
fn si_2_24_every_redirect_and_retry_consumes_request_budget() {
    crate::jobs::engine::tests::run_test(move || async move {
        // Sites §10 permits replay. This row tests the request counter; real
        // TLS scheduling can exhaust the independent §3.4 time/attempt bounds
        // first. Keep all scaled waits, with both clocks advancing together,
        // under run_test's real-time watchdog. SI-2.25 covers the time budget.
        tokio::time::pause();
        let mut timing = timing();
        timing.test.clock = Some((server::now(), Instant::now()));
        let exchange = |path: &str, status, headers| Exchange {
            method: reqwest::Method::GET,
            request_body: Vec::new(),
            request_language: None,
            url: format!("https://cses.fi{path}"),
            conditional: false,
            status,
            headers,
            body: b"page".to_vec(),
        };
        let mut script = vec![exchange("/section", 200, HeaderMap::new())];
        for index in 0..50 {
            let path = format!("/member/{index}");
            let target = format!("{path}/final");
            let mut headers = HeaderMap::new();
            headers.insert("location", target.parse().unwrap());
            script.push(exchange(&path, 302, headers));
            script.extend((0..3).map(|_| exchange(&target, 502, HeaderMap::new())));
        }
        script.truncate(200);
        let replay = Replay::new(script);
        let directory = Directory::new();
        let mut dispatcher = Dispatcher::new(PermitStore::new(directory.0.clone(), timing))
            .with_test_transport(Transport::replay(replay.clone()).unwrap());
        let cancel = CancelToken::new();
        dispatcher
            .get(
                Host::Cses,
                "https://cses.fi/section",
                &Identity,
                None,
                &cancel,
            )
            .await
            .unwrap();
        for index in 0..53 {
            let result = dispatcher
                .get(
                    Host::Cses,
                    &format!("https://cses.fi/member/{index}"),
                    &Identity,
                    None,
                    &cancel,
                )
                .await;
            class_traced(
                &result,
                if index < 49 {
                    ("network", "status")
                } else {
                    ("network", "budget")
                },
                &dispatcher,
                None,
            );
        }
        assert_eq!(dispatcher.wire_requests(), 200);
        replay.assert_finished(dispatcher.wire_requests());
    });
}

#[test]
fn si_2_23_blackholed_connects_obey_connect_timeout() {
    crate::jobs::engine::tests::run_test(move || async move {
        // Measure just the connect future on a controlled clock. Dispatcher wall
        // time also includes durable permit writes, lock acquisition and backoffs;
        // none of those is bounded by the client's connect timeout.
        let connect_timing = timing();
        let probe =
            Transport::connection_failure(refused_address(), &connect_timing, true).unwrap();
        let request = probe
            .client()
            .get("https://cses.fi/task/1")
            .unwrap()
            .build()
            .unwrap();
        let mut connect_failed = false;
        {
            let connect = probe.execute(request, &mut connect_failed, &connect_timing);
            tokio::pin!(connect);
            tokio::time::pause();
            let pending = std::future::poll_fn(|cx| {
                std::task::Poll::Ready(std::future::Future::poll(connect.as_mut(), cx).is_pending())
            })
            .await;
            assert!(pending, "blackholed connect completed before its timer");
            let timeout = connect_timing.duration(10_000);
            tokio::time::advance(timeout - Duration::from_millis(1)).await;
            let pending = std::future::poll_fn(|cx| {
                std::task::Poll::Ready(std::future::Future::poll(connect.as_mut(), cx).is_pending())
            })
            .await;
            assert!(pending, "connect timeout fired before {timeout:?}");
            // Let the timer driver deliver the deadline; advance() alone need not
            // poll every timer before returning. This is virtual time, with one
            // extra timer tick allowed, under run_test's real-time watchdog.
            let completed = tokio::time::timeout(Duration::from_millis(2), connect).await;
            tokio::time::resume();
            assert!(
                matches!(completed, Ok(Err(ref error)) if (error.class, error.reason) == ("network", "timeout")),
                "connect did not time out at {timeout:?}: {completed:?}",
            );
        }
        assert!(connect_failed);

        let server = Server::start(vec![]).await;
        let mut fixture = Fixture::new(server.address);
        let transport = Transport::connection_failure(server.address, &timing(), true).unwrap();
        let attempts = transport.connection_attempts();
        fixture.dispatcher = fixture.dispatcher.with_test_transport(transport);
        class(
            &fixture.get().await,
            ("network", "timeout"),
            &fixture.dispatcher,
            &server,
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
        assert_eq!(fixture.dispatcher.wire_requests(), 0);
        fixture.expiry(Some(("http.t_end", 800)));
        server.finish(0).await;
    });
}

#[tokio::test]
async fn si_4_17_refused_connects_retry_without_wire_requests() {
    // A closed port can take longer than the scaled connect timeout on Windows.
    // Reject at accept instead, exercising a real socket close during TLS
    // without depending on the OS's TCP refusal retry schedule.
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let address = listener.local_addr().unwrap();
    let reject = tokio::spawn(async move {
        for _ in 0..3 {
            let (socket, _) = tokio::time::timeout(Duration::from_secs(3), listener.accept())
                .await
                .expect("rejected connection watchdog")
                .unwrap();
            drop(socket);
        }
    });
    let mut fixture = Fixture::new(address);
    let transport = Transport::server(address, &timing()).unwrap();
    let attempts = transport.connection_attempts();
    fixture.dispatcher = fixture.dispatcher.with_test_transport(transport);
    class_traced(
        &fixture.get().await,
        ("network", "transport"),
        &fixture.dispatcher,
        None,
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    assert_eq!(fixture.dispatcher.wire_requests(), 0);
    fixture.expiry(Some(("http.t_end", 800)));
    tokio::time::timeout(Duration::from_secs(3), reject)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn si_3_07_body_challenge_outcome_is_written_under_lock() {
    let server = Server::start(vec![Reply::new(200).body(b"challenge".to_vec())]).await;
    let mut fixture = Fixture::new(server.address);
    let base = fixture.directory.0.clone();
    let snapshot: Arc<Mutex<Option<Vec<u8>>>> = Arc::default();
    let capture = snapshot.clone();
    fixture.dispatcher.permits.timing.test.barrier = Some(Arc::new(move |point| {
        if point == "http.after_outcome_write" {
            *capture.lock().unwrap() =
                Some(fs::read(base.join("http").join("cses.fi.next")).unwrap());
        }
    }));
    class(
        &fixture.get().await,
        ("challenge", ""),
        &fixture.dispatcher,
        &server,
    );
    fixture.expiry(Some(("http.t_end", 6000)));
    assert_eq!(
        snapshot.lock().unwrap().as_ref().unwrap(),
        &fs::read(fixture.directory.0.join("http").join("cses.fi.next")).unwrap()
    );
    server.finish(1).await;
}

#[tokio::test]
async fn si_3_09_later_shorter_cooldown_extends_the_previous_state() {
    let server = Server::start(vec![
        Reply::new(429).header("Retry-After", "120"),
        Reply::new(503).header("Retry-After", "5"),
        Reply::new(200),
    ])
    .await;
    let mut fixture = Fixture::new(server.address);
    class(
        &fixture.get().await,
        ("rate_limited", ""),
        &fixture.dispatcher,
        &server,
    );
    let first = fixture.expiry(Some(("http.t_headers", 12_000)));
    tokio::time::sleep(Duration::from_millis(first.saturating_sub(server::now()))).await;
    let base = fixture.directory.0.clone();
    let writes: Arc<Mutex<Vec<toml_edit::DocumentMut>>> = Arc::default();
    let capture = writes.clone();
    fixture.dispatcher.permits.timing.test.barrier = Some(Arc::new(move |point| {
        if point == "http.after_outcome_write" {
            capture.lock().unwrap().push(
                fs::read_to_string(base.join("http").join("cses.fi.next"))
                    .unwrap()
                    .parse()
                    .unwrap(),
            );
        }
    }));
    fixture.get().await.unwrap();
    {
        let samples = fixture.samples.lock().unwrap();
        let writes = writes.lock().unwrap();
        assert_eq!(
            number(&writes[0], "next_allowed_at_ms"),
            first
                .max(samples[1]["http.t_headers"] + 500)
                .max(samples[1]["http.t_wo"] + 100)
        );
        assert!(
            number(&writes[1], "next_allowed_at_ms") >= number(&writes[0], "next_allowed_at_ms")
        );
    }
    server.finish(3).await;
}

#[tokio::test]
async fn si_3_10_failed_header_write_warns_blocks_and_recovers() {
    use std::sync::atomic::AtomicUsize;
    let server = Server::start(vec![Reply::new(429).header("Retry-After", "3600"); 2]).await;
    let mut fixture = Fixture::new(server.address);
    let failed = Arc::new(AtomicBool::new(false));
    let attempts = Arc::new(AtomicUsize::new(0));
    let snapshot: Arc<Mutex<Option<Vec<u8>>>> = Arc::default();
    let (flag, count, capture, base) = (
        failed.clone(),
        attempts.clone(),
        snapshot.clone(),
        fixture.directory.0.clone(),
    );
    fixture.dispatcher.permits.timing.test.fail_writes = Some(failed);
    fixture.dispatcher.permits.timing.test.barrier = Some(Arc::new(move |point| {
        if point == "http.after_reserve" {
            *capture.lock().unwrap() =
                Some(fs::read(base.join("http").join("cses.fi.next")).unwrap());
        }
        if point == "http.after_headers" {
            flag.store(true, Ordering::SeqCst);
        }
        if point == "http.write_try" && flag.load(Ordering::SeqCst) {
            count.fetch_add(1, Ordering::SeqCst);
        }
    }));
    class(
        &fixture.get().await,
        ("rate_limited", ""),
        &fixture.dispatcher,
        &server,
    );
    let samples = fixture.samples.lock().unwrap().clone();
    let headers = samples[0]["http.t_headers"];
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    assert_eq!(
        fixture.dispatcher.permits.take_warnings(),
        vec![crate::http::Warning::CooldownNotPersisted {
            host: "cses.fi",
            retry_at_ms: headers + 360_000
        }]
    );
    class(
        &fixture.get().await,
        ("network", "permit"),
        &fixture.dispatcher,
        &server,
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    let path = fixture.directory.0.join("http").join("cses.fi.next");
    assert_eq!(
        &fs::read(path).unwrap(),
        snapshot.lock().unwrap().as_ref().unwrap()
    );
    let since = samples[0]["http.t_start"];
    let mut b = processes::Worker::start(
        &fixture.directory,
        server.address,
        "b",
        Host::Cses,
        1,
        "normal",
        10,
    );
    let result = b.wait().await;
    assert_eq!(
        result["results"][0]["retry_at"].as_u64(),
        Some(since + 9000)
    );
    assert_eq!(result["wire"], 0);
    tokio::time::sleep(Duration::from_millis(
        (since + 9000).saturating_sub(server::now()),
    ))
    .await;
    let mut c = processes::Worker::start(
        &fixture.directory,
        server.address,
        "c",
        Host::Cses,
        1,
        "normal",
        10,
    );
    let result = c.wait().await;
    assert_eq!(result["results"][0]["class"], "rate_limited");
    assert_eq!(result["wire"], 1);
    let next = result["times"]["http.t_headers"].as_u64().unwrap() + 360_000;
    assert_eq!(
        number(&fixture.directory.state(Host::Cses), "next_allowed_at_ms"),
        next
    );
    let mut d = processes::Worker::start(
        &fixture.directory,
        server.address,
        "d",
        Host::Cses,
        1,
        "normal",
        10,
    );
    let result = d.wait().await;
    assert_eq!(result["wire"], 0);
    assert_eq!(result["results"][0]["retry_at"].as_u64(), Some(next));
    server.finish(2).await;
}

#[tokio::test]
async fn si_3_15_each_filesystem_refusal_and_native_filesystem() {
    use crate::http::permit::TestFilesystem;
    let mut kinds: Vec<_> = [
        0x6969, 0x517b, 0xff534d42, 0xfe534d42, 0x5346414f, 0x00c36400, 0x01021997,
    ]
    .into_iter()
    .map(TestFilesystem::Linux)
    .collect();
    kinds.extend(["nfs", "smbfs", "afpfs", "webdav"].map(TestFilesystem::MacOs));
    kinds.extend([
        TestFilesystem::Windows {
            remote: true,
            unc: false,
        },
        TestFilesystem::Windows {
            remote: false,
            unc: true,
        },
    ]);
    for kind in kinds {
        let server = Server::start(vec![]).await;
        let mut fixture = Fixture::new(server.address);
        fixture.dispatcher.permits.timing.test.filesystem = Some(kind);
        class(
            &fixture.get().await,
            ("network", "permit_fs"),
            &fixture.dispatcher,
            &server,
        );
        assert_eq!(fixture.dispatcher.wire_requests(), 0);
        assert_eq!(server.trace.lock().unwrap().connections, 0);
        server.finish(0).await;
    }
    let server = Server::start(vec![Reply::new(200)]).await;
    let mut fixture = Fixture::new(server.address);
    fixture.get().await.unwrap();
    server.finish(1).await;
}

#[tokio::test]
async fn si_3_20_permit_directory_selection_and_invalid_environment() {
    use crate::http::permit::cache_base_with;
    for mode in [
        "override",
        "configured",
        "both",
        "default",
        "xdg",
        "xdg-empty",
        "xdg-relative",
    ] {
        let server = Server::start(vec![Reply::new(200)]).await;
        let mut fixture = Fixture::new(server.address);
        let root = &fixture.directory.0;
        let configured = root.join("user");
        let override_path = root.join("override");
        let xdg = root.join("xdg");
        let home = root.join("home");
        let local = root.join("local");
        let base = cache_base_with(
            matches!(mode, "configured" | "both").then_some(configured.as_path()),
            |key| match key {
                "CPF_CACHE_DIR" if matches!(mode, "override" | "both") => {
                    Some(override_path.as_os_str().to_owned())
                }
                "XDG_CACHE_HOME" if mode == "xdg" => Some(xdg.as_os_str().to_owned()),
                "XDG_CACHE_HOME" if mode == "xdg-empty" => Some("".into()),
                "XDG_CACHE_HOME" if mode == "xdg-relative" => Some("relative".into()),
                "HOME" => Some(home.as_os_str().to_owned()),
                "LOCALAPPDATA" => Some(local.as_os_str().to_owned()),
                _ => None,
            },
        )
        .unwrap();
        let expected = match mode {
            "override" | "both" => override_path,
            "configured" => configured,
            _ => {
                #[cfg(target_os = "linux")]
                {
                    if mode == "xdg" {
                        xdg.join("cpforge")
                    } else {
                        home.join(".cache").join("cpforge")
                    }
                }
                #[cfg(target_os = "macos")]
                {
                    home.join("Library").join("Caches").join("cpforge")
                }
                #[cfg(windows)]
                {
                    local.join("cpforge")
                }
            }
        };
        assert_eq!(base, expected);
        fixture.dispatcher.permits = PermitStore::new(base, timing());
        fixture.get().await.unwrap();
        assert!(expected.join("http").join("cses.fi.lock").is_file());
        assert!(expected.join("http").join("cses.fi.next").is_file());
        server.finish(1).await;
    }
    for bad in [None, Some(""), Some("relative")] {
        let server = Server::start(vec![]).await;
        let directory = Directory::new();
        let result = cache_base_with(None, |key| {
            if key == "CPF_CACHE_DIR" {
                bad.map(Into::into)
            } else {
                None
            }
        });
        assert_eq!(result.unwrap_err(), Failure::network("permit"));
        assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 0);
        assert_eq!(server.trace.lock().unwrap().connections, 0);
        server.finish(0).await;
    }
}

#[tokio::test]
async fn actual_refused_connects_retry_three_times() {
    // Use the full 10 s connect / 30 s attempt deadlines: Windows can take
    // longer than the usual fixture's scaled 1 s to report a refusal.
    let mut unscaled = timing();
    unscaled.test.divisor = 1;
    let mut fixture = Fixture::with_timing(refused_address(), unscaled);
    let result = fixture.get().await;
    class_traced(&result, ("network", "transport"), &fixture.dispatcher, None);
    let failure = result.unwrap_err();
    assert_eq!(failure.http_status, None);
    assert_eq!(failure.retry_at_ms, None);
    assert_eq!(fixture.dispatcher.counts.connection_attempts, 3);
    assert_eq!(fixture.dispatcher.counts.retries, 2);
    assert_eq!(fixture.dispatcher.wire_requests(), 0);
    fixture.expiry(Some(("http.t_end", 8000)));
    let samples = fixture.samples.lock().unwrap();
    assert_eq!(samples.len(), 3);
    assert!(samples[1]["http.t_send"] >= samples[0]["http.t_end"] + 2000);
    assert!(samples[2]["http.t_send"] >= samples[1]["http.t_end"] + 4000);
    let diagnostics = fixture
        .dispatcher
        .permits
        .timing
        .test
        .diagnostics
        .0
        .lock()
        .unwrap();
    assert_eq!(diagnostics.len(), 3);
    for attempt in diagnostics.iter() {
        assert_eq!(attempt.outcome, Some(("network", "transport")));
        assert_eq!(attempt.body_received, 0);
        assert!(
            attempt
                .error_sources
                .iter()
                .any(|source| source.contains("ConnectionRefused")),
            "{attempt:?}"
        );
    }
}
