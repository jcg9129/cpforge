//! EOJ canonical TLS GET, redirects, cache/offline and shared request budgets.
use super::*;

const URL: &str = "https://acm.ecnu.edu.cn/problem/1/";

#[test]
fn http_input_makes_one_canonical_tls_get_and_is_available_offline() {
    run_test(move || async move {
        let root = Directory::new();
        let (_, exchange) = fixture("ecnu", "ordinary");
        let server = Server::start(vec![
            Reply::new(200).path("/problem/1/").body(exchange.body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let Resolved::Problem(reference) =
            sites::resolve("http://acm.ecnu.edu.cn/problem/1").unwrap()
        else {
            panic!("problem");
        };
        assert_eq!(reference.url, URL);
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
            vec![[b"1 2\n".to_vec(), b"3\n".to_vec()]]
        );
        assert_eq!(got.parsed.io, Some(crate::report::FileIo::default()));
        assert_eq!(got.provenance.final_url, URL);
        let wire = server.finish(1).await;
        assert!(wire[0].text.starts_with("GET /problem/1/ HTTP/1.1\r\n"));
        assert!(
            wire[0]
                .text
                .to_ascii_lowercase()
                .contains("host: acm.ecnu.edu.cn\r\n")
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
        replay.assert_finished(0);
    });
}

#[test]
fn login_and_other_problem_redirects_stop_after_one_exchange() {
    run_test(move || async move {
        for (target, expected) in [
            ("/login/?next=problem", ("auth_required", "")),
            ("/problem/2/", ("unrecognized", "redirect")),
            (
                "https://other.invalid/problem/1/",
                ("network", "redirect_offsite"),
            ),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("ecnu", "ordinary");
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
            let (doc, _) = fixture("ecnu", "ordinary");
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
