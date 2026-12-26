//! Informatics' public JSON API; the Moodle shell is never requested.
use super::{
    Availability, Document, Fetched, Problem, ProblemRef,
    adapter::{fail, hints, provenance},
    api, canonical_sample,
};
use crate::{
    http::{Failure, cache::CachedDispatcher, permit::Host},
    supervisor::CancelToken,
};
use serde_json::Value;

pub(crate) async fn fetch(
    http: &mut CachedDispatcher,
    reference: &ProblemRef,
    cancel: &CancelToken,
) -> Result<Fetched<Box<Problem>>, Failure> {
    let url = format!(
        "https://informatics.msk.ru/py/problem/{}/json",
        reference.identity.native()
    );
    let response = http
        .get(
            Host::Informatics,
            &url,
            &api::Request {
                url: &url,
                reference,
                login: "/login",
            },
            cancel,
        )
        .await?;
    let provenance = provenance(&url, &response)?;
    let value = api::document(&response.body)?;
    let object = value.as_object().ok_or_else(api::bad)?;
    if !object.contains_key("name") && !object.contains_key("content") {
        return Err(fail("not_found", ""));
    }
    if object.get("id").and_then(Value::as_u64) != reference.identity.native().parse().ok() {
        return Err(api::bad());
    }
    let mut warnings = Vec::new();
    let title = api::title(
        object
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(api::bad)?,
        &mut warnings,
    );
    let content = object
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(api::bad)?;
    let doc = Document::parse(content.as_bytes(), None).map_err(|_| api::bad())?;
    let prose = doc
        .elements()
        .find(|e| e.is_tag("body"))
        .map(|e| e.text())
        .unwrap_or_default();
    let time_ms = object.get("timelimit").and_then(seconds);
    let memory_bytes = object
        .get("memorylimit")
        .and_then(Value::as_i64)
        .filter(|n| *n > 0);
    if object.contains_key("timelimit") && time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if object.contains_key("memorylimit") && memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    hints(
        &prose,
        super::cses::markers::TOLERANCE,
        super::cses::markers::MULTIPLE,
        &mut warnings,
    );
    let output_only = object.get("output_only").and_then(Value::as_bool) == Some(true);
    let samples = samples(object.get("sample_tests_html"))?;
    if samples.is_empty() && !output_only {
        warnings.push("no_samples".into());
    }
    let availability = Availability {
        title: title.is_some(),
        kind: true,
        time_ms: time_ms.is_some(),
        memory_bytes: memory_bytes.is_some(),
    };
    Ok(Fetched {
        parsed: Box::new(Problem {
            io: Some(crate::report::FileIo::default()),
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some(if output_only { "output_only" } else { "batch" }.into()),
            time_ms,
            memory_bytes,
            samples,
            checker: None,
            attachment: None,
            fetched_at: provenance.fetched_at.clone(),
        }),
        provenance,
        warnings,
        availability,
    })
}

// Accept a whole number of milliseconds, allowing only binary float error.
fn seconds(value: &Value) -> Option<i64> {
    let scaled = value.as_f64()? * 1000.0;
    let whole = scaled.round();
    (scaled.is_finite()
        && whole > 0.0
        && whole <= (1u64 << 53) as f64
        && (scaled - whole).abs() <= 4.0 * f64::EPSILON * scaled.abs().max(1.0))
    .then_some(whole as i64)
}

fn samples(value: Option<&Value>) -> Result<Vec<[Vec<u8>; 2]>, Failure> {
    let pairing = || fail("parser_failure", "pairing");
    let html = match value {
        None => "",
        Some(value) => value.as_str().ok_or_else(pairing)?,
    };
    let doc = Document::parse(html.as_bytes(), None).map_err(|_| pairing())?;
    let mut pairs = Vec::new();
    for sample in doc
        .elements()
        .filter(|e| e.is_tag("div") && e.has_class("sample-test"))
    {
        if pairs.len() == 64 {
            return Err(fail("parser_failure", "too_many_samples"));
        }
        let side = |class: &str| -> Result<Vec<u8>, Failure> {
            let mut sides = sample
                .descendants()
                .filter(|e| e.is_tag("div") && e.has_class(class));
            let side = sides.next().ok_or_else(pairing)?;
            if sides.next().is_some() {
                return Err(pairing());
            }
            let mut pres = side
                .descendants()
                .filter(|e| e.is_tag("pre") && e.has_class("content"));
            let pre = pres.next().ok_or_else(pairing)?;
            if pres.next().is_some() {
                return Err(pairing());
            }
            Ok(canonical_sample(pre)?)
        };
        pairs.push([side("input")?, side("output")?]);
    }
    Ok(pairs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_requires_exact_positive_milliseconds() {
        for (value, expected) in [
            (serde_json::json!(1.001), Some(1001)),
            (serde_json::json!(0.025), Some(25)),
            (serde_json::json!(1.5), Some(1500)),
            (serde_json::json!(0.0005), None),
            (serde_json::json!(1.2345), None),
            (serde_json::json!(0), None),
            (serde_json::json!(-1), None),
            (serde_json::json!("1.5"), None),
            (serde_json::json!(1e20), None),
        ] {
            assert_eq!(seconds(&value), expected, "{value}");
        }
    }
}
