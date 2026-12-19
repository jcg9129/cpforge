//! Language-specific requests share courtesy/budgets and retain separate cache entries.
use super::*;
use crate::http::dispatcher::ReadRequest;

fn corpus(name: &str) -> (DocumentMut, Vec<Exchange>) {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sites")
        .join("szkopul")
        .join(name);
    let doc: DocumentMut = fs::read_to_string(base.join("case.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let exchanges = doc["exchange"]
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
                request_language: Some(e["request_language"].as_str().unwrap().into()),
                url: e["url"].as_str().unwrap().into(),
                conditional: false,
                status: e["status"].as_integer().unwrap() as u16,
                headers,
                body: fs::read(base.join(e["body"].as_str().unwrap())).unwrap(),
            }
        })
        .collect();
    (doc, exchanges)
}

#[test]
fn language_cache_keys_offline_copied_entries_and_shared_budget() {
    run_test(move || async move {
        for vary in [true, false] {
            let root = Directory::new();
            let (doc, mut exchanges) = corpus("english-fallback");
            if !vary {
                for e in &mut exchanges {
                    e.headers.remove("vary");
                }
            }
            let reference = reference(&doc);
            let replay = Replay::new(exchanges);
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
            http.dispatcher.counts.wire_requests = 198;
            http.dispatcher.counts.connection_attempts = 198;
            let cancel = CancelToken::new();
            let fetched = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap();
            assert_eq!(
                fetched.parsed.samples[0],
                [b"9 18\n".to_vec(), b"27\n".to_vec()]
            );
            assert_eq!(fetched.warnings, ["statement_language{en}"]);
            replay.assert_finished(2);
            let polish = http.request_entry_path(&ReadRequest::szkopul(&reference.url, false));
            let english = http.request_entry_path(&ReadRequest::szkopul(&reference.url, true));
            assert_ne!(polish, english);
            assert_ne!(polish, http.entry_path(&reference.url));
            assert!(polish.exists() && english.exists());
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
            fs::copy(&polish, &english).unwrap();
            let missing = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap_err();
            assert_eq!(missing.class, "offline_miss");
            assert_eq!(http.dispatcher.wire_requests(), 200);
        }
    });
}

#[test]
fn language_requests_revalidate_independently() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, mut exchanges) = corpus("english-fallback");
        for e in &mut exchanges {
            e.headers
                .insert("etag", HeaderValue::from_static("\"version\""));
        }
        let mut validation = exchanges.clone();
        for e in &mut validation {
            e.conditional = true;
            e.status = 304;
            e.body.clear();
        }
        exchanges.extend(validation);
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        let reference = reference(&doc);
        let cancel = CancelToken::new();
        let first = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        let second = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(first.parsed.samples, second.parsed.samples);
        assert_eq!(http.dispatcher.counts.revalidated, 2);
        replay.assert_finished(4);
        http.offline = true;
        let cached = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(cached.parsed.samples, first.parsed.samples);
    });
}

#[test]
fn retries_preserve_each_logical_requests_language() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, success) = corpus("english-fallback");
        let mut exchanges = Vec::new();
        for e in success {
            let mut retry = e.clone();
            retry.status = 503;
            retry.headers.clear();
            retry.body = b"busy".to_vec();
            exchanges.extend([retry, e]);
        }
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        let reference = reference(&doc);
        let fetched = sites::fetch_problem(
            &mut http,
            &reference,
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(fetched.warnings, ["statement_language{en}"]);
        assert_eq!(http.dispatcher.counts.retries, 2);
        replay.assert_finished(4);
    });
}

#[test]
fn pdf_and_fallback_publish_valid_records_in_both_layouts() {
    run_test(move || async move {
        for layout in ["flat", "site"] {
            for name in [
                "pdf-both",
                "english-fallback",
                "english-ui-polish-statement",
            ] {
                let root = Directory::new();
                write(
                    &root,
                    ".cpforge/layout.toml",
                    format!("schema=1\nlayout='{layout}'\n"),
                );
                let (doc, exchanges) = corpus(name);
                let replay = Replay::new(exchanges);
                let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
                let reference = reference(&doc);
                let cancel = CancelToken::new();
                let lock = WorkspaceLock::new(&root.0).unwrap();
                let out = fetch::problem(
                    &lock,
                    &mut http,
                    &reference,
                    Language::English,
                    TIME,
                    &cancel,
                )
                .await;
                committed(&root, &reference, &doc["expect"], &out);
                replay.assert_finished(2);
                http.offline = true;
                let cached = fetch::problem(
                    &lock,
                    &mut http,
                    &reference,
                    Language::English,
                    TIME,
                    &cancel,
                )
                .await;
                assert!(cached.failure.is_none());
                assert_eq!(cached.storage.outcome, "unchanged");
                assert!(cached.provenance.as_ref().unwrap().from_cache);
                assert_eq!(http.dispatcher.wire_requests(), 2);
            }
        }
    });
}

#[test]
fn second_language_budget_failure_does_not_publish() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, mut exchanges) = corpus("pdf-both");
        exchanges.truncate(1);
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        http.dispatcher.counts.wire_requests = 199;
        http.dispatcher.counts.connection_attempts = 199;
        let reference = reference(&doc);
        let lock = WorkspaceLock::new(&root.0).unwrap();
        let out = fetch::problem(
            &lock,
            &mut http,
            &reference,
            Language::English,
            TIME,
            &CancelToken::new(),
        )
        .await;
        assert_eq!(out.failure.as_ref().unwrap().reason, "budget");
        assert_eq!(out.storage.outcome, "failed");
        assert!(
            !path(
                &root,
                &format!("problems/{}", reference.identity.directory())
            )
            .exists()
        );
        replay.assert_finished(1);
        clean(&root);
    });
}

#[test]
fn bare_url_redirect_keeps_identity_language_and_tls_host() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, e) = fixture("szkopul", "ordinary");
        let reference = reference(&doc);
        let bare = reference.url.split('?').next().unwrap();
        let server = Server::start(vec![
            Reply::new(302)
                .path(bare.strip_prefix("https://szkopul.edu.pl").unwrap())
                .header("Location", &reference.url),
            Reply::new(200)
                .path(
                    reference
                        .url
                        .strip_prefix("https://szkopul.edu.pl")
                        .unwrap(),
                )
                .body(e.body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let policy = crate::sites::Page::Problem(&reference);
        let response = http
            .request(
                &ReadRequest::szkopul(bare, false),
                &policy,
                &CancelToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(response.final_url.as_str(), reference.url);
        assert_eq!(response.hops, 1);
        assert_eq!(sites::resolve(bare).unwrap(), Resolved::Problem(reference));
        let requests = server.finish(2).await;
        for request in requests {
            assert!(
                request
                    .text
                    .to_ascii_lowercase()
                    .contains("accept-language: pl\r\n")
            );
        }
    });
}
