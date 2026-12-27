//! Best-effort public Codeforces HTML statements and contest membership.
use super::{
    Document,
    adapter::{
        ContestRef, Marker, Member, Page, ParsedContest, Problem, ProblemRef, Resolved, classify,
        collapse, fail, member, quantity, unique,
    },
    dom::Element,
    sample::codeforces_sample,
};
use crate::{
    http::Failure,
    names::{RemoteIdentity, codeforces_contest_native},
};
use reqwest::Url;
use std::collections::HashSet;

pub mod markers {
    use super::Marker;
    pub const STATEMENT: Marker = Marker::new("div", "", "problem-statement", "");
    pub const HEADER: Marker = Marker::new("div", "", "header", "");
    pub const TITLE: Marker = Marker::new("div", "", "title", "");
    pub const TIME: Marker = Marker::new("div", "", "time-limit", "");
    pub const MEMORY: Marker = Marker::new("div", "", "memory-limit", "");
    pub const INPUT_FILE: Marker = Marker::new("div", "", "input-file", "");
    pub const OUTPUT_FILE: Marker = Marker::new("div", "", "output-file", "");
    pub const PROPERTY: Marker = Marker::new("div", "", "property-title", "");
    pub const SAMPLES: Marker = Marker::new("div", "", "sample-tests", "");
    pub const SAMPLE_BLOCK: Marker = Marker::new("div", "", "sample-test", "");
    pub const INPUT: Marker = Marker::new("div", "", "input", "");
    pub const OUTPUT: Marker = Marker::new("div", "", "output", "");
    pub const PRE: Marker = Marker::new("pre", "", "", "");
    pub const EXAMPLE: &[Marker] = &[
        Marker::new("div", "", "section-title", "example"),
        Marker::new("div", "", "title", "example"),
        Marker::new("h1", "", "", "example"),
        Marker::new("h2", "", "", "example"),
        Marker::new("h3", "", "", "example"),
        Marker::new("h4", "", "", "example"),
        Marker::new("h5", "", "", "example"),
        Marker::new("h6", "", "", "example"),
    ];
    pub const INTERACTIVE: Marker = Marker::new("", "", "", "this is an interactive problem");
    pub const TAG: Marker = Marker::new("span", "", "tag-box", "");
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const PROBLEMS: Marker = Marker::new("table", "", "problems", "");
    pub const ROW: Marker = Marker::new("tr", "", "", "");
    pub const ID: Marker = Marker::new("td", "", "id", "");
    pub const LINK: Marker = Marker::new("a", "", "", "");
    pub const SIDEBAR: Marker = Marker::new("table", "", "rtable", "");
    pub const TH: Marker = Marker::new("th", "", "", "");
    pub const TIME_UNITS: &[(&str, u64)] = &[("second", 1000), ("seconds", 1000)];
    pub const MEMORY_UNITS: &[(&str, u64)] = &[("megabytes", 1 << 20), ("kilobytes", 1 << 10)];
    pub const STANDARD_INPUT: &[&str] = &["standard input", "stdin"];
    pub const STANDARD_OUTPUT: &[&str] = &["standard output", "stdout"];
    pub const INTERACTIVE_TITLE: &str = "Interactive problem";
}

pub(crate) use super::cses::valid_label;

pub(crate) fn contest_path(native: &str) -> String {
    native
        .strip_prefix("gym")
        .map_or_else(|| format!("/contest/{native}"), |g| format!("/gym/{g}"))
}

pub(crate) fn resolve(parts: &[&str]) -> Result<Resolved, Failure> {
    if parts.get(1) == Some(&"edu") {
        let decimal = |s: &str| (1..=6).contains(&s.len()) && crate::names::cses_contest_native(s);
        match parts {
            [
                "",
                "edu",
                "course",
                course,
                "lesson",
                lesson,
                step,
                "practice",
                "contest",
                cid,
                "problem",
                label,
            ] if [course, lesson, step].iter().all(|s| decimal(s))
                && (6..=7).contains(&cid.len())
                && crate::names::cses_contest_native(cid)
                && valid_label(label) =>
            {
                let identity = RemoteIdentity::parse(&format!(
                    "codeforces:edu{cid}-{}",
                    label.to_ascii_lowercase()
                ))
                .map_err(|_| fail("unsupported", "url"))?;
                return Ok(Resolved::Problem(ProblemRef {
                    identity,
                    url: format!(
                        "https://codeforces.com/edu/course/{course}/lesson/{lesson}/{step}/practice/contest/{cid}/problem/{label}"
                    ),
                    contest: None,
                }));
            }
            [
                "",
                "edu",
                "course",
                course,
                "lesson",
                lesson,
                step,
                "practice",
                "contest",
                cid,
            ] if [course, lesson, step].iter().all(|s| decimal(s))
                && (6..=7).contains(&cid.len())
                && crate::names::cses_contest_native(cid) =>
            {
                return Err(fail("unsupported", "contest_no_parser"));
            }
            _ => return Err(fail("unsupported", "url")),
        }
    }
    let (native, label) = match parts {
        ["", "contest", c] => ((*c).to_owned(), None),
        ["", "gym", g] => (format!("gym{g}"), None),
        ["", "contest", c, "problem", label] | ["", "problemset", "problem", c, label] => {
            ((*c).to_owned(), Some(*label))
        }
        ["", "gym", g, "problem", label] => (format!("gym{g}"), Some(*label)),
        _ => return Err(fail("unsupported", "url")),
    };
    // The contest URL forms accept decimal ids only, not a gym-prefixed id.
    if !codeforces_contest_native(&native) || (parts[1] != "gym" && native.starts_with("gym")) {
        return Err(fail("unsupported", "url"));
    }
    let path = contest_path(&native);
    if let Some(label) = label {
        if !valid_label(label) {
            return Err(fail("unsupported", "url"));
        }
        let identity = RemoteIdentity::parse(&format!(
            "codeforces:{native}-{}",
            label.to_ascii_lowercase()
        ))
        .map_err(|_| fail("unsupported", "url"))?;
        Ok(Resolved::Problem(ProblemRef {
            identity,
            url: format!("https://codeforces.com{path}/problem/{label}"),
            contest: Some(native),
        }))
    } else {
        Ok(Resolved::Contest(ContestRef {
            identity: format!("codeforces:{native}"),
            url: format!("https://codeforces.com{path}"),
        }))
    }
}

/// Special targets are classified before the shared identity-preserving check.
pub(crate) fn redirect(page: &Page<'_>, target: &Url) -> Result<(), Failure> {
    if target.host_str() != Some("codeforces.com") {
        return Err(fail("unrecognized", "redirect"));
    }
    if target.path().starts_with("/enter") {
        return Err(fail("auth_required", ""));
    }
    let path = target.path().strip_suffix('/').unwrap_or(target.path());
    if target.path() == "/" {
        return Err(fail("not_found", ""));
    }
    if let Page::Problem(p) = page
        && let Some(native) = p.contest.as_deref().filter(|c| c.starts_with("gym"))
        && path == format!("{}/attachments", contest_path(native))
    {
        return Err(fail("unsupported", "statement_attachment"));
    }
    Ok(())
}

fn child(parent: Element<'_>, marker: Marker) -> Result<Element<'_>, Failure> {
    let found: Vec<_> = parent.children().filter(|&e| marker.matches(e)).collect();
    if found.len() != 1 {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(found[0])
}

fn property(element: Element<'_>) -> Result<String, Failure> {
    let title = child(element, markers::PROPERTY)?;
    if !element
        .children()
        .next()
        .is_some_and(|e| e.same_node(title))
    {
        return Err(fail("unrecognized", "markers"));
    }
    title
        .next_text_sibling()
        .map(|s| collapse(&s))
        .ok_or_else(|| fail("unrecognized", "markers"))
}

pub(crate) fn recognize(doc: &Document, contest: bool) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    if contest {
        unique(markers::PROBLEMS, doc)?;
    } else {
        let statement = unique(markers::STATEMENT, doc)?;
        let header = unique(markers::HEADER, doc)?;
        if !header.parent().is_some_and(|e| e.same_node(statement)) {
            return Err(fail("unrecognized", "markers"));
        }
        child(header, markers::TITLE)?;
        for marker in [
            markers::TIME,
            markers::MEMORY,
            markers::INPUT_FILE,
            markers::OUTPUT_FILE,
        ] {
            let element = unique(marker, doc)?;
            if !element.parent().is_some_and(|e| e.same_node(header)) {
                return Err(fail("unrecognized", "markers"));
            }
            property(element)?;
        }
    }
    Ok(())
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc, false)?;
    let statement = unique(markers::STATEMENT, doc)?;
    let header = child(statement, markers::HEADER)?;
    // The value decides; old problems spell standard I/O `stdin`/`stdout`.
    let side = |marker: Marker, standard: &[&str]| -> Result<Option<String>, Failure> {
        let value = property(child(header, marker)?)?;
        Ok((!standard.contains(&value.as_str())).then_some(value))
    };
    let input = side(markers::INPUT_FILE, markers::STANDARD_INPUT)?;
    let output = side(markers::OUTPUT_FILE, markers::STANDARD_OUTPUT)?;
    let io = crate::config::file_io::description(input.as_deref(), output.as_deref())
        .map_err(|_| fail("unsupported", "file_io"))?;
    let mut warnings = Vec::new();
    let title = collapse(&child(header, markers::TITLE)?.text());
    let label = reference
        .identity
        .native()
        .rsplit_once('-')
        .expect("Codeforces problem")
        .1
        .to_ascii_uppercase();
    let prefix = format!("{label}. ");
    let title = title.strip_prefix(&prefix).unwrap_or(&title).to_owned();
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let limit = |marker: Marker, units: &[(&str, u64)]| -> Result<Option<i64>, Failure> {
        let value = property(child(header, marker)?)?;
        let words: Vec<_> = value.split_ascii_whitespace().collect();
        if words.len() != 2 || !units.iter().any(|(unit, _)| *unit == words[1]) {
            return Ok(None);
        }
        Ok(quantity(&value, units))
    };
    let time_ms = limit(markers::TIME, markers::TIME_UNITS)?;
    let memory_bytes = limit(markers::MEMORY, markers::MEMORY_UNITS)?;
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let interactive = markers::INTERACTIVE.matches(statement)
        || markers::TAG
            .find(doc)
            .iter()
            .any(|e| e.attr("title").as_deref() == Some(markers::INTERACTIVE_TITLE));
    let mut parsed = Box::new(Problem {
        io: Some(io),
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
    let containers = markers::SAMPLES.find(doc);
    if containers.is_empty() {
        if doc.elements().any(sample_heading) {
            return Err(fail("parser_failure", "pairing"));
        }
        warnings.push("no_samples".into());
        return Ok((parsed, warnings));
    }
    let mut pending = None;
    for container in containers {
        let blocks: Vec<_> = container
            .descendants()
            .filter(|&e| markers::SAMPLE_BLOCK.matches(e))
            .collect();
        if blocks.is_empty()
            || !container.descendants().any(sample_heading)
            || container.descendants().any(|e| {
                (markers::INPUT.matches(e) || markers::OUTPUT.matches(e))
                    && !e.parent().is_some_and(|p| markers::SAMPLE_BLOCK.matches(p))
            })
        {
            return Err(fail("parser_failure", "pairing"));
        }
        for block in blocks {
            let mut has_samples = false;
            for e in block
                .children()
                .filter(|&e| markers::INPUT.matches(e) || markers::OUTPUT.matches(e))
            {
                has_samples = true;
                let pres: Vec<_> = e
                    .descendants()
                    .filter(|&p| markers::PRE.matches(p))
                    .collect();
                if pres.len() != 1 || child(e, markers::TITLE).is_err() {
                    return Err(fail("parser_failure", "pairing"));
                }
                let bytes = codeforces_sample(pres[0])?;
                if markers::INPUT.matches(e) {
                    if pending.replace(bytes).is_some() {
                        return Err(fail("parser_failure", "pairing"));
                    }
                } else {
                    let input = pending
                        .take()
                        .ok_or_else(|| fail("parser_failure", "pairing"))?;
                    parsed.samples.push([input, bytes]);
                    if parsed.samples.len() > 64 {
                        return Err(fail("parser_failure", "pairing"));
                    }
                }
            }
            if !has_samples {
                return Err(fail("parser_failure", "pairing"));
            }
        }
    }
    if pending.is_some() || parsed.samples.is_empty() {
        return Err(fail("parser_failure", "pairing"));
    }
    Ok((parsed, warnings))
}

fn sample_heading(element: Element<'_>) -> bool {
    markers::EXAMPLE.iter().any(|m| m.matches(element))
        && matches!(
            collapse(&element.text()).to_lowercase().as_str(),
            "example" | "examples"
        )
}

pub(crate) fn contest(
    doc: &Document,
    reference: &ContestRef,
) -> Result<(ParsedContest, Vec<String>), Failure> {
    recognize(doc, true)?;
    let list = unique(markers::PROBLEMS, doc)?;
    let path = contest_path(
        reference
            .identity
            .strip_prefix("codeforces:")
            .expect("Codeforces contest"),
    );
    let mut members = Vec::new();
    let mut labels = HashSet::new();
    for row in list.descendants().filter(|&e| markers::ROW.matches(e)) {
        let ids: Vec<_> = row.children().filter(|&e| markers::ID.matches(e)).collect();
        if ids.is_empty() {
            continue;
        }
        if members.len() == 10_000 {
            return Err(fail("parser_failure", "too_many"));
        }
        if ids.len() != 1 {
            return Err(fail("parser_failure", "label"));
        }
        let label = collapse(&ids[0].text());
        if !valid_label(&label) {
            return Err(fail("parser_failure", "label"));
        }
        let links: Vec<_> = ids[0]
            .descendants()
            .filter(|&e| markers::LINK.matches(e))
            .collect();
        let expected_href = format!("{path}/problem/{label}");
        if links.len() != 1 || links[0].attr("href").as_deref() != Some(expected_href.as_str()) {
            return Err(fail("parser_failure", "member"));
        }
        let problem = member(
            &reference.url,
            &links[0].attr("href").expect("validated href"),
        )?;
        if !labels.insert(label.clone()) {
            return Err(fail("parser_failure", "duplicate"));
        }
        let title = row
            .descendants()
            .filter(|e| markers::LINK.matches(*e))
            .filter(|e| e.attr("href").as_deref() == Some(expected_href.as_str()))
            .map(|e| collapse(&e.text()))
            .find(|text| text != &label && !text.is_empty() && text.len() <= 1024);
        members.push(Member {
            title,
            label,
            problem,
        });
    }
    let titles: Vec<_> = markers::SIDEBAR
        .find(doc)
        .into_iter()
        .flat_map(|e| e.descendants())
        .filter(|&e| markers::TH.matches(e))
        .flat_map(|e| e.descendants())
        .filter(|&e| markers::LINK.matches(e) && e.attr("href").as_deref() == Some(path.as_str()))
        .map(|e| collapse(&e.text()))
        .collect();
    let title = if titles.len() == 1 && !titles[0].is_empty() && titles[0].len() <= 1024 {
        Some(titles[0].clone())
    } else {
        None
    };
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    #[test]
    fn urls_preserve_alias_identity_and_validate_native_boundaries() {
        for (input, identity, canonical) in [
            (
                "http://codeforces.com/problemset/problem/1950/A/?x=1#sample",
                "codeforces:1950-a",
                "https://codeforces.com/contest/1950/problem/A",
            ),
            (
                "https://codeforces.com/contest/1791/problem/G1",
                "codeforces:1791-g1",
                "https://codeforces.com/contest/1791/problem/G1",
            ),
            (
                "https://codeforces.com/gym/100001/problem/A",
                "codeforces:gym100001-a",
                "https://codeforces.com/gym/100001/problem/A",
            ),
            (
                "https://codeforces.com/contest/999999/problem/ZZ99",
                "codeforces:999999-zz99",
                "https://codeforces.com/contest/999999/problem/ZZ99",
            ),
            (
                "https://codeforces.com/gym/9999999/problem/Z9",
                "codeforces:gym9999999-z9",
                "https://codeforces.com/gym/9999999/problem/Z9",
            ),
        ] {
            let Resolved::Problem(problem) = super::super::resolve(input).unwrap() else {
                panic!("expected problem");
            };
            assert_eq!(problem.identity.to_string(), identity);
            assert_eq!(problem.url, canonical);
        }
        for path in [
            "/contest/0",
            "/contest/1000000",
            "/gym/1",
            "/gym/10000000",
            "/contest/1950/problem/a",
            "/contest/gym100001/problem/A",
            "/problemset/problem/gym100001/A",
            "/contest/1950/problems",
        ] {
            assert_eq!(
                super::super::resolve(&format!("https://codeforces.com{path}"))
                    .unwrap_err()
                    .class,
                "unsupported"
            );
        }
    }

    #[test]
    fn contest_parser_accepts_ten_thousand_then_refuses_another_row() {
        let Resolved::Contest(reference) =
            super::super::resolve("https://codeforces.com/contest/1950").unwrap()
        else {
            panic!("expected contest");
        };
        let mut html = String::from("<table class='problems'>");
        for index in 0..10_001 {
            if index == 10_000 {
                let complete = format!("{html}</table>");
                let doc = Document::parse(complete.as_bytes(), None).unwrap();
                let (parsed, _) = contest(&doc, &reference).unwrap();
                assert_eq!(parsed.members.len(), 10_000);
            }
            // Three base-36 digits keep every synthetic label in the URL grammar.
            let digit = |value: usize| char::from(b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"[value]);
            let label = format!(
                "A{}{}{}",
                digit(index / 1296),
                digit(index / 36 % 36),
                digit(index % 36)
            );
            write!(
                html,
                "<tr><td class='id'><a href='/contest/1950/problem/{label}'>{label}</a></td></tr>"
            )
            .unwrap();
        }
        html.push_str("</table>");
        let doc = Document::parse(html.as_bytes(), None).unwrap();
        let error = contest(&doc, &reference).unwrap_err();
        assert_eq!((error.class, error.reason), ("parser_failure", "too_many"));
    }

    #[test]
    fn modern_sample_lines_share_canonical_normalization_and_cap() {
        let doc = Document::parse(
            b"<pre><div data-content='ignored'>1&nbsp;2</div><div>3<br>4</div><div></div></pre>",
            None,
        )
        .unwrap();
        let pre = doc.elements().find(|e| e.is_tag("pre")).unwrap();
        assert_eq!(codeforces_sample(pre).unwrap(), b"1 2\n3\n4\n\n");
        // The added div LF counts towards the shared decoded sample cap.
        let text = "x".repeat(crate::http::body::DECODED_CAP);
        let doc =
            Document::parse(format!("<pre><div>{text}</div></pre>").as_bytes(), None).unwrap();
        let pre = doc.elements().find(|e| e.is_tag("pre")).unwrap();
        assert_eq!(
            codeforces_sample(pre).unwrap_err(),
            super::super::ParseFailure::SampleTooLarge
        );
    }
}
