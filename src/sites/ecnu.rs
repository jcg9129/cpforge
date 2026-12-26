//! EOJ's UTF-8, single-page problem statements.
use super::{
    Document,
    adapter::{Marker, Problem, ProblemRef, Resolved, classify, collapse, fail, hints, unique},
    canonical_sample,
    dom::Element,
};
use crate::{http::Failure, names::RemoteIdentity};
use reqwest::Url;

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("h1", "", "header", "");
    pub const HEADER: Marker = Marker::new("div", "", "problem-header", "");
    pub const BODY: Marker = Marker::new("div", "", "problem-body", "");
    pub const TAGS: Marker = Marker::new("div", "problem-tag", "", "");
    pub const EXAMPLE: Marker = Marker::new("div", "", "example", "");
    pub const INPUT: Marker = Marker::new("div", "", "input", "");
    pub const OUTPUT: Marker = Marker::new("div", "", "output", "");
    pub const SAMPLE: Marker = Marker::new("pre", "", "sample-content", "");
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    if url.path() == "/contest" || url.path().starts_with("/contest/") {
        return Err(fail("unsupported", "contest_no_parser"));
    }
    let path = url.path().strip_suffix('/').unwrap_or(url.path());
    let number = path
        .strip_prefix("/problem/")
        .ok_or_else(|| fail("unsupported", "url"))?;
    let identity =
        RemoteIdentity::parse(&format!("ecnu:{number}")).map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("https://acm.ecnu.edu.cn/problem/{number}/"),
        contest: None,
    }))
}

fn heading(doc: &Document, reference: &ProblemRef) -> Result<String, Failure> {
    let mut headings = doc
        .elements()
        .filter(|&e| markers::TITLE.matches(e) && e.has_class("ui"));
    let title = headings
        .next()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if headings.next().is_some() {
        return Err(fail("unrecognized", "markers"));
    }
    let text = collapse(&title.text());
    let (number, title) = text
        .split_once('.')
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if number != reference.identity.native() || (!title.is_empty() && !title.starts_with(' ')) {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(title.trim().to_owned())
}

fn limits(doc: &Document) -> Result<[Option<String>; 2], Failure> {
    let mut values = [None, None];
    for p in unique(markers::HEADER, doc)?
        .descendants()
        .filter(|e| e.is_tag("p"))
    {
        for strong in p.descendants().filter(|e| e.is_tag("strong")) {
            let label = collapse(&strong.text());
            if let Some(index) = ["单点时限:", "内存限制:"].iter().position(|&s| s == label)
            {
                let text = collapse(&p.text());
                let value = text.strip_prefix(&label).unwrap_or("").trim().to_owned();
                if values[index].replace(value).is_some() {
                    return Err(fail("unrecognized", "markers"));
                }
            }
        }
    }
    Ok(values)
}

pub(crate) fn recognize(doc: &Document, reference: &ProblemRef) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    heading(doc, reference)?;
    limits(doc)?;
    unique(markers::BODY, doc)?;
    Ok(())
}

fn time_ms(value: &str) -> Option<i64> {
    let number = value.strip_suffix(" sec")?;
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if whole.is_empty()
        || (number.contains('.') && fraction.is_empty())
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
        || fraction.bytes().skip(3).any(|b| b != b'0')
    {
        return None;
    }
    let mut part = 0;
    for digit in fraction.bytes().chain(std::iter::repeat(b'0')).take(3) {
        part = part * 10 + i64::from(digit - b'0');
    }
    whole
        .parse::<i64>()
        .ok()?
        .checked_mul(1000)?
        .checked_add(part)
        .filter(|&n| n > 0)
}

fn memory_bytes(value: &str) -> Option<i64> {
    let number = value.strip_suffix(" MB")?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number
        .parse::<i64>()
        .ok()?
        .checked_mul(1 << 20)
        .filter(|&n| n > 0)
}

fn scoped<'a>(root: Element<'a>, marker: Marker) -> Result<Element<'a>, Failure> {
    let mut found = root.descendants().filter(|&e| marker.matches(e));
    let element = found
        .next()
        .ok_or_else(|| fail("parser_failure", "pairing"))?;
    if found.next().is_some() {
        return Err(fail("parser_failure", "pairing"));
    }
    Ok(element)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc, reference)?;
    let mut warnings = Vec::new();
    let title = heading(doc, reference)?;
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let [time, memory] = limits(doc)?;
    let time_ms = time.as_deref().and_then(time_ms);
    let memory_bytes = memory.as_deref().and_then(memory_bytes);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let body = unique(markers::BODY, doc)?;
    hints(
        &body.text(),
        markers::TOLERANCE,
        markers::MULTIPLE,
        &mut warnings,
    );
    let interactive = markers::TAGS.find(doc).iter().any(|tags| {
        tags.descendants().any(|e| {
            (e.is_tag("a") || e.is_tag("label") || e.has_class("label"))
                && collapse(&e.text()) == "interactive"
        })
    });
    let mut samples = Vec::new();
    if interactive {
        warnings.push("interactive_samples_skipped".into());
    } else {
        for example in body.descendants().filter(|&e| markers::EXAMPLE.matches(e)) {
            if samples.len() == 64 {
                return Err(fail("parser_failure", "too_many_samples"));
            }
            let input = scoped(scoped(example, markers::INPUT)?, markers::SAMPLE)?;
            let output = scoped(scoped(example, markers::OUTPUT)?, markers::SAMPLE)?;
            samples.push([canonical_sample(input)?, canonical_sample(output)?]);
        }
        if samples.is_empty() {
            warnings.push("no_samples".into());
        }
    }
    Ok((
        Box::new(Problem {
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some(if interactive { "interactive" } else { "batch" }.into()),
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
