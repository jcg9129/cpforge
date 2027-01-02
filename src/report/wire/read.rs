//! Strict report readers. Pruning uses only the version prefix; rerun sources
//! require complete document validation before their entries can be selected.
pub use super::judging::{
    read_aggregate_score, read_check_config, read_judge, read_judge_result, read_judged_check,
    read_validation,
};
pub use super::roles::{read_judge_warning, read_role, read_roles};
pub use super::session::{read_rerun, read_session, read_session_fact};
use super::value::{Error, Result};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use std::collections::BTreeSet;
use std::fmt;

mod job;
#[cfg(feature = "ui")]
pub(crate) use job::stream_event as validate_stream_event;
mod spec;
pub(crate) use spec::spec_digest;

#[derive(Debug)]
struct Unique(serde_json::Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON with unique members and integer numbers")
            }
            fn visit_unit<E: de::Error>(self) -> std::result::Result<Unique, E> {
                Ok(Unique(serde_json::Value::Null))
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_f64<E: de::Error>(self, _: f64) -> std::result::Result<Unique, E> {
                Err(E::custom("fraction/exponent number"))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Unique, A::Error> {
                let mut v = Vec::new();
                while let Some(Unique(item)) = a.next_element()? {
                    v.push(item);
                }
                Ok(Unique(v.into()))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Unique, A::Error> {
                let mut keys = BTreeSet::new();
                let mut v = serde_json::Map::new();
                while let Some(key) = a.next_key::<String>()? {
                    if !keys.insert(key.clone()) {
                        return Err(de::Error::custom("duplicate member"));
                    }
                    let Unique(item) = a.next_value()?;
                    v.insert(key, item);
                }
                Ok(Unique(v.into()))
            }
        }
        d.deserialize_any(V)
    }
}
pub fn read_json(bytes: &[u8]) -> Result<serde_json::Value> {
    read_json_detailed(bytes)
        .map_err(|_| Error("invalid JSON, duplicate member or non-integer number"))
}
/// Preserve the parser's diagnostic for document readers with reason tokens.
pub(crate) fn read_json_detailed(
    bytes: &[u8],
) -> std::result::Result<serde_json::Value, serde_json::Error> {
    serde_json::from_slice::<Unique>(bytes).map(|v| v.0)
}
/// Validate document versions and supported job report extensions.
/// Other document-specific members still require their own readers.
pub fn read_document_kind(bytes: &[u8]) -> Result<crate::report::DocumentKind> {
    let value = read_json(bytes)?;
    let schema = value.get("schema").and_then(serde_json::Value::as_u64);
    let supported = schema == Some(1)
        || (schema == Some(2)
            && matches!(
                value["document"].as_str(),
                Some("job_report" | "fetch" | "status" | "ls" | "search")
            ));
    let supported = supported
        || (schema == Some(4) && value["document"] == "job_report")
        || (matches!(schema, Some(3 | 4)) && value["document"] == "fetch")
        || (schema == Some(3)
            && matches!(
                value["document"].as_str(),
                Some("status" | "ls" | "job_report")
            ));
    if !supported
        || !matches!(
            value.get("platform").and_then(serde_json::Value::as_str),
            Some("unix" | "windows")
        )
    {
        return Err(Error("unsupported document envelope"));
    }
    validate_fetch_extensions(&value)?;
    validate_query_extensions(&value)?;
    let kind = enumeration(member(&value, "document")?)?;
    if kind == crate::report::DocumentKind::JobReport {
        super::playback::envelope(&value)?;
        validate_file_io_members(&value)?;
        super::judging::validate_members(&value)?;
    }
    if kind == crate::report::DocumentKind::CacheClear {
        read_cache_clear(bytes)?;
    }
    if kind == crate::report::DocumentKind::Contests {
        read_contests(bytes)?;
    }
    if kind == crate::report::DocumentKind::Listen {
        read_listen(bytes)?;
    }
    if kind == crate::report::DocumentKind::Tabs {
        read_tabs(bytes)?;
    }
    Ok(kind)
}

/// Validate the complete schema-1 contest listing, including identity/URL pairs.
pub fn read_contests(bytes: &[u8]) -> Result<super::ContestsDocument> {
    let value = read_json(bytes)?;
    let result: super::ContestsDocument =
        serde_json::from_value(value.clone()).map_err(|_| Error("invalid contests document"))?;
    super::contests::validate(&result)?;
    let expected = serde_json::to_value(&result).map_err(|_| Error("invalid contests document"))?;
    super::value::required(&value, &expected)?;
    Ok(result)
}

/// Validate the complete schema-1 workspace tab listing.
pub fn read_tabs(bytes: &[u8]) -> Result<super::TabsDocument> {
    let value = read_json(bytes)?;
    let result: super::TabsDocument =
        serde_json::from_value(value.clone()).map_err(|_| Error("invalid tabs document"))?;
    super::tabs::validate(&result)?;
    let expected = serde_json::to_value(&result).map_err(|_| Error("invalid tabs document"))?;
    super::value::required(&value, &expected)?;
    Ok(result)
}

pub fn read_cache_clear(bytes: &[u8]) -> Result<super::CacheClear> {
    if bytes.len() > 256 {
        return Err(Error("cache clear document exceeds bound"));
    }
    let value = read_json(bytes)?;
    if member(&value, "schema")?.as_u64() != Some(1)
        || member(&value, "document")?.as_str() != Some("cache_clear")
        || !matches!(
            member(&value, "platform")?.as_str(),
            Some("unix" | "windows")
        )
    {
        return Err(Error("invalid cache clear envelope"));
    }
    let result = super::CacheClear {
        removed: read_u64(member(&value, "removed")?)?,
        bytes: read_u64(member(&value, "bytes")?)?,
        busy: read_u64(member(&value, "busy")?)?,
        errors: read_u64(member(&value, "errors")?)?,
        exit: read_u32(member(&value, "exit")?)?,
    };
    if !matches!(result.exit, 0 | 6 | 8) {
        return Err(Error("invalid cache clear exit"));
    }
    Ok(result)
}

pub(super) fn member<'a>(value: &'a serde_json::Value, key: &str) -> Result<&'a serde_json::Value> {
    value.get(key).ok_or(Error("missing required member"))
}
fn string(value: &serde_json::Value) -> Result<&str> {
    value.as_str().ok_or(Error("expected string"))
}
fn enumeration<T: serde::de::DeserializeOwned>(value: &serde_json::Value) -> Result<T> {
    string(value)?;
    serde_json::from_value(value.clone()).map_err(|_| Error("unknown enum value"))
}
fn os_error(value: &serde_json::Value) -> Result<i32> {
    value
        .as_i64()
        .and_then(|v| v.try_into().ok())
        .ok_or(Error("invalid i32"))
}
pub fn read_file_io(value: &serde_json::Value) -> Result<crate::report::FileIo> {
    let name = |key| -> Result<Option<crate::names::PortableComponent>> {
        let v = member(value, key)?;
        if v.is_null() {
            return Ok(None);
        }
        crate::names::PortableComponent::new(string(v)?)
            .map(Some)
            .map_err(|_| Error("invalid file-I/O name"))
    };
    let io = crate::report::FileIo {
        input: name("input")?,
        output: name("output")?,
    };
    super::io::config(&io)?;
    if string(member(value, "stdin")?)? != io.stdin_token() {
        return Err(Error("file-I/O stdin does not match input"));
    }
    Ok(io)
}
pub fn read_output_file(value: &serde_json::Value) -> Result<crate::report::OutputFile> {
    use crate::report::OutputFile as O;
    if value.get("source").and_then(serde_json::Value::as_str) == Some("submitted") {
        use crate::report::SubmittedOutput as S;
        for key in ["path", "bytes", "sha256", "budget", "os_error"] {
            member(value, key)?;
        }
        let state = match string(member(value, "kind")?)? {
            "captured" => S::Captured {
                bytes: read_u64(member(value, "bytes")?)?,
                sha256: super::roles::read_hash(member(value, "sha256")?)?,
                path: string(member(value, "path")?)?.into(),
            },
            "missing" => S::Missing,
            "too_large" => S::TooLarge {
                bytes: read_u64(member(value, "bytes")?)?,
            },
            "io_error" => S::IoError {
                os_error: if member(value, "os_error")?.is_null() {
                    None
                } else {
                    Some(os_error(member(value, "os_error")?)?)
                },
            },
            _ => return Err(Error("invalid submitted output kind")),
        };
        let output = O::Submitted {
            state: Box::new(state),
            budget: read_u64(member(value, "budget")?)?,
        };
        let encoded = super::io::output_file(&output)?;
        let expected: serde_json::Value = serde_json::from_slice(&super::value::encode(&encoded))
            .map_err(|_| Error("invalid submitted output"))?;
        for key in ["path", "bytes", "sha256", "os_error"] {
            if value.get(key) != expected.get(key) {
                return Err(Error("invalid submitted output fields"));
            }
        }
        return Ok(output);
    }
    if string(member(value, "source")?)? != "collected" {
        return Err(Error("invalid output source"));
    }
    let output = match string(member(value, "kind")?)? {
        "collected" => {
            let hex = string(member(value, "sha256")?)?;
            if hex.len() != 64
                || !hex
                    .bytes()
                    .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v))
            {
                return Err(Error("invalid hex64"));
            }
            let mut sha256 = [0; 32];
            for (i, byte) in sha256.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)
                    .map_err(|_| Error("invalid hex64"))?;
            }
            O::Collected {
                bytes: read_u64(member(value, "bytes")?)?,
                sha256,
                path: string(member(value, "path")?)?.to_owned(),
            }
        }
        "missing" => O::Missing,
        "misnamed" => O::Misnamed,
        "too_many_entries" => O::TooManyEntries,
        "not_regular" => O::NotRegular {
            file_type: enumeration(member(value, "type")?)?,
        },
        "unreadable" => O::Unreadable {
            os_error: os_error(member(value, "os_error")?)?,
        },
        "too_large" => O::TooLarge {
            bytes: read_u64(member(value, "bytes")?)?,
            budget: read_u64(member(value, "budget")?)?,
        },
        "not_collected" => {
            let error = member(value, "os_error")?;
            O::NotCollected {
                reason: enumeration(member(value, "reason")?)?,
                os_error: if error.is_null() {
                    None
                } else {
                    Some(os_error(error)?)
                },
            }
        }
        "not_attempted" => O::NotAttempted,
        _ => return Err(Error("unknown output-file outcome")),
    };
    super::io::output_file(&output)?;
    Ok(output)
}
pub fn read_output_rejected(value: &serde_json::Value) -> Result<crate::report::CheckKind> {
    if string(member(value, "kind")?)? != "output_rejected" {
        return Err(Error("expected output_rejected"));
    }
    Ok(crate::report::CheckKind::OutputRejected {
        reason: enumeration(member(value, "reason")?)?,
    })
}
pub fn read_io_scratch(value: &serde_json::Value) -> Result<super::Warning> {
    if string(member(value, "kind")?)? != "io_scratch" {
        return Err(Error("expected io_scratch"));
    }
    let run = string(member(value, "run")?)?;
    super::schema::run_id(run)?;
    let message = string(member(value, "message")?)?;
    if super::value::encode(&super::value::s(message)).len() > 260 {
        return Err(Error("warning message exceeds bound"));
    }
    Ok(super::Warning {
        kind: super::WarningKind::IoScratch {
            run: run.to_owned(),
            detail: enumeration(member(value, "detail")?)?,
        },
        message: message.to_owned(),
    })
}
pub fn read_budget_streams(value: &serde_json::Value) -> Result<crate::report::BudgetStreams> {
    use crate::report::BudgetStreams;
    if string(member(value, "kind")?)? != "output_budget" {
        return Err(Error("expected output_budget"));
    }
    let array = member(value, "streams")?
        .as_array()
        .ok_or(Error("expected streams array"))?;
    let mut streams = BudgetStreams {
        stdout: false,
        stderr: false,
        output_file: false,
    };
    for value in array {
        match string(value)? {
            "stdout" => streams.stdout = true,
            "stderr" => streams.stderr = true,
            "output_file" => streams.output_file = true,
            _ => return Err(Error("unknown budget stream")),
        }
    }
    let expected: Vec<_> = streams
        .streams()
        .map(|v| serde_json::Value::from(v.wire_token()))
        .collect();
    if *array != expected
        || streams.primary().map(|v| v.wire_token()) != Some(string(member(value, "stream")?)?)
    {
        return Err(Error("invalid budget stream ordering or primary"));
    }
    Ok(streams)
}

/// Validate all file-I/O additions while retaining the legacy report profile.
/// Unknown members remain ignorable, as required by §3.5.
fn validate_file_io_members(value: &serde_json::Value) -> Result<()> {
    let io = value
        .get("target")
        .and_then(|v| v.get("io"))
        .filter(|v| !v.is_null())
        .map(read_file_io)
        .transpose()?;
    if io.is_some()
        && (!matches!(
            value.get("command").and_then(serde_json::Value::as_str),
            Some("test" | "submit_prep")
        ) || value
            .get("problem")
            .and_then(|v| v.get("kind"))
            .and_then(serde_json::Value::as_str)
            == Some("interactive"))
    {
        return Err(Error("file I/O is only applied to test jobs"));
    }
    let files = value["target"]["kind"] == "files";
    if files {
        let target = &value["target"];
        let pattern = super::judging::read_text(member(target, "pattern")?, 1024, false)?;
        if pattern.len != pattern.head.len() as u64 {
            return Err(Error("truncated file target pattern"));
        }
        crate::config::output_only::validate_pattern(
            std::str::from_utf8(&pattern.head).map_err(|_| Error("invalid file target pattern"))?,
        )
        .map_err(Error)?;
        if target["name"] != "solution"
            || value["problem"]["kind"] != "output_only"
            || !value["build"].is_null()
            || target["build_free"] != true
            || ["language", "profile", "run_deadline", "io"]
                .iter()
                .any(|key| !target[*key].is_null())
            || target["local_limits"]
                .as_array()
                .is_none_or(|v| !v.is_empty())
        {
            return Err(Error("file target has program evidence"));
        }
        if value["executions"].as_array().is_some_and(|executions| {
            executions.iter().any(|execution| {
                matches!(execution["role"]["kind"].as_str(), Some("test" | "build"))
            })
        }) {
            return Err(Error("file target has a solution execution"));
        }
    }
    if let Some(tests) = value.get("tests").and_then(serde_json::Value::as_array) {
        for test in tests {
            let output = test
                .get("output_file")
                .filter(|v| !v.is_null())
                .map(read_output_file)
                .transpose()?;
            if output.is_some() != (files || io.as_ref().is_some_and(|io| io.output.is_some())) {
                return Err(Error("output-file evidence does not match target I/O"));
            }
            if files {
                if !member(test, "class")?.is_null()
                    || !member(test, "solution")?.is_null()
                    || !matches!(output, Some(crate::report::OutputFile::Submitted { .. }))
                {
                    return Err(Error(
                        "file target has solution evidence or collected output",
                    ));
                }
                if let Some(crate::report::OutputFile::Submitted { state, .. }) = &output {
                    if let crate::report::SubmittedOutput::Captured { path, .. } = state.as_ref() {
                        if path.as_str()
                            != format!("inputs/outputs/{}.out", string(member(test, "id")?)?)
                        {
                            return Err(Error("submitted output belongs to another test"));
                        }
                    }
                }
            } else if matches!(output, Some(crate::report::OutputFile::Submitted { .. })) {
                return Err(Error("submitted output requires file target"));
            }
            if io.is_some() || files {
                member(test, "output_file")?;
            }
            let missing_check =
                test["check"]["kind"] == "failed" && test["check"]["reason"] == "missing_output";
            let missing_verdict = test["verdict"]["kind"] == "wrong_answer"
                && test["verdict"]["reason"] == "missing_output";
            if missing_check != missing_verdict
                || (missing_check
                    && !matches!(&output,
                    Some(crate::report::OutputFile::Submitted { state, .. })
                        if matches!(state.as_ref(), crate::report::SubmittedOutput::Missing)))
            {
                return Err(Error("missing submitted output does not match verdict"));
            }
            if test["verdict"]["kind"] == "output_rejected"
                && (!files || test["check"]["kind"] != "output_rejected")
            {
                return Err(Error(
                    "output rejection verdict does not match submitted capture",
                ));
            }
            if let Some(check) = test.get("check").filter(|v| {
                v.get("kind").and_then(serde_json::Value::as_str) == Some("output_rejected")
            }) {
                if let crate::report::CheckKind::OutputRejected { reason } =
                    read_output_rejected(check)?
                {
                    let rejected = match output.as_ref() {
                        Some(crate::report::OutputFile::Submitted { state, .. })
                            if matches!(
                                state.as_ref(),
                                crate::report::SubmittedOutput::TooLarge { .. }
                            ) =>
                        {
                            Some(crate::report::OutputRejectReason::TooLarge)
                        }
                        other => other.and_then(crate::report::OutputFile::rejection_reason),
                    };
                    if rejected != Some(reason) {
                        return Err(Error("output rejection does not match collection"));
                    }
                }
            }
            if matches!(output, Some(crate::report::OutputFile::TooLarge { .. }))
                && matches!(
                    test.get("class")
                        .and_then(|v| v.get("kind"))
                        .and_then(serde_json::Value::as_str),
                    Some("exited_zero" | "nonzero_exit" | "signal")
                )
            {
                return Err(Error("oversized output did not raise the test class"));
            }
            if let Some(class) = test.get("class").filter(|v| {
                v.get("kind").and_then(serde_json::Value::as_str) == Some("output_budget")
            }) {
                let streams = read_budget_streams(class)?;
                if streams.output_file
                    != matches!(output, Some(crate::report::OutputFile::TooLarge { .. }))
                {
                    return Err(Error("output-file budget stream does not match collection"));
                }
            }
        }
    }
    if let Some(executions) = value
        .get("executions")
        .and_then(serde_json::Value::as_array)
    {
        for entry in executions {
            for class in [
                entry.get("class"),
                entry.get("summary").and_then(|v| v.get("class")),
            ]
            .into_iter()
            .flatten()
            {
                if class.get("kind").and_then(serde_json::Value::as_str) == Some("output_budget")
                    && read_budget_streams(class)?.output_file
                {
                    return Err(Error("output_file stream is only valid in a test class"));
                }
            }
        }
    }
    if let Some(warnings) = value.get("warnings").and_then(serde_json::Value::as_array) {
        for warning in warnings {
            if warning.get("kind").and_then(serde_json::Value::as_str) == Some("io_scratch") {
                read_io_scratch(warning)?;
            }
        }
    }
    Ok(())
}

pub fn read_u64(value: &serde_json::Value) -> Result<u64> {
    let s = value
        .as_str()
        .ok_or(Error("u64 must be a decimal string"))?;
    unsigned(s)?;
    s.parse().map_err(|_| Error("u64 out of range"))
}
pub fn read_i64(value: &serde_json::Value) -> Result<i64> {
    let s = value
        .as_str()
        .ok_or(Error("i64 must be a decimal string"))?;
    let digits = s.strip_prefix('-').unwrap_or(s);
    unsigned(digits)?;
    if s == "-0" {
        return Err(Error("negative zero"));
    }
    s.parse().map_err(|_| Error("i64 out of range"))
}
fn unsigned(s: &str) -> Result<()> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0'))
    {
        return Err(Error("non-canonical decimal string"));
    }
    Ok(())
}
pub fn read_u32(value: &serde_json::Value) -> Result<u32> {
    value
        .as_u64()
        .and_then(|v| v.try_into().ok())
        .ok_or(Error("invalid u32"))
}

pub fn read_stage(v: &serde_json::Value) -> Result<crate::jobs::engine::Stage> {
    use crate::jobs::engine::Stage as S;
    match string(v)? {
        "build" => Ok(S::Build),
        "generator" => Ok(S::Generator),
        "brute" => Ok(S::Brute),
        "run" => Ok(S::Run),
        "command" => Ok(S::Command),
        "hook" => Ok(S::Hook),
        "checker" => Ok(S::Checker),
        "validator" => Ok(S::Validator),
        "interactor" => Ok(S::Interactor),
        "bridge" => Ok(S::Bridge),
        "submit_probe" => Ok(S::SubmitProbe),
        "submit" => Ok(S::Submit),
        _ => Err(Error("unknown execution stage")),
    }
}
pub fn read_execution_role(v: &serde_json::Value) -> Result<crate::jobs::engine::Role> {
    use crate::jobs::engine::Role as R;
    let id = |key| -> Result<String> {
        let s = string(member(v, key)?)?;
        super::value::ident(s)?;
        Ok(s.into())
    };
    let role = match string(member(v, "kind")?)? {
        "session" => R::Session {
            session: read_u32(member(v, "session")?)?,
        },
        "build" => R::Build,
        "submit_probe" => R::SubmitProbe,
        "submit" => R::Submit,
        "raw" => R::Raw,
        "test" if v.get("pass").is_some() => R::Pass {
            test: id("test")?,
            pass: read_u32(member(v, "pass")?)?,
        },
        "test" => R::Test { test: id("test")? },
        "bridge" => R::Bridge { test: id("test")? },
        "role_build" => R::RoleBuild {
            role: enumeration(member(v, "role")?)?,
        },
        "checker" => R::Checker { test: id("test")? },
        "validator" => R::Validator { test: id("test")? },
        "interactor" => R::Interactor { test: id("test")? },
        "command" => R::Command {
            test: if member(v, "test")?.is_null() {
                None
            } else {
                Some(id("test")?)
            },
            iteration: read_u32(member(v, "iteration")?)?,
        },
        "hook" => R::Hook {
            name: id("name")?,
            trigger: string(member(v, "trigger")?)?.into(),
        },
        _ => return Err(Error("unknown execution role")),
    };
    super::run::role(&role)?;
    Ok(role)
}
/// Run-start fields are shared by solution, judge and session runs (§A.4).
pub fn validate_run_started(bytes: &[u8]) -> Result<()> {
    if bytes.len() > super::EVENT_BOUND {
        return Err(Error("event exceeds bound"));
    }
    let v = read_json(bytes)?;
    if string(member(&v, "event")?)? != "run_started" {
        return Err(Error("expected run_started"));
    }
    read_u64(member(&v, "seq")?)?;
    super::schema::run_id(string(member(&v, "run")?)?)?;
    read_u32(member(&v, "execution")?)?;
    super::run::stage_role(
        read_stage(member(&v, "stage")?)?,
        &read_execution_role(member(&v, "role")?)?,
    )?;
    super::roles::read_hash(member(&v, "digest")?)?;
    job::stream_event(&v)?;
    Ok(())
}

/// Classifies the canonical report prefix without reading beyond 32 bytes.
/// This identifies a version only; it does not validate a complete report.
/// Unknown/newer versions must be protected by the pruning caller.
pub fn report_schema_prefix(bytes: &[u8]) -> Result<u32> {
    let bytes = &bytes[..bytes.len().min(32)];
    let rest = bytes
        .strip_prefix(b"{\"schema\":")
        .ok_or(Error("invalid report prefix"))?;
    let end = rest
        .iter()
        .position(|b| !b.is_ascii_digit())
        .ok_or(Error("incomplete schema prefix"))?;
    let digits = std::str::from_utf8(&rest[..end]).map_err(|_| Error("invalid schema"))?;
    unsigned(digits)?;
    let schema = digits.parse().map_err(|_| Error("schema out of range"))?;
    const EXPECTED: &[u8] = b",\"document\":\"job_report\"";
    let suffix = &rest[end..];
    let complete = suffix.starts_with(EXPECTED);
    // Only a full 32-byte window may end inside the document name: a long
    // future version is identified before the name fits. Shorter input is a
    // truncated file, never a report.
    let cut = bytes.len() == 32 && EXPECTED.starts_with(suffix);
    if !(complete || cut) {
        return Err(Error("invalid report document prefix"));
    }
    Ok(schema)
}

/// Load a persisted job report with the same regular-file, nonblocking reader
/// as workspace records, bounded by the largest permitted report reservation.
pub fn read_job_report(path: &std::path::Path) -> std::result::Result<serde_json::Value, String> {
    use crate::storage::{RecordBytes, read_record_bytes_with_limit};
    let bytes =
        match read_record_bytes_with_limit(path, (super::REPORT_RESERVATION_CAP / 2) as usize) {
            RecordBytes::Present(bytes) => bytes,
            RecordBytes::Missing => return Err("missing report.json".into()),
            RecordBytes::Unreadable(error) => {
                return Err(format!("unreadable report.json: {error}"));
            }
            RecordBytes::TooLarge => return Err("report.json exceeds report cap".into()),
        };
    let value = read_json(&bytes).map_err(|e| e.to_string())?;
    validate_job_source(&value, bytes.len()).map_err(|e| e.to_string())?;
    Ok(value)
}

pub(crate) fn validate_job_source(v: &serde_json::Value, bytes: usize) -> Result<()> {
    job::validate(v)?;
    validate_file_io_members(v)?;
    super::judging::validate_members(v)?;
    let command = match string(&v["command"])? {
        "submit_prep" => crate::report::JobKind::Submit,
        command => command
            .parse::<crate::report::JobKind>()
            .map_err(|_| Error("invalid job command"))?,
    };
    let job = member(v, "job")?;
    let id = string(member(job, "id")?)?;
    if job["kind"] != command.wire_token() || job["dir"] != format!(".cpforge/runs/{id}") {
        return Err(Error("inconsistent report job identity"));
    }
    let executions = member(v, "executions")?
        .as_array()
        .ok_or(Error("expected executions"))?;
    for (index, execution) in executions.iter().enumerate() {
        if read_u32(member(execution, "index")?)? as usize != index {
            return Err(Error("invalid execution index"));
        }
    }
    let tests = member(v, "tests")?
        .as_array()
        .ok_or(Error("expected tests"))?;
    for test in tests {
        if !matches!(
            test["answer"].as_str(),
            Some("absent" | "empty" | "present")
        ) || ((test["answer"] == "absent") != test["answer_sha256"].is_null())
        {
            return Err(Error("inconsistent answer hash"));
        }
        let first = read_u32(&test["executions"]["first"])? as usize;
        let count = read_u32(&test["executions"]["count"])? as usize;
        if (count == 0 && v["target"]["kind"] != "files")
            || first > executions.len()
            || count > executions.len() - first
        {
            return Err(Error("invalid test execution range"));
        }
    }
    let aggregates = member(v, "aggregates")?
        .as_array()
        .ok_or(Error("expected aggregates"))?;
    // Test entries keep their planned interactive allowance after a skipped pair.
    let shape = super::ReportShape {
        validator: tests.iter().any(|t| !t["validation"].is_null()),
        judges: tests
            .iter()
            .filter_map(|t| t["judges"].as_array().map(Vec::len))
            .max()
            .unwrap_or(0)
            .try_into()
            .map_err(|_| Error("too many judges"))?,
        interactive: !v["target"]["check"]["interactive"].is_null(),
        persistent: v["target"]["check"]["interactive"]["persistent"] == true,
        output_file: v["target"]["kind"] == "files" || !v["target"]["io"]["output"].is_null(),
        overrides: tests.iter().any(|t| !t["check_override"].is_null()),
        named_roles: v["roles"].as_array().map_or(0, |roles| {
            roles.iter().filter(|r| !r["name"].is_null()).count()
        }) as u8,
        groups: v["result"]["score"]["groups"]
            .as_array()
            .map_or(0, Vec::len) as u8,
        group_members: v["result"]["score"]["groups"]
            .as_array()
            .map_or(0, |groups| {
                groups
                    .iter()
                    .map(|g| g["tests"].as_array().map_or(0, Vec::len))
                    .sum()
            }),
    };
    if command != crate::report::JobKind::Stress {
        let bound =
            super::shaped_report_bound(executions.len(), tests.len(), aggregates.len(), shape)?
                + usize::from(command == crate::report::JobKind::Submit)
                    * super::SUBMIT_HEADER_ALLOWANCE;
        if bytes > bound {
            return Err(Error("report exceeds planned size bound"));
        }
    }
    if (command != crate::report::JobKind::Test && !v["fact"].is_null())
        || (command != crate::report::JobKind::Submit && !v["submission"].is_null())
        || ((command == crate::report::JobKind::Stress) == v["stress"].is_null())
    {
        return Err(Error("report evidence does not match job command"));
    }
    Ok(())
}

pub(super) fn validate_comparator(v: &serde_json::Value) -> Result<()> {
    job::comparator(v)
}

/// Query documents retain the earlier schemas and validate the new typed slots.
pub(crate) fn validate_query_extensions(value: &serde_json::Value) -> Result<()> {
    let kind = value["document"].as_str().unwrap_or("");
    let schema = value["schema"].as_u64();
    if !(matches!(kind, "ls" | "status") && schema == Some(3)
        || kind == "search" && schema == Some(2))
    {
        return Ok(());
    }
    let query = member(value, "query")?;
    if !query.is_null() {
        string(query)?;
    }
    for key in if kind == "search" {
        &["hits"][..]
    } else if kind == "ls" {
        &["problems", "contests"][..]
    } else {
        &["problems"][..]
    } {
        for row in member(value, key)?
            .as_array()
            .ok_or(Error("expected result rows"))?
        {
            if let Some(score) = row.get("score") {
                if score.as_i64().is_none_or(|score| score < 0) {
                    return Err(Error("invalid query score"));
                }
            }
            if let Some(fields) = row.get("date_only") {
                let mut seen = BTreeSet::new();
                for field in fields
                    .as_array()
                    .ok_or(Error("invalid date-only provenance"))?
                {
                    let field = string(field)?;
                    if !matches!(
                        field,
                        "created_at" | "updated_at" | "solved_at" | "archived_at"
                    ) || !seen.insert(field)
                    {
                        return Err(Error("invalid date-only provenance"));
                    }
                    if row[field]
                        .as_str()
                        .is_none_or(|text| !crate::organisation::timestamp_valid(text))
                    {
                        return Err(Error("invalid date-only value"));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Fetch schema 4 adds site I/O; schema 3 adds saved-page provenance.
/// Schema 1 must omit them; unknown future tokens are never guessed by readers.
pub(crate) fn validate_fetch_extensions(value: &serde_json::Value) -> Result<()> {
    let kind = value["document"].as_str().unwrap_or("");
    if !matches!(kind, "fetch" | "status" | "ls") {
        return Ok(());
    }
    let version = member(value, "schema")?
        .as_u64()
        .ok_or(Error("invalid schema"))?;
    if !(matches!(version, 1 | 2)
        || (version == 3 && matches!(kind, "status" | "ls"))
        || (matches!(version, 3 | 4) && kind == "fetch"))
    {
        return Err(Error("unsupported schema"));
    }
    let problems = member(value, "problems")?
        .as_array()
        .ok_or(Error("expected problems"))?;
    let field =
        |row: &serde_json::Value, key: &str, nullable: bool, tokens: &[&str]| -> Result<()> {
            if version == 1 {
                return if row.get(key).is_none() {
                    Ok(())
                } else {
                    Err(Error("schema-2 member in schema 1"))
                };
            }
            let v = member(row, key)?;
            if nullable && v.is_null() {
                return Ok(());
            }
            if tokens.contains(&string(v)?) {
                Ok(())
            } else {
                Err(Error("invalid fetch state token"))
            }
        };
    for problem in problems {
        match kind {
            "fetch" => {
                if let Some(io) = problem.get("io") {
                    if version < 4
                        || !matches!(problem["outcome"].as_str(), Some("committed" | "unchanged"))
                        || !problem["placeholder"].is_null()
                    {
                        return Err(Error("invalid fetch io member"));
                    }
                    let side = |key| -> Result<Option<&str>> {
                        let value = member(io, key)?;
                        if value.is_null() {
                            Ok(None)
                        } else {
                            Ok(Some(string(value)?))
                        }
                    };
                    crate::config::file_io::description(side("input")?, side("output")?)
                        .map_err(|_| Error("invalid fetch io names"))?;
                }
                if let Some(provenance) = problem.get("provenance").filter(|p| !p.is_null()) {
                    if let Some(source) = provenance.get("source") {
                        if version < 3
                            || source.as_str() != Some("file")
                            || provenance.get("status").is_some()
                            || provenance["from_cache"].as_bool() != Some(false)
                            || provenance["url"] != provenance["final_url"]
                        {
                            return Err(Error("invalid saved-page provenance"));
                        }
                    } else if provenance
                        .get("status")
                        .and_then(serde_json::Value::as_u64)
                        .is_none()
                    {
                        return Err(Error("missing HTTP status"));
                    }
                }
                field(
                    problem,
                    "placeholder",
                    true,
                    &["created", "existing", "declined", "not_requested", "failed"],
                )?;
                for key in ["warnings", "findings"] {
                    if let Some(notes) = problem.get(key).and_then(serde_json::Value::as_array) {
                        for note in notes {
                            let kind = member(note, "kind")?.as_str();
                            if !matches!(kind, Some("placeholder_not_found" | "placeholder_failed"))
                            {
                                continue;
                            }
                            if version == 1 {
                                return Err(Error("schema-2 note in schema 1"));
                            }
                            if !member(note, "ordinal")?.is_null()
                                || !member(note, "test")?.is_null()
                            {
                                return Err(Error("invalid placeholder note"));
                            }
                            let detail = member(note, "detail")?;
                            if kind == Some("placeholder_not_found") {
                                if key != "warnings" || !detail.is_null() {
                                    return Err(Error("invalid placeholder warning"));
                                }
                            } else if key != "findings"
                                || !matches!(
                                    detail.as_str(),
                                    Some(
                                        "key_collision"
                                            | "name_collision"
                                            | "fetch_incomplete"
                                            | "config"
                                            | "busy"
                                            | "io"
                                    )
                                )
                            {
                                return Err(Error("invalid placeholder failure"));
                            }
                        }
                    }
                }
            }
            "status" => {
                let fetch = member(problem, "fetch")?;
                if !fetch.is_null() {
                    field(
                        fetch,
                        "state",
                        false,
                        &["fetched", "not_fetched", "unknown"],
                    )?;
                }
            }
            "ls" => {
                field(
                    problem,
                    "fetch",
                    true,
                    &["fetched", "not_fetched", "unknown"],
                )?;
                if version >= 2
                    && (problem["origin"] == "snapshot"
                        || problem["problem"]
                            .as_str()
                            .is_some_and(|id| id.starts_with("local:")))
                    && !problem["fetch"].is_null()
                {
                    return Err(Error("local or snapshot fetch state"));
                }
                if version >= 2
                    && problem["origin"] == "active"
                    && problem["problem"]
                        .as_str()
                        .is_some_and(|id| !id.starts_with("local:"))
                    && problem["fetch"].is_null()
                {
                    return Err(Error("missing remote fetch state"));
                }
            }
            _ => unreachable!(),
        }
    }
    Ok(())
}

/// Validate a complete schema-1 Companion receiver report.
pub fn read_listen(bytes: &[u8]) -> Result<super::ListenDocument> {
    let value = read_json(bytes)?;
    let result: super::ListenDocument =
        serde_json::from_value(value.clone()).map_err(|_| Error("invalid listen document"))?;
    super::listen::validate(&result)?;
    let expected = serde_json::to_value(&result).map_err(|_| Error("invalid listen document"))?;
    super::value::required(&value, &expected)?;
    Ok(result)
}
