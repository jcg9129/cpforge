//! Public open.kattis.com problems; samples come only from statement HTML.
use super::{
    Document,
    adapter::{
        Marker, Problem, ProblemRef, Resolved, classify, collapse, fail, hints, quantity, unique,
    },
    canonical_sample,
    dom::Element,
};
use crate::{http::Failure, names::RemoteIdentity};

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("h1", "", "book-page-heading", "");
    pub const STATEMENT: Marker = Marker::new("div", "", "problembody", "");
    pub const SUMMARY: Marker = Marker::new("div", "", "problem-summary", "");
    pub const ITEM: Marker = Marker::new("span", "", "problem-summary-item", "");
    pub const INTERACTION: Marker = Marker::new("h2", "", "", "");
    pub const SAMPLE: Marker = Marker::new("table", "", "sample", "");
    pub const ROW: Marker = Marker::new("tr", "", "", "");
    pub const ROW_GROUPS: &[Marker] = &[
        Marker::new("thead", "", "", ""),
        Marker::new("tbody", "", "", ""),
        Marker::new("tfoot", "", "", ""),
    ];
    pub const TH: Marker = Marker::new("th", "", "", "");
    pub const TD: Marker = Marker::new("td", "", "", "");
    pub const PRE: Marker = Marker::new("pre", "", "", "");
    pub const SAMPLE_HEADINGS: &[Marker] = &[
        Marker::new("th", "", "", ""),
        Marker::new("h1", "", "", ""),
        Marker::new("h2", "", "", ""),
        Marker::new("h3", "", "", ""),
        Marker::new("h4", "", "", ""),
        Marker::new("h5", "", "", ""),
        Marker::new("h6", "", "", ""),
    ];
    pub const INTERACTION_TEXT: &str = "Interaction";
    pub const CPU: &str = "CPU time limit:";
    pub const MEMORY: &str = "Memory limit:";
    pub const INPUT: &str = "Sample Input";
    pub const OUTPUT: &str = "Sample Output";
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
    pub const TIME_UNITS: &[(&str, u64)] = &[("s", 1000)];
    pub const MEMORY_UNITS: &[(&str, u64)] = &[("MB", 1 << 20), ("GB", 1 << 30)];
}

pub(crate) fn resolve(parts: &[&str]) -> Result<Resolved, Failure> {
    let id = match parts {
        ["", "problems", id] => *id,
        ["", "contests", c, "problems", id] if !c.is_empty() => *id,
        ["", "contests", c] | ["", "contests", c, "problems"] if !c.is_empty() => {
            return Err(fail("unsupported", "contest_no_parser"));
        }
        _ => return Err(fail("unsupported", "url")),
    };
    let identity =
        RemoteIdentity::parse(&format!("kattis:{id}")).map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("https://open.kattis.com/problems/{id}"),
        contest: None,
    }))
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    for marker in [markers::TITLE, markers::STATEMENT, markers::SUMMARY] {
        unique(marker, doc)?;
    }
    Ok(())
}

fn limit(summary: Element<'_>, prefix: &str, units: &[(&str, u64)]) -> Option<i64> {
    let items: Vec<_> = summary
        .descendants()
        .filter(|&e| {
            markers::ITEM.matches(e) && e.attr("title").is_some_and(|s| s.starts_with(prefix))
        })
        .collect();
    if items.len() != 1 {
        return None;
    }
    let text = collapse(&items[0].text());
    let words: Vec<_> = text.split_ascii_whitespace().collect();
    if words.len() != 2 || !units.iter().any(|(unit, _)| *unit == words[1]) {
        return None;
    }
    quantity(&text, units)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let statement = unique(markers::STATEMENT, doc)?;
    let summary = unique(markers::SUMMARY, doc)?;
    let mut warnings = Vec::new();
    let title = collapse(&unique(markers::TITLE, doc)?.text());
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let time_ms = limit(summary, markers::CPU, markers::TIME_UNITS);
    let memory_bytes = limit(summary, markers::MEMORY, markers::MEMORY_UNITS);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    hints(
        &statement.text(),
        markers::TOLERANCE,
        markers::MULTIPLE,
        &mut warnings,
    );
    let interactive = statement.descendants().any(|e| {
        markers::INTERACTION.matches(e) && collapse(&e.text()) == markers::INTERACTION_TEXT
    });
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
    let tables: Vec<_> = statement
        .descendants()
        .filter(|&e| markers::SAMPLE.matches(e))
        .collect();
    if tables.len() > 64 {
        return Err(fail("parser_failure", "pairing"));
    }
    let mut headers = Vec::new();
    for (index, table) in tables.iter().enumerate() {
        if !table.children().all(|e| {
            markers::ROW.matches(e)
                || (markers::ROW_GROUPS.iter().any(|m| m.matches(e))
                    && e.children().next().is_some()
                    && e.children().all(|row| markers::ROW.matches(row)))
        }) {
            return Err(fail("parser_failure", "pairing"));
        }
        let rows: Vec<_> = table
            .descendants()
            .filter(|&e| markers::ROW.matches(e))
            .collect();
        if rows.len() != 2 {
            return Err(fail("parser_failure", "pairing"));
        }
        let head: Vec<_> = rows[0].children().collect();
        let data: Vec<_> = rows[1].children().collect();
        if head.len() != 2
            || data.len() != 2
            || !head.iter().all(|&e| markers::TH.matches(e))
            || !data.iter().all(|&e| markers::TD.matches(e))
            || collapse(&head[0].text()) != format!("{} {}", markers::INPUT, index + 1)
            || collapse(&head[1].text()) != format!("{} {}", markers::OUTPUT, index + 1)
        {
            return Err(fail("parser_failure", "pairing"));
        }
        let pres: Vec<_> = table
            .descendants()
            .filter(|&e| markers::PRE.matches(e))
            .collect();
        let input: Vec<_> = data[0]
            .descendants()
            .filter(|&e| markers::PRE.matches(e))
            .collect();
        let answer: Vec<_> = data[1]
            .descendants()
            .filter(|&e| markers::PRE.matches(e))
            .collect();
        if pres.len() != 2 || input.len() != 1 || answer.len() != 1 {
            return Err(fail("parser_failure", "pairing"));
        }
        headers.push(head[0]);
        parsed
            .samples
            .push([canonical_sample(input[0])?, canonical_sample(answer[0])?]);
    }
    let stray_heading = doc.elements().any(|e| {
        markers::SAMPLE_HEADINGS.iter().any(|m| m.matches(e))
            && collapse(&e.text()).contains(markers::INPUT)
            && !headers.iter().any(|h| e.same_node(*h))
    });
    let sample_text_without_tables = parsed.samples.is_empty()
        && doc
            .elements()
            .filter(|e| e.is_tag("html"))
            .any(|e| collapse(&e.text()).contains(markers::INPUT));
    if stray_heading || sample_text_without_tables {
        return Err(fail("parser_failure", "pairing"));
    }
    if parsed.samples.is_empty() {
        warnings.push("no_samples".into());
    }
    Ok((parsed, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference() -> ProblemRef {
        let Resolved::Problem(reference) =
            super::super::resolve("https://open.kattis.com/problems/pebbles").unwrap()
        else {
            panic!("expected problem");
        };
        reference
    }

    #[test]
    fn statement_limits_ignore_metadata_cards_and_preserve_title() {
        let doc = Document::parse(
            include_bytes!("../../tests/fixtures/sites/kattis/ordinary/body-0.html"),
            None,
        )
        .unwrap();
        let (problem, warnings) = parse(&doc, &reference()).unwrap();
        assert_eq!(problem.title.as_deref(), Some("Pebble Paths"));
        assert_eq!(problem.time_ms, Some(5000));
        assert_eq!(problem.memory_bytes, Some(1 << 30));
        assert_eq!(problem.samples, vec![[b"1 2\n".to_vec(), b"3\n".to_vec()]]);
        assert!(warnings.is_empty());
    }

    #[test]
    fn missing_limit_and_interaction_have_distinct_semantics() {
        let doc = Document::parse(
            include_bytes!("../../tests/fixtures/sites/kattis/missing-cpu/body-0.html"),
            None,
        )
        .unwrap();
        let (problem, warnings) = parse(&doc, &reference()).unwrap();
        assert_eq!(problem.time_ms, None);
        assert_eq!(problem.memory_bytes, Some(1 << 30));
        assert_eq!(warnings, ["limits_unparsed{time_ms}"]);
        let doc = Document::parse(
            include_bytes!("../../tests/fixtures/sites/kattis/interactive/body-0.html"),
            None,
        )
        .unwrap();
        let (problem, warnings) = parse(&doc, &reference()).unwrap();
        assert_eq!(problem.kind.as_deref(), Some("interactive"));
        assert!(problem.samples.is_empty());
        assert_eq!(warnings, ["interactive_samples_skipped"]);
    }
}
