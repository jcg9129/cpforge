//! HUSC uses the shared verified TLS, cache, limits and request budget.
use super::*;

#[test]
fn one_tls_get_budget_and_cached_response() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("husc", "ordinary");
        let server = Server::start(vec![
            Reply::new(200).path("/problem/sum1").body(exchange.body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        http.dispatcher.counts.wire_requests = 199;
        http.dispatcher.counts.connection_attempts = 199;
        let Ok(Resolved::Problem(reference)) =
            sites::resolve("http://coder.husc.edu.vn/problem/sum1/?q=1#s")
        else {
            panic!("HTTP problem must resolve");
        };
        assert_eq!(reference.url, "https://coder.husc.edu.vn/problem/sum1");
        assert_eq!(doc["input"].as_str(), Some(reference.url.as_str()));
        let cancel = CancelToken::new();
        let got = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(
            got.parsed.samples,
            vec![
                [b"1 2\n".to_vec(), b"3\n".to_vec()],
                [b"4 7\n".to_vec(), b"11\n".to_vec()],
            ]
        );
        assert_eq!(got.parsed.time_ms, Some(3000));
        assert_eq!(got.parsed.memory_bytes, Some(256 << 20));
        assert_eq!(got.parsed.kind.as_deref(), Some("batch"));
        assert_eq!(got.parsed.io, Some(crate::report::FileIo::default()));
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
        let (doc, exchange) = fixture("husc", "http-404");
        assert_eq!(exchange.status, 404);
        let server = Server::start(vec![
            Reply::new(404)
                .path("/problem/sum1")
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
            ("/accounts/login", "auth_required"),
            ("/accounts/login?return=1", "auth_required"),
            ("/problem/sum2", "unrecognized"),
            ("/problem/sum1/submit", "unrecognized"),
            ("/contest/round1", "unrecognized"),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("husc", "ordinary");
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
        for target in ["/problem/sum1/", "/problem/sum1/?ignored=1"] {
            let root = Directory::new();
            let (doc, exchange) = fixture("husc", "ordinary");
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

#[test]
fn pdf_viewer_is_refused_after_one_get_without_requesting_the_pdf() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("husc", "pdf-only-script");
        let server = Server::start(vec![
            Reply::new(200).path("/problem/sum1").body(exchange.body),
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
        assert_eq!(
            (error.class, error.reason),
            ("unsupported", "statement_attachment")
        );
        assert_eq!(http.dispatcher.wire_requests(), 1);
        let wire = server.finish(1).await;
        assert!(wire[0].text.starts_with("GET /problem/sum1 HTTP/1.1\r\n"));
    });
}
