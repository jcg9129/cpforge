//! Direct and redirected UOJ archives use the shared dispatcher and cache.
use super::qoj::archive_fixture;
use super::*;

fn task() -> ProblemRef {
    let Resolved::Problem(p) = sites::resolve("https://uoj.ac/problem/1").unwrap() else {
        panic!("problem")
    };
    p
}

#[test]
fn direct_and_redirected_archives_share_budget_and_offline_cache() {
    run_test(move || async move {
        for name in ["ordinary", "redirect"] {
            let root = Directory::new();
            let exchanges = archive_fixture("uoj", name);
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
                http.entry_path(&download)
                    .file_stem()
                    .unwrap()
                    .to_str()
                    .unwrap(),
                format!("{:x}", Sha256::digest(format!("GET {download}").as_bytes()))
            );
            assert_eq!(
                fs::read_dir(root.0.join(".cpforge").join("cache").join("http"))
                    .unwrap()
                    .count(),
                2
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
        let mut exchanges = archive_fixture("uoj", "ordinary");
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
        assert!(!path(&root, "problems/uoj-1").exists());
        replay.assert_finished(1);
        clean(&root);
    });
}

#[test]
fn direct_archives_above_page_cap_revalidate_and_read_offline() {
    run_test(move || async move {
        let root = Directory::new();
        let mut exchanges = archive_fixture("uoj", "ordinary");
        let archive = &mut exchanges[1];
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
        repeated[1].conditional = true;
        repeated[1].status = 304;
        repeated[1].body.clear();
        repeated[1].headers.clear();
        exchanges.extend(repeated);
        let replay = Replay::new(exchanges);
        let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
        let reference = task();
        let cancel = CancelToken::new();
        let first = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
            .await
            .unwrap();
        for offline in [true, false] {
            http.offline = offline;
            let next = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap();
            assert_eq!(next.parsed.samples, first.parsed.samples);
        }
        replay.assert_finished(4);
        assert_eq!(http.dispatcher.counts.revalidated, 1);
    });
}

#[test]
fn oversized_cached_archives_are_misses_and_replaced_unconditionally() {
    run_test(move || async move {
        for (site, name) in [
            ("uoj", "ordinary"),
            ("uoj", "redirect"),
            ("qoj", "ordinary"),
        ] {
            let root = Directory::new();
            let mut exchanges = archive_fixture(site, name);
            let count = exchanges.len() as u32;
            let download = exchanges[1].url.clone();
            exchanges
                .last_mut()
                .unwrap()
                .headers
                .insert("etag", HeaderValue::from_static("\"archive\""));
            exchanges.extend(exchanges.clone());
            let replay = Replay::new(exchanges);
            let mut http = client(&root, Transport::replay(replay.clone()).unwrap());
            let Resolved::Problem(reference) =
                sites::resolve(&format!("https://{site}.ac/problem/1")).unwrap()
            else {
                panic!("problem")
            };
            let cancel = CancelToken::new();
            let first = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap();
            let entry = http.entry_path(&download);
            let bytes = fs::read(&entry).unwrap();
            let length = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
            let mut header: DocumentMut = std::str::from_utf8(&bytes[4..4 + length])
                .unwrap()
                .parse()
                .unwrap();
            let mut body = bytes[4 + length..].to_vec();
            // Keep the cache record's length and digest consistent so the cap
            // itself must reject it before offline parsing or revalidation.
            body.resize(32 * 1024 * 1024 + 1, 0);
            header["body_len"] = toml_edit::value(body.len() as i64);
            header["body_sha256"] = toml_edit::value(format!("{:x}", Sha256::digest(&body)));
            let header = header.to_string();
            let mut bytes = (header.len() as u32).to_le_bytes().to_vec();
            bytes.extend_from_slice(header.as_bytes());
            bytes.extend(body);
            fs::write(entry, bytes).unwrap();
            http.offline = true;
            assert_eq!(
                sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                    .await
                    .unwrap_err()
                    .class,
                "offline_miss"
            );
            assert_eq!(http.dispatcher.wire_requests(), count);
            http.offline = false;
            let next = sites::fetch_problem(&mut http, &reference, Language::English, &cancel)
                .await
                .unwrap();
            assert_eq!(next.parsed.samples, first.parsed.samples);
            assert_eq!(http.dispatcher.counts.revalidated, 0);
            replay.assert_finished(count * 2);
        }
    });
}

#[test]
fn tls_transport_gets_only_page_and_sample_archive() {
    run_test(move || async move {
        let root = Directory::new();
        let mut exchanges = archive_fixture("uoj", "ordinary").into_iter();
        let server = Server::start(vec![
            Reply::new(200)
                .path("/problem/1")
                .header("Content-Type", "text/html; charset=utf-8")
                .body(exchanges.next().unwrap().body),
            Reply::new(200)
                .path("/download.php?type=problem&id=1")
                .header("Content-Type", "application/zip")
                .body(exchanges.next().unwrap().body),
        ])
        .await;
        let mut http = client(&root, Transport::server(server.address, &timing()).unwrap());
        let fetched =
            sites::fetch_problem(&mut http, &task(), Language::English, &CancelToken::new())
                .await
                .unwrap();
        assert_eq!(
            fetched.parsed.samples,
            [[b"11 12\r\n".to_vec(), b"23".to_vec()]]
        );
        assert_eq!(http.dispatcher.wire_requests(), 2);
        server.finish(2).await;
    });
}
