//! C语言网's single UTF-8 problem page; only public problem paths are requested.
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
    pub const TITLE: Marker = Marker::new("h1", "", "subtitle", "");
    pub const MAIN: Marker = Marker::new("main", "", "row_detail", "");
    pub const STATEMENT: Marker = Marker::new("div", "", "article-text", "");
    pub const PANEL: Marker = Marker::new("div", "", "panel_prob", "");
    pub const HEADING: Marker = Marker::new("h2", "", "h_inherit", "");
    pub const BODY: Marker = Marker::new("div", "", "panel_prob_body", "");
    pub const LIMIT: Marker = Marker::new("span", "", "tooltip-test", "");
    pub const ERROR: Marker = Marker::new("div", "", "div_errorbox", "");
    pub const INPUT: Marker = Marker::new("div", "", "input", "");
    pub const OUTPUT: Marker = Marker::new("div", "", "output", "");
    pub const SAMPLE: Marker = Marker::new("pre", "", "sampledata", "");
    pub const LOGIN_PATH: &str = "/user/login";
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    let path = url.path();
    if path == "/contest" || path.starts_with("/contest/") || path.starts_with("/oj/contest") {
        return Err(fail("unsupported", "contest_no_parser"));
    }
    let number = path
        .strip_prefix("/oj/problem")
        .and_then(|s| s.strip_suffix(".html"))
        .ok_or_else(|| fail("unsupported", "url"))?;
    let identity = RemoteIdentity::parse(&format!("dotcpp:{number}"))
        .map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("https://www.dotcpp.com/oj/problem{number}.html"),
        contest: None,
    }))
}

fn scoped(root: Element<'_>, marker: Marker) -> Result<Element<'_>, Failure> {
    let mut found = root.descendants().filter(|&e| marker.matches(e));
    let first = found
        .next()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if found.next().is_some() {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(first)
}

fn statement(doc: &Document) -> Result<Element<'_>, Failure> {
    scoped(unique(markers::MAIN, doc)?, markers::STATEMENT)
}

fn title(doc: &Document, reference: &ProblemRef) -> Result<String, Failure> {
    let heading = collapse(&unique(markers::TITLE, doc)?.text());
    let number = reference.identity.native();
    heading
        .strip_prefix(&format!("题目 {number}:"))
        .map(|s| s.trim().to_owned())
        .ok_or_else(|| fail("unrecognized", "markers"))
}

fn limits(doc: &Document) -> Result<[Option<String>; 2], Failure> {
    let heading = unique(markers::TITLE, doc)?;
    let container = heading
        .parent()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    let mut values = [None, None];
    for span in container
        .descendants()
        .skip_while(|&e| !e.same_node(heading))
        .skip(1)
        .filter(|&e| markers::LIMIT.matches(e))
    {
        // Real spans start with a non-breaking space before the label.
        let text = collapse(&span.text().replace('\u{a0}', " "));
        for (index, label) in ["时间限制:", "内存限制:"].into_iter().enumerate() {
            if let Some(value) = text.strip_prefix(label)
                && values[index].replace(value.trim().to_owned()).is_some()
            {
                return Err(fail("unrecognized", "markers"));
            }
        }
    }
    Ok(values)
}

pub(crate) fn recognize(doc: &Document, reference: &ProblemRef) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    if markers::TITLE.find(doc).is_empty()
        && markers::ERROR
            .find(doc)
            .iter()
            .any(|e| e.text().contains("找不到这个问题"))
    {
        return Err(fail("not_found", ""));
    }
    title(doc, reference)?;
    limits(doc)?;
    let area = statement(doc)?;
    let panels: Vec<_> = area
        .descendants()
        .filter(|&e| markers::PANEL.matches(e))
        .collect();
    // Real pages hold sample panels with an input and an output heading and a
    // tag panel without one, so only the presence of a panel is required.
    if panels.is_empty() {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(())
}

fn time_ms(value: &str) -> Option<i64> {
    let number = value.strip_suffix('s')?;
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if whole.is_empty()
        || (number.contains('.') && fraction.is_empty())
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
        || fraction.bytes().skip(3).any(|b| b != b'0')
    {
        return None;
    }
    let mut part = 0;
    for digit in fraction.bytes().chain(std::iter::repeat(b'0')).take(3) {
        part = part * 10 + i64::from(digit - b'0');
    }
    whole
        .parse::<i64>()
        .ok()?
        .checked_mul(1000)?
        .checked_add(part)
        .filter(|&n| n > 0)
}

fn memory_bytes(value: &str) -> Option<i64> {
    let number = value.strip_suffix("MB")?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number
        .parse::<i64>()
        .ok()?
        .checked_mul(1 << 20)
        .filter(|&n| n > 0)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc, reference)?;
    let mut warnings = Vec::new();
    let title = title(doc, reference)?;
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let [time, memory] = limits(doc)?;
    let time_ms = time.as_deref().and_then(time_ms);
    let memory_bytes = memory.as_deref().and_then(memory_bytes);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let area = statement(doc)?;
    let prose = area
        .descendants()
        .filter(|&e| markers::PANEL.matches(e))
        .map(|e| e.text())
        .collect::<Vec<_>>()
        .join(" ");
    hints(&prose, markers::TOLERANCE, markers::MULTIPLE, &mut warnings);
    let mut samples = Vec::new();
    let mut input = None;
    for side in area
        .descendants()
        .filter(|&e| markers::INPUT.matches(e) || markers::OUTPUT.matches(e))
    {
        let mut pres = side.descendants().filter(|&e| markers::SAMPLE.matches(e));
        let pre = pres
            .next()
            .ok_or_else(|| fail("parser_failure", "pairing"))?;
        if pres.next().is_some() || (markers::INPUT.matches(side) && markers::OUTPUT.matches(side))
        {
            return Err(fail("parser_failure", "pairing"));
        }
        let bytes = canonical_sample(pre)?;
        if markers::INPUT.matches(side) {
            if input.replace(bytes).is_some() {
                return Err(fail("parser_failure", "pairing"));
            }
        } else {
            let input = input
                .take()
                .ok_or_else(|| fail("parser_failure", "pairing"))?;
            samples.push([input, bytes]);
            if samples.len() > 64 {
                return Err(fail("parser_failure", "too_many_samples"));
            }
        }
    }
    if input.is_some() {
        return Err(fail("parser_failure", "pairing"));
    }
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
