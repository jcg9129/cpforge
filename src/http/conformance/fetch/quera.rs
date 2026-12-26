//! Quera uses the shared TLS client, body caps, cache and invocation budget.
use super::*;

#[test]
fn next_data_uses_one_tls_get() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("quera", "ordinary");
        let server = Server::start(vec![
            Reply::new(200)
                .path("/problemset/368743")
                .header("Content-Type", "text/html; charset=utf-8")
                .body(exchange.body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let reference = reference(&doc);
        let got = sites::fetch_problem(
            &mut http,
            &reference,
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(
            got.parsed.samples[0],
            [b"20 31\n".to_vec(), b"51\n".to_vec()]
        );
        assert_eq!(got.parsed.time_ms, Some(1000));
        assert_eq!(got.parsed.memory_bytes, Some(268435456));
        assert_eq!(http.dispatcher.wire_requests(), 1);
        server.finish(1).await;
    });
}

#[test]
fn recognition_and_status_failures_evict_existing_cache() {
    run_test(move || async move {
        for (name, class, reason) in [
            ("pk-mismatch", "unrecognized", "markers"),
            ("http-404-app-router", "not_found", ""),
            ("missing-next-data", "unrecognized", "markers"),
            ("login-redirect", "auth_required", ""),
        ] {
            let root = Directory::new();
            let (doc, success) = fixture("quera", "ordinary");
            let (_, failure) = fixture("quera", name);
            let replay = Replay::new(vec![success, failure]);
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
            let reference = reference(&doc);
            let cancel = CancelToken::new();
            sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap();
            assert!(http.entry_path(&reference.url).exists());
            let error = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap_err();
            assert_eq!((error.class, error.reason), (class, reason));
            assert!(!http.entry_path(&reference.url).exists());
            http.offline = true;
            assert_eq!(
                sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                    .await
                    .unwrap_err()
                    .class,
                "offline_miss"
            );
            replay.assert_finished(2);
        }
    });
}

#[test]
fn shared_caps_and_budget_refuse_without_publication() {
    run_test(move || async move {
        use std::io::Write;
        for (gzip, reason) in [(false, "too_large_wire"), (true, "too_large_decoded")] {
            let root = Directory::new();
            let (doc, mut exchange) = fixture("quera", "ordinary");
            // Padding is inside the context's JSON string and crosses the
            // shared body cap before HTML or JSON parsing can start.
            let source = String::from_utf8(exchange.body).unwrap();
            let body = source.replace(
                "Synthetic   Balance",
                &"x".repeat(crate::http::body::DECODED_CAP),
            );
            exchange.body = if gzip {
                let mut encoder =
                    flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                encoder.write_all(body.as_bytes()).unwrap();
                exchange.headers.insert(
                    reqwest::header::CONTENT_ENCODING,
                    HeaderValue::from_static("gzip"),
                );
                encoder.finish().unwrap()
            } else {
                body.into_bytes()
            };
            let replay = Replay::new(vec![exchange]);
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
            let reference = reference(&doc);
            let error = sites::fetch_problem(
                &mut http,
                &reference,
                Language::English,
                &CancelToken::new(),
            )
            .await
            .unwrap_err();
            assert_eq!((error.class, error.reason), ("network", reason));
            assert!(!http.entry_path(&reference.url).exists());
            replay.assert_finished(1);
        }
        let root = Directory::new();
        let (doc, exchange) = fixture("quera", "ordinary");
        let replay = Replay::new(vec![exchange]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        let reference = reference(&doc);
        let cancel = CancelToken::new();
        http.dispatcher.counts.wire_requests = 199;
        http.dispatcher.counts.connection_attempts = 199;
        sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        let error = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!((error.class, error.reason), ("network", "budget"));
        http.offline = true;
        assert!(
            sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap()
                .provenance
                .from_cache
        );
        replay.assert_finished(1);
    });
}

#[test]
fn empty_offline_cache_sends_nothing() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, _) = fixture("quera", "ordinary");
        let replay = Replay::new(vec![]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        http.offline = true;
        let error = sites::fetch_problem(
            &mut http,
            &reference(&doc),
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.class, "offline_miss");
        assert_eq!(http.dispatcher.wire_requests(), 0);
        replay.assert_finished(0);
    });
}

#[test]
fn zip_only_kind_refuses_before_new_cache_publication() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("quera", "zip-only");
        let replay = Replay::new(vec![exchange]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        let reference = reference(&doc);
        let error = sites::fetch_problem(
            &mut http,
            &reference,
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert_eq!((error.class, error.reason), ("unsupported", "kind"));
        assert!(!http.entry_path(&reference.url).exists());
        replay.assert_finished(1);
    });
}
