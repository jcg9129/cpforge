//! Aizu Online Judge's public description and sample JSON APIs.
use super::{
    Availability, Document, Fetched, ProblemRef, Resolved,
    adapter::{Marker, classify, collapse, fail, hints, provenance, quantity},
};
use crate::{
    http::{Failure, cache::CachedDispatcher, dispatcher::Policy, permit::Host},
    names::RemoteIdentity,
    storage::fetch::engine::ParsedProblem,
    supervisor::CancelToken,
};
use reqwest::{Url, header::HeaderMap};
use serde_json::Value;

pub mod markers {
    use super::Marker;
    pub const TITLE: Marker = Marker::new("h1", "", "", "");
    pub const STATEMENT: Marker = Marker::new("body", "", "", "");
    pub const INTERACTIVE: &[&str] = &["reactive", "interactive problem"];
    pub const CHALLENGE: &[Marker] = super::super::cses::markers::CHALLENGE;
    pub const TOLERANCE: &[&str] = super::super::cses::markers::TOLERANCE;
    pub const MULTIPLE: &[&str] = super::super::cses::markers::MULTIPLE;
}

pub(crate) fn resolve(url: &Url) -> Result<Resolved, Failure> {
    let path = url.path().strip_suffix('/').unwrap_or(url.path());
    let parts: Vec<_> = path.split('/').collect();
    let native = match (url.host_str(), parts.as_slice()) {
        (Some("onlinejudge.u-aizu.ac.jp"), ["", "problems", id]) => (*id).to_owned(),
        (Some("onlinejudge.u-aizu.ac.jp"), ["", "courses", rest @ ..])
            if rest.len() >= 2 && rest.iter().all(|s| !s.is_empty()) =>
        {
            rest[rest.len() - 1].to_owned()
        }
        (Some("onlinejudge.u-aizu.ac.jp"), ["", "challenges", "sources" | "search", rest @ ..])
            if rest.len() >= 2 && rest.iter().all(|s| !s.is_empty()) =>
        {
            rest[rest.len() - 1].to_owned()
        }
        (Some("judge.u-aizu.ac.jp"), ["", "onlinejudge", "description.jsp"]) => {
            let mut ids = url.query_pairs().filter(|(key, _)| key == "id");
            let id = ids.next().ok_or_else(|| fail("unsupported", "url"))?;
            if ids.next().is_some() {
                return Err(fail("unsupported", "url"));
            }
            id.1.into_owned()
        }
        _ => return Err(fail("unsupported", "url")),
    };
    let identity =
        RemoteIdentity::parse(&format!("aoj:{native}")).map_err(|_| fail("unsupported", "url"))?;
    Ok(Resolved::Problem(ProblemRef {
        identity,
        url: format!("https://onlinejudge.u-aizu.ac.jp/problems/{native}"),
        contest: None,
    }))
}

struct JsonRequest<'a>(&'a str);
impl Policy for JsonRequest<'_> {
    fn redirect(&self, target: &Url) -> Result<(), Failure> {
        if target.as_str() == self.0 {
            Ok(())
        } else {
            Err(Failure::network("redirect"))
        }
    }
    fn follows_redirects(&self) -> bool {
        false
    }
    fn body(&self, _: u16, _: &HeaderMap, bytes: &[u8]) -> Result<(), Failure> {
        // Public API gates can return HTML instead of JSON. Keep the shared
        // challenge classification (and durable cooldown) ahead of parsing.
        if serde_json::from_slice::<Value>(bytes).is_err() {
            if let Ok(doc) = Document::parse(bytes, None) {
                classify(&doc, &[("challenge", markers::CHALLENGE)])?;
            }
        }
        Ok(())
    }
}

struct Metadata {
    title: Option<String>,
    time_ms: Option<i64>,
    memory_bytes: Option<i64>,
    interactive: bool,
    warnings: Vec<String>,
}

// JSON permits exponent notation. Expand it before the shared exact decimal
// scaling, so fractional milliseconds never round into an accepted limit.
fn limit(value: &Value, scale: u64) -> Option<i64> {
    let number = value.to_string();
    let decimal = if let Some((mantissa, exponent)) = number.split_once(['e', 'E']) {
        let exponent: i32 = exponent.parse().ok()?;
        if !(-30..=30).contains(&exponent) {
            return None;
        }
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let digits = format!("{whole}{fraction}");
        let point = i32::try_from(whole.len()).ok()? + exponent;
        if point <= 0 {
            format!("0.{}{digits}", "0".repeat((-point) as usize))
        } else if point as usize >= digits.len() {
            format!("{digits}{}", "0".repeat(point as usize - digits.len()))
        } else {
            let (a, b) = digits.split_at(point as usize);
            format!("{a}.{b}")
        }
    } else {
        number
    };
    quantity(&format!("{decimal} unit"), &[("unit", scale)])
}

fn metadata(bytes: &[u8], native: &str) -> Result<Metadata, Failure> {
    let bad = || fail("parser_failure", "metadata");
    let value: Value = serde_json::from_slice(bytes).map_err(|_| bad())?;
    let object = value.as_object().ok_or_else(bad)?;
    if object.get("problem_id").and_then(Value::as_str) != Some(native) {
        return Err(bad());
    }
    let number = |key| object.get(key).filter(|v| v.is_number()).ok_or_else(bad);
    let time_ms = limit(number("time_limit")?, 1000);
    let memory_bytes = limit(number("memory_limit")?, 1024);
    let html = object.get("html").and_then(Value::as_str).ok_or_else(bad)?;
    let doc = Document::parse(html.as_bytes(), None).map_err(|_| bad())?;
    let title = doc
        .elements()
        .find(|&e| markers::TITLE.matches(e))
        .map(|e| collapse(&e.text()))
        .filter(|s| !s.is_empty() && s.len() <= 1024);
    let text = doc
        .elements()
        .find(|&e| markers::STATEMENT.matches(e))
        .map(|e| collapse(&e.text()).to_lowercase())
        .unwrap_or_default();
    let interactive = markers::INTERACTIVE
        .iter()
        .any(|phrase| text.contains(phrase));
    let mut warnings = Vec::new();
    if title.is_none() {
        warnings.push("title_unparsed".into());
    }
    for (missing, field) in [
        (time_ms.is_none(), "time_ms"),
        (memory_bytes.is_none(), "memory_bytes"),
    ] {
        if missing {
            warnings.push(format!("limits_unparsed{{{field}}}"));
        }
    }
    if interactive {
        warnings.push("interactive_samples_skipped".into());
    }
    hints(&text, markers::TOLERANCE, markers::MULTIPLE, &mut warnings);
    Ok(Metadata {
        title,
        time_ms,
        memory_bytes,
        interactive,
        warnings,
    })
}

fn samples(bytes: &[u8], native: &str) -> Result<Vec<[Vec<u8>; 2]>, Failure> {
    let bad = || fail("parser_failure", "pairing");
    let value: Value = serde_json::from_slice(bytes).map_err(|_| bad())?;
    let array = value.as_array().filter(|v| v.len() <= 64).ok_or_else(bad)?;
    let mut ordered = Vec::new();
    for item in array {
        let object = item.as_object().ok_or_else(bad)?;
        if object.get("problemId").and_then(Value::as_str) != Some(native) {
            return Err(bad());
        }
        let serial = object
            .get("serial")
            .and_then(Value::as_u64)
            .ok_or_else(bad)?;
        let string = |key| {
            object
                .get(key)
                .and_then(Value::as_str)
                .map(|s| s.as_bytes().to_vec())
                .ok_or_else(bad)
        };
        ordered.push((serial, [string("in")?, string("out")?]));
    }
    ordered.sort_by_key(|(serial, _)| *serial);
    let mut pairs = Vec::new();
    for (index, (serial, pair)) in ordered.into_iter().enumerate() {
        if serial != index as u64 + 1 {
            return Err(bad());
        }
        pairs.push(pair);
    }
    Ok(pairs)
}

pub(crate) async fn fetch(
    http: &mut CachedDispatcher,
    reference: &ProblemRef,
    cancel: &CancelToken,
) -> Result<Fetched<Box<ParsedProblem>>, Failure> {
    let native = reference.identity.native();
    let url = format!("https://judgeapi.u-aizu.ac.jp/resources/descriptions/en/{native}");
    let response = http
        .get(Host::AojDescriptions, &url, &JsonRequest(&url), cancel)
        .await?;
    let provenance = provenance(&url, &response)?;
    let data = metadata(&response.body, native)?;
    let mut warnings = data.warnings;
    let pairs = if data.interactive {
        Vec::new()
    } else {
        let url = format!("https://judgedat.u-aizu.ac.jp/testcases/samples/{native}");
        let response = http
            .get(Host::AojSamples, &url, &JsonRequest(&url), cancel)
            .await?;
        let pairs = samples(&response.body, native)?;
        if pairs.is_empty() {
            warnings.push("no_samples".into());
        }
        pairs
    };
    let availability = Availability {
        title: data.title.is_some(),
        kind: true,
        time_ms: data.time_ms.is_some(),
        memory_bytes: data.memory_bytes.is_some(),
    };
    Ok(Fetched {
        parsed: Box::new(ParsedProblem {
            io: Some(crate::report::FileIo::default()),
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title: data.title,
            kind: Some(
                if data.interactive {
                    "interactive"
                } else {
                    "batch"
                }
                .into(),
            ),
            time_ms: data.time_ms,
            memory_bytes: data.memory_bytes,
            samples: pairs,
            checker: None,
            attachment: None,
            fetched_at: provenance.fetched_at.clone(),
        }),
        provenance,
        warnings,
        availability,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_sensitive_native_grammar_and_keys() {
        for native in [
            "0002".into(),
            "ITP1_2_A".into(),
            "CGL_3_B".into(),
            "2881".into(),
            "a".repeat(32),
        ] {
            let identity = RemoteIdentity::parse(&format!("aoj:{native}")).unwrap();
            assert_eq!(identity.native(), native);
            assert_eq!(identity.directory().as_str(), format!("aoj-{native}"));
            assert!(crate::names::ContestIdentity::parse(&identity.to_string()).is_err());
            let Resolved::Problem(reference) = super::super::resolve(&format!(
                "https://onlinejudge.u-aizu.ac.jp/problems/{native}"
            ))
            .unwrap() else {
                panic!("problem")
            };
            assert_eq!(reference.identity, identity);
        }
        for native in [
            "".into(),
            "_x".into(),
            "a-b".into(),
            "é".into(),
            "a".repeat(33),
        ] {
            assert!(RemoteIdentity::parse(&format!("aoj:{native}")).is_err());
        }
        assert_eq!(
            crate::names::collision_key("aoj-A"),
            crate::names::collision_key("aoj-a")
        );
        assert_ne!(
            RemoteIdentity::parse("aoj:A").unwrap(),
            RemoteIdentity::parse("aoj:a").unwrap()
        );
    }

    #[test]
    fn numeric_scaling_is_exact_and_bounded() {
        for (text, scale, expected) in [
            ("0.125", 1000, Some(125)),
            ("0.0001", 1000, None),
            ("1e-3", 1000, Some(1)),
            ("1e3", 1000, Some(1_000_000)),
            ("0.5", 1024, Some(512)),
            ("0.1", 1024, None),
            ("-1", 1000, None),
            ("0", 1000, None),
            ("1e40", 1000, None),
        ] {
            let value: Value = serde_json::from_str(text).unwrap();
            assert_eq!(limit(&value, scale), expected, "{text}");
        }
    }
}
