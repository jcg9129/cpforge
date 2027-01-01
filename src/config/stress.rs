//! Problem-owned stress roles and budgets; no filesystem or process work.
use super::check::Validator;
use super::judging::{
    clean, entry_default, error, generator_role, insert_default, millis, required, role,
    role_defaults, sourced,
};
use super::*;
use crate::report::{AnswerPolicy, CheckMode, Score, Scoring};

#[derive(Clone, Debug, PartialEq)]
pub struct StressConfig {
    pub size: Option<(u64, u64)>,
    pub shrink: bool,
    pub shrink_seeds: u32,
    pub shrink_attempts: u32,
    pub shrink_time_ms: u64,
    pub generator: Box<RoleSpec>,
    pub brute: Option<Box<RoleSpec>>,
    pub iterations: Sourced<u64>,
    pub time_ms: Sourced<u64>,
    pub min_score: Option<Sourced<Score>>,
}

pub(super) fn defaults(root: &mut EffectiveNode) {
    let EffectiveValue::Table(root) = &mut root.value else {
        return;
    };
    let Some(n) = root.get_mut("stress") else {
        return;
    };
    insert_default(
        n,
        "iterations",
        RawValue::Integer(10_000),
        Some(TypedValue::Count(10_000)),
    );
    insert_default(
        n,
        "time_s",
        RawValue::Integer(60),
        Some(TypedValue::Milliseconds(60_000)),
    );
    for (key, value, typed) in [
        ("shrink", RawValue::Boolean(false), None),
        (
            "shrink_seeds",
            RawValue::Integer(8),
            Some(TypedValue::Count(8)),
        ),
        (
            "shrink_attempts",
            RawValue::Integer(64),
            Some(TypedValue::Count(64)),
        ),
        (
            "shrink_time_s",
            RawValue::Integer(30),
            Some(TypedValue::Milliseconds(30_000)),
        ),
    ] {
        insert_default(n, key, value, typed);
    }
    if let EffectiveValue::Table(t) = &mut n.value {
        for key in ["generator", "brute"] {
            if let Some(r) = t.get_mut(key) {
                role_defaults(r, false);
            }
        }
    }
    let scale = root
        .get("check")
        .and_then(|c| c.get("scoring"))
        .and_then(|s| s.get("scale"))
        .cloned();
    if let Some(scale) = scale {
        if let Some(n) = root.get_mut("stress") {
            if let Some(TypedValue::Count(value)) = scale.typed {
                if let EffectiveValue::Table(t) = &mut n.value {
                    t.entry("min_score".into()).or_insert_with(|| {
                        let mut n = scale.clone();
                        n.name = "min_score".into();
                        n.origin.key_path = "stress.min_score".into();
                        n.value = EffectiveValue::Scalar(RawValue::String(value.to_string()));
                        n.typed = None;
                        n.provenance = Provenance::Derived {
                            inputs: vec![scale.provenance.clone()],
                        };
                        n
                    });
                }
            }
        }
    }
}

pub(super) fn inherit_entries(root: &mut EffectiveNode) {
    let entries: BTreeMap<_, _> = root
        .get("languages")
        .and_then(EffectiveNode::table)
        .into_iter()
        .flat_map(|t| t.iter())
        .filter_map(|(l, n)| n.get("entry").map(|e| (l.clone(), e.clone())))
        .collect();
    let EffectiveValue::Table(t) = &mut root.value else {
        return;
    };
    let Some(EffectiveNode {
        value: EffectiveValue::Table(t),
        ..
    }) = t.get_mut("stress")
    else {
        return;
    };
    for key in ["generator", "brute"] {
        if let Some(n) = t.get_mut(key).filter(|n| n.get("program").is_none()) {
            entry_default(n, &entries);
        }
    }
}

fn stress_role(v: &mut Validator<'_>, n: &EffectiveNode) -> Option<Box<RoleSpec>> {
    let mut internal = n.clone();
    insert_default(
        &mut internal,
        "profile",
        RawValue::String("simple".into()),
        None,
    );
    let mut role = if n.name == "generator" {
        generator_role(v, &internal)
    } else {
        role(v, &internal, false)
    }?;
    match &mut role.input {
        RoleInput::Built(b) => b.run.stdout_policy = CapPolicy::Kill,
        RoleInput::Prebuilt(p) => p.run.stdout_policy = CapPolicy::Kill,
    }
    Some(Box::new(role))
}

pub(super) fn validate(
    v: &mut Validator<'_>,
    selection: &Selection,
    check: Option<&CheckConfig>,
) -> Option<Box<StressConfig>> {
    if super::output_only::is_files(v.merged) {
        return None;
    }
    let Some(n) = v.merged.at(&["stress"]) else {
        // A missing table is reported only for a selected problem's record:
        // without one there is no problem.toml that could declare it.
        if selection.operation == Operation::Stress && selection.problem {
            v.error(
                stages::origin("stress.generator", "<selection>"),
                "stress needs a generator: add [stress] generator = {...} to the selected problem.toml (see the stress guide)",
                None,
            );
        }
        return None;
    };
    let before = v.diagnostics.len();
    let count = |n: &EffectiveNode| match n.typed {
        Some(TypedValue::Count(n)) => Some(n),
        _ => None,
    };
    let size = n.get("size").and_then(|size| {
        required(v, size, "min");
        required(v, size, "max");
        let min = count(size.get("min")?)?;
        let max = count(size.get("max")?)?;
        if min > max {
            error(v, size, "stress.size requires min <= max", None);
        }
        Some((min, max))
    });
    required(v, n, "generator");
    let generator = n.get("generator").and_then(|r| stress_role(v, r));
    let brute = n.get("brute").and_then(|r| stress_role(v, r));
    if let Some(generator) = &generator {
        let run = match &generator.input {
            RoleInput::Built(role) => &role.run,
            RoleInput::Prebuilt(role) => &role.run,
        };
        let has_size = run
            .deferred
            .iter()
            .any(|d| d.placeholder == Placeholder::Size);
        if size.is_some() && !has_size {
            error(
                v,
                n,
                "stress.size requires {size} in generator run arguments",
                None,
            );
        }
    }
    if let Some(check) = check {
        if check.run_twice.as_ref().is_some_and(|r| r.checker_run1)
            && check.kind.value != CheckMode::Checker
        {
            error(v, n, "stress checker_run1 requires the main checker", None);
        }
        if n.get("brute").is_none()
            && !(check.kind.value == CheckMode::Checker && check.answer.value == AnswerPolicy::None)
        {
            required(v, n, "brute");
        }
        if check.kind.value == CheckMode::Interactive && check.answer.value != AnswerPolicy::None {
            error(
                v,
                n,
                "interactive stress needs answer = \"none\": a generator writes no answer",
                None,
            );
        }
        if let Some(score) = n.get("min_score").filter(|n| clean(n)) {
            let value = score.string().and_then(points);
            match check.report_config().scoring {
                Scoring::PassFail | Scoring::Groups => {
                    error(v, score, "stress.min_score needs points scoring", None)
                }
                Scoring::Points { scale, .. }
                    if value.is_none_or(|value| value.nanounits() == 0 || value > scale) =>
                {
                    error(
                        v,
                        score,
                        "stress.min_score must be positive and at most the scale",
                        None,
                    )
                }
                _ => {}
            }
        }
    }
    if let Some(kind) = v.merged.problem_kind.as_deref().filter(|k| clean(k)) {
        if kind
            .string()
            .is_some_and(|k| !matches!(k, "batch" | "interactive" | "run_twice"))
        {
            error(
                v,
                n,
                "stress: problem kind unsupported in this version",
                Some(kind),
            );
        }
    }
    if before != v.diagnostics.len() || !clean(n) {
        return None;
    }
    Some(Box::new(StressConfig {
        size,
        shrink: n.get("shrink")?.boolean()?,
        shrink_seeds: count(n.get("shrink_seeds")?)? as u32,
        shrink_attempts: count(n.get("shrink_attempts")?)? as u32,
        shrink_time_ms: millis(n.get("shrink_time_s")?).value,
        generator: generator?,
        brute,
        iterations: sourced(
            n.get("iterations")?,
            match n.get("iterations")?.typed {
                Some(TypedValue::Count(n)) => n,
                _ => return None,
            },
        ),
        time_ms: millis(n.get("time_s")?),
        min_score: n.get("min_score").map(|n| {
            sourced(
                n,
                points(n.string().expect("validated score")).expect("validated score"),
            )
        }),
    }))
}

// Configuration accepts the points grammar, then stores canonical nanounits.
fn points(text: &str) -> Option<Score> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let whole = whole.trim_start_matches('0');
    let whole = if whole.is_empty() {
        0
    } else {
        whole.parse::<i128>().ok()?
    };
    let fractional = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<i128>().ok()? * 10_i128.pow(9u32.checked_sub(fraction.len() as u32)?)
    };
    Score::new(whole.checked_mul(Score::UNIT)?.checked_add(fractional)?)
}
