//! Baekjoon public problem statements; only numbered problem paths are fetched.
use super::{
    Document,
    adapter::{Marker, Problem, ProblemRef, Resolved, classify, collapse, fail, quantity, unique},
    canonical_sample,
    dom::Element,
};
use crate::{http::Failure, names::RemoteIdentity};
use reqwest::Url;
use std::collections::BTreeMap;

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("span", "problem_title", "", "");
    pub const INFO: Marker = Marker::new("table", "problem-info", "", "");
    pub const LABEL: Marker = Marker::new("span", "", "problem-label", "");
    pub const HEADER: Marker = Marker::new("th", "", "", "");
    pub const BODY: Marker = Marker::new("tbody", "", "", "");
    pub const ROW: Marker = Marker::new("tr", "", "", "");
    pub const CELL: Marker = Marker::new("td", "", "", "");
    pub const PRE: Marker = Marker::new("pre", "", "", "");
    pub const SAMPLE_CLASS: &str = "sampledata";
    pub const FUNCTION: &str = "problem-label-func";
    pub const OUTPUT_ONLY: &str = "problem-label-submit";
    pub const SPJ: &str = "problem-label-spj";
    pub const INTERACTIVE: &str = "problem-label-interactive";
    pub const INPUT: &str = "sample-input-";
    pub const OUTPUT: &str = "sample-output-";
    pub const TIME: &str = "시간 제한";
    pub const MEMORY: &str = "메모리 제한";
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    let number = url
        .path()
        .strip_prefix("/problem/")
        .ok_or_else(|| fail("unsupported", "url"))?;
    let identity =
        RemoteIdentity::parse(&format!("boj:{number}")).map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("https://acmicpc.net/problem/{number}"),
        contest: None,
    }))
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    unique(markers::TITLE, doc)?;
    Ok(())
}

fn limits(doc: &Document) -> (Option<i64>, Option<i64>) {
    let tables = markers::INFO.find(doc);
    let [table] = tables.as_slice() else {
        return (None, None);
    };
    let headers: Vec<_> = table
        .descendants()
        .filter(|&e| markers::HEADER.matches(e))
        .map(|e| collapse(&e.text()))
        .collect();
    let cells: Vec<Element<'_>> = table
        .descendants()
        .find(|&e| markers::BODY.matches(e))
        .and_then(|body| body.children().find(|&e| markers::ROW.matches(e)))
        .map(|row| {
            row.children()
                .filter(|&e| markers::CELL.matches(e))
                .collect()
        })
        .unwrap_or_default();
    let value = |header: &str, unit: &str, scale| {
        let mut positions = headers
            .iter()
            .enumerate()
            .filter(|(_, h)| h.as_str() == header);
        let (position, _) = positions.next()?;
        if positions.next().is_some() {
            return None;
        }
        let text = collapse(&cells.get(position)?.text());
        let mut words = text.split_ascii_whitespace();
        let number = words.next()?;
        let (whole, fraction) = number.split_once('.').unwrap_or((number, "0"));
        if whole.is_empty()
            || fraction.is_empty()
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit())
            || words.next()? != unit
        {
            return None;
        }
        quantity(&format!("{number} {unit}"), &[(unit, scale)])
    };
    (
        value(markers::TIME, "초", 1000),
        value(markers::MEMORY, "MB", 1 << 20),
    )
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
    let (time_ms, memory_bytes) = limits(doc);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let labels = markers::LABEL.find(doc);
    if labels
        .iter()
        .any(|e| e.has_class(markers::FUNCTION) || e.has_class(markers::OUTPUT_ONLY))
    {
        return Err(fail("unsupported", "kind"));
    }
    if labels.iter().any(|e| e.has_class(markers::SPJ)) {
        warnings.push("multiple_answers_hint".into());
    }
    let interactive = labels.iter().any(|e| e.has_class(markers::INTERACTIVE));
    let mut problem = Box::new(Problem {
        io: Some(crate::report::FileIo::default()),
        identity: reference.identity.to_string(),
        url: reference.url.clone(),
        title,
        kind: Some(if interactive { "interactive" } else { "batch" }.into()),
        time_ms,
        memory_bytes,
        samples: Vec::new(),
        checker: None,
        attachment: None,
        fetched_at: String::new(),
    });
    if interactive {
        warnings.push("interactive_samples_skipped".into());
        return Ok((problem, warnings));
    }
    let mut pairs = BTreeMap::new();
    for element in doc.elements().filter(|&e| markers::PRE.matches(e)) {
        let Some(id) = element.attr("id") else {
            continue;
        };
        let (suffix, side) = if let Some(suffix) = id.strip_prefix(markers::INPUT) {
            (suffix, 0)
        } else if let Some(suffix) = id.strip_prefix(markers::OUTPUT) {
            (suffix, 1)
        } else {
            continue;
        };
        let ordinal = suffix
            .parse::<usize>()
            .ok()
            .filter(|&n| (1..=64).contains(&n));
        let Some(ordinal) = ordinal else {
            return Err(fail("parser_failure", "pairing"));
        };
        if suffix.starts_with('0')
            || !suffix.bytes().all(|b| b.is_ascii_digit())
            || !element.has_class(markers::SAMPLE_CLASS)
        {
            return Err(fail("parser_failure", "pairing"));
        }
        let pair = pairs.entry(ordinal).or_insert([None, None]);
        if pair[side].replace(element).is_some() {
            return Err(fail("parser_failure", "pairing"));
        }
    }
    for (index, (ordinal, pair)) in pairs.into_iter().enumerate() {
        let [Some(input), Some(output)] = pair else {
            return Err(fail("parser_failure", "pairing"));
        };
        if ordinal != index + 1 {
            return Err(fail("parser_failure", "pairing"));
        }
        problem
            .samples
            .push([canonical_sample(input)?, canonical_sample(output)?]);
    }
    if problem.samples.is_empty() {
        warnings.push("no_samples".into());
    }
    Ok((problem, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_urls_normalize_and_round_trip() {
        for number in ["1", "1000", "999999"] {
            for host in ["acmicpc.net", "www.acmicpc.net"] {
                let Resolved::Problem(reference) = super::super::resolve(&format!(
                    "http://{host}/problem/{number}?ignored=1#sample"
                ))
                .unwrap() else {
                    panic!("problem");
                };
                assert_eq!(reference.identity.to_string(), format!("boj:{number}"));
                assert_eq!(
                    reference.url,
                    format!("https://acmicpc.net/problem/{number}")
                );
                assert_eq!(
                    super::super::resolve(&reference.url).unwrap(),
                    Resolved::Problem(reference)
                );
            }
        }
    }
}
