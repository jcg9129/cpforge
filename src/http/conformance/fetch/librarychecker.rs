//! Multi-host logical requests retain the shared cache and invocation budget.
use super::*;

fn ordinary() -> Vec<Exchange> {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sites")
        .join("librarychecker")
        .join("ordinary");
    let doc: DocumentMut = fs::read_to_string(base.join("case.toml"))
        .unwrap()
        .parse()
        .unwrap();
    doc["exchange"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .map(|e| {
            let mut headers = HeaderMap::new();
            for h in e["headers"].as_array().unwrap() {
                let h = h.as_array().unwrap();
                headers.append(
                    HeaderName::from_bytes(h.get(0).unwrap().as_str().unwrap().as_bytes()).unwrap(),
                    HeaderValue::from_str(h.get(1).unwrap().as_str().unwrap()).unwrap(),
                );
            }
            Exchange {
                method: reqwest::Method::GET,
                request_body: Vec::new(),
                request_language: None,
                url: e["url"].as_str().unwrap().into(),
                conditional: false,
                status: e["status"].as_integer().unwrap() as u16,
                headers,
                body: fs::read(base.join(e["body"].as_str().unwrap())).unwrap(),
            }
        })
        .collect()
}
fn task() -> ProblemRef {
    let Resolved::Problem(p) = sites::resolve("https://judge.yosupo.jp/problem/a_plus_b").unwrap()
    else {
        panic!("problem")
    };
    p
}

#[test]
fn requests_budget_and_offline_are_shared_across_both_hosts() {
    run_test(move || async move {
        let root = Directory::new();
        let exchanges = ordinary();
        let missing_url = exchanges[4].url.clone();
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        // Simulate earlier work in this invocation at the shared budget seam.
        http.dispatcher.counts.wire_requests = 193;
        http.dispatcher.counts.connection_attempts = 193;
        let reference = task();
        let cancel = CancelToken::new();
        let fetched = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(fetched.parsed.samples.len(), 2);
        assert_eq!(http.dispatcher.wire_requests(), 200);
        replay.assert_finished(7);
        let exhausted = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!((exhausted.class, exhausted.reason), ("network", "budget"));
        assert_eq!(http.dispatcher.wire_requests(), 200);
        http.offline = true;
        let cached = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(cached.parsed.samples, fetched.parsed.samples);
        assert_eq!(cached.parsed.checker, fetched.parsed.checker);
        fs::remove_file(http.entry_path(&missing_url)).unwrap();
        let missing = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!(missing.class, "offline_miss");
        assert_eq!(http.dispatcher.wire_requests(), 200);
    });
}

#[test]
fn a_budget_failure_halfway_through_examples_cannot_publish_a_problem() {
    run_test(move || async move {
        let root = Directory::new();
        let mut exchanges = ordinary();
        exchanges.truncate(4);
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        http.dispatcher.counts.wire_requests = 196;
        http.dispatcher.counts.connection_attempts = 196;
        let lock = WorkspaceLock::new(&root.0).unwrap();
        let out = fetch::problem(
            &lock,
            &mut http,
            &task(),
            Language::English,
            TIME,
            &CancelToken::new(),
        )
        .await;
        assert_eq!(out.failure.as_ref().unwrap().reason, "budget");
        assert_eq!(out.storage.outcome, "failed");
        replay.assert_finished(4);
        assert!(!path(&root, "problems/librarychecker-a_plus_b").exists());
        clean(&root);
    });
}

#[test]
fn bucket_prefix_and_frontend_host_are_not_wire_targets() {
    use crate::http::{dispatcher::initial_url, permit::Host};
    assert!(initial_url(Host::LibraryCheckerApi, "https://judge.yosupo.jp/problem/a").is_err());
    assert!(
        initial_url(
            Host::LibraryCheckerBucket,
            "https://storage.googleapis.com/another-bucket/a"
        )
        .is_err()
    );
    assert!(
        initial_url(
            Host::LibraryCheckerBucket,
            "https://storage.googleapis.com/v2-prod-library-checker-data-public/a"
        )
        .is_ok()
    );
}

#[test]
fn official_api_and_bucket_hosts_use_the_shared_tls_transport() {
    run_test(move || async move {
        let root = Directory::new();
        let replies = ordinary()
            .into_iter()
            .map(|e| {
                let url = reqwest::Url::parse(&e.url).unwrap();
                Reply::new(e.status).path(url.path()).body(e.body)
            })
            .collect();
        let server = Server::start(replies).await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let fetched =
            sites::fetch_problem(&mut http, &task(), Language::English, &CancelToken::new())
                .await
                .unwrap();
        assert_eq!(fetched.parsed.samples[0][1], b"3");
        assert!(fetched.parsed.checker.is_some());
        assert_eq!(http.dispatcher.wire_requests(), 7);
        server.finish(7).await;
    });
}
