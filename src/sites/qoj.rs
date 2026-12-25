//! QOJ metadata HTML and sample-only attachments ZIPs; PDFs are never fetched.
use super::{
    Document, Fetched, Problem, ProblemRef,
    adapter::{Marker, classify, collapse, quantity, unique},
    uoj_common::{self, Parsed},
};
use crate::{
    http::{Failure, cache::CachedDispatcher, permit::Host},
    supervisor::CancelToken,
};

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("h1", "", "page-header", "");
    pub const CONTENT: Marker = Marker::new("div", "", "uoj-content", "");
    pub const STATEMENT: Marker = Marker::new("div", "tab-statement", "", "");
    pub const SUBMIT: Marker = Marker::new("", "tab-submit-answer", "", "");
    pub const BADGE: Marker = Marker::new("span", "", "badge", "");
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
}

pub(crate) fn recognize(doc: &Document, site: &str) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    uoj_common::title(doc, site)?;
    unique(markers::CONTENT, doc)?;
    unique(markers::STATEMENT, doc)?;
    Ok(())
}
fn parse(doc: &Document, reference: &ProblemRef) -> Result<Parsed, Failure> {
    recognize(doc, reference.identity.site().as_str())?;
    let badges: Vec<_> = unique(markers::CONTENT, doc)?
        .descendants()
        .filter(|&e| markers::BADGE.matches(e))
        .map(|e| collapse(&e.text()))
        .collect();
    let limit = |prefix: &str, unit: &str, scale| {
        let values: Vec<_> = badges
            .iter()
            .filter_map(|s| s.strip_prefix(prefix))
            .collect();
        if values.len() != 1 {
            return None;
        }
        let words: Vec<_> = values[0].split_ascii_whitespace().collect();
        if words.len() != 2 || words[1] != unit {
            return None;
        }
        quantity(values[0], &[(unit, scale)])
    };
    let time_ms = limit("Time Limit: ", "s", 1000);
    let memory_bytes = limit("Memory Limit: ", "MB", 1 << 20);
    // Validate submission placeholders before applying QOJ's interactive marker.
    // Universal Cup also uses this parser and keeps the shared batch behavior.
    let (mut parsed, mut warnings, attachment) =
        uoj_common::metadata(doc, reference, time_ms, memory_bytes)?;
    if reference.identity.site().as_str() == "qoj"
        && badges.iter().any(|text| text == "Interactive")
    {
        parsed.kind = Some("interactive".into());
        warnings.retain(|warning| warning != "no_samples");
        warnings.push("interactive_samples_skipped".into());
        return Ok((parsed, warnings, false));
    }
    Ok((parsed, warnings, attachment))
}

pub(crate) async fn fetch(
    http: &mut CachedDispatcher,
    reference: &ProblemRef,
    cancel: &CancelToken,
    host: Host,
) -> Result<Fetched<Box<Problem>>, Failure> {
    uoj_common::fetch(http, reference, cancel, host, parse).await
}

#[cfg(test)]
mod tests {
    use crate::sites::{Resolved, resolve};

    #[test]
    fn native_grammar_canonical_urls_and_submit_identity() {
        for native in ["1", "1234567", "9999999"] {
            let Resolved::Problem(p) =
                resolve(&format!("http://qoj.ac/problem/{native}/?x=1#sample")).unwrap()
            else {
                panic!("problem")
            };
            assert_eq!(p.identity.to_string(), format!("qoj:{native}"));
            assert_eq!(p.identity.directory().as_str(), format!("qoj-{native}"));
            assert_eq!(p.url, format!("https://qoj.ac/problem/{native}"));
        }
        for native in ["0", "01", "12345678", "-1", "1a", ""] {
            assert_eq!(
                resolve(&format!("https://qoj.ac/problem/{native}"))
                    .unwrap_err()
                    .class,
                "unsupported"
            );
        }
    }
}
