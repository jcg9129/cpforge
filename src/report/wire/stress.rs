use super::{judging, run, value::*};
use crate::jobs::engine::{self as e, stress::*};

pub(super) fn stress(v: &StressReport, report: &e::ReportData) -> Result<Value> {
    if v.over_judge.len() > 16
        || v.over_judge
            .iter()
            .any(|group| group.over_judge.is_empty() || group.over_judge.len() > 2)
        || (v.over_judge.len() as u64).checked_add(v.over_judge_dropped) != Some(v.over_judge_runs)
    {
        return Err(Error("stress judge observations exceed bound or counts"));
    }
    let (mut mode, start, budget) = match v.schedule {
        Schedule::Search {
            start_seed, budget, ..
        } => (
            "search",
            start_seed,
            obj([
                ("iterations", u(budget.iterations)),
                ("time_us", dur(budget.time)?),
            ]),
        ),
        Schedule::Replay { seed, .. } => ("replay", seed, Value::Null),
    };
    if v.replay.as_ref().is_some_and(|r| r.binaries) {
        mode = "replay_binaries";
    }
    if report.details.replay.is_some() {
        mode = "replay_transcript";
    }
    let last = match v.schedule {
        Schedule::Search { start_seed, .. } => v
            .counters
            .admitted
            .checked_sub(1)
            .and_then(|n| start_seed.checked_add(n)),
        Schedule::Replay { seed, .. } => (v.counters.admitted != 0).then_some(seed),
    };
    let mut classes = Vec::new();
    for (index, class) in IterationClass::ALL.into_iter().enumerate() {
        let Some(aggregate) = &v.classes[index] else {
            continue;
        };
        classes.push(obj([
            ("class", s(class.token())),
            ("count", u(v.counters.classes[index])),
            (
                "first",
                obj([
                    ("iteration", u(aggregate.first.0)),
                    ("seed", u(aggregate.first.1)),
                ]),
            ),
            (
                "diagnostics",
                checked_array(&aggregate.diagnostics, 16, |diag| {
                    Ok(obj([
                        ("iteration", u(diag.iteration)),
                        ("seed", u(diag.seed)),
                        ("role", s(diag.decision.role.map_or("none", |r| r.token()))),
                        ("reason", s(diag.decision.reason)),
                        ("source", s(diag.source)),
                        ("text", judging::text(&diag.text, 1024, false)?),
                    ]))
                })?,
            ),
            ("diagnostics_dropped", n(aggregate.diagnostics_dropped)),
        ]));
    }
    let mut timing = Vec::new();
    for (role, timing_row) in BatchRole::ORDER
        .into_iter()
        .map(|role| (role, v.timing[role.index()]))
    {
        if timing_row.runs == 0 {
            continue;
        }
        timing.push(obj([
            ("role", s(role.token())),
            ("runs", u(timing_row.runs)),
            (
                "wall_us",
                timing_row.wall.map_or(Value::Null, |[min, max, total]| {
                    obj([("min", u(min)), ("max", u(max)), ("total", u(total))])
                }),
            ),
        ]));
    }
    if timing.len() > 10 {
        return Err(Error("stress timing exceeds bound"));
    }
    let failures = checked_array(&v.failures, 20, |failure| {
        let saved = match failure.saved {
            SaveOutcome::NotSaved(reason) => {
                obj([("kind", s("not_saved")), ("reason", s(reason.token()))])
            }
            SaveOutcome::Staged(reason) => obj([
                ("kind", s("not_promoted")),
                ("reason", s(reason.token())),
                ("path", s(format!("failures/{}", failure.id))),
                ("message", Value::Null),
            ]),
            SaveOutcome::Promoted => {
                let problem = report
                    .problem
                    .as_ref()
                    .ok_or(Error("promoted failure needs problem"))?;
                let root = problem
                    .dir
                    .strip_prefix(&report.workspace)
                    .map_err(|_| Error("failure problem outside workspace"))?;
                let path = root
                    .join("stress")
                    .join("failures")
                    .join(failure.id.to_string());
                obj([
                    ("kind", s("promoted")),
                    ("path", rel(&path, 168)?),
                    ("binaries", s(failure.binaries.token())),
                ])
            }
        };
        Ok(obj([
            ("id", s(failure.id.to_string())),
            ("iteration", u(failure.id.iteration)),
            ("seed", u(failure.seed)),
            ("class", s(failure.decision.class.token())),
            (
                "role",
                s(failure.decision.role.map_or("none", |r| r.token())),
            ),
            ("reason", s(failure.decision.reason)),
            ("saved", saved),
            (
                "runs",
                checked_array(&failure.runs, 10, |(role, class)| {
                    Ok(obj([
                        ("role", s(role.token())),
                        ("class", run::class(class)?),
                        ("pass", opt(role.pass(), n)),
                        (
                            "record",
                            failure
                                .records
                                .iter()
                                .find(|r| r.id.role == *role)
                                .map(|r| run::reference(&r.record))
                                .transpose()?
                                .unwrap_or(Value::Null),
                        ),
                    ]))
                })?,
            ),
        ]))
    })?;
    Ok(obj([
        ("mode", s(mode)),
        (
            "shrink",
            v.shrink
                .as_ref()
                .map(shrink)
                .transpose()?
                .unwrap_or(Value::Null),
        ),
        (
            "effective_judge",
            obj([
                (
                    "kind",
                    s(report
                        .details
                        .target
                        .as_ref()
                        .and_then(|t| t.check.as_ref())
                        .map_or(
                            if report.details.replay.is_some() {
                                "interactive"
                            } else {
                                "compare"
                            },
                            |c| c.kind.wire_token(),
                        )),
                ),
                ("overrides_ignored", b(true)),
                ("groups_applicable", b(false)),
            ]),
        ),
        (
            "shape",
            s(if v.two_pass {
                "run_twice"
            } else if v.interactive {
                "interactive"
            } else {
                "batch"
            }),
        ),
        ("seeds", obj([("start", u(start)), ("last", opt(last, u))])),
        ("budget", budget),
        (
            "stop",
            obj([
                (
                    "reason",
                    s(if report.details.replay.is_some() {
                        "replay_transcript"
                    } else {
                        v.stop.reason.token()
                    }),
                ),
                ("iteration", opt(v.stop.iteration, u)),
            ]),
        ),
        (
            "iterations",
            obj([
                ("admitted", u(v.counters.admitted)),
                ("retired", u(v.counters.retired)),
                (
                    "saved",
                    n(u32::try_from(v.counters.saved)
                        .map_err(|_| Error("saved count exceeds cap"))?),
                ),
                (
                    "promoted",
                    n(u32::try_from(v.counters.promoted)
                        .map_err(|_| Error("promoted count exceeds cap"))?),
                ),
                ("not_saved", u(v.counters.not_saved)),
            ]),
        ),
        ("over_judge", judging::serialized(&v.over_judge)?),
        ("over_judge_runs", u(v.over_judge_runs)),
        ("over_judge_dropped", u(v.over_judge_dropped)),
        ("runs", u(v.counters.runs_started)),
        ("captured_bytes", u(v.counters.captured_bytes)),
        ("binaries_bytes", u(v.binaries_bytes)),
        ("classes", Value::Array(classes)),
        ("failures", failures),
        ("failures_dropped", u(v.counters.failures_dropped)),
        ("timing", Value::Array(timing)),
        (
            "replay",
            v.replay.as_ref().map_or(Value::Null, |replay| {
                obj([
                    ("of", s(&replay.of)),
                    ("requested", s(&replay.requested)),
                    ("resolved", s(&replay.of)),
                    ("original_class", s(&replay.original_class)),
                    ("reproduced", b(replay.reproduced)),
                    ("from_input", b(replay.from_input)),
                    ("binaries", b(replay.binaries)),
                ])
            }),
        ),
        (
            "cleanup_failed",
            if v.cleanup_failed.paths.is_empty() && v.cleanup_failed.paths_dropped == 0 {
                Value::Null
            } else {
                obj([
                    (
                        "paths",
                        checked_array(&v.cleanup_failed.paths, 16, |path| {
                            Ok(super::native::nsum(
                                &super::native_bytes(path.as_os_str()),
                                256,
                            ))
                        })?,
                    ),
                    ("paths_dropped", n(v.cleanup_failed.paths_dropped)),
                ])
            },
        ),
    ]))
}

pub(super) fn shrink_tuple(v: &ShrinkTuple) -> Value {
    obj([
        ("seed", u(v.seed)),
        ("size", u(v.size)),
        ("bytes", u(v.bytes)),
    ])
}
pub(super) fn shrink_budget(v: &ShrinkBudget) -> Result<Value> {
    Ok(obj([
        ("attempts", n(v.attempts)),
        ("time_us", dur(v.time)?),
        ("extra_seeds", n(v.extra_seeds)),
    ]))
}
pub(super) fn shrink(v: &ShrinkReport) -> Result<Value> {
    if !(1..=1000).contains(&v.budget.attempts)
        || v.attempts > v.budget.attempts
        || v.budget.extra_seeds > 64
        || !matches!(
            v.stop,
            "schedule_exhausted"
                | "budget"
                | "attempts"
                | "cancelled"
                | "infrastructure"
                | "admission_closed"
                | "cleanup_failed"
        )
    {
        return Err(Error("invalid shrink summary"));
    }
    let publication = match v.publication {
        SaveOutcome::Promoted => obj([
            ("kind", s("promoted")),
            ("path", rel(&v.publication_path, 168)?),
            ("binaries", s(v.publication_binaries.token())),
        ]),
        SaveOutcome::Staged(reason) => obj([
            ("kind", s("not_promoted")),
            ("reason", s(reason.token())),
            ("path", rel(&v.publication_path, 87)?),
            (
                "message",
                s(format!("child publication failed: {}", reason.token())),
            ),
        ]),
        SaveOutcome::NotSaved(reason) => {
            obj([("kind", s("not_saved")), ("reason", s(reason.token()))])
        }
    };
    let value = obj([
        ("attempts", n(v.attempts)),
        ("budget", shrink_budget(&v.budget)?),
        ("from", shrink_tuple(&v.from)),
        ("to", shrink_tuple(&v.to)),
        ("stop", s(v.stop)),
        ("elapsed_us", dur(v.elapsed)?),
        ("original", s(v.original.to_string())),
        (
            "saved",
            if v.publication == SaveOutcome::Promoted {
                let mut id = v.original.clone();
                id.shrunk = v.best_attempt.is_some();
                s(id.to_string())
            } else {
                Value::Null
            },
        ),
        ("best_attempt", opt(v.best_attempt, n)),
        ("summaries", s("shrink/")),
        ("publication", publication),
    ]);
    bounded(&value, 2048)?;
    Ok(value)
}
