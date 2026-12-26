//! NZOI Training's server-rendered problem pages: header limit lines, MathJax
//! statements and Pygments-highlighted sample lists.
use super::{
    Document, Problem, ProblemRef,
    adapter::{Marker, Resolved, classify, collapse, fail, hints, quantity, unique},
    canonical_sample,
    dom::Element,
};
use crate::{http::Failure, names::RemoteIdentity};
use reqwest::Url;

pub mod markers {
    use super::Marker;
    pub const TITLE_BOX: Marker = Marker::new("div", "main-page-title-box", "", "");
    pub const TITLE: Marker = Marker::new("h1", "", "", "");
    pub const CONTAINER: Marker = Marker::new("div", "main-container", "", "");
    pub const LABEL: Marker = Marker::new("b", "", "", "");
    pub const TAB_BOX: Marker = Marker::new("div", "", "tab_box", "");
    pub const STATEMENT: Marker = Marker::new("div", "", "statement", "");
    pub const SAMPLES: Marker = Marker::new("ul", "", "samples", "");
    pub const ITEM: Marker = Marker::new("li", "", "", "");
    pub const INPUT: Marker = Marker::new("div", "", "input", "");
    pub const OUTPUT: Marker = Marker::new("div", "", "output", "");
    pub const HEADING: Marker = Marker::new("h3", "", "", "");
    pub const HIGHLIGHT: Marker = Marker::new("div", "", "highlight", "");
    pub const CODE: Marker = Marker::new("pre", "", "", "");
    pub const PREVIEW: Marker = Marker::new("", "", "MathJax_Preview", "");
    pub const FORMULA_TYPE: &str = "math/tex";
    pub const INPUT_LABEL: &str = "Input:";
    pub const OUTPUT_LABEL: &str = "Output:";
    pub const MEMORY_LABEL: &str = "Memory limit:";
    pub const TIME_LABEL: &str = "Time limit:";
    pub const LABELS: &[&str] = &[INPUT_LABEL, OUTPUT_LABEL, MEMORY_LABEL, TIME_LABEL];
    pub const STDIN: &str = "Standard Input (stdin)";
    pub const STDOUT: &str = "Standard Output (stdout)";
    pub const SECONDS: &[(&str, u64)] = &[("seconds", 1000), ("second", 1000)];
    pub const MEGABYTES: &[(&str, u64)] = &[("megabytes", 1 << 20), ("megabyte", 1 << 20)];
    pub const LOGIN_PATH: &str = "/accounts/sign_in";
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    let path = url.path().strip_suffix('/').unwrap_or(url.path());
    let parts: Vec<_> = path.split('/').collect();
    match parts.as_slice() {
        ["", "problems", number] => {
            let identity = RemoteIdentity::parse(&format!("nzoi:{number}"))
                .map_err(|_| fail("unsupported", "url"))?;
            Ok(Resolved::Problem(ProblemRef {
                identity,
                url: format!("https://train.nzoi.org.nz/problems/{number}"),
                contest: None,
            }))
        }
        ["", "contests", id, ..] if !id.is_empty() => Err(fail("unsupported", "contest_no_parser")),
        _ => Err(fail("unsupported", "url")),
    }
}

fn markers_failure() -> Failure {
    fail("unrecognized", "markers")
}

fn title_heading(doc: &Document) -> Result<Element<'_>, Failure> {
    let title_box = unique(markers::TITLE_BOX, doc)?;
    let mut headings = title_box
        .descendants()
        .filter(|&e| markers::TITLE.matches(e));
    match (headings.next(), headings.next()) {
        (Some(heading), None) => Ok(heading),
        _ => Err(markers_failure()),
    }
}

fn statement(doc: &Document) -> Result<Element<'_>, Failure> {
    let mut found = markers::STATEMENT
        .find(doc)
        .into_iter()
        .filter(|e| e.parent().is_some_and(|p| markers::TAB_BOX.matches(p)));
    match (found.next(), found.next()) {
        (Some(statement), None) => Ok(statement),
        _ => Err(markers_failure()),
    }
}

/// The `<b>Label: </b>value<br />` lines directly inside `div#main-container`.
fn header_lines(doc: &Document) -> Result<Vec<(String, String)>, Failure> {
    let container = unique(markers::CONTAINER, doc)?;
    let mut lines = Vec::new();
    for label in container.children().filter(|&e| markers::LABEL.matches(e)) {
        let name = collapse(&label.text());
        if markers::LABELS.contains(&name.as_str()) {
            let value = collapse(&label.next_text_sibling().unwrap_or_default());
            lines.push((name, value));
        }
    }
    Ok(lines)
}

fn single<'a>(lines: &'a [(String, String)], name: &str) -> Result<&'a str, Failure> {
    let mut found = lines.iter().filter(|line| line.0.as_str() == name);
    match (found.next(), found.next()) {
        (Some(line), None) => Ok(line.1.as_str()),
        _ => Err(markers_failure()),
    }
}

fn standard_io(lines: &[(String, String)]) -> bool {
    lines.iter().all(|(name, value)| match name.as_str() {
        markers::INPUT_LABEL => value.as_str() == markers::STDIN,
        markers::OUTPUT_LABEL => value.as_str() == markers::STDOUT,
        _ => true,
    })
}

/// `<number> <unit>` exactly; fractions are allowed only when `fractional`.
fn measure(value: &str, units: &[(&str, u64)], fractional: bool) -> Option<i64> {
    let words: Vec<_> = value.split(' ').collect();
    let [number, unit] = words.as_slice() else {
        return None;
    };
    let (number, unit) = (*number, *unit);
    if !units.iter().any(|&(name, _)| name == unit) {
        return None;
    }
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let has_point = number.contains('.');
    let shaped = !whole.is_empty()
        && digits(whole)
        && digits(fraction)
        && (fractional || !has_point)
        && (!has_point || !fraction.is_empty());
    if !shaped {
        return None;
    }
    quantity(value, units)
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    title_heading(doc)?;
    statement(doc)?;
    let lines = header_lines(doc)?;
    single(&lines, markers::TIME_LABEL)?;
    single(&lines, markers::MEMORY_LABEL)?;
    Ok(())
}

/// Statement prose with each formula's TeX once: previews are dropped and
/// the `math/tex` script body is kept.
fn statement_text(statement: Element<'_>) -> String {
    statement.text_excluding(|e| {
        markers::PREVIEW.matches(e)
            || (e.is_tag("script")
                && !e
                    .attr("type")
                    .is_some_and(|t| t.starts_with(markers::FORMULA_TYPE)))
    })
}

fn only_child(parent: Element<'_>, marker: Marker) -> Option<Element<'_>> {
    let mut found = parent.children().filter(move |&e| marker.matches(e));
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

fn side(div: Element<'_>, prefix: &str, serial: usize) -> Result<Vec<u8>, Failure> {
    let bad = || fail("parser_failure", "pairing");
    let mut headings = div.descendants().filter(|&e| markers::HEADING.matches(e));
    let heading = headings.next().ok_or_else(bad)?;
    if headings.next().is_some() || collapse(&heading.text()) != format!("{prefix} {serial}") {
        return Err(bad());
    }
    let mut blocks = div.descendants().filter(|&e| markers::HIGHLIGHT.matches(e));
    let block = blocks.next().ok_or_else(bad)?;
    if blocks.next().is_some() {
        return Err(bad());
    }
    let pre = only_child(block, markers::CODE).ok_or_else(bad)?;
    Ok(canonical_sample(pre)?)
}

fn samples(statement: Element<'_>) -> Result<Vec<[Vec<u8>; 2]>, Failure> {
    let bad = || fail("parser_failure", "pairing");
    let parent = statement.parent().ok_or_else(markers_failure)?;
    let mut lists = parent.children().filter(|&e| markers::SAMPLES.matches(e));
    let Some(list) = lists.next() else {
        return Ok(Vec::new());
    };
    if lists.next().is_some() {
        return Err(markers_failure());
    }
    let items: Vec<_> = list
        .children()
        .filter(|&e| markers::ITEM.matches(e))
        .collect();
    if items.len() > 64 {
        return Err(fail("parser_failure", "too_many_samples"));
    }
    let mut samples = Vec::with_capacity(items.len());
    for (index, item) in items.into_iter().enumerate() {
        let serial = index + 1;
        let input = only_child(item, markers::INPUT).ok_or_else(bad)?;
        let output = only_child(item, markers::OUTPUT).ok_or_else(bad)?;
        samples.push([
            side(input, "Sample Input", serial)?,
            side(output, "Sample Output", serial)?,
        ]);
    }
    Ok(samples)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let lines = header_lines(doc)?;
    // Only standard streams are supported; refuse before any sample work.
    if !standard_io(&lines) {
        return Err(fail("unsupported", "file_io"));
    }
    let mut warnings = Vec::new();
    let title = collapse(&title_heading(doc)?.text());
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let time_ms = measure(single(&lines, markers::TIME_LABEL)?, markers::SECONDS, true);
    let memory_bytes = measure(
        single(&lines, markers::MEMORY_LABEL)?,
        markers::MEGABYTES,
        false,
    );
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let statement = statement(doc)?;
    hints(
        &statement_text(statement),
        markers::TOLERANCE,
        markers::MULTIPLE,
        &mut warnings,
    );
    let samples = samples(statement)?;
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
