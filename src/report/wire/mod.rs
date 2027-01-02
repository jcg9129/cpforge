//! Canonical versioned JSON (job reports use schema 4). These pure encoders return compact UTF-8 bytes,
//! without a trailing newline. Transport and publication belong to callers.
//!
//! The engine owns all finalized evidence; encoding requires no supplemental metadata.
//!
//! E §2 and §6 define spec/record contents and limits, but do not prescribe
//! JSON nested object spellings. Spec and record files are versioned internal
//! metadata (spec schema 2, record schema 1) without a report `document` kind; they follow declaration order,
//! with report vocabulary for shared variants. Config tables live under
//! `config`, preserving effective key order.
//! These encodings do not compute or change the independent binary spec digest.
//! The engine also supplies the already-selected pre-delivery status;
//! encoding has no process-status, publication, delivery, or settlement effects.
mod artifacts;
mod cache;
mod contests;
mod listen;
mod tabs;
pub use cache::{CacheClear, encode_cache_clear};
pub use contests::{ContestsDocument, encode_contests};
pub use listen::{ListenBatch, ListenDocument, ListenProblem, encode_listen};
pub(crate) use listen::{encode_listen_final, encode_listen_header, encode_listen_receipt};
pub use tabs::{TabEntry, TabsDocument, encode_tabs};
mod events;
mod fetch;
pub(crate) use fetch::encode_fetch;
mod io;
mod judging;
mod ls;
mod model;
mod native;
mod persistent;
mod playback;
pub use playback::{encode_transcript_replay, read_transcript_replay};
pub(crate) use session::read_status as read_termination;
pub mod read;
mod roles;
mod run;
mod schema;
mod search;
mod session;
pub use session::{encode_session, encode_session_fact};
mod status;
mod stress;
mod stress_failures;
mod submit;
pub(crate) use stress_failures::encode_stress_failures;
pub(crate) use submit::encode_submit;
pub(crate) mod value;
pub(crate) use ls::{QueryOutput, encode_archived_ls, encode_ls};
pub(crate) use search::encode_search;
pub(crate) use status::{ProblemStatus, encode_status};

pub use artifacts::*;
pub use events::*;
pub use model::*;
pub use native::{
    base64, decode_base64, decode_native, encode_bytes, encode_native, encode_native_summary,
    native_bytes,
};
pub use run::{encode_run_summary, ntstatus_name};

pub(crate) fn transcript_termination(status: crate::supervisor::Termination) -> value::Value {
    run::status(status).expect("valid raw termination")
}
pub(crate) use schema::engine_warning;
pub use schema::timestamp;
pub use value::{Error, Result};

use crate::jobs::engine as e;
use schema::*;
use value::*;

/// Config §8.2: the report and its replacement temporary must fit together.
pub(crate) const REPORT_RESERVATION_CAP: u64 = 272 * 1024 * 1024;
pub const REPORT_HEADER_BOUND: usize = 160 * 1024;
pub const EXECUTION_ALLOWANCE: usize = 11 * 1024;
pub const REFUSAL_BOUND: usize = 108 * 1024;
pub const EVENT_BOUND: usize = 9 * 1024;
pub const SUBMISSION_ALLOWANCE: usize = 20 * 1024;
/// §3.7.2a: the submit header is 177 KiB, versus 160 KiB ordinarily.
pub(crate) const SUBMIT_HEADER_ALLOWANCE: usize = 17 * 1024;

/// Configuration contribution to the judge fingerprint (config §9.1.3).
/// Keep Appendix A order while excluding the presentation-only member.
pub fn encode_judge_fingerprint_config(check: &crate::report::CheckConfig) -> Result<Vec<u8>> {
    judging::config(check)?;
    let mut fields = vec![
        ("kind", judging::serialized(&check.kind)?),
        ("answer", judging::serialized(&check.answer)?),
        ("scoring", judging::serialized(&check.scoring)?),
        ("interactive", judging::serialized(&check.interactive)?),
    ];
    if let Some(twice) = &check.run_twice {
        fields.push(("run_twice", judging::serialized(twice)?));
    }
    Ok(encode(&Value::Object(fields)))
}

pub fn report_bound(planned: usize, tests: usize, aggregates: usize) -> Result<usize> {
    shaped_report_bound(planned, tests, aggregates, ReportShape::default())
}

/// The per-test shape of §3.7.2, fixed by the plan, including skipped tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReportShape {
    pub validator: bool,
    pub judges: u8,
    pub interactive: bool,
    pub persistent: bool,
    pub output_file: bool,
    pub overrides: bool,
    pub named_roles: u8,
    pub groups: u8,
    pub group_members: usize,
}
impl ReportShape {
    pub fn test_bound(self) -> Result<usize> {
        if self.judges > 2
            || (self.interactive && self.output_file)
            || (self.persistent && !self.interactive)
        {
            return Err(Error("invalid report shape"));
        }
        Ok(3 * 1024
            + 512
            + usize::from(self.validator) * 2560
            + usize::from(self.judges) * 11 * 1024
            + usize::from(self.interactive) * 19 * 1024
            + usize::from(self.persistent) * 512
            + usize::from(self.output_file) * 192
            + usize::from(self.overrides) * 1024)
    }
}
pub fn shaped_report_bound(
    planned: usize,
    tests: usize,
    aggregates: usize,
    shape: ReportShape,
) -> Result<usize> {
    if planned > 10_000
        || tests > 10_000
        || aggregates > planned
        || shape.named_roles > 16
        || shape.groups > 64
        || shape.group_members > tests
        || (shape.groups == 0 && shape.group_members != 0)
        || ((shape.validator || shape.judges != 0 || shape.interactive) && tests > 1000)
    {
        return Err(Error("report population exceeds plan cap"));
    }
    Ok(REPORT_HEADER_BOUND
        + usize::from(shape.named_roles) * 22 * 1024
        + usize::from(shape.groups) * 5 * 1024
        + shape.group_members * 12
        + EXECUTION_ALLOWANCE * planned
        + shape.test_bound()? * tests
        + 256 * aggregates)
}
/// Exactly the report plus replacement temporary, before the first admission.
/// None is the comparison-only shape, with the same population terms.
pub fn report_reservation(
    planned: usize,
    tests: usize,
    aggregates: usize,
    shape: Option<ReportShape>,
) -> Result<u64> {
    let bound = match shape {
        Some(shape) => shaped_report_bound(planned, tests, aggregates, shape)?,
        None => report_bound(planned, tests, aggregates)?,
    };
    let bytes = 2 * bound as u64;
    if bytes > REPORT_RESERVATION_CAP {
        return Err(Error("report reservation exceeds plan cap"));
    }
    Ok(bytes)
}
pub(crate) fn report_data_bound(v: &e::ReportData) -> Result<usize> {
    if v.command == crate::report::JobKind::Stress {
        if v.executions.len() > 6
            || v.executions.iter().any(|e| {
                e.plan.stage != e::Stage::Build
                    && !(v.details.replay.is_some() && matches!(e.plan.role, e::Role::Raw))
            })
            || !v.tests.is_empty()
            || !v.aggregates.is_empty()
            || v.details.stress.is_none()
        {
            return Err(Error("invalid stress report populations"));
        }
        return Ok(e::stress::STRESS_REPORT_BOUND);
    }
    let io = v.details.target.as_ref().and_then(|v| v.io.as_ref());
    let interactive = v
        .details
        .target
        .as_ref()
        .and_then(|v| v.check.as_ref())
        .and_then(|v| v.interactive.as_ref());
    for test in &v.tests {
        if test.rerun.is_some() && interactive.is_none() {
            return Err(Error("rerun requires interactive problem"));
        }
        schema::interactive_test_fields(
            interactive.is_some(),
            test.check.is_some(),
            test.check.as_ref().is_some_and(|check| check.diagnostic),
        )?;
        let first = test.first_execution as usize;
        let end = first
            .checked_add(test.execution_count as usize)
            .ok_or(Error("invalid test execution range"))?;
        let pair_skipped = v
            .executions
            .get(first..end)
            .ok_or(Error("invalid test execution range"))?
            .iter()
            .filter(|e| {
                matches!(
                    e.plan.role,
                    e::Role::Test { .. } | e::Role::Interactor { .. }
                )
            })
            .collect::<Vec<_>>();
        let pair_skipped = pair_skipped.len() == 2
            && pair_skipped
                .iter()
                .all(|e| matches!(e.result.coverage, crate::report::Coverage::Skipped { .. }));
        // report_value validates persistent membership and pre-admission
        // failures before encoding; these cases legitimately have no session.
        let session_absent =
            pair_skipped || (interactive.is_some_and(|c| c.persistent) && test.session.is_none());
        match (interactive, test.session.as_deref()) {
            (Some(config), Some(session))
                if config.checking == session.checking
                    && config.mode == session.mode
                    && config.persistent == session.persistent.is_some() => {}
            (None, None) => {}
            (Some(_), None) if session_absent => {}
            _ => {
                return Err(Error(
                    "session does not match target interactive configuration",
                ));
            }
        }
        if let Some(shape) = v.details.shape {
            if shape.persistent != interactive.is_some_and(|c| c.persistent)
                || test.validation.is_some() != shape.validator
                || test.judges.len() > usize::from(shape.judges)
                || (test.session.is_some() != shape.interactive && !session_absent)
            {
                return Err(Error("judge evidence does not match planned shape"));
            }
        } else if test.validation.is_some() || !test.judges.is_empty() || test.session.is_some() {
            return Err(Error("judged report has no planned shape"));
        }
    }
    // A file-I/O report is bounded by the shape its plan reserved for, never
    // by a shape inferred afterwards (that could exceed the reservation).
    if io.is_some() && v.details.shape.is_none() {
        return Err(Error("file-I/O report has no planned shape"));
    }
    if v.details.shape.is_some_and(|shape| {
        shape.output_file
            != (io.is_some_and(|io| io.output.is_some())
                || v.details
                    .target
                    .as_ref()
                    .is_some_and(|t| t.pattern.is_some()))
    }) {
        return Err(Error("report shape does not match target I/O"));
    }
    let ordinary = match v.details.shape {
        Some(shape) => {
            shaped_report_bound(v.executions.len(), v.tests.len(), v.aggregates.len(), shape)
        }
        None => report_bound(v.executions.len(), v.tests.len(), v.aggregates.len()),
    }?;
    Ok(ordinary
        + usize::from(v.command == crate::report::JobKind::Submit) * SUBMIT_HEADER_ALLOWANCE)
}
fn report_value(v: &e::ReportData, persist: Option<&ReportPersistence>) -> Result<Value> {
    let meta = &v.details;
    judging::validate_two_pass_report(v)?;
    if v.tests.iter().any(|test| test.rerun.is_some())
        && (v.command != crate::report::JobKind::Test
            || meta.fact.is_some()
            || v.tests.iter().any(|test| test.rerun.is_none())
            || !meta.hooks.is_empty()
            || meta.hooks_dropped != 0)
    {
        return Err(Error("rerun job cannot publish a fact or run hooks"));
    }
    let io = meta.target.as_ref().and_then(|v| v.io.as_ref());
    if io.is_some()
        && (!matches!(
            v.command,
            crate::report::JobKind::Test | crate::report::JobKind::Submit
        ) || meta
            .problem
            .as_ref()
            .is_some_and(|v| v.kind == "interactive"))
    {
        return Err(Error("file I/O is only applied to test jobs"));
    }
    if meta
        .target
        .as_ref()
        .is_some_and(|target| target.pattern.is_some())
        && (v.build.is_some()
            || v.executions.iter().any(|execution| {
                matches!(execution.plan.role, e::Role::Build | e::Role::Test { .. })
            }))
    {
        return Err(Error("file target has a solution execution"));
    }
    for test in &v.tests {
        if test.output_file.is_some()
            != (io.is_some_and(|io| io.output.is_some())
                || meta
                    .target
                    .as_ref()
                    .is_some_and(|target| target.pattern.is_some()))
        {
            return Err(Error("output-file evidence does not match target I/O"));
        }
    }
    // The written `target.check` (default `pass_fail` with a comparator)
    // decides whether scores may appear (report §2.13).
    let pass_fail = meta.target.as_ref().is_some_and(|target| {
        target
            .check
            .as_ref()
            .map_or(target.compare.is_some(), |check| {
                check.scoring == crate::report::Scoring::PassFail
            })
    });
    let compare_groups = meta
        .target
        .as_ref()
        .and_then(|t| t.check.as_ref())
        .is_some_and(|c| c.scoring == crate::report::Scoring::Groups);
    if (pass_fail && meta.score.is_some())
        || ((pass_fail || compare_groups) && v.tests.iter().any(|test| test.score.is_some()))
    {
        return Err(Error("pass_fail report has a score"));
    }
    if v.schema != 4 || v.document != "job_report" || v.outcome != "finished" {
        return Err(Error("expected finalized schema-4 job report"));
    }
    if v.cpf_version.len() > 32 || !v.cpf_version.is_ascii() {
        return Err(Error("invalid cpf version"));
    }
    if v.target.is_some() != meta.target.is_some() {
        return Err(Error("target metadata does not match engine"));
    }
    if meta
        .target
        .as_ref()
        .is_some_and(|target| target.compare != v.comparator)
    {
        return Err(Error("comparator metadata does not match engine"));
    }
    // The engine binding is authoritative; metadata adds only name and kind.
    match (&meta.problem, &v.problem) {
        (Some(meta), Some(binding))
            if (meta.identity == binding.id
                || meta.identity.strip_prefix("local:") == Some(binding.id.as_str()))
                && meta.dir == binding.dir => {}
        (None, None) => {}
        _ => return Err(Error("problem metadata does not match engine")),
    }
    // Some test jobs deliberately publish no run fact (report §4.9).
    if v.command != crate::report::JobKind::Test && meta.fact.is_some() {
        return Err(Error("only test reports have fact outcomes"));
    }
    if matches!(persist, Some(ReportPersistence::Refusal)) {
        return Err(Error("finished report cannot have refusal persistence"));
    }
    let mut warnings = Vec::new();
    let mut late_cancellation = None;
    for engine_warning_value in &v.warnings {
        let warning = engine_warning(engine_warning_value, v.result.cancellation)?;
        if matches!(engine_warning_value, e::Warning::LateCancellation) {
            late_cancellation = Some(warning);
        } else {
            warnings.push(warning);
        }
    }
    warnings.extend(meta.warnings.clone());
    warnings.extend(late_cancellation);
    let mut fields = vec![
        ("outcome", s("finished")),
        ("cpf_version", s(v.cpf_version)),
        ("command", s(v.command.command_token())),
        ("job", job(&v.job, Some(&v.workspace))?),
        (
            "workspace",
            native::nsum(&native::native_bytes(v.workspace.as_os_str()), 1024),
        ),
        (
            "problem",
            meta.problem
                .as_ref()
                .map(|p| problem(p, Some(&v.workspace)))
                .transpose()?
                .unwrap_or(Value::Null),
        ),
        (
            "target",
            meta.target
                .as_ref()
                .map(target)
                .transpose()?
                .unwrap_or(Value::Null),
        ),
        (
            "capture",
            v.capture
                .as_ref()
                .map(capture)
                .transpose()?
                .unwrap_or(Value::Null),
        ),
        (
            "fingerprints",
            opt(meta.fingerprints.as_ref(), |(source, tests)| {
                obj([
                    ("source", opt(source.as_ref(), |source| hex(source))),
                    ("tests", hex(tests)),
                    ("judge", opt(meta.judge_fingerprint.as_ref(), |v| hex(v))),
                ])
            }),
        ),
        (
            "build",
            v.build
                .as_ref()
                .map(|build_value| build(build_value, &v.job.dir))
                .transpose()?
                .unwrap_or(Value::Null),
        ),
        (
            "roles",
            roles::roles(&meta.roles, v.command == crate::report::JobKind::Stress)?,
        ),
        (
            "executions",
            checked_array(&v.executions, 10_000, |execution| {
                let mut value = run::execution(execution)?;
                let over = v
                    .target
                    .as_ref()
                    .and_then(|t| t.judge_limits.as_ref())
                    .map_or_else(Vec::new, |p| {
                        crate::judge_limits::for_execution(p, execution)
                    });
                if let Value::Object(fields) = &mut value {
                    fields.push(("over_judge", judging::serialized(&over)?));
                }
                Ok(value)
            })?,
        ),
        ("sessions", persistent::sessions(&meta.sessions)?),
        (
            "tests",
            checked_array(&v.tests, 10_000, |t| {
                let mut value = schema::test_in_session(t, &meta.sessions)?;
                if let Some(policy) = v.target.as_ref().and_then(|t| t.judge_limits.as_ref()) {
                    if let Value::Object(fields) = &mut value {
                        fields[0].1 = judging::serialized(&crate::judge_limits::for_test(
                            policy,
                            t,
                            &v.executions,
                        ))?;
                    }
                }
                Ok(value)
            })?,
        ),
        (
            "aggregates",
            checked_array(&v.aggregates, 10_000, aggregate)?,
        ),
        ("result", result(&v.result, meta)?),
        (
            "fact",
            meta.fact
                .as_ref()
                .map(fact)
                .transpose()?
                .unwrap_or(Value::Null),
        ),
        (
            "submission",
            meta.submission
                .as_deref()
                .map(submit::stage)
                .transpose()?
                .unwrap_or(Value::Null),
        ),
        (
            "hooks",
            Value::Array(
                meta.hooks
                    .iter()
                    .take(32)
                    .map(hook)
                    .collect::<Result<_>>()?,
            ),
        ),
        (
            "hooks_dropped",
            dropped(meta.hooks.len(), 32, meta.hooks_dropped),
        ),
        (
            "warnings",
            Value::Array(
                warnings
                    .iter()
                    .take(24)
                    .map(warning)
                    .collect::<Result<_>>()?,
            ),
        ),
        (
            "warnings_dropped",
            dropped(warnings.len(), 24, meta.warnings_dropped),
        ),
        ("events", obj([("dropped", u(v.events.dropped))])),
        ("timing", timing(&v.timing)?),
        ("refusal", Value::Null),
        (
            "stress",
            meta.stress
                .as_ref()
                .map(|s| stress::stress(s, v))
                .transpose()?
                .unwrap_or(Value::Null),
        ),
        (
            "replay",
            meta.replay
                .as_deref()
                .map(playback::section)
                .transpose()?
                .unwrap_or(Value::Null),
        ),
    ];
    if let Some(persist) = persist {
        fields.push(("persistence", persistence(persist)?));
    }
    let value = document("job_report", v.platform, fields)?;
    persistent::validate_engine(v)?;
    if meta.replay.is_some() {
        playback::envelope(&read::read_json(&encode(&value))?)?;
    }
    Ok(value)
}
/// Persisted report.json: deliberately excludes its own persistence outcome.
pub fn encode_report(report: &e::FinalizedReport) -> Result<Vec<u8>> {
    encode_report_data(report.data())
}
/// Also useful for fixtures and independent finalized-value producers.
pub fn encode_report_data(report: &e::ReportData) -> Result<Vec<u8>> {
    bounded(&report_value(report, None)?, report_data_bound(report)?)
}
/// stdout-only wrapper, also embedded by the final event envelope.
pub fn encode_stdout_report(report: &e::FinalizedReport) -> Result<Vec<u8>> {
    encode_stdout_report_data(report.data(), report.persistence())
}
pub fn encode_stdout_report_data(
    report: &e::ReportData,
    persistence: &ReportPersistence,
) -> Result<Vec<u8>> {
    bounded(
        &report_value(report, Some(persistence))?,
        report_data_bound(report)?,
    )
}

fn refusal_value(v: &Refusal) -> Result<Value> {
    if !matches!(
        v.class,
        FailureClass::Config
            | FailureClass::Workspace
            | FailureClass::Cancelled
            | FailureClass::Infrastructure
            | FailureClass::Internal
    ) {
        return Err(Error("invalid refusal class"));
    }
    if v.cpf_version.len() > 32 || !v.cpf_version.is_ascii() {
        return Err(Error("invalid cpf version"));
    }
    let result = obj([
        ("verdict", s("refused")),
        ("primary_verdict", s("refused")),
        ("partial", b(false)),
        (
            "cancellation",
            v.cancellation
                .map(cancellation)
                .transpose()?
                .unwrap_or(Value::Null),
        ),
        ("pre_delivery_exit", pre_exit(v.pre_delivery_exit)?),
        ("counts", counts(crate::report::Counts::default())),
        ("internal", Value::Null),
        ("score", Value::Null),
    ]);
    document(
        "job_report",
        v.platform,
        vec![
            ("outcome", s("refused")),
            ("cpf_version", s(&v.cpf_version)),
            ("command", s(v.command.command_token())),
            (
                "job",
                v.job
                    .as_ref()
                    .map(|job_value| job(job_value, v.workspace.as_deref()))
                    .transpose()?
                    .unwrap_or(Value::Null),
            ),
            (
                "workspace",
                opt(v.workspace.as_ref(), |v| {
                    native::nsum(&native::native_bytes(v.as_os_str()), 1024)
                }),
            ),
            (
                "problem",
                v.problem
                    .as_ref()
                    .map(|p| problem(p, v.workspace.as_deref()))
                    .transpose()?
                    .unwrap_or(Value::Null),
            ),
            ("target", Value::Null),
            ("capture", Value::Null),
            ("fingerprints", Value::Null),
            ("build", Value::Null),
            ("roles", Value::Array(vec![])),
            ("executions", Value::Array(vec![])),
            ("sessions", Value::Array(vec![])),
            ("tests", Value::Array(vec![])),
            ("aggregates", Value::Array(vec![])),
            ("result", result),
            ("fact", Value::Null),
            ("submission", Value::Null),
            ("hooks", Value::Array(vec![])),
            ("hooks_dropped", n(0)),
            (
                "warnings",
                Value::Array(
                    v.warnings
                        .iter()
                        .take(24)
                        .map(warning)
                        .collect::<Result<_>>()?,
                ),
            ),
            (
                "warnings_dropped",
                dropped(v.warnings.len(), 24, v.warnings_dropped),
            ),
            ("events", obj([("dropped", u(v.events_dropped))])),
            ("timing", timing(&v.timing)?),
            (
                "refusal",
                obj([
                    ("class", s(v.class.token())),
                    ("error", document_error(&v.error)?),
                    (
                        "diagnostics",
                        array(v.diagnostics.iter().take(64), diagnostic),
                    ),
                    (
                        "diagnostics_dropped",
                        dropped(v.diagnostics.len(), 64, v.diagnostics_dropped),
                    ),
                ]),
            ),
            ("stress", Value::Null),
            ("replay", Value::Null),
            ("persistence", persistence(&ReportPersistence::Refusal)?),
        ],
    )
}
pub fn encode_refusal(v: &Refusal) -> Result<Vec<u8>> {
    bounded(&refusal_value(v)?, REFUSAL_BOUND)
}
pub fn encode_error(v: &ErrorDocument) -> Result<Vec<u8>> {
    bounded(
        &document(
            "error",
            v.platform,
            vec![
                ("command", token(&v.command)?),
                ("class", s(v.class.token())),
                ("exit", code(v.exit)?),
                ("error", document_error(&v.error)?),
                (
                    "diagnostics",
                    array(v.diagnostics.iter().take(64), diagnostic),
                ),
                (
                    "diagnostics_dropped",
                    dropped(v.diagnostics.len(), 64, v.diagnostics_dropped),
                ),
            ],
        )?,
        REFUSAL_BOUND,
    )
}

/// Complete, uncapped capture lists. Publication and reservation are separate.
#[allow(clippy::too_many_arguments)] // Capture records share one ordered manifest.
pub fn encode_capture_manifest(
    platform: &str,
    job: &crate::storage::job::JobId,
    check: &crate::jobs::CaptureCheck,
    sources: &[std::path::PathBuf],
    support_files: &[std::path::PathBuf],
    lists_sha256: &[u8; 32],
    roles: &[crate::report::CaptureRole],
    outputs: &[crate::storage::outputs::Output],
) -> Result<Vec<u8>> {
    // The report's `roles` order (§4.1), one entry per role.
    if roles
        .windows(2)
        .any(|pair| (pair[0].role, &pair[0].name) >= (pair[1].role, &pair[1].name))
    {
        return Err(Error("capture roles out of order or duplicated"));
    }
    Ok(encode(&document(
        "capture_manifest",
        platform,
        vec![
            ("job", s(job.as_str())),
            (
                "outputs",
                checked_array(outputs, 10_000, |v| {
                    Ok(obj([
                        ("test", ident(v.test.as_str())?),
                        (
                            "path",
                            native::ns(&native::native_bytes(
                                crate::storage::outputs::relative(
                                    std::path::Path::new(""),
                                    &v.path,
                                )
                                .as_os_str(),
                            )),
                        ),
                        ("state", s(v.state.wire_token())),
                        (
                            "bytes",
                            match v.state {
                                crate::report::SubmittedOutput::Captured { bytes, .. }
                                | crate::report::SubmittedOutput::TooLarge { bytes } => u(bytes),
                                _ => Value::Null,
                            },
                        ),
                        (
                            "sha256",
                            match &v.state {
                                crate::report::SubmittedOutput::Captured { sha256, .. } => {
                                    hex(sha256)
                                }
                                _ => Value::Null,
                            },
                        ),
                    ]))
                })?,
            ),
            ("check", capture_check(check)?),
            (
                "sources",
                array(sources, |v| {
                    native::ns(&native::native_bytes(v.as_os_str()))
                }),
            ),
            (
                "support_files",
                array(support_files, |v| {
                    native::ns(&native::native_bytes(v.as_os_str()))
                }),
            ),
            ("lists_sha256", hex(lists_sha256)),
            (
                "roles",
                checked_array(roles, 20, |v| -> Result<Value> {
                    Ok(obj([
                        ("role", s(v.role.wire_token())),
                        (
                            "name",
                            v.name
                                .as_deref()
                                .map(ident)
                                .transpose()?
                                .unwrap_or(Value::Null),
                        ),
                        (
                            "files",
                            array(&v.files, |v| {
                                native::ns(&native::native_bytes(v.as_os_str()))
                            }),
                        ),
                    ]))
                })?,
            ),
        ],
    )?))
}

/// Report §6.1 notes document, with a lossless absolute native path.
pub(crate) fn encode_notes(
    platform: &str,
    problem: &str,
    path: &std::path::Path,
    state: &str,
) -> Result<Vec<u8>> {
    Ok(encode(&document(
        "notes",
        platform,
        vec![
            ("problem", s(problem)),
            ("path", native::ns(&native_bytes(path.as_os_str()))),
            ("state", token(state)?),
        ],
    )?))
}

/// Fully expanded per-test override, in report member order.
pub fn encode_check_override(value: Option<&crate::config::CheckOverride>) -> Result<Vec<u8>> {
    Ok(encode(&check_override(value)?))
}
pub(crate) fn check_override(value: Option<&crate::config::CheckOverride>) -> Result<Value> {
    Ok(match value {
        None => Value::Null,
        Some(crate::config::CheckOverride::Compare(compare)) => obj([
            ("kind", s("compare")),
            ("compare", schema::comparator(compare)?),
        ]),
        Some(crate::config::CheckOverride::Checker(name)) => {
            obj([("kind", s("checker")), ("name", ident(name)?)])
        }
    })
}
pub fn encode_fingerprint_comparator(compare: &crate::config::Comparator) -> Result<Vec<u8>> {
    Ok(encode(&schema::comparator(compare)?))
}

#[cfg(test)]
mod bounds;
#[cfg(test)]
mod conformance_tests;
#[cfg(test)]
mod io_tests;
#[cfg(test)]
mod judging_tests;
#[cfg(test)]
mod memory_tests;
#[cfg(test)]
mod output_only_tests;
#[cfg(test)]
mod resource_tests;
#[cfg(test)]
mod roles_tests;
#[cfg(test)]
mod run_twice_tests;
#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod judge_tests;
