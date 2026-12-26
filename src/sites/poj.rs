//! POJ's classic English HTML pages, fetched over its declared plain HTTP host.
use super::{
    Document,
    adapter::{Marker, Problem, ProblemRef, Resolved, classify, collapse, fail, hints, unique},
    canonical_sample,
};
use crate::{http::Failure, names::RemoteIdentity};
use reqwest::Url;

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("div", "", "ptt", "");
    pub const LIMITS: Marker = Marker::new("div", "", "plm", "");
    pub const CELL: Marker = Marker::new("td", "", "", "");
    pub const HEADING: Marker = Marker::new("p", "", "pst", "");
    pub const PROSE: Marker = Marker::new("div", "", "ptx", "");
    pub const SAMPLE: Marker = Marker::new("pre", "", "sio", "");
    pub const BODY: Marker = Marker::new("body", "", "", "");
    pub const NOT_FOUND: &str = "Can not find problem";
    pub const SPECIAL: &str = "Special Judge";
    pub const TIME: &str = "Time Limit:";
    pub const CASE_TIME: &str = "Case Time Limit:";
    pub const MEMORY: &str = "Memory Limit:";
    pub const LOGIN_PATHS: &[&str] = &["/login", "/loginlog"];
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    if url.query_pairs().any(|(key, _)| key == "cid") || url.path() == "/showcontest" {
        return Err(fail("unsupported", "contest_no_parser"));
    }
    if url.path() != "/problem" {
        return Err(fail("unsupported", "url"));
    }
    let mut ids = url.query_pairs().filter(|(key, _)| key == "id");
    let (_, number) = ids.next().ok_or_else(|| fail("unsupported", "url"))?;
    if ids.next().is_some() {
        return Err(fail("unsupported", "url"));
    }
    let identity =
        RemoteIdentity::parse(&format!("poj:{number}")).map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("http://poj.org/problem?id={number}"),
        contest: None,
    }))
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    if markers::BODY
        .find(doc)
        .iter()
        .any(|body| collapse(&body.text()).contains(markers::NOT_FOUND))
    {
        return Err(fail("not_found", ""));
    }
    unique(markers::TITLE, doc)?;
    unique(markers::LIMITS, doc)?;
    Ok(())
}

fn limit(cells: &[String], prefix: &str, unit: &str, scale: i64) -> Option<i64> {
    let mut matching = cells.iter().filter_map(|cell| cell.strip_prefix(prefix));
    let value = matching.next()?.trim();
    if matching.next().is_some() || value.len() < unit.len() {
        return None;
    }
    let lower = value.to_ascii_lowercase();
    let number = value
        .strip_suffix(unit)
        .or_else(|| (unit == "MS").then(|| lower.strip_suffix("ms")).flatten())?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number
        .parse::<i64>()
        .ok()?
        .checked_mul(scale)
        .filter(|&n| n > 0)
}

fn sample_heading(text: &str, prefix: &str) -> bool {
    text == prefix
        || text
            .strip_prefix(prefix)
            .and_then(|s| s.strip_prefix(' '))
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let mut warnings = Vec::new();
    let title = collapse(&unique(markers::TITLE, doc)?.text());
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let cells: Vec<_> = unique(markers::LIMITS, doc)?
        .descendants()
        .filter(|&e| markers::CELL.matches(e))
        .map(|e| collapse(&e.text()))
        .collect();
    let time_prefix = if cells.iter().any(|s| s.starts_with(markers::CASE_TIME)) {
        markers::CASE_TIME
    } else {
        markers::TIME
    };
    let time_ms = limit(&cells, time_prefix, "MS", 1);
    let memory_bytes = limit(&cells, markers::MEMORY, "K", 1024);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let mut samples = Vec::new();
    let mut input = None;
    let mut malformed = false;
    let mut prose = String::new();
    for heading in markers::HEADING.find(doc) {
        let text = collapse(&heading.text());
        let content = heading.next_element_sibling();
        if matches!(text.as_str(), "Description" | "Input" | "Output" | "Hint") {
            if let Some(content) = content.filter(|&e| markers::PROSE.matches(e)) {
                prose.push_str(&content.text());
                prose.push(' ');
            }
        }
        let is_input = sample_heading(&text, "Sample Input");
        let is_output = sample_heading(&text, "Sample Output");
        if !is_input && !is_output {
            continue;
        }
        let Some(pre) = content.filter(|&e| markers::SAMPLE.matches(e)) else {
            malformed = true;
            continue;
        };
        let bytes = canonical_sample(pre)?;
        if is_input {
            if input.replace(bytes).is_some() {
                malformed = true;
            }
        } else if let Some(input) = input.take() {
            samples.push([input, bytes]);
            if samples.len() > 64 {
                return Err(fail("parser_failure", "too_many_samples"));
            }
        } else {
            malformed = true;
        }
    }
    hints(&prose, markers::TOLERANCE, markers::MULTIPLE, &mut warnings);
    if cells.iter().any(|s| s == markers::SPECIAL)
        && !warnings.iter().any(|w| w == "multiple_answers_hint")
    {
        warnings.push("multiple_answers_hint".into());
    }
    if malformed || input.is_some() {
        samples.clear();
        warnings.push("samples_unparsed".into());
    }
    if samples.is_empty() {
        warnings.push("no_samples".into());
    }
    Ok((
        Box::new(Problem {
            io: Some(crate::report::FileIo::default()),
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some("batch".into()),
            time_ms,
            memory_bytes,
            samples,
            checker: None,
            attachment: None,
            fetched_at: String::new(),
        }),
        warnings,
    ))
}
