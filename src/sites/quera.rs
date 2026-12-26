//! Quera's server-rendered Next.js problem and Markdown samples.
use super::{
    Document, Problem, ProblemRef,
    adapter::{Marker, classify, collapse, fail, hints, quantity, unique},
};
use crate::http::Failure;
use serde_json::Value;

pub mod markers {
    use super::Marker;
    pub const DATA: Marker = Marker::new("script", "__NEXT_DATA__", "", "");
    pub const LOGIN_PATH: &str = "/accounts/";
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

fn problem(doc: &Document, native: &str) -> Result<Value, Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    let script = unique(markers::DATA, doc)?;
    let data: Value =
        serde_json::from_str(&script.text()).map_err(|_| fail("parser_failure", "metadata"))?;
    let problem = &data["props"]["pageProps"]["problem"];
    // Real pages carry `pk` as a JSON string ("368743"); accept a number too.
    let pk = match &problem["pk"] {
        Value::String(text) => text.parse::<u64>().ok(),
        other => other.as_u64(),
    };
    if !problem.is_object() || pk.is_none() || pk != native.parse::<u64>().ok() {
        return Err(fail("unrecognized", "markers"));
    }
    if problem["allowed_file_types"]
        .as_array()
        .is_some_and(|types| {
            // Real entries are objects (`{"label": "C++", "extension": ".cpp"}`).
            !types.is_empty()
                && types
                    .iter()
                    .all(|kind| kind.as_str().or_else(|| kind["label"].as_str()) == Some("Zip"))
        })
    {
        return Err(fail("unsupported", "kind"));
    }
    Ok(problem.clone())
}

pub(crate) fn recognize(doc: &Document, native: &str) -> Result<(), Failure> {
    problem(doc, native).map(|_| ())
}

fn digits(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '۰'..='۹' => char::from(b'0' + (c as u32 - '۰' as u32) as u8),
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            '٫' => '.',
            _ => c,
        })
        .collect()
}

fn limit(description: &str, label: &str, unit: &str, scale: u64) -> Option<i64> {
    let mut values = description
        .lines()
        .take_while(|line| line.trim() != "----------")
        .filter_map(|line| {
            let line = line.trim();
            let line = line.strip_prefix(['+', '-', '*'])?;
            if !line.starts_with(char::is_whitespace) {
                return None;
            }
            line.trim_start().strip_prefix(label)
        });
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let value = digits(value.strip_prefix(':')?.trim());
    let words: Vec<_> = value.split_whitespace().collect();
    let [number, found_unit] = words.as_slice() else {
        return None;
    };
    let valid_number = number.split_once('.').map_or_else(
        || !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()),
        |(whole, fraction)| {
            !whole.is_empty()
                && !fraction.is_empty()
                && whole
                    .bytes()
                    .chain(fraction.bytes())
                    .all(|b| b.is_ascii_digit())
        },
    );
    if !valid_number || *found_unit != unit {
        return None;
    }
    quantity(&format!("{number} {unit}"), &[(unit, scale)])
}

fn heading(line: &str) -> Option<bool> {
    let line = line.trim_end();
    for (label, input) in [("## ورودی نمونه", true), ("## خروجی نمونه", false)]
    {
        let Some(suffix) = line.strip_prefix(label) else {
            continue;
        };
        if suffix.is_empty()
            || suffix.strip_prefix(' ').is_some_and(|number| {
                let number = digits(number);
                !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
            })
        {
            return Some(input);
        }
    }
    None
}

// Track fences even outside sample sections: headings inside code are data.
fn fence(line: &str) -> Option<(u8, usize)> {
    let line = line.trim_start_matches(' ');
    let marker = *line.as_bytes().first()?;
    if !matches!(marker, b'`' | b'~') {
        return None;
    }
    let width = line.bytes().take_while(|b| *b == marker).count();
    (width >= 3).then_some((marker, width))
}

fn closes(line: &str, marker: u8, width: usize) -> bool {
    fence(line).is_some_and(|(got, count)| {
        got == marker && count >= width && line.trim()[count..].trim().is_empty()
    })
}

fn samples(description: &str) -> Result<Vec<[Vec<u8>; 2]>, Failure> {
    let mut lines = description.split_inclusive('\n').peekable();
    let mut pending = None;
    let mut samples = Vec::new();
    while let Some(line) = lines.next() {
        let Some(input) = heading(line) else {
            if let Some((marker, width)) = fence(line) {
                for line in lines.by_ref() {
                    if closes(line, marker, width) {
                        break;
                    }
                }
            }
            continue;
        };
        if input == pending.is_some() {
            return Err(fail("parser_failure", "pairing"));
        }
        while lines.peek().is_some_and(|line| line.trim().is_empty()) {
            lines.next();
        }
        let (marker, width) = lines
            .next()
            .and_then(fence)
            .ok_or_else(|| fail("parser_failure", "pairing"))?;
        let mut bytes = Vec::new();
        let mut closed = false;
        for line in lines.by_ref() {
            if closes(line, marker, width) {
                closed = true;
                break;
            }
            bytes.extend_from_slice(line.as_bytes());
        }
        if !closed {
            return Err(fail("parser_failure", "pairing"));
        }
        if !bytes.is_empty() && bytes.last() != Some(&b'\n') {
            bytes.push(b'\n');
        }
        if bytes.len() > crate::http::body::DECODED_CAP {
            return Err(fail("parser_failure", "too_large_sample"));
        }
        if input {
            pending = Some(bytes);
        } else {
            samples.push([
                pending
                    .take()
                    .ok_or_else(|| fail("parser_failure", "pairing"))?,
                bytes,
            ]);
            if samples.len() > 64 {
                return Err(fail("parser_failure", "too_many_samples"));
            }
        }
    }
    if pending.is_some() {
        return Err(fail("parser_failure", "pairing"));
    }
    Ok(samples)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    let data = problem(doc, reference.identity.native())?;
    let mut warnings = Vec::new();
    let title = collapse(data["name"].as_str().unwrap_or(""));
    let title = if title.is_empty() || title.len() > 1024 {
        warnings.push("title_unparsed".into());
        None
    } else {
        Some(title)
    };
    let description = data["description"]
        .as_str()
        .unwrap_or("")
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let time_ms = limit(&description, "محدودیت زمان", "ثانیه", 1000);
    let memory_bytes = limit(&description, "محدودیت حافظه", "مگابایت", 1 << 20);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    hints(
        &description,
        markers::TOLERANCE,
        markers::MULTIPLE,
        &mut warnings,
    );
    let samples = samples(&description)?;
    if samples.is_empty() {
        warnings.push("no_samples".into());
    }
    Ok((
        Box::new(Problem {
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some("batch".into()),
            time_ms,
            memory_bytes,
            io: Some(crate::report::FileIo::default()),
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
    fn fenced_content_preserves_whitespace_and_ignores_number_identity() {
        let text = "## ورودی نمونه ۱\n\n~~~~text\n\n  <&amp;>\t \n## خروجی نمونه\n~~~~\n## خروجی نمونه 9\n```\nپاسخ\n```";
        assert_eq!(
            samples(text).unwrap(),
            vec![[
                "\n  <&amp;>\t \n## خروجی نمونه\n".as_bytes().to_vec(),
                "پاسخ\n".as_bytes().to_vec(),
            ]]
        );
    }

    #[test]
    fn limit_fields_are_independent_exact_and_stop_at_rule() {
        let text = "* محدودیت زمان: ۰٫۵ ثانیه\n- محدودیت حافظه: ٢٥٦ مگابایت\n----------\n+ محدودیت زمان: 9 ثانیه\n";
        assert_eq!(limit(text, "محدودیت زمان", "ثانیه", 1000), Some(500));
        assert_eq!(
            limit(text, "محدودیت حافظه", "مگابایت", 1 << 20),
            Some(268435456)
        );
        let duplicated = format!("+ محدودیت زمان: invalid\n{text}");
        assert_eq!(limit(&duplicated, "محدودیت زمان", "ثانیه", 1000), None);
        assert_eq!(
            limit(&duplicated, "محدودیت حافظه", "مگابایت", 1 << 20),
            Some(268435456)
        );
    }
}
