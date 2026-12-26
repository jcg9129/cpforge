//! oj.uz page metadata and optional sample-only archives. PDFs are never requested.
use super::{
    Availability, Document, Fetched, Problem, ProblemRef,
    adapter::{Marker, Page, classify, collapse, fail, page, quantity, unique},
    dom::Element,
};
use crate::{
    http::{Failure, cache::CachedDispatcher, dispatcher::Policy, permit::Host},
    supervisor::CancelToken,
};
use reqwest::{Url, header::HeaderMap};

pub const ATTACHMENT_HINT: &str = "attachments.zip saved; cpf does not build graders.";
pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("div", "", "problem-title", "");
    pub const STATEMENT: Marker = Marker::new("div", "statement", "", "");
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
}
fn headers(doc: &Document) -> Vec<Element<'_>> {
    markers::TITLE
        .find(doc)
        .into_iter()
        .filter(|e| e.has_class("page-header"))
        .collect()
}
fn limits(doc: &Document) -> Vec<Element<'_>> {
    doc.elements()
        .filter(|e| {
            e.is_tag("table")
                && e.children().filter(|e| e.is_tag("thead")).any(|head| {
                    let cells: Vec<_> = head
                        .descendants()
                        .filter(|e| e.is_tag("th"))
                        .map(|e| collapse(&e.text()))
                        .collect();
                    cells.len() >= 2 && cells[0] == "Time limit" && cells[1] == "Memory limit"
                })
        })
        .collect()
}
pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    let title = headers(doc);
    let errors: Vec<_> = doc
        .elements()
        .filter(|e| e.is_tag("div") && e.has_class("error-page"))
        .collect();
    if title.is_empty() && errors.len() == 1 {
        let h: Vec<_> = errors[0].descendants().filter(|e| e.is_tag("h1")).collect();
        if h.len() == 1 && collapse(&h[0].text()) == "404" {
            return Err(fail("not_found", ""));
        }
    }
    if title.len() != 1
        || title[0].descendants().filter(|e| e.is_tag("h1")).count() != 1
        || limits(doc).len() != 1
    {
        return Err(fail("unrecognized", "markers"));
    }
    unique(markers::STATEMENT, doc)?;
    Ok(())
}
fn attachment(doc: &Document) -> Result<Option<String>, Failure> {
    for panel in doc
        .elements()
        .filter(|e| e.is_tag("div") && e.has_class("panel"))
    {
        if !panel.children().any(|e| {
            e.has_class("panel-heading")
                && collapse(&e.text_excluding(|e| e.is_tag("i"))) == "Attachments"
        }) {
            continue;
        }
        for body in panel.descendants().filter(|e| e.is_tag("tbody")) {
            for link in body
                .descendants()
                .filter(|e| e.is_tag("a") && e.attr("href").is_some())
            {
                let name = link
                    .attr("download")
                    .unwrap_or_else(|| collapse(&link.text()));
                if !name.to_ascii_lowercase().ends_with(".zip") {
                    continue;
                }
                let href = link.attr("href").expect("href");
                let url = Url::parse(&href).map_err(|_| fail("parser_failure", "attachment"))?;
                let parts: Vec<_> = url.path().split('/').collect();
                let hex = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit());
                if url.scheme() != "https"
                    || url.host_str() != Some("static.oj.uz")
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || href.contains('@')
                    || url.port().is_some()
                    || url.query().is_some()
                    || url.fragment().is_some()
                    || !matches!(parts.as_slice(), ["", "problem", a, "attachment", b, name] if hex(a) && hex(b) && !name.is_empty() && !name.contains('\\'))
                    || url.as_str() != href
                {
                    return Err(fail("parser_failure", "attachment"));
                }
                return Ok(Some(href));
            }
        }
    }
    Ok(None)
}
fn limit(text: &str, time: bool) -> Option<i64> {
    let parts: Vec<_> = text.split_ascii_whitespace().collect();
    if parts.len() != 2 {
        return None;
    }
    let integer = parts[0].bytes().all(|b| b.is_ascii_digit()) && !parts[0].is_empty();
    let decimal = parts[0].split_once('.').is_some_and(|(whole, fraction)| {
        !whole.is_empty()
            && !fraction.is_empty()
            && whole
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit())
    });
    if time {
        match parts[1] {
            "ms" if integer => quantity(text, &[("ms", 1)]),
            "sec" | "s" if integer || decimal => quantity(text, &[("sec", 1000), ("s", 1000)]),
            _ => None,
        }
    } else if integer {
        quantity(
            text,
            &[
                ("MiB", 1 << 20),
                ("MB", 1 << 20),
                ("KiB", 1 << 10),
                ("KB", 1 << 10),
            ],
        )
    } else {
        None
    }
}
type Parsed = (Box<Problem>, Vec<String>, Option<String>);
fn parse(doc: &Document, reference: &ProblemRef) -> Result<Parsed, Failure> {
    recognize(doc)?;
    let title = headers(doc)[0]
        .descendants()
        .find(|e| e.is_tag("h1"))
        .expect("recognized h1");
    let labels: Vec<_> = title
        .descendants()
        .filter(|e| e.is_tag("small"))
        .flat_map(|e| e.descendants())
        .filter(|e| e.is_tag("span") && e.has_class("label"))
        .map(|e| collapse(&e.text()))
        .collect();
    let kind = match labels.as_slice() {
        [label] if label == "Batch" => "batch",
        [label] if label == "Output only" => "output_only",
        _ => return Err(fail("unsupported", "kind")),
    };
    let mut warnings = Vec::new();
    let title = collapse(&title.text_excluding(|e| e.is_tag("small")));
    let title = if title.is_empty() || title.len() > 1024 {
        warnings.push("title_unparsed".into());
        None
    } else {
        Some(title)
    };
    let table = limits(doc)[0];
    let row = table
        .children()
        .find(|e| e.is_tag("tbody"))
        .and_then(|e| e.children().find(|e| e.is_tag("tr")));
    let cells: Vec<_> = row
        .into_iter()
        .flat_map(|e| e.children())
        .filter(|e| e.is_tag("td"))
        .map(|e| collapse(&e.text()))
        .collect();
    let time_ms = cells.first().and_then(|s| limit(s, true));
    let memory_bytes = cells.get(1).and_then(|s| limit(s, false));
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    Ok((
        Box::new(Problem {
            io: Some(crate::report::FileIo::default()),
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some(kind.into()),
            time_ms,
            memory_bytes,
            samples: Vec::new(),
            checker: None,
            attachment: None,
            fetched_at: String::new(),
        }),
        warnings,
        attachment(doc)?,
    ))
}
struct Attachment<'a>(&'a str);
impl Policy for Attachment<'_> {
    fn redirect(&self, target: &Url) -> Result<(), Failure> {
        if target.as_str() == self.0 {
            Ok(())
        } else {
            Err(fail("parser_failure", "attachment"))
        }
    }
    fn follows_redirects(&self) -> bool {
        false
    }
    fn body(&self, status: u16, _: &HeaderMap, _: &[u8]) -> Result<(), Failure> {
        if status == 200 {
            Ok(())
        } else {
            Err(fail("parser_failure", "attachment"))
        }
    }
}
pub(crate) async fn fetch(
    http: &mut CachedDispatcher,
    reference: &ProblemRef,
    cancel: &CancelToken,
) -> Result<Fetched<Box<Problem>>, Failure> {
    let (mut parsed, mut warnings, attachment, provenance) = {
        let (doc, provenance) = page(http, &Page::Problem(reference), cancel).await?;
        let (parsed, warnings, attachment) = parse(&doc, reference)?;
        (parsed, warnings, attachment, provenance)
    };
    if let Some(url) = attachment {
        let result = http
            .get(Host::OjuzStatic, &url, &Attachment(&url), cancel)
            .await;
        match result {
            Ok(response) => match super::zip::plain_samples(&response.body) {
                Ok(samples) => {
                    if let Some(samples) = samples {
                        parsed.samples = samples;
                    } else {
                        warnings.push("grader_task".into());
                    }
                    parsed.attachment = Some(response.body);
                }
                Err(_) => warnings.push("attachment_unavailable".into()),
            },
            // Respect invocation cancellation; every attachment availability failure is optional.
            Err(e) if e.class == "cancelled" => return Err(e),
            Err(_) => warnings.push("attachment_unavailable".into()),
        }
    }
    if parsed.samples.is_empty() {
        warnings.push("no_samples".into());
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
        warnings,
        availability,
        provenance,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        names::{ProblemIdentity, collision_key},
        workspace::layout::{self, Layout},
    };
    use std::path::{Path, PathBuf};
    #[test]
    fn grammar_canonical_url_layout_and_case_collision() {
        for id in [
            "APIO14_palindrome".to_owned(),
            "IOI11_ricehub".into(),
            "_".into(),
            "x".repeat(64),
        ] {
            let super::super::Resolved::Problem(p) =
                super::super::resolve(&format!("http://www.oj.uz/problem/view/{id}?locale=ko"))
                    .unwrap()
            else {
                panic!("problem")
            };
            assert_eq!(p.url, format!("https://oj.uz/problem/view/{id}"));
            assert_eq!(p.identity.to_string(), format!("ojuz:{id}"));
            let identity = ProblemIdentity::parse(&p.identity.to_string()).unwrap();
            assert_eq!(identity.name().as_str(), format!("ojuz-{id}"));
            assert_eq!(
                layout::problem_dir(Path::new("root"), Layout::Site, &identity),
                PathBuf::from("root")
                    .join("problems")
                    .join("ojuz")
                    .join(&id)
            );
        }
        assert_eq!(
            collision_key("ojuz-APIO14_lamps"),
            collision_key("ojuz-apio14_LAMPS")
        );
        for id in ["".to_owned(), "x".repeat(65), "a-b".into()] {
            assert!(super::super::resolve(&format!("https://oj.uz/problem/view/{id}")).is_err());
        }
    }
    #[test]
    fn limit_grammar_is_exact() {
        for (text, expected) in [
            ("1500 ms", Some(1500)),
            ("1.25 sec", Some(1250)),
            ("0.75 s", Some(750)),
            ("1.2.3 s", None),
            ("1.5 ms", None),
            ("0 ms", None),
            ("1 ms extra", None),
            ("1 ms;", None),
        ] {
            assert_eq!(limit(text, true), expected, "{text}");
        }
        for (text, expected) in [
            ("512 MiB", Some(536870912)),
            ("1024 KB", Some(1048576)),
            ("1.5 MB", None),
            ("0 KB", None),
        ] {
            assert_eq!(limit(text, false), expected, "{text}");
        }
    }
}
