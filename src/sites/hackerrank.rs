//! HackerRank practice challenges embedded in percent-encoded initialData.
use super::{
    Document, Problem, ProblemRef,
    adapter::{Marker, classify, collapse, fail, hints, unique},
    canonical_sample,
};
use crate::http::Failure;
use serde_json::Value;
use std::sync::LazyLock;

pub mod markers {
    use super::Marker;
    pub const INPUT: Marker = Marker::new("", "", "challenge_sample_input", "");
    pub const OUTPUT: Marker = Marker::new("", "", "challenge_sample_output", "");
    pub const PRE: Marker = Marker::new("pre", "", "", "");
    pub const NOT_FOUND: Marker = Marker::new("", "", "pagenotfound-page", "");
    pub const LOGIN_PATHS: &[&str] = &["/auth/login", "/login"];
    pub const TABLE_HEADER: &str = r"^STDIN\s+Function\s*$";
    pub const ASSIGNMENT: &str = r"^\s*[A-Za-z_][A-Za-z0-9_]*\s*=";
    pub const DATA: Marker = Marker::new("script", "initialData", "", "");
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

// The existing URL form decoder is lossy and turns + into space. initialData
// instead needs strict UTF-8 percent decoding, preserving literal plus signs.
fn decoded(text: &str) -> Option<String> {
    let mut bytes = text.bytes();
    let mut out = Vec::with_capacity(text.len());
    while let Some(byte) = bytes.next() {
        out.push(if byte == b'%' {
            let hi = char::from(bytes.next()?).to_digit(16)?;
            let lo = char::from(bytes.next()?).to_digit(16)?;
            (hi * 16 + lo) as u8
        } else {
            byte
        });
    }
    String::from_utf8(out).ok()
}

fn detail(doc: &Document, native: &str) -> Result<Value, Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    let text = unique(markers::DATA, doc)?.text();
    let text = decoded(&text).ok_or_else(|| fail("unrecognized", "markers"))?;
    let data: Value = serde_json::from_str(&text).map_err(|_| fail("unrecognized", "markers"))?;
    let challenges = data["community"]["challenges"]["challenge"]
        .as_object()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    let Some(challenge) = challenges.get(&format!("master/{native}")) else {
        return Err(if doc.elements().any(|e| markers::NOT_FOUND.matches(e)) {
            fail("not_found", "")
        } else {
            fail("unrecognized", "markers")
        });
    };
    let detail = &challenge["detail"];
    if !detail.is_object() {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(detail.clone())
}

pub(crate) fn recognize(doc: &Document, native: &str) -> Result<(), Failure> {
    detail(doc, native).map(|_| ())
}

// Canonicalization has already normalized newlines; preserve single spaces in
// values, cutting only at the two-space separator between table columns.
fn judge_input(bytes: Vec<u8>) -> (Vec<u8>, bool) {
    let text = std::str::from_utf8(&bytes).expect("canonical samples are UTF-8");
    let mut lines = text.lines();
    static HEADER: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(markers::TABLE_HEADER).expect("constant table header pattern")
    });
    if lines.next().is_some_and(|line| HEADER.is_match(line))
        && lines
            .next()
            .is_some_and(|line| !line.is_empty() && line.bytes().all(|b| matches!(b, b'-' | b' ')))
    {
        let mut out = Vec::new();
        for line in lines {
            let column = line.split_once("  ").map_or(line, |(column, _)| column);
            out.extend_from_slice(column.trim_end_matches(' ').as_bytes());
            out.push(b'\n');
        }
        return (out, false);
    }
    static ASSIGNMENT: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(markers::ASSIGNMENT).expect("constant assignment pattern")
    });
    let assignments = !text.is_empty() && text.lines().all(|line| ASSIGNMENT.is_match(line));
    (bytes, assignments)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    let data = detail(doc, reference.identity.native())?;
    let mut warnings = Vec::new();
    let title = collapse(data["name"].as_str().unwrap_or(""));
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let prose = [
        "problem_statement",
        "input_format",
        "output_format",
        "constraints",
    ]
    .iter()
    .map(|field| data[*field].as_str().unwrap_or(""))
    .collect::<Vec<_>>()
    .join(" ");
    let prose = Document::parse(prose.as_bytes(), None)?;
    let text = prose
        .elements()
        .filter(|e| e.is_tag("body"))
        .map(|e| e.text())
        .collect::<String>();
    let text = collapse(&text).to_lowercase();
    hints(&text, markers::TOLERANCE, markers::MULTIPLE, &mut warnings);
    let interactive = text.contains(super::dmoj::markers::INTERACTIVE);
    let mut problem = Box::new(Problem {
        identity: reference.identity.to_string(),
        url: reference.url.clone(),
        title,
        kind: Some(if interactive { "interactive" } else { "batch" }.into()),
        time_ms: None,
        memory_bytes: None,
        io: Some(crate::report::FileIo::default()),
        samples: Vec::new(),
        checker: None,
        attachment: None,
        fetched_at: String::new(),
    });
    if interactive {
        warnings.push("interactive_samples_skipped".into());
        return Ok((problem, warnings));
    }
    let body = Document::parse(data["body_html"].as_str().unwrap_or("").as_bytes(), None)?;
    let mut pending = None;
    let mut assignments = false;
    for block in body.elements() {
        let input = markers::INPUT.matches(block);
        let output = markers::OUTPUT.matches(block);
        if !input && !output {
            continue;
        }
        if input == output || input == pending.is_some() {
            return Err(fail("parser_failure", "pairing"));
        }
        let mut pres = block.descendants().filter(|&e| markers::PRE.matches(e));
        let pre = pres
            .next()
            .ok_or_else(|| fail("parser_failure", "pairing"))?;
        if pres.next().is_some() {
            return Err(fail("parser_failure", "pairing"));
        }
        let bytes = canonical_sample(pre)?;
        if input {
            let (bytes, annotated) = judge_input(bytes);
            assignments |= annotated;
            pending = Some(bytes);
        } else {
            problem.samples.push([pending.take().unwrap(), bytes]);
            if problem.samples.len() > 64 {
                return Err(fail("parser_failure", "too_many_samples"));
            }
        }
    }
    if pending.is_some() {
        return Err(fail("parser_failure", "pairing"));
    }
    if assignments {
        problem.samples.clear();
        warnings.push("samples_unparsed".into());
    }
    if problem.samples.is_empty() {
        warnings.push("no_samples".into());
    }
    Ok((problem, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn document(data: &Value) -> Document {
        let encoded: String = data
            .to_string()
            .bytes()
            .map(|b| format!("%{b:02X}"))
            .collect();
        Document::parse(
            format!("<script id=initialData>{encoded}</script>").as_bytes(),
            None,
        )
        .unwrap()
    }

    fn data(body: &str) -> Value {
        json!({"community": {"challenges": {"challenge": {"master/a": {"detail": {
            "name": " A   title ", "problem_statement": " ", "input_format": " ",
            "output_format": " ", "constraints": " ", "body_html": body
        }}}}}})
    }

    fn parsed(data: &Value) -> Result<(Box<Problem>, Vec<String>), Failure> {
        let super::super::Resolved::Problem(reference) =
            super::super::resolve("https://hackerrank.com/challenges/a").unwrap()
        else {
            panic!()
        };
        parse(&document(data), &reference)
    }

    #[test]
    fn percent_encoding_is_strict_utf8_and_preserves_plus() {
        assert_eq!(decoded("%E2%9C%93+a%20b%25").as_deref(), Some("✓+a b%"));
        for text in ["%", "%0", "%GG", "%FF", "%C0%AF"] {
            assert_eq!(decoded(text), None);
        }
        for source in [
            "<script id=initialData>%FF</script>",
            "<script id=initialData>%</script>",
            "<script id=initialData>%7B</script><script id=initialData>%7B</script>",
        ] {
            let doc = Document::parse(source.as_bytes(), None).unwrap();
            let error = recognize(&doc, "a").unwrap_err();
            assert_eq!((error.class, error.reason), ("unrecognized", "markers"));
        }
    }

    #[test]
    fn input_tables_preserve_single_spaces_and_assignment_inputs_are_not_guessed() {
        for (text, expected, assignments) in [
            (
                "STDIN  Function  \n---   --------\nred blue  value\nwhole line\n9   n\n",
                "red blue\nwhole line\n9\n",
                false,
            ),
            (
                "a = 2\n  name_1=red blue\n",
                "a = 2\n  name_1=red blue\n",
                true,
            ),
            ("a = 2\n3 4\n", "a = 2\n3 4\n", false),
            (
                "STDIN Function\nnot dashes\n3  stuff\n",
                "STDIN Function\nnot dashes\n3  stuff\n",
                false,
            ),
            ("", "", false),
        ] {
            assert_eq!(
                judge_input(text.as_bytes().to_vec()),
                (expected.as_bytes().to_vec(), assignments)
            );
        }
    }

    #[test]
    fn title_limits_and_empty_samples_have_independent_availability() {
        let mut data = data("<pre>unmarked example</pre>");
        for (title, expected) in [
            (" ".to_owned(), None),
            ("x".repeat(1024), Some("x".repeat(1024))),
            ("x".repeat(1025), None),
        ] {
            data["community"]["challenges"]["challenge"]["master/a"]["detail"]["name"] =
                json!(title);
            let (problem, warnings) = parsed(&data).unwrap();
            assert_eq!(problem.title, expected);
            assert_eq!((problem.time_ms, problem.memory_bytes), (None, None));
            assert_eq!(
                warnings,
                if expected.is_none() {
                    vec!["title_unparsed", "no_samples"]
                } else {
                    vec!["no_samples"]
                }
            );
        }
    }

    #[test]
    fn statement_fields_control_hints_and_interactive_skips_malformed_samples() {
        let mut data =
            data("<p>This is an interactive problem. Print any valid answer. Absolute error.</p>");
        let (problem, warnings) = parsed(&data).unwrap();
        assert_eq!(problem.kind.as_deref(), Some("batch"));
        assert_eq!(warnings, ["no_samples"]);
        let detail = &mut data["community"]["challenges"]["challenge"]["master/a"]["detail"];
        detail["input_format"] = json!("<p>The absolute error is small.</p>");
        detail["constraints"] = json!("Print any valid answer.");
        detail["output_format"] = json!("This is an interactive problem.");
        detail["body_html"] = json!("<div class=challenge_sample_output></div>");
        let (problem, warnings) = parsed(&data).unwrap();
        assert_eq!(problem.kind.as_deref(), Some("interactive"));
        assert!(problem.samples.is_empty());
        assert_eq!(
            warnings,
            [
                "tolerance_hint",
                "multiple_answers_hint",
                "interactive_samples_skipped"
            ]
        );
    }

    #[test]
    fn missing_key_requires_not_found_wrapper_and_challenge_detection_has_precedence() {
        let data = json!({"community": {"challenges": {"challenge": {}}}});
        let doc = document(&data);
        assert_eq!(recognize(&doc, "a").unwrap_err().class, "unrecognized");
        let source = format!(
            "<meta property=og:url content=/404><div class=pagenotfound-page></div><script id=initialData>{data}</script>"
        );
        let doc = Document::parse(source.as_bytes(), None).unwrap();
        assert_eq!(recognize(&doc, "a").unwrap_err().class, "not_found");
        let source = format!("<div id=challenge-running></div>{source}");
        let doc = Document::parse(source.as_bytes(), None).unwrap();
        assert_eq!(recognize(&doc, "a").unwrap_err().class, "challenge");
    }

    #[test]
    fn pairing_and_pair_cap_are_failures_even_for_assignment_inputs() {
        for body in [
            "<div class=challenge_sample_input><pre>1</pre></div>",
            "<div class=challenge_sample_output><pre>1</pre></div>",
            "<div class=challenge_sample_input></div>",
            "<div class=challenge_sample_input><pre>1</pre><pre>2</pre></div>",
            "<div class='challenge_sample_input challenge_sample_output'><pre>1</pre></div>",
        ] {
            let error = parsed(&data(body)).unwrap_err();
            assert_eq!((error.class, error.reason), ("parser_failure", "pairing"));
        }
        let pair = "<div class=challenge_sample_input><pre>a = 2</pre></div><div class=challenge_sample_output><pre>2</pre></div>";
        let (_, warnings) = parsed(&data(&pair.repeat(64))).unwrap();
        assert_eq!(warnings, ["samples_unparsed", "no_samples"]);
        let error = parsed(&data(&pair.repeat(65))).unwrap_err();
        assert_eq!(
            (error.class, error.reason),
            ("parser_failure", "too_many_samples")
        );
    }
}
