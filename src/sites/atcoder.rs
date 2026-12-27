//! AtCoder's marker table and contract-defined statement/contest structure.
use super::{
    Document,
    adapter::{
        ContestRef, Marker, Member, ParsedContest, Problem, ProblemRef, classify, collapse, fail,
        hints, member, metadata, unique,
    },
    canonical_sample,
    dom::Element,
};
use crate::http::Failure;
use std::collections::{BTreeMap, HashSet};

/// All site-specific element and prose recognition lives in this table.
pub mod markers {
    use super::Marker;
    pub const STATEMENT: Marker = Marker::new("", "task-statement", "", "");
    pub const TITLE: Marker = Marker::new("span", "", "h2", "");
    pub const LIMITS: &[Marker] = &[
        Marker::new("p", "", "", "time limit:"),
        Marker::new("p", "", "", "実行時間制限:"),
    ];
    pub const ENGLISH: Marker = Marker::new("", "", "lang-en", "");
    pub const JAPANESE: Marker = Marker::new("", "", "lang-ja", "");
    pub const CONTAINER: &[Marker] = &[
        Marker::new("section", "", "", ""),
        Marker::new("div", "", "part", ""),
    ];
    pub const HEADING: Marker = Marker::new("h3", "", "", "");
    pub const SAMPLE: Marker = Marker::new("pre", "", "", "");
    pub const ORPHAN: Marker = Marker::new("pre", "pre-sample*", "", "");
    pub const INPUT: &[&str] = &["Sample Input ", "入力例 "];
    pub const OUTPUT: &[&str] = &["Sample Output ", "出力例 "];
    pub const LOGIN: &[Marker] = &[
        Marker::new("form", "", "", "sign in"),
        Marker::new("form", "", "", "ログイン"),
    ];
    pub const CHALLENGE: &[Marker] = &[
        Marker::new("title", "", "", "just a moment"),
        Marker::new("", "challenge-form", "", ""),
        Marker::new("", "challenge-running", "", ""),
        Marker::new("", "cf-chl-content", "", ""),
        Marker::new("", "cf-chl-container", "", ""),
        Marker::new("script", "", "", "window._cf_chl_opt"),
    ];
    pub const UNAVAILABLE: &[Marker] = &[
        Marker::new("", "", "alert-warning", "contest has not started"),
        Marker::new("", "", "alert-warning", "task is not public"),
    ];
    pub const UNKNOWN: &[Marker] = &[Marker::new("", "", "alert-danger", "task not found")];
    pub const INTERACTIVE: Marker = Marker::new("html", "", "", "this is an interactive problem");
    pub const INTERACTIVE_JA: Marker = Marker::new("html", "", "", "インタラクティブ");
    pub const OTHER_KIND: &[Marker] = &[
        Marker::new("html", "", "", "output-only problem"),
        Marker::new("html", "", "", "heuristic problem"),
    ];
    pub const TOLERANCE: &[&str] = &["absolute error", "relative error", "絶対誤差", "相対誤差"];
    pub const MULTIPLE: &[&str] = &[
        "any valid answer",
        "multiple valid answers",
        "print any",
        "any of them will be accepted",
        "どれを出力しても",
        "いずれを出力しても",
    ];
    pub const TABLE: Marker = Marker::new("table", "", "", "");
    pub const TABLE_PARENT: Marker = Marker::new("", "", "table-responsive", "");
    pub const BODY: Marker = Marker::new("tbody", "", "", "");
    pub const ROW: Marker = Marker::new("tr", "", "", "");
    pub const CELL: Marker = Marker::new("td", "", "", "");
    pub const LINK: Marker = Marker::new("a", "", "", "");
    pub const CONTEST_TITLE: Marker = Marker::new("a", "", "contest-title", "");
    pub const TIME_UNITS: &[(&str, u64)] = &[("sec", 1000), ("ms", 1)];
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Language {
    #[default]
    English,
    Japanese,
}
fn tables(doc: &Document) -> Vec<Element<'_>> {
    markers::TABLE
        .find(doc)
        .into_iter()
        .filter(|e| e.parent().is_some_and(|p| markers::TABLE_PARENT.matches(p)))
        .collect()
}
fn limits(doc: &Document) -> Vec<Element<'_>> {
    doc.elements()
        .filter(|&e| markers::LIMITS.iter().any(|m| m.matches(e)))
        .collect()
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
        if tables(doc).len() != 1 {
            return Err(fail("unrecognized", "markers"));
        }
    } else {
        unique(markers::STATEMENT, doc)?;
        unique(markers::TITLE, doc)?;
        if limits(doc).is_empty() {
            return Err(fail("unrecognized", "markers"));
        }
    }
    Ok(())
}
// Prefix matching deliberately includes malformed numbers: they fail pairing.
fn heading(e: Element<'_>) -> Option<(bool, Option<usize>)> {
    if !markers::HEADING.matches(e) {
        return None;
    }
    let text = collapse(&e.text());
    for (input, prefixes) in [(true, markers::INPUT), (false, markers::OUTPUT)] {
        for prefix in prefixes {
            if let Some(number) = text.strip_prefix(prefix) {
                return Some((
                    input,
                    number
                        .bytes()
                        .all(|b| b.is_ascii_digit())
                        .then(|| number.parse().ok())
                        .flatten(),
                ));
            }
        }
    }
    None
}
pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
    language: Language,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    let statement = unique(markers::STATEMENT, doc)?;
    let mut warnings = Vec::new();
    let mut parsed = metadata(
        reference,
        &unique(markers::TITLE, doc)?.text_excluding(|e| markers::LINK.matches(e)),
        &limits(doc),
        markers::TIME_UNITS,
        &mut warnings,
    );
    if reference
        .contest
        .as_ref()
        .is_some_and(|c| c.starts_with("ahc"))
        || markers::OTHER_KIND.iter().any(|m| !m.find(doc).is_empty())
    {
        return Err(fail("unsupported", "kind"));
    }
    let en: Vec<_> = statement
        .descendants()
        .filter(|&e| markers::ENGLISH.matches(e))
        .collect();
    let ja: Vec<_> = statement
        .descendants()
        .filter(|&e| markers::JAPANESE.matches(e))
        .collect();
    if en.len() > 1 || ja.len() > 1 {
        return Err(fail("parser_failure", "duplicate_section"));
    }
    let (preferred, fallback) = if language == Language::English {
        (&en, &ja)
    } else {
        (&ja, &en)
    };
    let section = if let Some(&section) = preferred.first() {
        section
    } else {
        if language == Language::English || !fallback.is_empty() {
            warnings.push("language_fallback".into());
        }
        fallback.first().copied().unwrap_or(statement)
    };
    hints(
        &section.text(),
        markers::TOLERANCE,
        markers::MULTIPLE,
        &mut warnings,
    );
    // Interactive examples need not follow the batch sample pairing rules.
    if !markers::INTERACTIVE.find(doc).is_empty() || !markers::INTERACTIVE_JA.find(doc).is_empty() {
        parsed.kind = Some("interactive".into());
        warnings.push("interactive_samples_skipped".into());
        return Ok((parsed, warnings));
    }
    let headings: Vec<_> = section
        .descendants()
        .filter(|&e| heading(e).is_some())
        .collect();
    if headings.is_empty() && doc.elements().any(|e| heading(e).is_some()) {
        return Err(fail("parser_failure", "language_mismatch"));
    }
    let mut inputs = BTreeMap::new();
    let mut outputs = BTreeMap::new();
    let mut used = Vec::new();
    for h in headings {
        let (input, number) = heading(h).expect("selected heading");
        let number = number
            .filter(|&n| n > 0)
            .ok_or_else(|| fail("parser_failure", "pairing"))?;
        let mut parent = h.parent();
        let container = loop {
            let p = parent.ok_or_else(|| fail("parser_failure", "pairing"))?;
            if p.same_node(section) {
                return Err(fail("parser_failure", "pairing"));
            }
            if markers::CONTAINER.iter().any(|m| m.matches(p)) {
                break p;
            }
            parent = p.parent();
        };
        let elements: Vec<_> = container.descendants().collect();
        let blocks: Vec<_> = elements
            .iter()
            .copied()
            .filter(|&e| markers::SAMPLE.matches(e))
            .collect();
        if elements.iter().filter(|&&e| heading(e).is_some()).count() != 1 || blocks.len() != 1 {
            return Err(fail("parser_failure", "pairing"));
        }
        let block = blocks[0];
        let h_pos = elements
            .iter()
            .position(|e| e.same_node(h))
            .expect("container heading");
        let b_pos = elements
            .iter()
            .position(|e| e.same_node(block))
            .expect("container sample");
        if h_pos >= b_pos || used.iter().any(|e: &Element<'_>| e.same_node(block)) {
            return Err(fail("parser_failure", "pairing"));
        }
        used.push(block);
        let samples = if input { &mut inputs } else { &mut outputs };
        if samples.insert(number, canonical_sample(block)?).is_some() {
            return Err(fail("parser_failure", "pairing"));
        }
        if samples.len() > 64 {
            return Err(fail("parser_failure", "too_many_samples"));
        }
    }
    if section
        .descendants()
        .any(|e| markers::ORPHAN.matches(e) && !used.iter().any(|u| u.same_node(e)))
    {
        return Err(fail("parser_failure", "pairing"));
    }
    if inputs.len() != outputs.len()
        || inputs.keys().copied().ne(1..=inputs.len())
        || outputs.keys().copied().ne(1..=outputs.len())
    {
        return Err(fail("parser_failure", "pairing"));
    }
    parsed.samples = inputs
        .into_values()
        .zip(outputs.into_values())
        .map(|(i, a)| [i, a])
        .collect();
    if parsed.samples.is_empty() {
        warnings.push("no_samples".into());
    }
    Ok((parsed, warnings))
}
pub(crate) fn contest(
    doc: &Document,
    reference: &ContestRef,
) -> Result<(ParsedContest, Vec<String>), Failure> {
    let table = tables(doc)[0];
    let mut members = Vec::new();
    let mut labels = HashSet::new();
    let mut identities = HashSet::new();
    for row in table.descendants().filter(|&e| {
        markers::ROW.matches(e) && e.parent().is_some_and(|p| markers::BODY.matches(p))
    }) {
        if members.len() == 10_000 {
            return Err(fail("parser_failure", "too_many"));
        }
        let cells: Vec<_> = row
            .children()
            .filter(|&e| markers::CELL.matches(e))
            .collect();
        let first = cells
            .first()
            .ok_or_else(|| fail("parser_failure", "member"))?;
        let label = collapse(&first.text());
        crate::add::validate_label(&label).map_err(|_| fail("parser_failure", "label"))?;
        let links: Vec<_> = first
            .descendants()
            .filter(|&e| markers::LINK.matches(e))
            .collect();
        if links.len() != 1 {
            return Err(fail("parser_failure", "member"));
        }
        let problem = member(
            &reference.url,
            &links[0]
                .attr("href")
                .ok_or_else(|| fail("parser_failure", "member"))?,
        )?;
        if problem.identity.site().as_str() != "atcoder"
            || problem.contest.as_deref() != reference.identity.strip_prefix("atcoder:")
        {
            return Err(fail("parser_failure", "member"));
        }
        if !labels.insert(label.clone()) || !identities.insert(problem.identity.clone()) {
            return Err(fail("parser_failure", "duplicate"));
        }
        let title = cells
            .get(1)
            .map(|cell| collapse(&cell.text()))
            .filter(|text| !text.is_empty() && text.len() <= 1024);
        members.push(Member {
            title,
            label,
            problem,
        });
    }
    let title_nodes = markers::CONTEST_TITLE.find(doc);
    let title = (title_nodes.len() == 1)
        .then(|| collapse(&title_nodes[0].text()))
        .filter(|s| !s.is_empty() && s.len() <= 1024);
    let warnings = if title.is_none() {
        vec!["title_unparsed".into()]
    } else {
        Vec::new()
    };
    Ok((
        ParsedContest {
            identity: reference.identity.clone(),
            url: reference.url.clone(),
            title,
            members,
        },
        warnings,
    ))
}
