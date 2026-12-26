//! Server-rendered HackerEarth practice pages; challenge pages need contest context.
use super::{
    Document,
    adapter::{Marker, Problem, ProblemRef, classify, collapse, fail, hints, quantity},
    canonical_sample,
    dom::Element,
};
use crate::http::Failure;

pub mod markers {
    use super::Marker;
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

fn statement(doc: &Document) -> Result<Element<'_>, Failure> {
    let mut blocks = doc
        .elements()
        .filter(|e| e.is_tag("div") && e.has_class("prose") && e.has_class("prose-sm"));
    // Real pages hold a second prose block (the sample explanation) after
    // the statement; the statement is the first one.
    blocks.next().ok_or_else(|| fail("unrecognized", "markers"))
}

/// Real chips read `1s time` and `256MB memory`; separate the number from
/// its unit so both spellings parse as `1 s time` / `256 MB memory`.
fn spaced_unit(text: &str) -> String {
    let digits = text
        .bytes()
        .take_while(|b| b.is_ascii_digit() || *b == b'.')
        .count();
    match text[digits..].chars().next() {
        Some(c) if digits > 0 && c.is_ascii_alphabetic() => {
            format!("{} {}", &text[..digits], &text[digits..])
        }
        _ => text.to_owned(),
    }
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    statement(doc)?;
    Ok(())
}

fn inside(mut e: Element<'_>, ancestor: Element<'_>) -> bool {
    while let Some(parent) = e.parent() {
        if parent.same_node(ancestor) {
            return true;
        }
        e = parent;
    }
    false
}

/// A section heading: h1–h6, or (as on real pages, e.g. `Examples`) a leaf
/// `div` whose class list contains `font-semibold`.
fn heading(e: Element<'_>) -> bool {
    ["h1", "h2", "h3", "h4", "h5", "h6"]
        .iter()
        .any(|tag| e.is_tag(tag))
        || (e.is_tag("div") && e.has_class("font-semibold") && e.children().next().is_none())
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let block = statement(doc)?;
    let mut ancestor = block.parent();
    let mut main = None;
    while let Some(e) = ancestor {
        if e.is_tag("main") {
            main = Some(e);
            break;
        }
        ancestor = e.parent();
    }
    let header: Vec<_> = doc
        .elements()
        .take_while(|e| !e.same_node(block))
        .filter(|e| main.is_none_or(|m| inside(*e, m)))
        .collect();
    let mut warnings = Vec::new();
    let title = header
        .iter()
        .find(|e| e.is_tag("h1"))
        // Real pages have no h1: the title is a styled span in the header.
        .or_else(|| {
            header.iter().find(|e| {
                e.is_tag("span")
                    && e.has_class("text-foreground")
                    && e.has_class("text-lg")
                    && e.has_class("font-semibold")
            })
        })
        .map(|e| collapse(&e.text()))
        .filter(|s| !s.is_empty() && s.len() <= 1024);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let chips: Vec<_> = header
        .iter()
        .filter(|e| e.is_tag("span"))
        .map(|e| spaced_unit(&collapse(&e.text())))
        .collect();
    let mut times = chips.iter().filter(|s| s.ends_with(" time"));
    let time_ms = times
        .next()
        .and_then(|s| {
            let words: Vec<_> = s.split_ascii_whitespace().collect();
            (words.len() == 3 && matches!(words[1], "s" | "sec") && !words[0].ends_with('.'))
                .then(|| quantity(s, &[("s", 1000), ("sec", 1000)]))
                .flatten()
        })
        .filter(|_| times.next().is_none());
    let mut memories = chips.iter().filter(|s| s.ends_with(" memory"));
    let memory_bytes = memories
        .next()
        .and_then(|s| {
            let words: Vec<_> = s.split_ascii_whitespace().collect();
            (words.len() == 3 && words[1] == "MB" && words[0].bytes().all(|b| b.is_ascii_digit()))
                .then(|| quantity(s, &[("MB", 1 << 20)]))
                .flatten()
        })
        .filter(|_| memories.next().is_none());
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let text = collapse(&block.text()).to_lowercase();
    hints(&text, markers::TOLERANCE, markers::MULTIPLE, &mut warnings);
    if reference.url.contains("/problem/approximate/")
        && !warnings.iter().any(|w| w == "multiple_answers_hint")
    {
        warnings.push("multiple_answers_hint".into());
    }
    let interactive = text.contains(super::dmoj::markers::INTERACTIVE);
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
    let mut elements = doc
        .elements()
        .skip_while(|e| !e.same_node(block))
        .skip(1)
        .skip_while(|e| inside(*e, block));
    // The statement's section labels and preformatted prose are never samples.
    let examples = elements
        .find(|e| heading(*e) && matches!(collapse(&e.text()).as_str(), "Example" | "Examples"));
    if examples.is_some() {
        let mut label = None;
        let mut input = None;
        let mut pre = None;
        for e in elements {
            if pre.is_some_and(|p| inside(e, p)) {
                continue;
            }
            let text = collapse(&e.text());
            if (heading(e) && !matches!(text.as_str(), "Input" | "Output"))
                || (!e.is_tag("pre")
                    && !e.children().any(|c| collapse(&c.text()) == text)
                    && matches!(
                        text.to_ascii_lowercase().trim_end_matches(':'),
                        "explanation" | "sample explanation"
                    ))
            {
                break;
            }
            // A wrapper and its child may have the same text. Use the leaf label.
            if matches!(text.as_str(), "Input" | "Output")
                && !e.is_tag("pre")
                && !e.children().any(|c| collapse(&c.text()) == text)
                && label.replace(text).is_some()
            {
                return Err(fail("parser_failure", "pairing"));
            }
            if !e.is_tag("pre") || !e.has_class("whitespace-pre-wrap") {
                continue;
            }
            pre = Some(e);
            let bytes = canonical_sample(e)?;
            match (label.take().as_deref(), input.take()) {
                (Some("Input"), None) => input = Some(bytes),
                (Some("Output"), Some(input)) => {
                    parsed.samples.push([input, bytes]);
                    if parsed.samples.len() > 64 {
                        return Err(fail("parser_failure", "too_many_samples"));
                    }
                }
                _ => return Err(fail("parser_failure", "pairing")),
            }
        }
        if label.is_some() || input.is_some() {
            return Err(fail("parser_failure", "pairing"));
        }
    }
    if parsed.samples.is_empty() {
        warnings.push("no_samples".into());
    }
    Ok((parsed, warnings))
}
