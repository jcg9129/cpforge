//! Public synthetic cases use the same schema and transport as later excerpts.
use super::*;
use crate::{
    http::{
        cache::CachedDispatcher,
        dispatcher::Dispatcher,
        permit::{Host, PermitStore, TestTiming, Timing},
        test_hooks::{Exchange, Replay, Transport},
    },
    supervisor::CancelToken,
};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use toml_edit::{DocumentMut, Item};

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let path = std::env::current_dir().unwrap().join(format!(
            ".cpf-test-sites-{:032x}",
            u128::from_le_bytes(random)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn string<'a>(item: &'a Item, key: &str) -> &'a str {
    item[key].as_str().unwrap()
}
fn strings(item: &Item) -> Vec<&str> {
    item.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect()
}
fn fingerprint(item: &Item, prefix: &str, bytes: &[u8]) {
    if let Some(value) = item.get(prefix) {
        assert_eq!(bytes, value.as_str().unwrap().as_bytes());
    } else {
        assert_eq!(
            item[format!("{prefix}_len").as_str()].as_integer().unwrap() as usize,
            bytes.len()
        );
        assert_eq!(
            string(item, &format!("{prefix}_sha256")),
            format!("{:x}", Sha256::digest(bytes))
        );
    }
}
fn result<T: std::fmt::Debug>(
    expected: &Item,
    result: Result<Fetched<T>, crate::http::Failure>,
) -> Option<Fetched<T>> {
    if let Some(class) = expected.get("failure") {
        let failure = result.unwrap_err();
        assert_eq!(failure.class, class.as_str().unwrap());
        if let Some(reason) = expected.get("reason") {
            assert_eq!(failure.reason, reason.as_str().unwrap());
        }
        None
    } else {
        Some(result.unwrap())
    }
}
fn envelope<T>(
    expected: &Item,
    got: &Fetched<T>,
    url: &str,
    response: &Option<(String, u16, String)>,
) {
    assert_eq!(got.provenance.url, url);
    assert!(!got.provenance.from_cache);
    assert_eq!(got.provenance.fetched_at.len(), 20);
    let (final_url, status, hash) = response.as_ref().unwrap();
    assert_eq!(&got.provenance.final_url, final_url);
    assert_eq!(&got.provenance.status, status);
    assert_eq!(&got.provenance.body_sha256, hash);
    assert_eq!(got.warnings, strings(&expected["warnings"]));
    let a = &expected["availability"];
    assert_eq!(
        got.availability,
        Availability {
            title: a["title"].as_bool().unwrap(),
            kind: a["kind"].as_bool().unwrap(),
            time_ms: a["time_ms"].as_bool().unwrap(),
            memory_bytes: a["memory_bytes"].as_bool().unwrap()
        }
    );
}
async fn case(path: &Path) {
    let document: DocumentMut = fs::read_to_string(path.join("case.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let expected = &document["expect"];
    let directory = Directory::new();
    let mut exchanges = Vec::new();
    let mut final_response = None;
    for exchange in document
        .get("exchange")
        .and_then(Item::as_array_of_tables)
        .into_iter()
        .flat_map(|tables| tables.iter())
    {
        let mut headers = HeaderMap::new();
        for header in exchange["headers"].as_array().unwrap() {
            let header = header.as_array().unwrap();
            headers.append(
                HeaderName::from_bytes(header.get(0).unwrap().as_str().unwrap().as_bytes())
                    .unwrap(),
                HeaderValue::from_str(header.get(1).unwrap().as_str().unwrap()).unwrap(),
            );
        }
        let body = fs::read(path.join(exchange["body"].as_str().unwrap())).unwrap();
        final_response = Some((
            exchange["url"].as_str().unwrap().to_owned(),
            exchange["status"].as_integer().unwrap() as u16,
            format!("{:x}", Sha256::digest(&body)),
        ));
        let body = match exchange["body_encoding"].as_str().unwrap() {
            "identity" => body,
            "gzip" => {
                let mut encoder =
                    flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                encoder.write_all(&body).unwrap();
                encoder.finish().unwrap()
            }
            "br" => body, // An unsupported encoding body is deliberately opaque.
            other => panic!("unknown fixture encoding {other}"),
        };
        exchanges.push(Exchange {
            url: exchange["url"].as_str().unwrap().into(),
            conditional: exchange["conditional"].as_bool().unwrap(),
            status: exchange["status"].as_integer().unwrap() as u16,
            headers,
            body,
        });
    }
    let replay = Replay::new(exchanges);
    let dispatcher = Dispatcher::new(PermitStore::new(
        directory.0.clone(),
        Timing {
            test: TestTiming {
                divisor: 10,
                ..TestTiming::default()
            },
        },
    ))
    .with_test_transport(Transport::replay(replay.clone()).unwrap());
    let mut http = CachedDispatcher::new(directory.0.clone(), dispatcher, false);
    let cancel = CancelToken::new();
    let reference = match resolve(document["input"].as_str().unwrap()) {
        Ok(reference) => reference,
        Err(error) => {
            assert!(result::<()>(expected, Err(error)).is_none());
            replay.assert_finished(0);
            return;
        }
    };
    let selection = document["selection"].as_str().unwrap();
    match (selection, reference) {
        ("problem", Resolved::Problem(p)) => {
            assert_eq!(
                p.identity.site().as_str(),
                document["adapter"].as_str().unwrap()
            );
            let language = if document.get("language").and_then(Item::as_str) == Some("ja") {
                atcoder::Language::Japanese
            } else {
                atcoder::Language::English
            };
            if let Some(got) = result(
                expected,
                fetch_problem(&mut http, &p, language, &cancel).await,
            ) {
                envelope(expected, &got, &p.url, &final_response);
                assert_eq!(got.parsed.identity, string(expected, "identity"));
                assert_eq!(got.parsed.url, string(expected, "url"));
                assert_eq!(
                    got.parsed.title.as_deref(),
                    expected.get("title").and_then(Item::as_str)
                );
                assert_eq!(
                    got.parsed.kind.as_deref(),
                    expected.get("kind").and_then(Item::as_str)
                );
                assert_eq!(
                    got.parsed.time_ms,
                    expected["limits"].get("time_ms").and_then(Item::as_integer)
                );
                assert_eq!(
                    got.parsed.memory_bytes,
                    expected["limits"]
                        .get("memory_bytes")
                        .and_then(Item::as_integer)
                );
                let pairs = expected["samples"].as_array().unwrap();
                assert_eq!(got.parsed.samples.len(), pairs.len());
                for (pair, bytes) in pairs.iter().zip(&got.parsed.samples) {
                    let pair: DocumentMut = format!("pair = {pair}").parse().unwrap();
                    fingerprint(&pair["pair"], "input", &bytes[0]);
                    fingerprint(&pair["pair"], "answer", &bytes[1]);
                }
                assert_eq!(got.parsed.fetched_at, got.provenance.fetched_at);
                http.offline = true;
                let cached = fetch_problem(&mut http, &p, language, &cancel)
                    .await
                    .unwrap();
                assert!(cached.provenance.from_cache);
                assert_eq!(cached.provenance.final_url, got.provenance.final_url);
                assert_eq!(cached.parsed.samples, got.parsed.samples);
                assert_eq!(cached.availability, got.availability);
                assert_eq!(cached.warnings, got.warnings);
            }
        }
        ("contest", Resolved::Contest(c)) => {
            if let Some(got) = result(expected, fetch_contest(&mut http, &c, &cancel).await) {
                envelope(expected, &got, &c.url, &final_response);
                assert_eq!(got.parsed.identity, string(expected, "identity"));
                assert_eq!(got.parsed.url, string(expected, "url"));
                assert_eq!(
                    got.parsed.title.as_deref(),
                    expected.get("title").and_then(Item::as_str)
                );
                check_members(expected, &got.parsed.members);
            }
        }
        ("section", Resolved::Problem(p)) => {
            if let Some(got) = result(
                expected,
                fetch_section(&mut http, &SectionRef { task: Some(p) }, &cancel).await,
            ) {
                envelope(
                    expected,
                    &got,
                    "https://cses.fi/problemset/",
                    &final_response,
                );
                assert_eq!(got.parsed.site, "cses");
                assert_eq!(got.parsed.section, string(expected, "section"));
                check_members(expected, &got.parsed.members);
            }
        }
        other => panic!("bad fixture selection {other:?}"),
    }
    replay.assert_finished(http.dispatcher.wire_requests());
    if matches!(
        expected.get("failure").and_then(Item::as_str),
        Some("auth_required" | "challenge")
    ) {
        let host = if document["adapter"].as_str() == Some("atcoder") {
            Host::AtCoder
        } else {
            Host::Cses
        };
        let state: DocumentMut = fs::read_to_string(
            directory
                .0
                .join("http")
                .join(format!("{}.next", host.name())),
        )
        .unwrap()
        .parse()
        .unwrap();
        assert!(state["next_allowed_at_ms"].as_integer().is_some());
    }
}
fn check_members(expected: &Item, members: &[Member]) {
    if members.len() > 50 {
        assert_eq!(
            select_members(members, &[]).unwrap_err(),
            SelectionFailure::TooLarge(members.len())
        );
    } else {
        assert_eq!(select_members(members, &[]).unwrap().len(), members.len());
    }
    assert!(matches!(
        select_members(members, &["absent".into()]),
        Err(SelectionFailure::UnknownLabel(_))
    ));
    if let Some(first) = members.first() {
        let only = std::slice::from_ref(&first.label);
        assert_eq!(select_members(members, only).unwrap()[0].label, first.label);
    }

    let rows = expected["members"].as_array().unwrap();
    assert_eq!(rows.len(), members.len());
    for (row, member) in rows.iter().zip(members) {
        let row = row.as_array().unwrap();
        assert_eq!(member.label, row.get(0).unwrap().as_str().unwrap());
        assert_eq!(
            member.problem.identity.to_string(),
            row.get(1).unwrap().as_str().unwrap()
        );
    }
}
#[tokio::test]
async fn synthetic_replay_cases() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sites");
    let mut cases = Vec::new();
    for adapter in ["atcoder", "cses"] {
        for entry in fs::read_dir(root.join(adapter)).unwrap() {
            cases.push(entry.unwrap().path());
        }
    }
    cases.sort();
    assert!(cases.len() >= 40);
    for path in cases {
        eprintln!("site fixture {}", path.display());
        tokio::time::timeout(Duration::from_secs(15), case(&path))
            .await
            .expect("site fixture real-time bound");
    }
}

#[test]
fn url_resolution() {
    for (url, id, canonical) in [
        (
            "http://atcoder.jp/contests/abc400/tasks/abc400_a/?lang=ja#x",
            "atcoder:abc400_a",
            "https://atcoder.jp/contests/abc400/tasks/abc400_a",
        ),
        (
            "https://cses.fi/problemset/view/123/",
            "cses:123",
            "https://cses.fi/problemset/task/123",
        ),
        (
            "https://cses.fi/problemset/task/123/",
            "cses:123",
            "https://cses.fi/problemset/task/123",
        ),
    ] {
        let Resolved::Problem(p) = resolve(url).unwrap() else {
            panic!("problem");
        };
        assert_eq!(p.identity.to_string(), id);
        assert_eq!(p.url, canonical);
        assert_eq!(p.identity.directory().as_str(), id.replace(':', "-"));
    }
    for url in [
        "https://atcoder.jp/contests/abc400",
        "https://atcoder.jp/contests/abc400/tasks/",
    ] {
        assert!(matches!(resolve(url), Ok(Resolved::Contest(_))));
    }
    for url in [
        "https://cses.fi/problemset/",
        "https://cses.fi/problemset/list",
    ] {
        assert!(matches!(resolve(url), Ok(Resolved::Section(_))));
    }
    for url in [
        "https://cses.fi/contest/1",
        "https://cses.fi/problemset/task/01",
        "https://cses.fi/problemset/task/0",
        "https://cses.fi/problemset/task/12345678",
        "https://atcoder.jp/contests/ABC/tasks/abc_a",
        "https://elsewhere.invalid/problemset/task/1",
        "ftp://cses.fi/problemset/task/1",
        "https://cses.fi:444/problemset/task/1",
    ] {
        assert_eq!(resolve(url).unwrap_err().class, "unsupported");
    }
    for authority in ["user@", "@", "user:password@"] {
        assert_eq!(
            resolve(&format!("https://{authority}cses.fi/problemset/task/1"))
                .unwrap_err()
                .reason,
            "userinfo"
        );
    }
}
