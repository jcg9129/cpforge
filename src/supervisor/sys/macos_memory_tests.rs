use super::*;
use std::collections::VecDeque;

struct Scripted {
    identities: VecDeque<Option<Identity>>,
    bytes: VecDeque<Option<u64>>,
    reads: Vec<i32>,
}
impl Processes for Scripted {
    fn identity(&mut self, _pid: i32) -> Option<Identity> {
        self.identities
            .pop_front()
            .expect("identity script exhausted")
    }
    fn footprint(&mut self, pid: i32, _lifetime: bool) -> Option<u64> {
        self.reads.push(pid);
        self.bytes.pop_front().expect("footprint script exhausted")
    }
}
fn identity(pid: u32) -> Identity {
    Identity {
        pid,
        group: 10,
        seconds: 7,
        micros: 9,
    }
}
fn scripted(identities: Vec<Option<Identity>>, bytes: Vec<Option<u64>>) -> Scripted {
    Scripted {
        identities: identities.into(),
        bytes: bytes.into(),
        reads: Vec::new(),
    }
}

#[test]
fn identity_failures_reuse_and_group_departure_invalidate_even_successful_reads() {
    let valid = identity(10);
    for changed in [
        None,
        Some(Identity { pid: 11, ..valid }),
        Some(Identity { group: 11, ..valid }),
        Some(Identity {
            seconds: 8,
            ..valid
        }),
        Some(Identity {
            micros: 10,
            ..valid
        }),
    ] {
        let mut api = scripted(vec![Some(valid), changed], vec![Some(100)]);
        let mut total = Aggregate::default();
        assert_eq!(total.sample(&mut api, 10, &mut [10], true, Some(1)), None);
        assert_eq!(
            (total.samples, total.incomplete, total.root_max),
            (1, 1, None)
        );
    }
    for before in [
        None,
        Some(Identity { group: 11, ..valid }),
        Some(Identity { pid: 11, ..valid }),
    ] {
        let mut api = scripted(vec![before], Vec::new());
        let mut total = Aggregate::default();
        assert_eq!(total.sample(&mut api, 10, &mut [10], true, Some(1)), None);
        assert!(api.reads.is_empty());
        assert_eq!(total.incomplete, 1);
    }
}

#[test]
fn incomplete_sum_never_triggers_and_retains_only_validated_root_samples() {
    for (child_bytes, enumerated) in [(None, true), (Some(u64::MAX), true), (Some(20), false)] {
        let mut ids = vec![Some(identity(10)); 2];
        ids.push(Some(identity(11)));
        if child_bytes.is_some() {
            ids.push(Some(identity(11)));
        }
        let mut api = scripted(ids, vec![Some(100), child_bytes]);
        let mut total = Aggregate::default();
        assert_eq!(
            total.sample(&mut api, 10, &mut [11, 10, 10, 0], enumerated, Some(1)),
            None
        );
        assert_eq!(api.reads, [10, 11]);
        assert_eq!(
            (total.samples, total.incomplete, total.root_max),
            (1, 1, Some(100))
        );
    }
}

#[test]
fn complete_group_sum_is_strict_and_distinct_pids_are_read_once() {
    for (limit, expected) in [(119, Some(120)), (120, None), (121, None)] {
        let mut api = scripted(
            vec![
                Some(identity(10)),
                Some(identity(10)),
                Some(identity(11)),
                Some(identity(11)),
            ],
            vec![Some(60), Some(60)],
        );
        let mut total = Aggregate::default();
        assert_eq!(
            total.sample(&mut api, 10, &mut [11, 10, 11, 0], true, Some(limit)),
            expected
        );
        assert_eq!(api.reads, [10, 11]);
        assert_eq!(
            (total.samples, total.incomplete, total.root_max),
            (1, 0, Some(60))
        );
    }
}

#[test]
fn enumeration_failure_negative_pid_and_counter_saturation_are_incomplete() {
    let mut total = Aggregate {
        samples: u64::MAX,
        incomplete: u64::MAX,
        root_max: None,
    };
    let mut api = scripted(Vec::new(), Vec::new());
    for mut pids in [vec![], vec![-1, 0]] {
        assert_eq!(total.sample(&mut api, 10, &mut pids, false, Some(1)), None);
        assert_eq!((total.samples, total.incomplete), (u64::MAX, u64::MAX));
    }
}

#[test]
fn real_enumeration_saturation_does_not_claim_a_complete_sample() {
    // SAFETY: querying our group does not mutate process state.
    let group = unsafe { libc::getpgrp() };
    let (count, complete) = enumerate(group, &mut [0]);
    assert_eq!(count, 1);
    assert!(!complete);
}

#[test]
fn delayed_ticks_skip_catch_up_and_early_samples_keep_the_target_interval() {
    let origin = Instant::now();
    assert_eq!(
        next_sample(origin, origin),
        origin + Duration::from_millis(10)
    );
    assert_eq!(
        next_sample(origin, origin + Duration::from_millis(9)),
        origin + Duration::from_millis(10)
    );
    for delay in [10, 11, 99, 1000] {
        let now = origin + Duration::from_millis(delay);
        assert_eq!(next_sample(origin, now), now + Duration::from_millis(10));
    }
}

#[test]
fn final_and_sampled_measurements_preserve_counters_and_missing_values() {
    for (root_max, lifetime, value, completeness, method, reason) in [
        (
            None,
            None,
            None,
            Completeness::Partial,
            "sampled_phys_footprint",
            Some("accounting_failed"),
        ),
        (
            Some(64),
            None,
            Some(64),
            Completeness::Partial,
            "sampled_phys_footprint",
            Some("sampled"),
        ),
        (
            Some(64),
            Some(96),
            Some(96),
            Completeness::Final,
            "rusage_lifetime_max_phys_footprint",
            None,
        ),
        (
            None,
            Some(96),
            Some(96),
            Completeness::Final,
            "rusage_lifetime_max_phys_footprint",
            None,
        ),
    ] {
        let aggregate = Aggregate {
            samples: 4,
            incomplete: 2,
            root_max,
        };
        let mut measurements =
            crate::supervisor::accounting::measurements(&[MetricKind::PeakMemory]);
        aggregate.record(&mut measurements[0], lifetime);
        let metric = &measurements[0];
        assert_eq!(metric.value, value);
        assert_eq!(metric.completeness, completeness);
        assert_eq!(metric.method, method);
        assert_eq!(metric.reason.as_deref(), reason);
        assert_eq!(metric.scope, crate::supervisor::Scope::Root);
        assert_eq!(
            metric.sampling,
            Some(Sampling {
                interval_us: 10_000,
                samples: 4,
                incomplete_samples: 2
            })
        );
    }
}

#[test]
fn live_child_probe_and_per_run_limit_validation_use_the_native_interfaces() {
    assert_eq!(probe(), (Ok(()), Ok(())));
    use crate::supervisor::{LimitValidation, LocalLimit};
    assert!(matches!(
        super::super::prepare_limits(&[LocalLimit::AddressSpace { bytes: 1 }]),
        Err(NotStarted::UnsupportedLimit)
    ));
    assert!(matches!(
        super::super::prepare_limits(&[LocalLimit::SampledMemory { bytes: 0 }]),
        Err(NotStarted::InvalidLimit(LimitValidation::Zero))
    ));
    assert!(matches!(
        super::super::prepare_limits(&[LocalLimit::SampledMemory { bytes: u64::MAX }]),
        Err(NotStarted::InvalidLimit(LimitValidation::OutOfRange))
    ));
    assert!(matches!(
        super::super::prepare_limits(&[LocalLimit::SampledMemory { bytes: 1 }; 2]),
        Err(NotStarted::InvalidLimit(LimitValidation::Duplicate))
    ));
    let limits =
        super::super::prepare_limits(&[LocalLimit::SampledMemory { bytes: 4097 }]).unwrap();
    assert!(limits[0].normalised >= 4097);
    assert_eq!(limits[0].installed, Some(limits[0].normalised));
    assert_eq!(limits[0].inherited, None);
    assert_eq!(limits[0].swap, None);
    assert_eq!(limits[0].outer, crate::supervisor::OuterRestriction::None);
}
