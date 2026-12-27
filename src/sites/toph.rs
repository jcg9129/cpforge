//! Toph's server-rendered, UTF-8 problem views and labelled contest lists.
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
    pub const VIEW: Marker = Marker::new("", "", "pview", "");
    pub const CAPTION: Marker = Marker::new("", "", "artifact__caption", "");
    pub const LIMIT: Marker = Marker::new("", "", "pview__limit", "");
    pub const SAMPLE: Marker = Marker::new("", "", "pview__sample", "");
    pub const TASK: Marker = Marker::new("a", "", "plist__name", "");
    pub const TITLE: Marker = Marker::new("h1", "", "", "");
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    let path = url.path().strip_suffix('/').unwrap_or(url.path());
    let parts: Vec<_> = path.split('/').collect();
    let native = |slug: &str| {
        RemoteIdentity::parse(&format!("toph:{slug}")).map_err(|_| fail("unsupported", "url"))
    };
    match parts.as_slice() {
        ["", "p", slug] => {
            let slug = slug.strip_suffix(".html").unwrap_or(slug);
            Ok(Resolved::Problem(ProblemRef {
                identity: native(slug)?,
                url: format!("https://toph.co/p/{slug}"),
                contest: None,
            }))
        }
        ["", "c", slug] | ["", "problems", "contests", slug] => Ok(Resolved::Contest(ContestRef {
            identity: native(slug)?.to_string(),
            url: format!("https://toph.co/problems/contests/{slug}"),
        })),
        _ => Err(fail("unsupported", "url")),
    }
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    if markers::VIEW.find(doc).is_empty()
        && doc
            .elements()
            .any(|e| e.is_tag("title") && collapse(&e.text()) == "Page Not Found | Toph")
        && doc.elements().any(|e| {
            ["h1", "h2", "h3", "h4", "h5", "h6"]
                .iter()
                .any(|tag| e.is_tag(tag))
                && collapse(&e.text()) == "404 Not Found"
        })
    {
        return Err(fail("not_found", ""));
    }
    unique(markers::VIEW, doc)?;
    Ok(())
}

fn title<'a>(headings: impl Iterator<Item = Element<'a>>) -> Option<String> {
    let mut headings = headings;
    let text = collapse(&headings.next()?.text());
    (headings.next().is_none() && !text.is_empty() && text.len() <= 1024).then_some(text)
}

/// A chip is exactly a labelled decimal and unit, with optional unit spacing.
fn limit(doc: &Document, label: &str, units: &[(&str, u64)]) -> Option<i64> {
    let mut chips = markers::LIMIT
        .find(doc)
        .into_iter()
        .filter(|&e| {
            let mut ancestor = Some(e);
            while let Some(node) = ancestor {
                if node.attr("id").as_deref() == Some("mdlFactors") {
                    return false;
                }
                ancestor = node.parent();
            }
            true
        })
        .map(|e| collapse(&e.text()))
        .filter_map(|s| s.strip_prefix(label).map(str::to_owned));
    let value = chips.next()?;
    if chips.next().is_some() {
        return None;
    }
    for &(unit, scale) in units {
        if let Some(number) = value.strip_suffix(unit) {
            let number = number.trim();
            let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
            if whole.is_empty()
                || !whole.bytes().all(|b| b.is_ascii_digit())
                || !fraction.bytes().all(|b| b.is_ascii_digit())
                || (number.contains('.') && fraction.is_empty())
            {
                return None;
            }
            return quantity(&format!("{number} {unit}"), &[(unit, scale)]);
        }
    }
    None
}

/// Keep TeX once per KaTeX expression, excluding rendered math and samples.
fn statement_text(view: Element<'_>) -> String {
    view.text_replacing(|e| {
        if e.has_class("katex") {
            Some(
                e.descendants()
                    .filter(|e| {
                        (e.is_mathml_tag("annotation") || e.is_tag("annotation"))
                            && e.attr("encoding").as_deref() == Some("application/x-tex")
                    })
                    .map(|e| e.text())
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        } else if markers::SAMPLE.matches(e)
            || markers::CAPTION.matches(e)
            || markers::LIMIT.matches(e)
            || e.has_class("pview__samplenotes")
            || e.attr("id").as_deref() == Some("mdlFactors")
            || e.is_tag("script")
            || e.is_tag("style")
        {
            Some(String::new())
        } else {
            None
        }
    })
}

fn samples(view: Element<'_>) -> Result<Vec<[Vec<u8>; 2]>, Failure> {
    let panels: Vec<_> = view
        .descendants()
        .filter(|&e| markers::SAMPLE.matches(e))
        .collect();
    if panels.len() > 64 {
        return Err(fail("parser_failure", "too_many_samples"));
    }
    let mut samples = Vec::with_capacity(panels.len());
    for panel in panels {
        let bad = || fail("parser_failure", "pairing");
        let mut input = None;
        let mut output = None;
        let mut serial: Option<String> = None;
        for pre in panel.descendants().filter(|e| {
            if !e.is_tag("pre") {
                return false;
            }
            let mut ancestor = e.parent();
            while let Some(node) = ancestor {
                if node.has_class("pview__samplenotes") {
                    return false;
                }
                if node.same_node(panel) {
                    break;
                }
                ancestor = node.parent();
            }
            true
        }) {
            let id = pre.attr("id").ok_or_else(bad)?;
            let tail = id.strip_prefix("preSample").ok_or_else(bad)?;
            let (number, slot) = if let Some(number) = tail.strip_suffix("Input") {
                (number, &mut input)
            } else if let Some(number) = tail.strip_suffix("Output") {
                (number, &mut output)
            } else {
                return Err(bad());
            };
            if number.is_empty()
                || !number.bytes().all(|b| b.is_ascii_digit())
                || slot.is_some()
                || serial.as_deref().is_some_and(|s| s != number)
            {
                return Err(bad());
            }
            serial = Some(number.to_owned());
            *slot = Some(canonical_sample(pre)?);
        }
        samples.push([input.ok_or_else(bad)?, output.ok_or_else(bad)?]);
    }
    Ok(samples)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let view = unique(markers::VIEW, doc)?;
    let title = title(
        markers::CAPTION
            .find(doc)
            .into_iter()
            .flat_map(|e| e.descendants())
            .filter(|&e| markers::TITLE.matches(e)),
    );
    let time_ms = limit(doc, "CPU ", &[("s", 1000)]);
    let memory_bytes = limit(
        doc,
        "Memory ",
        &[("MB", 1 << 20), ("GB", 1 << 30), ("KB", 1 << 10)],
    );
    let mut warnings = Vec::new();
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let text = statement_text(view);
    hints(&text, markers::TOLERANCE, markers::MULTIPLE, &mut warnings);
    let text = collapse(&text).to_lowercase();
    let interactive = [
        "this is an interactive problem",
        "this is an interactive task",
    ]
    .iter()
    .any(|phrase| text.contains(phrase));
    let samples = if interactive {
        warnings.push("interactive_samples_skipped".into());
        Vec::new()
    } else {
        let samples = samples(view)?;
        if samples.is_empty() {
            warnings.push("no_samples".into());
        }
        samples
    };
    Ok((
        Box::new(Problem {
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some(if interactive { "interactive" } else { "batch" }.into()),
            time_ms,
            memory_bytes,
            samples,
            checker: None,
            attachment: None,
            fetched_at: String::new(),
            io: Some(crate::report::FileIo::default()),
        }),
        warnings,
    ))
}

pub(crate) fn recognize_contest(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])
}

pub(crate) fn contest(
    doc: &Document,
    reference: &ContestRef,
) -> Result<(ParsedContest, Vec<String>), Failure> {
    recognize_contest(doc)?;
    // Real lists always link their own page (`aria-current=page`), even when
    // there is only one; only a link to another page means more tasks.
    if doc.elements().any(|e| {
        e.is_tag("a")
            && e.attr("href").is_some_and(|s| s.contains("start="))
            && e.attr("aria-current").as_deref() != Some("page")
    }) {
        return Err(fail("parser_failure", "too_many"));
    }
    let mut labels = HashSet::new();
    let mut identities = HashSet::new();
    let mut members = Vec::new();
    for link in markers::TASK.find(doc) {
        if members.len() == 10_000 {
            return Err(fail("parser_failure", "too_many"));
        }
        let text = collapse(&link.text_replacing(|e| e.is_tag("br").then(|| " ".into())));
        let label = text
            .split_once(". ")
            .map(|(label, _)| label)
            .filter(|label| {
                (1..=3).contains(&label.len()) && label.bytes().all(|b| b.is_ascii_uppercase())
            })
            .ok_or_else(|| fail("parser_failure", "label"))?;
        let bad = || fail("parser_failure", "member");
        let href = link.attr("href").ok_or_else(bad)?;
        let slug = href.strip_prefix("/p/").ok_or_else(bad)?;
        let identity = RemoteIdentity::parse(&format!("toph:{slug}")).map_err(|_| bad())?;
        if !labels.insert(label.to_owned()) || !identities.insert(identity.clone()) {
            return Err(fail("parser_failure", "duplicate"));
        }
        members.push(Member {
            title: None,
            label: label.to_owned(),
            problem: ProblemRef {
                identity,
                url: format!("https://toph.co/p/{slug}"),
                contest: None,
            },
        });
    }
    // The real list heading reads `Problems from <contest title>`.
    let title = title(markers::TITLE.find(doc).into_iter()).and_then(|t| {
        let t = t
            .strip_prefix("Problems from ")
            .map(str::to_owned)
            .unwrap_or(t);
        (!t.is_empty()).then_some(t)
    });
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

    const EDGE: &str = include_str!("../../tests/fixtures/sites/toph/limit-spellings/body-0.html");
    const LIST: &str = include_str!("../../tests/fixtures/sites/toph/contest-three/body-0.html");

    fn problem(source: &str) -> (Box<Problem>, Vec<String>) {
        let Resolved::Problem(reference) =
            super::super::resolve("https://toph.co/p/synthetic-edge").unwrap()
        else {
            panic!("problem")
        };
        parse(
            &Document::parse(source.as_bytes(), None).unwrap(),
            &reference,
        )
        .unwrap()
    }

    fn list(source: &str) -> Result<(ParsedContest, Vec<String>), Failure> {
        let Resolved::Contest(reference) =
            super::super::resolve("https://toph.co/c/synthetic-contest").unwrap()
        else {
            panic!("contest")
        };
        contest(
            &Document::parse(source.as_bytes(), None).unwrap(),
            &reference,
        )
    }

    #[test]
    fn identity_boundaries_aliases_and_robots_allowlist() {
        for slug in ["a".to_owned(), "0-a9".to_owned(), "z".repeat(59)] {
            let identity = RemoteIdentity::parse(&format!("toph:{slug}")).unwrap();
            assert_eq!(identity.directory().as_str(), format!("toph-{slug}"));
            assert_eq!(
                crate::workspace::layout::key_identity(identity.directory().as_str()).unwrap(),
                crate::names::ProblemIdentity::Remote(identity.clone())
            );
            assert!(crate::names::ContestIdentity::parse(&identity.to_string()).is_ok());
            for host in ["toph.co", "www.toph.co"] {
                for suffix in ["", "/", ".html", ".html/?statement=bn#example"] {
                    let Resolved::Problem(p) =
                        super::super::resolve(&format!("http://{host}/p/{slug}{suffix}")).unwrap()
                    else {
                        panic!("problem")
                    };
                    assert_eq!(p.identity, identity);
                    assert_eq!(p.url, format!("https://toph.co/p/{slug}"));
                }
            }
            for prefix in ["c", "problems/contests"] {
                let Resolved::Contest(c) =
                    super::super::resolve(&format!("https://www.toph.co/{prefix}/{slug}/"))
                        .unwrap()
                else {
                    panic!("contest")
                };
                assert_eq!(c.identity, identity.to_string());
                assert_eq!(c.url, format!("https://toph.co/problems/contests/{slug}"));
            }
        }
        for slug in [
            "".to_owned(),
            "A".into(),
            "a_b".into(),
            "a--b".into(),
            "-a".into(),
            "a-".into(),
            "a".repeat(60),
        ] {
            assert!(RemoteIdentity::parse(&format!("toph:{slug}")).is_err());
            for prefix in ["p", "c", "problems/contests"] {
                assert!(
                    super::super::resolve(&format!("https://toph.co/{prefix}/{slug}")).is_err()
                );
            }
        }
        for path in [
            "/_",
            "/_/anything",
            "/api",
            "/arena",
            "/authorize",
            "/contests/training",
            "/login/",
            "/s/",
            "/search",
            "/settings",
            "/p/a/submit",
            "/p/a//",
            "/",
            "/c/a.html",
            "/p/a%2Db",
        ] {
            let error = super::super::resolve(&format!("https://toph.co{path}")).unwrap_err();
            assert_eq!((error.class, error.reason), ("unsupported", "url"));
        }
        for url in [
            "https://toph.co.evil.invalid/p/a",
            "https://sub.toph.co/p/a",
            "https://toph.co:444/p/a",
        ] {
            assert!(super::super::resolve(url).is_err());
        }
    }

    #[test]
    fn limits_title_and_hint_text_are_independent() {
        for (cpu, memory, ms, bytes) in [
            ("0.5s", "1 GB", 500, 1 << 30),
            ("3 s", "512MB", 3000, 512 << 20),
            ("1.25s", "64 KB", 1250, 64 << 10),
        ] {
            let (p, warnings) = problem(&EDGE.replace("3 s", cpu).replace("512MB", memory));
            assert_eq!(p.time_ms, Some(ms));
            assert_eq!(p.memory_bytes, Some(bytes));
            assert_eq!(p.io, Some(crate::report::FileIo::default()));
            assert!(warnings.is_empty());
        }
        for value in [
            "",
            "0s",
            "-1s",
            "3.s",
            "3 seconds",
            "3s extra",
            "999999999999999999999s",
        ] {
            let (p, warnings) = problem(&EDGE.replace("3 s", value));
            assert_eq!(p.time_ms, None);
            assert_eq!(warnings, ["limits_unparsed{time_ms}"]);
        }
        let (p, warnings) = problem(&EDGE.replace("Synthetic Edge", ""));
        assert!(p.title.is_none());
        assert_eq!(warnings, ["title_unparsed"]);
        let (p, warnings) = problem(&EDGE.replace("Synthetic Edge", &"a".repeat(1025)));
        assert!(p.title.is_none());
        assert_eq!(warnings, ["title_unparsed"]);
        let (_, warnings) = problem(&EDGE.replace("CPU 999s Memory 999 GB", "<span class='pview__limit'>CPU 999s</span><span class='pview__limit'>Memory 999 GB</span>"));
        assert!(warnings.is_empty());
        let math = "<span class='katex'><span class='katex-mathml'><math><semantics><mtext>This is an interactive problem. Print any.</mtext><annotation encoding='application/x-tex'>absolute error</annotation></semantics></math></span><span class='katex-html'>multiple valid answers</span></span>";
        let (p, warnings) = problem(&EDGE.replace("Read the value λ.", math));
        assert_eq!(p.kind.as_deref(), Some("batch"));
        assert_eq!(warnings, ["tolerance_hint"]);
        let (p, warnings) = problem(
            &EDGE
                .replace("Read the value λ.", "This is an interactive problem.")
                .replace("preSample1Output", "broken"),
        );
        assert_eq!(p.kind.as_deref(), Some("interactive"));
        assert!(p.samples.is_empty());
        assert_eq!(warnings, ["interactive_samples_skipped"]);
    }

    #[test]
    fn sample_bound_pairing_and_empty_view() {
        let doc = Document::parse(EDGE.as_bytes(), None).unwrap();
        let view = unique(markers::VIEW, &doc).unwrap();
        assert_eq!(
            samples(view).unwrap(),
            [[" 7 & λ\n\t8  \n".as_bytes().to_vec(), b"<ok>  \n".to_vec()]]
        );
        assert_eq!(
            problem(&EDGE.replace(
                "Print any valid answer. Absolute error.",
                "<pre>Print any valid answer. Absolute error.</pre>"
            ))
            .0
            .samples
            .len(),
            1
        );
        assert_eq!(
            problem("<div class='pview'></div>").1,
            [
                "title_unparsed",
                "limits_unparsed{time_ms}",
                "limits_unparsed{memory_bytes}",
                "no_samples"
            ]
        );
        let panel = "<div class='pview__sample'><pre id='preSample9Input'></pre><pre id='preSample9Output'></pre></div>";
        for (count, ok) in [(64, true), (65, false)] {
            let doc = Document::parse(
                format!("<div class='pview'>{}</div>", panel.repeat(count)).as_bytes(),
                None,
            )
            .unwrap();
            let got = samples(unique(markers::VIEW, &doc).unwrap());
            if ok {
                assert_eq!(got.unwrap().len(), count);
            } else {
                assert_eq!(got.unwrap_err().reason, "too_many_samples");
            }
        }
    }

    #[test]
    fn contest_labels_duplicates_empty_and_shared_bound() {
        assert_eq!(
            list(&LIST.replace(".\n", ".<br>")).unwrap().0.members.len(),
            3
        );
        for label in ["a", "A1", "ABCD", "1", ""] {
            assert_eq!(
                list(&LIST.replace("A.\n", &format!("{label}.\n")))
                    .unwrap_err()
                    .reason,
                "label"
            );
        }
        assert_eq!(
            list(&LIST.replace("B.\n", "A.\n")).unwrap_err().reason,
            "duplicate"
        );
        assert_eq!(
            list(&LIST.replace("/p/two", "/p/one")).unwrap_err().reason,
            "duplicate"
        );
        assert!(list("<h1>Empty Contest</h1>").unwrap().0.members.is_empty());
        let (empty, warnings) = list("").unwrap();
        assert!(empty.members.is_empty());
        assert_eq!(warnings, ["title_unparsed"]);
        let mut source = String::from("<h1>Large Contest</h1><table>");
        for i in 0..51u8 {
            let label = format!("{}{}", char::from(b'A' + i / 26), char::from(b'A' + i % 26));
            source.push_str(&format!(
                "<tr><td><a class='plist__name' href='/p/task-{i}'>{label}. Task</a></td></tr>"
            ));
        }
        source.push_str("</table>");
        let members = list(&source).unwrap().0.members;
        assert!(matches!(
            super::super::select_members(&members, &[]),
            Err(super::super::SelectionFailure::TooLarge(51))
        ));
        assert_eq!(
            super::super::select_members(&members, &["AA".into()])
                .unwrap()
                .len(),
            1
        );
    }
}
