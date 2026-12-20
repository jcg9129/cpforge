use super::*;
use crate::http::{client as http_client, conformance::processes::Worker, permit::Host};
use std::{
    collections::BTreeMap,
    process::Command,
    sync::{Arc, Mutex, atomic::Ordering},
};

#[test]
fn si_1_07_two_addresses_use_one_connector_call_and_wire_request() {
    run_test(move || async move {
        let root = Directory::new();
        let log = root.0.join("transport.jsonl");
        // Only this child receives the log environment; concurrent tests keep
        // their own transports and never mutate process-global environment.
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--ignored",
                "--exact",
                "http::conformance::fetch::connections::two_addresses_worker",
                "--test-threads=1",
                "--nocapture",
            ])
            .env("CPF_HTTP_LOG", &log);
        let mut worker = Worker::start_command(&root, "addresses", command);
        let document = worker.wait().await;
        assert_eq!(document["network"]["connection_attempts"], 1);
        assert_eq!(document["network"]["wire_requests"], 1);
        assert_eq!(document["network"]["retries"], 0);
        assert_eq!(document["network"]["redirects"], 0);
        assert_eq!(document["problems"][0]["outcome"], "committed");
        let records: Vec<serde_json::Value> = fs::read_to_string(log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(records.len(), 1, "transport wire request count");
        assert_eq!(records[0]["connection_attempts"], 1);
        assert_eq!(records[0]["host"], "cses.fi");
        assert_eq!(records[0]["status"], 200);
        assert_eq!(records[0]["retry"], 0);
    });
}

#[test]
#[ignore = "isolated transport log environment; launched by the SI-1.07 test"]
fn two_addresses_worker() {
    run_test(move || async move {
        let root = Directory::new();
        let (doc, exchange) = fixture("cses", "ordinary");
        let resolved = sites::resolve(doc["input"].as_str().unwrap()).unwrap();
        let Resolved::Problem(reference) = &resolved else {
            panic!("problem fixture");
        };
        let target = reqwest::Url::parse(&reference.url).unwrap();
        let server = Server::start(vec![
            Reply::new(200)
                .path(target.path())
                .header("Content-Type", "text/html; charset=utf-8")
                .body(exchange.body),
        ])
        .await;
        let refused = super::super::refused_address();
        assert_eq!(
            std::net::TcpStream::connect_timeout(&refused, http_client::CONNECT_TIMEOUT)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::ConnectionRefused,
            "the first resolved address must actively refuse connections"
        );
        let roots = vec![rustls::pki_types::CertificateDer::from(
            include_bytes!("../../client/fixtures/root.der").to_vec(),
        )];
        // reqwest 0.13.5 keeps this order; hyper-util 0.1.21 tries the
        // second IPv4 address after the first connect reports a refusal.
        // Both connects belong to one connector call, with pooling disabled.
        let network = http_client::for_test_server_scaled(
            roots,
            &[("cses.fi", refused), ("cses.fi", server.address)],
            http_client::CONNECT_TIMEOUT,
        )
        .unwrap();
        let transport = Transport::from_client(network);
        let attempts = transport.connection_attempts();
        let mut http = client(&root, transport);
        // Windows may need longer than a scaled connect/attempt deadline to
        // report the initial refusal and reach the second address.
        http.dispatcher.permits.timing.test.divisor = 1;
        let events: Arc<Mutex<BTreeMap<String, u32>>> = Arc::default();
        let recorded = events.clone();
        http.dispatcher.permits.timing.test.record = Some(Arc::new(move |name, _| {
            *recorded.lock().unwrap().entry(name.to_owned()).or_default() += 1;
        }));
        let lock = WorkspaceLock::new(&root.0).unwrap();
        let cancel = CancelToken::new();
        let out = fetch::selection(
            &lock,
            &mut http,
            &resolved,
            Language::English,
            TIME,
            &cancel,
            &mut fetch::SelectionOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(out.exit_code(), 0, "{out:?}");
        assert_eq!(out.problems.len(), 1);
        committed(&root, reference, &doc["expect"], &out.problems[0]);
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert_eq!(http.dispatcher.counts.connection_attempts, 1);
        // The invocation's request budget uses this same wire counter.
        assert_eq!(http.dispatcher.wire_requests(), 1);
        {
            let events = events.lock().unwrap();
            for event in ["http.t_start", "http.t_send", "http.t_wh", "http.t_wo"] {
                assert_eq!(events.get(event), Some(&1), "{event}: {events:?}");
            }
        }
        assert!(root.state(Host::Cses).get("pending").is_none());
        assert_eq!(server.trace.lock().unwrap().connections, 1);
        let requests = server.finish(1).await;
        assert!(
            requests[0]
                .text
                .starts_with(&format!("GET {} ", target.path()))
        );
        let platform = if cfg!(windows) { "windows" } else { "unix" };
        let document = crate::report::wire::encode_fetch(platform, &out, &http, 0).unwrap();
        let base = PathBuf::from(std::env::var_os("CPF_HTTP_PROCESS_BASE").unwrap());
        let name = std::env::var("CPF_HTTP_PROCESS_NAME").unwrap();
        fs::write(base.join(format!("{name}.result")), document).unwrap();
    });
}
