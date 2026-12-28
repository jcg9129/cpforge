//! One HTTP/1.x request per connection. No CORS headers, keep-alive or chunking.
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::TcpStream,
    time::{Duration, Instant},
};

pub(crate) const BODY_CAP: usize = 32 * 1024 * 1024;
const HEADER_CAP: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
pub(super) type Rejection = (u16, &'static str);

pub(super) fn receive(stream: &mut TcpStream, port: u16) -> Result<Vec<u8>, Rejection> {
    stream
        .set_nonblocking(false)
        .map_err(|_| (400, "cannot set blocking mode"))?;
    stream
        .set_write_timeout(Some(TIMEOUT))
        .map_err(|_| (400, "cannot set timeout"))?;
    let deadline = Instant::now() + TIMEOUT;
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    let header_end = loop {
        if let Some(end) = bytes.windows(4).position(|s| s == b"\r\n\r\n") {
            if end + 4 > HEADER_CAP {
                return Err((431, "headers too large"));
            }
            break end + 4;
        }
        if bytes.len() >= HEADER_CAP {
            return Err((431, "headers too large"));
        }
        read(stream, deadline, &mut buffer, &mut bytes)?;
    };
    let headers =
        std::str::from_utf8(&bytes[..header_end]).map_err(|_| (400, "invalid headers"))?;
    let mut lines = headers.split("\r\n");
    let first: Vec<_> = lines.next().unwrap_or("").split(' ').collect();
    if first.len() != 3 || !["HTTP/1.1", "HTTP/1.0"].contains(&first[2]) {
        return Err((400, "invalid request line"));
    }
    if first[1] != "/" {
        return Err((404, "only / is accepted"));
    }
    if first[0] != "POST" {
        return Err((405, "only POST is accepted"));
    }
    let mut fields = BTreeMap::new();
    for line in lines.take_while(|line| !line.is_empty()) {
        let (key, value) = line.split_once(':').ok_or((400, "invalid header"))?;
        if key.is_empty()
            || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || value.bytes().any(|c| c < 32 && c != b'\t' || c == 127)
            || fields
                .insert(key.to_ascii_lowercase(), value.trim())
                .is_some()
        {
            return Err((400, "invalid or duplicate header"));
        }
    }
    let host = fields.get("host").ok_or((400, "Host is required"))?;
    if ![
        format!("localhost:{port}"),
        format!("127.0.0.1:{port}"),
        format!("[::1]:{port}"),
    ]
    .iter()
    .any(|v| v.eq_ignore_ascii_case(host))
    {
        return Err((403, "Host must name the loopback listening port"));
    }
    if let Some(origin) = fields.get("origin") {
        let origin = origin.to_ascii_lowercase();
        if !origin.starts_with("moz-extension://") && !origin.starts_with("chrome-extension://") {
            return Err((403, "web page Origin is forbidden"));
        }
    }
    if fields.get("content-type").is_none_or(|v| {
        !v.split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case("application/json")
    }) {
        return Err((415, "Content-Type must be application/json"));
    }
    if fields.contains_key("transfer-encoding") {
        return Err((400, "Transfer-Encoding is unsupported; use Content-Length"));
    }
    let length = fields
        .get("content-length")
        .ok_or((411, "Content-Length is required"))?;
    if length.is_empty() || !length.bytes().all(|b| b.is_ascii_digit()) {
        return Err((400, "invalid Content-Length"));
    }
    let length: usize = length.parse().map_err(|_| (413, "body too large"))?;
    if length > BODY_CAP {
        return Err((413, "body exceeds 32 MiB limit"));
    }
    let mut body = bytes.split_off(header_end);
    while body.len() < length {
        read(
            stream,
            deadline,
            &mut buffer[..8192.min(length - body.len())],
            &mut body,
        )?;
    }
    body.truncate(length);
    Ok(body)
}
fn read(
    stream: &mut TcpStream,
    deadline: Instant,
    buffer: &mut [u8],
    bytes: &mut Vec<u8>,
) -> Result<(), Rejection> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or((408, "request timed out"))?;
    stream
        .set_read_timeout(Some(remaining))
        .map_err(|_| (400, "cannot set timeout"))?;
    let n = stream.read(buffer).map_err(|e| {
        if matches!(
            e.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ) {
            (408, "request timed out")
        } else {
            (400, "cannot read request")
        }
    })?;
    if n == 0 {
        return Err((400, "incomplete request"));
    }
    bytes.extend_from_slice(&buffer[..n]);
    Ok(())
}
/// Respond to a rejected request, then linger briefly: closing a socket with
/// unread request bytes makes the kernel reset the connection, which can
/// discard the response before the client reads it. Bounded in time and
/// bytes so one client cannot hold the single-connection loop.
pub(super) fn respond_rejected(stream: &mut TcpStream, status: u16) {
    respond(stream, status);
    let _ = stream.flush();
    if stream.shutdown(std::net::Shutdown::Write).is_err() {
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut buffer = [0; 8192];
    let mut drained = 0usize;
    while drained < 1024 * 1024 {
        let Some(left) = deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
        else {
            break;
        };
        if stream.set_read_timeout(Some(left)).is_err() {
            break;
        }
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => drained += n,
        }
    }
}
pub(super) fn respond(stream: &mut TcpStream, status: u16) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        431 => "Request Header Fields Too Large",
        _ => "Internal Server Error",
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
}
