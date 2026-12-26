//! English archive statements on acm.timus.ru; identity is in the query string.
use super::{
    Document,
    adapter::{
        Marker, Problem, ProblemRef, Resolved, classify, collapse, fail, hints, quantity, unique,
    },
    canonical_sample,
    dom::Element,
};
use crate::{http::Failure, names::RemoteIdentity};
use reqwest::Url;

pub mod markers {
    use super::Marker;
    pub const CONTENT: Marker = Marker::new("div", "", "problem_content", "");
    pub const TITLE: Marker = Marker::new("h2", "", "problem_title", "");
    pub const LIMITS: Marker = Marker::new("div", "", "problem_limits", "");
    pub const STATEMENT: Marker = Marker::new("div", "problem_text", "", "");
    pub const SAMPLE: Marker = Marker::new("table", "", "sample", "");
    pub const ROW: Marker = Marker::new("tr", "", "", "");
    pub const TH: Marker = Marker::new("th", "", "", "");
    pub const TD: Marker = Marker::new("td", "", "", "");
    pub const ROW_GROUPS: &[Marker] = &[
        Marker::new("thead", "", "", ""),
        Marker::new("tbody", "", "", ""),
        Marker::new("tfoot", "", "", ""),
    ];
    pub const UNKNOWN: Marker = Marker::new("div", "", "", "");
    pub const INPUT: &str = "input";
    pub const OUTPUT: &str = "output";
    pub const TIME_UNITS: &[(&str, u64)] = &[("second", 1000), ("seconds", 1000)];
    pub const MEMORY_UNITS: &[(&str, u64)] = &[("MB", 1 << 20)];
    pub const PRE: Marker = Marker::new("pre", "", "", "");
    pub const NOT_FOUND: &str = "Problem not found";
    pub const TIME: &str = "Time limit:";
    pub const MEMORY: &str = "Memory limit:";
    pub const INTERACTIVE: &str = "interactive problem";
    pub const LOGIN_PATH: &str = "/auth.aspx";
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    if url.path() != "/problem.aspx" {
        return Err(fail("unsupported", "url"));
    }
    let mut number = None;
    let mut space = None;
    let mut locale = None;
    for (name, value) in url.query_pairs() {
        let slot = match name.as_ref() {
            "num" => &mut number,
            "space" => &mut space,
            "locale" => &mut locale,
            _ => return Err(fail("unsupported", "url")),
        };
        if slot.replace(value.into_owned()).is_some() {
            return Err(fail("unsupported", "url"));
        }
    }
    if space.as_deref().is_some_and(|value| value != "1") {
        return Err(fail("unsupported", "url"));
    }
    let number = number.ok_or_else(|| fail("unsupported", "url"))?;
    let identity = RemoteIdentity::parse(&format!("timus:{number}"))
        .map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("https://acm.timus.ru/problem.aspx?space=1&num={number}"),
        contest: None,
    }))
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    if markers::CONTENT.find(doc).is_empty()
        && doc
            .elements()
            .any(|e| markers::UNKNOWN.matches(e) && collapse(&e.text()) == markers::NOT_FOUND)
    {
        return Err(fail("not_found", ""));
    }
    let content = unique(markers::CONTENT, doc)?;
    for marker in [markers::TITLE, markers::LIMITS, markers::STATEMENT] {
        let element = unique(marker, doc)?;
        if !content.descendants().any(|e| e.same_node(element)) {
            return Err(fail("unrecognized", "markers"));
        }
    }
    Ok(())
}

fn limit(text: &str, prefix: &str, units: &[(&str, u64)]) -> Option<i64> {
    let mut entries = text.split(prefix);
    entries.next()?;
    let entry = entries.next()?;
    if entries.next().is_some() {
        return None;
    }
    let entry = entry
        .split(markers::TIME)
        .next()?
        .split(markers::MEMORY)
        .next()?;
    let words: Vec<_> = entry.split_ascii_whitespace().collect();
    if words.len() != 2 || !units.iter().any(|(unit, _)| *unit == words[1]) {
        return None;
    }
    let mut parts = words[0].split('.');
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
    quantity(entry, units)
}

fn pre(cell: Element<'_>) -> Result<Element<'_>, Failure> {
    let mut pres = cell.descendants().filter(|&e| markers::PRE.matches(e));
    let first = pres
        .next()
        .ok_or_else(|| fail("parser_failure", "pairing"))?;
    if pres.next().is_some() {
        return Err(fail("parser_failure", "pairing"));
    }
    Ok(first)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let statement = unique(markers::STATEMENT, doc)?;
    let mut warnings = Vec::new();
    let title = collapse(&unique(markers::TITLE, doc)?.text());
    let prefix = format!("{}. ", reference.identity.native());
    let title = title
        .strip_prefix(prefix.as_str())
        .unwrap_or(&title)
        .to_owned();
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let mut limits = String::new();
    unique(markers::LIMITS, doc)?.visit_text(|s| limits.push_str(s), true);
    let time_ms = limit(&limits, markers::TIME, markers::TIME_UNITS);
    let memory_bytes = limit(&limits, markers::MEMORY, markers::MEMORY_UNITS);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let text = collapse(&statement.text());
    hints(&text, markers::TOLERANCE, markers::MULTIPLE, &mut warnings);
    let interactive = text.to_lowercase().contains(markers::INTERACTIVE);
    let mut parsed = Box::new(Problem {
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
        return Ok((parsed, warnings));
    }
    for table in statement
        .descendants()
        .filter(|&e| markers::SAMPLE.matches(e))
    {
        // HTML5 inserts tbody around bare rows. Permit row groups, but no
        // captions, nested tables, or other element children in the row tree.
        if !table.children().all(|e| {
            markers::ROW.matches(e)
                || (markers::ROW_GROUPS.iter().any(|marker| marker.matches(e))
                    && e.children().next().is_some()
                    && e.children().all(|row| markers::ROW.matches(row)))
        }) {
            return Err(fail("parser_failure", "pairing"));
        }
        let rows: Vec<_> = table
            .descendants()
            .filter(|&e| markers::ROW.matches(e))
            .collect();
        if rows.len() < 2 {
            return Err(fail("parser_failure", "pairing"));
        }
        let header: Vec<_> = rows[0].children().collect();
        if header.len() != 2
            || !header.iter().all(|&e| markers::TH.matches(e))
            || collapse(&header[0].text()) != markers::INPUT
            || collapse(&header[1].text()) != markers::OUTPUT
            || rows[0].descendants().any(|e| markers::PRE.matches(e))
        {
            return Err(fail("parser_failure", "pairing"));
        }
        for row in &rows[1..] {
            let cells: Vec<_> = row.children().collect();
            if cells.len() != 2
                || !cells.iter().all(|&e| markers::TD.matches(e))
                || parsed.samples.len() >= 64
            {
                return Err(fail("parser_failure", "pairing"));
            }
            parsed.samples.push([
                canonical_sample(pre(cells[0])?)?,
                canonical_sample(pre(cells[1])?)?,
            ]);
        }
    }
    if parsed.samples.is_empty() {
        warnings.push("no_samples".into());
    }
    Ok((parsed, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_identity_is_canonical_and_round_trips() {
        for input in [
            "http://acm.timus.ru/problem.aspx?num=1000&space=1#sample",
            "https://acm.timus.ru/problem.aspx?num=1000&locale=ru",
            "https://acm.timus.ru/problem.aspx?space=1&num=1000",
        ] {
            let Resolved::Problem(reference) = super::super::resolve(input).unwrap() else {
                panic!("expected problem");
            };
            assert_eq!(reference.identity.to_string(), "timus:1000");
            assert_eq!(reference.identity.directory().as_str(), "timus-1000");
            assert_eq!(
                reference.url,
                "https://acm.timus.ru/problem.aspx?space=1&num=1000"
            );
            assert_eq!(
                super::super::resolve(&reference.url).unwrap(),
                Resolved::Problem(reference)
            );
        }
    }

    #[test]
    fn table_rows_preserve_exact_bytes_and_order() {
        let Resolved::Problem(reference) =
            super::super::resolve("https://acm.timus.ru/problem.aspx?num=1000").unwrap()
        else {
            panic!("expected problem");
        };
        let doc = Document::parse(
            include_bytes!("../../tests/fixtures/sites/timus/two-rows/body-0.html"),
            None,
        )
        .unwrap();
        let (problem, warnings) = parse(&doc, &reference).unwrap();
        assert_eq!(problem.title.as_deref(), Some("Sum Paths"));
        assert_eq!(problem.time_ms, Some(1000));
        assert_eq!(problem.memory_bytes, Some(64 << 20));
        assert_eq!(
            problem.samples,
            vec![
                [b"7\n".to_vec(), b"49\n".to_vec()],
                [b"several\n".to_vec(), b"lines\n".to_vec()],
            ]
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn limit_numbers_and_units_are_exact() {
        for (text, expected) in [
            ("Time limit: 0.5 second", Some(500)),
            ("Time limit: 2 seconds", Some(2000)),
            ("Time limit: 2.5 seconds", Some(2500)),
            ("Time limit: 0.0001 second", None),
            ("Time limit: 1. second", None),
            ("Time limit: 1 minute", None),
            ("Time limit: 0 seconds", None),
            ("Time limit: 1 second Time limit: 2 seconds", None),
        ] {
            assert_eq!(
                limit(text, markers::TIME, &[("second", 1000), ("seconds", 1000)]),
                expected
            );
        }
    }
}
