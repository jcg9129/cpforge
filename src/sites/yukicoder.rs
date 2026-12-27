//! Public yukicoder problem statements and contest membership, from HTML only.
use super::{
    Document,
    adapter::{
        ContestRef, Marker, Member, ParsedContest, Problem, ProblemRef, Resolved, classify,
        collapse, fail, hints, quantity, unique,
    },
    canonical_sample,
    dom::Element,
};
use crate::{
    http::Failure,
    names::{ContestIdentity, RemoteIdentity},
};
use std::collections::HashSet;

pub mod markers {
    use super::Marker;
    pub const CONTENT: Marker = Marker::new("div", "content", "", "");
    pub const HEADING: Marker = Marker::new("h3", "", "", "");
    pub const TITLE: Marker = Marker::new("span", "", "", "");
    pub const HEADER: Marker = Marker::new("div", "", "problem-header-main", "");
    pub const DIV: Marker = Marker::new("div", "", "", "");
    pub const UNKNOWN: Marker = Marker::new("table", "", "problems-table", "");
    pub const SAMPLE: Marker = Marker::new("div", "", "sample", "");
    pub const SAMPLE_NUMBER: Marker = Marker::new("h5", "", "", "");
    pub const PARAGRAPH: Marker = Marker::new("div", "", "paragraph", "");
    pub const SAMPLE_HEADING: Marker = Marker::new("h4", "", "", "");
    pub const IO_HEADING: Marker = Marker::new("h6", "", "", "");
    pub const PRE: Marker = Marker::new("pre", "", "", "");
    pub const CONTEST: Marker = Marker::new("table", "", "contest-problems-table", "");
    pub const BODY: Marker = Marker::new("tbody", "", "", "");
    pub const ROW: Marker = Marker::new("tr", "", "", "");
    pub const INDEX: Marker = Marker::new("td", "", "col-index", "");
    pub const NUMBER: Marker = Marker::new("td", "", "col-no", "");
    pub const MEMBER_TITLE: Marker = Marker::new("td", "", "col-title", "");
    pub const LINK: Marker = Marker::new("a", "", "", "");
    pub const DOCUMENT_TITLE: Marker = Marker::new("title", "", "", "");
    pub const LOGIN_PATH: &str = "/auth";
    pub const TITLE_PREFIX: &str = "No.";
    pub const TITLE_SUFFIX: &str = " - yukicoder";
    pub const TIME: &str = "実行時間制限 : 1ケース ";
    pub const MEMORY: &str = "メモリ制限 : ";
    pub const BATCH: &str = "標準ジャッジ問題";
    pub const SPECIAL: &str = "スペシャルジャッジ問題";
    pub const REACTIVE: &str = "リアクティブ問題";
    pub const SAMPLES: &str = "サンプル";
    pub const TAGS: &str = "タグ :";
    pub const INPUT: &str = "入力";
    pub const OUTPUT: &str = "出力";
    pub const TIME_UNITS: &[(&str, u64)] = &[("秒", 1000)];
    pub const MEMORY_UNITS: &[(&str, u64)] = &[("MB", 1 << 20)];
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::atcoder::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::atcoder::markers::MULTIPLE;
}

pub(crate) fn resolve(parts: &[&str]) -> Result<Resolved, Failure> {
    match parts {
        ["", "problems", "no", number] => {
            let identity = RemoteIdentity::parse(&format!("yukicoder:{number}"))
                .map_err(|_| fail("unsupported", "url"))?;
            Ok(Resolved::Problem(ProblemRef {
                identity,
                url: format!("https://yukicoder.me/problems/no/{number}"),
                contest: None,
            }))
        }
        ["", "contests", number] => {
            ContestIdentity::parse(&format!("yukicoder:{number}"))
                .map_err(|_| fail("unsupported", "url"))?;
            Ok(Resolved::Contest(ContestRef {
                identity: format!("yukicoder:{number}"),
                url: format!("https://yukicoder.me/contests/{number}"),
            }))
        }
        _ => Err(fail("unsupported", "url")),
    }
}

fn inside(root: Element<'_>, marker: Marker) -> Result<Element<'_>, Failure> {
    let mut found = root.descendants().filter(|&e| marker.matches(e));
    let first = found
        .next()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if found.next().is_some() {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(first)
}

pub(crate) fn recognize(doc: &Document, number: Option<&str>) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    let Some(number) = number else {
        unique(markers::CONTEST, doc)?;
        return Ok(());
    };
    let content = unique(markers::CONTENT, doc)?;
    if !content.descendants().any(|e| {
        markers::HEADING.matches(e) && collapse(&e.text()).starts_with(markers::TITLE_PREFIX)
    }) && content.descendants().any(|e| markers::UNKNOWN.matches(e))
    {
        return Err(fail("not_found", ""));
    }
    let heading = inside(content, markers::HEADING)?;
    let title = inside(heading, markers::TITLE)?;
    let heading_text = collapse(&heading.text());
    let prefix = format!("{}{number}", markers::TITLE_PREFIX);
    if !title.parent().is_some_and(|p| p.same_node(heading))
        || collapse(&heading.text_excluding(|e| markers::TITLE.matches(e))) != prefix
        || !(heading_text == prefix || heading_text.starts_with(&format!("{prefix} ")))
    {
        return Err(fail("unrecognized", "markers"));
    }
    header_line(content)?;
    Ok(())
}

fn header_line(content: Element<'_>) -> Result<String, Failure> {
    let header = inside(content, markers::HEADER)?;
    let line = header
        .children()
        .find(|&e| markers::DIV.matches(e))
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    Ok(collapse(&line.text()))
}

fn limit(line: &str, prefix: &str, suffix: &str, units: &[(&str, u64)]) -> Option<i64> {
    let mut values = line.split(prefix);
    values.next()?;
    let value = values.next()?.split('/').next()?.trim();
    if values.next().is_some() {
        return None;
    }
    let number = value.strip_suffix(suffix)?;
    let mut parts = number.split('.');
    if !parts
        .next()
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        || parts
            .next()
            .is_some_and(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()))
        || parts.next().is_some()
    {
        return None;
    }
    quantity(&format!("{number} {}", suffix.trim()), units)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc, Some(reference.identity.native()))?;
    let content = unique(markers::CONTENT, doc)?;
    let line = header_line(content)?;
    let judge_line = line.split(markers::TAGS).next().unwrap_or(&line);
    let judges: Vec<_> = judge_line
        .split('/')
        // A label can carry a note after it, e.g. `スペシャルジャッジ問題 （…）`.
        .filter_map(|item| item.split_whitespace().next())
        .filter(|label| [markers::BATCH, markers::SPECIAL, markers::REACTIVE].contains(label))
        .collect();
    if judges.len() != 1 {
        return Err(fail("unsupported", "kind"));
    }
    let interactive = judges[0] == markers::REACTIVE;
    let mut warnings = Vec::new();
    let title = collapse(&inside(inside(content, markers::HEADING)?, markers::TITLE)?.text());
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let time_ms = limit(&line, markers::TIME, "秒", markers::TIME_UNITS);
    let memory_bytes = limit(&line, markers::MEMORY, " MB", markers::MEMORY_UNITS);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    hints(
        &content.text(),
        markers::TOLERANCE,
        markers::MULTIPLE,
        &mut warnings,
    );
    if judges[0] == markers::SPECIAL && !warnings.iter().any(|w| w == "multiple_answers_hint") {
        warnings.push("multiple_answers_hint".into());
    }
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
    let samples: Vec<_> = content
        .descendants()
        .filter(|&e| markers::SAMPLE.matches(e))
        .collect();
    if samples.len() > 64
        || (samples.is_empty()
            && content.descendants().any(|e| {
                (markers::SAMPLE_HEADING.matches(e) && collapse(&e.text()) == markers::SAMPLES)
                    || (markers::SAMPLE_NUMBER.matches(e)
                        && collapse(&e.text()).starts_with(markers::SAMPLES))
            }))
    {
        return Err(fail("parser_failure", "pairing"));
    }
    for (index, sample) in samples.into_iter().enumerate() {
        let pairing = || fail("parser_failure", "pairing");
        let heading = inside(sample, markers::SAMPLE_NUMBER).map_err(|_| pairing())?;
        if collapse(&heading.text()) != format!("{}{}", markers::SAMPLES, index + 1) {
            return Err(pairing());
        }
        let paragraph = inside(sample, markers::PARAGRAPH).map_err(|_| pairing())?;
        if !heading.parent().is_some_and(|p| p.same_node(sample))
            || !paragraph.parent().is_some_and(|p| p.same_node(sample))
        {
            return Err(pairing());
        }
        let children: Vec<_> = paragraph.children().collect();
        let headings: Vec<_> = children
            .iter()
            .enumerate()
            .filter(|(_, e)| markers::IO_HEADING.matches(**e))
            .collect();
        let pres: Vec<_> = sample
            .descendants()
            .filter(|&e| markers::PRE.matches(e))
            .collect();
        if headings.len() != 2
            || pres.len() != 2
            || collapse(&headings[0].1.text()) != markers::INPUT
            || collapse(&headings[1].1.text()) != markers::OUTPUT
        {
            return Err(pairing());
        }
        let input = children
            .get(headings[0].0 + 1)
            .filter(|&&e| markers::PRE.matches(e))
            .ok_or_else(pairing)?;
        let answer = children
            .get(headings[1].0 + 1)
            .filter(|&&e| markers::PRE.matches(e))
            .ok_or_else(pairing)?;
        parsed
            .samples
            .push([canonical_sample(*input)?, canonical_sample(*answer)?]);
    }
    if parsed.samples.is_empty() {
        warnings.push("no_samples".into());
    }
    Ok((parsed, warnings))
}

pub(crate) fn contest(
    doc: &Document,
    reference: &ContestRef,
) -> Result<(ParsedContest, Vec<String>), Failure> {
    recognize(doc, None)?;
    let table = unique(markers::CONTEST, doc)?;
    let mut labels = HashSet::new();
    let mut identities = HashSet::new();
    let mut members = Vec::new();
    for row in table.descendants().filter(|&e| {
        markers::ROW.matches(e)
            && e.parent().is_some_and(|p| {
                markers::BODY.matches(p) && p.parent().is_some_and(|t| t.same_node(table))
            })
    }) {
        if !row.children().any(|e| markers::INDEX.matches(e)) {
            continue;
        }
        if members.len() == 10_000 {
            return Err(fail("parser_failure", "too_many"));
        }
        let label = collapse(
            &inside(row, markers::INDEX)
                .map_err(|_| fail("parser_failure", "label"))?
                .text(),
        );
        if !super::cses::valid_label(&label) {
            return Err(fail("parser_failure", "label"));
        }
        let member_failure = || fail("parser_failure", "member");
        let number = collapse(
            &inside(row, markers::NUMBER)
                .map_err(|_| member_failure())?
                .text(),
        );
        let title = inside(row, markers::MEMBER_TITLE).map_err(|_| member_failure())?;
        let link = inside(title, markers::LINK).map_err(|_| member_failure())?;
        let expected = format!("/problems/no/{number}");
        if link.attr("href").as_deref() != Some(expected.as_str()) {
            return Err(member_failure());
        }
        let Resolved::Problem(problem) =
            resolve(&["", "problems", "no", &number]).map_err(|_| member_failure())?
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
    let titles = markers::DOCUMENT_TITLE.find(doc);
    let title = if titles.len() == 1 {
        let text = collapse(&titles[0].text());
        let text = text
            .strip_suffix(markers::TITLE_SUFFIX)
            .unwrap_or(&text)
            .trim_end()
            .to_owned();
        (!text.is_empty() && text.len() <= 1024).then_some(text)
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
    fn url_boundaries_distinguish_problem_and_contest_grammars() {
        for number in ["1", "999999", "1000000", "9999999"] {
            let Resolved::Problem(problem) = super::super::resolve(&format!(
                "http://yukicoder.me/problems/no/{number}/?x=1#sample"
            ))
            .unwrap() else {
                panic!("expected problem");
            };
            assert_eq!(problem.identity.to_string(), format!("yukicoder:{number}"));
            assert_eq!(
                problem.url,
                format!("https://yukicoder.me/problems/no/{number}")
            );
        }
        for number in ["1", "999999"] {
            let Resolved::Contest(contest) = super::super::resolve(&format!(
                "http://yukicoder.me/contests/{number}/?x=1#sample"
            ))
            .unwrap() else {
                panic!("expected contest");
            };
            assert_eq!(contest.identity, format!("yukicoder:{number}"));
            assert_eq!(
                contest.url,
                format!("https://yukicoder.me/contests/{number}")
            );
        }
        for path in [
            "/contests/1000000",
            "/problems/no/10000000",
            "/problems/no/+1",
            "/problems/no/1.0",
            "/problems/no/１２３",
            "/problems/no/1/submit",
        ] {
            let error = super::super::resolve(&format!("https://yukicoder.me{path}")).unwrap_err();
            assert_eq!(error.class, "unsupported");
        }
    }

    #[test]
    fn contest_parser_accepts_ten_thousand_then_refuses_another_row() {
        let Resolved::Contest(reference) =
            super::super::resolve("https://yukicoder.me/contests/456").unwrap()
        else {
            panic!("expected contest");
        };
        let mut html = String::from(
            "<title>Bound - yukicoder</title><table class='contest-problems-table'><tbody>",
        );
        for index in 0..10_001 {
            if index == 10_000 {
                let doc =
                    Document::parse(format!("{html}</tbody></table>").as_bytes(), None).unwrap();
                let (parsed, warnings) = contest(&doc, &reference).unwrap();
                assert_eq!(parsed.members.len(), 10_000);
                assert!(warnings.is_empty());
            }
            let digit = |value: usize| char::from(b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ"[value]);
            let label = format!(
                "A{}{}{}",
                digit(index / 1296),
                digit(index / 36 % 36),
                digit(index % 36)
            );
            let number = index + 1;
            write!(html, "<tr><td class='col-index'>{label}</td><td class='col-no'>{number}</td><td class='col-title'><a href='/problems/no/{number}'>Title</a></td></tr>").unwrap();
        }
        html.push_str("</tbody></table>");
        let doc = Document::parse(html.as_bytes(), None).unwrap();
        let error = contest(&doc, &reference).unwrap_err();
        assert_eq!((error.class, error.reason), ("parser_failure", "too_many"));
    }
}
