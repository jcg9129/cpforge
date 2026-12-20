//! Public dmoj.ca statements following DMOJ's open-source problem templates.
use super::{
    Document,
    adapter::{Marker, Problem, ProblemRef, classify, collapse, fail, hints, quantity, unique},
    canonical_sample,
    dom::Element,
};
use crate::http::Failure;

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("div", "", "problem-title", "");
    pub const H2: Marker = Marker::new("h2", "", "", "");
    pub const STATEMENT: Marker = Marker::new("div", "", "content-description", "");
    pub const LANG_LIMITS: Marker = Marker::new("div", "", "problem-lang-limits", "");
    pub const ENTRY: Marker = Marker::new("div", "", "problem-info-entry", "");
    pub const NAME: Marker = Marker::new("span", "", "pi-name", "");
    pub const VALUE: Marker = Marker::new("span", "", "pi-value", "");
    pub const PRE: Marker = Marker::new("pre", "", "", "");
    pub const HEADINGS: &[Marker] = &[
        Marker::new("h1", "", "", ""),
        Marker::new("h2", "", "", ""),
        Marker::new("h3", "", "", ""),
        Marker::new("h4", "", "", ""),
        Marker::new("h5", "", "", ""),
        Marker::new("h6", "", "", ""),
    ];
    pub const TIME: &str = "Time limit:";
    pub const MEMORY: &str = "Memory limit:";
    pub const INPUT: &str = "sample input";
    pub const OUTPUTS: &[&str] = &["sample output", "output for sample input"];
    pub const INTERACTIVE: &str = "this is an interactive problem";
    pub const LOGIN_PATH: &str = "/accounts/login";
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

fn outside_language_limits(element: Element<'_>) -> bool {
    std::iter::successors(Some(element), |parent| parent.parent())
        .all(|parent| !markers::LANG_LIMITS.matches(parent))
}

fn one_descendant(parent: Element<'_>, marker: Marker) -> Result<Element<'_>, Failure> {
    let mut found = parent
        .descendants()
        .filter(|&e| marker.matches(e) && outside_language_limits(e));
    let element = found
        .next()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if found.next().is_some() {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(element)
}

fn limit<'a>(doc: &'a Document, name: &str) -> Result<Element<'a>, Failure> {
    let mut entries = doc.elements().filter(|&e| {
        markers::ENTRY.matches(e)
            && outside_language_limits(e)
            && e.descendants()
                .filter(|&e| outside_language_limits(e))
                .any(|e| markers::NAME.matches(e) && collapse(&e.text()) == name)
    });
    let entry = entries
        .next()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if entries.next().is_some() {
        return Err(fail("unrecognized", "markers"));
    }
    one_descendant(entry, markers::NAME)?;
    one_descendant(entry, markers::VALUE)
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    one_descendant(unique(markers::TITLE, doc)?, markers::H2)?;
    unique(markers::STATEMENT, doc)?;
    limit(doc, markers::TIME)?;
    limit(doc, markers::MEMORY)?;
    Ok(())
}

fn time(text: &str) -> Option<i64> {
    let number = text.strip_suffix('s')?;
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
    let (number, scale) = [('K', 1u64 << 10), ('M', 1 << 20), ('G', 1 << 30)]
        .into_iter()
        .find_map(|(unit, scale)| text.strip_suffix(unit).map(|number| (number, scale)))?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    quantity(&format!("{number} bytes"), &[("bytes", scale)])
}

// Match the whole heading. Explanation headings and prose never count.
fn heading(text: &str) -> Option<(bool, Option<&str>)> {
    for (prefix, input) in std::iter::once((markers::INPUT, true))
        .chain(markers::OUTPUTS.iter().map(|&prefix| (prefix, false)))
    {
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

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let statement = unique(markers::STATEMENT, doc)?;
    let mut warnings = Vec::new();
    let title = collapse(&one_descendant(unique(markers::TITLE, doc)?, markers::H2)?.text());
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let time_ms = time(&collapse(&limit(doc, markers::TIME)?.text()));
    let memory_bytes = memory(&collapse(&limit(doc, markers::MEMORY)?.text()));
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let text = collapse(&statement.text()).to_lowercase();
    hints(&text, markers::TOLERANCE, markers::MULTIPLE, &mut warnings);
    let interactive = text.contains(markers::INTERACTIVE);
    let mut parsed = Box::new(Problem {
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
    let pairing = || fail("parser_failure", "pairing");
    let mut numbered = None;
    let mut pending = None;
    for element in statement
        .descendants()
        .filter(|&e| markers::HEADINGS.iter().any(|m| m.matches(e)))
    {
        let text = collapse(&element.text()).to_lowercase();
        let Some((input, number)) = heading(&text) else {
            continue;
        };
        if numbered.is_some_and(|mode| mode != number.is_some())
            || input == pending.is_some()
            || parsed.samples.len() >= 64
        {
            return Err(pairing());
        }
        numbered = Some(number.is_some());
        if let Some(number) = number {
            if number.parse::<usize>().ok() != Some(parsed.samples.len() + 1) {
                return Err(pairing());
            }
        }
        let pre = element
            .next_element_sibling()
            .filter(|&e| markers::PRE.matches(e))
            .ok_or_else(pairing)?;
        let bytes = canonical_sample(pre)?;
        if input {
            pending = Some(bytes);
        } else {
            parsed
                .samples
                .push([pending.take().ok_or_else(pairing)?, bytes]);
        }
    }
    if pending.is_some() {
        return Err(pairing());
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
    fn exact_numeric_limit_syntax_and_bounds() {
        for (text, expected) in [("2.0s", 2000), ("1s", 1000), ("0.5s", 500), ("0.001s", 1)] {
            assert_eq!(time(text), Some(expected));
        }
        for text in [
            "0s", "0.0005s", "2 s", "2.s", ".5s", "2ms", "-1s", "NaNs", "1.2.3s",
        ] {
            assert_eq!(time(text), None, "{text}");
        }
        for (text, expected) in [("256M", 256 << 20), ("1G", 1 << 30), ("512K", 512 << 10)] {
            assert_eq!(memory(text), Some(expected));
        }
        for text in ["0M", "1.5G", "256MB", "1 G", "1g", "-1M"] {
            assert_eq!(memory(text), None, "{text}");
        }
    }

    #[test]
    fn sample_heading_matches_the_whole_text() {
        assert_eq!(heading("sample input"), Some((true, None)));
        assert_eq!(
            heading("output for sample input 2"),
            Some((false, Some("2")))
        );
        for text in [
            "explanation for sample output 1",
            "sample input 1 explanation",
            "sample input -1",
            "sample inputs",
            "sample output 1.0",
        ] {
            assert_eq!(heading(text), None, "{text}");
        }
    }
}
