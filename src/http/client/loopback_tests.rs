//! Minimal loopback listeners for builder behavior; no dispatcher/server harness.
//! The DER certificate chain and public test key are synthetic local fixtures.
use super::*;
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    client::danger::ServerCertVerifier,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::Arc,
    thread,
    time::Instant,
};

const ROOT: &[u8] = include_bytes!("fixtures/root.der");
const CERT: &[u8] = include_bytes!("fixtures/server.der");
const KEY: &[u8] = include_bytes!("fixtures/server-key.der");

#[test]
fn fixture_chain_satisfies_platform_tls_policy() {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = rustls_platform_verifier::Verifier::new_with_extra_roots(
        [CertificateDer::from(ROOT.to_vec())],
        provider.clone(),
    )
    .unwrap();
    let certificate = CertificateDer::from(CERT);
    let name = ServerName::try_from("cpf.test").unwrap();
    let now = UnixTime::now();
    verifier
        .verify_server_cert(&certificate, &[], &name, &[], now)
        .expect("platform rejected the fixture; renew with python3 -B tests/http_tls_fixtures.py");
    let wrong_name = ServerName::try_from("other.test").unwrap();
    assert!(
        verifier
            .verify_server_cert(&certificate, &[], &wrong_name, &[], now)
            .is_err()
    );
    let system_verifier = rustls_platform_verifier::Verifier::new(provider).unwrap();
    assert!(
        system_verifier
            .verify_server_cert(&certificate, &[], &name, &[], now)
            .is_err(),
        "fixture root must never be installed in system trust"
    );
}

fn listener(alpn: &[u8]) -> (TcpListener, Arc<ServerConfig>, SocketAddr) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let mut config =
        ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
            .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(CERT.to_vec())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY.to_vec())),
            )
            .unwrap();
    config.alpn_protocols = vec![alpn.to_vec()];
    (listener, Arc::new(config), address)
}

fn accept(
    listener: &TcpListener,
    config: Arc<ServerConfig>,
) -> StreamOwned<ServerConnection, TcpStream> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(
                    Instant::now() < deadline,
                    "no loopback connection before deadline"
                );
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("loopback accept: {error}"),
        }
    };
    // Windows sockets inherit the listener's non-blocking mode; Unix ones do not.
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    StreamOwned::new(ServerConnection::new(config).unwrap(), socket)
}

fn request(stream: &mut StreamOwned<ServerConnection, TcpStream>) -> String {
    let mut bytes = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !bytes.ends_with(b"\r\n\r\n") {
        assert!(bytes.len() < 8192 && Instant::now() < deadline);
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        bytes.push(byte[0]);
    }
    String::from_utf8(bytes).unwrap()
}

fn fixture_client(address: SocketAddr) -> Client {
    for_test_server(
        vec![CertificateDer::from(ROOT.to_vec())],
        &[("cpf.test", address)],
    )
    .unwrap()
}

async fn send(client: &Client, address: SocketAddr) -> Result<reqwest::Response, reqwest::Error> {
    tokio::time::timeout(
        Duration::from_secs(5),
        client
            .get(format!("https://cpf.test:{}/", address.port()))
            .send(),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn trusted_tls_headers_no_cookies_no_pooling_and_raw_gzip() {
    let (listener, config, address) = listener(b"http/1.1");
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(b"body").unwrap();
    let wire = encoder.finish().unwrap();
    let expected = wire.clone();
    let server = thread::spawn(move || {
        let mut requests = Vec::new();
        let mut held = Vec::new();
        for _ in 0..2 {
            let mut stream = accept(&listener, config.clone());
            requests.push(request(&mut stream));
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Encoding: gzip\r\nSet-Cookie: session=fixture\r\n\r\n", wire.len()).unwrap();
            stream.write_all(&wire).unwrap();
            stream.flush().unwrap();
            // Retain the first connection: the second request must still use
            // a new connection rather than a pooled HTTP/1.1 connection.
            held.push(stream);
        }
        requests
    });
    let client = fixture_client(address);
    for _ in 0..2 {
        let response = send(&client, address).await.unwrap();
        assert_eq!(response.status(), 200);
        let bytes = tokio::time::timeout(Duration::from_secs(5), response.bytes())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bytes.as_ref(), expected);
    }
    for recorded in server.join().unwrap() {
        let lines: Vec<_> = recorded
            .split("\r\n")
            .filter(|line| !line.is_empty())
            .collect();
        assert_eq!(lines[0], "GET / HTTP/1.1");
        let mut headers: Vec<_> = lines[1..]
            .iter()
            .map(|line| line.to_ascii_lowercase())
            .collect();
        headers.sort();
        let mut expected = [
            "accept: text/html".to_owned(),
            "accept-encoding: gzip".to_owned(),
            format!("host: cpf.test:{}", address.port()),
            format!("user-agent: cpforge/{}", env!("CARGO_PKG_VERSION")),
        ];
        expected.sort();
        assert_eq!(headers, expected);
    }
}

#[tokio::test]
async fn missing_test_root_and_h2_only_server_fail_once_before_http() {
    for (alpn, trust_root) in [(b"http/1.1".as_slice(), false), (b"h2".as_slice(), true)] {
        let (listener, config, address) = listener(alpn);
        let server = thread::spawn(move || {
            let mut stream = accept(&listener, config);
            // In TLS 1.3 the server can finish its side of the handshake before
            // the client's certificate rejection arrives. Drive a read through
            // the alert/close and assert the contract's zero HTTP bytes instead.
            let mut byte = [0];
            assert!(
                !matches!(stream.read(&mut byte), Ok(1)),
                "unexpected HTTP data after a rejected TLS connection"
            );
            listener
        });
        let roots = if trust_root {
            vec![CertificateDer::from(ROOT.to_vec())]
        } else {
            Vec::new()
        };
        let client = for_test_server(roots, &[("cpf.test", address)]).unwrap();
        let error = send(&client, address).await.unwrap_err();
        assert!(error.is_connect());
        let listener = server.join().unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[tokio::test]
async fn redirect_and_failed_response_do_not_replay_requests() {
    for redirect in [true, false] {
        let (listener, config, address) = listener(b"http/1.1");
        let server = thread::spawn(move || {
            let mut stream = accept(&listener, config);
            let recorded = request(&mut stream);
            if redirect {
                write!(stream, "HTTP/1.1 302 Found\r\nLocation: https://cpf.test:{}/next\r\nContent-Length: 0\r\n\r\n", address.port()).unwrap();
                stream.flush().unwrap();
            }
            (listener, recorded)
        });
        let result = send(&fixture_client(address), address).await;
        if redirect {
            assert_eq!(result.unwrap().status(), 302);
        } else {
            assert!(result.is_err());
        }
        let (listener, recorded) = server.join().unwrap();
        assert!(recorded.starts_with("GET / HTTP/1.1\r\n"));
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}

#[tokio::test]
async fn environment_proxy_connect_has_no_authorization() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut socket = loop {
            if let Ok((socket, _)) = listener.accept() {
                break socket;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        };
        // Windows sockets inherit the listener's non-blocking mode.
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            assert!(bytes.len() < 8192 && Instant::now() < deadline);
            let mut byte = [0];
            socket.read_exact(&mut byte).unwrap();
            bytes.push(byte[0]);
        }
        socket
            .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\n\r\n")
            .unwrap();
        (listener, String::from_utf8(bytes).unwrap())
    });
    let proxy_url = format!("http://{address}");
    let proxy =
        environment_proxy(|name| (name == "HTTPS_PROXY").then(|| OsString::from(&proxy_url)))
            .unwrap()
            .unwrap();
    let client = builder(tls_config().unwrap()).proxy(proxy).build().unwrap();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        client.get("https://cpf.test/").send(),
    )
    .await
    .unwrap();
    assert!(result.is_err());
    let (listener, recorded) = server.join().unwrap();
    assert!(recorded.starts_with("CONNECT cpf.test:443 HTTP/1.1\r\n"));
    assert!(!recorded.to_ascii_lowercase().contains("authorization:"));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
