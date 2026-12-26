//! USACO contest statements; the cpid query parameter is the problem identity.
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
    pub const PANEL: Marker = Marker::new("div", "", "panel", "");
    pub const TITLE: Marker = Marker::new("h2", "", "", "");
    pub const STATEMENT: Marker = Marker::new("div", "", "problem-text", "");
    pub const CONTENT: Marker = Marker::new("div", "", "content", "");
    pub const NAVBAR: Marker = Marker::new("div", "", "navbar", "");
    pub const INPUT_SPEC: Marker = Marker::new("div", "", "prob-in-spec", "");
    pub const OUTPUT_SPEC: Marker = Marker::new("div", "", "prob-out-spec", "");
    pub const HEADING: Marker = Marker::new("h4", "", "", "");
    pub const INPUT: Marker = Marker::new("pre", "", "in", "");
    pub const OUTPUT: Marker = Marker::new("pre", "", "out", "");
    pub const SAMPLE_INPUT: &str = "SAMPLE INPUT:";
    pub const SAMPLE_OUTPUT: &str = "SAMPLE OUTPUT:";
    pub const TIME: &str = r"(?i)\btime limit (?:for this problem )?is ([0-9]+(?:\.[0-9]+)?)s\b";
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    if url.path() != "/index.php"
        || url
            .query()
            .is_none_or(|query| query.split('&').count() != 2)
    {
        return Err(fail("unsupported", "url"));
    }
    let mut page = None;
    let mut cpid = None;
    for (name, value) in url.query_pairs() {
        let slot = match name.as_ref() {
            "page" => &mut page,
            "cpid" => &mut cpid,
            _ => return Err(fail("unsupported", "url")),
        };
        if slot.replace(value.into_owned()).is_some() {
            return Err(fail("unsupported", "url"));
        }
    }
    if page.as_deref() != Some("viewproblem2") {
        return Err(fail("unsupported", "url"));
    }
    let number = cpid.ok_or_else(|| fail("unsupported", "url"))?;
    let identity = RemoteIdentity::parse(&format!("usaco:{number}"))
        .map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("https://usaco.org/index.php?page=viewproblem2&cpid={number}"),
        contest: None,
    }))
}

fn unknown(doc: &Document) -> bool {
    let content = markers::CONTENT.find(doc);
    if content.len() != 1 {
        return false;
    }
    let children: Vec<_> = content[0].children().collect();
    if children.len() < 2
        || !children[0].is_tag("a")
        || !markers::NAVBAR.matches(children[1])
        || children[2..]
            .iter()
            .any(|e| !e.is_tag("br") && !e.is_tag("script"))
        || children[2..].iter().filter(|e| e.is_tag("script")).count() > 1
    {
        return false;
    }
    let logo: Vec<_> = children[0].children().collect();
    logo.len() == 1
        && logo[0].is_tag("img")
        && children[0].attr("href").is_some()
        && collapse(&content[0].text_excluding(|e| e.is_tag("script")))
            == collapse(&children[1].text_excluding(|e| e.is_tag("script")))
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    if markers::PANEL.find(doc).is_empty()
        && markers::STATEMENT.find(doc).is_empty()
        && unknown(doc)
    {
        return Err(fail("not_found", ""));
    }
    let panel = unique(markers::PANEL, doc)?;
    let statement = unique(markers::STATEMENT, doc)?;
    if panel
        .descendants()
        .filter(|&e| markers::TITLE.matches(e))
        .count()
        != 2
        || !doc
            .elements()
            .take_while(|e| !e.same_node(statement))
            .any(|e| e.same_node(panel))
    {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(())
}

fn file_io(statement: Element<'_>) -> Result<crate::report::FileIo, Failure> {
    let mut input = None;
    let mut output = None;
    for spec in statement
        .descendants()
        .filter(|&e| markers::INPUT_SPEC.matches(e) || markers::OUTPUT_SPEC.matches(e))
    {
        for heading in spec.descendants().filter(|&e| markers::HEADING.matches(e)) {
            let text = collapse(&heading.text());
            let lower = text.to_ascii_lowercase();
            let (prefix, slot) = if markers::INPUT_SPEC.matches(spec) {
                ("input format (file ", &mut input)
            } else {
                ("output format (file ", &mut output)
            };
            if lower.starts_with(prefix) {
                let name = text[prefix.len()..]
                    .strip_suffix("):")
                    .ok_or_else(|| fail("unsupported", "file_io"))?;
                if slot.replace(name.to_owned()).is_some() {
                    return Err(fail("unsupported", "file_io"));
                }
            }
        }
    }
    crate::config::file_io::description(input.as_deref(), output.as_deref())
        .map_err(|_| fail("unsupported", "file_io"))
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let statement = unique(markers::STATEMENT, doc)?;
    let io = file_io(statement)?;
    let mut warnings = Vec::new();
    let title = unique(markers::PANEL, doc)?
        .descendants()
        .filter(|&e| markers::TITLE.matches(e))
        .nth(1)
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    let title = collapse(&title.text());
    let title = title
        .strip_prefix("Problem ")
        .and_then(|s| s.split_once(". "))
        .filter(|(number, _)| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        .map_or(title.as_str(), |(_, rest)| rest)
        .to_owned();
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let text = collapse(&statement.text());
    let pattern = regex::Regex::new(markers::TIME).expect("constant time-limit pattern");
    let mut sentences = pattern.captures_iter(&text);
    let time_ms = if let Some(sentence) = sentences.next() {
        let value = quantity(&format!("{} s", &sentence[1]), &[("s", 1000)]);
        if sentences.next().is_some() || value.is_none() {
            warnings.push("limits_unparsed{time_ms}".into());
            None
        } else {
            value
        }
    } else {
        None
    };
    hints(&text, markers::TOLERANCE, markers::MULTIPLE, &mut warnings);
    let mut parsed = Box::new(Problem {
        io: Some(io),
        identity: reference.identity.to_string(),
        url: reference.url.clone(),
        title,
        kind: Some("batch".into()),
        time_ms,
        memory_bytes: None,
        samples: Vec::new(),
        checker: None,
        attachment: None,
        fetched_at: String::new(),
    });
    let mut pending = None;
    let mut used = Vec::new();
    for heading in statement
        .descendants()
        .filter(|&e| markers::HEADING.matches(e))
    {
        let input = match collapse(&heading.text()).as_str() {
            markers::SAMPLE_INPUT => true,
            markers::SAMPLE_OUTPUT => false,
            _ => continue,
        };
        let marker = if input {
            markers::INPUT
        } else {
            markers::OUTPUT
        };
        let pre = heading
            .next_element_sibling()
            .filter(|&e| marker.matches(e))
            .ok_or_else(|| fail("parser_failure", "pairing"))?;
        if used.iter().any(|e: &Element<'_>| e.same_node(pre)) {
            return Err(fail("parser_failure", "pairing"));
        }
        used.push(pre);
        if input {
            if pending.replace(canonical_sample(pre)?).is_some() {
                return Err(fail("parser_failure", "pairing"));
            }
        } else {
            let input = pending
                .take()
                .ok_or_else(|| fail("parser_failure", "pairing"))?;
            if parsed.samples.len() >= 64 {
                return Err(fail("parser_failure", "pairing"));
            }
            parsed.samples.push([input, canonical_sample(pre)?]);
        }
    }
    if pending.is_some()
        || statement
            .descendants()
            .filter(|&e| markers::INPUT.matches(e) || markers::OUTPUT.matches(e))
            .any(|e| !used.iter().any(|p| p.same_node(e)))
    {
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
            super::super::resolve("https://usaco.org/index.php?page=viewproblem2&cpid=1444")
                .unwrap()
        else {
            panic!("expected problem");
        };
        reference
    }

    #[test]
    fn query_identity_is_strict_and_canonical() {
        for input in [
            "http://usaco.org/index.php?cpid=1444&page=viewproblem2#samples",
            "https://usaco.org/index.php?page=viewproblem2&cpid=1444",
        ] {
            let Resolved::Problem(got) = super::super::resolve(input).unwrap() else {
                panic!("expected problem");
            };
            assert_eq!(got, reference());
            assert_eq!(got.identity.directory().as_str(), "usaco-1444");
        }
        for input in [
            "https://usaco.org/index.php?page=viewproblem&cpid=1444",
            "https://usaco.org/index.php?page=viewproblem2&cpid=1444&extra=1",
            "https://usaco.org/index.php?page=viewproblem2&cpid=1444&cpid=1444",
            "https://usaco.org/index.php?page=viewproblem2&cpid=01444",
            "https://usaco.org/index.php?page=viewproblem2&cpid=1000000",
            "https://usaco.org/index.php?page=results",
        ] {
            assert_eq!(
                super::super::resolve(input).unwrap_err().class,
                "unsupported"
            );
        }
    }

    #[test]
    fn modern_page_has_two_distinct_samples_and_unpublished_limits() {
        let doc = Document::parse(
            include_bytes!("../../tests/fixtures/sites/usaco/ordinary/body-0.html"),
            None,
        )
        .unwrap();
        let (problem, warnings) = parse(&doc, &reference()).unwrap();
        assert_eq!(problem.title.as_deref(), Some("Round Paths"));
        assert_eq!(problem.kind.as_deref(), Some("batch"));
        assert_eq!(problem.time_ms, None);
        assert_eq!(problem.memory_bytes, None);
        assert!(problem.checker.is_none());
        assert_eq!(
            problem.samples,
            vec![
                [b"17 4\n".to_vec(), b"21\n".to_vec()],
                [b"9 8\n".to_vec(), b"17\n".to_vec()],
            ]
        );
        assert!(warnings.is_empty());
    }

    #[test]
    fn canonical_samples_follow_html_rules() {
        let doc = Document::parse(
            include_bytes!("../../tests/fixtures/sites/usaco/canonical-bytes/body-0.html"),
            None,
        )
        .unwrap();
        let (problem, warnings) = parse(&doc, &reference()).unwrap();
        assert_eq!(
            problem.samples,
            vec![
                [b" 5\n6\n7 <&\ntail\n".to_vec(), b"answer\n\n".to_vec()],
                ["λ\n雪\n".as_bytes().to_vec(), b"\n".to_vec()],
            ]
        );
        assert!(warnings.is_empty());
    }
}
