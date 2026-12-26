//! Server-observed dispatcher and durable permit conformance.
use super::{
    Failure,
    body::{DECODED_CAP, WIRE_CAP},
    dispatcher::{Dispatcher, Policy, Response},
    permit::{Host, PermitStore, TestTiming, Timing},
    server::{self, Reply, Server},
    test_hooks::{Exchange, Replay, Transport},
};
use crate::supervisor::CancelToken;
use reqwest::{Url, header::HeaderMap};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

mod cache;
mod fetch;
mod permits;
mod processes;

struct Identity;
impl Policy for Identity {
    fn redirect(&self, target: &Url) -> Result<(), Failure> {
        match target.path() {
            "/login" => Err(Failure::classified("auth_required")),
            "/other-task" => Err(Failure {
                class: "unrecognized",
                reason: "redirect",
                retry_at_ms: None,
                http_status: None,
            }),
            _ => Ok(()),
        }
    }
    fn body(&self, _: u16, _: &HeaderMap, bytes: &[u8]) -> Result<(), Failure> {
        match bytes {
            b"challenge" => Err(Failure::classified("challenge")),
            b"login" => Err(Failure::classified("auth_required")),
            _ => Ok(()),
        }
    }
}
struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let path = std::env::current_dir().unwrap().join(format!(
            ".cpf-test-http-{:032x}",
            u128::from_le_bytes(random)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn state(&self, host: Host) -> toml_edit::DocumentMut {
        fs::read_to_string(self.0.join("http").join(format!("{}.next", host.name())))
            .unwrap()
            .parse()
            .unwrap()
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
fn timing() -> Timing {
    Timing {
        test: TestTiming {
            divisor: 10,
            ..TestTiming::default()
        },
    }
}
fn refused_address() -> std::net::SocketAddr {
    // Close a listening socket before connecting. A socket kept bound without
    // listening can silently drop SYNs on macOS instead of refusing them.
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    address
}
fn number(doc: &toml_edit::DocumentMut, key: &str) -> u64 {
    doc[key].as_integer().unwrap() as u64
}
fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}
fn fields(wire: &[u8], name: usize, comment: usize) -> Vec<u8> {
    let mut header = wire[..10].to_vec();
    header[3] = 4 | 8 | 16 | 2;
    header.extend_from_slice(&u16::MAX.to_le_bytes());
    header.resize(header.len() + usize::from(u16::MAX), b'e');
    header.resize(header.len() + name, b'n');
    header.push(0);
    header.resize(header.len() + comment, b'c');
    header.push(0);
    let mut crc = flate2::Crc::new();
    crc.update(&header);
    header.extend_from_slice(&(crc.sum() as u16).to_le_bytes());
    header.extend_from_slice(&wire[10..]);
    header
}
type Samples = Arc<Mutex<Vec<BTreeMap<String, u64>>>>;
struct Fixture {
    directory: Directory,
    dispatcher: Dispatcher,
    samples: Samples,
}
impl Fixture {
    fn new(address: std::net::SocketAddr) -> Self {
        Self::with_timing(address, timing())
    }
    fn with_timing(address: std::net::SocketAddr, mut timing: Timing) -> Self {
        let directory = Directory::new();
        let samples: Samples = Arc::default();
        let recorded = samples.clone();
        timing.test.record = Some(Arc::new(move |name, at| {
            let mut samples = recorded.lock().unwrap();
            if name == "http.t_start" {
                samples.push(BTreeMap::new());
            }
            if let Some(attempt) = samples.last_mut() {
                attempt.insert(name.to_owned(), at);
            }
        }));
        let transport = Transport::server(address, &timing).unwrap();
        let dispatcher = Dispatcher::new(PermitStore::new(directory.0.clone(), timing))
            .with_test_transport(transport);
        Self {
            directory,
            dispatcher,
            samples,
        }
    }
    async fn get(&mut self) -> Result<Response, Failure> {
        self.at(Host::Cses, "/task/1").await
    }
    async fn at(&mut self, host: Host, path: &str) -> Result<Response, Failure> {
        let cancel = CancelToken::new();
        tokio::time::timeout(
            Duration::from_secs(60),
            self.dispatcher.get(
                host,
                &format!("https://{}{path}", host.name()),
                &Identity,
                None,
                &cancel,
            ),
        )
        .await
        .expect("dispatcher watchdog")
    }
    fn expiry(&self, term: Option<(&str, u64)>) -> u64 {
        let samples = self.samples.lock().unwrap();
        let last = samples.last().unwrap();
        let mut expiry =
            last["http.t_wo"] + self.dispatcher.permits.timing.ms(Host::Cses.spacing_ms());
        if let Some((instant, milliseconds)) = term {
            expiry = expiry.max(last[instant] + milliseconds);
        }
        let state = self.directory.state(Host::Cses);
        assert!(state.get("pending").is_none());
        assert_eq!(number(&state, "written_at_ms"), last["http.t_wo"]);
        assert_eq!(
            number(&state, "next_allowed_at_ms"),
            expiry,
            "durable expiry formula"
        );
        expiry
    }
}
fn class(
    result: &Result<Response, Failure>,
    expected: (&str, &str),
    dispatcher: &Dispatcher,
    server: &Server,
) {
    class_traced(result, expected, dispatcher, Some(server));
}
/// `class` for rows without a fixture server (no server trace to print).
fn class_traced(
    result: &Result<Response, Failure>,
    expected: (&str, &str),
    dispatcher: &Dispatcher,
    server: Option<&Server>,
) {
    let actual = match result {
        Ok(_) => ("success", ""),
        Err(error) => (error.class, error.reason),
    };
    assert_eq!(
        actual,
        expected,
        "client attempts (body_received and full error_sources): {:#?}\nserver trace (body_written and response_error): {}",
        dispatcher.permits.timing.test.diagnostics,
        server.map_or_else(
            || "(no fixture server)".to_owned(),
            |server| format!("{:#?}", server.trace.lock().unwrap()),
        ),
    );
}
async fn outcome(replies: Vec<Reply>, expected: (&str, &str), term: Option<(&str, u64)>) {
    let count = replies.len();
    let server = Server::start(replies).await;
    let mut fixture = Fixture::new(server.address);
    let result = fixture.get().await;
    class(&result, expected, &fixture.dispatcher, &server);
    assert_eq!(fixture.dispatcher.wire_requests() as usize, count);
    let expiry = fixture.expiry(term);
    if let Err(error) = result {
        if error.class == "rate_limited" {
            assert_eq!(error.retry_at_ms, Some(expiry));
        }
    }
    let requests = server.finish(count).await;
    let samples = fixture.samples.lock().unwrap();
    for (index, pair) in requests.windows(2).enumerate() {
        assert!(
            pair[1].arrival + 20 >= samples[index]["http.t_end"] + 100,
            "permit spacing"
        );
        assert_ne!(pair[0].connection, pair[1].connection, "connection reuse");
        assert!(pair[1].text.starts_with("GET "));
    }
}

#[tokio::test]
async fn si_2_01_five_redirects() {
    let mut replies: Vec<_> = (0..5)
        .map(|i| {
            Reply::new([301, 302, 303, 307, 308][i])
                .header("Location", &format!("/hop/{}", i + 1))
                .path(if i == 0 {
                    "/task/1"
                } else {
                    ["", "/hop/1", "/hop/2", "/hop/3", "/hop/4"][i]
                })
        })
        .collect();
    replies.push(Reply::new(200).path("/hop/5"));
    let server = Server::start(replies).await;
    let mut fixture = Fixture::new(server.address);
    let result = fixture.get().await.unwrap();
    assert_eq!(result.final_url.as_str(), "https://cses.fi/hop/5");
    assert_eq!((result.wire_requests, result.hops), (6, 5));
    server.finish(6).await;
}
#[tokio::test]
async fn si_2_02_six_redirects() {
    outcome(
        vec![Reply::new(302).header("Location", "/again"); 6],
        ("network", "too_many_redirects"),
        None,
    )
    .await;
}
#[tokio::test]
async fn si_2_03_offsite() {
    let other = Server::start(vec![]).await;
    outcome(
        vec![Reply::new(302).header("Location", "https://other.test/task/1")],
        ("network", "redirect_offsite"),
        None,
    )
    .await;
    assert_eq!(other.trace.lock().unwrap().connections, 0);
    other.finish(0).await;
}
#[tokio::test]
async fn si_2_04_plaintext_redirect() {
    outcome(
        vec![Reply::new(302).header("Location", "http://cses.fi/task/1")],
        ("network", "redirect_offsite"),
        None,
    )
    .await;
}
#[tokio::test]
async fn si_2_05_login_redirect() {
    outcome(
        vec![Reply::new(302).header("Location", "/login")],
        ("auth_required", ""),
        None,
    )
    .await;
}
#[tokio::test]
async fn si_2_06_identity_redirect_policy() {
    for host in [
        Host::Cses,
        Host::AtCoder,
        Host::Codeforces,
        Host::Kattis,
        Host::Yukicoder,
        Host::Dmoj,
        Host::Laptrinhonline,
        Host::Mcpt,
        Host::Husc,
        Host::Timus,
        Host::Acmp,
        Host::Qoj,
        Host::Ucup,
        Host::Uoj,
        Host::Usaco,
        Host::Loj,
        Host::Luogu,
        Host::Quera,
        Host::Szkopul,
        Host::Boj,
        Host::Dotcpp,
        Host::Infoarena,
        Host::Ecnu,
        Host::Aceptaelreto,
        Host::Jutge,
        Host::Spoj,
        Host::HackerEarth,
        Host::HackerRank,
        Host::Tioj,
        Host::Ntucpc,
        Host::Nthu,
        Host::Toph,
        Host::Matcom,
        Host::Nzoi,
        Host::CodeChef,
        Host::ZeroJudge,
        Host::Eolymp,
        Host::EolympContent,
        Host::Ojuz,
        Host::OjuzStatic,
        Host::AojDescriptions,
        Host::AojSamples,
    ] {
        let server = Server::start(vec![Reply::new(302).header("Location", "/other-task")]).await;
        let mut fixture = Fixture::new(server.address);
        class(
            &fixture.at(host, "/task/1").await,
            ("unrecognized", "redirect"),
            &fixture.dispatcher,
            &server,
        );
        server.finish(1).await;
    }
}
#[tokio::test]
async fn si_2_07_alias_redirect_policy() {
    let target = "/contests/old/tasks/abc001_a";
    let server = Server::start(vec![
        Reply::new(302).header("Location", target),
        Reply::new(200).path(target),
    ])
    .await;
    let mut fixture = Fixture::new(server.address);
    let result = fixture
        .at(Host::AtCoder, "/contests/new/tasks/abc001_a")
        .await
        .unwrap();
    assert_eq!(result.final_url.path(), target);
    server.finish(2).await;
}
#[tokio::test]
async fn si_2_08_missing_location() {
    outcome(vec![Reply::new(302)], ("network", "protocol"), None).await;
}
#[tokio::test]
async fn si_2_09_no_hidden_replay() {
    let mut reply = Reply::new(200);
    reply.close = true;
    outcome(
        vec![reply; 3],
        ("network", "transport"),
        Some(("http.t_end", 800)),
    )
    .await;
}
#[tokio::test]
async fn si_2_10_oversized_length() {
    let mut reply = Reply::new(200);
    reply.declared_length = Some(WIRE_CAP + 1);
    reply.chunk_delay = Duration::from_millis(100);
    reply.body = vec![0; 1024 * 1024];
    let server = Server::start(vec![reply]).await;
    let mut fixture = Fixture::new(server.address);
    class(
        &fixture.get().await,
        ("network", "too_large_wire"),
        &fixture.dispatcher,
        &server,
    );
    assert!(server.finish(1).await[0].body_written <= 64 * 1024);
}
#[tokio::test]
async fn si_2_11_chunked_wire_overflow() {
    let mut reply = Reply::new(200).body(vec![0; WIRE_CAP + 1]);
    reply.chunked = true;
    outcome(vec![reply], ("network", "too_large_wire"), None).await;
}
#[tokio::test]
async fn si_2_12_identity_exact_cap() {
    let server = Server::start(vec![Reply::new(200).body(vec![b'x'; DECODED_CAP])]).await;
    let mut fixture = Fixture::new(server.address);
    let response = fixture.get().await.unwrap();
    assert_eq!(response.body.len(), DECODED_CAP);
    assert!(response.body.iter().all(|byte| *byte == b'x'));
    server.finish(1).await;
}
#[tokio::test]
async fn si_2_13_empty_members_wire_overflow() {
    let empty = fields(&gzip(b""), 0, 0);
    let mut body = empty.repeat(WIRE_CAP / empty.len() + 1);
    body.truncate(WIRE_CAP + 1);
    let mut reply = Reply::new(200)
        .header("Content-Encoding", "gzip")
        .body(body);
    reply.chunked = true;
    let server = Server::start(vec![reply]).await;
    // Like SI-2.18, the decoding work is unscaled. In this row almost all
    // 8 MiB are optional gzip header bytes, each checked by the decoder.
    // A scaled timeout retries against an exhausted one-reply script and the
    // last attempt then reports transport, hiding the initial timeout.
    let mut fixture = Fixture::with_timing(server.address, Timing::default());
    let result = fixture.get().await;
    class(
        &result,
        ("network", "too_large_wire"),
        &fixture.dispatcher,
        &server,
    );
    assert_eq!(fixture.dispatcher.wire_requests(), 1);
    fixture.expiry(None);
    {
        let diagnostics = &fixture.dispatcher.permits.timing.test.diagnostics;
        let attempts = diagnostics.0.lock().unwrap();
        assert_eq!(attempts.len(), 1);
        assert_eq!(attempts[0].body_received, WIRE_CAP + 1);
        assert!(attempts[0].error_sources.is_empty());
    }
    assert_eq!(server.finish(1).await[0].body_written, WIRE_CAP + 1);
}
#[tokio::test]
async fn si_2_14_gzip_bomb() {
    let wire = gzip(&vec![0; DECODED_CAP + 1]);
    assert!(wire.len() <= 64 * 1024);
    outcome(
        vec![
            Reply::new(200)
                .header("Content-Encoding", "gzip")
                .body(wire),
        ],
        ("network", "too_large_decoded"),
        None,
    )
    .await;
}
#[tokio::test]
async fn si_2_15_gzip_exact_cap() {
    let server = Server::start(vec![
        Reply::new(200)
            .header("Content-Encoding", "x-gzip")
            .body(gzip(&vec![b'x'; DECODED_CAP])),
    ])
    .await;
    let mut fixture = Fixture::new(server.address);
    let response = fixture.get().await.unwrap();
    assert_eq!(response.body.len(), DECODED_CAP);
    assert!(response.body.iter().all(|byte| *byte == b'x'));
    server.finish(1).await;
}
#[tokio::test]
async fn si_2_16_maximal_gzip_fields() {
    let server = Server::start(vec![
        Reply::new(200)
            .header("Content-Encoding", "gzip")
            .body(fields(&gzip(b"x"), 1024, 1024)),
    ])
    .await;
    let mut fixture = Fixture::new(server.address);
    assert_eq!(fixture.get().await.unwrap().body, b"x");
    server.finish(1).await;
}
#[tokio::test]
async fn si_2_17_bad_gzip_fields() {
    let wire = gzip(b"x");
    let mut cases = vec![fields(&wire, 1025, 0), fields(&wire, 0, 1025)];
    let mut bad_crc = fields(&wire, 0, 0);
    let crc_at = bad_crc.len() - (wire.len() - 10) - 2;
    bad_crc[crc_at] ^= 1;
    cases.push(bad_crc);
    for index in [2, 3, wire.len() - 4, wire.len() - 8] {
        let mut bad = wire.clone();
        bad[index] ^= 0x80;
        cases.push(bad);
    }
    for body in cases {
        outcome(
            vec![
                Reply::new(200)
                    .header("Content-Encoding", "gzip")
                    .body(body),
            ],
            ("network", "bad_encoding"),
            None,
        )
        .await;
    }
}
#[tokio::test]
async fn si_2_18_many_empty_members() {
    let mut body = gzip(b"").repeat(100_000);
    body.extend(gzip(b"page"));
    let server = Server::start(vec![
        Reply::new(200)
            .header("Content-Encoding", "gzip")
            .body(body),
    ])
    .await;
    // The member count and decoding work are unscaled. Use the production
    // deadline rather than turning this success row into a 3-second CPU race.
    let mut fixture = Fixture::with_timing(server.address, Timing::default());
    let response = fixture.get().await.unwrap();
    assert_eq!(response.body, b"page");
    assert_eq!(response.retries, 0);
    assert_eq!(fixture.dispatcher.wire_requests(), 1);
    server.finish(1).await;
}
#[tokio::test]
async fn si_2_19_header_drip_deadline() {
    let mut reply = Reply::new(200)
        .header("Content-Encoding", "gzip")
        .body(fields(&gzip(b"x"), 0, 0));
    reply.chunk_size = 1;
    reply.chunk_delay = Duration::from_millis(20);
    let started = Instant::now();
    outcome(
        vec![reply; 3],
        ("network", "timeout"),
        Some(("http.t_end", 800)),
    )
    .await;
    assert!(started.elapsed() < Duration::from_secs(11));
}
#[tokio::test]
async fn si_2_20_bad_encoding() {
    for encoding in ["br", "deflate", "gzip, gzip"] {
        outcome(
            vec![Reply::new(200).header("Content-Encoding", encoding)],
            ("network", "bad_encoding"),
            None,
        )
        .await;
    }
    let mut body = gzip(b"page");
    let crc_at = body.len() - 8;
    body[crc_at] ^= 1;
    outcome(
        vec![
            Reply::new(200)
                .header("Content-Encoding", "gzip")
                .body(body),
        ],
        ("network", "bad_encoding"),
        None,
    )
    .await;
}
#[tokio::test]
async fn si_2_21_body_drip_timeout() {
    let mut reply = Reply::new(200).body(vec![b'x'; 100]);
    reply.chunk_size = 1;
    reply.chunk_delay = Duration::from_millis(100);
    let started = Instant::now();
    outcome(
        vec![reply; 3],
        ("network", "timeout"),
        Some(("http.t_end", 800)),
    )
    .await;
    assert!(started.elapsed() >= Duration::from_secs(9));
    assert!(started.elapsed() < Duration::from_secs(11));
}
#[tokio::test]
async fn si_2_22_no_headers_timeout() {
    let mut reply = Reply::new(200);
    reply.headers_delay = Duration::from_secs(4);
    outcome(
        vec![reply; 3],
        ("network", "timeout"),
        Some(("http.t_end", 800)),
    )
    .await;
}

#[tokio::test]
async fn replay_uses_permits_redirects_conditionals_and_decoding() {
    let directory = Directory::new();
    let mut redirect = HeaderMap::new();
    redirect.insert("location", "/final".parse().unwrap());
    let mut compressed = HeaderMap::new();
    compressed.insert("content-encoding", "gzip".parse().unwrap());
    let replay = Replay::new(vec![
        Exchange {
            method: reqwest::Method::GET,
            request_body: Vec::new(),
            request_language: None,
            url: "https://cses.fi/task/1".into(),
            conditional: false,
            status: 302,
            headers: redirect,
            body: b"unread".to_vec(),
        },
        Exchange {
            method: reqwest::Method::GET,
            request_body: Vec::new(),
            request_language: None,
            url: "https://cses.fi/final".into(),
            conditional: true,
            status: 200,
            headers: compressed,
            body: gzip(b"page"),
        },
    ]);
    let mut dispatcher = Dispatcher::new(PermitStore::new(directory.0.clone(), timing()))
        .with_test_transport(Transport::replay(replay.clone()).unwrap());
    let cached = super::dispatcher::Conditional {
        final_url: "https://cses.fi/final".into(),
        etag: Some("\"v1\"".into()),
        ..Default::default()
    };
    let cancel = CancelToken::new();
    let response = tokio::time::timeout(
        Duration::from_secs(5),
        dispatcher.get(
            Host::Cses,
            "https://cses.fi/task/1",
            &Identity,
            Some(&cached),
            &cancel,
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(response.body, b"page");
    assert_eq!(response.hops, 1);
    replay.assert_finished(dispatcher.wire_requests());
    assert!(directory.state(Host::Cses).get("pending").is_none());
}

mod outcomes;

#[tokio::test]
async fn si_1_06_redirect_userinfo_stops_after_one_request() {
    for userinfo in ["user:pass@", "user:@", "@", ":@"] {
        let target = format!("https://{userinfo}cses.fi/target");
        let server = Server::start(vec![
            Reply::new(302).header("Location", &target).path("/task/1"),
        ])
        .await;
        let mut fixture = Fixture::new(server.address);
        let result = fixture.get().await;
        class(
            &result,
            ("network", "redirect_userinfo"),
            &fixture.dispatcher,
            &server,
        );
        assert_eq!(result.unwrap_err().http_status, Some(302));
        assert_eq!(fixture.dispatcher.counts.connection_attempts, 1);
        assert_eq!(fixture.dispatcher.counts.redirects, 0);
        assert_eq!(fixture.dispatcher.counts.retries, 0);
        fixture.expiry(None);
        let requests = server.finish(1).await;
        assert!(requests[0].text.starts_with("GET /task/1 HTTP/1.1\r\n"));
    }
}

#[tokio::test]
async fn si_1_03_direct_http_dispatch_never_connects() {
    let server = Server::start(vec![]).await;
    let mut fixture = Fixture::new(server.address);
    let result = fixture
        .dispatcher
        .get(
            Host::Cses,
            "http://cses.fi/task/1",
            &Identity,
            None,
            &CancelToken::new(),
        )
        .await;
    class(&result, ("network", "url"), &fixture.dispatcher, &server);
    assert_eq!(fixture.dispatcher.wire_requests(), 0);
    assert_eq!(fixture.dispatcher.counts.connection_attempts, 0);
    assert_eq!(fixture.dispatcher.counts.retries, 0);
    assert_eq!(server.trace.lock().unwrap().connections, 0);
    assert_eq!(fs::read_dir(&fixture.directory.0).unwrap().count(), 0);
    assert!(fixture.samples.lock().unwrap().is_empty());
    server.finish(0).await;
}

#[tokio::test]
async fn dns_failure_is_classified_without_retry() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct FailingResolver(Arc<AtomicUsize>);
    impl reqwest::dns::Resolve for FailingResolver {
        fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
            assert_eq!(name.as_str(), "cses.fi");
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {
                Err(std::io::Error::new(std::io::ErrorKind::NotFound, "fixture DNS refusal").into())
            })
        }
    }
    let server = Server::start(vec![]).await;
    let mut fixture = Fixture::new(server.address);
    let resolutions = Arc::new(AtomicUsize::new(0));
    let client = super::client::for_test_resolver(FailingResolver(resolutions.clone())).unwrap();
    fixture.dispatcher = fixture
        .dispatcher
        .with_test_transport(Transport::from_client(client));
    let result = fixture.get().await;
    class(&result, ("network", "dns"), &fixture.dispatcher, &server);
    let failure = result.unwrap_err();
    assert_eq!(failure.http_status, None);
    assert_eq!(failure.retry_at_ms, None);
    assert_eq!(resolutions.load(Ordering::SeqCst), 1);
    assert_eq!(fixture.dispatcher.wire_requests(), 0);
    assert_eq!(fixture.dispatcher.counts.connection_attempts, 0);
    assert_eq!(fixture.dispatcher.counts.retries, 0);
    assert_eq!(server.trace.lock().unwrap().connections, 0);
    assert_eq!(fixture.samples.lock().unwrap().len(), 1);
    fixture.expiry(None);
    server.finish(0).await;
}
