use crate::http::body::DECODED_CAP;

use super::{Document, ParseFailure, canonical_sample};

fn extract(source: &str) -> Vec<u8> {
    // A complete synthetic task page; the adapter will locate the sample
    // element in its statement container before calling canonical_sample.
    let page = format!(
        "<!doctype html><html><head><title>Example</title></head><body>\
         <p>Time Limit: 2 sec / Memory Limit: 1024 MiB</p>\
         <main id=task-statement><section><h3>Sample Input 1</h3>{source}</section>\
         </main></body></html>"
    );
    let document = Document::parse(page.as_bytes(), None).unwrap();
    let sample = document
        .elements()
        .find(|element| element.is_tag("pre"))
        .unwrap();
    canonical_sample(sample).unwrap()
}

#[test]
fn golden_byte_table() {
    let rows: &[(&str, &str, &[u8])] = &[
        ("SI-6.01", "<pre>1 2\n</pre>", b"1 2\n"),
        ("SI-6.02", "<pre>\n1 2\n</pre>", b"1 2\n"),
        ("SI-6.03", "<pre>\n\n1\n</pre>", b"\n1\n"),
        ("SI-6.04", "<pre>1 2</pre>", b"1 2\n"),
        ("SI-6.05", "<pre>1\n\n</pre>", b"1\n\n"),
        (
            "SI-6.06",
            "<pre>a&lt;b&amp;c&#x41;&#66;&nbsp;d</pre>",
            b"a<b&cAB d\n",
        ),
        ("SI-6.07", "<pre>1<br>2<br/>3</pre>", b"1\n2\n3\n"),
        ("SI-6.08", "<pre>1\r\n2\r3</pre>", b"1\n2\n3\n"),
        ("SI-6.09", "<pre>1&#13;&#10;2&#13;3</pre>", b"1\n2\n3\n"),
        ("SI-6.10", "<pre>1 \n2\t </pre>", b"1 \n2\t \n"),
        ("SI-6.11", "<pre>é</pre>", b"\xc3\xa9\n"),
        ("SI-6.12", "<pre>1\u{a0}2</pre>", b"1 2\n"),
        ("SI-6.13 empty", "<pre></pre>", b""),
        ("SI-6.13 LF", "<pre>\n</pre>", b""),
        ("SI-6.14", "<pre> </pre>", b" \n"),
        (
            "SI-6.15",
            "<pre><var>N</var> <span>3</span></pre>",
            b"N 3\n",
        ),
        ("SI-6.16", "<pre>1<!-- c -->2</pre>", b"12\n"),
        ("SI-6.17", "<pre>&#0;</pre>", b"\xef\xbf\xbd\n"),
    ];
    for &(name, source, expected) in rows {
        assert_eq!(extract(source), expected, "{name}");
    }
}

#[test]
fn sample_boundaries_and_entities() {
    let rows: &[(&str, &[u8])] = &[
        ("<pre>\r\n</pre>", b""),
        ("<pre>\r</pre>", b""),
        ("<pre>\n\n</pre>", b"\n"),
        ("<pre>\n \t\r\n </pre>", b" \t\n \n"),
        ("<pre><br></pre>", b"\n"),
        ("<pre><br><br/></pre>", b"\n\n"),
        ("<pre>\n<br>\n</pre>", b"\n\n"),
        ("<pre>1\r\n2\n3\r4\r\r\n5</pre>", b"1\n2\n3\n4\n\n5\n"),
        ("<pre>&#13;&#10;1</pre>", b"\n1\n"),
        ("<pre>&#10;1</pre>", b"1\n"),
        ("<pre>1&#13;<span></span>&#10;2</pre>", b"1\n2\n"),
        ("<pre>1&#13;<!-- c -->&#10;2</pre>", b"1\n2\n"),
        ("<pre>1&#13;<br>2</pre>", b"1\n2\n"),
        ("<pre>1&#13;&#13;&#10;2</pre>", b"1\n\n2\n"),
        (
            "<pre>&#65;&#x42;&#X43;&lt;&gt;&amp;&quot;&apos;</pre>",
            b"ABC<>&\"'\n",
        ),
        ("<pre>&amp;lt;</pre>", b"&lt;\n"),
        ("<pre>&NotEqualTilde;</pre>", "\u{2242}\u{338}\n".as_bytes()),
        ("<pre>&#160;&#xA0;&nbsp;\u{a0}</pre>", b"    \n"),
        ("<pre>\u{2003}\t </pre>", "\u{2003}\t \n".as_bytes()),
        ("<pre>&#x1f600;</pre>", "😀\n".as_bytes()),
        (
            "<pre>&#x110000;&#xD800;</pre>",
            "\u{fffd}\u{fffd}\n".as_bytes(),
        ),
        ("<pre><!-- c -->\n1</pre>", b"\n1\n"),
        ("<pre><span>\n1</span></pre>", b"\n1\n"),
        ("<pre> \n</pre>", b" \n"),
        ("<pre>\n\n1\n\n\n</pre>", b"\n1\n\n\n"),
    ];
    for &(source, expected) in rows {
        assert_eq!(extract(source), expected, "{source:?}");
    }
}

#[test]
fn invalid_utf8_anywhere_is_a_classified_failure() {
    let page = b"<!doctype html><title>Task</title><main><pre>1</pre></main>";
    for position in [0, 23, page.len()] {
        let mut body = page.to_vec();
        body.insert(position, 0xff);
        let failure = Document::parse(&body, None).unwrap_err();
        assert_eq!(failure, ParseFailure::Utf8, "outside sample at {position}");
        assert_eq!(
            (failure.class(), failure.reason()),
            ("parser_failure", "utf8")
        );
    }
    for invalid in [b"\xc0\xaf".as_slice(), b"\xed\xa0\x80", b"\xf0\x9f\x98"] {
        let mut body = b"<pre>before ".to_vec();
        body.extend_from_slice(invalid);
        body.extend_from_slice(b" after</pre>");
        assert_eq!(
            Document::parse(&body, None).unwrap_err(),
            ParseFailure::Utf8
        );
    }
    for sample in [b"\xff12".as_slice(), b"1\xff2", b"12\xff"] {
        let mut body = b"<pre>".to_vec();
        body.extend_from_slice(sample);
        body.extend_from_slice(b"</pre>");
        assert_eq!(
            Document::parse(&body, None).unwrap_err(),
            ParseFailure::Utf8
        );
    }
    // Truncated sequences right at EOF must not pass through a lossy decoder.
    let mut body = page.to_vec();
    body.extend_from_slice(b"\xe2\x82");
    assert_eq!(
        Document::parse(&body, None).unwrap_err(),
        ParseFailure::Utf8
    );
    drop(body.splice(..0, [0xef, 0xbb, 0xbf]));
    assert_eq!(
        Document::parse(&body, Some("text/html; charset=latin1")).unwrap_err(),
        ParseFailure::Utf8
    );
}

#[test]
fn bom_charset_labels_and_precedence() {
    let page = b"<meta charset=windows-1252><pre>1</pre>";
    for content_type in [None, Some("text/html; charset=iso-8859-1")] {
        assert_eq!(
            Document::parse(page, content_type).unwrap_err(),
            ParseFailure::UnsupportedCharset
        );
    }
    let failure = ParseFailure::UnsupportedCharset;
    assert_eq!(
        (failure.class(), failure.reason()),
        ("unsupported", "charset")
    );
    for label in [
        "utf-8",
        "UTF8",
        "unicode-1-1-utf-8",
        "unicode11utf8",
        "unicode20utf8",
        "X-UNICODE20UTF8",
    ] {
        for header in [
            format!("text/html; charset={label}"),
            format!("text/html; CHARSET=\" {label} \""),
        ] {
            let document = Document::parse(page, Some(&header)).unwrap();
            let sample = document
                .elements()
                .find(|element| element.is_tag("pre"))
                .unwrap();
            assert_eq!(canonical_sample(sample).unwrap(), b"1\n");
        }
        let meta = format!("<meta charset='{label}'><pre>1</pre>");
        assert!(Document::parse(meta.as_bytes(), None).is_ok());
    }
    for header in [None, Some("text/html; charset=windows-1252")] {
        let mut body = vec![0xef, 0xbb, 0xbf];
        body.extend_from_slice(page);
        let document = Document::parse(&body, header).unwrap();
        let sample = document
            .elements()
            .find(|element| element.is_tag("pre"))
            .unwrap();
        assert_eq!(canonical_sample(sample).unwrap(), b"1\n");
    }
    // A BOM is only stripped at the very start of the document.
    assert_eq!(extract("<pre>\u{feff}1</pre>"), "\u{feff}1\n".as_bytes());
    assert!(Document::parse(b"<pre></pre>", Some("text/html")).is_ok());
    assert!(Document::parse(b"", None).is_ok());
}

#[test]
fn meta_charset_prescan_and_parameter_parsing() {
    for meta in [
        "<META HTTP-EQUIV='Content-Type' CONTENT='text/html; charset=windows-1252'>",
        "<meta content='text/html; charset=windows-1252' http-equiv=content-type>",
        "<meta charset=windows-1252>",
    ] {
        assert_eq!(
            Document::parse(meta.as_bytes(), None).unwrap_err(),
            ParseFailure::UnsupportedCharset
        );
        assert!(Document::parse(meta.as_bytes(), Some("text/html; charset=utf-8")).is_ok());
        let mut at_boundary = " ".repeat(1024 - meta.len());
        at_boundary.push_str(meta);
        assert_eq!(
            Document::parse(at_boundary.as_bytes(), None).unwrap_err(),
            ParseFailure::UnsupportedCharset
        );
        let beyond_boundary = format!(" {at_boundary}");
        assert!(Document::parse(beyond_boundary.as_bytes(), None).is_ok());
    }
    assert_eq!(
        Document::parse(b"<template><meta charset=windows-1252></template>", None).unwrap_err(),
        ParseFailure::UnsupportedCharset
    );
    for source in [
        "<!-- <meta charset=windows-1252> --><pre>1</pre>",
        "<meta content='text/html; charset=windows-1252'><pre>1</pre>",
        "<meta http-equiv=other content='text/html; charset=windows-1252'><pre>1</pre>",
    ] {
        assert!(Document::parse(source.as_bytes(), None).is_ok(), "{source}");
    }
    for header in [
        "text/html; boundary=\"x;charset=windows-1252\"; charset=UTF-8",
        "text/html; ignored; charset='utf8'",
        "text/html; foo=bar; charset = utf-8; other=unused",
    ] {
        assert!(
            Document::parse(b"<pre>1</pre>", Some(header)).is_ok(),
            "{header}"
        );
    }
    let mut split_codepoint = " ".repeat(1023);
    split_codepoint.push_str("é<meta charset=windows-1252><pre>1</pre>");
    assert!(Document::parse(split_codepoint.as_bytes(), None).is_ok());
}

#[test]
fn dom_lookup_uses_tags_attributes_class_tokens_and_siblings() {
    let document = Document::parse(
        br#"<!doctype html><div id="task-statement" class="lang-en sample-other">
        <h3 data-kind="input&amp;value">Sample Input 1</h3> text <!-- gap --> <pre>1</pre>
        <h3>Sample Output 1</h3><pre>2</pre></div>"#,
        None,
    )
    .unwrap();
    let statement = document
        .elements()
        .find(|element| element.attr("id").as_deref() == Some("task-statement"))
        .unwrap();
    assert!(statement.is_tag("div"));
    assert!(statement.has_class("lang-en"));
    assert!(!statement.has_class("lang"));
    assert!(!statement.has_class("sample"));
    assert!(!statement.has_class("LANG-EN"));
    assert!(!statement.has_class(""));
    assert_eq!(statement.children().count(), 4);
    assert_eq!(
        statement
            .descendants()
            .filter(|element| element.is_tag("pre"))
            .count(),
        2
    );
    let heading = statement.children().next().unwrap();
    assert_eq!(heading.attr("data-kind").as_deref(), Some("input&value"));
    assert_eq!(heading.text(), "Sample Input 1");
    assert!(heading.parent().unwrap().same_node(statement));
    let sample = heading.next_element_sibling().unwrap();
    assert!(sample.is_tag("pre"));
    assert_eq!(canonical_sample(sample).unwrap(), b"1\n");
    let output = sample
        .next_element_sibling()
        .unwrap()
        .next_element_sibling()
        .unwrap();
    assert_eq!(canonical_sample(output).unwrap(), b"2\n");
    assert!(output.next_element_sibling().is_none());

    let document = Document::parse(
        b"<div class='a\tb\nc\x0cd\re f&#11;g h&nbsp;i'></div>",
        None,
    )
    .unwrap();
    let element = document
        .elements()
        .find(|element| element.is_tag("div"))
        .unwrap();
    for class in ["a", "b", "c", "d", "e", "f\u{b}g", "h\u{a0}i"] {
        assert!(element.has_class(class), "{class:?}");
    }
    for class in ["f", "g", "h", "i"] {
        assert!(!element.has_class(class), "{class:?}");
    }
}

#[test]
fn dom_text_exclusion_prunes_entire_subtrees_and_preserves_surrounding_text() {
    let document = Document::parse(
        br#"<span class="h2">A - <em>Editorial</em> <span>Matrix<a href="/notes"><b>Editorial</b></a> Tail</span><a href="/help">Help</a> End</span>"#,
        None,
    )
    .unwrap();
    let title = document
        .elements()
        .find(|element| element.has_class("h2"))
        .unwrap();
    assert_eq!(title.text(), "A - Editorial MatrixEditorial TailHelp End");
    assert_eq!(
        title.text_excluding(|element| element.is_tag("a")),
        "A - Editorial Matrix Tail End"
    );
}

#[test]
fn html5_tree_recovery_templates_and_namespaces() {
    let rows: &[(&str, &[u8])] = &[
        ("<div id=sample><b>1<i>2</b>3</i>4</div>", b"1234\n"),
        (
            "<div id=sample><table>a<tr><td>b</td></tr>c</table></div>",
            b"acb\n",
        ),
        (
            "<div id=sample>A<template><pre>hidden</pre></template>B</div>",
            b"AB\n",
        ),
        ("<div id=sample>A<svg><br/></svg>B</div>", b"A\nB\n"),
        (
            "<div id=sample><svg><text>é</text></svg></div>",
            "é\n".as_bytes(),
        ),
    ];
    for &(source, expected) in rows {
        let document = Document::parse(source.as_bytes(), None).unwrap();
        let sample = document
            .elements()
            .find(|element| element.attr("id").as_deref() == Some("sample"))
            .unwrap();
        assert_eq!(canonical_sample(sample).unwrap(), expected, "{source}");
        assert!(!document.elements().any(|element| element.is_tag("pre")));
    }
}

#[test]
fn deep_documents_walk_and_drop_without_recursive_links() {
    let source = format!(
        "{}<pre>1</pre>{}",
        "<div>".repeat(2048),
        "</div>".repeat(2048)
    );
    assert_eq!(extract(&source), b"1\n");
}

#[test]
fn canonical_size_bound_includes_the_appended_lf() {
    for (text_len, trailing_lf, accepted) in [
        (DECODED_CAP - 1, false, true),
        (DECODED_CAP, false, false),
        (DECODED_CAP - 1, true, true),
        (DECODED_CAP, true, false),
    ] {
        let source = format!(
            "<pre>{}{}</pre>",
            "x".repeat(text_len),
            if trailing_lf { "\n" } else { "" }
        );
        let document = Document::parse(source.as_bytes(), None).unwrap();
        let sample = document
            .elements()
            .find(|element| element.is_tag("pre"))
            .unwrap();
        let result = canonical_sample(sample);
        if accepted {
            let bytes = result.unwrap();
            assert_eq!(bytes.len(), DECODED_CAP);
            assert_eq!(bytes.last(), Some(&b'\n'));
        } else {
            let failure = result.unwrap_err();
            assert_eq!(failure, ParseFailure::SampleTooLarge);
            assert_eq!(failure.class(), "parser_failure");
        }
    }
}

#[test]
fn cses_contest_resolution_and_page_identity() {
    use super::{Resolved, adapter::Page, resolve};
    use crate::http::dispatcher::Policy;
    for url in [
        "http://cses.fi/510/?x=y#z",
        "https://cses.fi/510/list/",
        "https://cses.fi/510/list",
    ] {
        let Resolved::Contest(c) = resolve(url).unwrap() else {
            panic!("contest")
        };
        assert_eq!(c.identity, "cses:510");
        assert_eq!(c.url, "https://cses.fi/510/list/");
        let page = Page::Contest(&c);
        for target in ["https://cses.fi/510/", "https://cses.fi/510/list/"] {
            page.redirect(&reqwest::Url::parse(target).unwrap())
                .unwrap();
        }
        for target in ["https://cses.fi/511/list/", "https://cses.fi/510/task/A"] {
            let error = page
                .redirect(&reqwest::Url::parse(target).unwrap())
                .unwrap_err();
            assert_eq!((error.class, error.reason), ("unrecognized", "redirect"));
        }
    }
    for label in ["A", "B2", "AB09"] {
        let Resolved::Problem(p) =
            resolve(&format!("http://cses.fi/510/task/{label}/?x#z")).unwrap()
        else {
            panic!("task")
        };
        assert_eq!(
            p.identity.to_string(),
            format!("cses:510-{}", label.to_ascii_lowercase())
        );
        assert_eq!(p.url, format!("https://cses.fi/510/task/{label}"));
        assert_eq!(p.contest.as_deref(), Some("510"));
        let page = Page::Problem(&p);
        page.redirect(&reqwest::Url::parse(&p.url).unwrap())
            .unwrap();
        for target in [
            "https://cses.fi/511/task/A",
            "https://cses.fi/510/task/C",
            "https://cses.fi/problemset/task/510",
        ] {
            assert_eq!(
                page.redirect(&reqwest::Url::parse(target).unwrap())
                    .unwrap_err()
                    .class,
                "unrecognized"
            );
        }
    }
    for path in [
        "/510/task/a",
        "/510/task/Ab",
        "/510/task/ABCDE",
        "/510/task/1",
        "/510/text/1/",
        "/510/scores",
        "/510/messages",
        "/510/stats",
        "/510/other",
        "/0/list",
        "/0510/list",
        "/12345678/list",
        "/problemset/task/510-a",
    ] {
        assert_eq!(
            resolve(&format!("https://cses.fi{path}"))
                .unwrap_err()
                .class,
            "unsupported",
            "{path}"
        );
    }
    for path in ["/boi/", "/ceoi/list", "/dt/1", "/contests", "/courses"] {
        let failure = resolve(&format!("https://cses.fi{path}")).unwrap_err();
        assert_eq!(
            (failure.class, failure.reason),
            ("unsupported", "collection")
        );
        assert!(
            failure
                .into_error()
                .to_string()
                .contains("open one of its numbered contests instead")
        );
    }
}

#[test]
fn cses_contest_enumeration_limit() {
    use std::fmt::Write as _;
    let super::Resolved::Contest(reference) = super::resolve("https://cses.fi/510").unwrap() else {
        panic!("contest")
    };
    let mut source = String::from(
        "<div class='title-block'><h1>Contest</h1></div><div class='content'><h2>Tasks</h2><ul class='task-list contest'>",
    );
    for i in 0..10_000 {
        let first = char::from(b'A' + (i / 1000) as u8);
        let label = format!("{first}{:03}", i % 1000);
        write!(
            source,
            "<li class='task'><b>{label}</b><a href='/510/task/{label}'> Title</a></li>"
        )
        .unwrap();
    }
    let doc = Document::parse(source.as_bytes(), None).unwrap();
    super::cses::recognize_contest(&doc).unwrap();
    assert_eq!(
        super::cses::contest(&doc, &reference)
            .unwrap()
            .0
            .members
            .len(),
        10_000
    );
    source.push_str(
        "<li class='task'><b>K000</b><a href='/510/task/K000'> Title</a></li></ul></div>",
    );
    let doc = Document::parse(source.as_bytes(), None).unwrap();
    let error = super::cses::contest(&doc, &reference).unwrap_err();
    assert_eq!((error.class, error.reason), ("parser_failure", "too_many"));
}

/// C42: every registered adapter needs an explicit saved-page decision.
#[test]
fn saved_page_support_covers_every_registered_site() {
    let supported = [
        "atcoder",
        "cses",
        "codeforces",
        "kattis",
        "yukicoder",
        "dmoj",
        "timus",
        "poj",
        "hackerearth",
        "hackerrank",
        "algotester",
        "infoarena",
        "dotcpp",
        "koistudy",
        "ecnu",
        "aceptaelreto",
        "jutge",
        "laptrinhonline",
        "mcpt",
        "husc",
        "projecteuler",
        "usaco",
        "luogu",
        "quera",
        "boj",
        "spoj",
        "tioj",
        "ntucpc",
        "nthu",
        "acmp",
        "toph",
        "matcom",
        "nzoi",
    ];
    let unsupported = [
        "librarychecker",
        "aoj",
        "qoj",
        "ucup",
        "uoj",
        "szkopul",
        "loj",
        "ojuz",
        "eolymp",
        "codechef",
        "zerojudge",
        "informatics",
    ];
    let no_parser = [
        "csacademy",
        "hackercup",
        "codejam",
        "kickstart",
        "hdu",
        "vnoj",
        "lightoj",
        "uva",
        "livearchive",
    ];
    let decisions: std::collections::BTreeSet<_> = supported
        .iter()
        .chain(&unsupported)
        .chain(&no_parser)
        .copied()
        .collect();
    assert_eq!(decisions, crate::names::SITES.iter().copied().collect());
    for site in decisions {
        let native = match site {
            "timus" | "hdu" | "poj" => "1000",
            "aceptaelreto" => "100",
            "jutge" => "P10047",
            "dotcpp" => "1000",
            "luogu" => "P1",
            "csacademy" => "a.b",
            "hackercup" => "2026.round.a",
            "codejam" | "kickstart" => "0000000000000001.0000000000000002",
            "zerojudge" => "a001",
            _ => "1",
        };
        let reference = super::ProblemRef {
            identity: crate::names::RemoteIdentity::parse(&format!("{site}:{native}")).unwrap(),
            url: String::new(),
            contest: None,
        };
        let got = super::supports_from_html(&reference);
        if supported.contains(&site) {
            assert!(got.is_ok(), "{site}");
        } else {
            let failure = got.unwrap_err();
            assert_eq!(failure.class, "unsupported");
            assert_eq!(
                failure.reason,
                if no_parser.contains(&site) {
                    "no_parser"
                } else {
                    "from_html"
                }
            );
        }
    }
    let super::Resolved::Problem(edu) = super::resolve(
        "https://codeforces.com/edu/course/2/lesson/1/1/practice/contest/100000/problem/A",
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(
        super::supports_from_html(&edu).unwrap_err().reason,
        "no_parser"
    );
}

#[test]
fn quera_recognized_forms_and_rejected_paths() {
    for input in [
        "http://www.quera.org/problemset/368743/?x=1#submit",
        "https://quera.org/problemset/368743",
    ] {
        let super::Resolved::Problem(reference) = super::resolve(input).unwrap() else {
            panic!("expected a problem");
        };
        assert_eq!(reference.identity.to_string(), "quera:368743");
        assert_eq!(reference.url, "https://quera.org/problemset/368743");
    }
    for (path, reason) in [
        ("/contest/42/problemset/1", "contest_no_parser"),
        ("/dashboard/", "url"),
        ("/billing/", "url"),
        ("/accounts/", "url"),
        ("/employer/", "url"),
        ("/course/", "url"),
        ("/r/", "url"),
        ("/college/campaign/", "url"),
        ("/problemset/0", "url"),
        ("/problemset/01", "url"),
        ("/problemset/1000000000", "url"),
    ] {
        let error = super::resolve(&format!("https://quera.org{path}")).unwrap_err();
        assert_eq!((error.class, error.reason), ("unsupported", reason));
    }
}

#[test]
fn mcpt_resolves_aliases_and_exact_code_bounds() {
    use super::{Resolved, resolve};
    for code in ["0".to_owned(), "09abc".to_owned(), "z".repeat(32)] {
        for origin in [
            "http://mcpt.ca",
            "https://mcpt.ca",
            "http://www.mcpt.ca",
            "https://www.mcpt.ca",
        ] {
            let Resolved::Problem(reference) =
                resolve(&format!("{origin}/problem/{code}/?x=1#y")).unwrap()
            else {
                panic!("expected a problem");
            };
            assert_eq!(reference.identity.to_string(), format!("mcpt:{code}"));
            assert_eq!(
                reference.identity.directory().as_str(),
                format!("mcpt-{code}")
            );
            assert_eq!(reference.url, format!("https://mcpt.ca/problem/{code}"));
            assert!(reference.contest.is_none());
        }
    }
}

#[test]
fn saved_mcpt_identity_ignores_empty_hosts_but_checks_valid_advertisements() {
    use super::adapter::saved_identity;
    for (metadata, mismatch) in [
        ("<link rel=canonical href='https:///problem/sum1'>", false),
        (
            "<meta property='og:url' content='https:///problem/sum1'>",
            false,
        ),
        (
            "<link rel=canonical href='https:///problem/sum1'><meta property='og:url' content='https:///problem/sum1'>",
            false,
        ),
        (
            "<link rel=canonical href='https:///problem/sum1'><meta property='og:url' content='https://mcpt.ca/problem/sum1'>",
            false,
        ),
        (
            "<link rel=canonical href='https:///problem/sum1'><meta property='og:url' content='https://mcpt.ca/problem/other'>",
            true,
        ),
        (
            "<link rel=canonical href='https://mcpt.ca/problem/other'>",
            true,
        ),
        (
            "<link rel=canonical href='https://mcpt.ca/problem/sum1'><meta property='og:url' content='https://mcpt.ca/problem/other'>",
            false,
        ),
    ] {
        let doc = Document::parse(metadata.as_bytes(), None).unwrap();
        let result = saved_identity(&doc, "https://mcpt.ca/problem/sum1");
        if mismatch {
            let failure = result.unwrap_err();
            assert_eq!(
                (failure.class, failure.reason),
                ("unrecognized", "redirect")
            );
        } else {
            result.unwrap();
        }
    }
}
