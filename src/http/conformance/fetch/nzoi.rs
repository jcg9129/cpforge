//! NZOI Training uses the shared verified TLS, cache, limits and request budget.
use super::*;

#[test]
fn one_tls_get_budget_and_cached_response() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("nzoi", "ordinary");
        let server = Server::start(vec![
            Reply::new(200).path("/problems/1040").body(exchange.body),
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
            got.parsed.samples,
            vec![
                [b"3 4\n".to_vec(), b"7\n".to_vec()],
                [b"10 20\n".to_vec(), b"30\n".to_vec()],
            ]
        );
        assert_eq!(got.parsed.time_ms, Some(1000));
        assert_eq!(got.parsed.memory_bytes, Some(256 << 20));
        assert_eq!(got.parsed.kind.as_deref(), Some("batch"));
        assert!(got.parsed.checker.is_none());
        assert!(got.parsed.attachment.is_none());
        assert_eq!(got.provenance.url, exchange.url);
        assert_eq!(got.parsed.url, reference.url);
        let exhausted = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!((exhausted.class, exhausted.reason), ("network", "budget"));
        http.offline = true;
        let cached = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(cached.parsed.samples, got.parsed.samples);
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
fn http_404_is_not_found_after_one_request() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("nzoi", "http-404");
        assert_eq!(exchange.status, 404);
        let server = Server::start(vec![
            Reply::new(404)
                .path("/problems/1040")
                .header("Content-Type", "text/html; charset=utf-8")
                .body(exchange.body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let error = sites::fetch_problem(
            &mut http,
            &reference(&doc),
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert_eq!((error.class, error.reason), ("not_found", ""));
        assert_eq!(http.dispatcher.wire_requests(), 1);
        server.finish(1).await;
    });
}

#[test]
fn login_and_other_page_redirects_never_reach_the_target() {
    run_test(move || async move {
        for (target, class) in [
            ("/accounts/sign_in", "auth_required"),
            ("/accounts/sign_in?return=1", "auth_required"),
            ("/problems/1041", "unrecognized"),
            ("/problems/1040/submit", "unrecognized"),
            ("/contests/176", "unrecognized"),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("nzoi", "ordinary");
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
            assert_eq!(error.class, class, "{target}");
            assert_eq!(http.dispatcher.wire_requests(), 1);
            server.finish(1).await;
        }
    });
}

#[test]
fn same_identity_redirects_follow_the_shared_hop_policy() {
    run_test(move || async move {
        for target in ["/problems/1040/", "/problems/1040/?ignored=1"] {
            let root = Directory::new();
            let (doc, exchange) = fixture("nzoi", "ordinary");
            let server = Server::start(vec![
                Reply::new(302).header("Location", target),
                Reply::new(200).path(target).body(exchange.body),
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
            assert_eq!(got.parsed.identity, reference.identity.to_string());
            assert_eq!(got.provenance.url, exchange.url);
            assert_eq!(http.dispatcher.wire_requests(), 2);
            server.finish(2).await;
        }
    });
}
