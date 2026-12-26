//! Algotester's English, single-page archive statements.
use super::{
    Document,
    adapter::{Marker, Problem, ProblemRef, classify, collapse, fail, hints, quantity},
    api, canonical_sample,
    dom::Element,
};
use crate::http::Failure;

pub mod markers {
    use super::Marker;
    pub const STATEMENT: Marker = Marker::new("div", "", "statement-html", "");
    pub const TITLE: Marker = Marker::new("h1", "", "problem-name", "");
    pub const SAMPLES: Marker = Marker::new("table", "", "sample-test-table", "");
    pub const ROW: Marker = Marker::new("tr", "", "sample-test-content", "");
    pub const BODY: Marker = Marker::new("body", "", "", "");
    pub const NOT_FOUND: &str = "Entry Not Found";
    pub const LIMITS: &str = "Limits:";
    pub const LOGIN_PATH: &str = "/Account/LogIn";
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
    pub const INTERACTIVE: &str = super::super::dmoj::markers::INTERACTIVE;
}

fn title(statement: Element<'_>) -> Result<Element<'_>, Failure> {
    let mut titles = statement
        .descendants()
        .filter(|&e| markers::TITLE.matches(e));
    let title = titles
        .next()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if titles.next().is_some() {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(title)
}

/// Real pages hold two `div.statement-html`: the statement inside
/// `#block-html` and the editorial tab inside `#block-html-analysis`.
fn statement(doc: &Document) -> Result<Element<'_>, Failure> {
    let blocks = markers::STATEMENT.find(doc);
    let in_block: Vec<_> = blocks
        .iter()
        .copied()
        .filter(|e| {
            std::iter::successors(e.parent(), |p| p.parent())
                .any(|p| p.attr("id").as_deref() == Some("block-html"))
        })
        .collect();
    match (in_block.as_slice(), blocks.as_slice()) {
        ([one], _) => Ok(*one),
        ([], [one]) => Ok(*one),
        _ => Err(fail("unrecognized", "markers")),
    }
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    if markers::STATEMENT.find(doc).is_empty()
        && markers::BODY
            .find(doc)
            .iter()
            .any(|e| collapse(&e.text()).contains(markers::NOT_FOUND))
    {
        return Err(fail("not_found", ""));
    }
    title(statement(doc)?)?;
    if markers::SAMPLES.find(doc).len() > 1 {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(())
}

fn limits(text: &str) -> (Option<i64>, Option<i64>) {
    let Some((time, memory)) = text
        .strip_prefix(markers::LIMITS)
        .and_then(|s| s.trim().split_once(','))
    else {
        return (None, None);
    };
    let time_ms = time.trim().strip_suffix(" sec.").and_then(|number| {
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
        quantity(time.trim(), &[("sec", 1000)])
    });
    let memory_bytes = memory.trim().split_once(' ').and_then(|(number, unit)| {
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let scale = match unit {
            "MiB" | "MB" => 1 << 20,
            "KiB" => 1 << 10,
            _ => return None,
        };
        number
            .parse::<i64>()
            .ok()?
            .checked_mul(scale)
            .filter(|&n| n > 0 && n <= 1 << 53)
    });
    (time_ms, memory_bytes)
}

fn side<'a>(row: Element<'a>, prefix: &str) -> Result<(Element<'a>, String), Failure> {
    let mut cells = row.descendants().filter_map(|cell| {
        if !cell.is_tag("td") {
            return None;
        }
        let id = cell.attr("id")?;
        Some((cell, id.strip_prefix(prefix)?.to_owned()))
    });
    let (cell, suffix) = cells
        .next()
        .ok_or_else(|| fail("parser_failure", "pairing"))?;
    // Real ids join two numbers: `i_70543_73425` / `o_70543_73425`.
    if cells.next().is_some()
        || suffix.is_empty()
        || !suffix.bytes().all(|b| b.is_ascii_digit() || b == b'_')
    {
        return Err(fail("parser_failure", "pairing"));
    }
    Ok((cell, suffix))
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let statement = statement(doc)?;
    let mut warnings = Vec::new();
    let title = api::title(&title(statement)?.text(), &mut warnings);
    let line = statement
        .descendants()
        .filter(|e| e.is_tag("i"))
        .map(|e| collapse(&e.text()))
        .find(|text| text.starts_with(markers::LIMITS))
        .unwrap_or_default();
    let (time_ms, memory_bytes) = limits(&line);
    api::limits(time_ms, memory_bytes, true, &mut warnings);
    let prose = statement.text_excluding(|e| markers::SAMPLES.matches(e));
    hints(&prose, markers::TOLERANCE, markers::MULTIPLE, &mut warnings);
    let interactive = collapse(&prose)
        .to_lowercase()
        .contains(markers::INTERACTIVE);
    let mut samples = Vec::new();
    if interactive {
        warnings.push("interactive_samples_skipped".into());
    } else {
        if let Some(&table) = markers::SAMPLES.find(doc).first() {
            for row in table.descendants().filter(|&e| markers::ROW.matches(e)) {
                if samples.len() == 64 {
                    return Err(fail("parser_failure", "too_many_samples"));
                }
                let (input, i) = side(row, "i_")?;
                let (output, o) = side(row, "o_")?;
                if i != o {
                    return Err(fail("parser_failure", "pairing"));
                }
                samples.push([canonical_sample(input)?, canonical_sample(output)?]);
            }
        }
        if samples.is_empty() {
            warnings.push("no_samples".into());
        }
    }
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
