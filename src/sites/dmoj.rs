//! Public dmoj.ca statements following DMOJ's open-source problem templates.
//! The fork profile is shared by laptrinhonline.club and mcpt.ca.
use super::{
    Document,
    adapter::{
        Marker, Problem, ProblemRef, Resolved, classify, collapse, fail, hints, quantity, unique,
    },
    canonical_sample,
    dom::Element,
};
use crate::{http::Failure, names::RemoteIdentity};
use icu_normalizer::DecomposingNormalizer;
use reqwest::Url;

/// The DMOJ deployments this parser serves. Every difference lives here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Instance {
    DmojCa,
    Fork,
}
impl Instance {
    pub(crate) fn of(site: &str) -> Self {
        if matches!(site, "laptrinhonline" | "mcpt") {
            Self::Fork
        } else {
            Self::DmojCa
        }
    }
}

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("div", "", "problem-title", "");
    pub const H2: Marker = Marker::new("h2", "", "", "");
    pub const STATEMENT: Marker = Marker::new("div", "", "content-description", "");
    pub const CONTENT_LEFT: Marker = Marker::new("div", "content-left", "", "");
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
    /// laptrinhonline.club example markers, input labels and output labels.
    /// Compared after Unicode lower-casing and normalization.
    pub const EXAMPLES: &[&str] = &["ví dụ", "example", "examples", "sample", "samples"];
    pub const INPUT_LABELS: &[&str] = &["input", "đầu vào", "dữ liệu vào"];
    pub const OUTPUT_LABELS: &[&str] = &["output", "đầu ra", "dữ liệu ra"];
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

/// Fork comments reuse `content-description`, so the statement
/// is the one such `div` that is a direct child of `div#content-left`.
fn statement(doc: &Document, instance: Instance) -> Result<Element<'_>, Failure> {
    if instance == Instance::DmojCa {
        return unique(markers::STATEMENT, doc);
    }
    let mut found = doc.elements().filter(|&e| {
        markers::STATEMENT.matches(e)
            && e.parent().is_some_and(|p| markers::CONTENT_LEFT.matches(p))
    });
    let element = found
        .next()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if found.next().is_some() {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(element)
}

/// Only `/problem/<code>` resolves; contests have no labels and no parser.
pub(crate) fn resolve_fork(url: &Url, site: &str, host: &str) -> Result<Resolved, Failure> {
    let path = url.path().strip_suffix('/').unwrap_or(url.path());
    let parts: Vec<_> = path.split('/').collect();
    match parts.as_slice() {
        ["", "problem", code] => {
            let identity = RemoteIdentity::parse(&format!("{site}:{code}"))
                .map_err(|_| fail("unsupported", "url"))?;
            Ok(Resolved::Problem(ProblemRef {
                identity,
                url: format!("https://{host}/problem/{code}"),
                contest: None,
            }))
        }
        ["", "contest", key, ..] if !key.is_empty() => {
            Err(fail("unsupported", "contest_no_parser"))
        }
        _ => Err(fail("unsupported", "url")),
    }
}

pub(crate) fn recognize(doc: &Document, instance: Instance) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    one_descendant(unique(markers::TITLE, doc)?, markers::H2)?;
    statement(doc, instance)?;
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

/// The dmoj.ca rule: numbered or plain `Sample Input` / `Sample Output` headings.
fn heading_samples(statement: Element<'_>) -> Result<Vec<[Vec<u8>; 2]>, Failure> {
    let pairing = || fail("parser_failure", "pairing");
    let mut samples: Vec<[Vec<u8>; 2]> = Vec::new();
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
            || samples.len() >= 64
        {
            return Err(pairing());
        }
        numbered = Some(number.is_some());
        if let Some(number) = number {
            if number.parse::<usize>().ok() != Some(samples.len() + 1) {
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
            samples.push([pending.take().ok_or_else(pairing)?, bytes]);
        }
    }
    if pending.is_some() {
        return Err(pairing());
    }
    Ok(samples)
}

/// Unicode lower-case, then NFD; canonically equivalent spellings compare equal.
fn fold(text: &str) -> String {
    DecomposingNormalizer::new_nfd()
        .normalize(&text.to_lowercase())
        .into_owned()
}

fn listed(folded: &str, words: &[&str]) -> bool {
    words.iter().any(|word| fold(word) == folded)
}

/// An example marker word, optionally followed by a space and digits.
fn example_marker(folded: &str) -> bool {
    markers::EXAMPLES.iter().any(|word| {
        let word = fold(word);
        folded == word
            || folded
                .strip_prefix(word.as_str())
                .and_then(|rest| rest.strip_prefix(' '))
                .is_some_and(|number| {
                    !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
                })
    })
}

/// A marker or label element: `h1`-`h6`, or a `p` whose only content is one
/// `strong`, `em` or `b`.
fn label_element(element: Element<'_>) -> bool {
    if markers::HEADINGS.iter().any(|m| m.matches(element)) {
        return true;
    }
    if !element.is_tag("p") {
        return false;
    }
    let mut children = element.children();
    let Some(only) = children.next() else {
        return false;
    };
    children.next().is_none()
        && (only.is_tag("strong") || only.is_tag("em") || only.is_tag("b"))
        && collapse(&element.text()) == collapse(&only.text())
}

fn label_text(element: Element<'_>) -> String {
    let text = collapse(&element.text());
    fold(text.strip_suffix(':').unwrap_or(&text))
}

/// The laptrinhonline.club rule: free-text labels after an example marker.
/// The flag reports labels that cannot be paired; no pair is then guessed.
fn free_samples(statement: Element<'_>) -> Result<(super::zip::SamplePairs, bool), Failure> {
    let mut samples: Vec<[Vec<u8>; 2]> = Vec::new();
    let mut seen_marker = false;
    let mut pending: Option<Vec<u8>> = None;
    for element in statement.descendants().filter(|&e| label_element(e)) {
        let text = label_text(element);
        if example_marker(&text) {
            seen_marker = true;
            continue;
        }
        if !seen_marker {
            continue;
        }
        let input = if listed(&text, markers::INPUT_LABELS) {
            true
        } else if listed(&text, markers::OUTPUT_LABELS) {
            false
        } else {
            continue;
        };
        let Some(pre) = element
            .next_element_sibling()
            .filter(|&e| markers::PRE.matches(e))
        else {
            return Ok((Vec::new(), true));
        };
        if input == pending.is_some() {
            return Ok((Vec::new(), true));
        }
        let bytes = canonical_sample(pre)?;
        if input {
            pending = Some(bytes);
        } else if let Some(first) = pending.take() {
            if samples.len() >= 64 {
                return Err(fail("parser_failure", "too_many_samples"));
            }
            samples.push([first, bytes]);
        }
    }
    if pending.is_some() {
        return Ok((Vec::new(), true));
    }
    Ok((samples, false))
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
    instance: Instance,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc, instance)?;
    let statement = statement(doc, instance)?;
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
    let dmoj_headings = statement.descendants().any(|e| {
        markers::HEADINGS.iter().any(|m| m.matches(e))
            && heading(&collapse(&e.text()).to_lowercase()).is_some()
    });
    let unparsed = if instance == Instance::DmojCa || dmoj_headings {
        parsed.samples = heading_samples(statement)?;
        false
    } else {
        let (samples, bad) = free_samples(statement)?;
        parsed.samples = samples;
        bad
    };
    if parsed.samples.is_empty() {
        warnings.push("no_samples".into());
    }
    if unparsed {
        warnings.push("samples_unparsed".into());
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

    #[test]
    fn laptrinhonline_labels_fold_case_and_canonical_equivalence() {
        // "Ví dụ" spelled with combining marks equals the precomposed spelling.
        assert_eq!(fold("V\u{69}\u{301} d\u{75}\u{323}"), fold("Ví dụ"));
        assert_eq!(fold("ĐẦU VÀO"), fold("đầu vào"));
        assert!(example_marker(&fold("Ví dụ")));
        assert!(example_marker(&fold("VÍ DỤ 12")));
        assert!(example_marker(&fold("Examples")));
        assert!(example_marker(&fold("sample 3")));
        for text in [
            "ví dụ ",
            "ví dụ x",
            "ví dụ 1a",
            "ví dụ  1",
            "examples 1.5",
            "input",
            "",
        ] {
            assert!(!example_marker(&fold(text)), "{text}");
        }
        assert!(listed(&fold("Dữ liệu vào"), markers::INPUT_LABELS));
        assert!(listed(&fold("OUTPUT"), markers::OUTPUT_LABELS));
        assert!(!listed(&fold("outputs"), markers::OUTPUT_LABELS));
    }

    fn resolve_laptrinhonline(url: &Url) -> Result<Resolved, Failure> {
        resolve_fork(url, "laptrinhonline", "laptrinhonline.club")
    }

    #[test]
    fn laptrinhonline_resolution_accepts_only_problem_paths() {
        let url = |s: &str| Url::parse(s).unwrap();
        let Ok(Resolved::Problem(p)) =
            resolve_laptrinhonline(&url("http://www.laptrinhonline.club/problem/12ab/?x=1#y"))
        else {
            panic!("problem");
        };
        assert_eq!(p.identity.to_string(), "laptrinhonline:12ab");
        assert_eq!(p.url, "https://laptrinhonline.club/problem/12ab");
        for input in [
            "https://laptrinhonline.club/contest/k",
            "https://laptrinhonline.club/contest/k/ranking/",
        ] {
            let failure = resolve_laptrinhonline(&url(input)).unwrap_err();
            assert_eq!(
                (failure.class, failure.reason),
                ("unsupported", "contest_no_parser")
            );
        }
        for input in [
            "https://laptrinhonline.club/problem/Sum1",
            "https://laptrinhonline.club/problem/a-b",
            "https://laptrinhonline.club/problem/abcdefghijklmnopqrstu",
            "https://laptrinhonline.club/problem/a1/submit",
            "https://laptrinhonline.club/problem/a1/pdf",
            "https://laptrinhonline.club/problems",
            "https://laptrinhonline.club/contest",
            "https://laptrinhonline.club/",
        ] {
            let failure = resolve_laptrinhonline(&url(input)).unwrap_err();
            assert_eq!(
                (failure.class, failure.reason),
                ("unsupported", "url"),
                "{input}"
            );
        }
    }
}
