//! Verified TLS, redirect refusal, cache provenance and the shared request budget.
use super::*;
use crate::http::permit::Host;

const URL: &str = "https://www.hackerearth.com/problem/algorithm/synthetic-sum/";
const PRACTICE: &str = "https://www.hackerearth.com/practice/new/category/topic/practice-problems/algorithm/synthetic-sum/";

#[test]
fn legacy_get_follows_practice_redirect_and_caches_final_provenance() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("hackerearth", "input-short-colon-inside");
        let server = Server::start(vec![
            Reply::new(307)
                .path("/problem/algorithm/synthetic-sum/")
                .header("Location", PRACTICE),
            Reply::new(200)
                .path("/practice/new/category/topic/practice-problems/algorithm/synthetic-sum/")
                .body(exchange.body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        http.dispatcher.counts.wire_requests = 198;
        http.dispatcher.counts.connection_attempts = 198;
        let reference = reference(&doc);
        let cancel = CancelToken::new();
        let got = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(
            got.parsed.samples,
            vec![[b"7 11\n".to_vec(), b"18\n".to_vec()]]
        );
        assert_eq!(got.parsed.time_ms, Some(1500));
        assert_eq!(got.parsed.memory_bytes, Some(256 << 20));
        assert_eq!(got.parsed.kind.as_deref(), Some("batch"));
        assert_eq!(got.parsed.io, Some(crate::report::FileIo::default()));
        assert_eq!(got.parsed.url, URL);
        assert_eq!(got.provenance.url, URL);
        assert_eq!(got.provenance.final_url, PRACTICE);
        let error = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!((error.class, error.reason), ("network", "budget"));
        http.offline = true;
        let cached = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert!(cached.provenance.from_cache);
        assert_eq!(cached.provenance.final_url, PRACTICE);
        assert_eq!(cached.parsed.samples, got.parsed.samples);
        fs::remove_file(http.entry_path(URL)).unwrap();
        assert_eq!(
            sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap_err()
                .class,
            "offline_miss"
        );
        assert_eq!(http.dispatcher.wire_requests(), 200);
        server.finish(2).await;
    });
}

#[test]
fn redirects_and_404_stop_after_the_legacy_request() {
    run_test(move || async move {
        for (status, target, expected) in [
            (301, "/practice/", ("not_found", "")),
            (302, "/practice/", ("not_found", "")),
            (307, "/practice/", ("not_found", "")),
            (308, "/practice/", ("not_found", "")),
            (307, "/accounts/login/", ("auth_required", "")),
            (307, "/practice/?login=1", ("auth_required", "")),
            (307, "/practice/?%6cogin=1", ("auth_required", "")),
            (
                307,
                "/practice/any/topic/practice-problems/algorithm/other/",
                ("unrecognized", "redirect"),
            ),
            (
                307,
                "/practice/any/topic/practice-problems/approximate/synthetic-sum/",
                ("unrecognized", "redirect"),
            ),
            (404, "", ("not_found", "")),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("hackerearth", "input-short-colon-inside");
            let reply = Reply::new(status).path("/problem/algorithm/synthetic-sum/");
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
        assert_eq!(Host::HackerEarth.name(), "www.hackerearth.com");
        assert_eq!(Host::HackerEarth.spacing_ms(), 2000);
    });
}

#[test]
fn challenge_problems_refuse_before_http_and_saved_page_access() {
    run_test(move || async move {
        let root = Directory::new();
        let server = Server::start(vec![]).await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let Resolved::Problem(reference) = sites::resolve(
            "https://hackerearth.com/challenges/competitive/c/algorithm/synthetic-sum/",
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(
            sites::supports_from_html(&reference).unwrap_err().reason,
            "no_parser"
        );
        let error = sites::fetch_problem(
            &mut http,
            &reference,
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap_err();
        assert_eq!((error.class, error.reason), ("unsupported", "no_parser"));
        assert_eq!(http.dispatcher.wire_requests(), 0);
        server.finish(0).await;
    });
}
