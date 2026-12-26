//! Jutge's classic P problems: language belongs to the URL, not the identity.
use super::{
    Document,
    adapter::{Marker, Problem, ProblemRef, Resolved, classify, collapse, fail, hints, unique},
    canonical_sample,
    dom::Element,
};
use crate::{http::Failure, names::RemoteIdentity};
use reqwest::Url;

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("h1", "", "my-trim", "");
    pub const STATEMENT: Marker = Marker::new("div", "txt", "", "");
    pub const SECTION: Marker = Marker::new("", "", "statement-section", "");
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    let path = url.path().strip_suffix('/').unwrap_or(url.path());
    if path == "/competitions" || path.starts_with("/competitions/") {
        return Err(fail("unsupported", "contest_no_parser"));
    }
    let code = path
        .strip_prefix("/problems/")
        .ok_or_else(|| fail("unsupported", "url"))?;
    let (native, language) = code
        .split_once('_')
        .ok_or_else(|| fail("unsupported", "url"))?;
    if native.len() != 6
        || !native.as_bytes()[0].is_ascii_alphabetic()
        || !native.as_bytes()[1..].iter().all(u8::is_ascii_digit)
        || !matches!(language, "en" | "ca" | "es" | "fr" | "de" | "nl")
    {
        return Err(fail("unsupported", "url"));
    }
    if !native.starts_with('P') {
        return Err(fail("unsupported", "kind"));
    }
    let identity = RemoteIdentity::parse(&format!("jutge:{native}"))
        .map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("https://jutge.org/problems/{native}_{language}"),
        contest: None,
    }))
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    let statements = markers::STATEMENT.find(doc);
    let has_statement = statements
        .iter()
        .any(|e| e.descendants().any(|e| markers::SECTION.matches(e)));
    if !has_statement
        && doc.elements().any(|e| {
            e.is_tag("div") && e.has_class("alert-danger") && e.text().contains("Wrong URL")
        })
    {
        return Err(fail("not_found", ""));
    }
    let statement = unique(markers::STATEMENT, doc)?;
    if !statement.descendants().any(|e| markers::SECTION.matches(e)) {
        return Err(fail("unrecognized", "markers"));
    }
    unique(markers::TITLE, doc)?;
    Ok(())
}

fn statement_text(statement: Element<'_>) -> String {
    statement.text_replacing(|e| {
        if e.is_mathml_tag("math") {
            Some(
                e.descendants()
                    .filter(|e| {
                        e.is_mathml_tag("annotation")
                            && e.attr("encoding").as_deref() == Some("application/x-tex")
                    })
                    .map(|e| e.text())
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        } else {
            None
        }
    })
}

fn samples(doc: &Document) -> Result<Vec<[Vec<u8>; 2]>, Failure> {
    let mut samples = Vec::new();
    for panel in doc
        .elements()
        .filter(|e| e.is_tag("div") && e.has_class("panel"))
    {
        if !panel
            .children()
            .any(|e| e.has_class("panel-heading") && collapse(&e.text()) == "Public test cases")
        {
            continue;
        }
        for item in panel
            .descendants()
            .filter(|e| e.is_tag("li") && e.has_class("list-group-item"))
        {
            let mut views = item
                .descendants()
                .filter(|e| e.has_class("horizontal-view"));
            let view = views
                .next()
                .ok_or_else(|| fail("parser_failure", "pairing"))?;
            if views.next().is_some() {
                return Err(fail("parser_failure", "pairing"));
            }
            let mut pres = view.descendants().filter(|e| e.is_tag("pre"));
            let input = pres
                .next()
                .ok_or_else(|| fail("parser_failure", "pairing"))?;
            let output = pres
                .next()
                .ok_or_else(|| fail("parser_failure", "pairing"))?;
            if pres.next().is_some() {
                return Err(fail("parser_failure", "pairing"));
            }
            samples.push([canonical_sample(input)?, canonical_sample(output)?]);
            if samples.len() > 64 {
                return Err(fail("parser_failure", "too_many_samples"));
            }
        }
    }
    Ok(samples)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let heading = unique(markers::TITLE, doc)?;
    let mut ids = heading.descendants().filter(|e| e.is_tag("small"));
    let id = ids.next().ok_or_else(|| fail("unrecognized", "markers"))?;
    if ids.next().is_some() || collapse(&id.text()) != reference.identity.native() {
        return Err(fail("unrecognized", "markers"));
    }
    let title = Some(collapse(&heading.text_excluding(|e| e.is_tag("small"))))
        .filter(|s| !s.is_empty() && s.len() <= 1024);
    let mut warnings = Vec::new();
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    hints(
        &statement_text(unique(markers::STATEMENT, doc)?),
        markers::TOLERANCE,
        markers::MULTIPLE,
        &mut warnings,
    );
    let samples = samples(doc)?;
    if samples.is_empty() {
        warnings.push("no_samples".into());
    }
    Ok((
        Box::new(Problem {
            io: Some(crate::report::FileIo::default()),
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some("batch".into()),
            time_ms: None,
            memory_bytes: None,
            samples,
            checker: None,
            attachment: None,
            fetched_at: String::new(),
        }),
        warnings,
    ))
}
