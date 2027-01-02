use super::*;
use crate::{
    config::judge_limits::{Mode, Policy, Setting},
    judge_limits::OverJudge,
};

fn policy() -> Policy {
    Policy {
        time: Setting {
            mode: Mode::Enforce,
            source: "--judge-time".into(),
        },
        memory: Setting {
            mode: Mode::Warn,
            source: "workspace/cpforge.toml:judge_limits.memory".into(),
        },
        time_ms: Some(1000),
        memory_bytes: Some(256 << 20),
        debug: false,
        local_deadline_ms: Some(10_000),
        enforced_deadline_ms: Some(1000),
        enforced_memory_bytes: None,
        explicit_memory_bytes: Some(128 << 20),
        explicit_memory_source: Some("workspace/cpforge.toml:run.limits.cgroup_memory".into()),
        memory_mechanism: None,
        memory_fallback: Some(
            "memory limit not enforced: cgroup v2 not delegated; warning only".into(),
        ),
        memory_measured: Some(false),
    }
}
fn observations() -> Vec<OverJudge> {
    vec![
        OverJudge {
            kind: "time".into(),
            measured: "1420000".into(),
            limit: "1000000".into(),
            basis: "cpu".into(),
        },
        OverJudge {
            kind: "memory".into(),
            measured: "536870912".into(),
            limit: "268435456".into(),
            basis: "wait4 ru_maxrss".into(),
        },
    ]
}
#[test]
fn judge_policy_and_observations_match_independent_wire_vector() {
    let encoded = value::encode(&Value::Array(vec![
        judging::serialized(&policy()).unwrap(),
        judging::serialized(&observations()).unwrap(),
    ]));
    assert_eq!(encoded, include_bytes!("fixtures/judge_limits.json"));
    let policy_json = read::read_json(&encoded).unwrap();
    assert_eq!(
        serde_json::from_value::<Policy>(policy_json[0].clone()).unwrap(),
        policy()
    );
    assert_eq!(
        serde_json::from_value::<Vec<OverJudge>>(policy_json[1].clone()).unwrap(),
        observations()
    );
}
#[test]
fn schema_four_requires_policy_fields_and_canonical_exceedance_values() {
    let mut report = read::read_json(include_bytes!("fixtures/debug_report.json")).unwrap();
    report["target"]["judge_limits"] = serde_json::to_value(policy()).unwrap();
    report["tests"][0]["over_judge"] = serde_json::to_value(observations()).unwrap();
    let valid =
        |v: &serde_json::Value| read::validate_job_source(v, serde_json::to_vec(v).unwrap().len());
    valid(&report).unwrap();
    for key in [
        "time",
        "memory",
        "time_ms",
        "memory_bytes",
        "debug",
        "local_deadline_ms",
        "enforced_deadline_ms",
        "enforced_memory_bytes",
        "explicit_memory_bytes",
        "explicit_memory_source",
        "memory_mechanism",
        "memory_fallback",
        "memory_measured",
    ] {
        let mut missing = report.clone();
        missing["target"]["judge_limits"]
            .as_object_mut()
            .unwrap()
            .remove(key);
        assert!(valid(&missing).is_err(), "{key}");
    }
    for (key, value) in [
        ("measured", serde_json::json!(1420000)),
        ("limit", serde_json::json!("01")),
        ("measured", serde_json::json!("1000000")),
        ("basis", serde_json::json!("unknown")),
        ("kind", serde_json::json!("other")),
    ] {
        let mut invalid = report.clone();
        invalid["tests"][0]["over_judge"][0][key] = value;
        assert!(valid(&invalid).is_err(), "{key}");
    }
    let mut invalid = report;
    invalid["target"]["judge_limits"]["memory_bytes"] = serde_json::json!(268435456);
    assert!(valid(&invalid).is_err());
}

#[test]
fn judge_sources_and_observation_bases_respect_report_bounds() {
    let mut report = read::read_json(include_bytes!("fixtures/debug_report.json")).unwrap();
    report["target"]["judge_limits"] = serde_json::to_value(policy()).unwrap();
    report["tests"][0]["over_judge"] = serde_json::to_value(observations()).unwrap();
    let valid =
        |v: &serde_json::Value| read::validate_job_source(v, serde_json::to_vec(v).unwrap().len());
    for source in ["time", "memory"] {
        let mut invalid = report.clone();
        invalid["target"]["judge_limits"][source]["source"] = "x".repeat(513).into();
        assert!(valid(&invalid).is_err());
    }
    for basis in ["method\ncontrol", "method\"quote", "método"] {
        let mut invalid = report.clone();
        invalid["tests"][0]["over_judge"][1]["basis"] = basis.into();
        assert!(valid(&invalid).is_err());
    }
    let mut invalid = report;
    invalid["executions"][0]["over_judge"] =
        serde_json::to_value([observations(), observations()].concat()).unwrap();
    assert!(valid(&invalid).is_err());
}

#[test]
fn judge_observations_allow_both_limits_on_each_of_two_passes() {
    let reports = read::read_json(include_bytes!("fixtures/run_twice_reports.json")).unwrap();
    let mut report = reports[0].clone();
    report["tests"][0]["over_judge"] =
        serde_json::to_value([observations(), observations()].concat()).unwrap();
    read::validate_job_source(&report, serde_json::to_vec(&report).unwrap().len()).unwrap();
}
