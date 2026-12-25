//! laptrinhonline.club shares the DMOJ transport rules: one apex GET, no `www`.
use super::*;

const PATH: &str = "/problem/sum1";

#[test]
fn www_input_makes_one_apex_tls_get_and_the_page_is_cached() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("laptrinhonline", "ordinary");
        let server = Server::start(vec![Reply::new(200).path(PATH).body(exchange.body)]).await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let Ok(Resolved::Problem(reference)) =
            sites::resolve("https://www.laptrinhonline.club/problem/sum1/?x=1#y")
        else {
            panic!("www input must resolve to a problem");
        };
        assert_eq!(reference.url, "https://laptrinhonline.club/problem/sum1");
        assert_eq!(
            doc["input"].as_str(),
            Some("https://laptrinhonline.club/problem/sum1")
        );
        let cancel = CancelToken::new();
        let got = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(
            got.parsed.samples,
            vec![[b"1 2\n".to_vec(), b"3\n".to_vec()]]
        );
        assert_eq!(got.provenance.url, reference.url);
        assert_eq!(got.parsed.url, reference.url);
        let wire = server.finish(1).await;
        assert!(wire[0].text.starts_with("GET /problem/sum1 HTTP/1.1\r\n"));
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
        for (target, class) in [
            ("/accounts/login/?next=/problem/sum1", "auth_required"),
            ("/problem/sum2", "unrecognized"),
        ] {
            let root = Directory::new();
            let (doc, _) = fixture("laptrinhonline", "ordinary");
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
    });
}

#[test]
fn contests_and_other_paths_are_refused_without_a_request() {
    for (url, reason) in [
        (
            "https://laptrinhonline.club/contest/olp1",
            "contest_no_parser",
        ),
        (
            "https://www.laptrinhonline.club/contest/olp1/ranking/",
            "contest_no_parser",
        ),
        ("https://laptrinhonline.club/problem/sum1/submit", "url"),
        ("https://laptrinhonline.club/problem/sum1/pdf", "url"),
        ("https://laptrinhonline.club/problems/", "url"),
        ("https://laptrinhonline.club/problem/Sum1", "url"),
    ] {
        let error = sites::resolve(url).unwrap_err();
        assert_eq!(
            (error.class, error.reason),
            ("unsupported", reason),
            "{url}"
        );
    }
}
