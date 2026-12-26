//! Russian acmp statements; only this adapter opts in to Windows-1251.
use super::{
    Document,
    adapter::{Marker, Problem, ProblemRef, classify, fail},
    canonical_sample,
};
use crate::http::Failure;

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("h1", "", "", "");
    pub const SAMPLE: Marker = Marker::new("table", "", "main", "");
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
}

// Russian metadata uses NBSP as well as ASCII whitespace.
fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn recognize(doc: &Document, reference: &ProblemRef) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    let titles = markers::TITLE.find(doc);
    let number = reference.identity.native();
    if titles.is_empty()
        && doc.elements().any(|e| {
            e.is_tag("b") && collapse(&e.text()) == format!("Задача №{number} не найдена!")
        })
    {
        return Err(fail("not_found", ""));
    }
    let expected = format!("ЗАДАЧА №{number}");
    let identities: Vec<_> = doc
        .elements()
        .filter(|e| e.is_tag("td"))
        .map(|e| collapse(&e.text()))
        // Exactly the header cell: the layout cells around it also start
        // with this text, followed by the whole statement.
        .filter(|text| {
            text.strip_prefix("ЗАДАЧА №")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    if titles.len() != 1 || identities != [expected] {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(())
}

fn field<'a>(text: &'a str, label: &str, unit: &str) -> Option<&'a str> {
    let mut parts = text.split(label);
    parts.next()?;
    let rest = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let (value, after) = rest.trim_start().split_once(unit)?;
    if after
        .chars()
        .next()
        .is_some_and(|ch| !ch.is_whitespace() && ch != ')')
    {
        return None;
    }
    Some(value.trim())
}

fn limits(text: &str) -> (Option<i64>, Option<i64>) {
    let time = field(text, "Время:", " сек.")
        .and_then(|value| super::api::seconds(&value.replace(',', ".")));
    let memory = field(text, "Память:", " Мб").and_then(|value| {
        if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        value
            .parse::<i64>()
            .ok()?
            .checked_mul(1 << 20)
            .filter(|&n| n > 0 && n <= 1 << 53)
    });
    (time, memory)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc, reference)?;
    let mut warnings = Vec::new();
    let title = collapse(&markers::TITLE.find(doc)[0].text());
    let title = (!title.is_empty() && title.len() <= 1024).then_some(title);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let text = doc
        .elements()
        .skip_while(|e| !e.is_tag("h1"))
        .find(|e| e.is_tag("i") && e.parent().is_some_and(|p| p.is_tag("center")))
        .map(|e| collapse(&e.text()))
        .unwrap_or_default();
    let (time_ms, memory_bytes) = limits(&text);
    super::api::limits(time_ms, memory_bytes, true, &mut warnings);
    let mut samples = Vec::new();
    let tables = markers::SAMPLE.find(doc);
    if tables.len() > 1 {
        return Err(fail("parser_failure", "pairing"));
    }
    if let Some(&table) = tables.first() {
        // HTML5 inserts tbody for bare rows. Nested tables and non-row
        // children cannot masquerade as a sequence of sample rows.
        if !table.children().all(|e| {
            e.is_tag("tr")
                || ((e.is_tag("tbody") || e.is_tag("thead") || e.is_tag("tfoot"))
                    && e.children().next().is_some()
                    && e.children().all(|row| row.is_tag("tr")))
        }) {
            return Err(fail("parser_failure", "pairing"));
        }
        let rows: Vec<_> = table.descendants().filter(|e| e.is_tag("tr")).collect();
        let header = rows
            .first()
            .ok_or_else(|| fail("parser_failure", "pairing"))?;
        let cells: Vec<_> = header.children().collect();
        if cells.len() != 3
            || !cells.iter().all(|e| e.is_tag("th"))
            || cells
                .iter()
                .map(|e| collapse(&e.text()))
                .collect::<Vec<_>>()
                != ["№", "INPUT.TXT", "OUTPUT.TXT"]
        {
            return Err(fail("parser_failure", "pairing"));
        }
        for (index, row) in rows[1..].iter().enumerate() {
            let cells: Vec<_> = row.children().collect();
            if cells.len() != 3
                || !cells.iter().all(|e| e.is_tag("td"))
                || collapse(&cells[0].text()) != (index + 1).to_string()
                || index >= 64
                || row.descendants().any(|e| e.is_tag("table"))
            {
                return Err(fail("parser_failure", "pairing"));
            }
            samples.push([canonical_sample(cells[1])?, canonical_sample(cells[2])?]);
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_are_independent_exact_positive_decimals() {
        for (text, time, memory) in [
            (
                "(Время: 0,5 сек. Память: 32 Мб Сложность: 17%)",
                Some(500),
                Some(32 << 20),
            ),
            ("Время: 0.5005 сек. Память: 1 Мб", Some(501), Some(1 << 20)),
            ("Время: 0.0005 сек. Память: 0 Мб", Some(1), None),
            ("Время: 0.0004 сек. Память: 2 Мб", None, Some(2 << 20)),
            ("Память: 3 Мб", None, Some(3 << 20)),
            ("Время: 0 сек. Память: 4 Мб", None, Some(4 << 20)),
            ("Время: 1e2 сек. Память: 1.5 Мб", None, None),
            ("Время: 1 сек.onds Память: 2 Мбsuffix", None, None),
            ("Время: 1 сек. Время: 2 сек. Память: -1 Мб", None, None),
            (
                "Время: 99999999999999999999999999999999999999999 сек. Память: 99999999999999999999 Мб",
                None,
                None,
            ),
        ] {
            assert_eq!(limits(text), (time, memory), "{text}");
        }
    }
}
