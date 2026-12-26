//! Shared Rails Judge problem parser for TIOJ and NTUCPC.
//! Site identity and canonical host are supplied by the ProblemRef.
use super::{
    Document, Problem, ProblemRef,
    adapter::{Marker, classify, collapse, fail, unique},
    api, canonical_sample,
    dom::Element,
};
use crate::http::Failure;

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("h4", "", "page-header", "");
    pub const PANEL_TITLE: Marker = Marker::new("h1", "", "panel-title", "");
    pub const SAMPLE: Marker = Marker::new("pre", "", "sample-testdata", "");
    pub const HEADERS: &[&str] = &[
        "No.",
        "Time Limit (ms)",
        "Memory Limit (VSS, KiB)",
        "Output Limit (KiB)",
        "Subtasks",
    ];
    pub const LOGIN_PATH: &str = "/users/sign_in";
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
}
fn limits_table(doc: &Document) -> Result<Element<'_>, Failure> {
    let tables: Vec<_> = doc
        .elements()
        .filter(|e| e.is_tag("table"))
        .filter(|table| {
            let headers: Vec<_> = table
                .children()
                .filter(|e| e.is_tag("thead"))
                .flat_map(|e| e.descendants())
                .filter(|e| e.is_tag("th"))
                .map(|e| collapse(&e.text_excluding(|e| e.is_tag("a"))))
                .collect();
            headers == markers::HEADERS
        })
        .collect();
    if tables.len() != 1 {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(tables[0])
}
fn heading(doc: &Document, native: &str) -> Result<String, Failure> {
    let text = collapse(&unique(markers::TITLE, doc)?.text());
    let (number, title) = text
        .split_once(" .")
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if number != native || (!title.is_empty() && !title.starts_with(' ')) {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(title.trim().to_owned())
}
pub(crate) fn recognize(doc: &Document, native: &str) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    heading(doc, native)?;
    limits_table(doc)?;
    Ok(())
}
fn maximum(table: Element<'_>, column: usize, scale: i64) -> Option<i64> {
    let rows: Vec<_> = table
        .children()
        .filter(|e| e.is_tag("tbody"))
        .flat_map(|e| e.children())
        .filter(|e| e.is_tag("tr"))
        .collect();
    let mut maximum = None;
    for row in rows {
        let cell = row.children().filter(|e| e.is_tag("td")).nth(column)?;
        let text = collapse(&cell.text());
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n = text.parse::<i64>().ok()?.checked_mul(scale)?;
        if n <= 0 || n > 1 << 53 {
            return None;
        }
        maximum = Some(maximum.unwrap_or(0).max(n));
    }
    maximum
}
fn samples(doc: &Document) -> Result<Vec<[Vec<u8>; 2]>, Failure> {
    let bad = || fail("parser_failure", "pairing");
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    for h in markers::PANEL_TITLE.find(doc) {
        let text = collapse(&h.text());
        let (serial, side) = if let Some(k) = text.strip_prefix("Sample Input ") {
            (k, &mut inputs)
        } else if let Some(k) = text.strip_prefix("Sample Output ") {
            (k, &mut outputs)
        } else if matches!(text.as_str(), "Sample Input" | "Sample Output") {
            return Err(bad());
        } else {
            continue;
        };
        if serial != (side.len() + 1).to_string() {
            return Err(bad());
        }
        let mut panel = h.parent().ok_or_else(bad)?;
        while !panel.has_class("panel") {
            panel = panel.parent().ok_or_else(bad)?;
        }
        let mut after_heading = false;
        let mut found = Vec::new();
        for e in panel.descendants() {
            if e.same_node(h) {
                after_heading = true;
            }
            if markers::SAMPLE.matches(e) {
                if !after_heading {
                    return Err(bad());
                }
                found.push(e);
            }
        }
        if found.len() != 1 {
            return Err(bad());
        }
        if side.len() == 64 {
            return Err(fail("parser_failure", "too_many_samples"));
        }
        side.push(canonical_sample(found[0])?);
    }
    // Every sample block belongs to exactly one numbered sample panel; a
    // stray one means the page shape is not understood.
    if inputs.len() != outputs.len() || markers::SAMPLE.find(doc).len() != inputs.len() * 2 {
        return Err(bad());
    }
    Ok(inputs
        .into_iter()
        .zip(outputs)
        .map(|(a, b)| [a, b])
        .collect())
}
pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc, reference.identity.native())?;
    let mut warnings = Vec::new();
    let title = api::title(&heading(doc, reference.identity.native())?, &mut warnings);
    let table = limits_table(doc)?;
    let time_ms = maximum(table, 1, 1);
    let memory_bytes = maximum(table, 2, 1024);
    api::limits(time_ms, memory_bytes, true, &mut warnings);
    let samples = samples(doc)?;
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
