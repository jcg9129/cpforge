//! Workspace response cache in front of the dispatcher (sites §6).
//!
//! Call `invalidate` for a page classification made after `get` returns (for
//! example `unrecognized` in the adapter parser). Cache I/O never fails a fetch.
use super::{
    Failure,
    dispatcher::{Conditional, Dispatcher, Policy, ReadRequest, Response, initial_url},
    permit::Host,
};
use crate::{storage::http_cache as disk, supervisor::CancelToken};
use reqwest::{Url, header::HeaderMap};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Read, path::PathBuf};
use toml_edit::{Array, DocumentMut, Item, Table, value};

// Metadata is bounded independently of the decoded body, even for edited files.
const HEADER_CAP: usize = 64 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Warning {
    pub entry: PathBuf,
    pub operation: &'static str,
}

#[derive(Debug)]
struct SavedPage {
    body: Option<Vec<u8>>,
    fetched_at_ms: u64,
}

#[derive(Debug)]
pub struct CachedDispatcher {
    pub dispatcher: Dispatcher,
    /// Set from http.offline or the invocation's --offline override.
    pub offline: bool,
    pub(crate) last_provenance: Option<crate::sites::Provenance>,
    saved_page: Option<SavedPage>,
    workspace: PathBuf,
    warnings: Vec<Warning>,
    #[cfg(feature = "http-test-hooks")]
    pub fail_eviction: bool,
}
impl CachedDispatcher {
    /// `workspace` is the resolved workspace root. Construction does no I/O;
    /// an offline invocation never resolves or opens the permit directory.
    pub fn new(workspace: PathBuf, dispatcher: Dispatcher, offline: bool) -> Self {
        Self {
            dispatcher,
            offline,
            last_provenance: None,
            saved_page: None,
            workspace,
            warnings: Vec::new(),
            #[cfg(feature = "http-test-hooks")]
            fail_eviction: false,
        }
    }
    /// Supply a single logical response without consulting HTTP state.
    pub fn with_saved_page(mut self, body: Vec<u8>, fetched_at_ms: u64) -> Self {
        self.saved_page = Some(SavedPage {
            body: Some(body),
            fetched_at_ms,
        });
        self
    }
    pub fn is_saved_page(&self) -> bool {
        self.saved_page.is_some()
    }
    pub fn entry_path(&self, url: &str) -> PathBuf {
        self.request_entry_path(&ReadRequest::get(Host::Cses, url))
    }
    pub(crate) fn request_entry_path(&self, request: &ReadRequest) -> PathBuf {
        let key = request.cache_key();
        self.workspace
            .join(".cpforge")
            .join("cache")
            .join("http")
            .join(format!("{key}.entry"))
    }
    pub fn take_warnings(&mut self) -> Vec<Warning> {
        std::mem::take(&mut self.warnings)
    }
    fn warn(&mut self, request: &ReadRequest, operation: &'static str) {
        self.warnings.push(Warning {
            entry: self.request_entry_path(request),
            operation,
        });
    }
    fn remove(&mut self, request: &ReadRequest) {
        #[cfg(feature = "http-test-hooks")]
        if self.fail_eviction {
            self.warn(request, "remove");
            return;
        }
        if disk::remove(&self.workspace, &self.request_entry_path(request)).is_err() {
            self.warn(request, "remove");
        }
    }
    /// Apply the same eviction table to classifications made by an adapter
    /// after parsing. Network, rate limit, budget and parser failures preserve it.
    pub fn invalidate(&mut self, url: &str, failure: &Failure) {
        self.invalidate_request(&ReadRequest::get(Host::Cses, url), failure);
    }
    fn invalidate_request(&mut self, request: &ReadRequest, failure: &Failure) {
        if !self.is_saved_page()
            && !self.offline
            && matches!(
                failure.class,
                "auth_required" | "challenge" | "not_found" | "not_available" | "unrecognized"
            )
        {
            self.remove(request);
        }
    }
    pub async fn get(
        &mut self,
        host: Host,
        url: &str,
        policy: &impl Policy,
        cancel: &CancelToken,
    ) -> Result<Response, Failure> {
        self.request(&ReadRequest::get(host, url), policy, cancel)
            .await
    }
    pub(crate) async fn post_loj(
        &mut self,
        identity: &crate::names::RemoteIdentity,
        policy: &impl Policy,
        cancel: &CancelToken,
    ) -> Result<Response, Failure> {
        self.request(&ReadRequest::loj(identity)?, policy, cancel)
            .await
    }
    pub(crate) async fn request(
        &mut self,
        request: &ReadRequest,
        policy: &impl Policy,
        cancel: &CancelToken,
    ) -> Result<Response, Failure> {
        let host = request.host;
        let url = request.url.as_str();
        self.last_provenance = None;
        if cancel.is_cancelled() {
            return Err(Failure::cancelled());
        }
        if let Some(saved) = &mut self.saved_page {
            let body = saved.body.take().ok_or_else(|| Failure {
                class: "unsupported",
                reason: "from_html",
                retry_at_ms: None,
                http_status: None,
            })?;
            if body.len() > policy.body_limits().1 {
                return Err(Failure {
                    class: "network",
                    reason: "too_large_decoded",
                    retry_at_ms: None,
                    http_status: None,
                });
            }
            let response = Response {
                final_url: Url::parse(url).map_err(|_| Failure::classified("unrecognized"))?,
                status: 200,
                body_sha256: format!("{:x}", Sha256::digest(&body)),
                body,
                content_type: None,
                from_cache: false,
                fetched_at_ms: saved.fetched_at_ms,
                stored_at_ms: None,
                wire_requests: 0,
                hops: 0,
                retries: 0,
                headers: HeaderMap::new(),
            };
            let mut provenance = crate::sites::provenance(url, &response)?;
            provenance.status = None;
            provenance.source = Some("file");
            self.last_provenance = Some(provenance);
            policy.body(200, &response.headers, &response.body)?;
            // Recognition above uses the adapter's normal charset rules.
            let doc = if host == Host::Acmp {
                crate::sites::Document::parse_legacy(
                    &response.body,
                    None,
                    &[encoding_rs::WINDOWS_1251],
                )?
            } else {
                crate::sites::Document::parse(&response.body, None)?
            };
            crate::sites::saved_identity(&doc, url)?;
            return Ok(response);
        }
        let cached = self
            .read(request, policy.body_limits().1)
            .filter(|(meta, _)| {
                initial_url(host, &meta.final_url)
                    // An unchanged final URL is not a redirect. Some policies
                    // accept redirect targets only on a separate download path.
                    .is_ok_and(|target| target.as_str() == url || policy.redirect(&target).is_ok())
                    && meta.matches_request(request.body_len())
            });
        if self.offline {
            let (meta, body) = cached.ok_or_else(|| Failure::classified("offline_miss"))?;
            let final_url =
                Url::parse(&meta.final_url).map_err(|_| Failure::classified("offline_miss"))?;
            let headers = meta.headers();
            policy.body(200, &headers, &body)?;
            let response = Response {
                final_url,
                status: 200,
                body,
                content_type: meta.content_type,
                from_cache: true,
                fetched_at_ms: meta.stored_at,
                stored_at_ms: Some(meta.stored_at),
                body_sha256: meta.body_sha256,
                wire_requests: 0,
                hops: 0,
                retries: 0,
                headers,
            };
            self.last_provenance = crate::sites::provenance(url, &response).ok();
            return Ok(response);
        }
        let (old, conditional) = match cached {
            Some((meta, body)) => {
                let conditional = Conditional {
                    final_url: meta.final_url.clone(),
                    etag: meta.etag.clone(),
                    last_modified: meta.last_modified.clone(),
                    content_type: meta.content_type.clone(),
                    body,
                };
                (Some(meta), Some(conditional))
            }
            None => (None, None),
        };
        let result = self
            .dispatcher
            .request(request, policy, conditional.as_ref(), cancel)
            .await;
        let mut response = match result {
            Ok(response) => response,
            Err(error) => {
                self.last_provenance = self.dispatcher.last_provenance.clone();
                self.invalidate_request(request, &error);
                return Err(error);
            }
        };
        let validating = conditional
            .as_ref()
            .filter(|entry| entry.final_url == response.final_url.as_str());
        let mut meta = if response.status == 304 {
            old.expect("dispatcher only accepts a conditional 304")
        } else {
            Metadata {
                url: url.to_owned(),
                request_body_sha256: request.body_sha256(),
                request_language: request.language.map(str::to_owned),
                final_url: response.final_url.to_string(),
                stored_at: response.fetched_at_ms,
                etag: None,
                last_modified: None,
                content_type: None,
                vary: BTreeMap::new(),
                body_sha256: response.body_sha256.clone(),
                body_len: response.body.len(),
            }
        };
        let storable = meta.merge(&response.headers, validating, request.body_len());
        response.stored_at_ms = Some(meta.stored_at);
        if storable {
            if let Some(header) = meta.render() {
                if disk::replace(
                    &self.workspace,
                    &self.request_entry_path(request),
                    header.as_bytes(),
                    &response.body,
                )
                .is_err()
                {
                    self.warn(request, "write");
                }
            } else {
                // A successful response with unrepresentable metadata must not
                // leave an earlier body available as if it were still current.
                self.remove(request);
            }
        } else {
            self.remove(request);
        }
        self.last_provenance = crate::sites::provenance(url, &response).ok();
        Ok(response)
    }
    fn read(&self, request: &ReadRequest, decoded_cap: usize) -> Option<(Metadata, Vec<u8>)> {
        let mut file = disk::read(&self.workspace, &self.request_entry_path(request)).ok()?;
        let mut length = [0; 4];
        file.read_exact(&mut length).ok()?;
        let length = u32::from_le_bytes(length) as usize;
        if length > HEADER_CAP {
            return None;
        }
        let mut header = vec![0; length];
        file.read_exact(&mut header).ok()?;
        let meta = Metadata::parse(std::str::from_utf8(&header).ok()?)?;
        if meta.url != request.url
            || meta.request_body_sha256 != request.body_sha256()
            || meta.request_language.as_deref() != request.language
            || meta.body_len > decoded_cap
        {
            return None;
        }
        let mut body = vec![0; meta.body_len];
        file.read_exact(&mut body).ok()?;
        let mut trailing = [0];
        if file.read(&mut trailing).ok()? != 0
            || format!("{:x}", Sha256::digest(&body)) != meta.body_sha256
        {
            return None;
        }
        Some((meta, body))
    }
}

#[derive(Debug)]
struct Metadata {
    url: String,
    request_body_sha256: Option<String>,
    request_language: Option<String>,
    final_url: String,
    stored_at: u64,
    etag: Option<String>,
    last_modified: Option<String>,
    content_type: Option<String>,
    // An empty array in TOML records an absent request field, not an empty one.
    vary: BTreeMap<String, Option<String>>,
    body_sha256: String,
    body_len: usize,
}
impl Metadata {
    fn parse(input: &str) -> Option<Self> {
        let doc: DocumentMut = input.parse().ok()?;
        if doc.get("schema")?.as_integer()? != 1 {
            return None;
        }
        let text = |key| doc.get(key)?.as_str().map(str::to_owned);
        let number = |key| u64::try_from(doc.get(key)?.as_integer()?).ok();
        let optional = |key| -> Option<Option<String>> {
            match doc.get(key) {
                None => Some(None),
                Some(item) => {
                    let text = item.as_str()?;
                    reqwest::header::HeaderValue::from_str(text).ok()?;
                    Some(Some(text.to_owned()))
                }
            }
        };
        let mut vary = BTreeMap::new();
        for (name, item) in doc.get("vary")?.as_table()?.iter() {
            reqwest::header::HeaderName::from_bytes(name.as_bytes()).ok()?;
            if name == "*" || name != name.to_ascii_lowercase() {
                return None;
            }
            let array = item.as_array()?;
            let value = match array.len() {
                0 => None,
                1 => Some(array.get(0)?.as_str()?.to_owned()),
                _ => return None,
            };
            vary.insert(name.to_owned(), value);
        }
        Some(Self {
            url: text("url")?,
            request_body_sha256: optional("request_body_sha256")?,
            request_language: optional("request_language")?,
            final_url: text("final_url")?,
            stored_at: number("stored_at")?,
            etag: optional("etag")?,
            last_modified: optional("last_modified")?,
            content_type: optional("content_type")?,
            vary,
            body_sha256: text("body_sha256")?,
            body_len: usize::try_from(number("body_len")?).ok()?,
        })
    }
    fn render(&self) -> Option<String> {
        let mut doc = DocumentMut::new();
        doc["schema"] = value(1);
        for (name, text) in [
            ("url", self.url.as_str()),
            ("final_url", self.final_url.as_str()),
            ("body_sha256", self.body_sha256.as_str()),
        ] {
            doc[name] = value(text);
        }
        if let Some(hash) = &self.request_body_sha256 {
            doc["request_body_sha256"] = value(hash.as_str());
        }
        if let Some(language) = &self.request_language {
            doc["request_language"] = value(language.as_str());
        }
        doc["stored_at"] = value(i64::try_from(self.stored_at).ok()?);
        doc["body_len"] = value(i64::try_from(self.body_len).ok()?);
        for (name, text) in [
            ("etag", &self.etag),
            ("last_modified", &self.last_modified),
            ("content_type", &self.content_type),
        ] {
            if let Some(text) = text {
                doc[name] = value(text.as_str());
            }
        }
        let mut vary = Table::new();
        for (name, text) in &self.vary {
            let mut array = Array::new();
            if let Some(text) = text {
                array.push(text.as_str());
            }
            vary[name] = value(array);
        }
        doc["vary"] = Item::Table(vary);
        let rendered = doc.to_string();
        (rendered.len() <= HEADER_CAP).then_some(rendered)
    }
    fn matches_request(&self, post_body_len: Option<usize>) -> bool {
        self.vary.iter().all(|(name, expected)| {
            *expected
                == request_value(
                    name,
                    &self.final_url,
                    self.etag.as_deref(),
                    self.last_modified.as_deref(),
                    post_body_len,
                    self.request_language.as_deref(),
                )
        })
    }
    fn headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, text) in [
            ("etag", &self.etag),
            ("last-modified", &self.last_modified),
            ("content-type", &self.content_type),
        ] {
            if let Some(text) = text {
                headers.insert(name, text.parse().expect("validated cached header"));
            }
        }
        headers
    }
    fn merge(
        &mut self,
        headers: &HeaderMap,
        conditional: Option<&Conditional>,
        post_body_len: Option<usize>,
    ) -> bool {
        for (name, target) in [
            ("etag", &mut self.etag),
            ("last-modified", &mut self.last_modified),
            ("content-type", &mut self.content_type),
        ] {
            if headers.contains_key(name) {
                let mut values = headers.get_all(name).iter();
                let Some(text) = values.next().and_then(|v| v.to_str().ok()) else {
                    return false;
                };
                if values.next().is_some() {
                    return false;
                }
                *target = Some(text.to_owned());
            }
        }
        if headers.contains_key("vary") {
            self.vary.clear();
            for field in headers.get_all("vary").iter() {
                let Ok(field) = field.to_str() else {
                    return false;
                };
                for name in field.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    if name == "*"
                        || reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_err()
                    {
                        return false;
                    }
                    self.vary.insert(name.to_ascii_lowercase(), None);
                }
            }
        }
        for (name, value) in &mut self.vary {
            *value = request_value(
                name,
                &self.final_url,
                conditional.and_then(|c| c.etag.as_deref()),
                conditional.and_then(|c| c.last_modified.as_deref()),
                post_body_len,
                self.request_language.as_deref(),
            );
        }
        !headers.get_all("cache-control").iter().any(|field| {
            field.to_str().map_or(true, |field| {
                field.split(',').any(|directive| {
                    directive
                        .split('=')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .eq_ignore_ascii_case("no-store")
                })
            })
        })
    }
}

fn request_value(
    name: &str,
    final_url: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
    post_body_len: Option<usize>,
    language: Option<&str>,
) -> Option<String> {
    match name {
        "host" => Url::parse(final_url).ok()?.host_str().map(str::to_owned),
        "user-agent" => Some(concat!("cpforge/", env!("CARGO_PKG_VERSION")).to_owned()),
        "content-type" if post_body_len.is_some() => Some("application/json".into()),
        "content-length" => post_body_len.map(|length| length.to_string()),
        "accept-language" => language.map(str::to_owned),
        "accept" => Some("text/html".to_owned()),
        "accept-encoding" => Some("gzip".to_owned()),
        "if-none-match" => etag.map(str::to_owned),
        "if-modified-since" => last_modified.map(str::to_owned),
        _ => None,
    }
}
