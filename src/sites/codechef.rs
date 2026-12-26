//! CodeChef's public PRACTICE API; HTML statement endpoints are never requested.
use super::{
    Availability, Fetched, Problem, ProblemRef,
    adapter::{fail, provenance},
    api,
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
        "https://www.codechef.com/api/contests/PRACTICE/problems/{}",
        reference.identity.native()
    );
    let response = http
        .get(
            Host::CodeChef,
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
    if object.get("status").and_then(Value::as_str) == Some("error") {
        return Err(fail("not_found", ""));
    }
    if object.get("status").and_then(Value::as_str) != Some("success")
        || object.get("problem_code").and_then(Value::as_str) != Some(reference.identity.native())
    {
        return Err(api::bad());
    }
    let mut warnings = Vec::new();
    let title = api::title(
        object
            .get("problem_name")
            .and_then(Value::as_str)
            .ok_or_else(api::bad)?,
        &mut warnings,
    );
    let time_ms = object
        .get("max_timelimit")
        .and_then(Value::as_str)
        .and_then(api::seconds);
    api::limits(time_ms, None, false, &mut warnings);
    let samples = samples(&value, &mut warnings)?;
    if samples.is_empty() {
        warnings.push("no_samples".into());
    }
    let availability = Availability {
        title: title.is_some(),
        kind: true,
        time_ms: time_ms.is_some(),
        memory_bytes: false,
    };
    Ok(Fetched {
        parsed: Box::new(Problem {
            io: Some(crate::report::FileIo::default()),
            identity: reference.identity.to_string(),
            url: reference.url.clone(),
            title,
            kind: Some("batch".into()),
            time_ms,
            memory_bytes: None,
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
fn samples(value: &Value, warnings: &mut Vec<String>) -> Result<Vec<[Vec<u8>; 2]>, Failure> {
    let unparsed = |warnings: &mut Vec<String>| {
        warnings.push("samples_unparsed".into());
        Ok(Vec::new())
    };
    let Some(entries) = value
        .get("problemComponents")
        .and_then(|v| v.get("sampleTestCases"))
        .and_then(Value::as_array)
    else {
        return unparsed(warnings);
    };
    let mut pairs = Vec::new();
    for entry in entries {
        if entry.get("isDeleted").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let (Some(input), Some(output)) = (
            entry.get("input").and_then(Value::as_str),
            entry.get("output").and_then(Value::as_str),
        ) else {
            return unparsed(warnings);
        };
        if pairs.len() == 64 {
            return Err(fail("parser_failure", "too_many_samples"));
        }
        pairs.push(api::pair(input, output)?);
    }
    Ok(pairs)
}
