//! SPOJ author-written HTML; synthetic shapes follow Competitive Companion.
use super::{
    Document,
    adapter::{Marker, Problem, ProblemRef, classify, collapse, fail, hints, quantity, unique},
    canonical_sample,
    dom::Element,
};
use crate::http::Failure;

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("", "problem-name", "", "");
    pub const META: Marker = Marker::new("table", "problem-meta", "", "");
    pub const BODY: Marker = Marker::new("", "problem-body", "", "");
    pub const TIME: &str = "Time limit:";
    pub const MEMORY: &str = "Memory limit:";
    pub const INTERACTIVE: &str = "interactive problem";
    pub const HEADINGS: &[&str] = &["example", "example input", "sample", "sample input"];
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

pub(crate) fn recognize(doc: &Document, reference: &ProblemRef) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    let title = collapse(&unique(markers::TITLE, doc)?.text());
    if title.split_once(" - ").map(|(code, _)| code) != Some(reference.identity.native()) {
        return Err(fail("unrecognized", "markers"));
    }
    unique(markers::META, doc)?;
    unique(markers::BODY, doc)?;
    Ok(())
}

fn limit(table: Element<'_>, prefix: &str, unit: &str, scale: u64) -> Option<i64> {
    let values: Vec<_> = table
        .descendants()
        .filter(|e| e.is_tag("tr"))
        .map(|e| collapse(&e.text()))
        .filter_map(|text| text.strip_prefix(prefix).map(str::trim).map(str::to_owned))
        .collect();
    let [value] = values.as_slice() else {
        return None;
    };
    // Units are attached to numbers on SPOJ. Parse every range endpoint so an
    // invalid or fractional-millisecond endpoint cannot silently disappear.
    if prefix == markers::MEMORY && value.contains('-') {
        return None;
    }
    let mut largest = None;
    for endpoint in value.split('-') {
        let number = endpoint.trim().strip_suffix(unit)?.trim();
        let (whole, fraction) = number.split_once('.').unwrap_or((number, "0"));
        if whole.is_empty()
            || fraction.is_empty()
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let parsed = quantity(&format!("{number} {unit}"), &[(unit, scale)])?;
        largest = Some(largest.map_or(parsed, |old: i64| old.max(parsed)));
    }
    largest
}

fn label(line: &str) -> Option<usize> {
    let text = collapse(line).to_ascii_lowercase();
    if !text.ends_with(':') {
        return None;
    }
    match (text.contains("input"), text.contains("output")) {
        (true, false) => Some(0),
        (false, true) => Some(1),
        (true, true) => Some(2), // Ambiguous labels cannot delimit a section.
        (false, false) => None,
    }
}

fn blank_bounds(lines: &[&str]) -> std::ops::Range<usize> {
    let start = lines
        .iter()
        .position(|s| !s.trim().is_empty())
        .unwrap_or(lines.len());
    let end = lines
        .iter()
        .rposition(|s| !s.trim().is_empty())
        .map_or(start, |i| i + 1);
    start..end
}

fn section(lines: &[&str]) -> Vec<u8> {
    let mut text = lines[blank_bounds(lines)].join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text.into_bytes()
}

fn samples(body: Element<'_>) -> Result<Option<Vec<[Vec<u8>; 2]>>, Failure> {
    let mut found = false;
    let mut blocks = Vec::new();
    for child in body.children() {
        if !found {
            found =
                markers::HEADINGS.contains(&collapse(&child.text()).to_ascii_lowercase().as_str());
        } else if child.is_tag("pre") {
            blocks.push(canonical_sample(child)?);
        }
    }
    let texts: Vec<_> = blocks
        .iter()
        .map(|b| std::str::from_utf8(b).expect("canonical UTF-8"))
        .collect();
    if let [text] = texts.as_slice() {
        let lines: Vec<_> = text.split('\n').collect();
        let labels: Vec<_> = lines
            .iter()
            .enumerate()
            .filter_map(|(i, s)| label(s).map(|side| (i, side)))
            .collect();
        if let [(input, 0), (output, 1)] = labels.as_slice() {
            return Ok(Some(vec![[
                section(&lines[input + 1..*output]),
                section(&lines[output + 1..]),
            ]]));
        }
        return Ok(None);
    }
    if texts.is_empty() || texts.len() % 2 != 0 {
        return Ok(None);
    }
    let mut pairs = Vec::new();
    let (chunks, _) = texts.as_chunks::<2>();
    for pair in chunks {
        let mut sides = [Vec::new(), Vec::new()];
        for (side, text) in pair.iter().enumerate() {
            let lines: Vec<_> = text.split('\n').collect();
            let mut lines = &lines[blank_bounds(&lines)];
            if let Some(kind) = lines.first().and_then(|s| label(s)) {
                if kind != side {
                    return Ok(None);
                }
                lines = &lines[1..];
            }
            sides[side] = section(lines);
        }
        pairs.push(sides);
        if pairs.len() > 64 {
            return Err(fail("parser_failure", "too_many_samples"));
        }
    }
    Ok(Some(pairs))
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc, reference)?;
    let mut warnings = Vec::new();
    let text = collapse(&unique(markers::TITLE, doc)?.text());
    let title = text
        .split_once(" - ")
        .map(|(_, name)| name.to_owned())
        .filter(|s| !s.is_empty() && s.len() <= 1024);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let table = unique(markers::META, doc)?;
    let time_ms = limit(table, markers::TIME, "s", 1000);
    let memory_bytes = limit(table, markers::MEMORY, "MB", 1 << 20);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let body = unique(markers::BODY, doc)?;
    let text = body.text();
    hints(&text, markers::TOLERANCE, markers::MULTIPLE, &mut warnings);
    let interactive = text.to_ascii_lowercase().contains(markers::INTERACTIVE);
    let samples = if interactive {
        warnings.push("interactive_samples_skipped".into());
        Vec::new()
    } else if let Some(samples) = samples(body)? {
        samples
    } else {
        warnings.extend(["no_samples".into(), "samples_unparsed".into()]);
        Vec::new()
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
    use super::super::{Resolved, resolve};

    #[test]
    fn uppercase_codes_normalize_and_round_trip() {
        for code in ["TEST", "A", "0", "_", "A0_B1234"] {
            for host in ["www.spoj.com", "spoj.com"] {
                for slash in ["", "/"] {
                    let Resolved::Problem(reference) = resolve(&format!(
                        "http://{host}/problems/{code}{slash}?ignored=1#sample"
                    ))
                    .unwrap() else {
                        panic!("problem");
                    };
                    assert_eq!(reference.identity.to_string(), format!("spoj:{code}"));
                    assert_eq!(
                        reference.url,
                        format!("https://www.spoj.com/problems/{code}/")
                    );
                    assert_eq!(
                        resolve(&reference.url).unwrap(),
                        Resolved::Problem(reference)
                    );
                }
            }
        }
    }
}
