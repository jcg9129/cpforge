//! mcpt.ca shares the DMOJ transport rules: one apex GET, no `www`.
use super::*;

const PATH: &str = "/problem/sum1";

#[test]
fn www_input_makes_one_apex_tls_get_and_the_page_is_cached() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("mcpt", "comments");
        let server = Server::start(vec![Reply::new(200).path(PATH).body(exchange.body)]).await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let Ok(Resolved::Problem(reference)) =
            sites::resolve("http://www.mcpt.ca/problem/sum1/?x=1#y")
        else {
            panic!("www input must resolve to a problem");
        };
        assert_eq!(reference.url, "https://mcpt.ca/problem/sum1");
        assert_eq!(doc["input"].as_str(), Some("https://mcpt.ca/problem/sum1"));
        let cancel = CancelToken::new();
        let got = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(
            got.parsed.samples,
            vec![[b"4 9\n".to_vec(), b"13\n".to_vec()]]
        );
        assert_eq!(got.parsed.io, Some(crate::report::FileIo::default()));
        assert_eq!(got.parsed.kind.as_deref(), Some("batch"));
        assert_eq!(got.parsed.time_ms, Some(1000));
        assert_eq!(got.parsed.memory_bytes, Some(256 << 20));
        assert_eq!(got.provenance.url, reference.url);
        assert_eq!(got.parsed.url, reference.url);
        let wire = server.finish(1).await;
        assert!(wire[0].text.starts_with("GET /problem/sum1 HTTP/1.1\r\n"));
        assert!(
            wire[0]
                .text
                .to_ascii_lowercase()
                .contains("host: mcpt.ca\r\n")
        );
        assert_eq!(http.dispatcher.wire_requests(), 1);
        http.offline = true;
        let cached = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert!(cached.provenance.from_cache);
        assert_eq!(cached.parsed.samples, got.parsed.samples);
        assert_eq!(http.dispatcher.wire_requests(), 1);
    });
}

#[test]
fn login_and_other_problem_redirects_never_reach_the_target() {
    run_test(move || async move {
        for (target, expected) in [
            ("/accounts/login/?next=/problem/sum1", ("auth_required", "")),
            ("/problem/sum2", ("unrecognized", "redirect")),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("mcpt", "comments");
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
            server.finish(1).await;
        }
    });
}

#[test]
fn contests_and_other_paths_are_refused_without_a_request() {
    for (url, reason) in [
        ("https://mcpt.ca/contest/olp1", "contest_no_parser"),
        (
            "https://www.mcpt.ca/contest/olp1/ranking/",
            "contest_no_parser",
        ),
        ("https://mcpt.ca/problem/sum1/submit", "url"),
        ("https://mcpt.ca/problem/sum1/pdf", "url"),
        ("https://mcpt.ca/problems/", "url"),
        ("https://mcpt.ca/problem/Sum1", "url"),
    ] {
        let error = sites::resolve(url).unwrap_err();
        assert_eq!(
            (error.class, error.reason),
            ("unsupported", reason),
            "{url}"
        );
    }
}

#[test]
fn invocation_budget_and_missing_offline_cache_send_nothing() {
    run_test(move || async move {
        for offline in [false, true] {
            let root = Directory::new();
            let (doc, _) = fixture("mcpt", "comments");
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
            assert!(!http.entry_path("https://mcpt.ca/problem/sum1").exists());
            replay.assert_finished(0);
        }
    });
}

#[test]
fn http_404_and_cloudflare_markers_use_shared_classification() {
    run_test(move || async move {
        for (status, body, class) in [
            (404, "<h2>No such problem</h2>", "not_found"),
            (200, "<title>Just a moment...</title>", "challenge"),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("mcpt", "comments");
            let server = Server::start(vec![
                Reply::new(status).path(PATH).body(body.as_bytes().to_vec()),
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
            assert_eq!(error.class, class);
            assert_eq!(http.dispatcher.wire_requests(), 1);
            server.finish(1).await;
        }
    });
}
