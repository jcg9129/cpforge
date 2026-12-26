//! Szkopuł problemset pages: prefer Polish HTML and never request attachments.
use super::{
    Availability, Document, Fetched, Problem, ProblemRef, Resolved,
    adapter::{Marker, Page, classify, collapse, fail, provenance, quantity, unique},
    canonical_sample,
    dom::Element,
};
use crate::{
    http::{Failure, cache::CachedDispatcher, dispatcher::ReadRequest},
    names::RemoteIdentity,
    supervisor::CancelToken,
};
use reqwest::Url;

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("div", "", "problem-title", "");
    pub const CONTENT: Marker = Marker::new("div", "", "nav-content", "");
    pub const LOGIN: &[Marker] = &[Marker::new("form", "login-form", "", "")];
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const SHORT: &str = r" \([a-z0-9]{1,10}\)$";
    pub const MEMORY: &str = r"^(?:Limit pamięci|Memory limit):\s*([0-9]+) MB$";
    pub const INPUT: &str = r"(?i)^(?:(?:natomiast |a |zaś )?dla (?:danych|danych wejściowych)|(?:and )?for the input(?: data)?)\s*:?$";
    pub const ANSWER: &str = r"(?i)^(?:(?:poprawną odpowiedzią|poprawnym wynikiem|prawidłową odpowiedzią|prawidłowym wynikiem) jest|the correct (?:result|answer|output) is)\s*:?$";
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    let parts: Vec<_> = url.path().split('/').collect();
    let ["", "problemset", "problem", key, "site", ""] = parts.as_slice() else {
        return Err(fail("unsupported", "url"));
    };
    if url.query().is_some_and(|query| query != "key=statement") {
        return Err(fail("unsupported", "url"));
    }
    let identity =
        RemoteIdentity::parse(&format!("szkopul:{key}")).map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("https://szkopul.edu.pl/problemset/problem/{key}/site/?key=statement"),
        contest: None,
    }))
}

fn title(doc: &Document) -> Result<Element<'_>, Failure> {
    let titles: Vec<_> = unique(markers::TITLE, doc)?
        .descendants()
        .filter(|e| e.is_tag("h1"))
        .collect();
    if titles.len() != 1 {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(titles[0])
}

fn statement<'a>(
    doc: &'a Document,
    reference: &ProblemRef,
) -> Result<Option<Element<'a>>, Failure> {
    let content = unique(markers::CONTENT, doc)?;
    let inline: Vec<_> = content
        .descendants()
        .filter(|e| {
            e.is_tag("div")
                && e.attr("width").as_deref() == Some("100%")
                && e.attr("height").as_deref() == Some("800px")
        })
        .collect();
    let pdf = format!(
        "/problemset/problem/{}/statement/",
        reference.identity.native()
    );
    let pdfs = content
        .descendants()
        .filter(|e| {
            e.is_tag("object")
                && e.attr("type").as_deref() == Some("application/pdf")
                && e.attr("data").as_deref() == Some(pdf.as_str())
        })
        .count();
    match (inline.as_slice(), pdfs) {
        ([html], 0) => Ok(Some(*html)),
        ([], 1) => Ok(None),
        _ => Err(fail("unrecognized", "markers")),
    }
}

pub(crate) fn recognize(doc: &Document, reference: &ProblemRef) -> Result<(), Failure> {
    classify(
        doc,
        &[
            ("challenge", markers::CHALLENGE),
            ("auth_required", markers::LOGIN),
        ],
    )?;
    title(doc)?;
    statement(doc, reference)?;
    Ok(())
}

fn samples(statement: Element<'_>) -> Result<Option<Vec<[Vec<u8>; 2]>>, Failure> {
    let input = regex::Regex::new(markers::INPUT).expect("constant input label");
    let answer = regex::Regex::new(markers::ANSWER).expect("constant answer label");
    let label = |e: Element<'_>| {
        let text = collapse(&e.text());
        if input.is_match(&text) {
            Some(true)
        } else if answer.is_match(&text) {
            Some(false)
        } else {
            None
        }
    };
    let mut pending = None;
    let mut pairs = Vec::new();
    for element in statement.descendants().filter(|e| {
        e.is_tag("p")
            || ((e.is_tag("b") || e.is_tag("strong")) && e.parent().is_some_and(|p| p.is_tag("p")))
    }) {
        let Some(is_input) = label(element) else {
            continue;
        };
        // A bold label inside an already matching paragraph is one label.
        if !element.is_tag("p") && element.parent().is_some_and(|p| label(p).is_some()) {
            continue;
        }
        let pre = element
            .next_element_sibling()
            .filter(|e| e.is_tag("pre"))
            .or_else(|| {
                (!element.is_tag("p"))
                    .then(|| element.parent())
                    .flatten()
                    .and_then(Element::next_element_sibling)
                    .filter(|e| e.is_tag("pre"))
            });
        let Some(pre) = pre else { return Ok(None) };
        if is_input {
            if pending.is_some() {
                return Ok(None);
            }
            pending = Some(canonical_sample(pre)?);
        } else {
            let Some(input) = pending.take() else {
                return Ok(None);
            };
            pairs.push([input, canonical_sample(pre)?]);
            if pairs.len() > 64 {
                return Err(fail("parser_failure", "too_many_samples"));
            }
        }
    }
    Ok(pending.is_none().then_some(pairs))
}

fn parse(doc: &Document, reference: &ProblemRef) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc, reference)?;
    let mut warnings = Vec::new();
    let raw_title = collapse(&title(doc)?.text());
    let short = regex::Regex::new(markers::SHORT).expect("constant short-name suffix");
    let raw_title = short.replace(&raw_title, "");
    let raw_title = raw_title
        .strip_prefix("Zadanie ")
        .or_else(|| raw_title.strip_prefix("Task "))
        .unwrap_or(&raw_title);
    let title = (!raw_title.is_empty() && raw_title.len() <= 1024).then(|| raw_title.to_owned());
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let mut memory_bytes = None;
    let mut pairs = Vec::new();
    if let Some(html) = statement(doc, reference)? {
        let memory = regex::Regex::new(markers::MEMORY).expect("constant memory limit");
        let limits: Vec<_> = html
            .descendants()
            .filter(|e| e.is_tag("h3"))
            .map(|e| collapse(&e.text()))
            .filter(|text| text.starts_with("Limit pamięci:") || text.starts_with("Memory limit:"))
            .collect();
        if let [text] = limits.as_slice() {
            memory_bytes = memory
                .captures(text)
                .and_then(|c| quantity(&format!("{} MB", &c[1]), &[("MB", 1 << 20)]));
        }
        if !limits.is_empty() && memory_bytes.is_none() {
            warnings.push("limits_unparsed{memory_bytes}".into());
        }
        match samples(html)? {
            Some(samples) => pairs = samples,
            None => warnings.push("samples_unparsed".into()),
        }
    } else {
        warnings.push("statement_pdf".into());
    }
    if pairs.is_empty() {
        warnings.push("no_samples".into());
    }
    Ok((
        Box::new(Problem {
            io: Some(crate::report::FileIo::default()),
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some("batch".into()),
            time_ms: None,
            memory_bytes,
            samples: pairs,
            checker: None,
            attachment: None,
            fetched_at: String::new(),
        }),
        warnings,
    ))
}

pub(crate) async fn fetch(
    http: &mut CachedDispatcher,
    reference: &ProblemRef,
    cancel: &CancelToken,
) -> Result<Fetched<Box<Problem>>, Failure> {
    let policy = Page::Problem(reference);
    let polish = http
        .request(
            &ReadRequest::szkopul(&reference.url, false),
            &policy,
            cancel,
        )
        .await?;
    let doc = Document::parse(&polish.body, polish.content_type.as_deref())?;
    let (mut parsed, mut warnings) = parse(&doc, reference)?;
    let mut provenance = provenance(&reference.url, &polish)?;
    if statement(&doc, reference)?.is_none() {
        let english = http
            .request(&ReadRequest::szkopul(&reference.url, true), &policy, cancel)
            .await?;
        let doc = Document::parse(&english.body, english.content_type.as_deref())?;
        if statement(&doc, reference)?.is_some() {
            (parsed, warnings) = parse(&doc, reference)?;
            warnings.push("statement_language{en}".into());
            provenance = super::adapter::provenance(&reference.url, &english)?;
        }
    }
    parsed.fetched_at.clone_from(&provenance.fetched_at);
    let availability = Availability {
        title: parsed.title.is_some(),
        kind: true,
        time_ms: false,
        memory_bytes: parsed.memory_bytes.is_some(),
    };
    Ok(Fetched {
        parsed,
        provenance,
        warnings,
        availability,
    })
}
