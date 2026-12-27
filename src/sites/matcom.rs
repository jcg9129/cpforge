//! MatCom Online Grader's single-page statements and labelled contest tables.
use super::{
    ContestRef, Document, Member, ParsedContest, Problem, ProblemRef, Resolved,
    adapter::{Marker, classify, collapse, fail, hints, quantity, unique},
    canonical_sample,
    dom::Element,
};
use crate::{http::Failure, names::RemoteIdentity};
use reqwest::Url;
use std::collections::HashSet;

pub mod markers {
    use super::Marker;
    pub const BODY: Marker = Marker::new("div", "body", "", "");
    pub const TESTS: Marker = Marker::new("div", "tests", "", "");
    pub const TITLE: Marker = Marker::new("h3", "", "title", "");
    pub const STATEMENT: &[Marker] = &[
        BODY,
        Marker::new("div", "input", "", ""),
        Marker::new("div", "output", "", ""),
        Marker::new("div", "hints", "", ""),
    ];
    pub const LIMITS: Marker = Marker::new("h5", "", "", "");
    pub const LIMIT_LABEL: &str = "Time & Memory limits";
    pub const TOOLTIP: &str = "tooltip";
    pub const SAMPLE: Marker = Marker::new("div", "", "sample-test", "");
    pub const INPUT: Marker = Marker::new("div", "", "input", "");
    pub const OUTPUT: Marker = Marker::new("div", "", "output", "");
    pub const PRE: Marker = Marker::new("div", "", "pre", "");
    pub const TEXT: Marker = Marker::new("span", "", "text", "");
    pub const PREVIEW: Marker = Marker::new("span", "", "MathJax_Preview", "");
    pub const MATH: Marker = Marker::new("span", "", "MathJax", "");
    pub const FORMULA_TYPE: &str = "math/tex";
    pub const TABLE: Marker = Marker::new("table", "", "", "");
    pub const HEAD: Marker = Marker::new("thead", "", "", "");
    pub const HEADER: Marker = Marker::new("th", "", "", "");
    pub const TABLE_BODY: Marker = Marker::new("tbody", "", "", "");
    pub const ROW: Marker = Marker::new("tr", "", "", "");
    pub const CELL: Marker = Marker::new("td", "", "", "");
    pub const LINK: Marker = Marker::new("a", "", "", "");
    pub const CONTEST_TITLE: Marker = Marker::new("h3", "", "", "");
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

fn label(value: &str) -> bool {
    (1..=3).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_uppercase())
}

fn slug(value: &str) -> bool {
    value.split('-').all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    let path = url.path().strip_suffix('/').unwrap_or(url.path());
    let parts: Vec<_> = path.split('/').collect();
    let native = |id: &str| {
        RemoteIdentity::parse(&format!("matcom:{id}")).map_err(|_| fail("unsupported", "url"))
    };
    match parts.as_slice() {
        ["", "problem", id] => Ok(Resolved::Problem(ProblemRef {
            identity: native(id)?,
            url: format!("https://matcomgrader.com/problem/{id}/problem/"),
            contest: None,
        })),
        ["", "problem", id, name] if slug(name) => Ok(Resolved::Problem(ProblemRef {
            identity: native(id)?,
            url: format!("https://matcomgrader.com/problem/{id}/{name}/"),
            contest: None,
        })),
        ["", "contest", "problems" | "overview" | "standing", id] => {
            Ok(Resolved::Contest(ContestRef {
                identity: native(id)?.to_string(),
                url: format!("https://matcomgrader.com/contest/problems/{id}"),
            }))
        }
        _ => Err(fail("unsupported", "url")),
    }
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    unique(markers::BODY, doc)?;
    unique(markers::TESTS, doc)?;
    Ok(())
}

// The statement and tests delimit the main content without depending on
// Bootstrap column classes used by the surrounding site layout.
fn main_content(doc: &Document) -> Result<Element<'_>, Failure> {
    let body = unique(markers::BODY, doc)?;
    let tests = unique(markers::TESTS, doc)?;
    let mut parent = body.parent();
    while let Some(element) = parent {
        if element.descendants().any(|e| e.same_node(tests)) {
            return Ok(element);
        }
        parent = element.parent();
    }
    Err(fail("unrecognized", "markers"))
}

fn one(parent: Element<'_>, marker: Marker) -> Result<Element<'_>, Failure> {
    let mut found = parent.descendants().filter(|&e| marker.matches(e));
    match (found.next(), found.next()) {
        (Some(element), None) => Ok(element),
        _ => Err(fail("parser_failure", "pairing")),
    }
}

fn samples(doc: &Document) -> Result<Vec<[Vec<u8>; 2]>, Failure> {
    let tests = unique(markers::TESTS, doc)?;
    let blocks: Vec<_> = tests
        .descendants()
        .filter(|&e| markers::SAMPLE.matches(e))
        .collect();
    if blocks.len() > 64 {
        return Err(fail("parser_failure", "too_many_samples"));
    }
    let side = |block, marker| -> Result<Vec<u8>, Failure> {
        let side = one(block, marker)?;
        let pre = one(side, markers::PRE)?;
        Ok(canonical_sample(one(pre, markers::TEXT)?)?)
    };
    blocks
        .into_iter()
        .map(|block| Ok([side(block, markers::INPUT)?, side(block, markers::OUTPUT)?]))
        .collect()
}

fn limits(content: Element<'_>, warnings: &mut Vec<String>) -> (Option<i64>, Option<i64>) {
    let tooltip = content
        .descendants()
        .filter(|&e| markers::LIMITS.matches(e))
        .filter(|e| collapse(&e.text()).starts_with(markers::LIMIT_LABEL))
        .flat_map(|e| e.descendants())
        .find(|e| e.is_tag("a") && e.attr("data-toggle").as_deref() == Some(markers::TOOLTIP))
        .and_then(|e| e.attr("title"));
    let Some(tooltip) = tooltip.filter(|s| !s.trim().is_empty()) else {
        return (None, None);
    };
    let lines: Vec<_> = tooltip.split("<br>").map(collapse).collect();
    let selected = lines
        .iter()
        .find(|line| line.starts_with("g++"))
        .unwrap_or(&lines[0]);
    // Real labels hold their own parentheses (`g++ (GCC) 13.2.0 (2 s, 1024 MiB)`):
    // the limits are the last parenthesised group.
    let values = selected.rsplit_once(" (").and_then(|(name, rest)| {
        (!name.is_empty())
            .then_some(rest)?
            .strip_suffix(')')?
            .split_once(", ")
    });
    let (time_ms, memory_bytes) = values.map_or((None, None), |(time, memory)| {
        let time_ms = time.strip_suffix(" s").and_then(|n| {
            let (whole, fraction) = n.split_once('.').unwrap_or((n, ""));
            let valid = !whole.is_empty()
                && whole.bytes().all(|b| b.is_ascii_digit())
                && (!n.contains('.') || !fraction.is_empty())
                && fraction.bytes().all(|b| b.is_ascii_digit());
            valid.then(|| quantity(time, &[("s", 1000)])).flatten()
        });
        let memory_bytes = memory.split_once(' ').and_then(|(n, unit)| {
            (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && matches!(unit, "MiB" | "MB"))
                .then(|| quantity(memory, &[("MiB", 1 << 20), ("MB", 1 << 20)]))
                .flatten()
        });
        (time_ms, memory_bytes)
    });
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    (time_ms, memory_bytes)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let mut warnings = Vec::new();
    let headings: Vec<_> = main_content(doc)?
        .descendants()
        .filter(|&e| markers::TITLE.matches(e))
        .collect();
    let title = (headings.len() == 1).then(|| collapse(&headings[0].text()));
    let title = title
        .map(|text| {
            text.split_once(" - ")
                .filter(|(prefix, _)| label(prefix))
                .map_or_else(|| text.clone(), |(_, title)| title.to_owned())
        })
        .filter(|s| !s.is_empty() && s.len() <= 1024);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let (time_ms, memory_bytes) = limits(main_content(doc)?, &mut warnings);
    let text = markers::STATEMENT
        .iter()
        .flat_map(|marker| marker.find(doc))
        .map(|e| {
            e.text_excluding(|e| {
                markers::PREVIEW.matches(e)
                    || markers::MATH.matches(e)
                    || (e.is_tag("script")
                        && !e
                            .attr("type")
                            .is_some_and(|t| t.starts_with(markers::FORMULA_TYPE)))
            })
        })
        .collect::<Vec<_>>()
        .join(" ");
    hints(&text, markers::TOLERANCE, markers::MULTIPLE, &mut warnings);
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

fn problem_table(doc: &Document) -> Result<Element<'_>, Failure> {
    let mut tables = markers::TABLE.find(doc).into_iter().filter(|table| {
        let headers: Vec<_> = table
            .children()
            .filter(|&e| markers::HEAD.matches(e))
            .flat_map(|e| e.descendants())
            .filter(|&e| markers::HEADER.matches(e) || markers::CELL.matches(e))
            .map(|e| collapse(&e.text()))
            .collect();
        headers == ["", "Problem", "Solved", "Submit"]
    });
    match (tables.next(), tables.next()) {
        (Some(table), None) => Ok(table),
        _ => Err(fail("unrecognized", "markers")),
    }
}

pub(crate) fn recognize_contest(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    problem_table(doc)?;
    Ok(())
}

pub(crate) fn contest(
    doc: &Document,
    reference: &ContestRef,
) -> Result<(ParsedContest, Vec<String>), Failure> {
    recognize_contest(doc)?;
    let table = problem_table(doc)?;
    let mut labels = HashSet::new();
    let mut identities = HashSet::new();
    let mut members = Vec::new();
    for row in table.descendants().filter(|&e| {
        markers::ROW.matches(e)
            && e.parent().is_some_and(|p| {
                markers::TABLE_BODY.matches(p) && p.parent().is_some_and(|t| t.same_node(table))
            })
    }) {
        if members.len() == 10_000 {
            return Err(fail("parser_failure", "too_many"));
        }
        let mut names = row
            .children()
            .filter(|&e| markers::HEADER.matches(e))
            .flat_map(|e| e.descendants())
            .filter(|&e| markers::LINK.matches(e));
        let name = names
            .next()
            .map(|e| collapse(&e.text()))
            .filter(|s| label(s))
            .filter(|_| names.next().is_none())
            .ok_or_else(|| fail("parser_failure", "label"))?;
        let bad = || fail("parser_failure", "member");
        // Submit and solved columns have links too; only the Problem cell is a member.
        let cell = row
            .children()
            .find(|&e| markers::CELL.matches(e))
            .ok_or_else(bad)?;
        let mut links = cell.descendants().filter(|&e| markers::LINK.matches(e));
        let href = links.next().and_then(|e| e.attr("href")).ok_or_else(bad)?;
        if links.next().is_some() || !href.starts_with("/problem/") {
            return Err(bad());
        }
        // List members must carry a slug even though bare problem input is accepted.
        let path = href.strip_suffix('/').unwrap_or(&href);
        let parts: Vec<_> = path.split('/').collect();
        if !matches!(parts.as_slice(), ["", "problem", _, name] if slug(name)) {
            return Err(bad());
        }
        let problem = super::adapter::member(&reference.url, &href)?;
        if problem.identity.site().as_str() != "matcom" {
            return Err(bad());
        }
        if !labels.insert(name.clone()) || !identities.insert(problem.identity.clone()) {
            return Err(fail("parser_failure", "duplicate"));
        }
        members.push(Member {
            title: None,
            label: name,
            problem,
        });
    }
    let id = reference
        .identity
        .strip_prefix("matcom:")
        .ok_or_else(|| fail("unsupported", "url"))?;
    let href = format!("/contest/problems/{id}");
    let titles: Vec<_> = markers::CONTEST_TITLE
        .find(doc)
        .into_iter()
        .flat_map(|e| e.children())
        .filter(|&e| markers::LINK.matches(e) && e.attr("href").as_deref() == Some(href.as_str()))
        .map(|e| collapse(&e.text()))
        .collect();
    let title = (titles.len() == 1)
        .then(|| titles[0].clone())
        .filter(|s| !s.is_empty() && s.len() <= 1024);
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

    const EDGE: &str = include_str!("../../tests/fixtures/sites/matcom/no-gpp/body-0.html");
    const LIST: &str = include_str!("../../tests/fixtures/sites/matcom/contest-order/body-0.html");

    fn problem() -> ProblemRef {
        let Resolved::Problem(p) = super::super::resolve("matcom:17").unwrap() else {
            panic!("problem")
        };
        p
    }
    fn parse_html(html: &str) -> Result<(Box<Problem>, Vec<String>), Failure> {
        parse(&Document::parse(html.as_bytes(), None).unwrap(), &problem())
    }
    fn contest_html(html: &str) -> Result<(ParsedContest, Vec<String>), Failure> {
        contest(
            &Document::parse(html.as_bytes(), None).unwrap(),
            &ContestRef {
                identity: "matcom:31".into(),
                url: "https://matcomgrader.com/contest/problems/31".into(),
            },
        )
    }

    #[test]
    fn identity_ignores_slug_and_contest_namespace_is_separate() {
        for id in ["1", "9999999"] {
            for name in ["problem", "wrong-slug", "a1-b2"] {
                let Resolved::Problem(p) = super::super::resolve(&format!(
                    "http://www.matcomgrader.com/problem/{id}/{name}?ignored=1#test"
                ))
                .unwrap() else {
                    panic!("problem")
                };
                assert_eq!(p.identity.to_string(), format!("matcom:{id}"));
                assert_eq!(p.identity.directory().as_str(), format!("matcom-{id}"));
                assert_eq!(
                    p.url,
                    format!("https://matcomgrader.com/problem/{id}/{name}/")
                );
                assert!(p.contest.is_none());
            }
            for path in [
                format!("matcom:{id}"),
                format!("https://matcomgrader.com/problem/{id}/"),
            ] {
                let Resolved::Problem(p) = super::super::resolve(&path).unwrap() else {
                    panic!("problem")
                };
                assert_eq!(
                    p.url,
                    format!("https://matcomgrader.com/problem/{id}/problem/")
                );
            }
            crate::names::ContestIdentity::parse(&format!("matcom:{id}")).unwrap();
            for alias in ["problems", "overview", "standing"] {
                let Resolved::Contest(c) = super::super::resolve(&format!(
                    "https://matcomgrader.com/contest/{alias}/{id}/"
                ))
                .unwrap() else {
                    panic!("contest")
                };
                assert_eq!(c.identity, format!("matcom:{id}"));
                assert_eq!(
                    c.url,
                    format!("https://matcomgrader.com/contest/problems/{id}")
                );
            }
        }
        for id in ["", "0", "01", "10000000", "+1", "1a"] {
            assert!(crate::names::RemoteIdentity::parse(&format!("matcom:{id}")).is_err());
            assert!(crate::names::ContestIdentity::parse(&format!("matcom:{id}")).is_err());
        }
        for path in [
            "/submit/17/",
            "/contests/",
            "/users/a/",
            "/status/",
            "/problem/17/A/",
            "/problem/17/a--b/",
            "/problem/17/a_b/",
            "/problem/17//",
            "/problem/17/a/extra",
            "/contest/probleMs/31",
            "/contest/problems/01",
        ] {
            let error =
                super::super::resolve(&format!("https://matcomgrader.com{path}")).unwrap_err();
            assert_eq!((error.class, error.reason), ("unsupported", "url"));
        }
    }

    #[test]
    fn limits_choose_gpp_then_first_and_absence_is_silent() {
        let source = "Python 3 (2.5 s, 128 MiB)&lt;br&gt;Java (4 s, 256 MB)";
        for (replacement, time, memory, warnings) in [
            (
                "Python (9 s, 1 MB)&lt;br&gt;g++17 (1.001 s, 512 MiB)&lt;br&gt;g++20 (8 s, 2 MiB)",
                Some(1001),
                Some(512 << 20),
                vec![],
            ),
            ("", None, None, vec![]),
            (
                "Python (9 s, 1 MB)&lt;br&gt;g++17 (bad, lots)",
                None,
                None,
                vec!["limits_unparsed{time_ms}", "limits_unparsed{memory_bytes}"],
            ),
            (
                "g++17 (0.0001 s, 256 MB)",
                None,
                Some(256 << 20),
                vec!["limits_unparsed{time_ms}"],
            ),
            (
                "g++17 (2 s, 1.5 MiB)",
                Some(2000),
                None,
                vec!["limits_unparsed{memory_bytes}"],
            ),
        ] {
            let (got, actual) = parse_html(&EDGE.replace(source, replacement)).unwrap();
            assert_eq!(got.time_ms, time);
            assert_eq!(got.memory_bytes, memory);
            assert_eq!(actual, warnings);
        }
        let (_, warnings) =
            parse_html(&EDGE.replace("data-toggle=\"tooltip\"", "data-toggle=\"none\"")).unwrap();
        assert!(warnings.is_empty());
        let (got, warnings) = parse_html(EDGE).unwrap();
        assert_eq!(got.time_ms, Some(2500));
        assert_eq!(got.memory_bytes, Some(128 << 20));
        assert!(warnings.is_empty());
    }

    #[test]
    fn title_hints_and_standard_io() {
        let (got, warnings) = parse_html(EDGE).unwrap();
        assert_eq!(got.title.as_deref(), Some("Synthetic Edge λ"));
        let chrome = format!(
            "<h3 class='title'>Navigation</h3><h5>Time &amp; Memory limits \
             <a data-toggle='tooltip' title='g++ (99 s, 99 MiB)'>?</a></h5>{EDGE}"
        );
        let (scoped, _) = parse_html(&chrome).unwrap();
        assert_eq!(scoped.title, got.title);
        assert_eq!(scoped.time_ms, got.time_ms);
        assert_eq!(got.kind.as_deref(), Some("batch"));
        assert_eq!(got.io, Some(crate::report::FileIo::default()));
        assert!(got.checker.is_none() && got.attachment.is_none());
        assert!(warnings.is_empty(), "rendered MathJax is decoration");
        for (raw, expected) in [
            ("ABC - Name", "Name"),
            ("ABCD - Name", "ABCD - Name"),
            ("No prefix", "No prefix"),
        ] {
            let (got, _) = parse_html(&EDGE.replace("AB - Synthetic Edge λ", raw)).unwrap();
            assert_eq!(got.title.as_deref(), Some(expected));
        }
        for raw in [String::new(), "a".repeat(1025)] {
            let (got, warnings) = parse_html(&EDGE.replace("AB - Synthetic Edge λ", &raw)).unwrap();
            assert!(got.title.is_none());
            assert_eq!(warnings, ["title_unparsed"]);
        }
        let (got, _) =
            parse_html(&EDGE.replace("AB - Synthetic Edge λ", &"a".repeat(1024))).unwrap();
        assert_eq!(got.title.as_ref().unwrap().len(), 1024);
        let (_, warnings) =
            parse_html(&EDGE.replace("n &lt; 10", "absolute error; any valid answer")).unwrap();
        assert_eq!(warnings, ["tolerance_hint", "multiple_answers_hint"]);
    }

    #[test]
    fn exact_samples_and_pairing_boundaries() {
        let (got, _) = parse_html(EDGE).unwrap();
        assert_eq!(
            got.samples,
            vec![[" 7 & λ\n\t8  \n".as_bytes().to_vec(), b"<ok>  \n".to_vec()]]
        );
        let block = "<div class='sample-test'><div class='input'><div class='pre'><span class='text'>a&nbsp;&#13;&#10;<br>b</span></div></div><div class='output'><div class='pre'><span class='text'></span></div></div></div>";
        let page = |samples: &str| {
            format!(
                "<h3 class='title'>Edge</h3><div id='body'></div><div id='tests'>{samples}</div>"
            )
        };
        for count in [0, 1, 64, 65] {
            let result = parse_html(&page(&block.repeat(count)));
            if count == 65 {
                let error = result.unwrap_err();
                assert_eq!(
                    (error.class, error.reason),
                    ("parser_failure", "too_many_samples")
                );
            } else {
                let (got, warnings) = result.unwrap();
                assert_eq!(got.samples.len(), count);
                assert_eq!(
                    warnings,
                    if count == 0 {
                        vec!["no_samples"]
                    } else {
                        vec![]
                    }
                );
                if count != 0 {
                    assert_eq!(got.samples[0], [b"a \n\nb\n".to_vec(), vec![]]);
                }
            }
        }
        for malformed in [
            block.replace("class='output'", "class='other'"),
            block.replace("class='output'", "class='input'"),
            block.replace("class='text'", "class='other'"),
        ] {
            assert_eq!(parse_html(&page(&malformed)).unwrap_err().reason, "pairing");
        }
        for marker in ["body", "tests"] {
            let missing = page("").replace(&format!("id='{marker}'"), "id='missing'");
            let duplicated = format!("{}<div id='{marker}'></div>", page(""));
            for html in [missing, duplicated] {
                let error = parse_html(&html).unwrap_err();
                assert_eq!((error.class, error.reason), ("unrecognized", "markers"));
            }
        }
    }

    #[test]
    fn contest_table_order_title_empty_and_shared_selection() {
        let (got, warnings) = contest_html(LIST).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(got.title.as_deref(), Some("Synthetic Contest λ"));
        assert_eq!(
            got.members
                .iter()
                .map(|m| m.label.as_str())
                .collect::<Vec<_>>(),
            ["B", "A"]
        );
        assert_eq!(got.members[0].problem.identity.to_string(), "matcom:90");
        assert_eq!(
            got.members[0].problem.url,
            "https://matcomgrader.com/problem/90/higher-id/"
        );
        let selected =
            super::super::select_members(&got.members, &["A".into(), "B".into(), "A".into()])
                .unwrap();
        assert_eq!(selected[0].label, "B");
        assert!(super::super::select_members(&got.members, &["C".into()]).is_err());
        let empty = LIST.split_once("<tbody>").unwrap().0.to_owned() + "<tbody></tbody></table>";
        assert!(contest_html(&empty).unwrap().0.members.is_empty());
        assert_eq!(
            contest_html(&LIST.replace("<h3>", "<h2>").replace("</h3>", "</h2>"))
                .unwrap()
                .1,
            ["title_unparsed"]
        );
        assert_eq!(
            contest_html(&format!("{LIST}{LIST}")).unwrap_err().reason,
            "markers"
        );
        assert_eq!(
            contest_html(&LIST.replace("Problem</th>", "Tasks</th>"))
                .unwrap_err()
                .reason,
            "markers"
        );
        for (source, replacement, reason) in [
            (">B</a>", ">abcd</a>", "label"),
            (">B</a>", ">A</a>", "duplicate"),
            (
                "/problem/90/higher-id/",
                "/problem/17/another-slug/",
                "duplicate",
            ),
            (
                "/problem/90/higher-id/",
                "https://other.invalid/problem/90/x/",
                "member",
            ),
            ("/problem/90/higher-id/", "/problem/90/", "member"),
        ] {
            assert_eq!(
                contest_html(&LIST.replace(source, replacement))
                    .unwrap_err()
                    .reason,
                reason
            );
        }
        let rows = |count: usize| {
            (1..=count)
                .map(|i| {
                    let a = char::from(((i - 1) / (26 * 26)) as u8 + b'A');
                    let b = char::from((((i - 1) / 26) % 26) as u8 + b'A');
                    let c = char::from(((i - 1) % 26) as u8 + b'A');
                    format!(
                        "<tr><th><a>{a}{b}{c}</a></th>\
                     <td><a href='/problem/{i}/edge/'>Task</a></td></tr>"
                    )
                })
                .collect::<String>()
        };
        let table = |count| {
            empty.replace(
                "<tbody></tbody>",
                &format!("<tbody>{}</tbody>", rows(count)),
            )
        };
        let (got, _) = contest_html(&table(51)).unwrap();
        assert!(matches!(
            super::super::select_members(&got.members, &[]),
            Err(super::super::SelectionFailure::TooLarge(51))
        ));
        assert_eq!(
            contest_html(&table(10_000)).unwrap().0.members.len(),
            10_000
        );
        assert_eq!(contest_html(&table(10_001)).unwrap_err().reason, "too_many");
    }
}
