//! MatCom uses the shared verified TLS, cache, limits and request budget.
use super::*;

#[test]
fn one_tls_get_budget_and_cached_response() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("matcom", "no-gpp");
        let server = Server::start(vec![
            Reply::new(200)
                .path("/problem/17/synthetic-edge/")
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
            got.parsed.samples,
            vec![[" 7 & λ\n\t8  \n".as_bytes().to_vec(), b"<ok>  \n".to_vec()]]
        );
        assert_eq!(got.parsed.time_ms, Some(2500));
        assert_eq!(got.parsed.memory_bytes, Some(128 << 20));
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
        let (doc, exchange) = fixture("matcom", "http-404");
        let server = Server::start(vec![
            Reply::new(404)
                .path("/problem/17/synthetic-edge/")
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
            ("/login/", "auth_required"),
            ("/accounts/login/?next=/problem/17/", "auth_required"),
            ("/login/?return=1", "auth_required"),
            ("/problem/18/other-edge/", "unrecognized"),
            ("/problem/17/synthetic-edge/submit", "unrecognized"),
            ("/contest/overview/31", "unrecognized"),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("matcom", "no-gpp");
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
        for target in [
            "/problem/17/another-slug/",
            "/problem/17/synthetic-edge/?ignored=1",
        ] {
            let root = Directory::new();
            let (doc, exchange) = fixture("matcom", "no-gpp");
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
fn enumeration_and_selected_members_share_one_budget() {
    run_test(move || async move {
        let root = Directory::new();
        let (_, contest) = fixture("matcom", "contest-order");
        let (_, mut problem) = fixture("matcom", "no-gpp");
        problem.url = "https://matcomgrader.com/problem/90/higher-id/".into();
        let replay = Replay::new(vec![contest, problem]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        http.dispatcher.counts.wire_requests = 198;
        http.dispatcher.counts.connection_attempts = 198;
        let reference = sites::resolve("https://matcomgrader.com/contest/overview/31").unwrap();
        let lock = WorkspaceLock::new(&root.0).unwrap();
        let out = fetch::selection(
            &lock,
            &mut http,
            &reference,
            Language::English,
            TIME,
            &CancelToken::new(),
            &mut fetch::SelectionOptions {
                only: vec!["B".into(), "A".into()],
                problem: fetch::Options::default(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(http.dispatcher.wire_requests(), 200);
        replay.assert_finished(2);
        assert_eq!(out.exit_code(), 9);
        assert_eq!(out.problems[0].storage.outcome, "committed");
        assert_eq!(out.problems[1].failure.as_ref().unwrap().reason, "budget");
        assert_eq!(
            document(&root, "contests/matcom-31/contest.toml")["problem"]
                .as_array_of_tables()
                .unwrap()
                .len(),
            1
        );
        clean(&root);
    });
}
