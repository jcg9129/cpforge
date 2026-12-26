//! HackerRank's single canonical GET, TLS, caching and refusal boundaries.
use super::*;
use crate::http::permit::Host;

const URL: &str = "https://www.hackerrank.com/challenges/synthetic-table/problem";

#[test]
fn practice_get_uses_verified_tls_and_offline_cache() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("hackerrank", "stdin-function");
        let server = Server::start(vec![
            Reply::new(200)
                .path("/challenges/synthetic-table/problem")
                .body(exchange.body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let reference = reference(&doc);
        let cancel = CancelToken::new();
        let got = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(
            got.parsed.samples,
            vec![[b"red blue\n7\n".to_vec(), b"done  \n".to_vec()]]
        );
        assert_eq!(got.parsed.time_ms, None);
        assert_eq!(got.parsed.memory_bytes, None);
        assert_eq!(got.parsed.io, Some(crate::report::FileIo::default()));
        assert!(got.warnings.is_empty());
        assert_eq!(got.provenance.url, URL);
        assert_eq!(got.provenance.final_url, URL);
        http.offline = true;
        let cached = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert!(cached.provenance.from_cache);
        assert_eq!(cached.parsed.samples, got.parsed.samples);
        fs::remove_file(http.entry_path(URL)).unwrap();
        assert_eq!(
            sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap_err()
                .class,
            "offline_miss"
        );
        http.offline = false;
        http.dispatcher.counts.wire_requests = 200;
        assert_eq!(
            sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap_err()
                .reason,
            "budget"
        );
        server.finish(1).await;
        assert_eq!(Host::HackerRank.name(), "www.hackerrank.com");
        assert_eq!(Host::HackerRank.spacing_ms(), 2000);
    });
}

#[test]
fn login_not_found_and_forbidden_endpoint_redirects_stop_after_one_get() {
    run_test(move || async move {
        for (status, target, expected) in [
            (302, "/auth/login", ("auth_required", "")),
            (302, "/login", ("auth_required", "")),
            (302, "/auth/login/next", ("auth_required", "")),
            (302, "/login-like", ("unrecognized", "redirect")),
            (404, "", ("not_found", "")),
            (
                302,
                "/rest/contests/master/challenges/synthetic-table",
                ("unrecognized", "redirect"),
            ),
            (
                302,
                "/challenges/synthetic-table/download_pdf",
                ("unrecognized", "redirect"),
            ),
            (
                302,
                "/challenges/other/problem",
                ("unrecognized", "redirect"),
            ),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("hackerrank", "stdin-function");
            let reply = Reply::new(status).path("/challenges/synthetic-table/problem");
            let reply = if target.is_empty() {
                reply
            } else {
                reply.header("Location", target)
            };
            let server = Server::start(vec![reply]).await;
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
fn contest_challenge_refuses_before_http_or_saved_html() {
    run_test(move || async move {
        let root = Directory::new();
        let server = Server::start(vec![]).await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let Resolved::Problem(reference) = sites::resolve(
            "https://hackerrank.com/contests/week-1/challenges/synthetic-table/problem",
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(
            sites::supports_from_html(&reference).unwrap_err().reason,
            "no_parser"
        );
        for offline in [false, true] {
            http.offline = offline;
            let error = sites::fetch_problem(
                &mut http,
                &reference,
                Language::English,
                &CancelToken::new(),
            )
            .await
            .unwrap_err();
            assert_eq!((error.class, error.reason), ("unsupported", "no_parser"));
        }
        assert_eq!(http.dispatcher.wire_requests(), 0);
        server.finish(0).await;
    });
}
