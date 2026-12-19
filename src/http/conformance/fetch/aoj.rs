//! Two AOJ logical requests share the invocation budget and cache.
use super::*;
use crate::http::{dispatcher::initial_url, permit::Host};

const URL: &str = "https://onlinejudge.u-aizu.ac.jp/problems/ITP1_2_A";
const DESCRIPTION: &str = "https://judgeapi.u-aizu.ac.jp/resources/descriptions/en/ITP1_2_A";
const SAMPLES: &str = "https://judgedat.u-aizu.ac.jp/testcases/samples/ITP1_2_A";

fn ordinary() -> Vec<Exchange> {
    [
        (
            DESCRIPTION,
            include_bytes!("../../../../tests/fixtures/sites/aoj/ordinary/body-0.json").as_slice(),
        ),
        (
            SAMPLES,
            include_bytes!("../../../../tests/fixtures/sites/aoj/ordinary/body-1.json").as_slice(),
        ),
    ]
    .into_iter()
    .map(|(url, body)| Exchange {
        method: reqwest::Method::GET,
        request_body: Vec::new(),
        request_language: None,
        url: url.into(),
        conditional: false,
        status: 200,
        headers: HeaderMap::new(),
        body: body.to_vec(),
    })
    .collect()
}

fn task() -> ProblemRef {
    let Resolved::Problem(p) = sites::resolve(URL).unwrap() else {
        panic!("problem")
    };
    p
}

#[test]
fn shared_budget_offline_and_each_missing_cache_entry() {
    run_test(move || async move {
        for missing_url in [DESCRIPTION, SAMPLES] {
            let root = Directory::new();
            let replay = Replay::new(ordinary());
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
            http.dispatcher.counts.wire_requests = 198;
            http.dispatcher.counts.connection_attempts = 198;
            let reference = task();
            let cancel = CancelToken::new();
            let fetched = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap();
            replay.assert_finished(2);
            assert_eq!(http.dispatcher.wire_requests(), 200);
            let exhausted = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap_err();
            assert_eq!((exhausted.class, exhausted.reason), ("network", "budget"));
            http.offline = true;
            let cached = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap();
            assert!(cached.provenance.from_cache);
            assert_eq!(cached.parsed.samples, fetched.parsed.samples);
            fs::remove_file(http.entry_path(missing_url)).unwrap();
            let missing = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap_err();
            assert_eq!(missing.class, "offline_miss");
            assert_eq!(http.dispatcher.wire_requests(), 200);
        }
    });
}

#[test]
fn exhausted_between_hosts_publishes_nothing() {
    run_test(move || async move {
        let root = Directory::new();
        let mut exchanges = ordinary();
        exchanges.truncate(1);
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        http.dispatcher.counts.wire_requests = 199;
        http.dispatcher.counts.connection_attempts = 199;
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
        replay.assert_finished(1);
        assert!(!path(&root, "problems/aoj-ITP1_2_A").exists());
        clean(&root);
    });
}

#[test]
fn both_api_hosts_use_the_shared_tls_transport() {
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
        assert_eq!(
            fetched.parsed.samples[0],
            [b" 1 2\r\n".to_vec(), b"a < b".to_vec()]
        );
        assert_eq!(http.dispatcher.wire_requests(), 2);
        server.finish(2).await;
    });
}

#[test]
fn frontend_hosts_cannot_be_requested_as_api_hosts() {
    for host in [Host::AojDescriptions, Host::AojSamples] {
        assert!(initial_url(host, URL).is_err());
        assert!(
            initial_url(
                host,
                "https://judge.u-aizu.ac.jp/onlinejudge/description.jsp?id=0002"
            )
            .is_err()
        );
    }
    assert!(initial_url(Host::AojDescriptions, DESCRIPTION).is_ok());
    assert!(initial_url(Host::AojSamples, SAMPLES).is_ok());
}
