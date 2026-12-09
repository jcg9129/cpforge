//! Informative measurements, explicit local mechanisms, and doctor capabilities.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetricKind {
    PeakMemory,
    PeakRss,
    PeakWorkingSet,
    PeakJobCommit,
    CpuTime,
    ProcessLifetime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Bytes,
    Microseconds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Root,
    RootAndWaitedDescendants,
    Job,
    Cgroup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aggregation {
    MaxOfProcesses,
    Sum,
    JobPeak,
    CgroupPeak,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Completeness {
    Final,
    Partial,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Measurement {
    pub kind: MetricKind,
    pub value: Option<u64>,
    pub unit: Unit,
    pub scope: Scope,
    pub aggregation: Aggregation,
    pub completeness: Completeness,
    pub method: &'static str,
    pub reason: Option<String>,
    pub sampling: Option<Sampling>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sampling {
    pub interval_us: u64,
    pub samples: u64,
    pub incomplete_samples: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwapLimit {
    Zero,
    NotLimited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalLimit {
    AddressSpace { bytes: u64 },
    JobCommit { bytes: u64 },
    CgroupMemory { bytes: u64 },
    SampledMemory { bytes: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitKind {
    AddressSpace,
    JobCommit,
    CgroupMemory,
    SampledMemory,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitValidation {
    Zero,
    Duplicate,
    OutOfRange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OuterRestriction {
    None,
    Known(u64),
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledLimit {
    pub configured: LocalLimit,
    pub inherited: Option<(u64, u64)>,
    pub normalised: u64,
    pub installed: Option<u64>,
    pub swap: Option<SwapLimit>,
    pub mechanism: &'static str,
    pub outer: OuterRestriction,
}

/// Checked page rounding shared by planning and installation.
pub fn normalise_limit(bytes: u64, page: u64, maximum: u64) -> Result<u64, LimitValidation> {
    if bytes == 0 {
        return Err(LimitValidation::Zero);
    }
    if page == 0 {
        return Err(LimitValidation::OutOfRange);
    }
    ((bytes - 1) / page + 1)
        .checked_mul(page)
        .filter(|value| *value < maximum)
        .ok_or(LimitValidation::OutOfRange)
}

/// Facts from the single local-counter read at root observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryEvidence {
    NoCgroup,
    EventsUnavailable,
    EventsUnreadable,
    LocalEvents { oom: u64, oom_kill: u64 },
}
impl MemoryEvidence {
    pub fn memory_limit(self) -> bool {
        matches!(self, Self::LocalEvents { oom, oom_kill } if oom > 0 && oom_kill > 0)
    }
    pub fn note(self) -> Option<super::Note> {
        match self {
            Self::NoCgroup => None,
            Self::EventsUnavailable => Some(super::Note::MemoryEventsUnavailable),
            Self::EventsUnreadable => Some(super::Note::MemoryEventsUnreadable),
            Self::LocalEvents { oom, oom_kill } if oom_kill > 0 => {
                Some(super::Note::OomKillObserved {
                    count: oom_kill,
                    oom,
                })
            }
            Self::LocalEvents { .. } => None,
        }
    }
}

/// Resolve requested measurements in first occurrence order.
pub fn requested_metrics(kinds: &[MetricKind], limits: &[LocalLimit]) -> Vec<MetricKind> {
    let mut resolved = Vec::with_capacity(6);
    for &kind in kinds {
        if !resolved.contains(&kind) {
            resolved.push(kind);
        }
    }
    if limits
        .iter()
        .any(|limit| matches!(limit, LocalLimit::SampledMemory { .. }))
        && !resolved.contains(&MetricKind::PeakMemory)
    {
        resolved.push(MetricKind::PeakMemory);
    }
    resolved
}

/// A probe is informative: every run still checks installation independently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capability<K> {
    pub kind: K,
    pub compiled: bool,
    pub probe: Result<(), String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub metrics: Vec<Capability<MetricKind>>,
    pub limits: Vec<Capability<LimitKind>>,
    pub observers: Vec<Capability<&'static str>>,
    pub connected_runs: Capability<&'static str>,
    pub deferred: Vec<Capability<&'static str>>,
}

/// Cheap, non-spawning probes; no limits or process-wide state are changed.
#[cfg(not(target_os = "macos"))]
pub fn capabilities() -> Capabilities {
    #[cfg(target_os = "linux")]
    let (accounting, address_space, pidfd, procfs) = super::sys::probe_capabilities();
    #[cfg(not(target_os = "linux"))]
    let (accounting, address_space, pidfd, procfs) =
        (unsupported(), unsupported(), unsupported(), unsupported());
    #[cfg(target_os = "linux")]
    let (cgroup_peak, cgroup_limit) = (
        super::sys::cgroup::probe(true),
        super::sys::cgroup::probe(false),
    );
    #[cfg(not(target_os = "linux"))]
    let (cgroup_peak, cgroup_limit) = (
        Err(memory_probe_reason(true).into()),
        Err(memory_probe_reason(true).into()),
    );
    let linux = cfg!(target_os = "linux");
    Capabilities {
        metrics: [
            MetricKind::PeakMemory,
            MetricKind::PeakRss,
            MetricKind::PeakWorkingSet,
            MetricKind::PeakJobCommit,
            MetricKind::CpuTime,
            MetricKind::ProcessLifetime,
        ]
        .into_iter()
        .map(|kind| {
            let compiled = linux
                && matches!(
                    kind,
                    MetricKind::PeakMemory | MetricKind::PeakRss | MetricKind::CpuTime
                );
            Capability {
                kind,
                compiled,
                probe: if kind == MetricKind::PeakMemory {
                    cgroup_peak.clone()
                } else if compiled {
                    accounting.clone()
                } else {
                    unsupported()
                },
            }
        })
        .collect(),
        limits: vec![
            Capability {
                kind: LimitKind::CgroupMemory,
                compiled: linux,
                probe: cgroup_limit,
            },
            Capability {
                kind: LimitKind::SampledMemory,
                compiled: false,
                probe: Err(memory_probe_reason(false).into()),
            },
            Capability {
                kind: LimitKind::AddressSpace,
                compiled: linux,
                probe: address_space,
            },
            Capability {
                kind: LimitKind::JobCommit,
                compiled: false,
                probe: unsupported(),
            },
        ],
        observers: vec![
            Capability {
                kind: "pidfd",
                compiled: linux,
                probe: pidfd,
            },
            Capability {
                kind: "procfs supported view",
                compiled: linux,
                probe: procfs,
            },
        ],
        connected_runs: Capability {
            kind: "connected runs",
            compiled: linux,
            probe: if linux { Ok(()) } else { unsupported() },
        },
        deferred: ["--jobs", "build cache"]
            .into_iter()
            .map(|kind| Capability {
                kind,
                compiled: false,
                probe: Err("unavailable feature".into()),
            })
            .collect(),
    }
}

#[cfg(target_os = "macos")]
pub fn capabilities() -> Capabilities {
    let (footprint, sampled_limit) = super::sys::macos::memory::probe();
    Capabilities {
        metrics: [
            MetricKind::PeakMemory,
            MetricKind::PeakRss,
            MetricKind::PeakWorkingSet,
            MetricKind::PeakJobCommit,
            MetricKind::CpuTime,
            MetricKind::ProcessLifetime,
        ]
        .into_iter()
        .map(|kind| {
            let compiled = matches!(
                kind,
                MetricKind::PeakMemory | MetricKind::PeakRss | MetricKind::CpuTime
            );
            Capability {
                kind,
                compiled,
                probe: if kind == MetricKind::PeakMemory {
                    footprint.clone()
                } else if compiled {
                    Ok(())
                } else {
                    unsupported()
                },
            }
        })
        .collect(),
        limits: [
            LimitKind::AddressSpace,
            LimitKind::JobCommit,
            LimitKind::CgroupMemory,
            LimitKind::SampledMemory,
        ]
        .into_iter()
        .map(|kind| Capability {
            kind,
            compiled: kind == LimitKind::SampledMemory,
            probe: match kind {
                LimitKind::CgroupMemory => Err(memory_probe_reason(true).into()),
                LimitKind::SampledMemory => sampled_limit.clone(),
                _ => unsupported(),
            },
        })
        .collect(),
        observers: vec![
            Capability {
                kind: "kqueue",
                compiled: true,
                probe: super::sys::macos::probe_observer().map_err(|error| error.to_string()),
            },
            Capability {
                kind: "libproc cleanup verification",
                compiled: true,
                probe: super::sys::macos::probe_cleanup().map_err(|reason| format!("{reason:?}")),
            },
        ],
        connected_runs: Capability {
            kind: "connected runs",
            compiled: true,
            probe: Ok(()),
        },
        deferred: ["--jobs", "build cache"]
            .into_iter()
            .map(|kind| Capability {
                kind,
                compiled: false,
                probe: Err("unavailable feature".into()),
            })
            .collect(),
    }
}

fn unsupported() -> Result<(), String> {
    Err("unsupported on this platform".into())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn measurements(kinds: &[MetricKind]) -> Vec<Measurement> {
    let mut result = Vec::with_capacity(6);
    for &kind in kinds {
        if result.iter().any(|m: &Measurement| m.kind == kind) {
            continue;
        }
        let (unit, scope, aggregation, method) = match kind {
            MetricKind::PeakMemory => (
                Unit::Bytes,
                if cfg!(target_os = "linux") {
                    Scope::Cgroup
                } else {
                    Scope::Root
                },
                if cfg!(target_os = "linux") {
                    Aggregation::CgroupPeak
                } else {
                    Aggregation::MaxOfProcesses
                },
                if cfg!(target_os = "linux") {
                    "cgroup_memory_peak"
                } else {
                    "sampled_phys_footprint"
                },
            ),
            MetricKind::PeakRss => (
                Unit::Bytes,
                Scope::RootAndWaitedDescendants,
                Aggregation::MaxOfProcesses,
                "wait4 ru_maxrss",
            ),
            MetricKind::CpuTime => (
                Unit::Microseconds,
                Scope::RootAndWaitedDescendants,
                Aggregation::Sum,
                "wait4 ru_utime + ru_stime",
            ),
            MetricKind::PeakWorkingSet => (
                Unit::Bytes,
                Scope::Root,
                Aggregation::MaxOfProcesses,
                "unsupported",
            ),
            MetricKind::PeakJobCommit => {
                (Unit::Bytes, Scope::Job, Aggregation::JobPeak, "unsupported")
            }
            MetricKind::ProcessLifetime => (
                Unit::Microseconds,
                Scope::Root,
                Aggregation::Sum,
                "unsupported",
            ),
        };
        result.push(Measurement {
            sampling: (kind == MetricKind::PeakMemory && cfg!(target_os = "macos")).then_some(
                Sampling {
                    interval_us: 10_000,
                    samples: 0,
                    incomplete_samples: 0,
                },
            ),
            kind,
            value: None,
            unit,
            scope,
            aggregation,
            method,
            completeness: Completeness::Partial,
            reason: Some(
                if kind == MetricKind::PeakMemory {
                    if cfg!(target_os = "linux") {
                        "not_delegated"
                    } else {
                        "accounting_failed"
                    }
                } else if matches!(kind, MetricKind::PeakRss | MetricKind::CpuTime) {
                    "root was not reaped"
                } else {
                    "unsupported on this platform"
                }
                .into(),
            ),
        });
    }
    result
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn record_usage(outcome: &mut super::RootOutcome, usage: super::sys::RawRusage) {
    let confirmed = outcome.termination.cleanup == super::Cleanup::Confirmed;
    for measurement in &mut outcome.measurements {
        measurement.value = match measurement.kind {
            MetricKind::PeakRss => Some(usage.maxrss_bytes),
            MetricKind::CpuTime => Some(
                (usage.user + usage.system)
                    .as_micros()
                    .min(u128::from(u64::MAX)) as u64,
            ),
            _ => continue,
        };
        measurement.completeness = if confirmed {
            Completeness::Final
        } else {
            Completeness::Partial
        };
        measurement.reason = (!confirmed).then(|| "cleanup not confirmed".into());
    }
}

/// Reason for a memory mechanism unavailable on this platform.
pub fn memory_probe_reason(cgroup: bool) -> &'static str {
    if cgroup && cfg!(target_os = "linux") {
        "not_delegated"
    } else if !cgroup && cfg!(target_os = "macos") {
        "interface_unavailable"
    } else {
        "unsupported_platform"
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn connected_capability_matches_the_session_platforms() {
        let connected = super::capabilities().connected_runs;
        let supported = cfg!(any(target_os = "linux", target_os = "macos"));
        assert_eq!(connected.kind, "connected runs");
        assert_eq!(connected.compiled, supported);
        assert_eq!(connected.probe.is_ok(), supported);
    }
    #[test]
    fn memory_limit_rounding_is_checked_at_all_boundaries() {
        use super::{LimitValidation, normalise_limit};
        assert_eq!(
            normalise_limit(0, 4096, u64::MAX),
            Err(LimitValidation::Zero)
        );
        for (bytes, rounded) in [(1, 4096), (4096, 4096), (4097, 8192)] {
            assert_eq!(normalise_limit(bytes, 4096, u64::MAX), Ok(rounded));
        }
        for (bytes, page, maximum) in [
            (1, 0, u64::MAX),
            (u64::MAX, 4096, u64::MAX),
            (u64::MAX, 1, u64::MAX),
            (4097, 4096, 8192),
        ] {
            assert_eq!(
                normalise_limit(bytes, page, maximum),
                Err(LimitValidation::OutOfRange)
            );
        }
        assert_eq!(normalise_limit(u64::MAX - 1, 1, u64::MAX), Ok(u64::MAX - 1));
    }

    #[test]
    fn memory_metric_resolution_and_unavailable_probes_are_portable() {
        use super::*;
        assert_eq!(
            requested_metrics(
                &[
                    MetricKind::CpuTime,
                    MetricKind::CpuTime,
                    MetricKind::PeakRss
                ],
                &[LocalLimit::SampledMemory { bytes: 1 }]
            ),
            vec![
                MetricKind::CpuTime,
                MetricKind::PeakRss,
                MetricKind::PeakMemory
            ]
        );
        assert_eq!(
            requested_metrics(
                &[
                    MetricKind::PeakMemory,
                    MetricKind::CpuTime,
                    MetricKind::PeakMemory
                ],
                &[LocalLimit::SampledMemory { bytes: 1 }]
            ),
            vec![MetricKind::PeakMemory, MetricKind::CpuTime]
        );
        for kind in [LimitKind::CgroupMemory, LimitKind::SampledMemory] {
            let capability = capabilities()
                .limits
                .into_iter()
                .find(|c| c.kind == kind)
                .unwrap();
            if (cfg!(target_os = "linux") && kind == LimitKind::CgroupMemory)
                || (cfg!(target_os = "macos") && kind == LimitKind::SampledMemory)
            {
                assert!(capability.compiled);
            } else {
                assert!(!capability.compiled);
                assert_eq!(
                    capability.probe,
                    Err(memory_probe_reason(kind == LimitKind::CgroupMemory).into())
                );
            }
        }
    }
}
