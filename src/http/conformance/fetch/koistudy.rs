//! KOI Study canonical TLS GET, redirects, cache/offline and shared request budgets.
use super::*;

const URL: &str = "https://koistudy.net/prob_page?NO=1";

#[test]
fn http_input_uses_the_last_budget_slot_for_one_tls_get_and_is_available_offline() {
    run_test(move || async move {
        let root = Directory::new();
        let (_, exchange) = fixture("koistudy", "ordinary");
        let server = Server::start(vec![
            Reply::new(200).path("/prob_page?NO=1").body(exchange.body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let Resolved::Problem(reference) =
            sites::resolve("http://www.koistudy.net/prob_page?ignored=1&NO=1#sample").unwrap()
        else {
            panic!("problem");
        };
        assert_eq!(reference.url, URL);
        http.dispatcher.counts.wire_requests = crate::http::permit::REQUESTS - 1;
        let got = sites::fetch_problem(
            &mut http,
            &reference,
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(
            got.parsed.samples,
            vec![[b"2 5\n".to_vec(), b"7\n".to_vec()]]
        );
        assert_eq!(got.parsed.io, Some(crate::report::FileIo::default()));
        assert_eq!(
            http.dispatcher.wire_requests(),
            crate::http::permit::REQUESTS
        );
        assert_eq!(got.provenance.final_url, URL);
        let wire = server.finish(1).await;
        assert!(wire[0].text.starts_with("GET /prob_page?NO=1 HTTP/1.1\r\n"));
        assert!(
            wire[0]
                .text
                .to_ascii_lowercase()
                .contains("host: koistudy.net\r\n")
        );
        let replay = Replay::new(vec![]);
        let dispatcher = Dispatcher::new(PermitStore::new(root.0.clone(), timing()))
            .with_test_transport(Transport::replay(replay.clone()).unwrap());
        let mut offline = CachedDispatcher::new(root.0.clone(), dispatcher, true);
        let cached = sites::fetch_problem(
            &mut offline,
            &reference,
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert!(cached.provenance.from_cache);
        assert_eq!(cached.parsed.samples, got.parsed.samples);
        assert_eq!(cached.parsed.io, got.parsed.io);
        let Resolved::Problem(other) =
            sites::resolve("https://koistudy.net/prob_page?NO=2").unwrap()
        else {
            panic!("problem");
        };
        assert_ne!(offline.entry_path(URL), offline.entry_path(&other.url));
        let error =
            sites::fetch_problem(&mut offline, &other, Language::English, &CancelToken::new())
                .await
                .unwrap_err();
        assert_eq!((error.class, error.reason), ("offline_miss", ""));
        replay.assert_finished(0);
    });
}

#[test]
fn login_and_other_problem_redirects_stop_after_one_exchange() {
    run_test(move || async move {
        for (target, expected) in [
            (
                "/index.php?mid=prob_page&act=dispMemberLoginForm",
                ("auth_required", ""),
            ),
            ("/prob_page?NO=2", ("unrecognized", "redirect")),
            ("/prob_page?NO=1&NO=1", ("unrecognized", "redirect")),
            (
                "https://other.invalid/prob_page?NO=1",
                ("network", "redirect_offsite"),
            ),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("koistudy", "ordinary");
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
            assert_eq!((error.class, error.reason), expected);
            assert_eq!(http.dispatcher.wire_requests(), 1);
            assert!(!http.entry_path(URL).exists());
            server.finish(1).await;
        }
    });
}

#[test]
fn invocation_budget_and_missing_offline_cache_send_nothing() {
    run_test(move || async move {
        for offline in [false, true] {
            let root = Directory::new();
            let (doc, _) = fixture("koistudy", "ordinary");
            let replay = Replay::new(vec![]);
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
            http.offline = offline;
            if !offline {
                http.dispatcher.counts.wire_requests = crate::http::permit::REQUESTS;
            }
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
                if offline {
                    ("offline_miss", "")
                } else {
                    ("network", "budget")
                }
            );
            assert!(!http.entry_path(URL).exists());
            replay.assert_finished(0);
        }
    });
}

#[test]
fn access_failures_and_challenges_are_never_cached() {
    run_test(move || async move {
        for (name, status, expected) in [
            ("auth-403", 403, ("auth_required", "")),
            ("not-found", 200, ("not_found", "")),
            ("unrecognized", 200, ("unrecognized", "markers")),
            ("challenge", 200, ("challenge", "")),
        ] {
            let root = Directory::new();
            let (doc, exchange) = fixture("koistudy", name);
            let server = Server::start(vec![
                Reply::new(status)
                    .path("/prob_page?NO=1")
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
            assert_eq!((error.class, error.reason), expected);
            assert_eq!(http.dispatcher.wire_requests(), 1);
            assert!(!http.entry_path(URL).exists());
            server.finish(1).await;
        }
    });
}
