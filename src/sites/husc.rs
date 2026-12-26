//! HUSC's custom fl- theme. Transport follows DMOJ; markup is independent.
use super::{
    Document,
    adapter::{
        Marker, Problem, ProblemRef, Resolved, classify, collapse, fail, hints, quantity, unique,
    },
    canonical_sample, dmoj,
    dom::Element,
};
use crate::{http::Failure, names::RemoteIdentity};
use reqwest::Url;

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("h1", "", "fl-page-header__title", "");
    pub const STATEMENT: Marker = Marker::new("div", "", "fl-problem-statement__text", "");
    pub const STAT: Marker = Marker::new("div", "", "fl-stat", "");
    pub const SAMPLE: Marker = Marker::new("div", "", "fl-sample", "");
    pub const HEAD: Marker = Marker::new("div", "", "fl-sample__head", "");
    pub const H5: Marker = Marker::new("h5", "", "", "");
    pub const TIME: &[&str] = &["Giới hạn thời gian", "Time limit"];
    pub const MEMORY: &[&str] = &["Giới hạn bộ nhớ", "Memory limit"];
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    let path = url.path().strip_suffix('/').unwrap_or(url.path());
    let parts: Vec<_> = path.split('/').collect();
    match parts.as_slice() {
        ["", "problem", code] => {
            let identity = RemoteIdentity::parse(&format!("husc:{code}"))
                .map_err(|_| fail("unsupported", "url"))?;
            Ok(Resolved::Problem(ProblemRef {
                identity,
                url: format!("https://coder.husc.edu.vn/problem/{code}"),
                contest: None,
            }))
        }
        ["", "contest", key, ..] if !key.is_empty() => {
            Err(fail("unsupported", "contest_no_parser"))
        }
        _ => Err(fail("unsupported", "url")),
    }
}

fn statement(doc: &Document) -> Result<Element<'_>, Failure> {
    if markers::STATEMENT.find(doc).is_empty() && doc.has_pdfdata_reference {
        return Err(fail("unsupported", "statement_attachment"));
    }
    unique(markers::STATEMENT, doc)
}

// Missing labels/values are unavailable metadata; duplicate labels are ambiguous.
fn limit(doc: &Document, labels: &[&str]) -> Result<Option<String>, Failure> {
    let mut found = None;
    for stat in doc.elements().filter(|&e| markers::STAT.matches(e)) {
        for label in stat.descendants().filter(|e| e.is_tag("dt")) {
            if !labels.contains(&collapse(&label.text()).as_str()) {
                continue;
            }
            if found.is_some() {
                return Err(fail("unrecognized", "markers"));
            }
            let values: Vec<_> = stat.descendants().filter(|e| e.is_tag("dd")).collect();
            found = Some(if values.len() == 1 {
                Some(collapse(&values[0].text()))
            } else {
                None
            });
        }
    }
    Ok(found.flatten())
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", dmoj::markers::CHALLENGE)])?;
    statement(doc)?;
    unique(markers::TITLE, doc)?;
    limit(doc, markers::TIME)?;
    limit(doc, markers::MEMORY)?;
    Ok(())
}

fn time(text: &str) -> Option<i64> {
    let normalized = text.replace(',', ".");
    let number = normalized.strip_suffix('s')?.trim_end();
    let mut parts = number.split('.');
    let whole = parts.next()?;
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if let Some(fraction) = parts.next() {
        if fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    if parts.next().is_some() {
        return None;
    }
    quantity(&format!("{number} s"), &[("s", 1000)])
}

fn memory(text: &str) -> Option<i64> {
    let text = text.strip_suffix('B').unwrap_or(text);
    let (number, scale) = [('K', 1u64 << 10), ('M', 1 << 20), ('G', 1 << 30)]
        .into_iter()
        .find_map(|(unit, scale)| text.strip_suffix(unit).map(|n| (n.trim_end(), scale)))?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    quantity(&format!("{number} bytes"), &[("bytes", scale)])
}

fn one_descendant(parent: Element<'_>, marker: Marker) -> Result<Element<'_>, Failure> {
    let mut found = parent.descendants().filter(|&e| marker.matches(e));
    let element = found
        .next()
        .ok_or_else(|| fail("parser_failure", "pairing"))?;
    if found.next().is_some() {
        return Err(fail("parser_failure", "pairing"));
    }
    Ok(element)
}

fn heading(text: &str) -> Option<(bool, Option<&str>)> {
    for (prefix, input) in [("sample input", true), ("sample output", false)] {
        if text == prefix {
            return Some((input, None));
        }
        if let Some(number) = text.strip_prefix(prefix).and_then(|s| s.strip_prefix(' ')) {
            if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) {
                return Some((input, Some(number)));
            }
        }
    }
    None
}

fn samples(statement: Element<'_>) -> Result<Vec<[Vec<u8>; 2]>, Failure> {
    let pairing = || fail("parser_failure", "pairing");
    let mut samples = Vec::new();
    let mut numbered = None;
    let mut pending = None;
    for sample in statement
        .descendants()
        .filter(|&e| markers::SAMPLE.matches(e))
    {
        let head = one_descendant(sample, markers::HEAD)?;
        let text = collapse(&one_descendant(head, markers::H5)?.text()).to_lowercase();
        let (input, number) = heading(&text).ok_or_else(pairing)?;
        if numbered.is_some_and(|mode| mode != number.is_some()) || input == pending.is_some() {
            return Err(pairing());
        }
        if samples.len() >= 64 {
            return Err(fail("parser_failure", "too_many_samples"));
        }
        numbered = Some(number.is_some());
        if number.is_some_and(|n| n.parse::<usize>().ok() != Some(samples.len() + 1)) {
            return Err(pairing());
        }
        let pre = head
            .next_element_sibling()
            .filter(|e| e.is_tag("pre"))
            .ok_or_else(pairing)?;
        let bytes = canonical_sample(pre)?;
        if input {
            pending = Some(bytes);
        } else {
            samples.push([pending.take().ok_or_else(pairing)?, bytes]);
        }
    }
    if pending.is_some() {
        return Err(pairing());
    }
    Ok(samples)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let statement = statement(doc)?;
    let mut warnings = Vec::new();
    let title = collapse(&unique(markers::TITLE, doc)?.text());
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let time_ms = limit(doc, markers::TIME)?.as_deref().and_then(time);
    let memory_bytes = limit(doc, markers::MEMORY)?.as_deref().and_then(memory);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let text = collapse(&statement.text()).to_lowercase();
    hints(
        &text,
        dmoj::markers::TOLERANCE,
        dmoj::markers::MULTIPLE,
        &mut warnings,
    );
    let interactive = text.contains(dmoj::markers::INTERACTIVE);
    let samples = if interactive {
        warnings.push("interactive_samples_skipped".into());
        Vec::new()
    } else {
        let samples = samples(statement)?;
        if samples.is_empty() {
            warnings.push("no_samples".into());
        }
        samples
    };
    Ok((
        Box::new(Problem {
            io: Some(crate::report::FileIo::default()),
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some(if interactive { "interactive" } else { "batch" }.into()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_are_exact_positive_whole_units() {
        for (text, expected) in [
            ("3,0 s", 3000),
            ("3.0 s", 3000),
            ("1.5 s", 1500),
            ("1s", 1000),
            ("0.001s", 1),
        ] {
            assert_eq!(time(text), Some(expected), "{text}");
        }
        for text in [
            "0s",
            "-1s",
            ".5s",
            "1.s",
            "1ms",
            "1.2.3s",
            "0.0005s",
            "1 s extra",
        ] {
            assert_eq!(time(text), None, "{text}");
        }
        for (text, expected) in [
            ("256 MB", 256 << 20),
            ("512M", 512 << 20),
            ("512 KB", 512 << 10),
            ("1G", 1 << 30),
            ("1 GB", 1 << 30),
        ] {
            assert_eq!(memory(text), Some(expected), "{text}");
        }
        for text in ["0M", "1.5G", "-1M", "256 mb", "256", "256MB extra"] {
            assert_eq!(memory(text), None, "{text}");
        }
    }
}
