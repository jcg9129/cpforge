//! Dotcpp canonical TLS GET, redirects, cache/offline and shared request budgets.
use super::*;

const URL: &str = "https://www.dotcpp.com/oj/problem1000.html";

#[test]
fn http_input_uses_the_last_budget_slot_for_one_tls_get_and_is_available_offline() {
    run_test(move || async move {
        let root = Directory::new();
        let (_, exchange) = fixture("dotcpp", "ordinary");
        let server = Server::start(vec![
            Reply::new(200)
                .path("/oj/problem1000.html")
                .body(exchange.body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let Resolved::Problem(reference) =
            sites::resolve("http://dotcpp.com/oj/problem1000.html?ignored=1#sample").unwrap()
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
            vec![[b"1 2\n3 4\n".to_vec(), b"10\n".to_vec()]]
        );
        assert_eq!(got.parsed.io, Some(crate::report::FileIo::default()));
        assert_eq!(
            http.dispatcher.wire_requests(),
            crate::http::permit::REQUESTS
        );
        assert_eq!(got.provenance.final_url, URL);
        let wire = server.finish(1).await;
        assert!(
            wire[0]
                .text
                .starts_with("GET /oj/problem1000.html HTTP/1.1\r\n")
        );
        assert!(
            wire[0]
                .text
                .to_ascii_lowercase()
                .contains("host: www.dotcpp.com\r\n")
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
            ("/user/login?next=problem", ("auth_required", "")),
            ("/oj/problem1001.html", ("unrecognized", "redirect")),
            ("/oj/problem1000.html?x=1", ("unrecognized", "redirect")),
            (
                "https://other.invalid/oj/problem1000.html",
                ("network", "redirect_offsite"),
            ),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("dotcpp", "ordinary");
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
            let (doc, _) = fixture("dotcpp", "ordinary");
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
fn edge_cookie_is_ignored_on_the_next_problem_request() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("dotcpp", "ordinary");
        let next_body = String::from_utf8(exchange.body.clone())
            .unwrap()
            .replace("1000", "1001")
            .into_bytes();
        let server = Server::start(vec![
            Reply::new(200)
                .path("/oj/problem1000.html")
                .header("Set-Cookie", "acw_tc=synthetic; Secure; HttpOnly")
                .body(exchange.body),
            Reply::new(200).path("/oj/problem1001.html").body(next_body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let first = reference(&doc);
        let Resolved::Problem(next) =
            sites::resolve("https://www.dotcpp.com/oj/problem1001.html").unwrap()
        else {
            panic!("problem");
        };
        for problem in [&first, &next] {
            sites::fetch_problem(&mut http, problem, Language::English, &CancelToken::new())
                .await
                .unwrap();
        }
        for request in server.finish(2).await {
            assert!(!request.text.to_ascii_lowercase().contains("\r\ncookie:"));
        }
    });
}
