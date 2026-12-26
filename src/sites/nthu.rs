//! NTHUOJ's UTF-8, single-page Django problem statements.
use super::{
    Document,
    adapter::{Marker, Problem, ProblemRef, Resolved, classify, collapse, fail, hints, quantity},
    api, canonical_sample,
    dom::Element,
};
use crate::{http::Failure, names::RemoteIdentity};
use reqwest::Url;

pub mod markers {
    use super::Marker;
    pub const HEADING: Marker = Marker::new("h3", "", "", "");
    pub const LOGIN_PATH: &str = "/users/login/";
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    if url
        .path()
        .strip_prefix("/contest/")
        .is_some_and(|tail| !tail.is_empty() && !tail.starts_with('/'))
    {
        return Err(fail("unsupported", "contest_no_parser"));
    }
    let path = url.path().strip_suffix('/').unwrap_or(url.path());
    let number = path
        .strip_prefix("/problem/")
        .ok_or_else(|| fail("unsupported", "url"))?;
    let identity =
        RemoteIdentity::parse(&format!("nthu:{number}")).map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("https://acm.cs.nthu.edu.tw/problem/{number}/"),
        contest: None,
    }))
}

fn unique_id<'a>(doc: &'a Document, id: &str, tag: Option<&str>) -> Result<Element<'a>, Failure> {
    let mut found = doc
        .elements()
        .filter(|e| e.attr("id").as_deref() == Some(id));
    let element = found
        .next()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if found.next().is_some() || tag.is_some_and(|tag| !element.is_tag(tag)) {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(element)
}

fn heading(doc: &Document, native: &str) -> Result<String, Failure> {
    let mut found = doc.elements().filter(|e| {
        e.is_tag("h2")
            && e.parent()
                .is_some_and(|p| p.is_tag("div") && p.has_class("pname"))
    });
    let element = found
        .next()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if found.next().is_some() {
        return Err(fail("unrecognized", "markers"));
    }
    let text = collapse(&element.text());
    let (number, title) = text
        .split_once(" -")
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if number != native || (!title.is_empty() && !title.starts_with(' ')) {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(title.trim().to_owned())
}

pub(crate) fn recognize(doc: &Document, native: &str) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    heading(doc, native)?;
    unique_id(doc, &format!("limit_{native}"), None)?;
    Ok(())
}

fn maximum(modal: Element<'_>, column: usize) -> Option<i64> {
    let mut maximum = None;
    for row in modal.descendants().filter(|e| e.is_tag("tr")) {
        // Real rows label the case in a th cell: `<th>Case 1</th><td>1 sec</td><td>32 MB</td>`.
        let cells: Vec<_> = row
            .children()
            .filter(|e| e.is_tag("td") || e.is_tag("th"))
            .collect();
        // The real header row is `<td></td><th>Time</th><th>Memory</th>`:
        // a row whose value cells are th is a header row.
        if cells.iter().skip(1).all(|e| e.is_tag("th")) {
            continue;
        }
        if cells.len() != 3 {
            return None;
        }
        let case = collapse(&cells[0].text());
        let serial = case.strip_prefix("Case ")?;
        if serial.is_empty() || !serial.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let text = collapse(&cells[column].text());
        let (number, unit) = text.split_once(' ')?;
        let value = if column == 1 {
            if unit != "sec" || number.ends_with('.') {
                return None;
            }
            quantity(&text, &[("sec", 1000)])?
        } else {
            if unit != "MB" || number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            quantity(&text, &[("MB", 1 << 20)])?
        };
        maximum = Some(maximum.unwrap_or(0).max(value));
    }
    maximum
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    let native = reference.identity.native();
    recognize(doc, native)?;
    // These pages require linking with the judge's main, not a batch submission.
    if markers::HEADING.find(doc).iter().any(|e| {
        matches!(
            collapse(&e.text()).as_str(),
            "Partial Judge Code" | "Partial Judge Header"
        )
    }) {
        return Err(fail("unsupported", "kind"));
    }
    let mut warnings = Vec::new();
    let title = api::title(&heading(doc, native)?, &mut warnings);
    let modal = unique_id(doc, &format!("limit_{native}"), None)?;
    let time_ms = maximum(modal, 1);
    let memory_bytes = maximum(modal, 2);
    api::limits(time_ms, memory_bytes, true, &mut warnings);
    let mut prose = String::new();
    for h in markers::HEADING.find(doc) {
        if !matches!(
            collapse(&h.text()).as_str(),
            "Description" | "Input" | "Output"
        ) {
            continue;
        }
        prose.push_str(&h.next_text_sibling().unwrap_or_default());
        prose.push(' ');
        let mut next = h.next_element_sibling();
        while let Some(e) = next {
            if e.is_tag("h3") {
                break;
            }
            prose.push_str(&e.text());
            prose.push(' ');
            prose.push_str(&e.next_text_sibling().unwrap_or_default());
            prose.push(' ');
            next = e.next_element_sibling();
        }
    }
    hints(&prose, markers::TOLERANCE, markers::MULTIPLE, &mut warnings);
    let input = canonical_sample(unique_id(
        doc,
        &format!("{native}_sampleIn"),
        Some("textarea"),
    )?)?;
    let output = canonical_sample(unique_id(
        doc,
        &format!("{native}_sampleOut"),
        Some("textarea"),
    )?)?;
    let samples = match (input.is_empty(), output.is_empty()) {
        (true, true) => {
            warnings.push("no_samples".into());
            Vec::new()
        }
        (false, false) => vec![[input, output]],
        _ => return Err(fail("parser_failure", "pairing")),
    };
    Ok((
        Box::new(Problem {
            io: Some(crate::report::FileIo::default()),
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some("batch".into()),
            time_ms,
            memory_bytes,
            samples,
            checker: None,
            attachment: None,
            fetched_at: String::new(),
        }),
        warnings,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_collapse_and_native_boundaries_are_sparse() {
        for n in ["1", "10820", "999999"] {
            for suffix in ["", "/", "/?x=1#sample"] {
                let Resolved::Problem(p) = super::super::resolve(&format!(
                    "http://ACM.CS.NTHU.EDU.TW/problem/{n}{suffix}"
                ))
                .unwrap() else {
                    panic!("problem")
                };
                assert_eq!(p.identity.to_string(), format!("nthu:{n}"));
                assert_eq!(p.identity.directory().as_str(), format!("nthu-{n}"));
                assert_eq!(p.url, format!("https://acm.cs.nthu.edu.tw/problem/{n}/"));
                assert_eq!(p.contest, None);
                assert!(crate::names::ContestIdentity::parse(&format!("nthu:{n}")).is_err());
            }
        }
        for n in ["", "0", "01", "1000000", "+1", "1a"] {
            assert!(RemoteIdentity::parse(&format!("nthu:{n}")).is_err());
            assert!(
                super::super::resolve(&format!("https://acm.cs.nthu.edu.tw/problem/{n}/")).is_err()
            );
        }
        for (path, reason) in [
            ("/contest/12/", "contest_no_parser"),
            ("/contest/12/problem/1001/", "contest_no_parser"),
            ("/contest/", "url"),
            ("/problem/partial/1001.c/", "url"),
            ("/problem/", "url"),
            ("/problem/1001//", "url"),
        ] {
            let error =
                super::super::resolve(&format!("https://acm.cs.nthu.edu.tw{path}")).unwrap_err();
            assert_eq!((error.class, error.reason), ("unsupported", reason));
        }
    }
}
