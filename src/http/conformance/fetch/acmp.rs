//! Legacy decoding on the wire and repeated from raw cached responses.
use super::*;

#[test]
fn legacy_tls_response_keeps_raw_hash_cache_and_request_budget() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("acmp", "canonical-bytes");
        let hash = format!("{:x}", Sha256::digest(&exchange.body));
        let server = Server::start(vec![
            Reply::new(200)
                .path("/index.asp?main=task&id_task=42")
                .header("Content-Type", "text/html")
                .body(exchange.body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        http.dispatcher.counts.wire_requests = 199;
        http.dispatcher.counts.connection_attempts = 199;
        let reference = reference(&doc);
        let cancel = CancelToken::new();
        let got = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(
            got.parsed.samples[0][0],
            "  Привет\t& мир\nС\nД\n".as_bytes()
        );
        assert_eq!(got.parsed.samples[0][1], "ответ\n".as_bytes());
        assert_eq!(got.parsed.title.as_deref(), Some("Сумма маршрутов"));
        assert_eq!(got.parsed.time_ms, Some(1500));
        assert_eq!(got.parsed.memory_bytes, Some(32 << 20));
        assert!(got.parsed.checker.is_none());
        assert!(got.parsed.attachment.is_none());
        assert_eq!(got.provenance.body_sha256, hash);
        let error = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!((error.class, error.reason), ("network", "budget"));
        http.offline = true;
        let cached = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(cached.parsed.samples, got.parsed.samples);
        assert_eq!(cached.provenance.body_sha256, hash);
        assert!(cached.provenance.from_cache);
        fs::remove_file(http.entry_path(&exchange.url)).unwrap();
        assert_eq!(
            sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap_err()
                .class,
            "offline_miss"
        );
        assert_eq!(http.dispatcher.wire_requests(), 200);
        server.finish(1).await;
    });
}

#[test]
fn refused_redirect_targets_are_never_requested() {
    run_test(move || async move {
        for (target, class) in [
            ("/login", "auth_required"),
            ("/index.asp?main=task&id_task=43", "unrecognized"),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("acmp", "ordinary");
            let server = Server::start(vec![Reply::new(302).header("Location", target)]).await;
            let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
            let error = sites::fetch_problem(
                &mut http,
                &reference(&doc),
                Language::English,
                &CancelToken::new(),
            )
            .await
            .unwrap_err();
            assert_eq!(error.class, class);
            assert_eq!(http.dispatcher.wire_requests(), 1);
            server.finish(1).await;
        }
    });
}
