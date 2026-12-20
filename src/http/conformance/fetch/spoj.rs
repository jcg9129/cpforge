//! SPOJ uses the production TLS client and shared dispatcher policies.
use super::*;

#[test]
fn uppercase_problem_uses_one_tls_get() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("spoj", "ordinary");
        let server = Server::start(vec![
            Reply::new(200)
                .path("/problems/TEST/")
                .header("Content-Type", "text/html; charset=utf-8")
                .body(exchange.body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let got = sites::fetch_problem(
            &mut http,
            &reference(&doc),
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(
            got.parsed.samples[0],
            [b"17 25\n".to_vec(), b"42\n".to_vec()]
        );
        assert_eq!(got.parsed.time_ms, Some(1000));
        assert_eq!(got.parsed.memory_bytes, Some(1536 << 20));
        assert_eq!(http.dispatcher.wire_requests(), 1);
        server.finish(1).await;
    });
}

#[test]
fn login_and_forbidden_redirect_targets_are_never_requested() {
    run_test(move || async move {
        for (target, class) in [
            ("/login", "auth_required"),
            ("/status", "unrecognized"),
            ("/submit/TEST/", "unrecognized"),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("spoj", "ordinary");
            let server = Server::start(vec![
                Reply::new(302)
                    .path("/problems/TEST/")
                    .header("Location", target),
            ])
            .await;
            let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
            let reference = reference(&doc);
            let error = sites::fetch_problem(
                &mut http,
                &reference,
                Language::English,
                &CancelToken::new(),
            )
            .await
            .unwrap_err();
            assert_eq!(error.class, class);
            assert_eq!(http.dispatcher.wire_requests(), 1);
            assert!(!http.entry_path(&reference.url).exists());
            server.finish(1).await;
        }
    });
}
