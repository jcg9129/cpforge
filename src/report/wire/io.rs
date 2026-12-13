//! Ordered file-I/O members; these have no filesystem side effects.
use super::value::*;
use crate::report::{CollectionFailure, FileIo, OutputFile};

pub(super) fn test(v: &crate::jobs::engine::TestReport) -> Result<()> {
    use crate::report::{CheckKind, RunClass};
    if let Some(OutputFile::Submitted { state, .. }) = &v.output_file {
        if v.class.is_some() {
            return Err(Error("file target has a solution class"));
        }
        if let crate::report::SubmittedOutput::Captured { path, .. } = state.as_ref() {
            if path.as_str() != format!("inputs/outputs/{}.out", v.frozen.id) {
                return Err(Error("submitted output belongs to another test"));
            }
        }
    }
    let missing_check = v
        .check
        .as_ref()
        .is_some_and(|check| matches!(check.kind, CheckKind::MissingOutput));
    let missing_verdict = v.verdict == Some(crate::report::TestVerdict::MissingOutput);
    if missing_check != missing_verdict
        || (missing_check
            && !matches!(&v.output_file, Some(OutputFile::Submitted { state, .. })
            if matches!(state.as_ref(), crate::report::SubmittedOutput::Missing)))
    {
        return Err(Error("missing submitted output does not match verdict"));
    }
    if v.verdict == Some(crate::report::TestVerdict::OutputRejected)
        && !matches!(&v.output_file, Some(OutputFile::Submitted { state, .. })
            if matches!(state.as_ref(), crate::report::SubmittedOutput::TooLarge { .. }))
    {
        return Err(Error(
            "output rejection verdict does not match submitted capture",
        ));
    }
    let large = matches!(v.output_file, Some(OutputFile::TooLarge { .. }));
    match &v.class {
        Some(RunClass::OutputBudget { streams }) if streams.output_file != large => {
            return Err(Error("output-file budget stream does not match collection"));
        }
        Some(RunClass::ExitedZero | RunClass::NonzeroExit { .. } | RunClass::Signal { .. })
            if large =>
        {
            return Err(Error("oversized output did not raise the test class"));
        }
        _ => {}
    }
    if let Some(crate::report::CheckOutcome {
        kind: CheckKind::OutputRejected { reason },
        ..
    }) = &v.check
    {
        if let Some(OutputFile::Submitted { state, .. }) = &v.output_file {
            if v.class.is_some()
                || !matches!(
                    state.as_ref(),
                    crate::report::SubmittedOutput::TooLarge { .. }
                )
                || *reason != crate::report::OutputRejectReason::TooLarge
            {
                return Err(Error("submitted rejection does not match capture"));
            }
            return Ok(());
        }
        if v.output_file
            .as_ref()
            .and_then(OutputFile::rejection_reason)
            != Some(*reason)
        {
            return Err(Error("output rejection does not match collection"));
        }
    }
    Ok(())
}

pub(super) fn config(v: &FileIo) -> Result<Value> {
    if v.input.is_none() && v.output.is_none() {
        return Err(Error("empty file-I/O configuration"));
    }
    if let (Some(input), Some(output)) = (&v.input, &v.output) {
        if crate::names::collision_key(input.as_str())
            == crate::names::collision_key(output.as_str())
        {
            return Err(Error("file-I/O names collide"));
        }
    }
    Ok(obj([
        ("input", opt(v.input.as_ref(), |v| s(v.as_str()))),
        ("output", opt(v.output.as_ref(), |v| s(v.as_str()))),
        ("stdin", s(v.stdin_token())),
    ]))
}

pub(super) fn output_file(v: &OutputFile) -> Result<Value> {
    if let OutputFile::Submitted { state, budget } = v {
        use crate::report::SubmittedOutput as S;
        if *budget == u64::MAX {
            return Err(Error("submitted capture cap cannot overflow its probe"));
        }
        let (path, bytes, hash, error) = match state.as_ref() {
            S::Captured {
                path,
                bytes,
                sha256,
            } => {
                let test = path
                    .strip_prefix("inputs/outputs/")
                    .and_then(|s| s.strip_suffix(".out"))
                    .ok_or(Error("invalid submitted output path"))?;
                ident(test)?;
                if *bytes > *budget {
                    return Err(Error("captured output exceeds cap"));
                }
                (s(path), u(*bytes), hex(sha256), Value::Null)
            }
            S::TooLarge { bytes } => {
                if budget.checked_add(1) != Some(*bytes) {
                    return Err(Error("invalid output oversize probe"));
                }
                (Value::Null, u(*bytes), Value::Null, Value::Null)
            }
            S::IoError { os_error } => (Value::Null, Value::Null, Value::Null, opt(*os_error, i)),
            S::Missing => (Value::Null, Value::Null, Value::Null, Value::Null),
        };
        return Ok(obj([
            ("source", s("submitted")),
            ("kind", s(state.wire_token())),
            ("path", path),
            ("bytes", bytes),
            ("sha256", hash),
            ("budget", u(*budget)),
            ("os_error", error),
        ]));
    }
    let mut fields = vec![("source", s("collected")), ("kind", s(v.wire_token()))];
    match v {
        OutputFile::Collected {
            bytes,
            sha256,
            path,
        } => {
            let run = path
                .strip_suffix("/out/output")
                .ok_or(Error("invalid output-file path"))?;
            super::schema::run_id(run)?;
            fields.extend([
                ("bytes", u(*bytes)),
                ("sha256", hex(sha256)),
                ("path", s(path)),
            ]);
        }
        OutputFile::NotRegular { file_type } => fields.push(("type", s(file_type.wire_token()))),
        OutputFile::Unreadable { os_error } => fields.push(("os_error", i(*os_error))),
        OutputFile::TooLarge { bytes, budget } => {
            if bytes <= budget {
                return Err(Error("output-file size does not exceed budget"));
            }
            fields.extend([("bytes", u(*bytes)), ("budget", u(*budget))]);
        }
        OutputFile::NotCollected { reason, os_error } => {
            if *reason != CollectionFailure::Io && os_error.is_some() {
                return Err(Error("non-I/O collection failure has OS error"));
            }
            fields.extend([
                ("reason", s(reason.wire_token())),
                ("os_error", opt(*os_error, i)),
            ]);
        }
        _ => {}
    }
    Ok(Value::Object(fields))
}
