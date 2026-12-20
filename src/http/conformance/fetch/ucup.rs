//! Universal Cup uses the same production cache, ZIP caps and invocation budgets as QOJ.
use super::qoj::archive_fixture;
use super::*;

fn task() -> ProblemRef {
    let Resolved::Problem(problem) =
        sites::resolve("https://contest.ucup.ac/contest/4937/problem/28900").unwrap()
    else {
        panic!("problem")
    };
    problem
}

#[test]
fn direct_and_redirected_archives_share_budget_and_offline_cache() {
    run_test(move || async move {
        for name in ["ordinary", "redirect"] {
            let root = Directory::new();
            let exchanges = archive_fixture("ucup", name);
            let count = exchanges.len() as u32;
            let download = exchanges[1].url.clone();
            let replay = Replay::new(exchanges);
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
            http.dispatcher.counts.wire_requests = 200 - count;
            http.dispatcher.counts.connection_attempts = 200 - count;
            let reference = task();
            let cancel = CancelToken::new();
            let fresh = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap();
            assert_eq!(http.dispatcher.wire_requests(), 200);
            assert_eq!(fresh.provenance.url, reference.url);
            assert_eq!(fresh.provenance.final_url, reference.url);
            assert_eq!(
                fresh.parsed.samples,
                [
                    [b"1 2\r\n".to_vec(), b"3".to_vec()],
                    [b"4 5\r".to_vec(), b"9\n".to_vec()],
                ]
            );
            http.offline = true;
            let cached = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap();
            assert!(cached.provenance.from_cache);
            assert_eq!(cached.parsed.samples, fresh.parsed.samples);
            fs::remove_file(http.entry_path(&download)).unwrap();
            assert_eq!(
                sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                    .await
                    .unwrap_err()
                    .class,
                "offline_miss"
            );
            replay.assert_finished(count);
        }
    });
}

#[test]
fn budget_exhaustion_before_archive_never_publishes_samples() {
    run_test(move || async move {
        let root = Directory::new();
        let mut exchanges = archive_fixture("ucup", "ordinary");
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
        assert!(!path(&root, "problems/ucup-28900").exists());
        replay.assert_finished(1);
        clean(&root);
    });
}

#[test]
fn direct_archive_revalidates_with_independent_page_and_zip_validators() {
    run_test(move || async move {
        let root = Directory::new();
        let mut exchanges = archive_fixture("ucup", "ordinary");
        for (exchange, etag) in exchanges.iter_mut().zip(["\"page\"", "\"zip\""]) {
            exchange
                .headers
                .insert("etag", HeaderValue::from_static(etag));
        }
        let mut repeated = exchanges.clone();
        for exchange in &mut repeated {
            exchange.conditional = true;
            exchange.status = 304;
            exchange.body.clear();
            exchange.headers.clear();
        }
        exchanges.extend(repeated);
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        let reference = task();
        let cancel = CancelToken::new();
        let fresh = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        let revalidated = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(revalidated.parsed.samples, fresh.parsed.samples);
        assert_eq!(http.dispatcher.counts.revalidated, 2);
        replay.assert_finished(4);
    });
}

#[test]
fn tls_routes_dashboard_problem_and_direct_archive_on_the_ucup_host() {
    run_test(move || async move {
        let root = Directory::new();
        let mut exchanges = archive_fixture("ucup", "contest");
        exchanges.extend(archive_fixture("ucup", "ordinary"));
        let replies = exchanges
            .into_iter()
            .map(|exchange| {
                let path = exchange
                    .url
                    .strip_prefix("https://contest.ucup.ac")
                    .unwrap();
                Reply::new(200).path(path).body(exchange.body)
            })
            .collect();
        let server = Server::start(replies).await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let cancel = CancelToken::new();
        let Resolved::Contest(reference) =
            sites::resolve("https://contest.ucup.ac/contest/4937").unwrap()
        else {
            panic!("contest")
        };
        let contest = sites::fetch_contest(&mut http, &reference, &cancel)
            .await
            .unwrap();
        assert_eq!(contest.parsed.members.len(), 14);
        assert_eq!(contest.parsed.members[0].problem, task());
        let problem = sites::fetch_problem(&mut http, &task(), Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(problem.parsed.samples.len(), 2);
        assert_eq!(http.dispatcher.wire_requests(), 3);
        server.finish(3).await;
    });
}

#[test]
fn contest_members_and_archives_use_one_invocation_budget() {
    run_test(move || async move {
        let root = Directory::new();
        let mut exchanges = archive_fixture("ucup", "contest");
        exchanges.extend(archive_fixture("ucup", "ordinary"));
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        http.dispatcher.counts.wire_requests = 197;
        http.dispatcher.counts.connection_attempts = 197;
        let reference = sites::resolve("https://contest.ucup.ac/contest/4937").unwrap();
        let lock = WorkspaceLock::new(&root.0).unwrap();
        let out = fetch::selection(
            &lock,
            &mut http,
            &reference,
            Language::English,
            TIME,
            &CancelToken::new(),
            &mut fetch::SelectionOptions {
                only: vec!["A".into(), "B".into()],
                problem: fetch::Options::default(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(http.dispatcher.wire_requests(), 200);
        replay.assert_finished(3);
        assert_eq!(out.exit_code(), 9);
        assert_eq!(out.problems.len(), 2);
        assert_eq!(out.problems[0].storage.outcome, "committed");
        assert_eq!(out.problems[1].failure.as_ref().unwrap().reason, "budget");
        assert!(!path(&root, "problems/ucup-28901").exists());
        let contest = document(&root, "contests/ucup-4937/contest.toml");
        let members = contest["problem"].as_array_of_tables().unwrap();
        assert_eq!(members.len(), 1);
        assert_eq!(members.get(0).unwrap()["id"].as_str(), Some("ucup:28900"));
        clean(&root);
    });
}
