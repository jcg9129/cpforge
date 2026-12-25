//! NTUCPC shares TLS, cache, redirect policy and invocation budgets with TIOJ.
use super::*;

#[test]
fn canonical_problem_get_tls_cache_and_budget() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("ntucpc", "contest-problem");
        let server = Server::start(vec![
            Reply::new(200).path("/problems/1001").body(exchange.body),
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
            [b"8 13\n".to_vec(), b"21\n".to_vec()]
        );
        assert_eq!(got.provenance.url, "https://oj.ntucpc.org/problems/1001");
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
fn contest_enumeration_and_members_share_the_budget() {
    run_test(move || async move {
        let root = Directory::new();
        let (_, contest) = fixture("ntucpc", "contest");
        let (_, problem) = fixture("ntucpc", "ordinary");
        let replay = Replay::new(vec![contest, problem]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        http.dispatcher.counts.wire_requests = 198;
        http.dispatcher.counts.connection_attempts = 198;
        let reference = sites::resolve("https://oj.ntucpc.org/contests/12").unwrap();
        let lock = WorkspaceLock::new(&root.0).unwrap();
        let out = fetch::selection(
            &lock,
            &mut http,
            &reference,
            Language::English,
            TIME,
            &CancelToken::new(),
            &mut fetch::SelectionOptions {
                only: vec!["A".into(), "B".into()],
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
            document(&root, "contests/ntucpc-12/contest.toml")["problem"]
                .as_array_of_tables()
                .unwrap()
                .len(),
            1
        );
        clean(&root);
    });
}

#[test]
fn login_and_other_problem_redirects_stop_before_the_target() {
    run_test(move || async move {
        for (target, class, reason) in [
            ("/users/sign_in?next=1", "auth_required", ""),
            ("/problems/1002", "unrecognized", "redirect"),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("ntucpc", "ordinary");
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
