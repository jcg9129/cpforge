//! Planning and observations for solution-only published judge limits.
use crate::config::{
    Platform, TargetPlan,
    judge_limits::{Mode, Overrides, Policy},
};
use crate::jobs::engine::{ExecutionReport, Role, TestReport};
use crate::supervisor::{self as p, MetricKind};
use serde::{Deserialize, Serialize};

pub(crate) fn memory_support(
    platform: Platform,
    capabilities: &p::Capabilities,
) -> Result<&'static str, &'static str> {
    let (kind, mechanism, reason) = match platform {
        Platform::Linux => (
            p::LimitKind::CgroupMemory,
            "cgroup_memory",
            "cgroup v2 not delegated",
        ),
        Platform::Macos => (
            p::LimitKind::SampledMemory,
            "sampled_memory",
            "sampled memory unavailable",
        ),
        Platform::Windows => return Err("memory enforcement unavailable on Windows"),
    };
    if capabilities
        .limits
        .iter()
        .any(|c| c.kind == kind && c.compiled && c.probe.is_ok())
    {
        Ok(mechanism)
    } else {
        Err(reason)
    }
}

pub(crate) fn plan(
    target: &mut TargetPlan,
    published: Option<(Option<u32>, Option<u64>)>,
    overrides: Overrides,
    platform: Platform,
    capabilities: &p::Capabilities,
) {
    let Some(mut policy) = target.judge_limits.take() else {
        return;
    };
    policy.override_modes(overrides);
    (policy.time_ms, policy.memory_bytes) = published.map_or((None, None), |(t, m)| {
        (t.filter(|n| *n > 0).map(u64::from), m.filter(|n| *n > 0))
    });
    policy.local_deadline_ms = Some(target.run.deadline.milliseconds.value);
    policy.debug = target.debug.is_some();
    if policy.debug {
        for setting in [&mut policy.time, &mut policy.memory] {
            setting.mode = Mode::Off;
            setting.source = crate::config::judge_limits::bounded_source(format!(
                "debug profile (configured source: {})",
                setting.source
            ));
        }
    }
    if !policy.debug {
        if policy.time.mode == Mode::Enforce
            && !matches!(
                target.run.deadline.milliseconds.provenance,
                crate::config::Provenance::Cli { .. }
            )
        {
            if let Some(ms) = policy.time_ms {
                target.run.deadline.milliseconds.value = ms;
                target.run.deadline.milliseconds.origin = crate::config::Origin {
                    file: "<judge>".into(),
                    line: None,
                    col: None,
                    key_path: "problem.limits.time_ms".into(),
                    span: None,
                };
                target.run.deadline.milliseconds.provenance =
                    crate::config::Provenance::Derived { inputs: Vec::new() };
                target.run.deadline.explicit = true;
                policy.enforced_deadline_ms = Some(ms);
            }
        }
        if policy.memory.mode == Mode::Enforce {
            if let Some(bytes) = policy.memory_bytes {
                match memory_support(platform, capabilities) {
                    Ok(mechanism) => {
                        let slot = if mechanism == "cgroup_memory" {
                            &mut target.run.limits.cgroup_memory
                        } else {
                            &mut target.run.limits.sampled_memory
                        };
                        policy.explicit_memory_bytes = slot.as_ref().map(|v| v.value);
                        policy.explicit_memory_source = slot.as_ref().map(|v| {
                            crate::config::judge_limits::bounded_source(format!(
                                "{}:{}",
                                v.origin.file.display(),
                                v.origin.key_path
                            ))
                        });
                        let applied = policy.explicit_memory_bytes.map_or(bytes, |v| v.min(bytes));
                        let mut value = target.run.deadline.milliseconds.clone();
                        value.value = applied;
                        value.origin.key_path = "problem.limits.memory_bytes".into();
                        value.origin.file = "<judge>".into();
                        value.provenance =
                            crate::config::Provenance::Derived { inputs: Vec::new() };
                        if policy
                            .explicit_memory_bytes
                            .is_none_or(|explicit| bytes < explicit)
                        {
                            *slot = Some(value);
                        }
                        policy.enforced_memory_bytes = Some(applied);
                        policy.memory_mechanism = Some(mechanism.into());
                    }
                    Err(reason) => {
                        policy.memory.mode = Mode::Warn;
                        policy.memory_fallback =
                            Some(format!("memory limit not enforced: {reason}; warning only"));
                    }
                }
            }
        }
    }
    target.judge_limits = Some(policy);
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverJudge {
    pub kind: String,
    /// CPU/wall microseconds for time; bytes for memory (wire decimal strings).
    pub measured: String,
    pub limit: String,
    pub basis: String,
}

pub(crate) fn compare(
    policy: &Policy,
    wall_us: u64,
    measurements: &[p::Measurement],
) -> Vec<OverJudge> {
    if policy.debug {
        return Vec::new();
    }
    let mut over = Vec::new();
    if policy.time.mode != Mode::Off {
        if let Some(limit) = policy.time_ms.map(|ms| ms.saturating_mul(1000)) {
            let cpu = measurements
                .iter()
                .find(|m| m.kind == MetricKind::CpuTime && m.value.is_some());
            let measured = cpu.and_then(|m| m.value).unwrap_or(wall_us);
            // A run stopped at the enforced judge time is already a time-limit
            // verdict; a warning on top would repeat it.
            let stopped = policy.enforced_deadline_ms == policy.time_ms && wall_us >= limit;
            if measured > limit && !stopped {
                over.push(OverJudge {
                    kind: "time".into(),
                    measured: measured.to_string(),
                    limit: limit.to_string(),
                    basis: if cpu.is_some() {
                        "cpu"
                    } else {
                        "wall_fallback"
                    }
                    .into(),
                });
            }
        }
    }
    if policy.memory.mode != Mode::Off {
        if let Some(limit) = policy.memory_bytes {
            if let Some(m) = memory_measurement(measurements) {
                let measured = m.value.expect("measured memory");
                if measured > limit {
                    over.push(OverJudge {
                        kind: "memory".into(),
                        measured: measured.to_string(),
                        limit: limit.to_string(),
                        basis: m.method.into(),
                    });
                }
            }
        }
    }
    over
}
pub(crate) fn memory_measurement(measurements: &[p::Measurement]) -> Option<&p::Measurement> {
    [
        MetricKind::PeakMemory,
        MetricKind::PeakRss,
        MetricKind::PeakWorkingSet,
        MetricKind::PeakJobCommit,
    ]
    .into_iter()
    .find_map(|kind| {
        measurements
            .iter()
            .find(|m| m.kind == kind && m.value.is_some())
    })
}
pub(crate) fn solution(role: &Role) -> bool {
    matches!(
        role,
        Role::Test { .. } | Role::Pass { .. } | Role::Raw | Role::Session { .. }
    )
}
pub(crate) fn for_execution(policy: &Policy, execution: &ExecutionReport) -> Vec<OverJudge> {
    if !solution(&execution.plan.role) {
        return Vec::new();
    }
    if let Some(crate::jobs::engine::ExecutionRecord::Started(root)) = execution.evidence.as_deref()
    {
        return compare(
            policy,
            root.timing
                .wall
                .map_or(0, |wall| wall.as_micros().min(u128::from(u64::MAX)) as u64),
            &root.measurements,
        );
    }
    Vec::new()
}
pub(crate) fn for_test(
    policy: &Policy,
    test: &TestReport,
    executions: &[ExecutionReport],
) -> Vec<OverJudge> {
    if let Some(participation) = test.session.as_ref().and_then(|s| s.persistent.as_ref()) {
        return executions.iter().filter(|e| matches!(e.plan.role, Role::Session { session } if session == participation.session)).flat_map(|e| for_execution(policy, e)).collect();
    }
    executions.iter()
        .filter(|e| e.plan.index >= test.first_execution && e.plan.index < test.first_execution.saturating_add(test.execution_count))
        .filter(|e| matches!(&e.plan.role, Role::Test { test: id } | Role::Pass { test: id, .. } if id == test.frozen.id.as_str()))
        .flat_map(|e| for_execution(policy, e)).collect()
}
pub(crate) fn notices(policy: &Policy) -> Vec<String> {
    if policy.debug {
        return Vec::new();
    }
    let mut notices = policy.memory_fallback.iter().cloned().collect::<Vec<_>>();
    if policy.memory.mode != Mode::Off
        && policy.memory_bytes.is_some()
        && policy.memory_measured == Some(false)
    {
        notices.push("memory not measured on this platform".into());
    }
    notices
}
pub(crate) fn warning(id: &str, over: &OverJudge) -> String {
    let measured = over.measured.parse().unwrap_or(0);
    let limit = over.limit.parse().unwrap_or(0);
    if over.kind == "time" {
        let basis = if over.basis == "cpu" {
            "CPU"
        } else {
            "wall (CPU unavailable)"
        };
        format!(
            "{id}: {} {basis}, over the judge's {} limit",
            crate::human::duration(Some(measured)),
            crate::human::time_limit(Some(limit))
        )
    } else {
        // The measuring method stays in the report; people need the numbers.
        format!(
            "{id}: {}, over the judge's {} memory limit",
            crate::human::size(measured),
            crate::human::size(limit),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn policy() -> Policy {
        let merged = crate::config::compose(&[], Platform::host());
        let mut policy = Policy::compose(&merged, "python", None);
        policy.time_ms = Some(1000);
        policy.memory_bytes = Some(1024);
        policy
    }
    fn measurement(kind: MetricKind, value: Option<u64>) -> p::Measurement {
        p::Measurement {
            kind,
            value,
            unit: if kind == MetricKind::CpuTime {
                p::Unit::Microseconds
            } else {
                p::Unit::Bytes
            },
            scope: p::Scope::Root,
            aggregation: p::Aggregation::MaxOfProcesses,
            completeness: p::Completeness::Final,
            method: "fixture",
            reason: value.is_none().then(|| "unsupported_platform".into()),
            sampling: None,
        }
    }
    #[test]
    fn a_run_stopped_at_the_enforced_judge_time_gets_no_time_warning() {
        let mut policy = policy();
        policy.time.mode = Mode::Enforce;
        policy.enforced_deadline_ms = policy.time_ms;
        let limit = policy.time_ms.unwrap() * 1000;
        let cpu = [measurement(MetricKind::CpuTime, Some(limit + 5_000))];
        assert!(
            compare(&policy, limit + 8_000, &cpu)
                .iter()
                .all(|o| o.kind != "time")
        );
        policy.enforced_deadline_ms = None;
        assert!(
            compare(&policy, limit + 8_000, &cpu)
                .iter()
                .any(|o| o.kind == "time")
        );
    }
    #[test]
    fn judge_limits_time_prefers_cpu_and_falls_back_to_labelled_wall() {
        let policy = policy();
        assert!(
            compare(
                &policy,
                9_000_000,
                &[measurement(MetricKind::CpuTime, Some(999_999))]
            )
            .is_empty()
        );
        assert!(compare(&policy, 1_000_000, &[]).is_empty());
        let over = compare(&policy, 1_420_000, &[]);
        assert_eq!(over[0].basis, "wall_fallback");
        assert!(warning("sample-2", &over[0]).contains("wall (CPU unavailable)"));
        let over = compare(
            &policy,
            1,
            &[measurement(MetricKind::CpuTime, Some(1_420_000))],
        );
        assert_eq!(over[0].basis, "cpu");
        assert!(warning("sample-2", &over[0]).contains("CPU, over the judge's 1 s limit"));
    }
    #[test]
    fn judge_limits_memory_uses_reported_peak_and_human_size() {
        let mut policy = policy();
        policy.time.mode = Mode::Off;
        assert!(compare(&policy, 0, &[measurement(MetricKind::PeakRss, Some(1024))]).is_empty());
        let over = compare(&policy, 0, &[measurement(MetricKind::PeakRss, Some(2048))]);
        assert_eq!(over[0].kind, "memory");
        assert!(warning("a", &over[0]).contains("2 KiB, over the judge's 1 KiB memory limit"));
        assert!(compare(&policy, 0, &[measurement(MetricKind::PeakRss, None)]).is_empty());
    }
    #[test]
    fn judge_limits_absent_off_and_debug_never_warn() {
        let mut policy = policy();
        policy.time_ms = None;
        policy.memory_bytes = None;
        assert!(compare(&policy, u64::MAX, &[]).is_empty());
        let mut policy = self::policy();
        policy.debug = true;
        assert!(
            compare(
                &policy,
                u64::MAX,
                &[measurement(MetricKind::PeakRss, Some(u64::MAX))]
            )
            .is_empty()
        );
        policy.debug = false;
        policy.time.mode = Mode::Off;
        policy.memory.mode = Mode::Off;
        assert!(
            compare(
                &policy,
                u64::MAX,
                &[measurement(MetricKind::PeakRss, Some(u64::MAX))]
            )
            .is_empty()
        );
    }
}

#[cfg(test)]
mod notice_tests {
    use super::*;
    #[test]
    fn memory_measurement_and_enforcement_notices_are_command_level_and_debug_suppresses_them() {
        let mut policy = Policy::compose(
            &crate::config::compose(&[], Platform::host()),
            "python",
            None,
        );
        policy.memory_bytes = Some(1024);
        policy.memory_measured = Some(false);
        assert_eq!(notices(&policy), ["memory not measured on this platform"]);
        policy.memory_fallback =
            Some("memory limit not enforced: cgroup v2 not delegated; warning only".into());
        assert_eq!(notices(&policy).len(), 2);
        policy.memory.mode = Mode::Off;
        policy.memory_fallback = None;
        assert!(notices(&policy).is_empty());
        policy.memory.mode = Mode::Warn;
        policy.debug = true;
        assert!(notices(&policy).is_empty());
    }
}
