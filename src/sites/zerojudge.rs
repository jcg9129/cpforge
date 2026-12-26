//! ZeroJudge's public problem API with explicit identity and judge-mode checks.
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
        "https://zerojudge.tw/ShowProblem.api?problemid={}",
        reference.identity.native()
    );
    let response = http
        .get(
            Host::ZeroJudge,
            &url,
            &api::Request {
                url: &url,
                reference,
                login: "/Login",
            },
            cancel,
        )
        .await?;
    let provenance = provenance(&url, &response)?;
    let value = api::document(&response.body)?;
    if value.get("success").and_then(Value::as_bool) != Some(true) {
        return Err(api::bad());
    }
    let result = value
        .get("data")
        .and_then(|v| v.get("result"))
        .and_then(Value::as_object)
        .ok_or_else(api::bad)?;
    if result.get("problemid").and_then(Value::as_str) != Some(reference.identity.native()) {
        return Err(api::bad());
    }
    let title_text = result
        .get("title")
        .and_then(Value::as_str)
        .ok_or_else(api::bad)?;
    let mode = result
        .get("judgemode")
        .and_then(Value::as_str)
        .ok_or_else(api::bad)?;
    let memory = result
        .get("memorylimit")
        .filter(|v| v.is_number())
        .ok_or_else(api::bad)?;
    let testdata = result
        .get("testdataPairs")
        .and_then(Value::as_array)
        .ok_or_else(api::bad)?;
    let strings = |key| -> Result<Vec<&str>, Failure> {
        result
            .get(key)
            .and_then(Value::as_array)
            .ok_or_else(api::bad)?
            .iter()
            .map(|v| v.as_str().ok_or_else(api::bad))
            .collect()
    };
    let inputs = strings("sampleinputs")?;
    let outputs = strings("sampleoutputs")?;
    if !matches!(mode, "Tolerant" | "Strict") {
        return Err(fail("unsupported", "kind"));
    }
    let mut warnings = Vec::new();
    let title = api::title(title_text, &mut warnings);
    let memory_bytes = api::number(memory, 1048576.0, false);
    // Each limit is scaled from its decimal JSON spelling (exact, rounded half
    // up), never through floating-point multiplication.
    let time_ms = testdata
        .iter()
        .try_fold(None::<i64>, |maximum, item| {
            let value = item
                .get("timelimit")
                .filter(|v| v.as_f64().is_some_and(|s| s.is_finite() && s > 0.0))?;
            let ms = api::milliseconds(&value.to_string())?;
            Some(Some(maximum.map_or(ms, |m| m.max(ms))))
        })
        .flatten()
        .filter(|ms| *ms > 0);
    api::limits(time_ms, memory_bytes, true, &mut warnings);
    if inputs.len() != outputs.len() {
        return Err(fail("parser_failure", "pairing"));
    }
    if inputs.len() > 64 {
        return Err(fail("parser_failure", "too_many_samples"));
    }
    let samples = inputs
        .into_iter()
        .zip(outputs)
        .map(|(a, b)| api::pair(a, b))
        .collect::<Result<Vec<_>, _>>()?;
    if samples.is_empty() {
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
            kind: Some("batch".into()),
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
