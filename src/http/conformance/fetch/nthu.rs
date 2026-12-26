//! NTHU shares TLS, cache, redirect policy and invocation budgets.
use super::*;

#[test]
fn canonical_problem_get_tls_cache_and_budget() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("nthu", "ordinary");
        let server = Server::start(vec![
            Reply::new(200).path("/problem/1001/").body(exchange.body),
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
            got.parsed.samples[0],
            [b"30 70\n".to_vec(), b"100\n".to_vec()]
        );
        assert_eq!(
            got.provenance.url,
            "https://acm.cs.nthu.edu.tw/problem/1001/"
        );
        assert_eq!(got.parsed.io, Some(crate::report::FileIo::default()));
        assert!(got.parsed.checker.is_none());
        assert!(got.parsed.attachment.is_none());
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
        fs::remove_file(http.entry_path(&reference.url)).unwrap();
        let miss = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!(miss.class, "offline_miss");
        assert_eq!(http.dispatcher.wire_requests(), 200);
        server.finish(1).await;
    });
}

#[test]
fn login_and_other_problem_redirects_stop_before_the_target() {
    run_test(move || async move {
        for (target, class, reason) in [
            ("/users/login/?next=1", "auth_required", ""),
            ("/problem/1002/", "unrecognized", "redirect"),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("nthu", "ordinary");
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
            assert_eq!((error.class, error.reason), (class, reason));
            assert_eq!(http.dispatcher.wire_requests(), 1);
            server.finish(1).await;
        }
    });
}
