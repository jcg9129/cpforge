//! KOI Study's public Rhymix problem page and embedded UTF-8 statement JSON.
use super::{
    Document,
    adapter::{Marker, Problem, ProblemRef, Resolved, classify, collapse, fail, hints, unique},
    dom::Element,
};
use crate::{http::Failure, names::RemoteIdentity};
use reqwest::Url;
use serde::Deserialize;
use std::sync::LazyLock;

pub mod markers {
    use super::Marker;
    pub const DATA: Marker = Marker::new("script", "prob-data", "", "");
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    if url.path() != "/prob_page" {
        return Err(fail("unsupported", "url"));
    }
    let mut numbers = url.query_pairs().filter(|(key, _)| key == "NO");
    let (_, number) = numbers.next().ok_or_else(|| fail("unsupported", "url"))?;
    if numbers.next().is_some() {
        return Err(fail("unsupported", "url"));
    }
    let identity = RemoteIdentity::parse(&format!("koistudy:{number}"))
        .map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("https://koistudy.net/prob_page?NO={number}"),
        contest: None,
    }))
}

fn headings(doc: &Document) -> Vec<Element<'_>> {
    doc.elements()
        .filter(|e| {
            if !e.is_tag("h1") {
                return false;
            }
            let mut parent = e.parent();
            while let Some(element) = parent {
                if element.is_tag("div") && element.has_class("title") {
                    return true;
                }
                parent = element.parent();
            }
            false
        })
        .collect()
}

#[derive(Deserialize)]
struct Data {
    background: String,
    input: String,
    output: String,
    ex: String,
}

fn data(doc: &Document) -> Result<Data, Failure> {
    serde_json::from_str(&unique(markers::DATA, doc)?.text())
        .map_err(|_| fail("unrecognized", "markers"))
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    let headings = headings(doc);
    if headings.is_empty() && markers::DATA.find(doc).is_empty() {
        let text = doc
            .elements()
            .find(|e| e.is_tag("body"))
            .map(|e| e.text_excluding(hidden))
            .unwrap_or_default();
        if text.len() <= 1024 && text.contains("존재하지 않") {
            return Err(fail("not_found", ""));
        }
    }
    if headings.len() != 1 {
        return Err(fail("unrecognized", "markers"));
    }
    data(doc)?;
    Ok(())
}

fn hidden(element: Element<'_>) -> bool {
    let mut current = Some(element);
    while let Some(e) = current {
        if e.is_tag("head")
            || e.is_tag("script")
            || e.is_tag("style")
            || e.is_tag("noscript")
            || e.attr("hidden").is_some()
        {
            return true;
        }
        current = e.parent();
    }
    false
}

fn limits(doc: &Document) -> (Option<i64>, Option<i64>) {
    static LINE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"^Time Limit\s*:\s*([0-9]+)\s*\(ms\)\s*\|\s*Memory Limit\s*:\s*([0-9]+)\s*\(MB\)$",
        )
        .expect("constant KOI Study limits expression")
    });
    for element in doc.elements().filter(|&e| !hidden(e)) {
        let text = collapse(&element.text_excluding(hidden));
        if let Some(captures) = LINE.captures(&text) {
            let positive = |value: &str, scale: i64| {
                value
                    .parse::<i64>()
                    .ok()?
                    .checked_mul(scale)
                    .filter(|n| (1..=1 << 53).contains(n))
            };
            return (positive(&captures[1], 1), positive(&captures[2], 1 << 20));
        }
    }
    (None, None)
}

fn sample(lines: &[&str]) -> Vec<u8> {
    let end = lines
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .map_or(0, |i| i + 1);
    let mut text = lines[..end].join("\n");
    text.push('\n');
    text.into_bytes()
}

fn samples(ex: &str) -> Result<Vec<[Vec<u8>; 2]>, Failure> {
    let normalized = ex.replace("\r\n", "\n").replace('\r', "\n");
    let mut blocks: Vec<(&str, Vec<&str>)> = Vec::new();
    for line in normalized.split('\n') {
        if matches!(line, "입력" | "출력" | "설명") {
            blocks.push((line, Vec::new()));
        } else if let Some((_, lines)) = blocks.last_mut() {
            lines.push(line);
        }
    }
    let mut result = Vec::new();
    let mut input = None;
    for (marker, lines) in blocks {
        match marker {
            "입력" => {
                if input.replace(sample(&lines)).is_some() {
                    return Err(fail("parser_failure", "pairing"));
                }
            }
            "출력" => {
                let input = input
                    .take()
                    .ok_or_else(|| fail("parser_failure", "pairing"))?;
                result.push([input, sample(&lines)]);
                if result.len() > 64 {
                    return Err(fail("parser_failure", "too_many_samples"));
                }
            }
            _ => {}
        }
    }
    if input.is_some() {
        return Err(fail("parser_failure", "pairing"));
    }
    Ok(result)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let data = data(doc)?;
    let mut warnings = Vec::new();
    let title = collapse(&headings(doc)[0].text());
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let (time_ms, memory_bytes) = limits(doc);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    hints(
        &[data.background, data.input, data.output].join(" "),
        markers::TOLERANCE,
        markers::MULTIPLE,
        &mut warnings,
    );
    let samples = samples(&data.ex)?;
    if samples.is_empty() {
        warnings.push("no_samples".into());
    }
    Ok((
        Box::new(Problem {
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some("batch".into()),
            time_ms,
            memory_bytes,
            samples,
            checker: None,
            attachment: None,
            io: Some(crate::report::FileIo::default()),
            fetched_at: String::new(),
        }),
        warnings,
    ))
}
