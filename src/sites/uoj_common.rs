//! Shared UOJ-family submission metadata and bounded sample archive transport.
use super::{
    Availability, Document, Fetched, Problem, ProblemRef,
    adapter::{Marker, Page, collapse, fail, page, unique},
    dom::Element,
};
use crate::{
    http::{Failure, cache::CachedDispatcher, dispatcher::Policy, permit::Host},
    supervisor::CancelToken,
};
use reqwest::{Url, header::HeaderMap};
use std::collections::BTreeSet;

pub(crate) type Parsed = (Box<Problem>, Vec<String>, bool);

pub(crate) fn title<'a>(doc: &'a Document, site: &str) -> Result<Element<'a>, Failure> {
    if site != "ucup" {
        return unique(super::qoj::markers::TITLE, doc);
    }
    let header = unique(Marker::new("div", "", "page-header", ""), doc)?;
    let mut titles = header
        .descendants()
        .filter(|&e| e.is_tag("h1") && e.has_class("text-center"));
    let title = titles
        .next()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if titles.next().is_some() {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(title)
}

pub(crate) fn metadata(
    doc: &Document,
    reference: &ProblemRef,
    time_ms: Option<i64>,
    memory_bytes: Option<i64>,
) -> Result<Parsed, Failure> {
    let mut warnings = Vec::new();
    let site = reference.identity.site().as_str();
    let title = collapse(&title(doc, site)?.text());
    let title = if site == "ucup" {
        title
            .split_once(". ")
            .filter(|(label, name)| {
                super::cses::valid_label(label)
                    && label.bytes().skip(1).all(|b| b.is_ascii_digit())
                    && !name.is_empty()
            })
            .map_or(title.as_str(), |(_, name)| name)
            .to_owned()
    } else {
        let prefix = format!("#{}. ", reference.identity.native());
        title.strip_prefix(&prefix).unwrap_or(&title).to_owned()
    };
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let submission = super::qoj::markers::SUBMIT.find(doc);
    let mut answers = BTreeSet::new();
    for tab in submission {
        for form in tab.descendants().filter(|e| e.is_tag("form")) {
            // The UOJ family builds the file inputs with scripts; the served HTML holds
            // one `div.form-group#form-group-answer_<x>` placeholder per file.
            for group in form
                .descendants()
                .filter(|e| e.is_tag("div") && e.has_class("form-group"))
            {
                if let Some(id) = group.attr("id")
                    && let Some(suffix) = id
                        .strip_prefix("form-group-answer_")
                        .filter(|s| !s.is_empty())
                {
                    answers.insert(suffix.to_owned());
                }
            }
        }
    }
    if answers.len() != 1 {
        return Err(fail("unsupported", "kind"));
    }
    let href = attachment_path(reference);
    let attachment = doc
        .elements()
        .filter(|e| e.is_tag("a") && e.attr("href").as_deref() == Some(href.as_str()))
        .count()
        == 1;
    if !attachment {
        warnings.push("no_samples".into());
    }
    // The UOJ family has no reliable interactive HTML marker.
    Ok((
        Box::new(Problem {
            io: Some(crate::report::FileIo::default()),
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some("batch".into()),
            time_ms,
            memory_bytes,
            samples: Vec::new(),
            checker: None,
            attachment: None,
            fetched_at: String::new(),
        }),
        warnings,
        attachment,
    ))
}

fn attachment_path(reference: &ProblemRef) -> String {
    let mut path = format!(
        "/download.php?type=problem&id={}",
        reference.identity.native()
    );
    if reference.identity.site().as_str() == "ucup"
        && let Some(contest) = &reference.contest
    {
        path.push_str(&format!("&contest_id={contest}"));
    }
    path
}

fn cached_target(target: &Url, host: Host) -> bool {
    let parts: Vec<_> = target.path().split('/').collect();
    target.scheme() == "https"
        && target.host_str() == Some(host.name())
        && target.port().is_none()
        && target.username().is_empty()
        && target.password().is_none()
        && target.query().is_none()
        && target.fragment().is_none()
        && matches!(parts.as_slice(), ["", "cached-downloads", a, b]
            if [a, b].iter().all(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())))
}
struct Attachment {
    host: Host,
}
impl Policy for Attachment {
    fn failure(&self, error: Failure) -> Failure {
        attachment_failure(error)
    }
    fn body_limits(&self) -> (usize, usize) {
        (32 * 1024 * 1024, 32 * 1024 * 1024)
    }
    fn redirect(&self, target: &Url) -> Result<(), Failure> {
        if cached_target(target, self.host) {
            Ok(())
        } else {
            Err(fail("unrecognized", "redirect"))
        }
    }
    fn redirect_response(&self, status: u16, hops: u32, target: &Url) -> Result<(), Failure> {
        if status != 302 || hops != 0 {
            return Err(fail("unrecognized", "redirect"));
        }
        self.redirect(target)
    }
    fn body(&self, status: u16, _: &HeaderMap, body: &[u8]) -> Result<(), Failure> {
        if status == 200 && body.starts_with(b"PK\x03\x04") {
            Ok(())
        } else {
            Err(fail("parser_failure", "attachment"))
        }
    }
}
fn attachment_failure(error: Failure) -> Failure {
    let mut mapped = if error.class == "network"
        && matches!(error.reason, "too_large_wire" | "too_large_decoded")
    {
        fail("unsupported", "attachment_too_large")
    } else if error.class == "network"
        && (error.reason.starts_with("redirect")
            || matches!(error.reason, "too_many_redirects" | "protocol"))
    {
        fail("unrecognized", "redirect")
    } else if matches!(error.class, "not_found" | "not_available")
        || (error.class == "network" && error.reason == "status")
    {
        fail("parser_failure", "attachment")
    } else {
        return error;
    };
    mapped.http_status = error.http_status;
    mapped.retry_at_ms = error.retry_at_ms;
    mapped
}
pub(crate) async fn fetch(
    http: &mut CachedDispatcher,
    reference: &ProblemRef,
    cancel: &CancelToken,
    host: Host,
    parse: fn(&Document, &ProblemRef) -> Result<Parsed, Failure>,
) -> Result<Fetched<Box<Problem>>, Failure> {
    // Release the HTML DOM before receiving the archive.
    let (mut parsed, mut warnings, attachment, provenance) = {
        let (doc, provenance) = page(http, &Page::Problem(reference), cancel).await?;
        let (parsed, warnings, attachment) = parse(&doc, reference)?;
        (parsed, warnings, attachment, provenance)
    };
    if attachment {
        let url = format!("https://{}{}", host.name(), attachment_path(reference));
        let response = http.get(host, &url, &Attachment { host }, cancel).await?;
        if !(cached_target(&response.final_url, host)
            || (matches!(host, Host::Uoj | Host::Ucup) && response.final_url.as_str() == url))
        {
            let error = fail("unrecognized", "redirect");
            http.invalidate(&url, &error);
            return Err(error);
        }
        parsed.samples = super::zip::samples(&response.body)?;
        if parsed.samples.is_empty() {
            warnings.push("no_samples".into());
        }
    }
    parsed.fetched_at.clone_from(&provenance.fetched_at);
    let availability = Availability {
        title: parsed.title.is_some(),
        kind: true,
        time_ms: parsed.time_ms.is_some(),
        memory_bytes: parsed.memory_bytes.is_some(),
    };
    Ok(Fetched {
        parsed,
        provenance,
        warnings,
        availability,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cached_download_redirect_is_exact_and_one_hop() {
        for host in [Host::Qoj, Host::Uoj, Host::Ucup] {
            let attachment = Attachment { host };
            let valid = format!(
                "https://{}/cached-downloads/{}/{}",
                host.name(),
                "A".repeat(64),
                "9".repeat(64)
            );
            let target = Url::parse(&valid).unwrap();
            assert!(attachment.redirect_response(302, 0, &target).is_ok());
            for (status, hops) in [(301, 0), (307, 0), (302, 1)] {
                assert_eq!(
                    attachment
                        .redirect_response(status, hops, &target)
                        .unwrap_err()
                        .reason,
                    "redirect"
                );
            }
            for url in [
                format!("{valid}/"),
                format!("{valid}?x=1"),
                format!("{valid}#x"),
                valid.replace(host.name(), "other.invalid"),
                valid.replace("https:", "http:"),
                valid.replace("cached-downloads", "submission"),
            ] {
                assert_eq!(
                    attachment
                        .redirect(&Url::parse(&url).unwrap())
                        .unwrap_err()
                        .class,
                    "unrecognized"
                );
            }
        }
    }
}
