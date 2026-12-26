//! Project Euler's answer-only problem pages. Linked assets are never fetched.
use super::{
    Document,
    adapter::{Marker, Problem, ProblemRef, Resolved, classify, collapse, fail, unique},
    dom::Element,
};
use crate::{http::Failure, names::RemoteIdentity};
use reqwest::Url;

pub mod markers {
    use super::Marker;
    pub const CONTENT: Marker = Marker::new("div", "content", "", "");
    pub const TITLE: Marker = Marker::new("h2", "", "", "");
    pub const STATEMENT: Marker = Marker::new("div", "", "problem_content", "");
    pub const NUMBER: Marker = Marker::new("h3", "", "", "");
    pub const UNKNOWN: Marker = Marker::new("div", "content", "", "problem not accessible");
    pub const VERIFICATION: Marker = Marker::new("title", "", "", "security verification");
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const LOGIN_PATH: &str = "/sign_in";
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    let number = url
        .path()
        .strip_prefix("/problem=")
        .ok_or_else(|| fail("unsupported", "url"))?;
    let identity = RemoteIdentity::parse(&format!("projecteuler:{number}"))
        .map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("https://projecteuler.net/problem={number}"),
        contest: None,
    }))
}

fn title(doc: &Document) -> Result<Element<'_>, Failure> {
    let content = unique(markers::CONTENT, doc)?;
    let titles: Vec<_> = content
        .descendants()
        .filter(|&e| markers::TITLE.matches(e))
        .collect();
    if titles.len() != 1 {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(titles[0])
}

pub(crate) fn recognize(doc: &Document, number: &str) -> Result<(), Failure> {
    classify(
        doc,
        &[
            ("challenge", markers::CHALLENGE),
            ("challenge", &[markers::VERIFICATION]),
            ("not_found", &[markers::UNKNOWN]),
        ],
    )?;
    title(doc)?;
    // Every required marker must sit inside the one content element.
    let content = unique(markers::CONTENT, doc)?;
    if content
        .descendants()
        .filter(|&e| markers::STATEMENT.matches(e))
        .count()
        != 1
        || markers::STATEMENT.find(doc).len() != 1
    {
        return Err(fail("unrecognized", "markers"));
    }
    let headings: Vec<_> = content
        .descendants()
        .filter(|&e| markers::NUMBER.matches(e))
        .filter_map(|e| {
            collapse(&e.text())
                .strip_prefix("Problem ")
                .map(str::to_owned)
        })
        .collect();
    if headings.len() != 1 {
        return Err(fail("unrecognized", "markers"));
    }
    // Real headings may continue with publication/solving information. The
    // leading decimal token must match completely, including its boundary.
    let heading = &headings[0];
    let digits = heading.bytes().take_while(u8::is_ascii_digit).count();
    if &heading[..digits] != number
        || heading[digits..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(())
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc, reference.identity.native())?;
    let text = collapse(&title(doc)?.text());
    let title = (!text.is_empty() && text.len() <= 1024).then_some(text);
    let mut warnings = Vec::new();
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    warnings.push("no_samples".into());
    Ok((
        Box::new(Problem {
            io: Some(crate::report::FileIo::default()),
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            // The existing output-only model represents a submitted answer.
            kind: Some("output_only".into()),
            time_ms: None,
            memory_bytes: None,
            samples: Vec::new(),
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
    fn urls_and_identity_round_trip() {
        for number in ["1", "12", "123", "9999"] {
            let Resolved::Problem(p) =
                super::super::resolve(&format!("http://projecteuler.net/problem={number}?x#top"))
                    .unwrap()
            else {
                panic!("problem");
            };
            assert_eq!(p.identity.to_string(), format!("projecteuler:{number}"));
            assert_eq!(
                p.identity.directory().as_str(),
                format!("projecteuler-{number}")
            );
            assert_eq!(p.url, format!("https://projecteuler.net/problem={number}"));
            assert_eq!(super::super::resolve(&p.url).unwrap(), Resolved::Problem(p));
        }
        for number in ["", "0", "01", "10000", "+1", "1/", "1/other", "%31", "١"] {
            assert!(
                super::super::resolve(&format!("https://projecteuler.net/problem={number}"))
                    .is_err()
            );
        }
        assert!(super::super::resolve("https://www.projecteuler.net/problem=1").is_err());
    }

    #[test]
    fn number_token_boundary_and_title_scope() {
        for (heading, valid) in [
            ("Problem 1", true),
            ("Problem 1; Published yesterday", true),
            ("Problem 10", false),
            ("Problem 01", false),
            ("Problem 1x", false),
            ("Problem 1_", false),
            ("Problem 2", false),
        ] {
            let html = format!(
                "<h2>Outside</h2><div id='content'><h2>A  Value</h2><h3>{heading}</h3><div class='problem_content'>Find one value.</div></div>"
            );
            let doc = Document::parse(html.as_bytes(), None).unwrap();
            assert_eq!(recognize(&doc, "1").is_ok(), valid, "{heading}");
        }
    }
}
