use super::*;
use crate::http::cache::CachedDispatcher;
use sha2::{Digest, Sha256};

const URL: &str = "https://cses.fi/task/1";
struct CacheFixture {
    directory: Directory,
    client: CachedDispatcher,
}
impl CacheFixture {
    fn new(address: std::net::SocketAddr) -> Self {
        let fixture = Fixture::new(address);
        let client = CachedDispatcher::new(fixture.directory.0.clone(), fixture.dispatcher, false);
        Self {
            directory: fixture.directory,
            client,
        }
    }
    async fn get(&mut self) -> Result<Response, Failure> {
        let cancel = CancelToken::new();
        tokio::time::timeout(
            Duration::from_secs(10),
            self.client.get(Host::Cses, URL, &Identity, &cancel),
        )
        .await
        .expect("cache request watchdog")
    }
    fn entry(&self) -> PathBuf {
        self.client.entry_path(URL)
    }
    fn edit(&self, edit: impl FnOnce(&mut toml_edit::DocumentMut, &mut Vec<u8>)) {
        let bytes = fs::read(self.entry()).unwrap();
        let length = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        let mut header: toml_edit::DocumentMut = std::str::from_utf8(&bytes[4..4 + length])
            .unwrap()
            .parse()
            .unwrap();
        let mut body = bytes[4 + length..].to_vec();
        edit(&mut header, &mut body);
        let header = header.to_string();
        let mut bytes = (header.len() as u32).to_le_bytes().to_vec();
        bytes.extend_from_slice(header.as_bytes());
        bytes.extend(body);
        fs::write(self.entry(), bytes).unwrap();
    }
}
fn has(request: &server::Request, name: &str, value: &str) -> bool {
    request
        .text
        .lines()
        .any(|line| line.eq_ignore_ascii_case(&format!("{name}: {value}")))
}
fn unconditional(request: &server::Request) {
    assert!(!request.text.to_ascii_lowercase().contains("if-none-match:"));
    assert!(
        !request
            .text
            .to_ascii_lowercase()
            .contains("if-modified-since:")
    );
}

#[tokio::test]
async fn si_5_01_etag_reuses_decoded_body() {
    let server = Server::start(vec![
        Reply::new(200)
            .header("ETag", "\"one\"")
            .header("Content-Encoding", "gzip")
            .header("Content-Type", "text/html; charset=utf-8")
            .body(gzip(b"decoded page")),
        Reply::new(304).body(Vec::new()),
    ])
    .await;
    let mut fixture = CacheFixture::new(server.address);
    let first = fixture.get().await.unwrap();
    assert!(!first.from_cache);
    assert_eq!(fixture.entry().extension().unwrap(), "entry");
    assert_eq!(
        fixture.entry().file_stem().unwrap().to_str().unwrap(),
        format!("{:x}", Sha256::digest(format!("GET {URL}").as_bytes()))
    );
    let next = fixture.get().await.unwrap();
    assert_eq!(
        (next.status, next.wire_requests, next.hops, next.retries),
        (304, 1, 0, 0)
    );
    assert!(next.from_cache);
    assert_eq!(next.body, first.body);
    assert_eq!(next.body_sha256, first.body_sha256);
    assert_eq!(next.content_type, first.content_type);
    assert_eq!(next.stored_at_ms, first.stored_at_ms);
    assert!(next.fetched_at_ms >= first.fetched_at_ms);
    let requests = server.finish(2).await;
    unconditional(&requests[0]);
    assert!(has(&requests[1], "if-none-match", "\"one\""));
}

#[tokio::test]
async fn si_5_02_last_modified_and_no_validators() {
    for validator in [true, false] {
        let date = "Sun, 06 Nov 1994 08:49:37 GMT";
        let first = if validator {
            Reply::new(200).header("Last-Modified", date)
        } else {
            Reply::new(200)
        };
        let server =
            Server::start(vec![first, Reply::new(if validator { 304 } else { 200 })]).await;
        let mut fixture = CacheFixture::new(server.address);
        fixture.get().await.unwrap();
        fixture.get().await.unwrap();
        let requests = server.finish(2).await;
        if validator {
            assert!(has(&requests[1], "if-modified-since", date));
        } else {
            unconditional(&requests[1]);
        }
    }
}

#[tokio::test]
async fn si_5_03_redirect_validators_and_offline_identity() {
    let server = Server::start(vec![
        Reply::new(302).header("Location", "/alias"),
        Reply::new(200).header("ETag", "\"one\"").path("/alias"),
        Reply::new(302).header("Location", "/alias"),
        Reply::new(304).path("/alias"),
    ])
    .await;
    let mut fixture = CacheFixture::new(server.address);
    let first = fixture.get().await.unwrap();
    let next = fixture.get().await.unwrap();
    assert_eq!(next.final_url.path(), "/alias");
    assert_eq!((next.status, next.hops, next.wire_requests), (304, 1, 2));
    fixture.client.offline = true;
    let offline = fixture.get().await.unwrap();
    assert_eq!(offline.body, first.body);
    assert_eq!(offline.final_url, first.final_url);
    fixture.edit(|header, _| header["final_url"] = toml_edit::value("https://cses.fi/other-task"));
    class(
        &fixture.get().await,
        ("offline_miss", ""),
        &fixture.client.dispatcher,
        &server,
    );
    let requests = server.finish(4).await;
    for request in &requests[..3] {
        unconditional(request);
    }
    assert!(has(&requests[3], "if-none-match", "\"one\""));
}

#[tokio::test]
async fn si_5_04_evictions_and_network_failure_preserves_entry() {
    for transition in [
        Reply::new(200).header("Cache-Control", "private, no-store"),
        Reply::new(200).header("Vary", "*"),
        Reply::new(404),
        Reply::new(410),
        Reply::new(200).body(b"login".to_vec()),
        Reply::new(200).body(b"challenge".to_vec()),
        Reply::new(304).header("Cache-Control", "no-store"),
        Reply::new(304).header("Vary", "*"),
    ] {
        let server =
            Server::start(vec![Reply::new(200).header("ETag", "\"one\""), transition]).await;
        let mut fixture = CacheFixture::new(server.address);
        fixture.get().await.unwrap();
        let _ = fixture.get().await;
        assert!(!fixture.entry().exists());
        fixture.client.offline = true;
        class(
            &fixture.get().await,
            ("offline_miss", ""),
            &fixture.client.dispatcher,
            &server,
        );
        assert!(fixture.client.take_warnings().is_empty());
        server.finish(2).await;
    }
    let server = Server::start(vec![
        Reply::new(200),
        Reply::new(502),
        Reply::new(502),
        Reply::new(502),
    ])
    .await;
    let mut fixture = CacheFixture::new(server.address);
    fixture.get().await.unwrap();
    let original = fs::read(fixture.entry()).unwrap();
    class(
        &fixture.get().await,
        ("network", "status"),
        &fixture.client.dispatcher,
        &server,
    );
    assert_eq!(fs::read(fixture.entry()).unwrap(), original);
    for class_name in [
        "not_available",
        "unrecognized",
        "auth_required",
        "challenge",
        "not_found",
    ] {
        fs::write(fixture.entry(), &original).unwrap();
        fixture
            .client
            .invalidate(URL, &Failure::classified(class_name));
        assert!(!fixture.entry().exists());
    }
    server.finish(4).await;
}

#[tokio::test]
async fn si_5_04_new_etag_is_merged() {
    let server = Server::start(vec![
        Reply::new(200).header("ETag", "\"one\""),
        Reply::new(304).header("ETag", "\"two\""),
        Reply::new(304),
    ])
    .await;
    let mut fixture = CacheFixture::new(server.address);
    for _ in 0..3 {
        fixture.get().await.unwrap();
    }
    let requests = server.finish(3).await;
    assert!(has(&requests[1], "if-none-match", "\"one\""));
    assert!(has(&requests[2], "if-none-match", "\"two\""));
}

#[tokio::test]
async fn si_5_05_corrupt_entries_are_unconditional_and_replaced() {
    for corruption in [
        "hash",
        "truncated",
        "schema",
        "length",
        "oversize",
        "bad-validator",
        "body-too-large",
        "body-truncated",
        "trailing",
        "header",
        "unreadable",
    ] {
        let server = Server::start(vec![
            Reply::new(200).header("ETag", "\"old\""),
            Reply::new(200)
                .header("ETag", "\"new\"")
                .body(b"replacement".to_vec()),
        ])
        .await;
        let mut fixture = CacheFixture::new(server.address);
        fixture.get().await.unwrap();
        match corruption {
            "hash" => fixture.edit(|_, body| body[0] ^= 1),
            "schema" => fixture.edit(|header, _| header["schema"] = toml_edit::value(99)),
            "length" => fixture.edit(|header, _| header["body_len"] = toml_edit::value(0)),
            "bad-validator" => {
                fixture.edit(|header, _| header["etag"] = toml_edit::value("bad\nheader"))
            }
            "oversize" => fs::write(fixture.entry(), u32::MAX.to_le_bytes()).unwrap(),
            "body-too-large" => {
                fixture.edit(|header, _| header["body_len"] = toml_edit::value(i64::MAX))
            }
            "body-truncated" => fixture.edit(|_, body| {
                body.pop().unwrap();
            }),
            "trailing" => fixture.edit(|_, body| body.push(0)),
            "header" => fs::write(fixture.entry(), [10, 0, 0, 0, b's']).unwrap(),
            "unreadable" => {
                fs::remove_file(fixture.entry()).unwrap();
                fs::create_dir(fixture.entry()).unwrap();
            }
            _ => fs::write(fixture.entry(), b"\xff\xff").unwrap(),
        }
        fixture.client.offline = true;
        class(
            &fixture.get().await,
            ("offline_miss", ""),
            &fixture.client.dispatcher,
            &server,
        );
        if corruption == "unreadable" {
            // The unreadable object is ignored; remove it so replacement can
            // succeed on Windows as well as Unix.
            fs::remove_dir(fixture.entry()).unwrap();
        }
        fixture.client.offline = false;
        assert_eq!(fixture.get().await.unwrap().body, b"replacement");
        fixture.client.offline = true;
        assert_eq!(fixture.get().await.unwrap().body, b"replacement");
        let requests = server.finish(2).await;
        unconditional(&requests[1]);
    }
}

#[tokio::test]
async fn si_5_06_vary_mismatch_is_unconditional() {
    let server = Server::start(vec![
        Reply::new(200)
            .header("ETag", "\"one\"")
            .header("Vary", "Accept-Encoding"),
        Reply::new(200),
    ])
    .await;
    let mut fixture = CacheFixture::new(server.address);
    fixture.get().await.unwrap();
    fixture.edit(|header, _| {
        let mut values = toml_edit::Array::new();
        values.push("identity");
        header["vary"]["accept-encoding"] = toml_edit::value(values);
    });
    fixture.get().await.unwrap();
    let requests = server.finish(2).await;
    unconditional(&requests[1]);
}

#[tokio::test]
async fn si_5_07_merged_content_type_and_vary() {
    let server = Server::start(vec![
        Reply::new(200)
            .header("ETag", "\"one\"")
            .header("Content-Type", "text/html; charset=utf-8")
            .header("Vary", "Accept-Encoding"),
        Reply::new(304)
            .header("Content-Type", "text/html; charset=iso-8859-1")
            .header("Vary", "Accept"),
        Reply::new(304),
    ])
    .await;
    let mut fixture = CacheFixture::new(server.address);
    fixture.get().await.unwrap();
    let merged = fixture.get().await.unwrap();
    // Charset parsing belongs to the future adapter; the response it receives
    // must carry the replacement charset, including when served offline.
    assert_eq!(
        merged.content_type.as_deref(),
        Some("text/html; charset=iso-8859-1")
    );
    fixture.client.offline = true;
    assert_eq!(
        fixture.get().await.unwrap().content_type,
        merged.content_type
    );
    fixture.client.offline = false;
    fixture.get().await.unwrap();
    let bytes = fs::read(fixture.entry()).unwrap();
    let length = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    let header: toml_edit::DocumentMut = std::str::from_utf8(&bytes[4..4 + length])
        .unwrap()
        .parse()
        .unwrap();
    assert!(header["vary"].get("accept-encoding").is_none());
    assert_eq!(
        header["vary"]["accept"]
            .as_array()
            .unwrap()
            .get(0)
            .unwrap()
            .as_str(),
        Some("text/html")
    );
    let requests = server.finish(3).await;
    assert!(has(&requests[2], "if-none-match", "\"one\""));
}

#[tokio::test]
async fn si_5_08_failed_eviction_warns_and_keeps_offline_provenance() {
    let server = Server::start(vec![
        Reply::new(200).header("ETag", "\"one\""),
        Reply::new(200)
            .header("Cache-Control", "no-store")
            .body(b"uncached".to_vec()),
    ])
    .await;
    let mut fixture = CacheFixture::new(server.address);
    let original = fixture.get().await.unwrap();
    fixture.client.fail_eviction = true;
    assert_eq!(fixture.get().await.unwrap().body, b"uncached");
    let warnings = fixture.client.take_warnings();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].entry, fixture.entry());
    assert_eq!(warnings[0].operation, "remove");
    fixture.client.offline = true;
    let offline = fixture.get().await.unwrap();
    assert!(offline.from_cache);
    assert_eq!(offline.final_url, original.final_url);
    assert_eq!(offline.stored_at_ms, original.stored_at_ms);
    assert_eq!(offline.body, original.body);
    server.finish(2).await;
}

#[tokio::test]
async fn si_5_09_offline_never_uses_wire_budget_or_permit() {
    let server = Server::start(vec![Reply::new(200)]).await;
    let mut fixture = CacheFixture::new(server.address);
    fixture.client.offline = true;
    class(
        &fixture.get().await,
        ("offline_miss", ""),
        &fixture.client.dispatcher,
        &server,
    );
    assert_eq!(fs::read_dir(&fixture.directory.0).unwrap().count(), 0);
    fixture.client.offline = false;
    let online = fixture.get().await.unwrap();
    let permit = fixture.directory.0.join("http");
    fs::remove_dir_all(&permit).unwrap();
    fs::write(&permit, b"permit must never be opened").unwrap();
    fixture.client.offline = true;
    // Even an exhausted invocation budget cannot prevent an offline hit.
    fixture.client.dispatcher.set_test_deadline(Instant::now());
    let offline = fixture.get().await.unwrap();
    assert_eq!(offline.body, online.body);
    assert_eq!(offline.body_sha256, online.body_sha256);
    assert_eq!(offline.final_url, online.final_url);
    assert_eq!(offline.content_type, online.content_type);
    assert!(offline.from_cache);
    assert_eq!(
        (offline.wire_requests, offline.hops, offline.retries),
        (0, 0, 0)
    );
    assert_eq!(fixture.client.dispatcher.wire_requests(), 1);
    assert_eq!(fs::read(&permit).unwrap(), b"permit must never be opened");
    assert_eq!(server.trace.lock().unwrap().connections, 1);
    server.finish(1).await;
}

#[tokio::test]
async fn both_validators_and_updated_last_modified_are_sent() {
    let old = "Sun, 06 Nov 1994 08:49:37 GMT";
    let new = "Mon, 07 Nov 1994 08:49:37 GMT";
    let server = Server::start(vec![
        Reply::new(200)
            .header("ETag", "\"one\"")
            .header("Last-Modified", old),
        Reply::new(304).header("Last-Modified", new),
        Reply::new(304),
    ])
    .await;
    let mut fixture = CacheFixture::new(server.address);
    for _ in 0..3 {
        fixture.get().await.unwrap();
    }
    let requests = server.finish(3).await;
    assert!(has(&requests[1], "if-none-match", "\"one\""));
    assert!(has(&requests[1], "if-modified-since", old));
    assert!(has(&requests[2], "if-none-match", "\"one\""));
    assert!(has(&requests[2], "if-modified-since", new));
}

#[tokio::test]
async fn cache_write_error_warns_without_failing_the_response() {
    let server = Server::start(vec![Reply::new(200)]).await;
    let mut fixture = CacheFixture::new(server.address);
    fs::create_dir(fixture.directory.0.join(".cpforge")).unwrap();
    fs::write(
        fixture.directory.0.join(".cpforge").join("cache"),
        b"obstructed",
    )
    .unwrap();
    assert_eq!(fixture.get().await.unwrap().body, b"page");
    let warnings = fixture.client.take_warnings();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].entry, fixture.entry());
    assert_eq!(warnings[0].operation, "write");
    server.finish(1).await;
}

struct Reclassified;
impl Policy for Reclassified {
    fn redirect(&self, target: &Url) -> Result<(), Failure> {
        Identity.redirect(target)
    }
    fn body(&self, status: u16, headers: &HeaderMap, body: &[u8]) -> Result<(), Failure> {
        assert_eq!(status, 200);
        assert_eq!(headers.get("content-type").unwrap(), "text/html");
        assert_eq!(body, b"page");
        Err(Failure::classified("challenge"))
    }
}
#[tokio::test]
async fn offline_and_304_run_body_policy_with_merged_content_type() {
    let server = Server::start(vec![
        Reply::new(200)
            .header("ETag", "\"one\"")
            .header("Content-Type", "text/html"),
        Reply::new(304),
    ])
    .await;
    let mut fixture = CacheFixture::new(server.address);
    fixture.get().await.unwrap();
    let cancel = CancelToken::new();
    fixture.client.offline = true;
    class(
        &fixture
            .client
            .get(Host::Cses, URL, &Reclassified, &cancel)
            .await,
        ("challenge", ""),
        &fixture.client.dispatcher,
        &server,
    );
    assert!(fixture.entry().is_file());
    fixture.client.offline = false;
    let before = fixture.client.dispatcher.permits.timing.now();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        fixture.client.get(Host::Cses, URL, &Reclassified, &cancel),
    )
    .await
    .unwrap();
    class(
        &result,
        ("challenge", ""),
        &fixture.client.dispatcher,
        &server,
    );
    assert!(!fixture.entry().exists());
    let state = fixture.directory.state(Host::Cses);
    assert!(state.get("pending").is_none());
    assert!(number(&state, "next_allowed_at_ms") >= before + 6000);
    server.finish(2).await;
}

#[tokio::test]
async fn concurrent_cache_writers_publish_one_complete_entry() {
    let server = Server::start(vec![Reply::new(200)]).await;
    let mut fixture = CacheFixture::new(server.address);
    fixture.get().await.unwrap();
    let bytes = fs::read(fixture.entry()).unwrap();
    let length = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    let header: toml_edit::DocumentMut = std::str::from_utf8(&bytes[4..4 + length])
        .unwrap()
        .parse()
        .unwrap();
    std::thread::scope(|scope| {
        let mut writers = Vec::new();
        for body in [b"alpha", b"bravo"] {
            let mut header = header.clone();
            header["body_len"] = toml_edit::value(body.len() as i64);
            header["body_sha256"] = toml_edit::value(format!("{:x}", Sha256::digest(body)));
            let header = header.to_string();
            let root = &fixture.directory.0;
            let entry = fixture.entry();
            writers.push(scope.spawn(move || {
                for _ in 0..20 {
                    crate::storage::http_cache::replace(root, &entry, header.as_bytes(), body)
                        .unwrap();
                }
            }));
        }
        for writer in writers {
            writer.join().unwrap();
        }
    });
    fixture.client.offline = true;
    let response = fixture.get().await.unwrap();
    assert!(response.body == b"alpha" || response.body == b"bravo");
    assert_eq!(
        response.body_sha256,
        format!("{:x}", Sha256::digest(&response.body))
    );
    assert_eq!(
        fs::read_dir(fixture.entry().parent().unwrap())
            .unwrap()
            .count(),
        1
    );
    server.finish(1).await;
}
