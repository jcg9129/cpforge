//! Public synthetic cases and private excerpts share the schema and replay path.
mod contest_list_cases;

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
    fn new(base: &Path) -> Self {
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let path = base.join(format!(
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
        let expected = value.as_str().unwrap().as_bytes();
        assert_eq!(bytes.len(), expected.len(), "sample length");
        assert_eq!(
            Sha256::digest(bytes),
            Sha256::digest(expected),
            "sample hash"
        );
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
    assert_eq!(got.provenance.status, Some(*status));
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
async fn case(path: &Path, scratch: &Path) {
    let document: DocumentMut = fs::read_to_string(path.join("case.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let expected = &document["expect"];
    let directory = Directory::new(scratch);
    let mut exchanges = Vec::new();
    let mut final_response = None;
    let mut first_response = None;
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
        let body_name = exchange["body"].as_str().unwrap();
        assert!(
            !body_name.is_empty()
                && body_name.len() <= 100
                && body_name
                    .split('/')
                    .all(|part| !matches!(part, "" | "." | ".."))
                && body_name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b)),
            "invalid fixture body path"
        );
        let body = fs::read(path.join(body_name)).unwrap();
        final_response = Some((
            exchange["url"].as_str().unwrap().to_owned(),
            exchange["status"].as_integer().unwrap() as u16,
            format!("{:x}", Sha256::digest(&body)),
        ));
        if first_response.is_none() {
            first_response = final_response.clone();
        }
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
            method: reqwest::Method::from_bytes(
                exchange
                    .get("method")
                    .and_then(Item::as_str)
                    .unwrap_or("GET")
                    .as_bytes(),
            )
            .unwrap(),
            request_body: exchange
                .get("request_body")
                .and_then(Item::as_str)
                .unwrap_or("")
                .as_bytes()
                .to_vec(),
            request_language: exchange
                .get("request_language")
                .and_then(Item::as_str)
                .map(str::to_owned),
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
    let selection = document["selection"].as_str().unwrap();
    let reference = if selection == "contest_list" {
        None
    } else {
        match resolve(document["input"].as_str().unwrap()) {
            Ok(reference) => Some(reference),
            Err(error) => {
                assert!(result::<()>(expected, Err(error)).is_none());
                replay.assert_finished(0);
                return;
            }
        }
    };
    match (selection, reference) {
        ("contest_list", None) => {
            contest_list_cases::run(&document, &mut http.dispatcher, &cancel).await;
        }
        ("problem", Some(Resolved::Problem(p))) => {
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
                if p.identity.site().as_str() == "librarychecker" {
                    envelope(
                        expected,
                        &got,
                        &format!(
                            "https://v3.api.judge.yosupo.jp/problems/{}",
                            p.identity.native()
                        ),
                        &first_response,
                    );
                    if let Some(checker) = expected.get("checker").and_then(Item::as_str) {
                        assert_eq!(got.parsed.checker.as_deref(), Some(checker.as_bytes()));
                    } else {
                        assert!(got.parsed.checker.is_none());
                    }
                } else if matches!(
                    p.identity.site().as_str(),
                    "codechef" | "zerojudge" | "informatics"
                ) {
                    envelope(
                        expected,
                        &got,
                        &first_response.as_ref().unwrap().0,
                        &first_response,
                    );
                    assert!(got.parsed.checker.is_none());
                    assert!(got.parsed.attachment.is_none());
                } else if p.identity.site().as_str() == "loj" {
                    envelope(expected, &got, super::loj::API, &first_response);
                } else if p.identity.site().as_str() == "aoj" {
                    envelope(
                        expected,
                        &got,
                        &format!(
                            "https://judgeapi.u-aizu.ac.jp/resources/descriptions/en/{}",
                            p.identity.native()
                        ),
                        &first_response,
                    );
                } else if matches!(
                    p.identity.site().as_str(),
                    "qoj" | "uoj" | "ucup" | "eolymp" | "ojuz"
                ) || (p.identity.site().as_str() == "szkopul"
                    && !got.warnings.iter().any(|w| w == "statement_language{en}"))
                {
                    envelope(expected, &got, &p.url, &first_response);
                } else {
                    envelope(expected, &got, &p.url, &final_response);
                }
                if p.identity.site().as_str() == "ojuz" {
                    let attachment = expected
                        .get("attachment")
                        .and_then(Item::as_str)
                        .map(|file| fs::read(path.join(file)).unwrap());
                    assert_eq!(got.parsed.attachment, attachment);
                    assert!(got.parsed.checker.is_none());
                }
                let side = |key| {
                    expected
                        .get("io")
                        .and_then(|io| io.get(key))
                        .and_then(Item::as_str)
                };
                assert_eq!(
                    got.parsed.io,
                    Some(
                        crate::config::file_io::description(side("input"), side("output")).unwrap()
                    )
                );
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
                if expected.get("offline_miss").and_then(Item::as_bool) == Some(true) {
                    assert_eq!(
                        fetch_problem(&mut http, &p, language, &cancel)
                            .await
                            .unwrap_err()
                            .class,
                        "offline_miss"
                    );
                    replay.assert_finished(http.dispatcher.wire_requests());
                    return;
                }
                let cached = fetch_problem(&mut http, &p, language, &cancel)
                    .await
                    .unwrap();
                assert!(cached.provenance.from_cache);
                assert_eq!(cached.provenance.url, got.provenance.url);
                assert_eq!(cached.parsed.io, got.parsed.io);
                assert_eq!(cached.parsed.url, got.parsed.url);
                assert_eq!(cached.provenance.final_url, got.provenance.final_url);
                assert_eq!(cached.parsed.samples.len(), got.parsed.samples.len());
                for (cached, fresh) in cached.parsed.samples.iter().zip(&got.parsed.samples) {
                    for (cached, fresh) in cached.iter().zip(fresh) {
                        assert_eq!(cached.len(), fresh.len(), "cached sample length");
                        assert_eq!(
                            Sha256::digest(cached),
                            Sha256::digest(fresh),
                            "cached sample hash"
                        );
                    }
                }
                assert_eq!(cached.parsed.checker, got.parsed.checker);
                assert_eq!(cached.parsed.attachment, got.parsed.attachment);
                assert_eq!(cached.availability, got.availability);
                assert_eq!(cached.warnings, got.warnings);
            }
        }
        ("contest", Some(Resolved::Contest(c))) => {
            if let Some(got) = result(expected, fetch_contest(&mut http, &c, &cancel).await) {
                envelope(expected, &got, &c.url, &final_response);
                assert_eq!(got.parsed.identity, string(expected, "identity"));
                assert_eq!(got.parsed.url, string(expected, "url"));
                assert_eq!(
                    got.parsed.title.as_deref(),
                    expected.get("title").and_then(Item::as_str)
                );
                check_members(expected, &got.parsed.members);
                http.offline = true;
                let cached = fetch_contest(&mut http, &c, &cancel).await.unwrap();
                assert!(cached.provenance.from_cache);
                assert_eq!(cached.provenance.final_url, got.provenance.final_url);
                assert_eq!(cached.parsed.identity, got.parsed.identity);
                assert_eq!(cached.parsed.title, got.parsed.title);
                assert_eq!(cached.warnings, got.warnings);
                assert_eq!(cached.availability, got.availability);
                check_members(expected, &cached.parsed.members);
            }
        }
        ("section", Some(Resolved::Problem(p))) => {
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
        expected
            .get("failure")
            .or_else(|| expected.get("error"))
            .and_then(Item::as_str),
        Some("auth_required" | "challenge")
    ) {
        let host = match document["adapter"].as_str().unwrap() {
            "atcoder" => Host::AtCoder,
            "codeforces" => Host::Codeforces,
            "kattis" => Host::Kattis,
            "yukicoder" => Host::Yukicoder,
            "dmoj" => Host::Dmoj,
            "timus" => Host::Timus,
            "poj" => Host::Poj,
            "hackerearth" => Host::HackerEarth,
            "hackerrank" => Host::HackerRank,
            "algotester" => Host::Algotester,
            "infoarena" => Host::Infoarena,
            "dotcpp" => Host::Dotcpp,
            "koistudy" => Host::KoiStudy,
            "ecnu" => Host::Ecnu,
            "aceptaelreto" => Host::Aceptaelreto,
            "jutge" => Host::Jutge,
            "laptrinhonline" => Host::Laptrinhonline,
            "mcpt" => Host::Mcpt,
            "husc" => Host::Husc,
            "acmp" => Host::Acmp,
            "usaco" => Host::Usaco,
            "projecteuler" => Host::ProjectEuler,
            "qoj" => Host::Qoj,
            "ucup" => Host::Ucup,
            "uoj" => Host::Uoj,
            "loj" => Host::Loj,
            "luogu" => Host::Luogu,
            "quera" => Host::Quera,
            "szkopul" => Host::Szkopul,
            "boj" => Host::Boj,
            "spoj" => Host::Spoj,
            "eolymp" => Host::Eolymp,
            "ojuz" => Host::Ojuz,
            "tioj" => Host::Tioj,
            "ntucpc" => Host::Ntucpc,
            "nthu" => Host::Nthu,
            "toph" => Host::Toph,
            "matcom" => Host::Matcom,
            "nzoi" => Host::Nzoi,
            "codechef" => Host::CodeChef,
            "zerojudge" => Host::ZeroJudge,
            "informatics" => Host::Informatics,
            "aoj" => {
                if final_response
                    .as_ref()
                    .unwrap()
                    .0
                    .contains("judgedat.u-aizu.ac.jp")
                {
                    Host::AojSamples
                } else {
                    Host::AojDescriptions
                }
            }
            "librarychecker" => {
                if final_response
                    .as_ref()
                    .unwrap()
                    .0
                    .contains("storage.googleapis.com")
                {
                    Host::LibraryCheckerBucket
                } else {
                    Host::LibraryCheckerApi
                }
            }
            _ => Host::Cses,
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
/// Run alone in a child so a content-free panic hook never affects other tests.
/// The child also keeps cache/permit plaintext under the extracted corpus.
#[test]
#[ignore = "requires the separately delivered private corpus"]
fn sites_private() {
    let root = std::env::var_os("CPF_PRIVATE_SITE_FIXTURES")
        .map(PathBuf::from)
        .expect("CPF_PRIVATE_SITE_FIXTURES missing");
    let count = std::env::var_os("CPF_PRIVATE_SITE_COUNT")
        .map(PathBuf::from)
        .expect("CPF_PRIVATE_SITE_COUNT missing");
    assert!(
        root.is_absolute() && root.is_dir(),
        "private fixture directory missing"
    );
    if std::env::var_os("CPF_PRIVATE_SITE_CHILD").is_none() {
        match fs::remove_file(&count) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => panic!("private count reset failed"),
        }
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "sites::fixtures::sites_private",
                "--include-ignored",
                "--nocapture",
            ])
            .env("CPF_PRIVATE_SITE_CHILD", "1")
            .env("RUST_BACKTRACE", "0")
            .stdout(std::process::Stdio::null())
            // Only the synthetic self-test sets CPF_PRIVATE_SITE_DEBUG; real
            // private corpus runs keep the child content-free and silent.
            .stderr(if std::env::var_os("CPF_PRIVATE_SITE_DEBUG").is_some() {
                std::process::Stdio::inherit()
            } else {
                std::process::Stdio::null()
            })
            .status()
            .expect("private fixture child failed to start");
        assert!(status.success(), "private fixture case failed");
        return;
    }
    if std::env::var_os("CPF_PRIVATE_SITE_DEBUG").is_none() {
        std::panic::set_hook(Box::new(|_| eprintln!("private fixture case failed")));
    }
    let mut cases = Vec::new();
    for adapter in [
        "atcoder",
        "cses",
        "codeforces",
        "kattis",
        "yukicoder",
        "dmoj",
        "timus",
        "poj",
        "hackerearth",
        "hackerrank",
        "algotester",
        "infoarena",
        "dotcpp",
        "koistudy",
        "ecnu",
        "aceptaelreto",
        "jutge",
        "laptrinhonline",
        "mcpt",
        "husc",
        "acmp",
        "librarychecker",
        "projecteuler",
        "qoj",
        "ucup",
        "uoj",
        "usaco",
        "aoj",
        "loj",
        "luogu",
        "quera",
        "szkopul",
        "boj",
        "spoj",
        "eolymp",
        "ojuz",
        "tioj",
        "ntucpc",
        "nthu",
        "toph",
        "matcom",
        "nzoi",
        "codechef",
        "zerojudge",
        "informatics",
    ] {
        let directory = root.join(adapter);
        if !directory.exists() {
            continue;
        }
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            assert!(path.join("case.toml").is_file(), "private case missing");
            cases.push(path);
        }
    }
    cases.sort();
    assert!(!cases.is_empty(), "private corpus is empty");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    // A separate progress file is rewritten after every passed case, so a
    // failure leaves the number of cases that passed: its index in sorted order
    // names the failing case to whoever holds the corpus, without printing any
    // private path. The count file itself exists only after a full success.
    let progress = PathBuf::from(format!("{}.passed", count.display()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&progress)
        .unwrap();
    let mut record = |executed: usize| {
        use std::io::Seek;
        file.set_len(0).unwrap();
        file.seek(std::io::SeekFrom::Start(0)).unwrap();
        writeln!(file, "executed = {executed}").unwrap();
        file.flush().unwrap();
    };
    record(0);
    let mut executed = 0;
    runtime.block_on(async {
        for path in cases {
            eprintln!(
                "private site case {}",
                path.file_name().unwrap().to_str().unwrap()
            );
            tokio::time::timeout(Duration::from_secs(15), case(&path, &root))
                .await
                .expect("private site fixture real-time bound");
            executed += 1;
            record(executed);
        }
    });
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(count)
        .unwrap();
    writeln!(file, "executed = {executed}").unwrap();
}

#[tokio::test]
async fn synthetic_replay_cases() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sites");
    let mut cases = Vec::new();
    for adapter in [
        "atcoder",
        "cses",
        "codeforces",
        "kattis",
        "yukicoder",
        "dmoj",
        "timus",
        "poj",
        "hackerearth",
        "hackerrank",
        "algotester",
        "infoarena",
        "dotcpp",
        "koistudy",
        "ecnu",
        "aceptaelreto",
        "jutge",
        "laptrinhonline",
        "mcpt",
        "husc",
        "acmp",
        "librarychecker",
        "projecteuler",
        "qoj",
        "ucup",
        "uoj",
        "usaco",
        "aoj",
        "loj",
        "luogu",
        "quera",
        "szkopul",
        "boj",
        "spoj",
        "eolymp",
        "ojuz",
        "tioj",
        "ntucpc",
        "nthu",
        "toph",
        "matcom",
        "nzoi",
        "codechef",
        "zerojudge",
        "informatics",
    ] {
        for entry in fs::read_dir(root.join(adapter)).unwrap() {
            cases.push(entry.unwrap().path());
        }
    }
    cases.sort();
    assert!(cases.len() >= 45);
    let scratch = std::env::current_dir().unwrap();
    for path in cases {
        eprintln!("site fixture {}", path.display());
        tokio::time::timeout(Duration::from_secs(15), case(&path, &scratch))
            .await
            .expect("site fixture real-time bound");
    }
}

#[test]
fn private_harness_with_synthetic_cases() {
    let directory = Directory::new(&std::env::current_dir().unwrap());
    let root = directory.0.join("corpus");
    let count = directory.0.join("count.toml");
    let public = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sites");
    for (adapter, name) in [
        ("atcoder", "modern-english"),
        ("atcoder", "contest-list"),
        ("atcoder", "contest-list-archive"),
        ("cses", "ordinary"),
        ("codeforces", "ordinary"),
        ("codeforces", "contest-list"),
        ("codeforces", "contest-list-gym"),
        ("codeforces", "contest-list-failed"),
        ("kattis", "ordinary"),
        ("yukicoder", "ordinary"),
        ("dmoj", "ordinary"),
        ("timus", "ordinary"),
        ("poj", "ordinary"),
        ("hackerearth", "ordinary"),
        ("hackerrank", "stdin-function"),
        ("algotester", "ordinary"),
        ("infoarena", "ordinary"),
        ("dotcpp", "ordinary"),
        ("koistudy", "ordinary"),
        ("ecnu", "ordinary"),
        ("aceptaelreto", "ordinary"),
        ("jutge", "ordinary"),
        ("laptrinhonline", "ordinary"),
        ("mcpt", "comments"),
        ("husc", "ordinary"),
        ("acmp", "ordinary"),
        ("librarychecker", "ordinary"),
        ("projecteuler", "ordinary"),
        ("qoj", "ordinary"),
        ("ucup", "ordinary"),
        ("uoj", "ordinary"),
        ("usaco", "ordinary"),
        ("aoj", "ordinary"),
        ("loj", "ordinary"),
        ("luogu", "ordinary"),
        ("quera", "ordinary"),
        ("szkopul", "ordinary"),
        ("boj", "ordinary"),
        ("spoj", "ordinary"),
        ("eolymp", "ordinary"),
        ("ojuz", "plain-pairs"),
        ("tioj", "ordinary"),
        ("ntucpc", "ordinary"),
        ("nthu", "ordinary"),
        ("toph", "limit-spellings"),
        ("matcom", "no-gpp"),
        ("nzoi", "ordinary"),
        ("codechef", "ordinary"),
        ("zerojudge", "ordinary"),
        ("informatics", "ordinary"),
    ] {
        let target = root.join(adapter).join(name);
        fs::create_dir_all(&target).unwrap();
        for file in fs::read_dir(public.join(adapter).join(name)).unwrap() {
            let file = file.unwrap();
            fs::copy(file.path(), target.join(file.file_name())).unwrap();
        }
        fs::write(
            target.join("provenance.toml"),
            "source_url = 'https://example.invalid/synthetic'\nretrieval_date = '2026-12-07'\nstripped = 'synthetic'\nreview_date = '2026-12-07'\n",
        )
        .unwrap();
    }
    // Debug output is only for the success run; the privacy checks below
    // must see the child exactly as a real private corpus run would.
    let run = |with_directory: bool, debug: bool| {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "sites::fixtures::sites_private",
                "--include-ignored",
                "--nocapture",
            ])
            .env_remove("CPF_PRIVATE_SITE_CHILD")
            .env_remove("CPF_PRIVATE_SITE_FIXTURES")
            .env("CPF_PRIVATE_SITE_COUNT", &count)
            .env_remove("CPF_PRIVATE_SITE_DEBUG")
            .env("RUST_BACKTRACE", "0");
        if debug {
            command.env("CPF_PRIVATE_SITE_DEBUG", "1");
        }
        if with_directory {
            command.env("CPF_PRIVATE_SITE_FIXTURES", &root);
        }
        command.output().unwrap()
    };
    let missing = run(false, false);
    assert!(!missing.status.success(), "absent corpus must fail");
    assert!(!count.exists());
    let success = run(true, true);
    assert!(
        success.status.success(),
        "synthetic private corpus failed: {}",
        String::from_utf8_lossy(&success.stderr)
    );
    assert_eq!(fs::read_to_string(&count).unwrap(), "executed = 50\n");

    // An invalid TOML diagnostic normally contains its source. The private
    // process must suppress it and leave no stale success count behind.
    const MARKER: &str = "PRIVATE_PLAINTEXT_SENTINEL_5c8d9a";
    let case = root
        .join("atcoder")
        .join("modern-english")
        .join("case.toml");
    fs::write(case, format!("[[{MARKER}\n")).unwrap();
    let failure = run(true, false);
    assert!(!failure.status.success());
    assert!(!count.exists(), "a failed run must not retain a count");
    for output in [&failure.stdout, &failure.stderr] {
        assert!(
            !output
                .windows(MARKER.len())
                .any(|part| part == MARKER.as_bytes()),
            "private diagnostic exposed fixture content"
        );
    }
}

#[test]
fn url_resolution() {
    for (url, id, canonical) in [
        (
            "http://ACM.CS.NTHU.EDU.TW/problem/1001?x=1#s",
            "nthu:1001",
            "https://acm.cs.nthu.edu.tw/problem/1001/",
        ),
        (
            "http://OJ.NTUCPC.ORG/contests/12/problems/1001/?x=1#s",
            "ntucpc:1001",
            "https://oj.ntucpc.org/problems/1001",
        ),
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
