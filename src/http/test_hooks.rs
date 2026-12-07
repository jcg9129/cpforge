//! Fixture transport: only the client call is replaced, never the dispatcher.
use super::{
    Failure,
    client::{self, ClientError, HttpClient},
    dispatcher::{BodySource, WireResponse, observed_transport_failure},
    permit::Timing,
};
use reqwest::{
    Request,
    header::{self, HeaderMap},
};
use std::{
    collections::VecDeque,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

/// Per-attempt evidence, retained across retries so a later EOF cannot hide
/// the original timeout or body-read failure. This is never a production log.
#[derive(Clone, Debug, Default)]
pub struct Diagnostics(pub Arc<Mutex<Vec<AttemptTrace>>>);

#[derive(Debug, Default)]
pub struct AttemptTrace {
    pub body_received: usize,
    pub outcome: Option<(&'static str, &'static str)>,
    pub error_sources: Vec<String>,
}
impl Diagnostics {
    pub(crate) fn start(&self) {
        self.0.lock().unwrap().push(AttemptTrace::default());
    }
    pub(crate) fn received(&self, bytes: usize) {
        if let Some(attempt) = self.0.lock().unwrap().last_mut() {
            attempt.body_received += bytes;
        }
    }
    pub(crate) fn error(&self, mut error: &(dyn std::error::Error + 'static)) {
        let mut attempts = self.0.lock().unwrap();
        let Some(attempt) = attempts.last_mut() else {
            return;
        };
        loop {
            attempt.error_sources.push(format!("{error:?}: {error}"));
            // io::Error::source() skips its payload, which can itself be a
            // nested io::Error or a rustls error from hyper's connector.
            let source = error
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::get_ref)
                .map(|inner| inner as &(dyn std::error::Error + 'static))
                .or_else(|| error.source());
            match source {
                Some(source) => error = source,
                None => break,
            }
        }
    }
    pub(crate) fn finish(&self, outcome: (&'static str, &'static str)) {
        if let Some(attempt) = self.0.lock().unwrap().last_mut() {
            attempt.outcome = Some(outcome);
        }
    }
}

/// An ordered exchange. `body` contains the actual encoded wire body, so even
/// intentionally corrupt gzip passes through the production content decoder.
#[derive(Debug)]
pub struct Exchange {
    pub url: String,
    pub conditional: bool,
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Replay(Arc<Mutex<ReplayState>>);
#[derive(Debug)]
struct ReplayState {
    exchanges: VecDeque<Exchange>,
    expected: u32,
    consumed: u32,
}
impl Replay {
    pub fn new(exchanges: Vec<Exchange>) -> Self {
        Self(Arc::new(Mutex::new(ReplayState {
            expected: u32::try_from(exchanges.len()).expect("fixture exchange count"),
            exchanges: exchanges.into(),
            consumed: 0,
        })))
    }
    /// Explicit completion check, including early failures and unused exchanges.
    pub fn assert_finished(&self, wire_requests: u32) {
        let state = self.0.lock().unwrap();
        assert!(state.exchanges.is_empty(), "unconsumed replay exchanges");
        assert_eq!(state.consumed, state.expected, "replay exchange count");
        assert_eq!(wire_requests, state.expected, "dispatcher wire count");
    }
    fn execute(&self, request: Request) -> ReplayResponse {
        let mut state = self.0.lock().unwrap();
        let exchange = state
            .exchanges
            .pop_front()
            .expect("unexpected replay request");
        assert_eq!(request.method(), reqwest::Method::GET, "replay method");
        assert_eq!(request.url().as_str(), exchange.url, "replay URL/order");
        let conditional = request.headers().contains_key(header::IF_NONE_MATCH)
            || request.headers().contains_key(header::IF_MODIFIED_SINCE);
        assert_eq!(
            conditional, exchange.conditional,
            "replay conditional headers"
        );
        state.consumed += 1;
        ReplayResponse {
            status: exchange.status,
            headers: exchange.headers,
            body: exchange.body,
            offset: 0,
        }
    }
}

#[derive(Debug)]
pub struct Transport {
    client: HttpClient,
    replay: Option<Replay>,
    connect_fault: Option<(Duration, &'static str)>,
    attempts: Arc<std::sync::atomic::AtomicU32>,
}
impl Transport {
    /// No environment proxy or process singleton is consulted by fixtures.
    pub fn replay(replay: Replay) -> Result<Self, ClientError> {
        Ok(Self {
            client: HttpClient::from_test_client(client::for_test_server(Vec::new(), &[])?),
            replay: Some(replay),
            connect_fault: None,
            attempts: Arc::default(),
        })
    }
    pub fn server(address: SocketAddr, timing: &Timing) -> Result<Self, ClientError> {
        let roots = vec![rustls::pki_types::CertificateDer::from(
            include_bytes!("client/fixtures/root.der").to_vec(),
        )];
        Ok(Self {
            client: HttpClient::from_test_client(client::for_test_server_scaled(
                roots,
                &[("cses.fi", address), ("atcoder.jp", address)],
                timing.duration(10_000),
            )?),
            replay: None,
            connect_fault: None,
            attempts: Arc::default(),
        })
    }
    /// A refused connection or a blackholed TCP handshake, bounded by the same
    /// scaled connect timeout as the real client. Never writes an HTTP request.
    pub fn connection_failure(
        address: SocketAddr,
        timing: &Timing,
        blackhole: bool,
    ) -> Result<Self, ClientError> {
        let mut transport = Self::server(address, timing)?;
        transport.connect_fault = Some(if blackhole {
            (timing.duration(10_000), "timeout")
        } else {
            (Duration::ZERO, "transport")
        });
        Ok(transport)
    }
    pub fn connection_attempts(&self) -> Arc<std::sync::atomic::AtomicU32> {
        self.attempts.clone()
    }
    pub(crate) fn client(&self) -> &HttpClient {
        &self.client
    }
    pub(crate) async fn execute(
        &self,
        request: Request,
        connect_failed: &mut bool,
        timing: &Timing,
    ) -> Result<WireResponse, Failure> {
        if let Some(replay) = &self.replay {
            return Ok(WireResponse::Replay(Box::new(replay.execute(request))));
        }
        assert!(
            matches!(request.url().host_str(), Some("cses.fi" | "atcoder.jp")),
            "unexpected fixture host"
        );
        assert_eq!(request.url().scheme(), "https", "fixture scheme");
        assert_eq!(
            request.url().port_or_known_default(),
            Some(443),
            "fixture port"
        );
        self.attempts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some((delay, reason)) = self.connect_fault {
            *connect_failed = true;
            tokio::time::sleep(delay).await;
            return Err(Failure::network(reason));
        }
        let result = self.client.execute(request).await;
        *connect_failed = result.as_ref().is_err_and(reqwest::Error::is_connect);
        result
            .map(|response| WireResponse::Network(Box::new(response)))
            .map_err(|error| observed_transport_failure(error, timing))
    }
}

#[derive(Debug)]
pub(crate) struct ReplayResponse {
    pub status: u16,
    pub headers: HeaderMap,
    body: Vec<u8>,
    offset: usize,
}
impl BodySource for ReplayResponse {
    fn headers(&self) -> &HeaderMap {
        &self.headers
    }
    fn content_length(&self) -> Option<u64> {
        self.headers
            .get(header::CONTENT_LENGTH)?
            .to_str()
            .ok()?
            .parse()
            .ok()
    }
    async fn next_chunk(&mut self, _timing: &Timing) -> Result<Option<impl AsRef<[u8]>>, Failure> {
        // Give the same deadline/cancellation checks a scheduling opportunity.
        tokio::time::sleep(Duration::ZERO).await;
        if self.offset == self.body.len() {
            return Ok(None);
        }
        let start = self.offset;
        self.offset = (start + super::body::WIRE_STEP).min(self.body.len());
        Ok(Some(&self.body[start..self.offset]))
    }
}

/// Binary harness: an explicit replay file replaces every client call. A bad
/// fixture fails before dispatch, so tests cannot fall back to the network.
pub(crate) fn invocation(
    mut timing: Timing,
) -> Result<(Timing, Option<Transport>, Option<Replay>), crate::error::Error> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct WireExchange {
        url: String,
        conditional: bool,
        status: u16,
        headers: Vec<(String, String)>,
        body: String,
    }
    let Some(path) = std::env::var_os("CPF_HTTP_REPLAY") else {
        return Ok((timing, None, None));
    };
    let invalid = |e: String| crate::error::Error::Workspace(format!("invalid HTTP replay: {e}"));
    let bytes = std::fs::read(path).map_err(|e| invalid(e.to_string()))?;
    let wire: Vec<WireExchange> =
        serde_json::from_slice(&bytes).map_err(|e| invalid(e.to_string()))?;
    let mut exchanges = Vec::new();
    for e in wire {
        let mut headers = HeaderMap::new();
        for (name, value) in e.headers {
            headers.append(
                header::HeaderName::from_bytes(name.as_bytes())
                    .map_err(|e| invalid(e.to_string()))?,
                header::HeaderValue::from_str(&value).map_err(|e| invalid(e.to_string()))?,
            );
        }
        exchanges.push(Exchange {
            url: e.url,
            conditional: e.conditional,
            status: e.status,
            headers,
            body: e.body.into_bytes(),
        });
    }
    timing.test.divisor = 100;
    let replay = Replay::new(exchanges);
    let transport = Transport::replay(replay.clone()).map_err(|e| invalid(e.to_string()))?;
    Ok((timing, Some(transport), Some(replay)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_keep_nested_sources_and_each_attempts_bytes() {
        let diagnostics = Diagnostics::default();
        diagnostics.start();
        diagnostics.received(16);
        diagnostics.received(7);
        let error = std::io::Error::other(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            rustls::Error::NoApplicationProtocol,
        ));
        diagnostics.error(&error);
        diagnostics.finish(("network", "transport"));
        diagnostics.start();
        diagnostics.received(4);
        diagnostics.finish(("success", ""));
        let attempts = diagnostics.0.lock().unwrap();
        assert_eq!(attempts.len(), 2);
        assert_eq!(attempts[0].body_received, 23);
        assert_eq!(attempts[0].outcome, Some(("network", "transport")));
        assert_eq!(attempts[0].error_sources.len(), 3);
        assert!(attempts[0].error_sources[0].contains("Other"));
        assert!(attempts[0].error_sources[1].contains("InvalidData"));
        assert!(attempts[0].error_sources[2].contains("NoApplicationProtocol"));
        assert_eq!(attempts[1].body_received, 4);
        assert_eq!(attempts[1].outcome, Some(("success", "")));
        assert!(attempts[1].error_sources.is_empty());
    }

    fn exchange() -> Exchange {
        Exchange {
            url: "https://cses.fi/task/1".into(),
            conditional: false,
            status: 200,
            headers: HeaderMap::new(),
            body: Vec::new(),
        }
    }
    fn request(url: &str) -> Request {
        Request::new(reqwest::Method::GET, reqwest::Url::parse(url).unwrap())
    }
    #[test]
    #[should_panic(expected = "unexpected replay request")]
    fn extra_request_fails() {
        Replay::new(Vec::new()).execute(request("https://cses.fi/task/1"));
    }
    #[test]
    #[should_panic(expected = "replay URL/order")]
    fn wrong_request_fails() {
        Replay::new(vec![exchange()]).execute(request("https://cses.fi/task/2"));
    }
    #[test]
    #[should_panic(expected = "replay conditional headers")]
    fn wrong_conditionals_fail() {
        let mut exchange = exchange();
        exchange.conditional = true;
        Replay::new(vec![exchange]).execute(request("https://cses.fi/task/1"));
    }
    #[test]
    #[should_panic(expected = "unconsumed replay exchanges")]
    fn missing_request_fails() {
        Replay::new(vec![exchange()]).assert_finished(0);
    }
    #[test]
    #[should_panic(expected = "dispatcher wire count")]
    fn wrong_wire_count_fails() {
        let replay = Replay::new(vec![exchange()]);
        replay.execute(request("https://cses.fi/task/1"));
        replay.assert_finished(2);
    }
}
