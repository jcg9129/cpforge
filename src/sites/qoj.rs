//! QOJ metadata HTML and sample-only attachments ZIPs; PDFs are never fetched.
use super::{
    Availability, Document, Fetched, Problem, ProblemRef,
    adapter::{Marker, Page, classify, collapse, fail, page, quantity, unique},
};
use crate::{
    http::{Failure, cache::CachedDispatcher, dispatcher::Policy, permit::Host},
    supervisor::CancelToken,
};
use reqwest::{Url, header::HeaderMap};
use std::collections::BTreeSet;

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("h1", "", "page-header", "");
    pub const CONTENT: Marker = Marker::new("div", "", "uoj-content", "");
    pub const STATEMENT: Marker = Marker::new("div", "tab-statement", "", "");
    pub const SUBMIT: Marker = Marker::new("", "tab-submit-answer", "", "");
    pub const BADGE: Marker = Marker::new("span", "", "badge", "");
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    unique(markers::TITLE, doc)?;
    unique(markers::CONTENT, doc)?;
    unique(markers::STATEMENT, doc)?;
    Ok(())
}
fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>, bool), Failure> {
    recognize(doc)?;
    let mut warnings = Vec::new();
    let title = collapse(&unique(markers::TITLE, doc)?.text());
    let prefix = format!("#{}. ", reference.identity.native());
    let title = title.strip_prefix(&prefix).unwrap_or(&title).to_owned();
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let badges: Vec<_> = unique(markers::CONTENT, doc)?
        .descendants()
        .filter(|&e| markers::BADGE.matches(e))
        .map(|e| collapse(&e.text()))
        .collect();
    let limit = |prefix: &str, unit: &str, scale| {
        let values: Vec<_> = badges
            .iter()
            .filter_map(|s| s.strip_prefix(prefix))
            .collect();
        if values.len() != 1 {
            return None;
        }
        let words: Vec<_> = values[0].split_ascii_whitespace().collect();
        if words.len() != 2 || words[1] != unit {
            return None;
        }
        quantity(values[0], &[(unit, scale)])
    };
    let time_ms = limit("Time Limit: ", "s", 1000);
    let memory_bytes = limit("Memory Limit: ", "MB", 1 << 20);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let submission = markers::SUBMIT.find(doc);
    let mut answers = BTreeSet::new();
    for tab in submission {
        for form in tab.descendants().filter(|e| e.is_tag("form")) {
            // QOJ builds the file inputs with scripts; the served HTML holds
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
    let href = format!(
        "/download.php?type=problem&id={}",
        reference.identity.native()
    );
    let attachment = doc
        .elements()
        .filter(|e| e.is_tag("a") && e.attr("href").as_deref() == Some(href.as_str()))
        .count()
        == 1;
    if !attachment {
        warnings.push("no_samples".into());
    }
    // QOJ has no reliable interactive HTML marker; kind detection is not attempted.
    Ok((
        Box::new(Problem {
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some("batch".into()),
            time_ms,
            memory_bytes,
            samples: Vec::new(),
            checker: None,
            fetched_at: String::new(),
        }),
        warnings,
        attachment,
    ))
}
fn cached_target(target: &Url) -> bool {
    let parts: Vec<_> = target.path().split('/').collect();
    target.scheme() == "https"
        && target.host_str() == Some("qoj.ac")
        && target.port().is_none()
        && target.username().is_empty()
        && target.password().is_none()
        && target.query().is_none()
        && target.fragment().is_none()
        && matches!(parts.as_slice(), ["", "cached-downloads", a, b]
            if [a, b].iter().all(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())))
}
struct Attachment;
impl Policy for Attachment {
    fn failure(&self, error: Failure) -> Failure {
        attachment_failure(error)
    }
    fn body_limits(&self) -> (usize, usize) {
        (32 * 1024 * 1024, 32 * 1024 * 1024)
    }
    fn redirect(&self, target: &Url) -> Result<(), Failure> {
        if cached_target(target) {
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
) -> Result<Fetched<Box<Problem>>, Failure> {
    // Release the HTML DOM before receiving the archive.
    let (mut parsed, mut warnings, attachment, provenance) = {
        let (doc, provenance) = page(http, &Page::Problem(reference), cancel).await?;
        let (parsed, warnings, attachment) = parse(&doc, reference)?;
        (parsed, warnings, attachment, provenance)
    };
    if attachment {
        let url = format!(
            "https://qoj.ac/download.php?type=problem&id={}",
            reference.identity.native()
        );
        let response = http.get(Host::Qoj, &url, &Attachment, cancel).await?;
        if !cached_target(&response.final_url) {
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
    use crate::sites::{Resolved, resolve};

    #[test]
    fn native_grammar_canonical_urls_and_submit_identity() {
        for native in ["1", "1234567", "9999999"] {
            let Resolved::Problem(p) =
                resolve(&format!("http://qoj.ac/problem/{native}/?x=1#sample")).unwrap()
            else {
                panic!("problem")
            };
            assert_eq!(p.identity.to_string(), format!("qoj:{native}"));
            assert_eq!(p.identity.directory().as_str(), format!("qoj-{native}"));
            assert_eq!(p.url, format!("https://qoj.ac/problem/{native}"));
        }
        for native in ["0", "01", "12345678", "-1", "1a", ""] {
            assert_eq!(
                resolve(&format!("https://qoj.ac/problem/{native}"))
                    .unwrap_err()
                    .class,
                "unsupported"
            );
        }
    }

    #[test]
    fn cached_download_redirect_is_exact_and_one_hop() {
        let valid = format!(
            "https://qoj.ac/cached-downloads/{}/{}",
            "A".repeat(64),
            "9".repeat(64)
        );
        let target = Url::parse(&valid).unwrap();
        assert!(Attachment.redirect_response(302, 0, &target).is_ok());
        for (status, hops) in [(301, 0), (307, 0), (302, 1)] {
            assert_eq!(
                Attachment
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
            valid.replace("qoj.ac", "other.invalid"),
            valid.replace("https:", "http:"),
            valid.replace("cached-downloads", "submission"),
        ] {
            assert_eq!(
                Attachment
                    .redirect(&Url::parse(&url).unwrap())
                    .unwrap_err()
                    .class,
                "unrecognized"
            );
        }
    }
}
