//! LibreOJ's public, read-only POST API.
use super::{
    Availability, Document, Fetched, ProblemRef,
    adapter::{classify, collapse, fail, provenance},
};
use crate::{
    http::{Failure, cache::CachedDispatcher, dispatcher::Policy},
    storage::fetch::engine::ParsedProblem,
    supervisor::CancelToken,
};
use reqwest::{Url, header::HeaderMap};
use serde_json::Value;

pub(crate) const API: &str = "https://api.loj.ac/api/problem/getProblem";

struct ProblemRequest<'a>(&'a ProblemRef);
impl Policy for ProblemRequest<'_> {
    fn redirect(&self, target: &Url) -> Result<(), Failure> {
        if target.as_str() == API {
            Ok(())
        } else {
            Err(fail("unrecognized", "redirect"))
        }
    }
    fn follows_redirects(&self) -> bool {
        false
    }
    fn body(&self, _: u16, _: &HeaderMap, bytes: &[u8]) -> Result<(), Failure> {
        // Classify API errors and identity mismatches before cache publication.
        parse(bytes, self.0).map(|_| ())
    }
}

fn limit(value: &Value, scale: i64) -> Option<i64> {
    value
        .as_i64()?
        .checked_mul(scale)
        .filter(|n| (1..=1 << 53).contains(n))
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
fn parse(
    bytes: &[u8],
    reference: &ProblemRef,
) -> Result<(Box<ParsedProblem>, Vec<String>), Failure> {
    let data: Value = match serde_json::from_slice(bytes) {
        Ok(data) => data,
        Err(_) => {
            if let Ok(doc) = Document::parse(bytes, None) {
                classify(&doc, &[("challenge", super::cses::markers::CHALLENGE)])?;
            }
            return Err(fail("parser_failure", "metadata"));
        }
    };
    if !data.is_object() {
        return Err(fail("parser_failure", "metadata"));
    }
    if let Some(error) = data.get("error") {
        return Err(if error.as_str() == Some("NO_SUCH_PROBLEM") {
            fail("not_found", "")
        } else {
            fail("parser_failure", "metadata")
        });
    }
    if data["meta"]["displayId"].as_u64() != reference.identity.native().parse().ok() {
        return Err(fail("unrecognized", "redirect"));
    }
    let kind = match data["meta"]["type"].as_str() {
        Some("Traditional") => "batch",
        Some("Interaction") => "interactive",
        _ => return Err(fail("unsupported", "kind")),
    };
    let mut warnings = Vec::new();
    let title = collapse(
        data["localizedContentsOfLocale"]["title"]
            .as_str()
            .unwrap_or(""),
    );
    let title = if title.is_empty() || title.len() > 1024 {
        warnings.push("title_unparsed".into());
        None
    } else {
        Some(title)
    };
    let time_ms = limit(&data["judgeInfo"]["timeLimit"], 1);
    let memory_bytes = limit(&data["judgeInfo"]["memoryLimit"], 1 << 20);
    if time_ms.is_none() {
        warnings.push("limits_unparsed{time_ms}".into());
    }
    if memory_bytes.is_none() {
        warnings.push("limits_unparsed{memory_bytes}".into());
    }
    match data["judgeInfo"]["checker"]["type"].as_str() {
        Some("custom") => warnings.push("multiple_answers_hint".into()),
        Some("floats") => warnings.push("tolerance_hint".into()),
        _ => {}
    }
    let mut samples = Vec::new();
    if kind == "interactive" {
        warnings.push("interactive_samples_skipped".into());
    } else {
        let pairs = data["samples"]
            .as_array()
            .filter(|pairs| pairs.len() <= 64)
            .ok_or_else(|| fail("parser_failure", "pairing"))?;
        for pair in pairs {
            samples.push([sample(&pair["inputData"])?, sample(&pair["outputData"])?]);
        }
        if samples.is_empty() {
            warnings.push("no_samples".into());
        }
    }
    Ok((
        Box::new(ParsedProblem {
            io: Some(crate::report::FileIo::default()),
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some(kind.into()),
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

pub(crate) async fn fetch(
    http: &mut CachedDispatcher,
    reference: &ProblemRef,
    cancel: &CancelToken,
) -> Result<Fetched<Box<ParsedProblem>>, Failure> {
    let response = http
        .post_loj(&reference.identity, &ProblemRequest(reference), cancel)
        .await?;
    let provenance = provenance(API, &response)?;
    let (mut parsed, warnings) = parse(&response.body, reference)?;
    parsed.fetched_at.clone_from(&provenance.fetched_at);
    let availability = Availability {
        title: parsed.title.is_some(),
        kind: parsed.kind.is_some(),
        time_ms: parsed.time_ms.is_some(),
        memory_bytes: parsed.memory_bytes.is_some(),
    };
    Ok(Fetched {
        parsed,
        provenance,
        warnings,
        availability,
    })
}
