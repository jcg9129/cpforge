//! NTU CPC contests; problem pages share TIOJ's Rails Judge parser.
use super::{
    ContestRef, Document, Member, ParsedContest, ProblemRef, Resolved,
    adapter::{classify, collapse, fail},
    dom::Element,
    tioj,
};
use crate::{http::Failure, names::RemoteIdentity};
use std::collections::HashSet;

pub(crate) fn resolve(parts: &[&str]) -> Result<Resolved, Failure> {
    let native = |n: &str| {
        RemoteIdentity::parse(&format!("ntucpc:{n}")).map_err(|_| fail("unsupported", "url"))
    };
    let problem = |n: &str| {
        Ok(Resolved::Problem(ProblemRef {
            identity: native(n)?,
            url: format!("https://oj.ntucpc.org/problems/{n}"),
            contest: None,
        }))
    };
    match parts {
        ["", "problems", n] => problem(n),
        ["", "contests", c, "problems", n] => {
            native(c)?;
            problem(n)
        }
        ["", "contests", c] => Ok(Resolved::Contest(ContestRef {
            identity: native(c)?.to_string(),
            url: format!("https://oj.ntucpc.org/contests/{c}"),
        })),
        _ => Err(fail("unsupported", "url")),
    }
}

fn tasks(doc: &Document) -> Result<Element<'_>, Failure> {
    let panels: Vec<_> = doc
        .elements()
        .filter(|e| e.is_tag("div") && e.has_class("panel"))
        .filter(|e| {
            e.descendants()
                .any(|h| tioj::markers::PANEL_TITLE.matches(h) && collapse(&h.text()) == "Tasks")
        })
        .collect();
    if panels.len() != 1 {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(panels[0])
}

pub(crate) fn recognize_contest(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", tioj::markers::CHALLENGE)])?;
    tasks(doc)?;
    Ok(())
}

pub(crate) fn contest(
    doc: &Document,
    reference: &ContestRef,
) -> Result<(ParsedContest, Vec<String>), Failure> {
    recognize_contest(doc)?;
    let panel = tasks(doc)?;
    let c = reference
        .identity
        .strip_prefix("ntucpc:")
        .ok_or_else(|| fail("unsupported", "url"))?;
    let prefix = format!("/contests/{c}/problems/");
    let bodies: Vec<_> = panel
        .descendants()
        .filter(|e| e.is_tag("div") && e.has_class("panel-body"))
        .collect();
    if bodies.len() != 1 {
        return Err(fail("unrecognized", "markers"));
    }
    let mut members = Vec::new();
    let mut labels = HashSet::new();
    let mut identities = HashSet::new();
    for link in bodies[0].descendants().filter(|e| e.is_tag("a")) {
        if members.len() == 10_000 {
            return Err(fail("parser_failure", "too_many"));
        }
        let member_failure = || fail("parser_failure", "member");
        let href = link.attr("href").ok_or_else(member_failure)?;
        let n = href
            .strip_prefix(prefix.as_str())
            .ok_or_else(member_failure)?;
        let Resolved::Problem(problem) =
            resolve(&["", "problems", n]).map_err(|_| member_failure())?
        else {
            return Err(member_failure());
        };
        let text = collapse(&link.text());
        let label_failure = || fail("parser_failure", "label");
        let (label, rest) = text.split_once(' ').ok_or_else(label_failure)?;
        let label = label.strip_prefix('p').ok_or_else(label_failure)?;
        let (number, title) = rest.split_once(". ").ok_or_else(label_failure)?;
        if !(1..=3).contains(&label.len())
            || !label.bytes().all(|b| b.is_ascii_uppercase())
            || number != n
            || title.is_empty()
        {
            return Err(label_failure());
        }
        if !labels.insert(label.to_owned()) || !identities.insert(problem.identity.clone()) {
            return Err(fail("parser_failure", "duplicate"));
        }
        members.push(Member {
            title: None,
            label: label.to_owned(),
            problem,
        });
    }
    let titles = tioj::markers::TITLE.find(doc);
    let title = if titles.len() == 1 {
        Some(collapse(&titles[0].text())).filter(|s| !s.is_empty() && s.len() <= 1024)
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

    #[test]
    fn forms_collapse_to_global_problem_identity() {
        for n in ["1", "999999"] {
            for path in [format!("problems/{n}"), format!("contests/12/problems/{n}")] {
                let Resolved::Problem(p) =
                    super::super::resolve(&format!("http://OJ.NTUCPC.ORG/{path}/?x=1#sample"))
                        .unwrap()
                else {
                    panic!("problem")
                };
                assert_eq!(p.identity.to_string(), format!("ntucpc:{n}"));
                assert_eq!(p.identity.directory().as_str(), format!("ntucpc-{n}"));
                assert_eq!(p.url, format!("https://oj.ntucpc.org/problems/{n}"));
                assert_eq!(p.contest, None);
            }
            assert!(crate::names::ContestIdentity::parse(&format!("ntucpc:{n}")).is_ok());
        }
        for n in ["0", "01", "1000000", "+1", "1a", ""] {
            for path in [
                format!("problems/{n}"),
                format!("contests/{n}"),
                format!("contests/{n}/problems/1"),
            ] {
                assert!(super::super::resolve(&format!("https://oj.ntucpc.org/{path}")).is_err());
            }
            assert!(crate::names::RemoteIdentity::parse(&format!("ntucpc:{n}")).is_err());
            assert!(crate::names::ContestIdentity::parse(&format!("ntucpc:{n}")).is_err());
        }
    }
}
