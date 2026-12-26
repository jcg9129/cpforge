use super::*;
use std::process::{Child, Command, Stdio};

pub(super) struct Worker {
    child: Child,
    result: PathBuf,
    ready: PathBuf,
    snapshot: PathBuf,
    times: PathBuf,
}
impl Worker {
    pub(super) fn start(
        directory: &Directory,
        address: std::net::SocketAddr,
        name: &str,
        host: Host,
        count: usize,
        mode: &str,
        divisor: u32,
    ) -> Self {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "http::conformance::processes::worker",
                "--nocapture",
            ])
            .env("CPF_HTTP_PROCESS_ADDRESS", address.to_string())
            .env("CPF_HTTP_PROCESS_HOST", host.name())
            .env("CPF_HTTP_PROCESS_COUNT", count.to_string())
            .env("CPF_HTTP_PROCESS_MODE", mode)
            .env("CPF_HTTP_PROCESS_DIVISOR", divisor.to_string());
        Self::start_command(directory, name, command)
    }
    pub(super) fn start_command(directory: &Directory, name: &str, mut command: Command) -> Self {
        let result = directory.0.join(format!("{name}.result"));
        let ready = directory.0.join(format!("{name}.ready"));
        let snapshot = directory.0.join(format!("{name}.snapshot"));
        let times = directory.0.join(format!("{name}.times"));
        let child = command
            .env("CPF_HTTP_PROCESS_BASE", &directory.0)
            .env("CPF_HTTP_PROCESS_NAME", name)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        Self {
            child,
            result,
            ready,
            snapshot,
            times,
        }
    }
    async fn ready(&mut self) {
        tokio::time::timeout(Duration::from_secs(6), async {
            while !self.ready.exists() {
                assert!(
                    self.child.try_wait().unwrap().is_none(),
                    "worker exited before barrier"
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("worker barrier watchdog");
    }
    pub(super) async fn wait(&mut self) -> serde_json::Value {
        // Hang watchdog only. In spacing mode a real attempt may take 30 s;
        // success and server-observed spacing below are the acceptance checks.
        let status = tokio::time::timeout(Duration::from_secs(120), async {
            loop {
                if let Some(status) = self.child.try_wait().unwrap() {
                    break status;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("worker watchdog");
        assert!(status.success(), "worker failed: {status}");
        serde_json::from_slice(&fs::read(&self.result).unwrap()).unwrap()
    }
    fn kill(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
    fn state(&self) -> toml_edit::DocumentMut {
        fs::read_to_string(&self.snapshot).unwrap().parse().unwrap()
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
#[ignore = "subprocess entry; requires an isolated permit directory and server"]
fn worker() {
    let base = PathBuf::from(std::env::var_os("CPF_HTTP_PROCESS_BASE").expect("worker base"));
    let address = std::env::var("CPF_HTTP_PROCESS_ADDRESS")
        .unwrap()
        .parse()
        .unwrap();
    let name = std::env::var("CPF_HTTP_PROCESS_NAME").unwrap();
    let host = match std::env::var("CPF_HTTP_PROCESS_HOST").unwrap().as_str() {
        "cses.fi" => Host::Cses,
        "atcoder.jp" => Host::AtCoder,
        "codeforces.com" => Host::Codeforces,
        "open.kattis.com" => Host::Kattis,
        "yukicoder.me" => Host::Yukicoder,
        "dmoj.ca" => Host::Dmoj,
        "acm.timus.ru" => Host::Timus,
        "poj.org" => Host::Poj,
        "www.hackerearth.com" => Host::HackerEarth,
        "www.hackerrank.com" => Host::HackerRank,
        "infoarena.ro" => Host::Infoarena,
        "www.dotcpp.com" => Host::Dotcpp,
        "koistudy.net" => Host::KoiStudy,
        "acm.ecnu.edu.cn" => Host::Ecnu,
        "aceptaelreto.com" => Host::Aceptaelreto,
        "jutge.org" => Host::Jutge,
        "laptrinhonline.club" => Host::Laptrinhonline,
        "mcpt.ca" => Host::Mcpt,
        "coder.husc.edu.vn" => Host::Husc,
        "algotester.com" => Host::Algotester,
        "acmp.ru" => Host::Acmp,
        "projecteuler.net" => Host::ProjectEuler,
        "qoj.ac" => Host::Qoj,
        "contest.ucup.ac" => Host::Ucup,
        "uoj.ac" => Host::Uoj,
        "usaco.org" => Host::Usaco,
        "www.luogu.com.cn" => Host::Luogu,
        "quera.org" => Host::Quera,
        "szkopul.edu.pl" => Host::Szkopul,
        "acmicpc.net" => Host::Boj,
        "www.spoj.com" => Host::Spoj,
        "tioj.ck.tp.edu.tw" => Host::Tioj,
        "oj.ntucpc.org" => Host::Ntucpc,
        "acm.cs.nthu.edu.tw" => Host::Nthu,
        "train.nzoi.org.nz" => Host::Nzoi,
        "toph.co" => Host::Toph,
        "matcomgrader.com" => Host::Matcom,
        "www.codechef.com" => Host::CodeChef,
        "zerojudge.tw" => Host::ZeroJudge,
        "informatics.msk.ru" => Host::Informatics,
        "eolymp.com" => Host::Eolymp,
        "eolympusercontent.com" => Host::EolympContent,
        "oj.uz" => Host::Ojuz,
        "static.oj.uz" => Host::OjuzStatic,
        "api.loj.ac" => Host::Loj,
        "judgeapi.u-aizu.ac.jp" => Host::AojDescriptions,
        "judgedat.u-aizu.ac.jp" => Host::AojSamples,
        _ => panic!("worker host"),
    };
    let count: usize = std::env::var("CPF_HTTP_PROCESS_COUNT")
        .unwrap()
        .parse()
        .unwrap();
    let mode = std::env::var("CPF_HTTP_PROCESS_MODE").unwrap();
    let mut timing = timing();
    timing.test.divisor = std::env::var("CPF_HTTP_PROCESS_DIVISOR")
        .unwrap()
        .parse()
        .unwrap();
    // SI-3.01 measures spacing/serialization, not timeout enforcement. Scaling
    // a connect to 1 s and an attempt to 3 s made load/fsync latency look like
    // a dispatcher failure. Retain the production timeout bounds in this mode.
    timing.test.unscaled_timeouts = mode == "spacing";
    let samples: Arc<Mutex<BTreeMap<String, u64>>> = Arc::default();
    let recorded = samples.clone();
    timing.test.record = Some(Arc::new(move |name, at| {
        recorded.lock().unwrap().insert(name.to_owned(), at);
    }));
    if mode.starts_with("http.") || mode.starts_with("delay-") {
        let samples = samples.clone();
        let (base, name, mode) = (base.clone(), name.clone(), mode.clone());
        timing.test.barrier = Some(Arc::new(move |point| {
            if point == mode || (point == "http.before_send" && mode.starts_with("delay-")) {
                let state =
                    fs::read(base.join("http").join(format!("{}.next", host.name()))).unwrap();
                fs::write(base.join(format!("{name}.snapshot")), state).unwrap();
                fs::write(
                    base.join(format!("{name}.times")),
                    serde_json::to_vec(&*samples.lock().unwrap()).unwrap(),
                )
                .unwrap();
                fs::write(base.join(format!("{name}.ready")), b"ready").unwrap();
                if let Some(delay) = mode.strip_prefix("delay-") {
                    std::thread::sleep(Duration::from_millis(delay.parse().unwrap()));
                } else {
                    loop {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
            }
        }));
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let transport = Transport::server(address, &timing).unwrap();
        let mut dispatcher = Dispatcher::new(PermitStore::new(base.clone(), timing)).with_test_transport(transport);
        let cancel = CancelToken::new(); let mut results = Vec::new();
        for index in 0..count {
            let result = dispatcher.get(host, &format!("{}://{}/process/{name}/{index}", host.scheme(), host.name()), &Identity, None, &cancel).await;
            results.push(match result {
                Ok(_) => serde_json::json!({"class": "success"}),
                Err(error) => serde_json::json!({"class": error.class, "reason": error.reason, "retry_at": error.retry_at_ms}),
            });
        }
        fs::write(base.join(format!("{name}.result")), serde_json::to_vec(&serde_json::json!({"results": results, "wire": dispatcher.wire_requests(), "times": &*samples.lock().unwrap()})).unwrap()).unwrap();
    });
}

#[tokio::test]
async fn si_3_01_two_processes_spacing_redirects_and_retries() {
    for (host, count, divisor) in [
        (Host::Cses, 10, 10),
        (Host::AtCoder, 10, 10),
        (Host::Codeforces, 10, 10),
        (Host::Kattis, 10, 10),
        (Host::Yukicoder, 10, 10),
        (Host::Dmoj, 10, 10),
        (Host::Timus, 10, 10),
        (Host::Poj, 10, 10),
        (Host::HackerEarth, 10, 10),
        (Host::HackerRank, 10, 10),
        (Host::Infoarena, 10, 10),
        (Host::Dotcpp, 10, 10),
        (Host::Ecnu, 10, 10),
        (Host::Aceptaelreto, 10, 10),
        (Host::Jutge, 10, 10),
        (Host::Laptrinhonline, 10, 10),
        (Host::Mcpt, 10, 10),
        (Host::Husc, 10, 10),
        (Host::Algotester, 10, 10),
        (Host::Acmp, 10, 10),
        (Host::Qoj, 10, 10),
        (Host::Ucup, 10, 10),
        (Host::Uoj, 10, 10),
        (Host::Usaco, 10, 10),
        (Host::Loj, 10, 10),
        (Host::Luogu, 10, 10),
        (Host::Quera, 10, 10),
        (Host::Boj, 10, 10),
        (Host::Spoj, 10, 10),
        (Host::Tioj, 10, 10),
        (Host::Ntucpc, 10, 10),
        (Host::Nthu, 10, 10),
        (Host::Nzoi, 10, 10),
        (Host::Toph, 10, 10),
        (Host::Matcom, 10, 10),
        (Host::CodeChef, 10, 10),
        (Host::ZeroJudge, 10, 10),
        (Host::Informatics, 2, 10),
        (Host::Eolymp, 10, 10),
        (Host::EolympContent, 10, 10),
        (Host::Ojuz, 10, 10),
        (Host::OjuzStatic, 10, 10),
        (Host::Szkopul, 10, 10),
        (Host::AojDescriptions, 10, 10),
        (Host::AojSamples, 10, 10),
        (Host::Cses, 2, 1),
        (Host::AtCoder, 2, 1),
        (Host::Codeforces, 2, 1),
        (Host::Kattis, 2, 1),
        (Host::Yukicoder, 2, 1),
        (Host::Dmoj, 2, 1),
        (Host::Timus, 2, 1),
        (Host::Poj, 2, 1),
        (Host::HackerEarth, 2, 1),
        (Host::HackerRank, 2, 1),
        (Host::Infoarena, 2, 1),
        (Host::Dotcpp, 2, 1),
        (Host::Ecnu, 2, 1),
        (Host::Aceptaelreto, 2, 1),
        (Host::Jutge, 2, 1),
        (Host::Laptrinhonline, 2, 1),
        (Host::Mcpt, 2, 1),
        (Host::Husc, 2, 1),
        (Host::Algotester, 2, 1),
        (Host::Acmp, 2, 1),
        (Host::Qoj, 2, 1),
        (Host::Ucup, 2, 1),
        (Host::Uoj, 2, 1),
        (Host::Usaco, 2, 1),
        (Host::Loj, 2, 1),
        (Host::Luogu, 2, 1),
        (Host::Quera, 2, 1),
        (Host::Szkopul, 2, 1),
        (Host::Boj, 2, 1),
        (Host::Spoj, 2, 1),
        (Host::Tioj, 2, 1),
        (Host::Ntucpc, 2, 1),
        (Host::Nthu, 2, 1),
        (Host::Nzoi, 2, 1),
        (Host::Toph, 2, 1),
        (Host::Matcom, 2, 1),
        (Host::CodeChef, 2, 1),
        (Host::ZeroJudge, 2, 1),
        (Host::Informatics, 1, 1),
        (Host::Eolymp, 2, 1),
        (Host::EolympContent, 2, 1),
        (Host::Ojuz, 2, 1),
        (Host::OjuzStatic, 2, 1),
        (Host::AojDescriptions, 2, 1),
        (Host::AojSamples, 2, 1),
    ] {
        let directory = Directory::new();
        let mut script = Vec::new();
        for name in ["a", "b"] {
            for index in 0..count {
                let path = format!("/process/{name}/{index}");
                if count == 10 && index % 4 == 0 {
                    let target = format!("{path}/redirect");
                    script.push(Reply::new(302).header("Location", &target).path(&path));
                    script.push(Reply::new(200).path(&target));
                } else {
                    if count == 10 && index % 4 == 1 {
                        script.push(Reply::new(502).path(&path));
                    }
                    script.push(Reply::new(200).path(&path));
                }
            }
        }
        let expected = script.len();
        let server = if host.scheme() == "http" {
            Server::unordered_plain(script).await
        } else {
            Server::unordered(script).await
        };
        let mut a = Worker::start(
            &directory,
            server.address,
            "a",
            host,
            count,
            "spacing",
            divisor,
        );
        let mut b = Worker::start(
            &directory,
            server.address,
            "b",
            host,
            count,
            "spacing",
            divisor,
        );
        let ar = a.wait().await;
        let br = b.wait().await;
        for result in [&ar, &br] {
            assert!(
                result["results"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|result| result["class"] == "success"),
                "{host:?}, divisor={divisor}: {result}"
            );
        }
        assert_eq!(
            ar["wire"].as_u64().unwrap() + br["wire"].as_u64().unwrap(),
            expected as u64
        );
        let requests = server.finish(expected).await;
        let spacing = host.spacing_ms() / u64::from(divisor);
        for pair in requests.windows(2) {
            assert!(pair[0].end <= pair[1].arrival, "overlapping requests");
            assert!(
                pair[1].arrival + 20 >= pair[0].end + spacing,
                "cross-process spacing"
            );
        }
    }
}

#[tokio::test]
async fn si_3_03_kill_reservation_and_unpersisted_headers() {
    for point in ["http.after_reserve", "http.after_headers"] {
        let directory = Directory::new();
        let mut script = Vec::new();
        if point == "http.after_headers" {
            script.push(Reply::new(200));
        }
        script.push(Reply::new(429).header("Retry-After", "600"));
        let expected = script.len();
        let server = Server::start(script).await;
        let mut a = Worker::start(&directory, server.address, "a", Host::Cses, 1, point, 10);
        a.ready().await;
        let state = a.state();
        let since = state["pending"]["since_ms"].as_integer().unwrap() as u64;
        a.kill();
        let mut b = Worker::start(&directory, server.address, "b", Host::Cses, 1, "normal", 10);
        let result = b.wait().await;
        assert_eq!(result["results"][0]["class"], "rate_limited");
        assert_eq!(
            result["results"][0]["retry_at"].as_u64(),
            Some(since + 9000)
        );
        assert_eq!(result["wire"], 0);
        assert!(directory.state(Host::Cses).get("pending").is_none());
        tokio::time::sleep(Duration::from_millis(
            (since + 9000).saturating_sub(server::now()),
        ))
        .await;
        let mut c = Worker::start(&directory, server.address, "c", Host::Cses, 1, "normal", 10);
        let result = c.wait().await;
        assert_eq!(result["results"][0]["class"], "rate_limited");
        assert_eq!(result["wire"], 1);
        let cooldown = number(&directory.state(Host::Cses), "next_allowed_at_ms");
        assert_eq!(
            cooldown,
            (result["times"]["http.t_headers"].as_u64().unwrap() + 60_000)
                .max(result["times"]["http.t_wo"].as_u64().unwrap() + 100)
        );
        let mut d = Worker::start(&directory, server.address, "d", Host::Cses, 1, "normal", 10);
        let result = d.wait().await;
        assert_eq!(result["results"][0]["retry_at"].as_u64(), Some(cooldown));
        assert_eq!(result["wire"], 0);
        server.finish(expected).await;
    }
}
#[tokio::test]
async fn si_3_04_kill_after_durable_cooldown() {
    for seconds in [120, 3600] {
        let directory = Directory::new();
        let server = Server::start(vec![
            Reply::new(429).header("Retry-After", &seconds.to_string()),
        ])
        .await;
        let mut a = Worker::start(
            &directory,
            server.address,
            "a",
            Host::Cses,
            1,
            "http.after_header_write",
            10,
        );
        a.ready().await;
        let snapshot = a.state();
        let since = snapshot["pending"]["since_ms"].as_integer().unwrap() as u64;
        let times: BTreeMap<String, u64> =
            serde_json::from_slice(&fs::read(&a.times).unwrap()).unwrap();
        assert_eq!(
            number(&snapshot, "next_allowed_at_ms"),
            (times["http.t_headers"] + seconds * 100).max(times["http.t_wh"] + 100)
        );
        let expected = (times["http.t_headers"] + seconds * 100).max(since + 9000);
        a.kill();
        let mut b = Worker::start(&directory, server.address, "b", Host::Cses, 1, "normal", 10);
        let result = b.wait().await;
        assert_eq!(result["results"][0]["class"], "rate_limited");
        assert_eq!(result["results"][0]["retry_at"].as_u64(), Some(expected));
        assert_eq!(result["wire"], 0);
        let recovered = directory.state(Host::Cses);
        assert!(recovered.get("pending").is_none());
        assert_eq!(number(&recovered, "next_allowed_at_ms"), expected);
        server.finish(1).await;
    }
}
#[tokio::test]
async fn si_3_14_lock_directory_no_request_from_process() {
    let directory = Directory::new();
    fs::create_dir(directory.0.join("http")).unwrap();
    fs::create_dir(directory.0.join("http").join("cses.fi.lock")).unwrap();
    let server = Server::start(vec![]).await;
    let mut a = Worker::start(&directory, server.address, "a", Host::Cses, 1, "normal", 10);
    let result = a.wait().await;
    assert_eq!(result["results"][0]["reason"], "permit");
    assert_eq!(result["wire"], 0);
    assert_eq!(server.trace.lock().unwrap().connections, 0);
    server.finish(0).await;
}
#[tokio::test]
async fn si_2_26_budget_bounds_cross_process_lock_wait() {
    let directory = Directory::new();
    let server = Server::start(vec![]).await;
    let mut holder = Worker::start(
        &directory,
        server.address,
        "holder",
        Host::Cses,
        1,
        "http.after_reserve",
        10,
    );
    holder.ready().await;
    let mut dispatcher = Dispatcher::new(PermitStore::new(directory.0.clone(), timing()))
        .with_test_transport(Transport::server(server.address, &timing()).unwrap());
    let start = Instant::now();
    dispatcher.set_test_deadline(start + Duration::from_secs(3));
    let cancel = CancelToken::new();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        dispatcher.get(
            Host::Cses,
            "https://cses.fi/task/1",
            &Identity,
            None,
            &cancel,
        ),
    )
    .await
    .unwrap();
    class(&result, ("network", "budget"), &dispatcher, &server);
    assert!(start.elapsed() < Duration::from_millis(3400));
    assert_eq!(dispatcher.wire_requests(), 0);
    holder.kill();
    server.finish(0).await;
}
#[tokio::test]
async fn si_3_19_busy_cross_process_lock() {
    let directory = Directory::new();
    let server = Server::start(vec![]).await;
    let mut holder = Worker::start(
        &directory,
        server.address,
        "holder",
        Host::Cses,
        1,
        "http.after_reserve",
        10,
    );
    holder.ready().await;
    let mut dispatcher = Dispatcher::new(PermitStore::new(directory.0.clone(), timing()))
        .with_test_transport(Transport::server(server.address, &timing()).unwrap());
    let cancel = CancelToken::new();
    let start = Instant::now();
    let result = tokio::time::timeout(
        Duration::from_secs(14),
        dispatcher.get(
            Host::Cses,
            "https://cses.fi/task/1",
            &Identity,
            None,
            &cancel,
        ),
    )
    .await
    .unwrap();
    class(&result, ("network", "permit_busy"), &dispatcher, &server);
    assert!(start.elapsed() >= Duration::from_secs(12));
    assert_eq!(dispatcher.wire_requests(), 0);
    holder.kill();
    server.finish(0).await;
}

#[tokio::test]
async fn si_3_02_delayed_send_spacing_deadline_and_kill() {
    for delay in [500, 3100] {
        let directory = Directory::new();
        let server = Server::start(vec![Reply::new(200); if delay == 500 { 2 } else { 0 }]).await;
        let mut a = Worker::start(
            &directory,
            server.address,
            "a",
            Host::Cses,
            1,
            &format!("delay-{delay}"),
            10,
        );
        a.ready().await;
        if delay == 500 {
            let mut b = Worker::start(&directory, server.address, "b", Host::Cses, 1, "normal", 10);
            let ar = a.wait().await;
            let br = b.wait().await;
            assert_eq!(ar["results"][0]["class"], "success");
            assert_eq!(br["results"][0]["class"], "success");
            let requests = server.finish(2).await;
            assert!(requests[0].text.contains("/process/a/0"));
            assert!(requests[1].arrival >= ar["times"]["http.t_end"].as_u64().unwrap() + 100);
        } else {
            let ar = a.wait().await;
            assert_eq!(ar["results"][0]["reason"], "timeout");
            assert_eq!(ar["wire"], 0);
            server.finish(0).await;
        }
    }
    let directory = Directory::new();
    let server = Server::start(vec![]).await;
    let mut a = Worker::start(
        &directory,
        server.address,
        "a",
        Host::Cses,
        1,
        "http.before_send",
        10,
    );
    a.ready().await;
    let since = a.state()["pending"]["since_ms"].as_integer().unwrap() as u64;
    tokio::time::sleep(Duration::from_millis(
        (since + 2900).saturating_sub(server::now()),
    ))
    .await;
    let killed = server::now();
    a.kill();
    let mut b = Worker::start(&directory, server.address, "b", Host::Cses, 1, "normal", 10);
    let br = b.wait().await;
    assert_eq!(br["results"][0]["retry_at"].as_u64(), Some(since + 9000));
    assert!(since + 9000 >= killed + 6000);
    assert_eq!(br["wire"], 0);
    server.finish(0).await;
}

#[tokio::test]
async fn si_3_07_kill_after_body_classification_recovers_pending() {
    let directory = Directory::new();
    let server = Server::start(vec![Reply::new(200).body(b"challenge".to_vec())]).await;
    let mut a = Worker::start(
        &directory,
        server.address,
        "a",
        Host::Cses,
        1,
        "http.after_classify",
        10,
    );
    a.ready().await;
    let since = a.state()["pending"]["since_ms"].as_integer().unwrap() as u64;
    a.kill();
    let mut b = Worker::start(&directory, server.address, "b", Host::Cses, 1, "normal", 10);
    let br = b.wait().await;
    assert_eq!(br["results"][0]["class"], "rate_limited");
    assert_eq!(br["results"][0]["retry_at"].as_u64(), Some(since + 9000));
    assert_eq!(br["wire"], 0);
    server.finish(1).await;
}

#[tokio::test]
async fn si_1_06_proxy_credentials_fail_before_connections() {
    use std::net::{Ipv4Addr, TcpListener};
    for variable in [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        for userinfo in ["user:pass@", "user:@", "user@", "@", ":@"] {
            let directory = Directory::new();
            let origin = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let proxy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            origin.set_nonblocking(true).unwrap();
            proxy.set_nonblocking(true).unwrap();
            let address = origin.local_addr().unwrap();
            let proxy_address = proxy.local_addr().unwrap();
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args([
                "--ignored",
                "--exact",
                "http::conformance::processes::proxy_credentials_worker",
                "--test-threads=1",
                "--nocapture",
            ]);
            for key in [
                "HTTPS_PROXY",
                "https_proxy",
                "ALL_PROXY",
                "all_proxy",
                "HTTP_PROXY",
                "http_proxy",
                "NO_PROXY",
                "no_proxy",
                "CPF_HTTP_LOG",
            ] {
                command.env_remove(key);
            }
            if variable != "HTTPS_PROXY" {
                command.env("HTTPS_PROXY", format!("http://{proxy_address}"));
            }
            command
                .env(variable, format!("http://{userinfo}{proxy_address}"))
                .env("NO_PROXY", "*")
                .env("CPF_HTTP_PROCESS_ADDRESS", address.to_string());
            let mut worker = Worker::start_command(&directory, "proxy", command);
            let result = worker.wait().await;
            assert_eq!(
                result,
                serde_json::json!({"class":"network", "reason":"proxy_credentials", "wire":0, "connections":0, "retries":0})
            );
            assert_eq!(
                origin.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            assert_eq!(
                proxy.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            assert!(!directory.0.join("http").exists());
        }
    }
}

#[tokio::test]
#[ignore = "isolated singleton and proxy environment; launched by the parent test"]
async fn proxy_credentials_worker() {
    let base = PathBuf::from(std::env::var_os("CPF_HTTP_PROCESS_BASE").unwrap());
    let name = std::env::var("CPF_HTTP_PROCESS_NAME").unwrap();
    // No replacement transport: this exercises shared() and production proxy
    // validation. The test build maps only the origin address to loopback.
    let mut dispatcher = Dispatcher::new(PermitStore::new(base.clone(), timing()));
    for _ in 0..2 {
        let failure = tokio::time::timeout(
            Duration::from_secs(3),
            dispatcher.get(
                Host::Cses,
                "https://cses.fi/task/1",
                &Identity,
                None,
                &CancelToken::new(),
            ),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert_eq!(failure, Failure::network("proxy_credentials"));
    }
    fs::write(base.join(format!("{name}.result")), serde_json::to_vec(&serde_json::json!({"class":"network", "reason":"proxy_credentials", "wire":dispatcher.wire_requests(), "connections":dispatcher.counts.connection_attempts, "retries":dispatcher.counts.retries})).unwrap()).unwrap();
}
