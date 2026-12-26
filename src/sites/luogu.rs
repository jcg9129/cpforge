//! Luogu problem pages with samples in the embedded Lentille JSON context.
use super::{
    Document, Problem, ProblemRef,
    adapter::{Marker, classify, collapse, fail, hints, unique},
};
use crate::http::Failure;
use serde_json::Value;

pub mod markers {
    use super::Marker;
    pub const CONTEXT: Marker = Marker::new("script", "lentille-context", "", "");
    pub const LOGIN_PATH: &str = "/auth/login";
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

fn context(doc: &Document, native: &str) -> Result<Value, Failure> {
    classify(doc, &[("challenge", markers::CHALLENGE)])?;
    let script = unique(markers::CONTEXT, doc)?;
    if script.attr("type").as_deref() != Some("application/json") {
        return Err(fail("unrecognized", "markers"));
    }
    let context: Value =
        serde_json::from_str(&script.text()).map_err(|_| fail("parser_failure", "metadata"))?;
    if context["template"] == "error" && context["status"].as_u64() == Some(404) {
        return Err(fail("not_found", ""));
    }
    if context["template"] != "problem.show" || !context["data"]["problem"].is_object() {
        return Err(fail("unrecognized", "markers"));
    }
    if context["data"]["problem"]["pid"].as_str() != Some(native) {
        return Err(fail("unrecognized", "redirect"));
    }
    Ok(context)
}

pub(crate) fn recognize(doc: &Document, native: &str) -> Result<(), Failure> {
    context(doc, native).map(|_| ())
}

fn maximum(value: &Value, scale: i64) -> Option<i64> {
    let values = value.as_array()?;
    let mut maximum = None;
    for value in values {
        let value = value
            .as_i64()?
            .checked_mul(scale)
            .filter(|n| (1..=1 << 53).contains(n))?;
        maximum = Some(maximum.map_or(value, |previous: i64| previous.max(value)));
    }
    maximum
}

fn sample(value: &Value) -> Result<Vec<u8>, Failure> {
    let mut bytes = value
        .as_str()
        .ok_or_else(|| fail("parser_failure", "pairing"))?
        .as_bytes()
        .to_vec();
    if !bytes.is_empty() && bytes.last() != Some(&b'\n') {
        bytes.push(b'\n');
    }
    if bytes.len() > crate::http::body::DECODED_CAP {
        return Err(fail("parser_failure", "too_large_sample"));
    }
    Ok(bytes)
}

pub(crate) fn parse(
    doc: &Document,
    reference: &ProblemRef,
) -> Result<(Box<Problem>, Vec<String>), Failure> {
    let context = context(doc, reference.identity.native())?;
    let data = &context["data"]["problem"];
    let mut warnings = Vec::new();
    let title = collapse(data["name"].as_str().unwrap_or(""));
    let title = if title.is_empty() || title.len() > 1024 {
        warnings.push("title_unparsed".into());
        None
    } else {
        Some(title)
    };
    let time_ms = maximum(&data["limits"]["time"], 1);
    let memory_bytes = maximum(&data["limits"]["memory"], 1024);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    let text = ["description", "formatO", "hint"]
        .map(|field| data["content"][field].as_str().unwrap_or(""))
        .join(" ");
    hints(&text, markers::TOLERANCE, markers::MULTIPLE, &mut warnings);
    let pairs = data["samples"]
        .as_array()
        .filter(|pairs| pairs.len() <= 64)
        .ok_or_else(|| fail("parser_failure", "pairing"))?;
    let mut samples = Vec::new();
    for pair in pairs {
        let pair = pair
            .as_array()
            .filter(|pair| pair.len() == 2)
            .ok_or_else(|| fail("parser_failure", "pairing"))?;
        samples.push([sample(&pair[0])?, sample(&pair[1])?]);
    }
    if samples.is_empty() {
        warnings.push("no_samples".into());
    }
    // Luogu supplies no reliable interactive marker in this context.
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
