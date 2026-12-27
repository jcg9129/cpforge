use super::*;
use crate::{
    cli::{Cli, Command},
    contests::Phase,
};
use clap::Parser;
use std::fs;

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let mut bits = [0; 16];
        getrandom::fill(&mut bits).unwrap();
        let path = std::env::temp_dir().join(format!(
            "cpf-contests-picker-{:032x}",
            u128::from_le_bytes(bits)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn session(dir: &Directory) -> Session {
    let cli = Cli::try_parse_from(["cpf", "contests", "atcoder"]).unwrap();
    let Some(Command::Contests(args)) = cli.command else {
        panic!("contests");
    };
    Session {
        args,
        config: None,
        index: Index::default(),
        path: dir.0.join("contests/atcoder-contest.json"),
        base: dir.0.join("permits"),
        workspace: Some(dir.0.clone()),
        offline: false,
        refresh: false,
        switch: false,
    }
}
#[test]
fn page_publication_merges_without_duplicates_and_saves_progress_and_exhaustion() {
    let dir = Directory::new();
    let mut session = session(&dir);
    let source = contest_list::source("atcoder", false).unwrap();
    let current = source
        .parse(
            include_bytes!("../../sites/contest_list/fixtures/atcoder.html"),
            false,
        )
        .unwrap();
    accept(&mut session.index, &session.path, current, None).unwrap();
    let page = source
        .parse(
            include_bytes!("../../sites/contest_list/fixtures/archive.html"),
            true,
        )
        .unwrap();
    accept(&mut session.index, &session.path, page.clone(), Some(1)).unwrap();
    accept(&mut session.index, &session.path, page, Some(1)).unwrap();
    let index = Index::load(&session.path, "atcoder", "contest").unwrap();
    assert_eq!(index.entries.len(), 4);
    assert_eq!(index.first_archive_page(), 2);
    assert!(index.refreshed_at.is_some());
    assert!(!index.archive_complete);
    accept(&mut session.index, &session.path, Vec::new(), Some(2)).unwrap();
    assert!(
        Index::load(&session.path, "atcoder", "contest")
            .unwrap()
            .archive_complete
    );
    assert!(
        session
            .index
            .entries
            .iter()
            .any(|entry| entry.phase == Phase::Ended)
    );
}

#[cfg(feature = "http-test-hooks")]
mod replay {
    use super::*;
    use crate::{
        http::{
            permit::Host,
            test_hooks::{Exchange, Replay, Transport},
        },
        sites::contest_list::SourceError,
    };
    use reqwest::header::HeaderMap;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    #[derive(Debug)]
    struct Source(Arc<AtomicUsize>);
    impl ContestSource for Source {
        fn host(&self) -> Host {
            Host::AtCoder
        }
        fn current_url(&self) -> String {
            "https://atcoder.jp/contests/".into()
        }
        fn archive_url(&self, page: u32) -> Option<String> {
            Some(format!("https://atcoder.jp/contests/archive?page={page}"))
        }
        fn parse(&self, body: &[u8], archive: bool) -> Result<Vec<ContestEntry>, SourceError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            contest_list::source("atcoder", false)
                .unwrap()
                .parse(body, archive)
        }
    }
    fn exchange(url: &str, body: &[u8]) -> Exchange {
        Exchange {
            method: reqwest::Method::GET,
            request_body: Vec::new(),
            request_language: None,
            url: url.into(),
            conditional: false,
            status: 200,
            headers: HeaderMap::new(),
            body: body.to_vec(),
        }
    }
    #[tokio::test]
    async fn injected_source_fetches_one_page_per_request_appends_and_updates_index() {
        let dir = Directory::new();
        let session = session(&dir);
        let source_calls = Arc::new(AtomicUsize::new(0));
        let replay = Replay::new(vec![
            exchange(
                "https://atcoder.jp/contests/",
                include_bytes!("../../sites/contest_list/fixtures/atcoder.html"),
            ),
            exchange(
                "https://atcoder.jp/contests/archive?page=1",
                include_bytes!("../../sites/contest_list/fixtures/archive.html"),
            ),
            exchange(
                "https://atcoder.jp/contests/archive?page=2",
                include_bytes!("../../sites/contest_list/fixtures/archive-end.html"),
            ),
        ]);
        let mut timing = Timing::default();
        timing.test.divisor = 100;
        timing.test.unscaled_timeouts = true;
        let dispatcher = Dispatcher::new(PermitStore::new(session.base.clone(), timing))
            .with_test_transport(Transport::replay(replay.clone()).unwrap());
        let http = CachedDispatcher::new(dir.0.clone(), dispatcher, false);
        let mut backend = Backend {
            session,
            source: Box::new(Source(source_calls.clone())),
            http: Some(Http {
                client: http,
                replay: Some(replay.clone()),
            }),
        };
        let cancel = CancelToken::new();
        for (request, count) in [
            (Request::Refresh, 3),
            (Request::Older, 4),
            (Request::Older, 4),
        ] {
            let Response::Index(index) = backend.request(request, &cancel).await.unwrap() else {
                panic!("index");
            };
            assert_eq!(index.entries.len(), count);
            assert_eq!(
                Index::load(&backend.session.path, "atcoder", "contest")
                    .unwrap()
                    .entries,
                index.entries
            );
        }
        assert_eq!(source_calls.load(Ordering::SeqCst), 3);
        assert!(backend.session.index.archive_complete);
        replay
            .finish(
                backend
                    .http
                    .as_ref()
                    .unwrap()
                    .client
                    .dispatcher
                    .wire_requests(),
            )
            .unwrap();
    }
    #[tokio::test]
    async fn enumeration_reuses_fetch_parser_cache_and_offline_behavior() {
        let dir = Directory::new();
        let session = session(&dir);
        let replay = Replay::new(vec![exchange(
            "https://atcoder.jp/contests/abc086/tasks",
            include_bytes!("../../../book/fixtures/abc086/body.html"),
        )]);
        let dispatcher = Dispatcher::new(PermitStore::new(session.base.clone(), Timing::default()))
            .with_test_transport(Transport::replay(replay.clone()).unwrap());
        let mut backend = Backend {
            session,
            source: Box::new(Source(Arc::new(AtomicUsize::new(0)))),
            http: Some(Http {
                client: CachedDispatcher::new(dir.0.clone(), dispatcher, false),
                replay: Some(replay.clone()),
            }),
        };
        let entry = ContestEntry {
            identity: "atcoder:abc086".into(),
            title: "Synthetic".into(),
            url: "https://atcoder.jp/contests/abc086/tasks".into(),
            phase: Phase::Ended,
            start: None,
            duration_seconds: None,
            fetchable: true,
            score: None,
        };
        let cancel = CancelToken::new();
        for offline in [false, true] {
            backend.session.offline = offline;
            backend.http.as_mut().unwrap().client.offline = offline;
            let Response::Tasks { result, .. } = backend
                .request(Request::Tasks(entry.clone()), &cancel)
                .await
                .unwrap()
            else {
                panic!("tasks");
            };
            let members = result.unwrap();
            assert_eq!(members.len(), 4);
            assert_eq!(members[0].label, "A");
            assert_eq!(members[0].title.as_deref(), Some("Product"));
        }
        replay
            .finish(
                backend
                    .http
                    .as_ref()
                    .unwrap()
                    .client
                    .dispatcher
                    .wire_requests(),
            )
            .unwrap();
    }
}
