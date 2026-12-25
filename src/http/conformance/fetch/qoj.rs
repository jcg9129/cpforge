//! QOJ logical requests share wire budgets, cache validation and body caps.
use super::*;

pub(super) fn archive_fixture(site: &str, name: &str) -> Vec<Exchange> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sites")
        .join(site)
        .join(name);
    let doc: DocumentMut = fs::read_to_string(root.join("case.toml"))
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
                body: fs::read(root.join(e["body"].as_str().unwrap())).unwrap(),
            }
        })
        .collect()
}
fn task() -> ProblemRef {
    let Resolved::Problem(p) = sites::resolve("https://qoj.ac/problem/1").unwrap() else {
        panic!("problem")
    };
    p
}

#[test]
fn interactive_badge_needs_only_the_page_budget_and_cache_entry() {
    run_test(move || async move {
        for name in ["interactive-badge", "interactive-no-attachments"] {
            let root = Directory::new();
            let replay = Replay::new(archive_fixture("qoj", name));
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
            http.dispatcher.counts.wire_requests = 199;
            http.dispatcher.counts.connection_attempts = 199;
            let reference = task();
            let cancel = CancelToken::new();
            let fetched = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap();
            assert_eq!(fetched.parsed.kind.as_deref(), Some("interactive"));
            assert!(fetched.parsed.samples.is_empty());
            assert_eq!(fetched.warnings, ["interactive_samples_skipped"]);
            assert_eq!(http.dispatcher.wire_requests(), 200);
            assert_eq!(http.dispatcher.counts.redirects, 0);
            replay.assert_finished(1);

            http.offline = true;
            let cached = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap();
            assert_eq!(cached.parsed.kind, fetched.parsed.kind);
            assert_eq!(cached.parsed.samples, fetched.parsed.samples);
            assert_eq!(cached.warnings, fetched.warnings);
            assert_eq!(http.dispatcher.wire_requests(), 200);
            replay.assert_finished(1);
        }
    });
}

#[test]
fn interactive_badge_does_not_change_universal_cup_shared_parser() {
    run_test(move || async move {
        let root = Directory::new();
        let mut exchanges = archive_fixture("ucup", "ordinary");
        let Resolved::Problem(reference) = sites::resolve(&exchanges[0].url).unwrap() else {
            panic!("problem")
        };
        let page = String::from_utf8(exchanges[0].body.clone()).unwrap();
        assert!(page.contains("<div class=\"uoj-content\">"));
        exchanges[0].body = page
            .replace(
                "<div class=\"uoj-content\">",
                "<div class=\"uoj-content\"><span class=\"badge badge-success\">Interactive</span>",
            )
            .into_bytes();
        let count = exchanges.len() as u32;
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        let fetched = sites::fetch_problem(
            &mut http,
            &reference,
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(fetched.parsed.kind.as_deref(), Some("batch"));
        assert!(!fetched.parsed.samples.is_empty());
        assert!(fetched.warnings.is_empty());
        assert_eq!(http.dispatcher.wire_requests(), count);
        replay.assert_finished(count);
    });
}

#[test]
fn three_wire_requests_and_two_cache_entries_share_the_budget() {
    run_test(move || async move {
        let root = Directory::new();
        let exchanges = archive_fixture("qoj", "ordinary");
        let download = exchanges[1].url.clone();
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        http.dispatcher.counts.wire_requests = 197;
        http.dispatcher.counts.connection_attempts = 197;
        let reference = task();
        let cancel = CancelToken::new();
        let fetched = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(http.dispatcher.wire_requests(), 200);
        assert_eq!(http.dispatcher.counts.redirects, 1);
        replay.assert_finished(3);
        assert_eq!(
            fetched.parsed.samples,
            [[b"1 2\r\n".to_vec(), b"3".to_vec()]]
        );
        http.offline = true;
        let cached = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(cached.parsed.samples, fetched.parsed.samples);
        let page_path = http.entry_path(&reference.url);
        let page_entry = fs::read(&page_path).unwrap();
        fs::remove_file(&page_path).unwrap();
        assert_eq!(
            sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap_err()
                .class,
            "offline_miss"
        );
        fs::write(page_path, page_entry).unwrap();
        fs::remove_file(http.entry_path(&download)).unwrap();
        let error = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!(error.class, "offline_miss");
        http.offline = false;
        assert_eq!(
            sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap_err()
                .reason,
            "budget"
        );
        assert_eq!(http.dispatcher.wire_requests(), 200);
    });
}

#[test]
fn budget_exhaustion_before_cached_download_never_publishes_samples() {
    run_test(move || async move {
        let root = Directory::new();
        let mut exchanges = archive_fixture("qoj", "ordinary");
        exchanges.truncate(2);
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        http.dispatcher.counts.wire_requests = 198;
        http.dispatcher.counts.connection_attempts = 198;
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
        replay.assert_finished(2);
        assert!(!path(&root, "problems/qoj-1").exists());
        clean(&root);
    });
}

#[test]
fn archive_caps_apply_to_online_offline_and_revalidated_bodies() {
    run_test(move || async move {
        let root = Directory::new();
        let mut exchanges = archive_fixture("qoj", "ordinary");
        let archive = &mut exchanges[2];
        // Legal uninterpreted padding before the central directory makes this
        // ZIP larger than the ordinary 8 MiB response cap without large samples.
        let end = archive.body.len() - 22;
        let central =
            u32::from_le_bytes(archive.body[end + 16..end + 20].try_into().unwrap()) as usize;
        let padding = crate::http::body::DECODED_CAP + 1;
        let suffix = archive.body.split_off(central);
        archive.body.resize(central + padding, 0);
        archive.body.extend_from_slice(&suffix);
        let end = archive.body.len() - 22;
        archive.body[end + 16..end + 20]
            .copy_from_slice(&((central + padding) as u32).to_le_bytes());
        archive
            .headers
            .insert("etag", HeaderValue::from_static("\"archive\""));
        let mut repeated = exchanges.clone();
        repeated[2].conditional = true;
        repeated[2].status = 304;
        repeated[2].body.clear();
        repeated[2].headers.clear();
        exchanges.extend(repeated);
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        let reference = task();
        let cancel = CancelToken::new();
        let first = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        http.offline = true;
        assert_eq!(
            sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap()
                .parsed
                .samples,
            first.parsed.samples
        );
        http.offline = false;
        assert_eq!(
            sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap()
                .parsed
                .samples,
            first.parsed.samples
        );
        replay.assert_finished(6);
        assert_eq!(http.dispatcher.counts.revalidated, 1);
    });
}

#[test]
fn an_actual_stream_beyond_the_archive_cap_is_refused() {
    run_test(move || async move {
        for compressed in [false, true] {
            let root = Directory::new();
            let mut exchanges = archive_fixture("qoj", "ordinary");
            exchanges[2].body.resize(32 * 1024 * 1024 + 1, 0);
            if compressed {
                exchanges[2].body = super::super::gzip(&exchanges[2].body);
                exchanges[2]
                    .headers
                    .insert("content-encoding", HeaderValue::from_static("gzip"));
            }
            let replay = Replay::new(exchanges);
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
            let error =
                sites::fetch_problem(&mut http, &task(), Language::English, &CancelToken::new())
                    .await
                    .unwrap_err();
            assert_eq!(
                (error.class, error.reason),
                ("unsupported", "attachment_too_large")
            );
            assert_eq!(error.http_status, Some(200));
            replay.assert_finished(3);
        }
    });
}

#[test]
fn archive_status_and_redirect_failures_use_the_cache_eviction_table() {
    run_test(move || async move {
        let root = Directory::new();
        let mut exchanges = archive_fixture("qoj", "ordinary");
        let mut missing = archive_fixture("qoj", "ordinary");
        missing[2].status = 404;
        missing[2].body.clear();
        exchanges.extend(missing);
        let mut redirect = archive_fixture("qoj", "ordinary");
        redirect.truncate(2);
        redirect[1].headers.insert(
            "location",
            HeaderValue::from_static("https://elsewhere.invalid/file"),
        );
        exchanges.extend(redirect);
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        let reference = task();
        let cancel = CancelToken::new();
        let first = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        let error = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!(
            (error.class, error.reason),
            ("parser_failure", "attachment")
        );
        http.offline = true;
        assert_eq!(
            sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap()
                .parsed
                .samples,
            first.parsed.samples
        );
        http.offline = false;
        let error = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!((error.class, error.reason), ("unrecognized", "redirect"));
        http.offline = true;
        assert_eq!(
            sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap_err()
                .class,
            "offline_miss"
        );
        replay.assert_finished(8);
    });
}
