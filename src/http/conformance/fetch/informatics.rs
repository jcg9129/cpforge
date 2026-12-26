//! Informatics uses its JSON API exclusively, through shared transport/storage.
use super::*;

#[test]
fn api_get_uses_verified_tls_api_cache_key_and_shared_budgets() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("informatics", "ordinary");
        let server = Server::start(vec![
            Reply::new(200)
                .path("/py/problem/1/json")
                .body(exchange.body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let reference = reference(&doc);
        let cancel = CancelToken::new();
        http.dispatcher.counts.wire_requests = 199;
        http.dispatcher.counts.connection_attempts = 199;
        let got = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(
            got.parsed.samples,
            vec![
                [b"20 40\n".to_vec(), b"60\n".to_vec()],
                [b"21 41\n".to_vec(), b"62\n".to_vec()],
            ]
        );
        assert_eq!(got.parsed.url, reference.url);
        assert_eq!(got.provenance.url, exchange.url);
        assert_eq!(got.provenance.final_url, exchange.url);
        assert!(http.entry_path(&exchange.url).is_file());
        assert!(!http.entry_path(&reference.url).exists());
        assert_eq!(got.parsed.io, Some(crate::report::FileIo::default()));
        let error = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!((error.class, error.reason), ("network", "budget"));
        http.offline = true;
        let cached = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert!(cached.provenance.from_cache);
        assert_eq!(cached.parsed.samples, got.parsed.samples);
        let Resolved::Problem(other) =
            sites::resolve("https://informatics.msk.ru/mod/statements/view.php?chapterid=2")
                .unwrap()
        else {
            panic!("problem");
        };
        assert_eq!(
            sites::fetch_problem(&mut http, &other, Language::English, &cancel)
                .await
                .unwrap_err()
                .class,
            "offline_miss"
        );
        assert_eq!(http.dispatcher.wire_requests(), 200);
        server.finish(1).await;
    });
}

#[test]
fn failures_do_not_publish_problem_files() {
    run_test(move || async move {
        for name in [
            "missing-output",
            "samples-65",
            "id-mismatch",
            "non-json",
            "error-object",
            "http-404",
            "login-redirect",
            "moodle-redirect",
            "other-id-redirect",
            "challenge",
        ] {
            let root = Directory::new();
            let (doc, exchange) = fixture("informatics", name);
            let replay = Replay::new(vec![exchange]);
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
            let lock = WorkspaceLock::new(&root.0).unwrap();
            let out = fetch::problem(
                &lock,
                &mut http,
                &reference(&doc),
                Language::English,
                TIME,
                &CancelToken::new(),
            )
            .await;
            let error = out.failure.unwrap();
            assert_eq!(
                Some(error.class),
                doc["expect"]["failure"].as_str(),
                "{name}"
            );
            assert_eq!(
                Some(error.reason),
                doc["expect"]["reason"].as_str(),
                "{name}"
            );
            assert_eq!(out.storage.outcome, "failed");
            assert!(!path(&root, "problems/informatics-1").exists());
            replay.assert_finished(1);
            clean(&root);
        }
    });
}

#[test]
fn same_problem_api_redirect_stays_in_the_api_namespace() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("informatics", "ordinary");
        let target = "/py/problem/1/json/?ignored=1";
        let server = Server::start(vec![
            Reply::new(302).header("Location", target),
            Reply::new(200).path(target).body(exchange.body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let got = sites::fetch_problem(
            &mut http,
            &reference(&doc),
            Language::English,
            &CancelToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(got.parsed.identity, "informatics:1");
        assert_eq!(got.provenance.url, exchange.url);
        assert_eq!(
            got.provenance.final_url,
            format!("https://informatics.msk.ru{target}")
        );
        assert_eq!(http.dispatcher.wire_requests(), 2);
        server.finish(2).await;
    });
}
