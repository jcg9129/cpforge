//! Fixture transport: only the client call is replaced, never the dispatcher.
use super::{
    Failure,
    client::{self, ClientError, HttpClient},
    dispatcher::{BodySource, WireResponse},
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
#[derive(Clone, Debug)]
pub struct Exchange {
    pub method: reqwest::Method,
    pub request_body: Vec<u8>,
    pub request_language: Option<String>,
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
    mismatch: Option<String>,
}
impl Replay {
    pub fn new(exchanges: Vec<Exchange>) -> Self {
        Self(Arc::new(Mutex::new(ReplayState {
            expected: u32::try_from(exchanges.len()).expect("fixture exchange count"),
            exchanges: exchanges.into(),
            consumed: 0,
            mismatch: None,
        })))
    }
    /// Explicit completion check, including early failures and unused exchanges.
    /// Return fixture errors to the binary instead of unwinding its dispatcher.
    pub fn finish(&self, wire_requests: u32) -> Result<(), String> {
        let state = self.0.lock().unwrap();
        if let Some(error) = &state.mismatch {
            return Err(error.clone());
        }
        if let Some(next) = state.exchanges.front() {
            return Err(format!(
                "unconsumed replay exchanges: exchange {} of {}: {} {} (conditional={}, status={}); {} remaining, dispatcher wire_requests={wire_requests}",
                state.consumed + 1,
                state.expected,
                next.method,
                next.url,
                next.conditional,
                next.status,
                state.exchanges.len(),
            ));
        }
        if state.consumed != state.expected {
            return Err(format!(
                "replay exchange count: consumed {}, expected {}",
                state.consumed, state.expected,
            ));
        }
        if wire_requests != state.expected {
            return Err(format!(
                "dispatcher wire count: {wire_requests}, expected {}",
                state.expected,
            ));
        }
        Ok(())
    }
    /// Assertion wrapper for library conformance tests.
    pub fn assert_finished(&self, wire_requests: u32) {
        self.finish(wire_requests).unwrap();
    }
    fn execute(&self, request: Request) -> Result<ReplayResponse, Failure> {
        let mut state = self.0.lock().unwrap();
        if state.mismatch.is_some() {
            return Err(Failure::network("http_replay"));
        }
        let conditional = request.headers().contains_key(header::IF_NONE_MATCH)
            || request.headers().contains_key(header::IF_MODIFIED_SINCE);
        let language_values = request.headers().get_all(header::ACCEPT_LANGUAGE);
        let mut languages = language_values.iter();
        let language = languages.next().map(|v| v.as_bytes());
        let multiple_languages = languages.next().is_some();
        let mismatch = match state.exchanges.front() {
            None => Some(format!(
                "unexpected replay request after {} exchanges: {} {} (conditional={conditional})",
                state.consumed,
                request.method(),
                request.url(),
            )),
            Some(exchange) => {
                let reason = if request.method() != exchange.method {
                    Some("replay method")
                } else if request
                    .body()
                    .and_then(reqwest::Body::as_bytes)
                    .unwrap_or_default()
                    != exchange.request_body
                {
                    Some("replay request body")
                } else if exchange.method == reqwest::Method::POST
                    && request
                        .headers()
                        .get(header::CONTENT_TYPE)
                        .map(|v| v.as_bytes())
                        != Some(b"application/json".as_slice())
                {
                    Some("replay content type")
                } else if multiple_languages
                    || language != exchange.request_language.as_deref().map(str::as_bytes)
                {
                    Some("replay request language")
                } else if request.url().as_str() != exchange.url {
                    Some("replay URL/order")
                } else if conditional != exchange.conditional {
                    Some("replay conditional headers")
                } else {
                    None
                };
                reason.map(|reason| {
                    format!(
                        "{reason} at exchange {} of {}: expected {} {} (conditional={}, status={}), got {} {} (conditional={conditional})",
                        state.consumed + 1,
                        state.expected,
                        exchange.method,
                        exchange.url,
                        exchange.conditional,
                        exchange.status,
                        request.method(),
                        request.url(),
                    )
                })
            }
        };
        if let Some(error) = mismatch {
            state.mismatch = Some(error);
            return Err(Failure::network("http_replay"));
        }
        let exchange = state.exchanges.pop_front().expect("matched exchange");
        state.consumed += 1;
        Ok(ReplayResponse {
            status: exchange.status,
            headers: exchange.headers,
            body: exchange.body,
            offset: 0,
        })
    }
}

#[derive(Debug)]
pub struct Transport {
    client: HttpClient,
    http_client: HttpClient,
    replay: Option<Replay>,
    connect_fault: Option<(Duration, &'static str)>,
    attempts: Arc<std::sync::atomic::AtomicU32>,
}
/// Hosts the fixture server answers for (HTTPS hosts are certificate SANs of
/// `tests/http_tls_fixtures.py`). Requests to any other host are refused.
const FIXTURE_HOSTS: [&str; 49] = [
    "cses.fi",
    "atcoder.jp",
    "codeforces.com",
    "open.kattis.com",
    "yukicoder.me",
    "dmoj.ca",
    "acm.timus.ru",
    "poj.org",
    "www.hackerearth.com",
    "www.hackerrank.com",
    "algotester.com",
    "infoarena.ro",
    "www.dotcpp.com",
    "koistudy.net",
    "acm.ecnu.edu.cn",
    "aceptaelreto.com",
    "jutge.org",
    "laptrinhonline.club",
    "mcpt.ca",
    "coder.husc.edu.vn",
    "acmp.ru",
    "projecteuler.net",
    "qoj.ac",
    "contest.ucup.ac",
    "uoj.ac",
    "usaco.org",
    "www.luogu.com.cn",
    "quera.org",
    "szkopul.edu.pl",
    "acmicpc.net",
    "www.spoj.com",
    "tioj.ck.tp.edu.tw",
    "oj.ntucpc.org",
    "acm.cs.nthu.edu.tw",
    "train.nzoi.org.nz",
    "toph.co",
    "matcomgrader.com",
    "www.codechef.com",
    "zerojudge.tw",
    "informatics.msk.ru",
    "eolymp.com",
    "eolympusercontent.com",
    "oj.uz",
    "static.oj.uz",
    "api.loj.ac",
    "judgeapi.u-aizu.ac.jp",
    "judgedat.u-aizu.ac.jp",
    "v3.api.judge.yosupo.jp",
    "storage.googleapis.com",
];

impl Transport {
    #[cfg(test)]
    pub(crate) fn from_client(client: reqwest::Client) -> Self {
        Self {
            client: HttpClient::from_test_client(client),
            http_client: client::for_plain_test_server(None).unwrap(),
            replay: None,
            connect_fault: None,
            attempts: Arc::default(),
        }
    }
    /// No environment proxy or process singleton is consulted by fixtures.
    pub fn replay(replay: Replay) -> Result<Self, ClientError> {
        Ok(Self {
            client: HttpClient::from_test_client(client::for_test_server(Vec::new(), &[])?),
            http_client: client::for_plain_test_server(None)?,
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
                &FIXTURE_HOSTS
                    .iter()
                    .map(|host| (*host, address))
                    .collect::<Vec<_>>(),
                timing.timeout(10_000),
            )?),
            http_client: client::for_plain_test_server(Some(address))?,
            replay: None,
            connect_fault: None,
            attempts: Arc::default(),
        })
    }
    #[cfg(test)]
    pub(crate) fn with_plain_server(mut self, address: SocketAddr) -> Result<Self, ClientError> {
        self.http_client = client::for_plain_test_server(Some(address))?;
        Ok(self)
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
            (timing.timeout(10_000), "timeout")
        } else {
            (Duration::ZERO, "transport")
        });
        Ok(transport)
    }
    pub fn connection_attempts(&self) -> Arc<std::sync::atomic::AtomicU32> {
        self.attempts.clone()
    }
    #[cfg(test)]
    pub(crate) fn client(&self) -> &HttpClient {
        &self.client
    }
    pub(crate) fn client_for(&self, scheme: &str) -> &HttpClient {
        if scheme == "http" {
            &self.http_client
        } else {
            &self.client
        }
    }
    pub(crate) fn attempt_deadline(
        &self,
        attempt: tokio::time::Instant,
        budget: tokio::time::Instant,
    ) -> tokio::time::Instant {
        // Replay has no socket or scripted delays. Runner scheduling and
        // filesystem writes must not turn an in-process exchange into a timeout.
        // Using budget as the attempt deadline keeps the invocation budget and
        // cancellation active throughout decoding, without an earlier timeout.
        if self.replay.is_some() {
            budget
        } else {
            attempt
        }
    }
    pub(crate) async fn execute(
        &self,
        request: Request,
        connect_failed: &mut bool,
        timing: &Timing,
    ) -> Result<WireResponse, Failure> {
        if let Some(replay) = &self.replay {
            return replay
                .execute(request)
                .map(|response| WireResponse::Replay(Box::new(response)));
        }
        // Every allowed host is also resolved to the local fixture server
        // above, so a test can never reach the real site.
        assert!(
            request
                .url()
                .host_str()
                .is_some_and(|host| FIXTURE_HOSTS.contains(&host)),
            "unexpected fixture host"
        );
        let plain = request.url().scheme() == "http";
        assert!(!plain || request.url().host_str() == Some("poj.org"));
        assert!(plain || request.url().scheme() == "https");
        assert_eq!(
            request.url().port_or_known_default(),
            Some(if plain { 80 } else { 443 }),
            "fixture port"
        );
        self.attempts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Some((delay, reason)) = self.connect_fault {
            *connect_failed = true;
            tokio::time::sleep(delay).await;
            return Err(Failure::network(reason));
        }
        let result = self
            .client_for(request.url().scheme())
            .execute(request)
            .await;
        *connect_failed = result.as_ref().is_err_and(client::ExecuteError::is_connect);
        result
            .map(|response| WireResponse::Network(Box::new(response)))
            .map_err(|error| error.failure(timing))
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
        // Give budget/cancellation checks a scheduling opportunity.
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
    timing: Timing,
) -> Result<(Timing, Option<Transport>, Option<Replay>), crate::error::Error> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct WireExchange {
        method: Option<String>,
        request_body: Option<String>,
        request_language: Option<String>,
        url: String,
        conditional: bool,
        status: u16,
        headers: Vec<(String, String)>,
        #[serde(default)]
        body: String,
        // Raw wire bytes allow invalid UTF-8 to reach the production decoder.
        body_bytes: Option<Vec<u8>>,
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
            method: reqwest::Method::from_bytes(e.method.as_deref().unwrap_or("GET").as_bytes())
                .map_err(|_| invalid("invalid request method".into()))?,
            request_body: e.request_body.unwrap_or_default().into_bytes(),
            request_language: e.request_language,
            url: e.url,
            conditional: e.conditional,
            status: e.status,
            headers,
            body: match e.body_bytes {
                Some(bytes) if e.body.is_empty() => bytes,
                Some(_) => {
                    return Err(invalid("body and body_bytes are mutually exclusive".into()));
                }
                None => e.body.into_bytes(),
            },
        });
    }
    let replay = Replay::new(exchanges);
    let transport = Transport::replay(replay.clone()).map_err(|e| invalid(e.to_string()))?;
    Ok((replay_timing(timing), Some(transport), Some(replay)))
}

pub(super) fn replay_timing(mut timing: Timing) -> Timing {
    // Keep permit spacing, cooldowns and backoffs fast, but use the same 1/10
    // invocation budget as the HTTP conformance suite. At 1/100 the deadline
    // was only 9 s, including cache and problem transaction writes between
    // requests; a slow Windows runner could exhaust it mid-contest. Replay
    // independently exempts the attempt timeout, retaining budget/cancellation.
    timing.test.divisor = 100;
    timing.test.budget = Some(Duration::from_millis(super::permit::BUDGET_TIME / 10));
    timing
}

/// Replayed response timestamps can be fixed independently of the permit clock.
/// Real-time deadlines and reservations continue to advance normally.
pub(super) fn response_time(actual: u64) -> u64 {
    std::env::var("CPF_HTTP_FETCHED_AT_MS").map_or(actual, |value| {
        value.parse().expect("fixture response timestamp")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spacing_fixture_accelerates_waits_without_shortening_timeout_bounds() {
        let mut timing = Timing::default();
        timing.test.divisor = 10;
        assert_eq!(
            timing.timeout(super::super::permit::ATTEMPT),
            Duration::from_secs(3)
        );
        assert_eq!(timing.budget(), Duration::from_secs(90));
        timing.test.unscaled_timeouts = true;
        assert_eq!(timing.duration(2000), Duration::from_millis(200));
        assert_eq!(timing.timeout(10_000), Duration::from_secs(10));
        assert_eq!(
            timing.timeout(super::super::permit::ATTEMPT),
            Duration::from_secs(30)
        );
        assert_eq!(
            timing.timeout(super::super::permit::LOCK_WAIT),
            Duration::from_secs(120)
        );
        assert_eq!(timing.budget(), Duration::from_secs(900));
    }

    #[test]
    fn binary_replay_allows_transaction_time_without_slowing_permit_waits() {
        let timing = replay_timing(Timing::default());
        assert_eq!(timing.duration(2000), Duration::from_millis(20));
        assert_eq!(timing.budget(), Duration::from_secs(90));
        let mut ordinary = timing.clone();
        ordinary.test.budget = None;
        assert_eq!(ordinary.budget(), Duration::from_secs(9));
        assert_eq!(Timing::default().budget(), Duration::from_secs(900));
    }

    #[test]
    fn server_transport_keeps_the_attempt_deadline() {
        let timing = Timing::default();
        let transport = Transport::server("127.0.0.1:443".parse().unwrap(), &timing).unwrap();
        let attempt = tokio::time::Instant::now();
        let budget = attempt + Duration::from_secs(60);
        assert_eq!(transport.attempt_deadline(attempt, budget), attempt);
    }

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
            method: reqwest::Method::GET,
            request_body: Vec::new(),
            request_language: None,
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
    fn extra_request_fails() {
        let replay = Replay::new(Vec::new());
        assert!(replay.execute(request("https://cses.fi/task/1")).is_err());
        let error = replay.finish(1).unwrap_err();
        assert!(error.contains("unexpected replay request after 0 exchanges"));
        assert!(error.contains("GET https://cses.fi/task/1"));
    }
    #[test]
    fn wrong_request_fails() {
        let replay = Replay::new(vec![exchange()]);
        assert!(replay.execute(request("https://cses.fi/task/2")).is_err());
        let error = replay.finish(1).unwrap_err();
        assert!(error.contains("replay URL/order at exchange 1 of 1"));
        assert!(error.contains("expected GET https://cses.fi/task/1"));
        assert!(error.contains("got GET https://cses.fi/task/2"));
        // Retrying cannot replace the evidence for the first mismatch.
        assert!(replay.execute(request("https://cses.fi/task/1")).is_err());
        assert_eq!(replay.finish(2).unwrap_err(), error);
    }
    #[test]
    fn post_replay_requires_exact_method_body_and_content_type() {
        let doc: toml_edit::DocumentMut =
            include_str!("../../tests/fixtures/sites/loj/ordinary/case.toml")
                .parse()
                .unwrap();
        let expected = doc["exchange"]
            .as_array_of_tables()
            .unwrap()
            .get(0)
            .unwrap();
        let body = expected["request_body"].as_str().unwrap();
        let url = expected["url"].as_str().unwrap();
        for (method, sent, content_type, reason) in [
            (
                reqwest::Method::GET,
                body.to_owned(),
                "application/json",
                "replay method",
            ),
            (
                reqwest::Method::POST,
                String::new(),
                "application/json",
                "replay request body",
            ),
            (
                reqwest::Method::POST,
                body.replace("true", "false"),
                "application/json",
                "replay request body",
            ),
            (
                reqwest::Method::POST,
                body.replace("1,", "2,"),
                "application/json",
                "replay request body",
            ),
            (
                reqwest::Method::POST,
                format!("{body} "),
                "application/json",
                "replay request body",
            ),
            (
                reqwest::Method::POST,
                body.to_owned(),
                "text/plain",
                "replay content type",
            ),
        ] {
            let mut exchange = exchange();
            exchange.method = reqwest::Method::POST;
            exchange.url = url.into();
            exchange.request_body = body.as_bytes().to_vec();
            let replay = Replay::new(vec![exchange]);
            let mut request = Request::new(method, reqwest::Url::parse(url).unwrap());
            *request.body_mut() = Some(sent.into());
            request
                .headers_mut()
                .insert(header::CONTENT_TYPE, content_type.parse().unwrap());
            assert!(replay.execute(request).is_err());
            assert!(replay.finish(1).unwrap_err().contains(reason));
        }
    }
    #[test]
    fn replay_requires_the_exact_fixed_language() {
        for (sent, duplicate) in [
            (None, false),
            (Some("en"), false),
            (Some("pl,en"), false),
            (Some("pl"), true),
            (Some("pl"), false),
        ] {
            let mut exchange = exchange();
            exchange.request_language = Some("pl".into());
            let replay = Replay::new(vec![exchange]);
            let mut request = request("https://cses.fi/task/1");
            if let Some(language) = sent {
                request
                    .headers_mut()
                    .insert(header::ACCEPT_LANGUAGE, language.parse().unwrap());
            }
            if duplicate {
                request
                    .headers_mut()
                    .append(header::ACCEPT_LANGUAGE, "en".parse().unwrap());
            }
            if sent == Some("pl") && !duplicate {
                replay.execute(request).unwrap();
                replay.assert_finished(1);
            } else {
                assert!(replay.execute(request).is_err());
                assert!(
                    replay
                        .finish(1)
                        .unwrap_err()
                        .contains("replay request language")
                );
            }
        }
    }
    #[test]
    fn wrong_conditionals_fail() {
        let mut exchange = exchange();
        exchange.conditional = true;
        let replay = Replay::new(vec![exchange]);
        assert!(replay.execute(request("https://cses.fi/task/1")).is_err());
        let error = replay.finish(1).unwrap_err();
        assert!(error.contains("replay conditional headers at exchange 1 of 1"));
        assert!(error.contains("conditional=true"));
        assert!(error.contains("conditional=false"));
    }
    #[test]
    fn missing_request_fails() {
        let replay = Replay::new(vec![exchange(), exchange()]);
        replay.execute(request("https://cses.fi/task/1")).unwrap();
        let error = replay.finish(1).unwrap_err();
        assert!(error.contains("unconsumed replay exchanges: exchange 2 of 2"));
        assert!(error.contains("GET https://cses.fi/task/1 (conditional=false, status=200)"));
        assert!(error.contains("1 remaining, dispatcher wire_requests=1"));
    }
    #[test]
    fn wrong_wire_count_fails() {
        let replay = Replay::new(vec![exchange()]);
        replay.execute(request("https://cses.fi/task/1")).unwrap();
        assert_eq!(
            replay.finish(2).unwrap_err(),
            "dispatcher wire count: 2, expected 1"
        );
    }
}
