//! POJ's isolated HTTP exception uses the same dispatcher/cache as HTTPS sites.
use super::*;
use crate::http::{client::ClientError, dispatcher::ReadRequest, permit::Host};

const URL: &str = "http://poj.org/problem?id=1000";

#[test]
fn plain_http_fetch_and_offline_cache_do_not_need_tls() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("poj", "ordinary");
        let server = Server::start_plain(vec![
            Reply::new(200)
                .path("/problem?id=1000")
                .header("Content-Type", "text/html; charset=utf-8")
                .body(exchange.body),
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
        assert_eq!(
            got.parsed.samples,
            vec![[b"1 2\n".to_vec(), b"3\n".to_vec()]]
        );
        assert_eq!(got.parsed.memory_bytes, Some(10_240_000));
        assert_eq!(got.parsed.kind.as_deref(), Some("batch"));
        let wire = server.finish(1).await;
        assert!(
            wire[0]
                .text
                .starts_with("GET /problem?id=1000 HTTP/1.1\r\n")
        );
        assert!(!wire[0].text.to_ascii_lowercase().contains("authorization:"));
        assert_eq!(http.dispatcher.wire_requests(), 1);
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
        replay.assert_finished(0);
        assert_ne!(
            ReadRequest::get(Host::Poj, URL).cache_key(),
            ReadRequest::get(Host::Poj, &URL.replace("http:", "https:")).cache_key()
        );
    });
}

#[test]
fn wrong_scheme_or_host_is_refused_before_any_connection() {
    run_test(move || async move {
        let root = Directory::new();
        let server = Server::start_plain(vec![]).await;
        let transport = Transport::server(server.address, &timing()).unwrap();
        let attempts = transport.connection_attempts();
        for url in [
            "https://poj.org/problem?id=1000",
            "http://other.host/",
            "http://www.poj.org/",
            "http://poj.org:8080/",
        ] {
            assert!(matches!(
                transport.client_for("http").get(url),
                Err(ClientError::HttpOnly)
            ));
            let raw = reqwest::Request::new(reqwest::Method::GET, url.parse().unwrap());
            assert!(matches!(
                transport.client_for("http").execute(raw).await,
                Err(crate::http::client::ExecuteError::Refused(
                    ClientError::HttpOnly
                ))
            ));
        }
        assert!(matches!(
            transport.client_for("https").get("http://cses.fi/"),
            Err(ClientError::HttpsOnly)
        ));
        let mut dispatcher = Dispatcher::new(PermitStore::new(root.0.clone(), timing()))
            .with_test_transport(transport);
        for (host, url) in [
            (Host::Cses, "http://cses.fi/problemset/task/1"),
            (Host::Poj, "http://other.host/problem?id=1000"),
            (Host::Poj, "https://poj.org/problem?id=1000"),
        ] {
            let error = dispatcher
                .get(
                    host,
                    url,
                    &super::super::Identity,
                    None,
                    &CancelToken::new(),
                )
                .await
                .unwrap_err();
            assert_eq!((error.class, error.reason), ("network", "url"));
        }
        assert_eq!(dispatcher.wire_requests(), 0);
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 0);
        server.finish(0).await;
    });
}

#[test]
fn http_redirect_refusals_do_not_request_the_target() {
    run_test(move || async move {
        for (target, expected) in [
            (
                "http://other.host/problem?id=1000",
                ("network", "redirect_offsite"),
            ),
            (
                "http://poj.org:8080/problem?id=1000",
                ("network", "redirect_offsite"),
            ),
            (
                "http://@poj.org/problem?id=1000",
                ("network", "redirect_userinfo"),
            ),
            ("/login", ("auth_required", "")),
            ("/loginlog", ("auth_required", "")),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("poj", "ordinary");
            let server =
                Server::start_plain(vec![Reply::new(302).header("Location", target)]).await;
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
            server.finish(1).await;
        }
    });
}

#[test]
fn upgraded_final_url_remains_available_offline() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("poj", "ordinary");
        let https = URL.replace("http:", "https:");
        let mut headers = HeaderMap::new();
        headers.insert("location", https.parse().unwrap());
        let replay = Replay::new(vec![
            Exchange {
                method: reqwest::Method::GET,
                request_body: Vec::new(),
                request_language: exchange.request_language.clone(),
                url: URL.into(),
                conditional: false,
                status: 302,
                headers,
                body: vec![],
            },
            Exchange {
                url: https.clone(),
                ..exchange
            },
        ]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        let reference = reference(&doc);
        let got = sites::fetch_problem(
            &mut http,
            &reference,
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(got.provenance.final_url, https);
        replay.assert_finished(2);
        let empty = Replay::new(vec![]);
        let dispatcher = Dispatcher::new(PermitStore::new(root.0.clone(), timing()))
            .with_test_transport(Transport::replay(empty.clone()).unwrap());
        let mut offline = CachedDispatcher::new(root.0.clone(), dispatcher, true);
        let got = sites::fetch_problem(
            &mut offline,
            &reference,
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(got.provenance.final_url, https);
        assert!(got.provenance.from_cache);
        empty.assert_finished(0);
    });
}

#[test]
fn real_http_upgrade_uses_the_https_client_and_blocks_a_downgrade() {
    run_test(move || async move {
        for downgrade in [false, true] {
            let root = Directory::new();
            let (doc, exchange) = fixture("poj", "ordinary");
            let https = URL.replace("http:", "https:");
            let plain = Server::start_plain(vec![Reply::new(302).header("Location", &https)]).await;
            let reply = if downgrade {
                Reply::new(302).header("Location", URL)
            } else {
                Reply::new(200)
                    .header("Content-Type", "text/html; charset=utf-8")
                    .body(exchange.body)
            };
            let secure = Server::start(vec![reply]).await;
            let transport = Transport::server(secure.address, &timing())
                .unwrap()
                .with_plain_server(plain.address)
                .unwrap();
            let mut http = client(&root, transport);
            let result = sites::fetch_problem(
                &mut http,
                &reference(&doc),
                Language::English,
                &CancelToken::new(),
            )
            .await;
            if downgrade {
                let error = result.unwrap_err();
                assert_eq!((error.class, error.reason), ("network", "redirect_offsite"));
            } else {
                assert_eq!(result.unwrap().provenance.final_url, https);
            }
            assert_eq!(http.dispatcher.wire_requests(), 2);
            plain.finish(1).await;
            secure.finish(1).await;
        }
    });
}

#[test]
fn poj_requests_share_the_invocation_budget() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, _) = fixture("poj", "ordinary");
        let replay = Replay::new(vec![]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        http.dispatcher.counts.wire_requests = crate::http::permit::REQUESTS;
        let error = sites::fetch_problem(
            &mut http,
            &reference(&doc),
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert_eq!((error.class, error.reason), ("network", "budget"));
        assert!(!http.entry_path(URL).exists());
        replay.assert_finished(0);
    });
}
