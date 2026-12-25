//! Local HTTP/TLS fixture: a tokio accept loop and bounded blocking workers.
//! No TLS runtime adapter or additional dependency is needed.
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[derive(Clone, Debug)]
pub(super) struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub path: Option<String>,
    pub method: &'static str,
    pub declared_length: Option<usize>,
    pub chunked: bool,
    pub headers_delay: Duration,
    pub chunk_delay: Duration,
    pub chunk_size: usize,
    pub close: bool,
}
impl Reply {
    pub fn new(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: b"page".to_vec(),
            path: None,
            method: "GET",
            declared_length: None,
            chunked: false,
            headers_delay: Duration::ZERO,
            chunk_delay: Duration::ZERO,
            chunk_size: 16 * 1024,
            close: false,
        }
    }
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
    pub fn body(mut self, body: Vec<u8>) -> Self {
        self.body = body;
        self
    }
    pub fn post(mut self) -> Self {
        self.method = "POST";
        self
    }
    pub fn path(mut self, path: &str) -> Self {
        self.path = Some(path.to_owned());
        self
    }
}

#[derive(Clone, Debug)]
pub(super) struct Request {
    pub connection: usize,
    pub text: String,
    pub body: Vec<u8>,
    pub arrival: u64,
    pub end: u64,
    /// Body plaintext accepted by rustls; a later flush can still fail.
    pub body_written: usize,
    pub response_error: Option<String>,
}
#[derive(Debug, Default)]
pub(super) struct Trace {
    pub connections: usize,
    pub requests: Vec<Request>,
    errors: Vec<String>,
}

pub(super) struct Server {
    pub address: SocketAddr,
    pub trace: Arc<Mutex<Trace>>,
    replies: Arc<Mutex<VecDeque<Reply>>>,
    stop: Arc<AtomicBool>,
    shutdown: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}
impl Server {
    pub async fn start(replies: Vec<Reply>) -> Self {
        Self::with_alpn(replies, b"http/1.1").await
    }
    pub async fn with_alpn(replies: Vec<Reply>, alpn: &[u8]) -> Self {
        Self::build(replies, alpn, false, false).await
    }
    pub async fn unordered(replies: Vec<Reply>) -> Self {
        Self::build(replies, b"http/1.1", true, false).await
    }
    pub async fn unordered_plain(replies: Vec<Reply>) -> Self {
        Self::build(replies, b"http/1.1", true, true).await
    }
    pub async fn start_plain(replies: Vec<Reply>) -> Self {
        Self::build(replies, b"http/1.1", false, true).await
    }
    async fn build(replies: Vec<Reply>, alpn: &[u8], unordered: bool, plain: bool) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut config =
            ServerConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
                .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![CertificateDer::from(
                        include_bytes!("client/fixtures/server.der").to_vec(),
                    )],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                        include_bytes!("client/fixtures/server-key.der").to_vec(),
                    )),
                )
                .unwrap();
        config.alpn_protocols = vec![alpn.to_vec()];
        let config = Arc::new(config);
        let trace = Arc::new(Mutex::new(Trace::default()));
        let replies = Arc::new(Mutex::new(VecDeque::from(replies)));
        let stop = Arc::new(AtomicBool::new(false));
        let (shutdown, mut receiver) = oneshot::channel();
        let (trace_task, replies_task, stop_task) = (trace.clone(), replies.clone(), stop.clone());
        let task = tokio::spawn(async move {
            let mut workers = Vec::new();
            loop {
                let socket = tokio::select! {
                    biased;
                    _ = &mut receiver => break,
                    socket = listener.accept() => socket.unwrap().0,
                };
                let connection = {
                    let mut trace = trace_task.lock().unwrap();
                    trace.connections += 1;
                    trace.connections
                };
                let (config, trace, replies, stop) = (
                    config.clone(),
                    trace_task.clone(),
                    replies_task.clone(),
                    stop_task.clone(),
                );
                workers.push(tokio::task::spawn_blocking(move || {
                    let socket = socket.into_std().unwrap();
                    // Windows inherits non-blocking mode from the listener.
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(4)))
                        .unwrap();
                    socket
                        .set_write_timeout(Some(Duration::from_secs(4)))
                        .unwrap();
                    serve(
                        socket,
                        if plain { None } else { Some(config) },
                        connection,
                        trace,
                        replies,
                        (stop, unordered),
                    );
                }));
            }
            stop_task.store(true, Ordering::SeqCst);
            for worker in workers {
                worker.await.unwrap();
            }
        });
        Self {
            address,
            trace,
            replies,
            stop,
            shutdown: Some(shutdown),
            task: Some(task),
        }
    }
    pub async fn finish(self, expected: usize) -> Vec<Request> {
        self.finish_inner(expected, true).await
    }
    pub async fn finish_partial(self, expected: usize) -> Vec<Request> {
        self.finish_inner(expected, false).await
    }
    async fn finish_inner(mut self, expected: usize, complete: bool) -> Vec<Request> {
        let _ = self.shutdown.take().unwrap().send(());
        tokio::time::timeout(Duration::from_secs(6), self.task.take().unwrap())
            .await
            .unwrap()
            .unwrap();
        let trace = self.trace.lock().unwrap();
        assert!(trace.errors.is_empty(), "server script: {:?}", trace.errors);
        assert_eq!(trace.requests.len(), expected, "server wire count");
        assert!(
            !complete || self.replies.lock().unwrap().is_empty(),
            "unused server replies"
        );
        trace.requests.clone()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
    }
}
fn delay(duration: Duration, stop: &AtomicBool) -> bool {
    let end = Instant::now() + duration;
    while Instant::now() < end {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(
            end.saturating_duration_since(Instant::now())
                .min(Duration::from_millis(5)),
        );
    }
    !stop.load(Ordering::SeqCst)
}
/// Both modes share request framing, reply scripts, deadlines and trace counts.
enum Connection {
    Tls(Box<StreamOwned<ServerConnection, TcpStream>>),
    Plain(TcpStream),
}
impl Connection {
    fn socket(&mut self) -> &mut TcpStream {
        match self {
            Self::Tls(stream) => &mut stream.sock,
            Self::Plain(socket) => socket,
        }
    }
}
impl Read for Connection {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Tls(stream) => stream.read(buf),
            Self::Plain(socket) => socket.read(buf),
        }
    }
}
impl Write for Connection {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Tls(stream) => stream.write(buf),
            Self::Plain(socket) => socket.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Tls(stream) => stream.flush(),
            Self::Plain(socket) => socket.flush(),
        }
    }
}

fn serve(
    socket: TcpStream,
    config: Option<Arc<ServerConfig>>,
    connection: usize,
    trace: Arc<Mutex<Trace>>,
    replies: Arc<Mutex<VecDeque<Reply>>>,
    controls: (Arc<AtomicBool>, bool),
) {
    let (stop, unordered) = controls;
    let mut stream = match config {
        Some(config) => Connection::Tls(Box::new(StreamOwned::new(
            ServerConnection::new(config).unwrap(),
            socket,
        ))),
        None => Connection::Plain(socket),
    };
    let mut bytes = Vec::new();
    let read_deadline = Instant::now() + Duration::from_secs(4);
    while !bytes.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        if bytes.len() >= 8192
            || Instant::now() >= read_deadline
            || stream.read_exact(&mut byte).is_err()
        {
            return;
        }
        bytes.push(byte[0]);
    }
    let text = String::from_utf8(bytes).unwrap();
    let length = text
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    if length > 8192 || Instant::now() >= read_deadline {
        return;
    }
    let mut body = vec![0; length];
    if stream.read_exact(&mut body).is_err() {
        return;
    }
    let index = {
        let mut trace = trace.lock().unwrap();
        let index = trace.requests.len();
        trace.requests.push(Request {
            connection,
            text: text.clone(),
            body,
            arrival: now(),
            end: 0,
            body_written: 0,
            response_error: None,
        });
        index
    };
    let reply = {
        let mut replies = replies.lock().unwrap();
        if unordered {
            let path = text.split_ascii_whitespace().nth(1).unwrap();
            replies
                .iter()
                .position(|reply| reply.path.as_deref() == Some(path))
                .and_then(|index| replies.remove(index))
        } else {
            replies.pop_front()
        }
    };
    if let Some(reply) = reply {
        if let Some(path) = &reply.path {
            if !text.starts_with(&format!("{} {path} HTTP/1.1\r\n", reply.method)) {
                trace
                    .lock()
                    .unwrap()
                    .errors
                    .push(format!("unexpected request at exchange {index}"));
            }
        }
        let result = respond(&mut stream, &reply, &stop, |count| {
            trace.lock().unwrap().requests[index].body_written += count;
        });
        {
            let mut trace = trace.lock().unwrap();
            trace.requests[index].response_error = result.err().map(|error| format!("{error:?}"));
            trace.requests[index].end = now();
        }
        // After the trace, so lingering never changes recorded timings.
        linger(&mut stream);
    } else {
        trace
            .lock()
            .unwrap()
            .errors
            .push("unexpected wire request".to_owned());
    }
}
/// End the connection with a FIN, as dropping the socket did, but read
/// until the client closes first: closing with unread client bytes makes
/// some kernels (macOS) send RST, which can discard response bytes the
/// client has not read yet and turn a cap or framing outcome into a reset.
fn linger(stream: &mut Connection) {
    use std::io::Read as _;
    let _ = stream.socket().shutdown(std::net::Shutdown::Write);
    let _ = stream
        .socket()
        .set_read_timeout(Some(std::time::Duration::from_secs(2)));
    let mut buffer = [0u8; 4096];
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        match stream.socket().read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}
fn respond(
    stream: &mut Connection,
    reply: &Reply,
    stop: &AtomicBool,
    mut written: impl FnMut(usize),
) -> std::io::Result<()> {
    if reply.close || !delay(reply.headers_delay, stop) {
        return Ok(());
    }
    if reply.body.len() >= super::body::WIRE_CAP {
        // A cap-sized gzip body can make the reader spend much longer decoding
        // than a small response. Do not truncate it on socket backpressure
        // before the client's production attempt deadline (30 seconds).
        stream
            .socket()
            .set_write_timeout(Some(Duration::from_secs(30)))?;
    }
    write!(stream, "HTTP/1.1 {} Fixture\r\n", reply.status)?;
    for (name, value) in &reply.headers {
        write!(stream, "{name}: {value}\r\n")?;
    }
    // A validating response has no message body or body framing.
    if reply.status != 304 {
        if reply.chunked {
            write!(stream, "Transfer-Encoding: chunked\r\n")?;
        } else {
            write!(
                stream,
                "Content-Length: {}\r\n",
                reply.declared_length.unwrap_or(reply.body.len())
            )?;
        }
    }
    write!(stream, "Connection: close\r\n\r\n")?;
    stream.flush()?;
    if reply.status == 304 {
        return close_notify(stream);
    }
    for chunk in reply.body.chunks(reply.chunk_size) {
        if !delay(reply.chunk_delay, stop) {
            return Ok(());
        }
        if reply.chunked {
            write!(stream, "{:x}\r\n", chunk.len())?;
        }
        stream.write_all(chunk)?;
        written(chunk.len());
        if reply.chunked {
            stream.write_all(b"\r\n")?;
        }
        stream.flush()?;
    }
    if reply.chunked {
        stream.write_all(b"0\r\n\r\n")?;
        stream.flush()?;
    }
    if reply.chunked || reply.declared_length.unwrap_or(reply.body.len()) == reply.body.len() {
        close_notify(stream)?;
    }
    Ok(())
}

fn close_notify(stream: &mut Connection) -> std::io::Result<()> {
    if let Connection::Tls(stream) = stream {
        stream.conn.send_close_notify();
    }
    // In rustls 0.23.46, flush loops over write_tls until wants_write is false.
    // Flush the alert as well as the final body records before linger sends FIN.
    stream.flush()
}
