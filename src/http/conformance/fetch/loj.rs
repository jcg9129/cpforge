//! LibreOJ POSTs share scheduling and cache machinery without sharing identities.
use super::*;
use crate::http::{
    dispatcher::{ReadRequest, initial_url},
    permit::Host,
};

#[test]
fn post_body_separates_cache_entries_offline_and_budget() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, one) = fixture("loj", "ordinary");
        let reference = reference(&doc);
        let Resolved::Problem(other) = sites::resolve("https://loj.ac/p/2").unwrap() else {
            panic!("problem")
        };
        let mut two = one.clone();
        two.request_body = String::from_utf8(two.request_body)
            .unwrap()
            .replace("\"displayId\":1", "\"displayId\":2")
            .into_bytes();
        two.body = String::from_utf8(two.body)
            .unwrap()
            .replace("\"displayId\": 1", "\"displayId\": 2")
            .into_bytes();
        let replay = Replay::new(vec![one, two]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        http.dispatcher.counts.wire_requests = 198;
        http.dispatcher.counts.connection_attempts = 198;
        let cancel = CancelToken::new();
        for p in [&reference, &other] {
            let fetched = sites::fetch_problem(&mut http, p, Language::English, &cancel)
                .await
                .unwrap();
            assert_eq!(
                fetched.parsed.samples[0],
                [b"1 2\n".to_vec(), b"3\n".to_vec()]
            );
            assert_eq!(fetched.provenance.status, Some(201));
            assert_eq!(fetched.provenance.final_url, sites::loj::API);
        }
        replay.assert_finished(2);
        let first = http.request_entry_path(&ReadRequest::loj(&reference.identity).unwrap());
        let second = http.request_entry_path(&ReadRequest::loj(&other.identity).unwrap());
        assert_ne!(first, second);
        assert_ne!(first, http.entry_path(sites::loj::API));
        assert!(first.exists() && second.exists());
        let exhausted = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!((exhausted.class, exhausted.reason), ("network", "budget"));
        http.offline = true;
        for p in [&reference, &other] {
            let fetched = sites::fetch_problem(&mut http, p, Language::English, &cancel)
                .await
                .unwrap();
            assert!(fetched.provenance.from_cache);
            assert_eq!(fetched.parsed.identity, p.identity.to_string());
        }
        // Even a valid entry copied to another body's key cannot be reused.
        fs::copy(&first, &second).unwrap();
        let missing = sites::fetch_problem(&mut http, &other, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!(missing.class, "offline_miss");
        fs::remove_file(first).unwrap();
        let missing = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!(missing.class, "offline_miss");
        assert_eq!(http.dispatcher.wire_requests(), 200);
    });
}

#[test]
fn api_errors_apply_eviction_to_the_body_key() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, success) = fixture("loj", "ordinary");
        let reference = reference(&doc);
        let entry = ReadRequest::loj(&reference.identity).unwrap();
        let cancel = CancelToken::new();
        let (_, malformed) = fixture("loj", "malformed");
        let (_, unknown) = fixture("loj", "unknown");
        let replay = Replay::new(vec![success, malformed, unknown]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        let error = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!((error.class, error.reason), ("parser_failure", "metadata"));
        assert!(http.request_entry_path(&entry).exists());
        let error = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!(error.class, "not_found");
        assert!(!http.request_entry_path(&entry).exists());
        replay.assert_finished(3);
    });
}

#[test]
fn api_post_uses_the_shared_tls_client_and_exact_body() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("loj", "ordinary");
        let server = Server::start(vec![
            Reply::new(201)
                .post()
                .path("/api/problem/getProblem")
                .header("Content-Type", "application/json")
                .body(exchange.body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let reference = reference(&doc);
        sites::fetch_problem(
            &mut http,
            &reference,
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(http.dispatcher.wire_requests(), 1);
        let requests = server.finish(1).await;
        assert_eq!(requests[0].body, exchange.request_body);
        assert!(
            requests[0]
                .text
                .to_ascii_lowercase()
                .contains("content-type: application/json\r\n")
        );
        assert!(initial_url(Host::Loj, "https://loj.ac/p/1").is_err());
        assert!(ReadRequest::loj(&crate::names::RemoteIdentity::parse("qoj:1").unwrap()).is_err());
    });
}
