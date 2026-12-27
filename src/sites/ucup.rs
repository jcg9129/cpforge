//! Public Universal Cup dashboards; problem pages use the host-parameterized QOJ adapter.
use super::{
    ContestRef, Document, Member, ParsedContest, Resolved,
    adapter::{Marker, classify, collapse, fail},
    dom::Element,
};
use crate::{http::Failure, names::RemoteIdentity};
use std::collections::HashSet;

pub mod markers {
    use super::Marker;
    pub const TABLE: Marker = Marker::new("table", "", "", "");
    pub const HEADER: Marker = Marker::new("thead", "", "", "");
    pub const HEADER_CELL: Marker = Marker::new("th", "", "", "");
    pub const BODY: Marker = Marker::new("tbody", "", "", "");
    pub const ROW: Marker = Marker::new("tr", "", "", "");
    pub const CELL: Marker = Marker::new("td", "", "", "");
    pub const LINK: Marker = Marker::new("a", "", "", "");
    pub const TITLE: Marker = Marker::new("title", "", "", "");
    pub const TITLE_SEPARATOR: &str = " - Dashboard";
    pub const NOT_AVAILABLE: &[Marker] = &[
        Marker::new("", "", "", "contest has not started"),
        Marker::new("", "", "", "contest is not started"),
    ];
}

pub(crate) fn resolve(parts: &[&str]) -> Result<Resolved, Failure> {
    let native = |value: &str| {
        RemoteIdentity::parse(&format!("ucup:{value}")).map_err(|_| fail("unsupported", "url"))
    };
    match parts {
        ["", "contest", contest, "problem", problem] => {
            native(contest)?;
            Ok(Resolved::Problem(super::ProblemRef {
                identity: native(problem)?,
                url: format!("https://contest.ucup.ac/contest/{contest}/problem/{problem}"),
                contest: Some((*contest).into()),
            }))
        }
        ["", "contest", contest] => Ok(Resolved::Contest(ContestRef {
            identity: native(contest)?.to_string(),
            url: format!("https://contest.ucup.ac/contest/{contest}"),
        })),
        _ => Err(fail("unsupported", "url")),
    }
}

pub(crate) fn recognize_contest(doc: &Document) -> Result<(), Failure> {
    classify(
        doc,
        &[
            ("challenge", super::qoj::markers::CHALLENGE),
            ("not_available", markers::NOT_AVAILABLE),
        ],
    )?;
    problem_table(doc)?;
    Ok(())
}

fn problem_table(doc: &Document) -> Result<Element<'_>, Failure> {
    let mut tables = doc.elements().filter(|&table| {
        if !markers::TABLE.matches(table) {
            return false;
        }
        let headers: Vec<_> = table
            .children()
            .filter(|&e| markers::HEADER.matches(e))
            .flat_map(|e| e.descendants())
            .filter(|&e| markers::HEADER_CELL.matches(e))
            .map(|e| collapse(&e.text()))
            .collect();
        headers == ["#", "Problem"]
    });
    let table = tables
        .next()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if tables.next().is_some() {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(table)
}

pub(crate) fn contest(
    doc: &Document,
    reference: &ContestRef,
) -> Result<(ParsedContest, Vec<String>), Failure> {
    recognize_contest(doc)?;
    let table = problem_table(doc)?;
    let contest = reference
        .identity
        .strip_prefix("ucup:")
        .ok_or_else(|| fail("unsupported", "url"))?;
    let prefix = format!("/contest/{contest}/problem/");
    let mut labels = HashSet::new();
    let mut identities = HashSet::new();
    let mut members = Vec::new();
    for row in table.descendants().filter(|&e| {
        markers::ROW.matches(e)
            && e.parent().is_some_and(|p| {
                markers::BODY.matches(p) && p.parent().is_some_and(|t| t.same_node(table))
            })
    }) {
        if members.len() == 10_000 {
            return Err(fail("parser_failure", "too_many"));
        }
        let cells: Vec<_> = row
            .children()
            .filter(|&e| markers::CELL.matches(e))
            .collect();
        let label = cells
            .first()
            .map(|e| collapse(&e.text()))
            .filter(|s| super::cses::valid_label(s))
            .ok_or_else(|| fail("parser_failure", "label"))?;
        let member_failure = || fail("parser_failure", "member");
        let links: Vec<_> = cells
            .get(1)
            .ok_or_else(member_failure)?
            .descendants()
            .filter(|&e| markers::LINK.matches(e))
            .collect();
        if links.len() != 1 {
            return Err(member_failure());
        }
        let href = links[0].attr("href").ok_or_else(member_failure)?;
        let problem = href
            .strip_prefix(prefix.as_str())
            .ok_or_else(member_failure)?;
        let Resolved::Problem(problem) =
            resolve(&["", "contest", contest, "problem", problem]).map_err(|_| member_failure())?
        else {
            return Err(member_failure());
        };
        if !labels.insert(label.clone()) || !identities.insert(problem.identity.clone()) {
            return Err(fail("parser_failure", "duplicate"));
        }
        members.push(Member {
            title: None,
            label,
            problem,
        });
    }
    let titles = markers::TITLE.find(doc);
    let title = if titles.len() == 1 {
        let text = collapse(&titles[0].text());
        text.split_once(markers::TITLE_SEPARATOR)
            .map(|(title, _)| title.trim().to_owned())
            .filter(|title| !title.is_empty() && title.len() <= 1024)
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
    fn canonical_identity_retains_contest_only_in_urls() {
        for number in ["1", "9999999"] {
            let Resolved::Problem(problem) = super::super::resolve(&format!(
                "http://contest.ucup.ac/contest/{number}/problem/28900/?x=1#sample"
            ))
            .unwrap() else {
                panic!("problem")
            };
            assert_eq!(problem.identity.to_string(), "ucup:28900");
            assert_eq!(problem.identity.directory().as_str(), "ucup-28900");
            assert_eq!(problem.contest.as_deref(), Some(number));
            assert_eq!(
                problem.url,
                format!("https://contest.ucup.ac/contest/{number}/problem/28900")
            );
            let Resolved::Contest(contest) =
                super::super::resolve(&format!("https://contest.ucup.ac/contest/{number}"))
                    .unwrap()
            else {
                panic!("contest")
            };
            assert_eq!(contest.identity, format!("ucup:{number}"));
        }
    }
}
