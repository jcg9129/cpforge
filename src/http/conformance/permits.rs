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
    class(&fixture.get().await, ("rate_limited", ""));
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
    class(&fixture.get().await, ("network", "permit"));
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
            class(&fixture.get().await, ("network", "permit"));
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
        class(&result, ("cancelled", ""));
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
            class(&result, ("network", "permit_state"));
            assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
        } else if bytes == "directory" {
            class(&result, ("network", "permit"));
        } else {
            class(&result, ("rate_limited", ""));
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
        class(&result, ("rate_limited", ""));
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
            class(&result, ("rate_limited", ""));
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
    class(&result, ("cancelled", ""));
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
    class(&result, ("network", "budget"));
    class(&fixture.get().await, ("network", "budget"));
    assert!(start.elapsed() < Duration::from_millis(3400));
    let samples = fixture.samples.lock().unwrap().clone();
    let first = samples[0]["http.t_start"];
    assert!(
        samples
            .iter()
            .all(|sample| sample["http.t_send"] < first + 3000)
    );
    let expected = fixture.dispatcher.wire_requests() as usize;
    assert!((1..=7).contains(&expected));
    server.finish_partial(expected).await;
}
#[tokio::test]
async fn h2_refusal_records_connection_without_wire_request() {
    let server = Server::with_alpn(vec![], b"h2").await;
    let mut fixture = Fixture::new(server.address);
    class(&fixture.get().await, ("network", "tls"));
    assert_eq!(fixture.dispatcher.wire_requests(), 0);
    assert_eq!(server.trace.lock().unwrap().connections, 1);
    server.finish(0).await;
}

#[tokio::test]
async fn si_2_24_every_redirect_and_retry_consumes_request_budget() {
    let mut script = vec![Reply::new(200).path("/section")];
    for index in 0..50 {
        let path = format!("/member/{index}");
        let target = format!("{path}/final");
        script.push(Reply::new(302).header("Location", &target).path(&path));
        script.extend(std::iter::repeat_n(Reply::new(502).path(&target), 3));
    }
    script.truncate(200);
    let server = Server::start(script).await;
    let mut fixture = Fixture::new(server.address);
    fixture.at(Host::Cses, "/section").await.unwrap();
    for index in 0..50 {
        let result = fixture.at(Host::Cses, &format!("/member/{index}")).await;
        class(
            &result,
            if index < 49 {
                ("network", "status")
            } else {
                ("network", "budget")
            },
        );
    }
    for index in 50..53 {
        class(
            &fixture.at(Host::Cses, &format!("/member/{index}")).await,
            ("network", "budget"),
        );
    }
    assert_eq!(fixture.dispatcher.wire_requests(), 200);
    server.finish(200).await;
}
