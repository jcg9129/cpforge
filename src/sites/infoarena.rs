//! infoarena's UTF-8 wiki problem pages and declared file-I/O names.
use super::{
    Document,
    adapter::{Marker, Problem, ProblemRef, Resolved, classify, collapse, fail, hints, unique},
    dom::Element,
};
use crate::{http::Failure, names::RemoteIdentity};
use reqwest::Url;

pub mod markers {
    use super::Marker;
    pub const MAIN: Marker = Marker::new("div", "main", "", "");
    pub const WIKI: Marker = Marker::new("div", "", "wiki_text_block", "");
    pub const TITLE: Marker = Marker::new("h1", "", "", "");
    pub const EXAMPLE: Marker = Marker::new("table", "", "example", "");
    pub const IO: &str = "Fişierul intrare/ieşire:";
    pub const TIME: &str = "Timp execuţie pe test";
    pub const MEMORY: &str = "Limită de memorie";
    pub const LOGIN_PATH: &str = "/login";
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    let path = url.path().strip_suffix('/').unwrap_or(url.path());
    if path.starts_with("/concursuri") || path == "/runda" || path.starts_with("/runda/") {
        return Err(fail("unsupported", "contest_no_parser"));
    }
    let slug = path
        .strip_prefix("/problema/")
        .ok_or_else(|| fail("unsupported", "url"))?;
    let identity = RemoteIdentity::parse(&format!("infoarena:{slug}"))
        .map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("https://infoarena.ro/problema/{slug}"),
        contest: None,
    }))
}

fn scoped<'a>(root: Element<'a>, marker: Marker) -> Result<Element<'a>, Failure> {
    let mut found = root.descendants().filter(|&e| marker.matches(e));
    let element = found
        .next()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if found.next().is_some() {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(element)
}

fn scope(doc: &Document) -> Result<(Element<'_>, Element<'_>), Failure> {
    let main = unique(markers::MAIN, doc)?;
    Ok((scoped(main, markers::TITLE)?, scoped(main, markers::WIKI)?))
}

// The first direct table is metadata; never consult the sidebar login table.
fn metadata(wiki: Element<'_>) -> Result<[String; 3], Failure> {
    let table = wiki
        .children()
        .find(|e| e.is_tag("table"))
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    let mut values: [Option<String>; 3] = [None, None, None];
    for row in table.descendants().filter(|e| e.is_tag("tr")) {
        let cells: Vec<_> = row.children().filter(|e| e.is_tag("td")).collect();
        if cells.len() % 2 != 0 {
            return Err(fail("unrecognized", "markers"));
        }
        for (label_cell, value_cell) in cells.iter().step_by(2).zip(cells.iter().skip(1).step_by(2))
        {
            let label = collapse(&label_cell.text())
                .replace('ș', "ş")
                .replace('ț', "ţ");
            if let Some(index) = [markers::IO, markers::TIME, markers::MEMORY]
                .iter()
                .position(|&required| required == label)
            {
                if values[index].replace(value_cell.text()).is_some() {
                    return Err(fail("unrecognized", "markers"));
                }
            }
        }
    }
    let [Some(io), Some(time), Some(memory)] = values else {
        return Err(fail("unrecognized", "markers"));
    };
    Ok([io, time, memory])
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    let (_, wiki) = scope(doc)?;
    metadata(wiki)?;
    Ok(())
}

fn time_ms(value: &str) -> Option<i64> {
    let number = value.strip_suffix(" sec")?;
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
    let number = value.strip_suffix(" kbytes")?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number
        .parse::<i64>()
        .ok()?
        .checked_mul(1024)
        .filter(|&n| n > 0)
}

fn sample(cell: Element<'_>) -> Result<Vec<u8>, Failure> {
    let text = cell.text_br_lines();
    let mut lines: Vec<_> = text
        .split('\n')
        .map(|s| s.trim_matches([' ', '\t']))
        .collect();
    while lines.last() == Some(&"") {
        lines.pop();
    }
    if lines.is_empty() {
        return Err(fail("parser_failure", "pairing"));
    }
    let mut bytes = lines.join("\n").into_bytes();
    bytes.push(b'\n');
    if bytes.len() > crate::http::body::DECODED_CAP {
        return Err(super::ParseFailure::SampleTooLarge.into());
    }
    Ok(bytes)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let (heading, wiki) = scope(doc)?;
    let [io, time, memory] = metadata(wiki)?;
    let (input, output) = io
        .split_once(',')
        .ok_or_else(|| fail("unsupported", "file_io"))?;
    let (input, output) = (input.trim(), output.trim());
    if input.is_empty() || output.is_empty() {
        return Err(fail("unsupported", "file_io"));
    }
    let io = crate::config::file_io::description(
        (input != "stdin").then_some(input),
        (output != "stdout").then_some(output),
    )
    .map_err(|_| fail("unsupported", "file_io"))?;
    let mut warnings = Vec::new();
    let title = collapse(&heading.text());
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let time_ms = time_ms(&collapse(&time));
    let memory_bytes = memory_bytes(&collapse(&memory));
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    hints(
        &wiki.text(),
        markers::TOLERANCE,
        markers::MULTIPLE,
        &mut warnings,
    );
    let mut samples = Vec::new();
    for table in wiki.descendants().filter(|&e| markers::EXAMPLE.matches(e)) {
        for row in table.descendants().filter(|e| e.is_tag("tr")).skip(1) {
            let cells: Vec<_> = row.children().filter(|e| e.is_tag("td")).collect();
            if cells.len() != 2 {
                return Err(fail("parser_failure", "pairing"));
            }
            samples.push([sample(cells[0])?, sample(cells[1])?]);
            if samples.len() > 64 {
                return Err(fail("parser_failure", "too_many_samples"));
            }
        }
    }
    if samples.is_empty() {
        warnings.push("no_samples".into());
    }
    Ok((
        Box::new(Problem {
            io: Some(io),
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
