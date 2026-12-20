//! Multi-host logical requests retain the shared cache and invocation budget.
use super::*;

fn corpus(name: &str) -> Vec<Exchange> {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sites")
        .join("eolymp")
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
    let Resolved::Problem(p) = sites::resolve("https://eolymp.com/problems/73").unwrap() else {
        panic!("problem")
    };
    p
}

#[test]
fn requests_budget_and_offline_are_shared_across_both_hosts() {
    run_test(move || async move {
        let root = Directory::new();
        let exchanges = corpus("three-examples");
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
        assert_eq!(fetched.parsed.samples.len(), 3);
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
        let mut exchanges = corpus("three-examples");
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
        assert!(!path(&root, "problems/eolymp-73").exists());
        clean(&root);
    });
}

#[test]
fn page_and_assets_use_shared_tls_and_preserve_raw_bytes() {
    run_test(move || async move {
        let root = Directory::new();
        let replies = corpus("ordinary")
            .into_iter()
            .map(|e| {
                let url = reqwest::Url::parse(&e.url).unwrap();
                Reply::new(e.status).path(url.path()).body(e.body)
            })
            .collect();
        let server = Server::start(replies).await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let got = sites::fetch_problem(&mut http, &task(), Language::English, &CancelToken::new())
            .await
            .unwrap();
        assert_eq!(
            got.parsed.samples,
            [[b"17 24\r\n".to_vec(), b"41".to_vec()]]
        );
        assert_eq!(got.provenance.url, "https://eolymp.com/problems/73");
        assert_eq!(got.parsed.kind.as_deref(), Some("batch"));
        assert_eq!(got.parsed.time_ms, Some(1750));
        assert_eq!(got.parsed.memory_bytes, Some(402653184));
        assert!(got.parsed.checker.is_none());
        assert!(got.warnings.is_empty());
        server.finish(3).await;
    });
}

#[test]
fn bad_assets_and_wire_caps_cannot_publish_partial_samples() {
    run_test(move || async move {
        for case in [
            "sample-404",
            "output-404",
            "sample-201",
            "sample-redirect",
            "sample-too-large",
        ] {
            let root = Directory::new();
            let mut exchanges = corpus(if matches!(case, "sample-redirect" | "sample-too-large") {
                "ordinary"
            } else {
                case
            });
            if case == "sample-redirect" {
                exchanges.truncate(2);
                exchanges[1].status = 302;
                exchanges[1].headers.insert(
                    "location",
                    "https://eolympusercontent.com/files/other.txt"
                        .parse()
                        .unwrap(),
                );
            }
            if case == "sample-too-large" {
                exchanges.truncate(2);
                exchanges[1].body = vec![b'x'; (8 << 20) + 1];
            }
            let count = exchanges.len() as u32;
            let replay = Replay::new(exchanges);
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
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
            let error = out.failure.unwrap();
            if case == "sample-too-large" {
                assert_eq!((error.class, error.reason), ("network", "too_large_wire"));
            } else {
                assert_eq!((error.class, error.reason), ("parser_failure", "pairing"));
            }
            assert_eq!(out.storage.outcome, "failed");
            assert!(!path(&root, "problems/eolymp-73").exists());
            replay.assert_finished(count);
            clean(&root);
        }
    });
}

#[test]
fn raw_assets_do_not_require_utf8_or_a_final_newline() {
    run_test(move || async move {
        let root = Directory::new();
        let mut exchanges = corpus("ordinary");
        exchanges[1].body = vec![0xff, 0, 0xfe, b'\r', b'\n'];
        exchanges[2].body = vec![0x80];
        let expected = [exchanges[1].body.clone(), exchanges[2].body.clone()];
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        let got = sites::fetch_problem(&mut http, &task(), Language::English, &CancelToken::new())
            .await
            .unwrap();
        assert_eq!(got.parsed.samples, [expected]);
        replay.assert_finished(3);
    });
}
