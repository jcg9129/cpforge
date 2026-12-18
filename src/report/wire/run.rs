use super::value::*;
use crate::jobs::engine as e;
use crate::report as r;
use crate::supervisor as p;

pub(super) fn causes(causes: &r::InfrastructureCauses) -> Value {
    array(causes.as_slice(), cause)
}
pub(super) fn cause(c: &r::InfrastructureCause) -> Value {
    let mut fields = vec![("kind", s(c.wire_token()))];
    match c {
        r::InfrastructureCause::NotStarted { reason } => {
            fields.push(("reason", s(reason.wire_token())))
        }
        r::InfrastructureCause::StatusUnknown => {}
        r::InfrastructureCause::CleanupIncomplete { survivors } => {
            fields.push(("survivors", n(*survivors)))
        }
        r::InfrastructureCause::SupervisorError { error } => {
            fields.push(("error", s(error.wire_token())))
        }
        r::InfrastructureCause::CaptureLoss { stream, loss } => fields.extend([
            ("stream", s(stream.wire_token())),
            ("loss", s(loss.wire_token())),
        ]),
    }
    Value::Object(fields)
}
pub(super) fn class(c: &r::RunClass) -> Result<Value> {
    if matches!(c, r::RunClass::Infrastructure { causes } if causes.as_slice().iter().any(|cause| matches!(cause,
        r::InfrastructureCause::CaptureLoss { stream: r::Stream::OutputFile, .. })))
    {
        return Err(Error(
            "output_file cannot be an infrastructure capture stream",
        ));
    }
    let mut fields = vec![("kind", s(c.wire_token()))];
    match c {
        r::RunClass::Infrastructure { causes: c } => fields.extend([
            ("causes", causes(c)),
            ("causes_dropped", n(c.causes_dropped)),
        ]),
        r::RunClass::NonzeroExit { code: c } => fields.push(("code", code(*c)?)),
        r::RunClass::Signal {
            signal,
            core_dumped,
        } => fields.extend([
            ("signal", i(*signal)),
            ("name", opt(signal_name(*signal), s)),
            ("core_dumped", b(*core_dumped)),
        ]),
        r::RunClass::OutputBudget { streams } => fields.extend([
            (
                "stream",
                s(streams
                    .primary()
                    .ok_or(Error("empty output-budget streams"))?
                    .wire_token()),
            ),
            ("streams", array(streams.streams(), |v| s(v.wire_token()))),
        ]),
        _ => {}
    }
    Ok(Value::Object(fields))
}
fn signal_name(signal: i32) -> Option<&'static str> {
    #[cfg(unix)]
    {
        match signal {
            libc::SIGINT => Some("sigint"),
            libc::SIGTERM => Some("sigterm"),
            libc::SIGKILL => Some("sigkill"),
            libc::SIGSEGV => Some("sigsegv"),
            libc::SIGABRT => Some("sigabrt"),
            libc::SIGFPE => Some("sigfpe"),
            libc::SIGILL => Some("sigill"),
            libc::SIGPIPE => Some("sigpipe"),
            _ => None,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = signal;
        None
    }
}
pub fn ntstatus_name(code: i64) -> Option<&'static str> {
    match code {
        0xc0000005 => Some("status_access_violation"),
        0xc000001d => Some("status_illegal_instruction"),
        0xc0000094 => Some("status_integer_divide_by_zero"),
        0xc00000fd => Some("status_stack_overflow"),
        _ => None,
    }
}
pub(super) fn status(v: p::Termination) -> Result<Value> {
    Ok(match v {
        p::Termination::Exited { code: c } => obj([
            ("kind", s("exited")),
            ("code", code(c)?),
            ("ntstatus", opt(ntstatus_name(c), s)),
        ]),
        p::Termination::Signalled {
            signal,
            core_dumped,
        } => obj([
            ("kind", s("signalled")),
            ("signal", i(signal)),
            ("core_dumped", b(core_dumped)),
        ]),
        p::Termination::Unknown => kind("unknown"),
    })
}
pub(super) fn trigger(v: p::StopTrigger) -> Value {
    match v {
        p::StopTrigger::MemorySampleLimit { bytes } => {
            obj([("kind", s("memory_sample_limit")), ("bytes", u(bytes))])
        }
        p::StopTrigger::WallDeadline => kind("wall_deadline"),
        p::StopTrigger::Cancelled => kind("cancelled"),
        p::StopTrigger::OutputBudget(stream) => obj([
            ("kind", s("output_budget")),
            ("stream", s(stream_token(stream))),
        ]),
    }
}
pub(super) fn stream_token(v: p::Stream) -> &'static str {
    match v {
        p::Stream::Stdout => "stdout",
        p::Stream::Stderr => "stderr",
    }
}
pub(super) fn cleanup(v: p::Cleanup) -> Value {
    match v {
        p::Cleanup::Released => kind("released"),
        p::Cleanup::Confirmed => kind("confirmed"),
        p::Cleanup::Incomplete { survivors } => {
            obj([("kind", s("incomplete")), ("survivors", n(survivors))])
        }
        p::Cleanup::Unverified { reason } => obj([
            ("kind", s("unverified")),
            (
                "reason",
                s(match reason {
                    p::UnverifiedReason::NamespaceUnknown => "namespace_unknown",
                    p::UnverifiedReason::ProcFiltered => "proc_filtered",
                    p::UnverifiedReason::ProcUnavailable => "io",
                    p::UnverifiedReason::ScanFailed => "io",
                    p::UnverifiedReason::RootNotObserved => "root_not_observed",
                    p::UnverifiedReason::ObserverFailed => "observer_failed",
                    p::UnverifiedReason::Malformed => "malformed",
                    p::UnverifiedReason::ScanIncomplete => "scan_incomplete",
                    p::UnverifiedReason::ReapDeadline => "scan_incomplete",
                    p::UnverifiedReason::Unsupported => "unsupported",
                    p::UnverifiedReason::Io => "io",
                    p::UnverifiedReason::InfoFailed => "info_failed",
                    p::UnverifiedReason::Truncated => "truncated",
                    p::UnverifiedReason::QueryFailed => "query_failed",
                }),
            ),
        ]),
    }
}
pub(super) fn loss(v: &p::CaptureLoss) -> Value {
    match *v {
        p::CaptureLoss::BudgetDiscard => kind("budget_discard"),
        p::CaptureLoss::WriteError(error) => {
            obj([("kind", s("write_error")), ("os_error", i(error))])
        }
        p::CaptureLoss::WriteStalled => kind("write_stalled"),
        p::CaptureLoss::NoEofBeforeDrainDeadline => kind("no_eof_before_drain_deadline"),
        p::CaptureLoss::PipeRead(error) => obj([("kind", s("pipe_read")), ("os_error", i(error))]),
        p::CaptureLoss::ForwardIncomplete => kind("forward_incomplete"),
    }
}
pub(super) fn stream(
    v: Option<&p::StreamCapture>,
    file: Option<&std::path::Path>,
) -> Result<Value> {
    if v.is_none() && file.is_some() {
        return Err(Error("capture publication without capture evidence"));
    }
    Ok(obj([
        ("observed", u(v.map_or(0, |v| v.observed))),
        ("stored", u(v.map_or(0, |v| v.stored))),
        ("forwarded", u(v.map_or(0, |v| v.forwarded))),
        ("eof", b(v.is_some_and(|v| v.eof))),
        (
            "complete",
            b(file.is_some() && v.is_some_and(p::StreamCapture::complete)),
        ),
        ("exceeded_at", opt(v.and_then(|v| v.exceeded_at), u)),
        (
            "losses",
            checked_array(v.map_or(&[], |v| v.losses.as_slice()), 6, |v| Ok(loss(v)))?,
        ),
        (
            "file",
            file.map(|v| {
                rel(
                    v,
                    if v.starts_with("iterations") || v.starts_with("shrink") {
                        64
                    } else {
                        17
                    },
                )
            })
            .transpose()?
            .unwrap_or(Value::Null),
        ),
    ]))
}
pub(super) fn metric(v: p::MetricKind) -> &'static str {
    match v {
        p::MetricKind::PeakMemory => "peak_memory",
        p::MetricKind::PeakRss => "peak_rss",
        p::MetricKind::PeakWorkingSet => "peak_working_set",
        p::MetricKind::PeakJobCommit => "peak_job_commit",
        p::MetricKind::CpuTime => "cpu_time",
        p::MetricKind::ProcessLifetime => "process_lifetime",
    }
}
pub(super) fn measurement(v: &p::Measurement, full: bool) -> Result<Value> {
    if v.sampling.is_none()
        && matches!(
            v.method,
            "rusage_lifetime_max_phys_footprint" | "sampled_phys_footprint"
        )
    {
        return Err(Error("footprint measurement needs sampling counters"));
    }
    if v.sampling.is_some_and(|sample| {
        v.kind != p::MetricKind::PeakMemory
            || v.scope != p::Scope::Root
            || v.aggregation != p::Aggregation::MaxOfProcesses
            || v.unit != p::Unit::Bytes
            || !matches!(
                v.method,
                "rusage_lifetime_max_phys_footprint" | "sampled_phys_footprint"
            )
            || sample.interval_us != 10_000
            || sample.incomplete_samples > sample.samples
    }) {
        return Err(Error("invalid measurement sampling"));
    }
    let reason = match v.reason.as_deref() {
        None if v.value.is_none() || v.completeness == p::Completeness::Partial => {
            return Err(Error("measurement needs reason"));
        }
        None => Value::Null,
        Some(reason) if full => text(reason),
        Some(reason) => s(match reason {
            "unsupported_platform" | "unsupported on this platform" => "unsupported_platform",
            "not_delegated" | "interface_unavailable" | "sampled" => reason,
            "not_validated" => "not_validated",
            "cleanup_not_confirmed" | "cleanup not confirmed" => "cleanup_not_confirmed",
            "accounting_failed" | "root was not reaped" => "accounting_failed",
            _ => return Err(Error("unmapped measurement reason")),
        }),
    };
    let method = match v.method {
        "wait4 ru_utime + ru_stime" => "wait4_cpu_time",
        other => other,
    };
    Ok(obj([
        ("kind", s(metric(v.kind))),
        ("value", opt(v.value, u)),
        (
            "unit",
            s(match v.unit {
                p::Unit::Bytes => "bytes",
                p::Unit::Microseconds => "microseconds",
            }),
        ),
        (
            "scope",
            s(match v.scope {
                p::Scope::Root => "root",
                p::Scope::RootAndWaitedDescendants => "root_and_waited_descendants",
                p::Scope::Job => "job",
                p::Scope::Cgroup => "cgroup",
            }),
        ),
        (
            "aggregation",
            s(match v.aggregation {
                p::Aggregation::MaxOfProcesses => "max_of_processes",
                p::Aggregation::Sum => "sum",
                p::Aggregation::JobPeak => "job_peak",
                p::Aggregation::CgroupPeak => "cgroup_peak",
            }),
        ),
        (
            "completeness",
            s(match v.completeness {
                p::Completeness::Final => "final",
                p::Completeness::Partial => "partial",
            }),
        ),
        (
            "method",
            if method == "rusage_lifetime_max_phys_footprint" {
                s(method)
            } else {
                supervisor_token(method)?
            },
        ),
        ("reason", reason),
        (
            "sampling",
            opt(v.sampling, |sampling| {
                obj([
                    ("interval_us", u(sampling.interval_us)),
                    ("samples", u(sampling.samples)),
                    ("incomplete_samples", u(sampling.incomplete_samples)),
                ])
            }),
        ),
    ]))
}
/// Supervisor method and mechanism names are descriptive (`wait4 ru_maxrss`,
/// `setrlimit RLIMIT_AS`, `killpg(SIGKILL)`); the wire carries them as tokens:
/// lowercase, each run of other characters folded to one `_`.
pub(super) fn supervisor_token(raw: &str) -> Result<Value> {
    let mut value = std::string::String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            value.push(ch.to_ascii_lowercase());
        } else if !value.is_empty() && !value.ends_with('_') {
            value.push('_');
        }
    }
    while value.ends_with('_') {
        value.pop();
    }
    token(&value)
}
pub(super) fn local(v: p::LocalLimit) -> (&'static str, u64) {
    match v {
        p::LocalLimit::AddressSpace { bytes } => ("address_space", bytes),
        p::LocalLimit::JobCommit { bytes } => ("job_commit", bytes),
        p::LocalLimit::CgroupMemory { bytes } => ("cgroup_memory", bytes),
        p::LocalLimit::SampledMemory { bytes } => ("sampled_memory", bytes),
        p::LocalLimit::CgroupPids { tasks } => ("cgroup_pids", tasks),
        p::LocalLimit::CpuTime { seconds } => ("cpu_time", seconds),
    }
}
pub(super) fn outer(v: p::OuterRestriction) -> Value {
    match v {
        p::OuterRestriction::None => kind("none"),
        p::OuterRestriction::Unknown => kind("unknown"),
        p::OuterRestriction::Known(bytes) => obj([("kind", s("known")), ("bytes", u(bytes))]),
    }
}
pub(super) fn limit(v: &p::InstalledLimit, installed: bool) -> Result<Value> {
    if v.swap.is_some() && !matches!(v.configured, p::LocalLimit::CgroupMemory { .. }) {
        return Err(Error("swap is only valid for cgroup memory"));
    }
    let (kind, configured) = local(v.configured);
    match v.configured {
        p::LocalLimit::CpuTime { seconds } => {
            if !(1..=86_400).contains(&seconds)
                || v.outer != p::OuterRestriction::None
                || v.mechanism != "rlimit_cpu"
                || v.installed.is_some_and(|value| value != seconds)
                || (installed && v.normalised != seconds)
                || v.effective_soft != v.installed.map(|_| seconds)
                || v.effective_hard != v.installed.map(|_| seconds + 1)
            {
                return Err(Error("invalid installed CPU limit"));
            }
        }
        p::LocalLimit::CgroupPids { tasks }
            if !(1..=4_194_304).contains(&tasks)
                || v.outer != p::OuterRestriction::Unknown
                || v.mechanism != "cgroup_pids_max"
                || v.installed.is_some_and(|value| value != tasks)
                || (installed && v.normalised != tasks) =>
        {
            return Err(Error("invalid installed pids limit"));
        }
        _ => {}
    }
    if !matches!(v.configured, p::LocalLimit::CpuTime { .. })
        && (v.effective_soft.is_some() || v.effective_hard.is_some())
    {
        return Err(Error("CPU effective values on another limit"));
    }
    let mut fields = vec![
        ("kind", s(kind)),
        ("configured", u(configured)),
        ("installed", opt(v.installed, u)),
        ("mechanism", supervisor_token(v.mechanism)?),
        ("effective_soft", opt(v.effective_soft, u)),
        ("effective_hard", opt(v.effective_hard, u)),
        (
            "swap",
            opt(v.swap, |swap| {
                s(match swap {
                    p::SwapLimit::Zero => "zero",
                    p::SwapLimit::NotLimited => "not_limited",
                })
            }),
        ),
        ("outer", outer(v.outer)),
    ];
    if installed {
        fields.extend([
            ("normalised", u(v.normalised)),
            (
                "inherited_soft",
                opt(
                    v.inherited.map(|v| v.0).filter(|value| *value != u64::MAX),
                    u,
                ),
            ),
            (
                "inherited_hard",
                opt(
                    v.inherited.map(|v| v.1).filter(|value| *value != u64::MAX),
                    u,
                ),
            ),
        ]);
    }
    Ok(Value::Object(fields))
}
pub(super) fn note_token(v: p::Note) -> &'static str {
    match v {
        p::Note::OomKillObserved { .. } => "oom_kill_observed",
        p::Note::PidsLimitHit { .. } => "pids_limit_hit",
        p::Note::MemoryEventsUnavailable => "memory_events_unavailable",
        p::Note::MemoryEventsUnreadable => "memory_events_unreadable",
        p::Note::ObserverFallback => "observer_fallback",
        p::Note::Transferred => "transferred",
        p::Note::DeadlineGrace => "deadline_grace",
        p::Note::LimitLowered => "limit_lowered",
        p::Note::LateTrigger(_) => "late_trigger",
    }
}
pub(super) fn note(v: p::Note) -> Value {
    match v {
        p::Note::PidsLimitHit {
            count,
            scope,
            provisional,
        } => obj([
            ("kind", s("pids_limit_hit")),
            ("count", u(count)),
            (
                "scope",
                s(match scope {
                    p::PidsScope::Local => "local",
                    p::PidsScope::Hierarchical => "hierarchical",
                }),
            ),
            ("provisional", b(provisional)),
        ]),
        p::Note::OomKillObserved { count, oom } => obj([
            ("kind", s("oom_kill_observed")),
            ("count", u(count)),
            ("oom", u(oom)),
        ]),
        other => s(note_token(other)),
    }
}
pub(super) fn memory_note(v: p::Note) -> bool {
    matches!(
        v,
        p::Note::OomKillObserved { .. }
            | p::Note::MemoryEventsUnavailable
            | p::Note::MemoryEventsUnreadable
    )
}
pub(super) fn validate_memory_notes(notes: &[p::Note]) -> Result<()> {
    if notes
        .iter()
        .filter(|note| matches!(note, p::Note::PidsLimitHit { .. }))
        .count()
        > 1
        || notes
            .iter()
            .any(|note| matches!(note, p::Note::PidsLimitHit { count: 0, .. }))
        || notes.iter().filter(|note| memory_note(**note)).count() > 1
        || notes
            .iter()
            .any(|note| matches!(note, p::Note::OomKillObserved { count: 0, .. }))
    {
        return Err(Error("invalid memory evidence notes"));
    }
    Ok(())
}
pub(super) fn violation(v: &p::Violation) -> Value {
    match *v {
        p::Violation::WallDeadline { .. } => kind("wall_deadline"),
        p::Violation::OutputBudget { stream, offset } => obj([
            ("kind", s("output_budget")),
            ("stream", s(stream_token(stream))),
            ("offset", u(offset)),
        ]),
    }
}
pub(super) fn started(v: &p::RootOutcome) -> Result<Value> {
    if let Some(cpu) = v.cpu_limit {
        if v.stop_trigger.is_some()
            || p::cpu_limit_evidence(&v.limits, v.status, false, Some(cpu.cpu_us)) != Some(cpu)
        {
            return Err(Error("inconsistent CPU evidence"));
        }
    }
    Ok(obj([
        ("kind", s("started")),
        ("status", status(v.status)?),
        ("stop_trigger", opt(v.stop_trigger, trigger)),
        (
            "enforced_at_us",
            v.enforced_at.map(dur).transpose()?.unwrap_or(Value::Null),
        ),
        (
            "violations",
            checked_array(&v.violations, 3, |v| Ok(violation(v)))?,
        ),
        ("cleanup", cleanup(v.termination.cleanup)),
        ("kill_attempts", n(v.kill_attempts)),
    ]))
}
pub(super) fn timing(v: &p::RootOutcome) -> Result<Value> {
    Ok(obj([
        ("setup_us", dur(v.timing.setup)?),
        (
            "wall_us",
            v.timing.wall.map(dur).transpose()?.unwrap_or(Value::Null),
        ),
        (
            "observer",
            s(match v.timing.observer {
                p::ObserverKind::Pidfd => "pidfd",
                p::ObserverKind::Kqueue => "kqueue",
                p::ObserverKind::Polling => "polling",
                p::ObserverKind::ProcessHandle => "process_handle",
            }),
        ),
    ]))
}
pub(super) fn summary(v: &e::RunSummary) -> Result<Value> {
    if matches!(v.class, r::RunClass::OutputBudget { streams } if streams.output_file) {
        return Err(Error("output_file stream is only valid in a test class"));
    }
    super::schema::cwd_notes(&v.notes, v.cwd_overflow_bytes)?;
    let (execution, timing, stdout, stderr, measurements, limits, errors, mut notes) =
        match v.record.as_ref() {
            e::ExecutionRecord::Started(root) => (
                started(root)?,
                timing(root)?,
                stream(
                    root.stdout.as_ref(),
                    v.observation.capture_files[0].as_deref(),
                )?,
                stream(
                    root.stderr.as_ref(),
                    v.observation.capture_files[1].as_deref(),
                )?,
                checked_array(&root.measurements, 6, |v| measurement(v, false))?,
                checked_array(&root.limits, 4, |v| limit(v, true))?,
                {
                    let mut errors: Vec<_> = root
                        .errors
                        .iter()
                        .copied()
                        .map(r::SupervisorErrorKind::from)
                        .collect();
                    errors.sort_unstable();
                    errors.dedup();
                    array(errors, |v| s(v.wire_token()))
                },
                root.notes.iter().copied().map(note).collect::<Vec<_>>(),
            ),
            e::ExecutionRecord::NotStarted(_) | e::ExecutionRecord::Transferred => {
                let (setup, observer) = v
                    .observation
                    .not_started_timing
                    .ok_or(Error("not-started summary needs timing observation"))?;
                if !matches!(observer, "pidfd" | "kqueue" | "polling" | "process_handle") {
                    return Err(Error("invalid observer"));
                }
                let transferred = matches!(v.record.as_ref(), e::ExecutionRecord::Transferred);
                (
                    kind(if transferred {
                        "transferred"
                    } else {
                        "not_started"
                    }),
                    obj([
                        ("setup_us", dur(setup)?),
                        ("wall_us", Value::Null),
                        (
                            "observer",
                            if transferred {
                                Value::Null
                            } else {
                                s(observer)
                            },
                        ),
                    ]),
                    stream(None, None)?,
                    stream(None, None)?,
                    Value::Array(vec![]),
                    Value::Array(vec![]),
                    Value::Array(vec![]),
                    vec![],
                )
            }
        };
    notes.extend(v.notes.iter().map(|v| s(v.wire_token())));
    let evidence = match v.record.as_ref() {
        e::ExecutionRecord::Started(root) => {
            validate_memory_notes(&root.notes)?;
            let evidence: Vec<_> = root
                .notes
                .iter()
                .copied()
                .filter(|v| memory_note(*v) || matches!(v, p::Note::PidsLimitHit { .. }))
                .collect();
            evidence.into_iter().map(note).collect::<Vec<_>>()
        }
        _ => Vec::new(),
    };
    let (notes, notes_dropped) = bounded_evidence_notes(notes, evidence);
    let value = obj([
        ("class", class(&v.class)?),
        ("execution", execution),
        ("timing", timing),
        ("deadline_us", dur(v.deadline)?),
        ("stdout", stdout),
        ("stderr", stderr),
        ("measurements", measurements),
        ("limits", limits),
        ("supervisor_errors", errors),
        ("notes", Value::Array(notes)),
        ("notes_dropped", notes_dropped),
        ("cwd_overflow_bytes", opt(v.cwd_overflow_bytes, u)),
        (
            "cpu_limit",
            match v.record.as_ref() {
                e::ExecutionRecord::Started(root) => opt(root.cpu_limit, cpu_evidence),
                _ => Value::Null,
            },
        ),
    ]);
    bounded(&value, 9 * 1024)?;
    Ok(value)
}

#[cfg(test)]
pub(super) fn bounded_notes(notes: Vec<Value>, evidence: Option<Value>) -> (Vec<Value>, Value) {
    bounded_evidence_notes(notes, evidence.into_iter().collect())
}
pub(super) fn bounded_evidence_notes(
    notes: Vec<Value>,
    evidence: Vec<Value>,
) -> (Vec<Value>, Value) {
    let mut unique = Vec::new();
    for note in notes {
        if !unique.contains(&note) {
            unique.push(note);
        }
    }
    let ordinary_cap = 16 - evidence.len();
    let total = unique.len();
    let mut ordinary = 0;
    unique.retain(|value| {
        if evidence.contains(value) {
            true
        } else {
            ordinary += 1;
            ordinary <= ordinary_cap
        }
    });
    (unique, dropped(total, 16, 0))
}
pub fn encode_run_summary(v: &e::RunSummary) -> Result<Vec<u8>> {
    Ok(encode(&summary(v)?))
}
pub(super) fn not_started(v: &e::StartFailure) -> Result<Value> {
    let mut fields = vec![("kind", s(v.reason.wire_token()))];
    match v.reason {
        r::NotStartedReason::CreateFailed => fields.extend([
            (
                "api",
                token(v.api.ok_or(Error("creation failure needs API"))?)?,
            ),
            (
                "os_error",
                i(v.os_error.ok_or(Error("creation failure needs OS error"))?),
            ),
        ]),
        r::NotStartedReason::Limit | r::NotStartedReason::Setup => fields.push((
            "os_error",
            i(v.os_error.ok_or(Error("start failure needs OS error"))?),
        )),
        _ => {}
    }
    Ok(Value::Object(fields))
}
pub(super) fn persist(v: &e::PersistError, message: &str) -> Value {
    match v {
        e::PersistError::Timeout => kind("timeout"),
        e::PersistError::QueueFull => kind("queue_full"),
        e::PersistError::Cancelled => kind("cancelled"),
        e::PersistError::WorkerUnavailable => kind("worker_unavailable"),
        e::PersistError::Io { os_error } => obj([
            ("kind", s("io")),
            ("os_error", opt(*os_error, i)),
            ("message", text(message)),
        ]),
    }
}
pub(super) fn reference(v: &e::ArtifactRef) -> Result<Value> {
    if v.path.is_some() == v.error.is_some() {
        return Err(Error("reference needs exactly one path or error"));
    }
    Ok(obj([
        ("digest", opt(v.digest.as_ref(), |v| hex(v))),
        (
            "path",
            v.path
                .as_deref()
                .map(|v| {
                    rel(
                        v,
                        if v.starts_with("iterations") || v.starts_with("shrink") {
                            64
                        } else {
                            18
                        },
                    )
                })
                .transpose()?
                .unwrap_or(Value::Null),
        ),
        (
            "error",
            opt(v.error.as_ref(), |v| {
                persist(v, "artefact persistence failed")
            }),
        ),
    ]))
}
pub(super) fn role(v: &e::Role) -> Result<Value> {
    Ok(match v {
        e::Role::Session { session } => obj([("kind", s("session")), ("session", n(*session))]),
        e::Role::Build => kind("build"),
        e::Role::SubmitProbe => kind("submit_probe"),
        e::Role::Submit => kind("submit"),
        e::Role::RoleBuild { role } => {
            obj([("kind", s("role_build")), ("role", s(role.wire_token()))])
        }
        e::Role::Checker { test } => obj([("kind", s("checker")), ("test", ident(test)?)]),
        e::Role::Validator { test } => obj([("kind", s("validator")), ("test", ident(test)?)]),
        e::Role::Interactor { test } => obj([("kind", s("interactor")), ("test", ident(test)?)]),
        e::Role::Raw => kind("raw"),
        e::Role::Pass { test, pass } => {
            if !matches!(pass, 1 | 2) {
                return Err(Error("invalid solution pass"));
            }
            obj([
                ("kind", s("test")),
                ("test", ident(test)?),
                ("pass", n(*pass)),
            ])
        }
        e::Role::Bridge { test } => obj([("kind", s("bridge")), ("test", ident(test)?)]),
        e::Role::Test { test } => obj([("kind", s("test")), ("test", ident(test)?)]),
        e::Role::Command { test, iteration } => obj([
            ("kind", s("command")),
            (
                "test",
                test.as_deref()
                    .map(ident)
                    .transpose()?
                    .unwrap_or(Value::Null),
            ),
            ("iteration", n(*iteration)),
        ]),
        e::Role::Hook { name, trigger } => obj([
            ("kind", s("hook")),
            ("name", ident(name)?),
            ("trigger", token(trigger)?),
        ]),
    })
}
/// §4.5: a role build has stage `build`, and each judge role has the stage of
/// the same name (and only that role).
pub(super) fn stage_role(stage: e::Stage, role: &e::Role) -> Result<()> {
    let expected = match role {
        e::Role::Session { .. } => Some(e::Stage::Run),
        e::Role::Pass { .. } => Some(e::Stage::Run),
        e::Role::RoleBuild { .. } => Some(e::Stage::Build),
        e::Role::Checker { .. } => Some(e::Stage::Checker),
        e::Role::Validator { .. } => Some(e::Stage::Validator),
        e::Role::Interactor { .. } => Some(e::Stage::Interactor),
        e::Role::Bridge { .. } => Some(e::Stage::Bridge),
        e::Role::Submit => Some(e::Stage::Submit),
        e::Role::SubmitProbe => Some(e::Stage::SubmitProbe),
        _ => None,
    };
    let judge_stage = matches!(
        stage,
        e::Stage::Checker
            | e::Stage::Validator
            | e::Stage::Interactor
            | e::Stage::Bridge
            | e::Stage::Submit
            | e::Stage::SubmitProbe
    );
    match expected {
        Some(expected) if expected != stage => Err(Error("execution stage does not match role")),
        None if judge_stage => Err(Error("execution stage does not match role")),
        _ => Ok(()),
    }
}
pub(super) fn stage(v: e::Stage) -> Value {
    s(match v {
        e::Stage::Generator => "generator",
        e::Stage::Brute => "brute",
        e::Stage::Build => "build",
        e::Stage::Run => "run",
        e::Stage::Command => "command",
        e::Stage::Hook => "hook",
        e::Stage::Checker => "checker",
        e::Stage::Validator => "validator",
        e::Stage::Interactor => "interactor",
        e::Stage::Bridge => "bridge",
        e::Stage::SubmitProbe => "submit_probe",
        e::Stage::Submit => "submit",
    })
}
pub(super) fn execution(v: &e::ExecutionReport) -> Result<Value> {
    if matches!(v.result.class, Some(r::RunClass::OutputBudget { streams }) if streams.output_file)
    {
        return Err(Error("output_file stream is only valid in a test class"));
    }
    let coverage = match v.result.coverage {
        r::Coverage::NotStarted { reason } => {
            let reason = match v.evidence.as_deref() {
                Some(e::ExecutionRecord::NotStarted(failure)) => not_started(failure)?,
                _ => kind(reason.wire_token()),
            };
            obj([("kind", s("not_started")), ("reason", reason)])
        }
        r::Coverage::Skipped { reason } => {
            obj([("kind", s("skipped")), ("reason", s(reason.wire_token()))])
        }
        other => kind(other.wire_token()),
    };
    let summary = match &v.summary {
        Some(v) => summary(v)?,
        None => Value::Null,
    };
    stage_role(v.plan.stage, &v.plan.role)?;
    let value = obj([
        ("index", n(v.plan.index)),
        ("stage", stage(v.plan.stage)),
        ("role", role(&v.plan.role)?),
        ("coverage", coverage),
        ("run", opt(v.run.as_ref(), |v| s(v.as_str()))),
        (
            "program",
            opt(v.program.as_ref(), |v| {
                super::native::nsum(&super::native::native_bytes(v.as_os_str()), 256)
            }),
        ),
        (
            "spec",
            v.spec
                .as_ref()
                .map(reference)
                .transpose()?
                .unwrap_or(Value::Null),
        ),
        (
            "record",
            v.record
                .as_ref()
                .map(reference)
                .transpose()?
                .unwrap_or(Value::Null),
        ),
        ("summary", summary),
        (
            "class",
            if v.summary.is_none() {
                v.result
                    .class
                    .as_ref()
                    .map(class)
                    .transpose()?
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            },
        ),
        ("invariant", opt(v.result.invariant, |v| s(v.wire_token()))),
    ]);
    bounded(&value, 11 * 1024)?;
    Ok(value)
}

pub(super) fn cpu_evidence(v: p::CpuLimitEvidence) -> Value {
    obj([("signal", i(v.signal)), ("cpu_us", u(v.cpu_us))])
}
pub(super) fn read_cpu_evidence(v: &serde_json::Value) -> Result<Option<p::CpuLimitEvidence>> {
    if v.is_null() {
        return Ok(None);
    }
    if !v.is_object() {
        return Err(Error("invalid CPU evidence"));
    }
    super::read::member(v, "signal")?;
    super::read::member(v, "cpu_us")?;
    let signal = v["signal"]
        .as_i64()
        .and_then(|v| i32::try_from(v).ok())
        .ok_or(Error("invalid CPU signal"))?;
    if !matches!(signal, 9 | 24) {
        return Err(Error("invalid CPU signal"));
    }
    Ok(Some(p::CpuLimitEvidence {
        signal,
        cpu_us: super::read::read_u64(&v["cpu_us"])?,
    }))
}
