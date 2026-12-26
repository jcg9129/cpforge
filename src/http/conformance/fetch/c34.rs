//! C34 endpoints use the shared verified TLS, cache, limits and request budget.
use super::*;

#[test]
fn each_endpoint_uses_one_tls_get_and_an_independent_cached_response() {
    run_test(move || async move {
        for site in ["tioj", "codechef", "zerojudge"] {
            let root = Directory::new();
            let (doc, exchange) = fixture(site, "ordinary");
            let url = reqwest::Url::parse(&exchange.url).unwrap();
            let target = match url.query() {
                Some(query) => format!("{}?{query}", url.path()),
                None => url.path().to_owned(),
            };
            let server =
                Server::start(vec![Reply::new(200).path(&target).body(exchange.body)]).await;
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
                vec![[b"30 70\n".to_vec(), b"100\n".to_vec()]]
            );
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
        }
    });
}

#[test]
fn json_body_caps_are_marker_failures_without_publication() {
    run_test(move || async move {
        for site in ["codechef", "zerojudge", "informatics"] {
            let root = Directory::new();
            let (doc, mut exchange) = fixture(site, "ordinary");
            exchange.body = vec![b' '; 8 * 1024 * 1024 + 1];
            let replay = Replay::new(vec![exchange]);
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
            let lock = WorkspaceLock::new(&root.0).unwrap();
            let out = fetch::problem(
                &lock,
                &mut http,
                &reference(&doc),
                Language::English,
                TIME,
                &CancelToken::new(),
            )
            .await;
            let error = out.failure.unwrap();
            assert_eq!((error.class, error.reason), ("unrecognized", "markers"));
            assert_eq!(out.storage.outcome, "failed");
            assert!(!path(&root, "problems").exists());
            replay.assert_finished(1);
        }
    });
}

#[test]
fn login_and_other_problem_redirects_never_reach_the_target() {
    run_test(move || async move {
        for (site, login, other) in [
            ("tioj", "/users/sign_in", "/problems/1002"),
            ("codechef", "/login", "/problems/OTHER"),
            ("zerojudge", "/Login", "/ShowProblem.api?problemid=b322"),
        ] {
            for (target, class) in [(login, "auth_required"), (other, "unrecognized")] {
                let root = Directory::new();
                let (doc, _) = fixture(site, "ordinary");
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
        }
    });
}

#[test]
fn same_identity_redirects_follow_the_shared_hop_policy() {
    run_test(move || async move {
        for (site, target) in [
            ("tioj", "/problems/1001/?ignored=1"),
            (
                "codechef",
                "/api/contests/PRACTICE/problems/SUMSTAR/?ignored=1",
            ),
            ("zerojudge", "/ShowProblem.api?extra=1&problemid=B321"),
        ] {
            let root = Directory::new();
            let (doc, exchange) = fixture(site, "ordinary");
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
