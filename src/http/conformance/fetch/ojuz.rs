//! Multi-host logical requests retain the shared cache and invocation budget.
use super::*;

fn corpus(name: &str) -> Vec<Exchange> {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sites")
        .join("ojuz")
        .join(name);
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
    let Resolved::Problem(p) = sites::resolve("https://oj.uz/problem/view/APIO14_lamps").unwrap()
    else {
        panic!("problem")
    };
    p
}

#[test]
fn shared_budget_cache_and_separate_host_permits() {
    run_test(move || async move {
        let root = Directory::new();
        let exchanges = corpus("plain-pairs");
        let asset_url = exchanges[1].url.clone();
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        http.dispatcher.counts.wire_requests = 198;
        http.dispatcher.counts.connection_attempts = 198;
        let reference = task();
        let cancel = CancelToken::new();
        let fetched = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(fetched.parsed.samples.len(), 2);
        assert!(fetched.parsed.attachment.is_some());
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
        assert_eq!(cached.parsed.attachment, fetched.parsed.attachment);
        assert_eq!(cached.parsed.samples, fetched.parsed.samples);
        fs::remove_file(http.entry_path(&asset_url)).unwrap();
        let missing = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert!(missing.parsed.attachment.is_none());
        assert!(missing.parsed.samples.is_empty());
        assert!(
            missing
                .warnings
                .iter()
                .any(|w| w == "attachment_unavailable")
        );
        fs::remove_file(http.entry_path(&reference.url)).unwrap();
        let missing_page = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!(missing_page.class, "offline_miss");
        assert_eq!(http.dispatcher.wire_requests(), 200);
    });
}

#[test]
fn attachment_failure_at_budget_boundary_still_records_page() {
    run_test(move || async move {
        let root = Directory::new();
        let mut exchanges = corpus("plain-pairs");
        exchanges.truncate(1);
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        http.dispatcher.counts.wire_requests = 199;
        http.dispatcher.counts.connection_attempts = 199;
        let fetched =
            sites::fetch_problem(&mut http, &task(), Language::English, &CancelToken::new())
                .await
                .unwrap();
        assert_eq!(fetched.parsed.title.as_deref(), Some("Two Lamps"));
        assert!(fetched.parsed.attachment.is_none());
        assert!(
            fetched
                .warnings
                .iter()
                .any(|w| w == "attachment_unavailable")
        );
        replay.assert_finished(1);
        assert_eq!(http.dispatcher.wire_requests(), 200);
    });
}

#[test]
fn both_hosts_use_shared_verified_tls_and_never_fetch_pdf_or_second_zip() {
    run_test(move || async move {
        let root = Directory::new();
        let replies = corpus("first-zip")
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
        assert!(fetched.parsed.attachment.is_some());
        assert!(fetched.parsed.samples.is_empty());
        assert_eq!(http.dispatcher.wire_requests(), 2);
        server.finish(2).await;
    });
}

#[test]
fn oversized_wire_archive_is_optional_and_redirect_is_never_followed() {
    for redirect in [false, true] {
        run_test(move || async move {
            let root = Directory::new();
            let mut exchanges = corpus("plain-pairs");
            if redirect {
                exchanges[1].status = 302;
                exchanges[1].headers.insert(
                    "Location",
                    HeaderValue::from_static("https://static.oj.uz/other.zip"),
                );
                exchanges[1].body.clear();
            } else {
                exchanges[1].body = vec![b'x'; crate::http::body::WIRE_CAP + 1];
            }
            let replay = Replay::new(exchanges);
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
            let fetched =
                sites::fetch_problem(&mut http, &task(), Language::English, &CancelToken::new())
                    .await
                    .unwrap();
            assert!(fetched.parsed.attachment.is_none());
            assert!(
                fetched
                    .warnings
                    .iter()
                    .any(|w| w == "attachment_unavailable")
            );
            replay.assert_finished(2);
        });
    }
}
