//! Sequential invocation budget, redirects and retries over the host permit.
use super::{
    Failure,
    body::{BodyDecoder, BodyError, BodyProgress, Encoding},
    client::{self, ClientError},
    outcome::Headers,
    permit::{self, Host, PermitStore, REQUESTS},
};
use crate::supervisor::CancelToken;
use reqwest::{
    Url,
    header::{self, HeaderMap},
};
use sha2::{Digest, Sha256};
use std::future::Future;
use tokio::time::Instant;

// The advisory smoke can lower, never increase, the production ceiling.
// Invalid values fail closed before a permit or wire request.
fn smoke_request_limit(value: Option<&std::ffi::OsStr>) -> u32 {
    value.map_or(REQUESTS, |value| {
        value
            .to_str()
            .and_then(|text| text.parse::<u32>().ok())
            .filter(|&limit| (1..=24).contains(&limit))
            .unwrap_or(0)
    })
}

/// Adapters implement identity/login checks and their ordered body marker table.
/// Callbacks must do no I/O or blocking work. Online body classification runs
/// before the outcome write; parsing follows a successful response.
pub trait Policy {
    fn redirect(&self, target: &Url) -> Result<(), Failure>;
    fn body(&self, status: u16, headers: &HeaderMap, body: &[u8]) -> Result<(), Failure>;
    /// Adapt transport refusals before cache eviction and adapter reporting.
    fn failure(&self, error: Failure) -> Failure {
        error
    }
    fn body_limits(&self) -> (usize, usize) {
        (super::body::WIRE_CAP, super::body::DECODED_CAP)
    }
    fn redirect_response(&self, _: u16, _: u32, target: &Url) -> Result<(), Failure> {
        self.redirect(target)
    }
    fn follows_redirects(&self) -> bool {
        true
    }
}

/// Fixed adapter request bytes: LibreOJ POST body and Szkopuł language header.
#[derive(Debug)]
pub(crate) struct ReadRequest {
    pub host: Host,
    pub url: String,
    body: Option<Vec<u8>>,
    pub language: Option<&'static str>,
}
impl ReadRequest {
    pub fn get(host: Host, url: &str) -> Self {
        Self {
            host,
            url: url.into(),
            body: None,
            language: None,
        }
    }
    pub fn szkopul(url: &str, english: bool) -> Self {
        Self {
            host: Host::Szkopul,
            url: url.into(),
            body: None,
            language: Some(if english { "en" } else { "pl" }),
        }
    }
    pub fn loj(identity: &crate::names::RemoteIdentity) -> Result<Self, Failure> {
        if identity.site().as_str() != "loj" {
            return Err(Failure::network("url"));
        }
        let n = identity.native();
        let body = format!(
            concat!(
                "{{\"displayId\":{},\"localizedContentsOfLocale\":\"en_US\",",
                "\"tagsOfLocale\":\"en_US\",\"samples\":true,\"judgeInfo\":true,",
                "\"judgeInfoToBePreprocessed\":true,\"statistics\":false,",
                "\"discussionCount\":false,\"permissionOfCurrentUser\":false,",
                "\"lastSubmissionAndLastAcceptedSubmission\":false}}"
            ),
            n
        );
        Ok(Self {
            host: Host::Loj,
            url: crate::sites::loj::API.into(),
            body: Some(body.into_bytes()),
            language: None,
        })
    }
    pub fn body_len(&self) -> Option<usize> {
        self.body.as_ref().map(Vec::len)
    }
    pub fn body_sha256(&self) -> Option<String> {
        self.body
            .as_ref()
            .map(|body| format!("{:x}", Sha256::digest(body)))
    }
    pub fn cache_key(&self) -> String {
        let key = match self.body_sha256() {
            Some(hash) => format!("POST {} {hash}", self.url),
            None => format!("GET {}", self.url),
        };
        let key = match self.language {
            Some(language) => format!("{key} accept-language:{language}"),
            None => key,
        };
        format!("{:x}", Sha256::digest(key.as_bytes()))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Conditional {
    /// Validators apply only to this exact final URL from the cache entry.
    pub final_url: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub body: Vec<u8>,
    pub content_type: Option<String>,
}
#[derive(Debug)]
pub struct Response {
    pub final_url: Url,
    pub status: u16,
    pub body: Vec<u8>,
    pub content_type: Option<String>,
    pub from_cache: bool,
    pub fetched_at_ms: u64,
    /// Original cached body timestamp, set by the cache layer.
    pub stored_at_ms: Option<u64>,
    pub body_sha256: String,
    pub wire_requests: u32,
    pub hops: u32,
    pub retries: u32,
    /// Raw headers allow the cache layer to merge validators and Vary.
    pub headers: HeaderMap,
}

/// Invocation totals include failed attempts as well as successful responses.
#[derive(Clone, Copy, Debug, Default)]
pub struct Counts {
    pub wire_requests: u32,
    pub connection_attempts: u32,
    pub redirects: u32,
    pub retries: u32,
    pub revalidated: u32,
}

#[derive(Debug)]
pub struct Dispatcher {
    pub permits: PermitStore,
    deadline: Option<Instant>,
    exhausted: bool,
    request_limit: u32,
    pub counts: Counts,
    pub(crate) last_provenance: Option<crate::sites::Provenance>,
    #[cfg(feature = "http-test-hooks")]
    transport: Option<super::test_hooks::Transport>,
}
impl Dispatcher {
    pub fn new(permits: PermitStore) -> Self {
        Self {
            permits,
            deadline: None,
            exhausted: false,
            request_limit: smoke_request_limit(
                std::env::var_os("CPF_HTTP_SMOKE_BUDGET").as_deref(),
            ),
            counts: Counts::default(),
            last_provenance: None,
            #[cfg(feature = "http-test-hooks")]
            transport: None,
        }
    }
    /// Replace only the client call; all scheduling and decoding stay active.
    #[cfg(feature = "http-test-hooks")]
    pub fn with_test_transport(mut self, transport: super::test_hooks::Transport) -> Self {
        self.transport = Some(transport);
        self
    }
    #[cfg(feature = "http-test-hooks")]
    pub fn set_test_deadline(&mut self, deadline: Instant) {
        self.deadline = Some(deadline);
    }
    pub fn wire_requests(&self) -> u32 {
        self.counts.wire_requests
    }
    pub async fn get(
        &mut self,
        host: Host,
        url: &str,
        policy: &impl Policy,
        conditional: Option<&Conditional>,
        cancel: &CancelToken,
    ) -> Result<Response, Failure> {
        self.request(&ReadRequest::get(host, url), policy, conditional, cancel)
            .await
    }
    pub(crate) async fn request(
        &mut self,
        request: &ReadRequest,
        policy: &impl Policy,
        conditional: Option<&Conditional>,
        cancel: &CancelToken,
    ) -> Result<Response, Failure> {
        self.last_provenance = None;
        if self.exhausted || self.counts.wire_requests >= self.request_limit {
            self.exhausted = true;
            return Err(Failure::network("budget"));
        }
        let result = self
            .dispatch(request, policy, conditional, cancel)
            .await
            .map_err(|error| policy.failure(error));
        if result.as_ref().is_err_and(|error| error.reason == "budget") {
            self.exhausted = true;
        }
        result
    }
    async fn dispatch(
        &mut self,
        request: &ReadRequest,
        policy: &impl Policy,
        conditional: Option<&Conditional>,
        cancel: &CancelToken,
    ) -> Result<Response, Failure> {
        let host = request.host;
        let url = request.url.as_str();
        let post_body = request.body.as_ref();
        let language = request.language;
        let mut connection_attempts = 0_u32;
        let original_url = url;
        let mut url = initial_url(host, url)?;
        let mut transport_log = super::log::open()?;
        let initial_count = self.counts.wire_requests;
        let (mut hops, mut retries) = (0, 0);
        loop {
            let deadline = *self
                .deadline
                .get_or_insert_with(|| Instant::now() + self.permits.timing.budget());
            permit::check(deadline, cancel)?;
            if self.counts.wire_requests >= self.request_limit {
                return Err(Failure::network("budget"));
            }
            // Recheck adapter authority at every send, including upgrade hops.
            if url.host_str() != Some(host.name())
                || userinfo(url.as_str())
                || !matches!(url.scheme(), "http" | "https")
                || (url.scheme() == "http" && host.scheme() != "http")
                || url.port_or_known_default()
                    != Some(if url.scheme() == "http" { 80 } else { 443 })
            {
                return Err(Failure::network("url"));
            }
            #[cfg(feature = "http-test-hooks")]
            let client = match &self.transport {
                Some(transport) => transport.client_for(url.scheme()),
                None => if url.scheme() == "http" {
                    client::shared_http()
                } else {
                    client::shared()
                }
                .map_err(client_failure)?,
            };
            #[cfg(not(feature = "http-test-hooks"))]
            let client = if url.scheme() == "http" {
                client::shared_http()
            } else {
                client::shared()
            }
            .map_err(client_failure)?;
            let mut request = client.get(url.as_str()).map_err(client_failure)?;
            if let Some(language) = language {
                request = request.header(header::ACCEPT_LANGUAGE, language);
            }
            let cached = conditional.filter(|cached| cached.final_url == url.as_str());
            let mut is_conditional = false;
            if let Some(cached) = cached {
                if cached
                    .content_type
                    .as_ref()
                    .is_some_and(|value| header::HeaderValue::from_str(value).is_err())
                {
                    return Err(Failure::network("protocol"));
                }
                if let Some(value) = &cached.etag {
                    request = request.header(header::IF_NONE_MATCH, value);
                    is_conditional = true;
                }
                if let Some(value) = &cached.last_modified {
                    request = request.header(header::IF_MODIFIED_SINCE, value);
                    is_conditional = true;
                }
            }
            // Invalid validators fail before a reservation or a connection.
            let mut request = request.build().map_err(|_| Failure::network("protocol"))?;
            if let Some(body) = post_body {
                *request.method_mut() = reqwest::Method::POST;
                request.headers_mut().insert(
                    header::CONTENT_TYPE,
                    header::HeaderValue::from_static("application/json"),
                );
                request.headers_mut().insert(
                    header::CONTENT_LENGTH,
                    body.len()
                        .to_string()
                        .parse()
                        .expect("decimal request body length"),
                );
                *request.body_mut() = Some(body.clone().into());
            }
            let mut permit = self.permits.acquire(host, deadline, cancel).await?;
            let attempt_deadline = permit.deadline(deadline);
            #[cfg(feature = "http-test-hooks")]
            let attempt_deadline = self
                .transport
                .as_ref()
                .map_or(attempt_deadline, |transport| {
                    transport.attempt_deadline(attempt_deadline, deadline)
                });
            if let Err(error) = permit.before_send(deadline, attempt_deadline, cancel) {
                permit.finish(
                    self.permits.timing.now(),
                    None,
                    None,
                    error.class == "cancelled",
                );
                return Err(error);
            }
            let sent_at = self.permits.timing.now();
            self.permits.timing.record("http.t_send", sent_at);
            self.counts.wire_requests += 1;
            self.counts.connection_attempts += 1;
            connection_attempts += 1;
            #[cfg(feature = "http-test-hooks")]
            self.permits.timing.test.diagnostics.start();
            let mut connect_failed = false;
            let transfer = async {
                #[cfg(feature = "http-test-hooks")]
                if let Some(transport) = &self.transport {
                    return transport
                        .execute(request, &mut connect_failed, &self.permits.timing)
                        .await;
                }
                let result = client.execute(request).await;
                connect_failed = result.as_ref().is_err_and(client::ExecuteError::is_connect);
                result
                    .map(|response| WireResponse::Network(Box::new(response)))
                    .map_err(|error| error.failure(&self.permits.timing))
            };
            let wire = bounded(transfer, deadline, attempt_deadline, cancel).await;
            // A resolver failure happens before any TCP connect, including
            // when resolving a proxy. Do not count it as a connection attempt.
            if wire.as_ref().is_err_and(|error| error.reason == "dns") {
                self.counts.connection_attempts -= 1;
                connection_attempts -= 1;
            }
            if connect_failed {
                self.counts.wire_requests -= 1;
            }
            let mut wire_bytes = 0_u64;
            let mut http_status = None;
            let mut ended_at = None;
            let mut header_expiry = None;
            let mut body_expiry = None;
            let mut backoff = false;
            let mut retry = false;
            let mut redirect = None;
            let result = match wire {
                Err(error) => {
                    retry = retryable(&error);
                    backoff = retry;
                    Err(error)
                }
                Ok(mut wire) => {
                    let headers_at = self.permits.timing.now();
                    self.permits.timing.record("http.t_headers", headers_at);
                    let status = wire.status();
                    http_status = Some(status);
                    let headers = wire.headers().clone();
                    // Project Euler uses 401 for its security verification gate.
                    // Classify it at headers so the challenge cooldown is durable
                    // even if reading the body fails. LibreOJ POST 201 uses the
                    // success body decoder and classification. Keep wire status intact.
                    let outcome_status = if host == Host::ProjectEuler && status == 401 {
                        403
                    } else if host == Host::Loj && post_body.is_some() && status == 201 {
                        200
                    } else {
                        status
                    };
                    let info =
                        Headers::new(outcome_status, &headers, headers_at, &self.permits.timing);
                    header_expiry = info.expiry;
                    // No await or body read between receiving headers and this write.
                    let persisted = permit.headers(info.expiry).is_ok();
                    let classified = info.classify(outcome_status, headers_at);
                    let bytes = if !persisted {
                        Err(Failure::network("permit"))
                    } else if (!info.challenge && matches!(status, 301..=304 | 307 | 308))
                        || matches!(&classified, Some((failure, _, _)) if failure.class == "rate_limited")
                    {
                        Ok(Vec::new())
                    } else {
                        match &mut wire {
                            WireResponse::Network(wire) => {
                                read_body(
                                    wire.as_mut(),
                                    outcome_status,
                                    deadline,
                                    attempt_deadline,
                                    cancel,
                                    &self.permits.timing,
                                    &mut wire_bytes,
                                    policy.body_limits(),
                                )
                                .await
                            }
                            #[cfg(feature = "http-test-hooks")]
                            WireResponse::Replay(wire) => {
                                read_body(
                                    wire.as_mut(),
                                    outcome_status,
                                    deadline,
                                    attempt_deadline,
                                    cancel,
                                    &self.permits.timing,
                                    &mut wire_bytes,
                                    policy.body_limits(),
                                )
                                .await
                            }
                        }
                    };
                    let fetched_at_ms = self.permits.timing.now();
                    #[cfg(feature = "http-test-hooks")]
                    let fetched_at_ms = super::test_hooks::response_time(fetched_at_ms);
                    if let Ok(body) = &bytes {
                        if let Ok(seconds) = i64::try_from(fetched_at_ms / 1000) {
                            if let Ok(time) = jiff::Timestamp::from_second(seconds) {
                                self.last_provenance = Some(crate::sites::Provenance {
                                    url: original_url.into(),
                                    final_url: url.to_string(),
                                    fetched_at: time.to_string(),
                                    status: Some(status),
                                    source: None,
                                    body_sha256: format!("{:x}", Sha256::digest(body)),
                                    from_cache: false,
                                });
                            }
                        }
                    }
                    ended_at = Some(fetched_at_ms);
                    let content_type = headers
                        .get(header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                    if bytes
                        .as_ref()
                        .is_err_and(|error| error.class == "cancelled" || error.reason == "budget")
                    {
                        Err(bytes.unwrap_err())
                    } else if let Some((mut failure, again, delay)) = classified {
                        if failure.class == "challenge" {
                            if let Ok(body) = &bytes {
                                if let Err(body_class) = policy.body(status, &headers, body) {
                                    if status == 200
                                        && matches!(body_class.class, "challenge" | "auth_required")
                                    {
                                        body_expiry = Some(
                                            fetched_at_ms
                                                .saturating_add(self.permits.timing.ms(60_000)),
                                        );
                                    }
                                    if body_class.class == "auth_required" {
                                        failure = body_class;
                                    }
                                }
                            }
                        }
                        retry = again && persisted;
                        backoff = delay;
                        Err(failure)
                    } else if !persisted {
                        Err(Failure::network("permit"))
                    } else if post_body.is_some() && matches!(status, 301..=303 | 307 | 308) {
                        Err(Failure::network("redirect"))
                    } else if matches!(status, 301..=303 | 307 | 308) {
                        match redirect_url(&url, status, &headers, hops, policy) {
                            Ok(target) => {
                                redirect = Some(target);
                                Err(Failure::network("redirect"))
                            }
                            Err(error) => Err(error),
                        }
                    } else if status == 304 {
                        if is_conditional {
                            self.counts.revalidated += 1;
                            let cached = cached.expect("conditional cache entry");
                            if cached.body.len() > policy.body_limits().1 {
                                Err(Failure::network("too_large_decoded"))
                            } else {
                                let merged_type =
                                    content_type.or_else(|| cached.content_type.clone());
                                let mut merged_headers = headers.clone();
                                if !merged_headers.contains_key(header::CONTENT_TYPE) {
                                    if let Some(value) = &merged_type {
                                        merged_headers.insert(
                                            header::CONTENT_TYPE,
                                            value.parse().expect("validated cached Content-Type"),
                                        );
                                    }
                                }
                                match policy.body(200, &merged_headers, &cached.body) {
                                    Err(error) => {
                                        if matches!(error.class, "challenge" | "auth_required") {
                                            body_expiry = Some(
                                                fetched_at_ms
                                                    .saturating_add(self.permits.timing.ms(60_000)),
                                            );
                                        }
                                        Err(error)
                                    }
                                    Ok(()) => Ok(Response {
                                        final_url: url.clone(),
                                        status,
                                        body: cached.body.clone(),
                                        content_type: merged_type,
                                        from_cache: true,
                                        fetched_at_ms,
                                        stored_at_ms: None,
                                        body_sha256: String::new(),
                                        wire_requests: 0,
                                        hops,
                                        retries,
                                        headers,
                                    }),
                                }
                            }
                        } else {
                            Err(Failure::network("protocol"))
                        }
                    } else {
                        match bytes {
                            Err(error) => {
                                retry = retryable(&error);
                                backoff = retry;
                                Err(error)
                            }
                            Ok(body) => match policy.body(status, &headers, &body) {
                                Err(error) => {
                                    if matches!(error.class, "challenge" | "auth_required") {
                                        body_expiry = Some(
                                            fetched_at_ms
                                                .saturating_add(self.permits.timing.ms(60_000)),
                                        );
                                    }
                                    Err(error)
                                }
                                Ok(()) => Ok(Response {
                                    final_url: url.clone(),
                                    status,
                                    body,
                                    content_type,
                                    from_cache: false,
                                    fetched_at_ms,
                                    stored_at_ms: None,
                                    body_sha256: String::new(),
                                    wire_requests: 0,
                                    hops,
                                    retries,
                                    headers,
                                }),
                            },
                        }
                    }
                }
            };
            let result = if cancel.is_cancelled() {
                Err(Failure::cancelled())
            } else {
                result
            };
            let end = ended_at.unwrap_or_else(|| self.permits.timing.now());
            #[cfg(feature = "http-test-hooks")]
            self.permits.timing.test.diagnostics.finish(match &result {
                Ok(_) => ("success", ""),
                Err(error) => (error.class, error.reason),
            });
            self.permits.timing.record("http.t_end", end);
            let cancelled = result
                .as_ref()
                .is_err_and(|error| error.class == "cancelled");
            let delay = backoff.then(|| {
                self.permits
                    .timing
                    .ms(host.spacing_ms() * (1 << (retries + 1)))
            });
            permit.finish(end, delay, body_expiry, cancelled);
            retry &= !permit.failed();
            drop(permit);
            let logged = if !connect_failed {
                let logged = super::log::append(
                    &mut transport_log,
                    serde_json::json!({
                        "time": sent_at,
                        "host": host.name(),
                        "path": url.path(),
                        "status": http_status,
                        "wire_bytes": wire_bytes,
                        "connection_attempts": connection_attempts,
                        "hop": hops,
                        "retry": retries,
                    }),
                );
                connection_attempts = 0;
                logged
            } else {
                Ok(())
            };
            if cancelled {
                return result;
            }
            logged?;
            if let Some(target) = redirect {
                url = target;
                hops += 1;
                self.counts.redirects += 1;
                continue;
            }
            if retry && retries < 2 {
                // The next acquisition observes the persisted header/backoff expiry.
                retries += 1;
                self.counts.retries += 1;
                continue;
            }
            return result
                .map(|mut response| {
                    response.body_sha256 = format!("{:x}", Sha256::digest(&response.body));
                    response.wire_requests = self.counts.wire_requests - initial_count;
                    response
                })
                .map_err(|mut failure| {
                    failure.http_status = http_status;
                    if failure.class == "rate_limited" {
                        failure.retry_at_ms = header_expiry;
                    }
                    failure
                });
        }
    }
}

pub(crate) fn initial_url(host: Host, input: &str) -> Result<Url, Failure> {
    checked_url(host, input, false)
}
/// A stored final URL may include POJ's permitted HTTPS upgrade.
pub(crate) fn cached_url(host: Host, input: &str) -> Result<Url, Failure> {
    checked_url(host, input, true)
}
fn checked_url(host: Host, input: &str, allow_upgrade: bool) -> Result<Url, Failure> {
    if userinfo(input) {
        return Err(Failure {
            class: "unsupported",
            reason: "userinfo",
            retry_at_ms: None,
            http_status: None,
        });
    }
    let url = Url::parse(input).map_err(|_| Failure::network("url"))?;
    if !(url.scheme() == host.scheme()
        || (allow_upgrade && host.scheme() == "http" && url.scheme() == "https"))
        || url.host_str() != Some(host.name())
        || url.port_or_known_default() != Some(if url.scheme() == "http" { 80 } else { 443 })
        || (host == Host::LibraryCheckerBucket
            && !url
                .path()
                .starts_with("/v2-prod-library-checker-data-public/"))
    {
        return Err(Failure::network("url"));
    }
    Ok(url)
}
fn userinfo(value: &str) -> bool {
    let value = value.trim();
    let rest = if let Some((_, rest)) = value.split_once(':') {
        rest
    } else if value.starts_with(['/', '\\'])
        && value
            .as_bytes()
            .get(1)
            .is_some_and(|b| matches!(b, b'/' | b'\\'))
    {
        value
    } else {
        return false;
    };
    rest.trim_start_matches(['/', '\\'])
        .split(['/', '\\', '?', '#'])
        .next()
        .unwrap_or("")
        .contains('@')
}
fn redirect_url(
    url: &Url,
    status: u16,
    headers: &HeaderMap,
    hops: u32,
    policy: &impl Policy,
) -> Result<Url, Failure> {
    if !policy.follows_redirects() {
        return Err(Failure::network("redirect"));
    }
    let mut locations = headers.get_all(header::LOCATION).iter();
    let location = locations
        .next()
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| Failure::network("protocol"))?;
    if locations.next().is_some() {
        return Err(Failure::network("protocol"));
    }
    if userinfo(location) {
        return Err(Failure::network("redirect_userinfo"));
    }
    let target = url
        .join(location)
        .map_err(|_| Failure::network("protocol"))?;
    if !target.username().is_empty() || target.password().is_some() {
        return Err(Failure::network("redirect_userinfo"));
    }
    if !(target.scheme() == "https" || (url.scheme() == "http" && target.scheme() == "http"))
        || target.host_str() != url.host_str()
        || target.port_or_known_default() != Some(if target.scheme() == "http" { 80 } else { 443 })
    {
        return Err(Failure::network("redirect_offsite"));
    }
    if hops >= 5 {
        return Err(Failure::network("too_many_redirects"));
    }
    policy.redirect_response(status, hops, &target)?;
    Ok(target)
}
pub(crate) fn client_failure(error: ClientError) -> Failure {
    match error {
        ClientError::ProxyCredentials => Failure::network("proxy_credentials"),
        ClientError::InvalidProxy => Failure::network("proxy"),
        ClientError::Tls(_) => Failure::network("tls"),
        _ => Failure::network("protocol"),
    }
}
pub(crate) fn transport_failure(error: reqwest::Error) -> Failure {
    if error.is_timeout() {
        return Failure::network("timeout");
    }
    if error.is_dns() {
        return Failure::network("dns");
    }
    if error.is_builder() {
        return Failure::network("protocol");
    }
    Failure::network(transport_source_reason(&error))
}
pub(crate) fn observed_transport_failure(
    error: reqwest::Error,
    _timing: &permit::Timing,
) -> Failure {
    #[cfg(feature = "http-test-hooks")]
    _timing.test.diagnostics.error(&error);
    transport_failure(error)
}
fn transport_source_reason(mut error: &(dyn std::error::Error + 'static)) -> &'static str {
    loop {
        if error.downcast_ref::<rustls::Error>().is_some() {
            return "tls";
        }
        let source = if let Some(io) = error.downcast_ref::<std::io::Error>() {
            if io.kind() == std::io::ErrorKind::TimedOut {
                return "timeout";
            }
            // io::Error::source() skips the payload itself. In particular,
            // hyper-rustls wraps the TLS handshake's io::Error in another one,
            // and rustls stores its alerts/certificate errors in InvalidData.
            io.get_ref()
                .map(|inner| inner as &(dyn std::error::Error + 'static))
                .or_else(|| error.source())
        } else {
            error.source()
        };
        let Some(source) = source else {
            // An EOF/reset is transport even when its message mentions TLS
            // (e.g. rustls's missing close_notify diagnostic).
            return "transport";
        };
        error = source;
    }
}
fn retryable(error: &Failure) -> bool {
    error.class == "network" && matches!(error.reason, "transport" | "timeout")
}
async fn bounded<T>(
    future: impl Future<Output = Result<T, Failure>>,
    budget: Instant,
    attempt: Instant,
    cancel: &CancelToken,
) -> Result<T, Failure> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(Failure::cancelled()),
        _ = tokio::time::sleep_until(budget) => Err(Failure::network("budget")),
        _ = tokio::time::sleep_until(attempt) => Err(Failure::network("timeout")),
        result = future => result,
    }
}
/// Keep the real transport's reference-counted chunks without copying them.
pub(crate) trait BodySource {
    fn headers(&self) -> &HeaderMap;
    fn content_length(&self) -> Option<u64>;
    async fn next_chunk(
        &mut self,
        timing: &permit::Timing,
    ) -> Result<Option<impl AsRef<[u8]>>, Failure>;
}
impl BodySource for reqwest::Response {
    fn headers(&self) -> &HeaderMap {
        self.headers()
    }
    fn content_length(&self) -> Option<u64> {
        self.content_length()
    }
    async fn next_chunk(
        &mut self,
        timing: &permit::Timing,
    ) -> Result<Option<impl AsRef<[u8]>>, Failure> {
        self.chunk()
            .await
            .map_err(|error| observed_transport_failure(error, timing))
    }
}
#[derive(Debug)]
pub(crate) enum WireResponse {
    Network(Box<reqwest::Response>),
    #[cfg(feature = "http-test-hooks")]
    Replay(Box<super::test_hooks::ReplayResponse>),
}
impl WireResponse {
    fn status(&self) -> u16 {
        match self {
            Self::Network(wire) => wire.status().as_u16(),
            #[cfg(feature = "http-test-hooks")]
            Self::Replay(wire) => wire.status,
        }
    }
    fn headers(&self) -> &HeaderMap {
        match self {
            Self::Network(wire) => wire.headers(),
            #[cfg(feature = "http-test-hooks")]
            Self::Replay(wire) => &wire.headers,
        }
    }
}
// Body receipt keeps timing, accounting and adapter limits together.
#[allow(clippy::too_many_arguments)]
async fn read_body(
    wire: &mut impl BodySource,
    status: u16,
    budget: Instant,
    attempt: Instant,
    cancel: &CancelToken,
    timing: &permit::Timing,
    wire_bytes: &mut u64,
    limits: (usize, usize),
) -> Result<Vec<u8>, Failure> {
    let encoding = Encoding::parse(
        wire.headers()
            .get_all(header::CONTENT_ENCODING)
            .iter()
            .map(|v| v.to_str().unwrap_or("invalid")),
    )
    .map_err(body_failure)?;
    let length = wire.content_length();
    let mut decoder = if status == 200 {
        BodyDecoder::with_limits(encoding, length, limits.0, limits.1)
    } else {
        BodyDecoder::classification_prefix(encoding, length, limits.0)
    }
    .map_err(body_failure)?;
    while let Some(chunk) = bounded(wire.next_chunk(timing), budget, attempt, cancel).await? {
        let chunk = chunk.as_ref();
        *wire_bytes += chunk.len() as u64;
        #[cfg(feature = "http-test-hooks")]
        timing.test.diagnostics.received(chunk.len());
        let mut offset = 0;
        while offset < chunk.len() {
            permit::check(budget, cancel)?;
            if attempt < budget && Instant::now() >= attempt {
                return Err(Failure::network("timeout"));
            }
            let end = (offset + decoder.read_limit()).min(chunk.len());
            let progress = decoder
                .push(&chunk[offset..end], || {
                    if Instant::now() >= attempt
                        || Instant::now() >= budget
                        || cancel.is_cancelled()
                    {
                        Err(BodyError::Timeout)
                    } else {
                        Ok(())
                    }
                })
                .map_err(|error| {
                    if cancel.is_cancelled() {
                        Failure::cancelled()
                    } else if Instant::now() >= budget {
                        Failure::network("budget")
                    } else {
                        body_failure(error)
                    }
                })?;
            offset = end;
            if progress == BodyProgress::PrefixComplete {
                return decoder.finish().map_err(body_failure);
            }
        }
    }
    decoder.finish().map_err(body_failure)
}
fn body_failure(error: BodyError) -> Failure {
    Failure::network(match error {
        BodyError::TooLargeWire => "too_large_wire",
        BodyError::TooLargeDecoded => "too_large_decoded",
        BodyError::BadEncoding => "bad_encoding",
        BodyError::Timeout => "timeout",
    })
}

#[cfg(test)]
mod tests;
