//! Acepta el Reto's single UTF-8 statement page and decimal-comma limits.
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
    pub const EXERCISE: Marker = Marker::new("div", "exercise", "", "");
    pub const INPUT: Marker = Marker::new("div", "inputDescription", "", "");
    pub const OUTPUT: Marker = Marker::new("div", "outputDescription", "", "");
    pub const SAMPLE_IN: Marker = Marker::new("div", "sampleIn", "", "");
    pub const SAMPLE_OUT: Marker = Marker::new("div", "sampleOut", "", "");
    pub const LIMITS: Marker = Marker::new("div", "", "limits", "");
    pub const NOT_FOUND: &str = "Problema no encontrado";
    pub const LOGIN_PATH: &str = "/bin/login";
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    if matches!(
        url.path(),
        "/problem/volumes.php" | "/problem/categories.php"
    ) {
        return Err(fail("unsupported", "contest_no_parser"));
    }
    let number = if url.path() == "/problem/statement.php" {
        let mut ids = url.query_pairs().filter(|(key, _)| key == "id");
        let (_, number) = ids.next().ok_or_else(|| fail("unsupported", "url"))?;
        if ids.next().is_some() {
            return Err(fail("unsupported", "url"));
        }
        number.into_owned()
    } else {
        let parts: Vec<_> = url.path().split('/').collect();
        let [
            "",
            "pub",
            "problems",
            volume,
            index,
            "st",
            "statements",
            language,
            "index.html",
        ] = parts.as_slice()
        else {
            return Err(fail("unsupported", "url"));
        };
        let volume = volume
            .strip_prefix('v')
            .ok_or_else(|| fail("unsupported", "url"))?;
        if volume.len() != 3
            || index.len() != 2
            || language.is_empty()
            || !volume
                .bytes()
                .chain(index.bytes())
                .all(|b| b.is_ascii_digit())
        {
            return Err(fail("unsupported", "url"));
        }
        let volume: u32 = volume.parse().map_err(|_| fail("unsupported", "url"))?;
        let index: u32 = index.parse().map_err(|_| fail("unsupported", "url"))?;
        (volume * 100 + index).to_string()
    };
    let identity = RemoteIdentity::parse(&format!("aceptaelreto:{number}"))
        .map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("https://aceptaelreto.com/problem/statement.php?id={number}"),
        contest: None,
    }))
}

fn limits(exercise: Element<'_>) -> Result<Element<'_>, Failure> {
    let mut found = exercise
        .descendants()
        .filter(|&e| markers::LIMITS.matches(e));
    let limits = found
        .next()
        .ok_or_else(|| fail("unrecognized", "markers"))?;
    if found.next().is_some() {
        return Err(fail("unrecognized", "markers"));
    }
    Ok(limits)
}

pub(crate) fn recognize(doc: &Document) -> Result<(), Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    if markers::EXERCISE.find(doc).is_empty()
        && doc
            .elements()
            .any(|e| e.is_tag("body") && collapse(&e.text()).contains(markers::NOT_FOUND))
    {
        return Err(fail("not_found", ""));
    }
    let exercise = unique(markers::EXERCISE, doc)?;
    for marker in [
        markers::INPUT,
        markers::OUTPUT,
        markers::SAMPLE_IN,
        markers::SAMPLE_OUT,
    ] {
        unique(marker, doc)?;
    }
    limits(exercise)?;
    Ok(())
}

fn seconds(number: &str) -> Option<i64> {
    let (whole, fraction) = number.split_once(',').unwrap_or((number, ""));
    if whole.is_empty()
        || (number.contains(',') && fraction.is_empty())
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

fn time_ms(value: &str) -> Option<i64> {
    let value = value.strip_suffix(" s")?;
    if let Some((low, high)) = value.split_once('-') {
        Some(seconds(low)?.max(seconds(high)?))
    } else {
        seconds(value)
    }
}

fn memory_bytes(value: &str) -> Option<i64> {
    let value = value.strip_suffix(" KiB")?;
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value
        .parse::<i64>()
        .ok()?
        .checked_mul(1024)
        .filter(|&n| n > 0)
}

fn small_value(values: &[String], prefix: &str) -> Option<String> {
    let mut found = values.iter().filter_map(|s| s.strip_prefix(prefix));
    let value = found.next()?;
    found.next().is_none().then(|| value.trim().to_owned())
}

fn sample(container: Element<'_>) -> Result<Vec<u8>, Failure> {
    let mut pres = container.descendants().filter(|e| e.is_tag("pre"));
    let pre = pres
        .next()
        .ok_or_else(|| fail("parser_failure", "pairing"))?;
    if pres.next().is_some() {
        return Err(fail("parser_failure", "pairing"));
    }
    let bytes = canonical_sample(pre)?;
    if bytes.is_empty() {
        return Err(fail("parser_failure", "pairing"));
    }
    Ok(bytes)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    recognize(doc)?;
    let exercise = unique(markers::EXERCISE, doc)?;
    let mut warnings = Vec::new();
    let title = doc
        .elements()
        .take_while(|&e| !e.same_node(exercise))
        .filter(|e| e.is_tag("h1"))
        .last()
        .map(|e| collapse(&e.text()))
        .filter(|s| !s.is_empty() && s.len() <= 1024);
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    let values: Vec<_> = limits(exercise)?
        .descendants()
        .filter(|e| e.is_tag("small"))
        .map(|e| collapse(&e.text()))
        .collect();
    let time_ms = small_value(&values, "Tiempo máximo:").and_then(|s| time_ms(&s));
    let memory_bytes = small_value(&values, "Memoria máxima:").and_then(|s| memory_bytes(&s));
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    hints(
        &exercise.text(),
        markers::TOLERANCE,
        markers::MULTIPLE,
        &mut warnings,
    );
    let samples = vec![[
        sample(unique(markers::SAMPLE_IN, doc)?)?,
        sample(unique(markers::SAMPLE_OUT, doc)?)?,
    ]];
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
