//! CSES problemset statements and sections; contest URLs are unsupported.
use super::{
    Document,
    adapter::{
        Marker, Member, Problem, ProblemRef, ProblemSet, SectionRef, classify, collapse, fail,
        hints, member, metadata, unique,
    },
    canonical_sample,
    dom::Element,
};
use crate::http::Failure;
use std::collections::HashSet;

pub mod markers {
    use super::Marker;
    pub const STATEMENT: Marker = Marker::new("", "", "md", "");
    pub const TITLE: Marker = Marker::new("h1", "", "", "");
    pub const LIMITS: Marker = Marker::new("ul", "", "task-constraints", "");
    pub const LIMIT_ITEM: Marker = Marker::new("li", "", "", "");
    pub const LOGIN: &[Marker] = &[Marker::new("form", "", "", "login")];
    pub const CHALLENGE: &[Marker] = &[
        Marker::new("title", "", "", "just a moment"),
        Marker::new("", "challenge-form", "", ""),
        Marker::new("", "challenge-running", "", ""),
        Marker::new("", "cf-chl-content", "", ""),
        Marker::new("", "cf-chl-container", "", ""),
        Marker::new("script", "", "", "window._cf_chl_opt"),
    ];
    pub const UNAVAILABLE: &[Marker] = &[Marker::new("", "", "error", "task is not public")];
    pub const UNKNOWN: &[Marker] = &[Marker::new("", "", "content", "task not found")];
    pub const INTERACTIVE: &[Marker] = &[
        Marker::new("html", "", "", "this is an interactive task"),
        Marker::new("html", "", "", "this is an interactive problem"),
    ];
    pub const OTHER_KIND: &[Marker] = &[Marker::new("html", "", "", "output-only task")];
    pub const EXAMPLE: &[Marker] = &[
        Marker::new("h1", "", "", "example"),
        Marker::new("h2", "", "", "example"),
        Marker::new("h3", "", "", "example"),
        Marker::new("h4", "", "", "example"),
    ];
    pub const BLOCK_END: &[Marker] = &[
        Marker::new("h1", "", "", ""),
        Marker::new("h2", "", "", ""),
        Marker::new("h3", "", "", ""),
        Marker::new("h4", "", "", ""),
    ];
    pub const LABEL: &[Marker] = &[
        Marker::new("p", "", "", ""),
        Marker::new("b", "", "", ""),
        Marker::new("strong", "", "", ""),
    ];
    pub const INPUT: &str = "Input:";
    pub const OUTPUT: &str = "Output:";
    pub const SAMPLE: Marker = Marker::new("pre", "", "", "");
    pub const LIST: Marker = Marker::new("", "", "content", "");
    pub const SECTION: Marker = Marker::new("h2", "", "", "");
    pub const TASKS: Marker = Marker::new("ul", "", "task-list", "");
    pub const LINK: Marker = Marker::new("a", "", "", "");
    pub const TASK_PATH: &str = "/problemset/task/";
    pub const TOLERANCE: &[&str] = &["absolute error", "relative error"];
    pub const MULTIPLE: &[&str] = &[
        "any valid answer",
        "multiple valid answers",
        "print any",
        "any of them will be accepted",
    ];
    pub const TIME_UNITS: &[(&str, u64)] = &[("s", 1000), ("ms", 1)];
}
// Statement headings may use the same tag as the page title.
fn title(doc: &Document) -> Result<Element<'_>, Failure> {
    let titles: Vec<_> = markers::TITLE
        .find(doc)
        .into_iter()
        .filter(|e| {
            let mut parent = e.parent();
            while let Some(p) = parent {
                if markers::STATEMENT.matches(p) {
                    return false;
                }
                parent = p.parent();
            }
            true
        })
        .collect();
    if titles.len() != 1 {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(titles[0])
}
pub(crate) fn recognize(doc: &Document, enumeration: bool) -> Result<(), Failure> {
    classify(
        doc,
        &[
            ("challenge", markers::CHALLENGE),
            ("auth_required", markers::LOGIN),
            ("not_available", markers::UNAVAILABLE),
            ("not_found", markers::UNKNOWN),
        ],
    )?;
    if enumeration {
        unique(markers::LIST, doc)?;
        if markers::TASKS.find(doc).is_empty() || markers::SECTION.find(doc).is_empty() {
            return Err(fail("unrecognized", "markers"));
        }
    } else {
        unique(markers::STATEMENT, doc)?;
        title(doc)?;
        if markers::LIMITS.find(doc).is_empty() {
            return Err(fail("unrecognized", "markers"));
        }
    }
    Ok(())
}
fn example(e: Element<'_>) -> bool {
    markers::EXAMPLE.iter().any(|m| m.matches(e))
}
fn label(e: Element<'_>) -> Option<bool> {
    if !markers::LABEL.iter().any(|m| m.matches(e)) {
        return None;
    }
    // A <p><b>Input:</b></p> is a single label, owned by the outer element.
    if e.parent()
        .is_some_and(|p| markers::LABEL.iter().any(|m| m.matches(p)))
    {
        return None;
    }
    match collapse(&e.text()).as_str() {
        markers::INPUT => Some(true),
        markers::OUTPUT => Some(false),
        _ => None,
    }
}
pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    let statement = unique(markers::STATEMENT, doc)?;
    let mut warnings = Vec::new();
    let mut parsed = metadata(
        reference,
        &title(doc)?.text(),
        &markers::LIMITS
            .find(doc)
            .into_iter()
            .flat_map(|e| e.children())
            .filter(|&e| markers::LIMIT_ITEM.matches(e))
            .collect::<Vec<_>>(),
        markers::TIME_UNITS,
        &mut warnings,
    );
    if markers::OTHER_KIND.iter().any(|m| !m.find(doc).is_empty()) {
        return Err(fail("unsupported", "kind"));
    }
    hints(
        &statement.text(),
        markers::TOLERANCE,
        markers::MULTIPLE,
        &mut warnings,
    );
    // Interactive examples need not follow the batch sample pairing rules.
    if markers::INTERACTIVE.iter().any(|m| !m.find(doc).is_empty()) {
        parsed.kind = Some("interactive".into());
        warnings.push("interactive_samples_skipped".into());
        return Ok((parsed, warnings));
    }
    let mut used = Vec::new();
    let mut pending = None;
    let mut active = false;
    let mut example_pairs = 0;
    for e in statement.descendants() {
        if example(e) {
            if pending.is_some() || (active && example_pairs == 0) {
                return Err(fail("parser_failure", "pairing"));
            }
            example_pairs = 0;
            active = true;
        } else if active && markers::BLOCK_END.iter().any(|m| m.matches(e)) {
            if pending.is_some() || example_pairs == 0 {
                return Err(fail("parser_failure", "pairing"));
            }
            active = false;
        }
        if let Some(input) = label(e) {
            if !active {
                return Err(fail("parser_failure", "pairing"));
            }
            let block = e
                .next_element_sibling()
                .filter(|&p| markers::SAMPLE.matches(p))
                .ok_or_else(|| fail("parser_failure", "pairing"))?;
            if used.iter().any(|u: &Element<'_>| u.same_node(block)) {
                return Err(fail("parser_failure", "pairing"));
            }
            used.push(block);
            let bytes = canonical_sample(block)?;
            if input {
                if pending.replace(bytes).is_some() {
                    return Err(fail("parser_failure", "pairing"));
                }
            } else {
                let input = pending
                    .take()
                    .ok_or_else(|| fail("parser_failure", "pairing"))?;
                parsed.samples.push([input, bytes]);
                example_pairs += 1;
                if parsed.samples.len() > 64 {
                    return Err(fail("parser_failure", "too_many_samples"));
                }
            }
        } else if active && markers::SAMPLE.matches(e) && !used.iter().any(|u| u.same_node(e)) {
            return Err(fail("parser_failure", "pairing"));
        }
    }
    if pending.is_some() || (active && example_pairs == 0) {
        return Err(fail("parser_failure", "pairing"));
    }
    if parsed.samples.is_empty() {
        if doc.elements().any(|e| label(e).is_some() || example(e)) {
            return Err(fail("parser_failure", "pairing"));
        }
        warnings.push("no_samples".into());
    }
    Ok((parsed, warnings))
}
pub(crate) fn section(doc: &Document, reference: &SectionRef) -> Result<ProblemSet, Failure> {
    let task = reference
        .task
        .as_ref()
        .ok_or_else(|| fail("unsupported", "section_requires_task"))?;
    let content = unique(markers::LIST, doc)?;
    let mut found = None;
    for heading in content
        .descendants()
        .filter(|&e| markers::SECTION.matches(e))
    {
        let list = heading
            .next_element_sibling()
            .filter(|&e| markers::TASKS.matches(e))
            .ok_or_else(|| fail("parser_failure", "section"))?;
        let mut identities = HashSet::new();
        let mut members = Vec::new();
        // General navigation shares the list markup with task sections.
        for link in list.descendants().filter(|&e| markers::LINK.matches(e)) {
            let Some(href) = link.attr("href") else {
                continue;
            };
            let Ok(url) = reqwest::Url::parse("https://cses.fi/problemset/")
                .and_then(|base| base.join(&href))
            else {
                continue;
            };
            let path = url.path().strip_suffix('/').unwrap_or(url.path());
            let Some(native) = path.strip_prefix(markers::TASK_PATH) else {
                continue;
            };
            if native.is_empty() || !native.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            if members.len() == 10_000 {
                return Err(fail("parser_failure", "too_many"));
            }
            let problem = member("https://cses.fi/problemset/", &href)?;
            if problem.identity.site().as_str() != "cses"
                || !identities.insert(problem.identity.clone())
            {
                return Err(fail("parser_failure", "member"));
            }
            members.push(Member {
                label: problem.identity.native().into(),
                problem,
            });
        }
        if members.iter().any(|m| m.problem.identity == task.identity) {
            if found.is_some() {
                return Err(fail("parser_failure", "section"));
            }
            let section = collapse(&heading.text());
            if section.is_empty() {
                return Err(fail("parser_failure", "section"));
            }
            found = Some(ProblemSet {
                site: "cses",
                section,
                members,
            });
        }
    }
    found.ok_or_else(|| fail("parser_failure", "section"))
}
