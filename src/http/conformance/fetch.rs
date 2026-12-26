//! Adapter-to-storage coverage uses the dispatcher, including replay and TLS.
use super::{Directory, timing};
use crate::{
    fetch,
    http::{
        cache::CachedDispatcher,
        dispatcher::Dispatcher,
        permit::PermitStore,
        server::{Reply, Server},
        test_hooks::{Exchange, Replay, Transport},
    },
    sites::{self, ProblemRef, Resolved, atcoder::Language},
    storage::{Record, WorkspaceLock},
    supervisor::CancelToken,
    tests_store,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use sha2::{Digest, Sha256};
use std::{fs, future::Future, path::PathBuf, time::Duration};
use toml_edit::{DocumentMut, Item};

const TIME: &str = "2026-11-23T10:15:00Z";

mod aceptaelreto;
mod acmp;
mod algotester;
mod aoj;
mod boj;
mod c34;
mod connections;
mod dotcpp;
mod ecnu;
mod eolymp;
mod hackerearth;
mod hackerrank;
mod husc;
mod infoarena;
mod informatics;
mod jutge;
mod koistudy;
mod laptrinhonline;
mod librarychecker;
mod loj;
mod luogu;
mod matcom;
mod mcpt;
mod nthu;
mod ntucpc;
mod nzoi;
mod ojuz;
mod poj;
mod qoj;
mod quera;
mod refetch;
mod selection;
mod spoj;
mod szkopul;
mod toph;
mod ucup;
mod uoj;

fn run_test<F: Future<Output = ()>>(future: impl FnOnce() -> F + Send) {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(8 << 20)
            .spawn_scoped(scope, move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(async {
                        tokio::time::timeout(Duration::from_secs(60), future())
                            .await
                            .expect("fetch integration watchdog");
                    });
            })
            .unwrap()
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    });
}

fn path(root: &Directory, relative: &str) -> PathBuf {
    let mut components = relative.split('/');
    let first = components.next().unwrap_or_default();
    let mut base = root.0.join(first);
    if matches!(first, "problems" | "contests") {
        if let Some(key) = components.next() {
            base = crate::workspace::layout::by_key(&root.0, first, key).unwrap();
        }
    }
    components.fold(base, |p, c| p.join(c))
}
fn write(root: &Directory, relative: &str, bytes: impl AsRef<[u8]>) {
    let path = path(root, relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}
fn document(root: &Directory, relative: &str) -> DocumentMut {
    fs::read_to_string(path(root, relative))
        .unwrap()
        .parse()
        .unwrap()
}
fn fixture(site: &str, name: &str) -> (DocumentMut, Exchange) {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sites")
        .join(site)
        .join(name);
    let doc: DocumentMut = fs::read_to_string(base.join("case.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let exchanges = doc["exchange"].as_array_of_tables().unwrap();
    assert_eq!(exchanges.len(), 1);
    let e = exchanges.get(0).unwrap();
    assert_eq!(e["body_encoding"].as_str(), Some("identity"));
    let mut headers = HeaderMap::new();
    for h in e["headers"].as_array().unwrap() {
        let h = h.as_array().unwrap();
        headers.append(
            HeaderName::from_bytes(h.get(0).unwrap().as_str().unwrap().as_bytes()).unwrap(),
            HeaderValue::from_str(h.get(1).unwrap().as_str().unwrap()).unwrap(),
        );
    }
    let exchange = Exchange {
        method: reqwest::Method::from_bytes(
            e.get("method")
                .and_then(Item::as_str)
                .unwrap_or("GET")
                .as_bytes(),
        )
        .unwrap(),
        request_body: e
            .get("request_body")
            .and_then(Item::as_str)
            .unwrap_or("")
            .as_bytes()
            .to_vec(),
        request_language: e
            .get("request_language")
            .and_then(Item::as_str)
            .map(str::to_owned),
        url: e["url"].as_str().unwrap().into(),
        conditional: e["conditional"].as_bool().unwrap(),
        status: e["status"].as_integer().unwrap() as u16,
        headers,
        body: fs::read(base.join(e["body"].as_str().unwrap())).unwrap(),
    };
    (doc, exchange)
}
fn reference(doc: &DocumentMut) -> ProblemRef {
    let Resolved::Problem(reference) = sites::resolve(doc["input"].as_str().unwrap()).unwrap()
    else {
        panic!("problem fixture");
    };
    reference
}
fn client(root: &Directory, transport: Transport) -> CachedDispatcher {
    if !root.0.join("cpforge.toml").exists() {
        write(root, "cpforge.toml", b"schema = 1\n");
    }
    CachedDispatcher::new(
        root.0.clone(),
        Dispatcher::new(PermitStore::new(root.0.clone(), timing())).with_test_transport(transport),
        false,
    )
}
fn clean(root: &Directory) {
    for relative in [".cpforge/downloads", ".cpforge/staging"] {
        if let Ok(entries) = fs::read_dir(path(root, relative)) {
            assert_eq!(entries.count(), 0, "{relative}");
        }
    }
}
fn committed(
    root: &Directory,
    reference: &ProblemRef,
    expected: &Item,
    out: &fetch::ProblemOutcome,
) {
    assert_eq!(out.storage.outcome, "committed", "{out:?}");
    assert!(out.failure.is_none());
    assert!(out.cache_warnings.is_empty());
    assert!(out.http_warnings.is_empty());
    let name = reference.identity.directory();
    let prefix = format!("problems/{name}");
    let record = document(root, &format!("{prefix}/problem.toml"));
    assert_eq!(
        record["problem"]["id"].as_str(),
        Some(out.identity.as_str())
    );
    assert_eq!(
        record["problem"]["url"].as_str(),
        Some(reference.url.as_str())
    );
    assert!(crate::organisation::timestamp_valid(
        record["problem"]["created_at"].as_str().unwrap()
    ));
    for field in ["title", "kind"] {
        assert_eq!(
            record["problem"].get(field).and_then(Item::as_str),
            expected.get(field).and_then(Item::as_str)
        );
    }
    for field in ["time_ms", "memory_bytes"] {
        assert_eq!(
            record["problem"]
                .get("limits")
                .and_then(|l| l.get(field))
                .and_then(Item::as_integer),
            expected["limits"].get(field).and_then(Item::as_integer)
        );
    }
    let record = document(root, &format!("{prefix}/problem.toml"));
    let configured = record.get("config").and_then(|c| c.get("io"));
    for side in ["input", "output"] {
        assert_eq!(
            configured
                .and_then(|io| io.get(side))
                .and_then(Item::as_str),
            expected
                .get("io")
                .and_then(|io| io.get(side))
                .and_then(Item::as_str)
        );
    }
    if expected.get("io").is_some() {
        assert!(
            out.storage
                .warnings
                .iter()
                .any(|w| w.starts_with("file_io_recorded:"))
        );
    }
    let catalog_path = path(root, &format!("{prefix}/tests.toml"));
    let Record::Valid(catalog) = tests_store::read_catalog(&catalog_path) else {
        panic!("valid downloaded catalog");
    };
    let samples = expected["samples"].as_array().unwrap();
    assert_eq!(catalog.entries.len(), samples.len());
    let txn = out.storage.txn.as_ref().unwrap();
    let catalog_doc = document(root, &format!("{prefix}/tests.toml"));
    assert_eq!(catalog_doc["fetch"]["txn"].as_str(), Some(txn.as_str()));
    for field in ["upstream_samples", "max_ordinal"] {
        assert_eq!(
            catalog_doc["fetch"][field].as_integer(),
            Some(samples.len() as i64)
        );
    }
    let history_path = format!(".cpforge/fetch/{name}/txn-{txn}.toml");
    assert!(matches!(
        crate::storage::fetch::read_history(&path(root, &history_path)),
        Record::Valid(_)
    ));
    let history = document(root, &history_path);
    assert_eq!(history["outcome"].as_str(), Some("committed"));
    assert_eq!(history["identity"].as_str(), Some(out.identity.as_str()));
    let provenance = out.provenance.as_ref().unwrap();
    let availability = &expected["availability"];
    assert_eq!(
        out.availability,
        sites::Availability {
            title: availability["title"].as_bool().unwrap(),
            kind: availability["kind"].as_bool().unwrap(),
            time_ms: availability["time_ms"].as_bool().unwrap(),
            memory_bytes: availability["memory_bytes"].as_bool().unwrap(),
        }
    );
    assert_eq!(history["url"].as_str(), Some(provenance.url.as_str()));
    assert_eq!(
        history["fetched_at"].as_str(),
        Some(provenance.fetched_at.as_str())
    );
    for (i, (entry, sample)) in catalog.entries.iter().zip(samples).enumerate() {
        let sample = sample.as_inline_table().unwrap();
        assert_eq!(entry.id.as_str(), format!("sample-{}", i + 1));
        assert_eq!(entry.origin, tests_store::Origin::Sample);
        assert!(entry.enabled);
        let d = entry.download.as_ref().unwrap();
        assert_eq!(usize::from(d.ordinal), i + 1);
        assert_eq!(d.txn, *txn);
        assert_eq!(d.fetched_at, provenance.fetched_at);
        for (side, extension, digest) in [
            ("input", "in", &d.input_sha256),
            ("answer", "ans", &d.answer_sha256),
        ] {
            let relative = format!("tests/sample-{}.{extension}", i + 1);
            let bytes = fs::read(path(root, &format!("{prefix}/{relative}"))).unwrap();
            assert_eq!(
                bytes,
                sample.get(side).unwrap().as_str().unwrap().as_bytes()
            );
            assert_eq!(*digest, format!("{:x}", Sha256::digest(&bytes)));
            let file = history["file"]
                .as_array_of_tables()
                .unwrap()
                .get(i * 2 + usize::from(side == "answer"))
                .unwrap();
            assert_eq!(file["path"].as_str(), Some(relative.as_str()));
            assert_eq!(file["sha256"].as_str(), Some(digest.as_str()));
            assert_eq!(file["role"].as_str(), Some("registered"));
            let registered = if side == "input" {
                &entry.input
            } else {
                let tests_store::Answer::Named(answer) = &entry.answer else {
                    panic!("answer")
                };
                answer
            };
            assert_eq!(*registered, relative);
        }
        assert_eq!(
            history["pair"]
                .as_array_of_tables()
                .unwrap()
                .get(i)
                .unwrap()["outcome"]
                .as_str(),
            Some("added")
        );
    }
    for warning in expected["warnings"].as_array().unwrap() {
        assert!(
            out.storage
                .warnings
                .iter()
                .any(|w| w == warning.as_str().unwrap())
        );
    }
    if samples.is_empty() {
        assert!(history.get("file").is_none());
        assert!(history.get("pair").is_none());
        assert!(out.storage.warnings.iter().any(|w| w == "no_samples"));
    }
    assert!(!path(root, &format!(".cpforge/fetch/{name}/journal.toml")).exists());
    clean(root);
}

#[test]
fn replay_first_fetch_and_offline_refetch() {
    run_test(move || async move {
        for layout in ["flat", "site"] {
            for (site, name) in [
                ("atcoder", "modern-english"),
                ("atcoder", "old-japanese"),
                ("atcoder", "canonical-publication"),
                ("atcoder", "zero-samples"),
                ("atcoder", "unparsed-limits"),
                ("atcoder", "title-1025"),
                ("cses", "ordinary"),
                ("cses", "several-examples"),
                ("cses", "zero-samples"),
                ("timus", "ordinary"),
                ("acmp", "ordinary"),
                ("acmp", "three-pairs"),
                ("acmp", "canonical-bytes"),
                ("acmp", "zero-pairs"),
                ("acmp", "utf-8"),
                ("acmp", "nested-layout"),
                ("spoj", "ordinary"),
                ("spoj", "two-blocks"),
                ("spoj", "single-br"),
                ("spoj", "single-whitespace"),
                ("spoj", "four-blocks"),
                ("spoj", "decimal-time"),
                ("spoj", "range-time"),
                ("spoj", "canonical-bytes"),
                ("spoj", "odd-blocks"),
                ("spoj", "interactive"),
                ("boj", "ordinary"),
                ("boj", "two-samples-spj"),
                ("boj", "interactive"),
                ("boj", "decimal-note"),
                ("boj", "swapped-headers"),
                ("boj", "missing-limits"),
                ("boj", "canonical-bytes"),
                ("boj", "no-samples"),
                ("szkopul", "ordinary"),
                ("szkopul", "label-variants"),
                ("szkopul", "canonical-bytes"),
                ("szkopul", "missing-input-pre"),
                ("szkopul", "no-samples"),
                ("luogu", "ordinary"),
                ("quera", "ordinary"),
                ("quera", "single-unnumbered"),
                ("quera", "persian-digits"),
                ("quera", "canonical-bytes"),
                ("quera", "tilde-fence"),
                ("quera", "missing-limits"),
                ("quera", "no-samples"),
                ("luogu", "several-samples"),
                ("luogu", "mirrored-cf"),
                ("luogu", "per-test-limits"),
                ("luogu", "missing-limits"),
                ("luogu", "final-lf"),
                ("luogu", "no-samples"),
                ("usaco", "ordinary"),
                ("usaco", "canonical-bytes"),
                ("usaco", "explicit-time"),
                ("usaco", "no-samples"),
                ("timus", "two-rows"),
                ("timus", "two-tables"),
                ("timus", "zero-samples"),
                ("timus", "half-second"),
                ("timus", "memory-unparsed"),
                ("timus", "canonical-bytes"),
                ("dmoj", "ordinary"),
                ("dmoj", "three-samples"),
                ("dmoj", "pdf-only"),
                ("dmoj", "half-second"),
                ("dmoj", "fractional-ms"),
                ("dmoj", "canonical-bytes"),
                ("aceptaelreto", "ordinary"),
                ("jutge", "ordinary"),
                ("jutge", "catalan"),
                ("jutge", "canonical-bytes"),
                ("aceptaelreto", "canonical-bytes"),
                ("aceptaelreto", "decimal-comma"),
                ("aceptaelreto", "time-range"),
                ("aceptaelreto", "missing-time-small"),
                ("ecnu", "ordinary"),
                ("ecnu", "two-samples"),
                ("ecnu", "description-only"),
                ("ecnu", "interactive-link"),
                ("ecnu", "entities"),
                ("ecnu", "leading-newline"),
                ("ecnu", "bad-time"),
                ("ecnu", "bad-memory"),
                ("koistudy", "ordinary"),
                ("koistudy", "two-pairs"),
                ("koistudy", "no-input"),
                ("koistudy", "empty-ex"),
                ("koistudy", "malformed-limits"),
                ("dotcpp", "ordinary"),
                ("dotcpp", "two-pairs"),
                ("dotcpp", "placeholder"),
                ("dotcpp", "no-samples"),
                ("dotcpp", "malformed-limits"),
                ("infoarena", "ordinary"),
                ("infoarena", "stdio"),
                ("infoarena", "input-file-only"),
                ("infoarena", "output-file-only"),
                ("infoarena", "canonical-bytes"),
                ("infoarena", "two-sample-rows"),
                ("infoarena", "no-example"),
                ("infoarena", "bad-time"),
                ("laptrinhonline", "ordinary"),
                ("mcpt", "comments"),
                ("husc", "ordinary"),
                ("husc", "unnumbered"),
                ("husc", "canonical-bytes"),
                ("husc", "english-limits"),
                ("husc", "missing-time_ms"),
                ("husc", "no-samples"),
                ("laptrinhonline", "two-examples"),
                ("laptrinhonline", "comments"),
                ("laptrinhonline", "decomposed-labels"),
            ] {
                let root = Directory::new();
                write(
                    &root,
                    ".cpforge/layout.toml",
                    format!("schema=1\nlayout='{layout}'\n"),
                );
                let (doc, exchange) = fixture(site, name);
                let body_hash = format!("{:x}", Sha256::digest(&exchange.body));
                let reference = reference(&doc);
                let replay = Replay::new(vec![exchange]);
                let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
                let lock = WorkspaceLock::new(&root.0).unwrap();
                let cancel = CancelToken::new();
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
                let provenance = out.provenance.as_ref().unwrap();
                assert!(!provenance.from_cache);
                assert_eq!(provenance.body_sha256, body_hash);
                assert_eq!(provenance.url, reference.url);
                assert_eq!(provenance.final_url, reference.url);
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
                assert_eq!(cached.storage.outcome, "unchanged", "{cached:?}");
                assert!(cached.storage.txn.is_none());
                assert!(cached.provenance.as_ref().unwrap().from_cache);
                assert_eq!(cached.provenance.as_ref().unwrap().url, reference.url);
                assert_eq!(cached.provenance.as_ref().unwrap().final_url, reference.url);
                assert_eq!(cached.availability, out.availability);
                replay.assert_finished(http.dispatcher.wire_requests());
                clean(&root);
            }
        }
    });
}

#[test]
fn local_tls_server_creates_problem_records() {
    run_test(move || async move {
        for (site, name) in [
            ("atcoder", "canonical-publication"),
            ("cses", "several-examples"),
            ("dmoj", "ordinary"),
            ("husc", "ordinary"),
        ] {
            let root = Directory::new();
            let (doc, exchange) = fixture(site, name);
            let reference = reference(&doc);
            let target = reqwest::Url::parse(&reference.url).unwrap();
            let server = Server::start(vec![
                Reply::new(200)
                    .path(target.path())
                    .header("Content-Type", "text/html; charset=utf-8")
                    .body(exchange.body),
            ])
            .await;
            let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
            let lock = WorkspaceLock::new(&root.0).unwrap();
            let cancel = CancelToken::new();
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
            assert_eq!(http.dispatcher.wire_requests(), 1);
            let requests = server.finish(1).await;
            assert!(
                requests[0]
                    .text
                    .starts_with(&format!("GET {}", target.path()))
            );
        }
    });
}

#[test]
fn offline_first_fetch_uses_cached_provenance_and_current_creation_time() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("cses", "ordinary");
        let reference = reference(&doc);
        let replay = Replay::new(vec![exchange]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        let cancel = CancelToken::new();
        sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        // A cached response can predate the workspace's first problem fetch.
        let entry = http.entry_path(&reference.url);
        let bytes = fs::read(&entry).unwrap();
        let size = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        let mut header: DocumentMut = std::str::from_utf8(&bytes[4..4 + size])
            .unwrap()
            .parse()
            .unwrap();
        header["stored_at"] = toml_edit::value(1_700_000_000_000_i64);
        let header = header.to_string();
        let mut updated = u32::try_from(header.len()).unwrap().to_le_bytes().to_vec();
        updated.extend_from_slice(header.as_bytes());
        updated.extend_from_slice(&bytes[4 + size..]);
        fs::write(entry, updated).unwrap();
        http.offline = true;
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
        let provenance = out.provenance.as_ref().unwrap();
        assert!(provenance.from_cache);
        assert_eq!(provenance.fetched_at, "2023-11-14T22:13:20Z");
        assert_ne!(
            document(&root, "problems/cses-1/problem.toml")["problem"]["created_at"].as_str(),
            Some(provenance.fetched_at.as_str())
        );
        replay.assert_finished(http.dispatcher.wire_requests());
    });
}

#[test]
fn adapter_failure_and_offline_miss_publish_status_only() {
    run_test(move || async move {
        for (site, name) in [
            ("atcoder", "missing-statement"),
            ("cses", "empty-example"),
            ("dmoj", "missing-content-description"),
            ("dmoj", "no-pre"),
            ("laptrinhonline", "duplicate-statement"),
            ("laptrinhonline", "statement-not-direct-child"),
            ("laptrinhonline", "samples-65"),
            ("husc", "samples-65"),
            ("husc", "pre-inside-head"),
            ("husc", "pdf-only-script"),
        ] {
            let root = Directory::new();
            let (doc, exchange) = fixture(site, name);
            let reference = reference(&doc);
            let replay = Replay::new(vec![exchange]);
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
            let lock = WorkspaceLock::new(&root.0).unwrap();
            let cancel = CancelToken::new();
            let out = fetch::problem(
                &lock,
                &mut http,
                &reference,
                Language::English,
                TIME,
                &cancel,
            )
            .await;
            assert_eq!(out.storage.outcome, "failed");
            assert_eq!(
                Some(out.failure.unwrap().class),
                doc["expect"]["failure"].as_str()
            );
            assert!(out.storage.txn.is_none());
            let name = reference.identity.directory();
            assert!(!path(&root, &format!("problems/{name}")).exists());
            let fetch_dir = path(&root, &format!(".cpforge/fetch/{name}"));
            assert_eq!(fs::read_dir(fetch_dir).unwrap().count(), 1);
            assert_eq!(
                document(&root, &format!(".cpforge/fetch/{name}/status.toml"))["outcome"].as_str(),
                Some("failed")
            );
            replay.assert_finished(http.dispatcher.wire_requests());
            clean(&root);
        }
        let root = Directory::new();
        let (doc, _) = fixture("cses", "ordinary");
        let reference = reference(&doc);
        let replay = Replay::new(vec![]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        http.offline = true;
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
        assert_eq!(out.failure.unwrap().class, "offline_miss");
        assert!(out.storage.txn.is_none());
        replay.assert_finished(0);
        clean(&root);
    });
}

#[test]
fn occupied_problem_names_refuse_before_network_or_downloads() {
    run_test(move || async move {
        for occupant in ["local", "empty-directory", "file", "case-variant"] {
            let root = Directory::new();
            let (doc, _) = fixture("cses", "ordinary");
            let reference = reference(&doc);
            let replay = Replay::new(vec![]);
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
            match occupant {
                "local" => write(
                    &root,
                    "problems/cses-1/problem.toml",
                    b"schema=1\n[problem]\nid='local:cses-1'\n",
                ),
                "empty-directory" => fs::create_dir_all(path(&root, "problems/cses-1")).unwrap(),
                "file" => write(&root, "problems/cses-1", b"user content"),
                "case-variant" => write(
                    &root,
                    "problems/CSES-1/problem.toml",
                    b"schema=1\n[problem]\nid='cses:1'\n",
                ),
                _ => unreachable!(),
            }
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
            assert_eq!(out.storage.outcome, "refused", "{out:?}");
            assert!(out.storage.txn.is_none());
            assert!(out.failure.is_none());
            assert!(out.provenance.is_none());
            assert!(!path(&root, ".cpforge/downloads").exists());
            assert!(!path(&root, ".cpforge/staging").exists());
            assert!(!path(&root, "problems/cses-1/tests.toml").exists());
            if occupant == "file" {
                assert_eq!(
                    fs::read(path(&root, "problems/cses-1")).unwrap(),
                    b"user content"
                );
            }
            if occupant == "local" {
                assert_eq!(
                    document(&root, "problems/cses-1/problem.toml")["problem"]["id"].as_str(),
                    Some("local:cses-1")
                );
            }
            replay.assert_finished(http.dispatcher.wire_requests());
        }
    });
}

#[test]
fn first_download_into_bound_problem_preserves_unregistered_planned_names() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("cses", "ordinary");
        let reference = reference(&doc);
        let replay = Replay::new(vec![exchange]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        write(
            &root,
            "problems/cses-1/problem.toml",
            b"schema=1\n[problem]\nid='cses:1'\n",
        );
        write(
            &root,
            "problems/cses-1/tests/sample-1.in",
            b"unregistered user input",
        );
        // A key-equal entry of any type reserves the next stem as well.
        fs::create_dir(path(&root, "problems/cses-1/tests/SAMPLE-1.R2.ANS")).unwrap();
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
        assert_eq!(out.storage.outcome, "committed", "{out:?}");
        assert_eq!(
            fs::read(path(&root, "problems/cses-1/tests/sample-1.in")).unwrap(),
            b"unregistered user input"
        );
        let catalog = document(&root, "problems/cses-1/tests.toml");
        let entry = catalog["test"]
            .as_array_of_tables()
            .unwrap()
            .get(0)
            .unwrap();
        assert_eq!(entry["id"].as_str(), Some("sample-1.r3"));
        assert_eq!(entry["input"].as_str(), Some("tests/sample-1.r3.in"));
        assert_eq!(entry["answer"].as_str(), Some("tests/sample-1.r3.ans"));
        assert_eq!(
            fs::read(path(&root, "problems/cses-1/tests/sample-1.r3.in")).unwrap(),
            b"1 2\n"
        );
        assert_eq!(
            fs::read(path(&root, "problems/cses-1/tests/sample-1.r3.ans")).unwrap(),
            b"3\n"
        );
        let history = document(
            &root,
            &format!(
                ".cpforge/fetch/cses-1/txn-{}.toml",
                out.storage.txn.unwrap()
            ),
        );
        assert!(
            history["file"]
                .as_array_of_tables()
                .unwrap()
                .iter()
                .all(|f| f["path"].as_str().unwrap().contains("sample-1.r3."))
        );
        replay.assert_finished(http.dispatcher.wire_requests());
        clean(&root);
    });
}

#[test]
fn timus_cache_keys_include_the_problem_query() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("timus", "ordinary");
        let reference = reference(&doc);
        let Resolved::Problem(other) =
            sites::resolve("https://acm.timus.ru/problem.aspx?num=1001").unwrap()
        else {
            panic!("expected problem");
        };
        let replay = Replay::new(vec![exchange]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        assert_ne!(http.entry_path(&reference.url), http.entry_path(&other.url));
        let cancel = CancelToken::new();
        let fresh = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(fresh.provenance.url, reference.url);
        assert_eq!(fresh.provenance.final_url, reference.url);
        http.offline = true;
        let cached = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert!(cached.provenance.from_cache);
        assert_eq!(cached.provenance.url, reference.url);
        assert_eq!(cached.provenance.final_url, reference.url);
        assert_eq!(cached.parsed.samples, fresh.parsed.samples);
        let missing = sites::fetch_problem(&mut http, &other, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!(missing.class, "offline_miss");
        replay.assert_finished(http.dispatcher.wire_requests());
    });
}

#[test]
fn usaco_cache_keys_include_the_problem_query() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("usaco", "ordinary");
        let reference = reference(&doc);
        let Resolved::Problem(other) =
            sites::resolve("https://usaco.org/index.php?page=viewproblem2&cpid=1445").unwrap()
        else {
            panic!("expected problem");
        };
        let replay = Replay::new(vec![exchange]);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        assert_ne!(http.entry_path(&reference.url), http.entry_path(&other.url));
        let cancel = CancelToken::new();
        let fresh = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert_eq!(fresh.provenance.url, reference.url);
        assert_eq!(fresh.provenance.final_url, reference.url);
        http.offline = true;
        let cached = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        assert!(cached.provenance.from_cache);
        assert_eq!(cached.provenance.url, reference.url);
        assert_eq!(cached.provenance.final_url, reference.url);
        assert_eq!(cached.parsed.samples, fresh.parsed.samples);
        let missing = sites::fetch_problem(&mut http, &other, Language::English, &cancel)
            .await
            .unwrap_err();
        assert_eq!(missing.class, "offline_miss");
        replay.assert_finished(http.dispatcher.wire_requests());
    });
}
