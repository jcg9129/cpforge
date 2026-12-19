//! UOJ statement metadata and sample-only ZIPs, sharing QOJ's archive rules.
use super::{
    Document, Fetched, Problem, ProblemRef,
    adapter::{Marker, classify, fail, quantity, unique},
    dom::Element,
    uoj_common::{self, Parsed},
};
use crate::{
    http::{Failure, cache::CachedDispatcher, permit::Host},
    supervisor::CancelToken,
};

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = super::super::qoj::markers::TITLE;
    pub const STATEMENT: Marker = super::super::qoj::markers::STATEMENT;
    pub const ARTICLE: Marker = Marker::new("article", "", "uoj-article", "");
    pub const PDF: Marker = Marker::new("iframe", "statements-pdf", "", "");
    pub const CHALLENGE: &[Marker] = super::super::qoj::markers::CHALLENGE;
}

fn article(doc: &Document) -> Result<Option<Element<'_>>, Failure> {
    let statement = unique(markers::STATEMENT, doc)?;
    let articles: Vec<_> = statement
        .descendants()
        .filter(|&e| markers::ARTICLE.matches(e))
        .collect();
    match articles.as_slice() {
        [article] => Ok(Some(*article)),
        [] if statement
            .descendants()
            .filter(|&e| markers::PDF.matches(e))
            .count()
            == 1 =>
        {
            Ok(None)
        }
        _ => Err(fail("unrecognized", "markers")),
    }
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    unique(markers::TITLE, doc)?;
    article(doc)?;
    Ok(())
}

fn limit(article: Element<'_>, label: &str, units: &[(&str, u64)], decimal: bool) -> Option<i64> {
    let labels: Vec<_> = article
        .descendants()
        .filter(|e| e.is_tag("strong") && e.text() == label)
        .collect();
    if labels.len() != 1 {
        return None;
    }
    let text = labels[0].next_text_sibling()?;
    let value = text.trim().strip_prefix("：$")?.strip_suffix("}$")?;
    let (number, unit) = value.split_once("\\texttt{")?;
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || (number.contains('.') && (!decimal || fraction.is_empty()))
        || !fraction.bytes().all(|b| b.is_ascii_digit())
        || !units.iter().any(|(name, _)| *name == unit)
    {
        return None;
    }
    quantity(&format!("{number} {unit}"), units)
}

fn parse(doc: &Document, reference: &ProblemRef) -> Result<Parsed, Failure> {
    recognize(doc)?;
    let article = article(doc)?;
    let time_ms = article.and_then(|a| limit(a, "时间限制", &[("s", 1000), ("ms", 1)], true));
    let memory_bytes =
        article.and_then(|a| limit(a, "空间限制", &[("MB", 1 << 20), ("GB", 1 << 30)], false));
    uoj_common::metadata(doc, reference, time_ms, memory_bytes)
}

pub(crate) async fn fetch(
    http: &mut CachedDispatcher,
    reference: &ProblemRef,
    cancel: &CancelToken,
) -> Result<Fetched<Box<Problem>>, Failure> {
    uoj_common::fetch(http, reference, cancel, Host::Uoj, parse).await
}

#[cfg(test)]
mod tests {
    use crate::sites::{Resolved, resolve};

    #[test]
    fn native_grammar_and_canonical_urls() {
        for native in ["1", "1234567", "9999999"] {
            let Resolved::Problem(p) =
                resolve(&format!("http://uoj.ac/problem/{native}/?x=1#sample")).unwrap()
            else {
                panic!("problem")
            };
            assert_eq!(p.identity.to_string(), format!("uoj:{native}"));
            assert_eq!(p.identity.directory().as_str(), format!("uoj-{native}"));
            assert_eq!(p.url, format!("https://uoj.ac/problem/{native}"));
        }
        for native in ["0", "01", "12345678", "-1", "1a", ""] {
            assert_eq!(
                resolve(&format!("https://uoj.ac/problem/{native}"))
                    .unwrap_err()
                    .class,
                "unsupported"
            );
        }
    }
}
