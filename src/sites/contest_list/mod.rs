//! Site-specific contest sources. Listing, querying and persistence use one shape.
mod atcoder;
mod codeforces;
use super::{
    Document,
    adapter::{classify, fail},
};
use crate::{
    contests::ContestEntry,
    http::{Failure, dispatcher::Policy, permit::Host},
    supervisor::CancelToken,
};
use reqwest::{Url, header::HeaderMap};

#[derive(Debug)]
pub(crate) struct SourceError {
    pub failure: Failure,
    pub detail: Option<String>,
}
impl From<Failure> for SourceError {
    fn from(failure: Failure) -> Self {
        Self {
            failure,
            detail: None,
        }
    }
}
impl From<SourceError> for crate::error::Error {
    fn from(error: SourceError) -> Self {
        let mut message = error.failure.to_string();
        if let Some(detail) = error.detail {
            message.push_str(&format!(": {detail}"));
        }
        if error.failure.class == "cancelled" {
            Self::Cancelled(message)
        } else {
            Self::Site(message)
        }
    }
}

pub(crate) trait ContestSource: std::fmt::Debug {
    fn host(&self) -> Host;
    fn current_url(&self) -> String;
    fn archive_url(&self, _: u32) -> Option<String> {
        None
    }
    fn parse(&self, body: &[u8], archive: bool) -> Result<Vec<ContestEntry>, SourceError>;
}
pub(crate) fn source(site: &str, gym: bool) -> Option<Box<dyn ContestSource>> {
    match (site, gym) {
        ("atcoder", false) => Some(Box::new(atcoder::AtCoder)),
        ("codeforces", gym) => Some(Box::new(codeforces::Codeforces { gym })),
        _ => None,
    }
}

#[derive(Debug)]
struct Request<'a> {
    source: &'a dyn ContestSource,
    url: &'a str,
}
impl Policy for Request<'_> {
    fn redirect(&self, target: &Url) -> Result<(), Failure> {
        if target.path().starts_with("/login") || target.path().starts_with("/enter") {
            return Err(fail("auth_required", ""));
        }
        if target.as_str() == self.url {
            Ok(())
        } else {
            Err(fail("unrecognized", "redirect"))
        }
    }
    fn body(&self, _: u16, headers: &HeaderMap, bytes: &[u8]) -> Result<(), Failure> {
        // JSON endpoints may return an HTML challenge. Use the existing marker tables
        // before the dispatcher durably records the body outcome and cooldown.
        if self.source.host() == Host::Codeforces
            && serde_json::from_slice::<serde_json::Value>(bytes).is_ok()
        {
            return Ok(());
        }
        let content_type = headers
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok());
        let doc = Document::parse(bytes, content_type)
            .map_err(|error| fail(error.class(), error.reason()))?;
        if self.source.host() == Host::AtCoder {
            classify(
                &doc,
                &[
                    ("challenge", super::atcoder::markers::CHALLENGE),
                    ("auth_required", super::atcoder::markers::LOGIN),
                ],
            )
        } else {
            classify(
                &doc,
                &[("challenge", super::codeforces::markers::CHALLENGE)],
            )
        }
    }
    fn body_limits(&self) -> (usize, usize) {
        let (wire, decoded) = (crate::http::body::WIRE_CAP, crate::http::body::DECODED_CAP);
        // Only contest.list opts into 16 MiB for the large public Gym response.
        if self.source.host() == Host::Codeforces {
            (wire.max(16 * 1024 * 1024), decoded.max(16 * 1024 * 1024))
        } else {
            (wire, decoded)
        }
    }
}

pub(crate) async fn download(
    source: &dyn ContestSource,
    dispatcher: &mut crate::http::dispatcher::Dispatcher,
    page: Option<u32>,
    cancel: &CancelToken,
) -> Result<Vec<ContestEntry>, SourceError> {
    let url = match page {
        Some(page) => source
            .archive_url(page)
            .ok_or_else(|| fail("unsupported", "contest_list"))?,
        None => source.current_url(),
    };
    let policy = Request { source, url: &url };
    // The contest index owns freshness: a refresh always performs a GET.
    let response = dispatcher
        .get(source.host(), &url, &policy, None, cancel)
        .await?;
    policy.redirect(&response.final_url)?;
    source.parse(&response.body, page.is_some())
}

#[cfg(test)]
mod tests;
