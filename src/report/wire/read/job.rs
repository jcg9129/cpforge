//! Complete schema for persisted, finished job reports (report §§3–4).
//! Section readers remain authoritative for judged, session and file-I/O data.
use super::{member, read_i64, read_u32, read_u64, string};
use crate::report::{self as r, wire};
use serde_json::Value as Json;
use wire::value::{Error, Result};

// All object members are required, including nullable ones. Unknown members
// are ignored, and only the selected variant's members are required (§3.6).
enum Schema {
    Object(&'static [(&'static str, Schema)]),
    Variant(&'static [(&'static str, Schema)]),
    List(&'static Schema, usize),
    Nullable(&'static Schema),
    Enum(&'static [&'static str]),
    Read(fn(&Json) -> Result<()>),
}
use Schema::{Enum, List, Nullable, Object, Read, Variant};

impl Schema {
    fn validate(&self, v: &Json) -> Result<()> {
        match self {
            Object(fields) => {
                if !v.is_object() {
                    return Err(Error("expected report object"));
                }
                for (key, schema) in *fields {
                    schema.validate(member(v, key)?)?;
                }
                Ok(())
            }
            Variant(variants) => {
                let tag = string(member(v, "kind")?)?;
                variants
                    .iter()
                    .find(|(name, _)| *name == tag)
                    .ok_or(Error("unknown report variant"))?
                    .1
                    .validate(v)
            }
            List(schema, cap) => {
                let values = v.as_array().ok_or(Error("expected report array"))?;
                if values.len() > *cap {
                    return Err(Error("report array exceeds bound"));
                }
                values.iter().try_for_each(|v| schema.validate(v))
            }
            Nullable(schema) => {
                if v.is_null() {
                    Ok(())
                } else {
                    schema.validate(v)
                }
            }
            Enum(values) => {
                if values.contains(&string(v)?) {
                    Ok(())
                } else {
                    Err(Error("unknown report enum value"))
                }
            }
            Read(read) => read(v),
        }
    }
}

fn token<T>(v: &Json) -> Result<()>
where
    T: std::str::FromStr,
{
    string(v)?
        .parse::<T>()
        .map(|_| ())
        .map_err(|_| Error("unknown report token"))
}
fn summary<const CAP: usize>(v: &Json) -> Result<()> {
    wire::judging::read_text(v, CAP, false).map(|_| ())
}
fn relative<const CAP: usize>(v: &Json) -> Result<()> {
    let path = string(v)?;
    if path
        .split('/')
        .any(|p| p.is_empty() || p == "." || p == ".." || p.contains('\\'))
    {
        return Err(Error("invalid report relative path"));
    }
    wire::value::rel(std::path::Path::new(path), CAP).map(|_| ())
}
fn time(v: &Json) -> Result<()> {
    let value = string(v)?;
    let bytes = value.as_bytes();
    if bytes.len() != 24
        || bytes.iter().enumerate().any(|(i, b)| match i {
            4 | 7 => *b != b'-',
            10 => *b != b'T',
            13 | 16 => *b != b':',
            19 => *b != b'.',
            23 => *b != b'Z',
            _ => !b.is_ascii_digit(),
        })
    {
        return Err(Error("invalid report timestamp"));
    }
    let number = |a: usize, b: usize| value[a..b].parse::<u32>().unwrap_or(0);
    let year = number(0, 4);
    let month = number(5, 7);
    let day = number(8, 10);
    let days = match month {
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u32::from(year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)),
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    };
    if day == 0 || day > days || number(11, 13) > 23 || number(14, 16) > 59 || number(17, 19) > 59 {
        return Err(Error("invalid report timestamp"));
    }
    Ok(())
}

const EMPTY: Schema = Object(&[]);
const NULL: Schema = Read(|v| v.is_null().then_some(()).ok_or(Error("expected null")));
const BOOL: Schema = Read(|v| v.as_bool().map(|_| ()).ok_or(Error("expected bool")));
const U32: Schema = Read(|v| read_u32(v).map(|_| ()));
const U64: Schema = Read(|v| read_u64(v).map(|_| ()));
const I64: Schema = Read(|v| read_i64(v).map(|_| ()));
const I32: Schema = Read(|v| super::os_error(v).map(|_| ()));
const CODE: Schema =
    Read(|v| wire::value::code(v.as_i64().ok_or(Error("expected exit code"))?).map(|_| ()));
const TOKEN: Schema = Read(|v| wire::value::token(string(v)?).map(|_| ()));
const IDENT: Schema = Read(|v| wire::value::ident(string(v)?).map(|_| ()));
const HASH: Schema = Read(|v| wire::roles::read_hash(v).map(|_| ()));
const TEXT: Schema = Read(|v| {
    let text = string(v)?;
    if wire::value::encode(&wire::value::s(text)).len() > 260 {
        return Err(Error("report text exceeds bound"));
    }
    Ok(())
});
const JOB_ID: Schema = Read(|v| {
    crate::storage::job::JobId::parse(string(v)?)
        .map(|_| ())
        .map_err(|_| Error("invalid report job id"))
});
const RUN_ID: Schema = Read(|v| wire::schema::run_id(string(v)?).map(|_| ()));
const WARNING_RUN_ID: Schema = Read(|v| wire::schema::warning_run_id(string(v)?).map(|_| ()));
const INVARIANT: Schema = Read(token::<r::Invariant>);
const SKIP: Schema = Read(token::<r::SkipReason>);
const STAGE: Schema = Read(|v| super::read_stage(v).map(|_| ()));
const ROLE: Schema = Read(|v| super::read_execution_role(v).map(|_| ()));
const CLASS_TOKEN: Schema = Enum(&[
    "exited_zero",
    "nonzero_exit",
    "signal",
    "wall_deadline",
    "output_budget",
    "memory_limit",
    "cpu_time_limit",
    "cancelled",
    "infrastructure",
]);
const PHASE: Schema = Enum(&["primary", "fact", "hooks", "settlement", "closure"]);
const STREAM: Schema = Enum(&["stdout", "stderr"]);
const TIMING: Schema = Object(&[
    ("started_at", Read(time)),
    ("finished_at", Read(time)),
    ("duration_us", U64),
]);
const CAPTURE_CHECK: Schema = Variant(&[
    ("checked", EMPTY),
    (
        "unchecked",
        Object(&[("reasons", List(&Enum(&["shell_stage"]), 4))]),
    ),
]);
const CAPTURE: Schema = Object(&[
    ("check", CAPTURE_CHECK),
    ("sources", List(&Read(summary::<128>), 16)),
    ("sources_dropped", U32),
    ("support_files", List(&Read(summary::<128>), 16)),
    ("support_files_dropped", U32),
    (
        "counts",
        Object(&[("sources", U32), ("support_files", U32)]),
    ),
    ("bytes", U64),
    ("lists_sha256", HASH),
    ("manifest", Read(relative::<26>)),
]);
const FLOAT: Schema = Read(|v| {
    let bits = string(member(v, "bits")?)?;
    if bits.len() != 16
        || !bits
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error("invalid float bits"));
    }
    let bits = u64::from_str_radix(bits, 16).map_err(|_| Error("invalid float bits"))?;
    let expected = wire::schema::float(f64::from_bits(bits));
    let expected = super::read_json(&wire::value::encode(&expected))?;
    wire::value::required(v, &expected)
});
const COMPARATOR: Schema = Variant(&[
    ("tokens", EMPTY),
    ("exact", EMPTY),
    ("lines", EMPTY),
    (
        "float",
        Object(&[
            ("abs", Nullable(&FLOAT)),
            ("rel", Nullable(&FLOAT)),
            ("rel_base", Nullable(&Enum(&["answer", "max", "max1"]))),
            ("combine", Nullable(&Enum(&["either", "both"]))),
            ("ulps", Nullable(&I64)),
            ("int_exact", BOOL),
        ]),
    ),
]);
const OUTER: Schema = Variant(&[
    ("none", EMPTY),
    ("unknown", EMPTY),
    ("known", Object(&[("bytes", U64)])),
]);
const LOCAL_LIMIT: Schema = Read(|v| {
    Object(&[
        (
            "kind",
            Enum(&[
                "address_space",
                "job_commit",
                "cgroup_memory",
                "sampled_memory",
                "cgroup_pids",
                "cpu_time",
            ]),
        ),
        ("configured", U64),
        ("installed", Nullable(&U64)),
        ("effective_soft", Nullable(&U64)),
        ("effective_hard", Nullable(&U64)),
        ("mechanism", TOKEN),
        ("swap", Nullable(&Enum(&["zero", "not_limited"]))),
        ("outer", OUTER),
    ])
    .validate(v)?;
    if !v["swap"].is_null() && v["kind"] != "cgroup_memory" {
        return Err(Error("swap is only valid for cgroup memory"));
    }
    let kind = string(member(v, "kind")?)?;
    let configured = read_u64(member(v, "configured")?)?;
    if kind == "cpu_time" {
        let soft = v["effective_soft"].as_str();
        let hard = v["effective_hard"].as_str();
        let installed = !v["installed"].is_null();
        if !(1..=86_400).contains(&configured)
            || v["mechanism"] != "rlimit_cpu"
            || v["outer"]["kind"] != "none"
            || (installed && read_u64(&v["installed"])? != configured)
            || soft != installed.then(|| configured.to_string()).as_deref()
            || hard != installed.then(|| (configured + 1).to_string()).as_deref()
        {
            return Err(Error("invalid installed CPU limit"));
        }
    } else {
        if !v["effective_soft"].is_null() || !v["effective_hard"].is_null() {
            return Err(Error("CPU effective values on another limit"));
        }
        if kind == "cgroup_pids"
            && (!(1..=4_194_304).contains(&configured)
                || v["mechanism"] != "cgroup_pids_max"
                || v["outer"]["kind"] != "unknown"
                || (!v["installed"].is_null() && read_u64(&v["installed"])? != configured))
        {
            return Err(Error("invalid installed pids limit"));
        }
    }
    Ok(())
});
const INSTALLED_LIMIT: Schema = Read(|v| {
    LOCAL_LIMIT.validate(v)?;
    Object(&[
        ("normalised", U64),
        ("inherited_soft", Nullable(&U64)),
        ("inherited_hard", Nullable(&U64)),
    ])
    .validate(v)?;
    if matches!(v["kind"].as_str(), Some("cpu_time" | "cgroup_pids"))
        && v["normalised"] != v["configured"]
    {
        return Err(Error("CPU/pids limits are not rounded"));
    }
    Ok(())
});
const DEBUG: Schema = Read(|v| {
    let debug: crate::report::debug::DebugReport =
        serde_json::from_value(v.clone()).map_err(|_| Error("invalid debug evidence"))?;
    wire::value::required(
        v,
        &serde_json::to_value(&debug).map_err(|_| Error("invalid debug evidence"))?,
    )?;
    if debug.unapplied_inherited_limits.len() > 6
        || debug.findings.len() > 16
        || debug.unapplied_inherited_limits.iter().any(|s| {
            !matches!(
                s.as_str(),
                "address_space"
                    | "cgroup_memory"
                    | "sampled_memory"
                    | "job_commit"
                    | "cpu_time"
                    | "deadline_s"
            )
        })
        || debug.findings.iter().any(|f| {
            f.execution.is_some() == f.iteration.is_some()
                || f.iteration
                    .as_ref()
                    .is_some_and(|s| super::read_u64(&Json::String(s.clone())).is_err())
                || f.message.len() > 512
                || f.location.as_ref().is_some_and(|s| s.len() > 512)
        })
    {
        return Err(Error("debug evidence exceeds bounds"));
    }
    Ok(())
});
const TARGET: Schema = Object(&[
    ("kind", Enum(&["program", "files"])),
    ("pattern", Nullable(&Read(summary::<1024>))),
    ("name", Nullable(&IDENT)),
    ("language", Nullable(&IDENT)),
    ("profile", Nullable(&IDENT)),
    ("build_free", BOOL),
    ("compare", Nullable(&COMPARATOR)),
    (
        "check",
        Nullable(&Read(|v| super::read_check_config(v).map(|_| ()))),
    ),
    (
        "io",
        Nullable(&Read(|v| super::read_file_io(v).map(|_| ()))),
    ),
    (
        "run_deadline",
        Nullable(&Object(&[
            ("us", U64),
            (
                "source",
                Enum(&["configured", "derived", "default", "cli", "judge"]),
            ),
        ])),
    ),
    (
        "published_limits",
        Nullable(&Object(&[
            ("time_ms", Nullable(&U32)),
            ("memory_bytes", Nullable(&U64)),
        ])),
    ),
    ("local_limits", List(&LOCAL_LIMIT, 6)),
]);
const PERSIST_ERROR: Schema = Variant(&[
    ("timeout", EMPTY),
    ("queue_full", EMPTY),
    ("cancelled", EMPTY),
    ("worker_unavailable", EMPTY),
    (
        "io",
        Object(&[("os_error", Nullable(&I32)), ("message", TEXT)]),
    ),
]);
const REFERENCE: Schema = Read(|v| {
    Object(&[
        ("digest", Nullable(&HASH)),
        ("path", Nullable(&Read(relative::<64>))),
        ("error", Nullable(&PERSIST_ERROR)),
    ])
    .validate(v)?;
    if v["path"].is_null() == v["error"].is_null() {
        return Err(Error("reference needs exactly one path or error"));
    }
    Ok(())
});
const CAUSE: Schema = Variant(&[
    (
        "not_started",
        Object(&[("reason", Read(token::<r::NotStartedReason>))]),
    ),
    ("status_unknown", EMPTY),
    ("cleanup_incomplete", Object(&[("survivors", U32)])),
    (
        "supervisor_error",
        Object(&[("error", Read(token::<r::SupervisorErrorKind>))]),
    ),
    (
        "capture_loss",
        Object(&[("stream", STREAM), ("loss", Read(token::<r::LossKind>))]),
    ),
]);
const CLASS: Schema = Variant(&[
    ("exited_zero", EMPTY),
    ("wall_deadline", EMPTY),
    ("memory_limit", EMPTY),
    ("cpu_time_limit", EMPTY),
    ("cancelled", EMPTY),
    ("nonzero_exit", Object(&[("code", CODE)])),
    (
        "signal",
        Object(&[
            ("signal", I32),
            ("name", Nullable(&TOKEN)),
            ("core_dumped", BOOL),
        ]),
    ),
    (
        "output_budget",
        Read(|v| super::read_budget_streams(v).map(|_| ())),
    ),
    (
        "infrastructure",
        Object(&[("causes", List(&CAUSE, 8)), ("causes_dropped", U32)]),
    ),
]);
const LOSS: Schema = Variant(&[
    ("budget_discard", EMPTY),
    ("write_error", Object(&[("os_error", I32)])),
    ("write_stalled", EMPTY),
    ("no_eof_before_drain_deadline", EMPTY),
    ("pipe_read", Object(&[("os_error", I32)])),
    ("forward_incomplete", EMPTY),
]);
const STREAM_CAPTURE: Schema = Object(&[
    ("observed", U64),
    ("stored", U64),
    ("forwarded", U64),
    ("eof", BOOL),
    ("complete", BOOL),
    ("exceeded_at", Nullable(&U64)),
    ("losses", List(&LOSS, 6)),
    ("file", Nullable(&Read(relative::<64>))),
]);
const STATUS: Schema = Variant(&[
    (
        "exited",
        Object(&[("code", CODE), ("ntstatus", Nullable(&TOKEN))]),
    ),
    (
        "signalled",
        Object(&[("signal", I32), ("core_dumped", BOOL)]),
    ),
    ("unknown", EMPTY),
]);
const TRIGGER: Schema = Variant(&[
    ("memory_sample_limit", Object(&[("bytes", U64)])),
    ("wall_deadline", EMPTY),
    ("cancelled", EMPTY),
    ("output_budget", Object(&[("stream", STREAM)])),
]);
const VIOLATION: Schema = Variant(&[
    ("wall_deadline", EMPTY),
    (
        "output_budget",
        Object(&[("stream", STREAM), ("offset", U64)]),
    ),
]);
const CLEANUP: Schema = Variant(&[
    ("confirmed", EMPTY),
    ("incomplete", Object(&[("survivors", U32)])),
    (
        "unverified",
        Object(&[(
            "reason",
            Enum(&[
                "namespace_unknown",
                "proc_filtered",
                "malformed",
                "io",
                "scan_incomplete",
                "truncated",
                "info_failed",
                "unsupported",
                "query_failed",
                "root_not_observed",
                "observer_failed",
            ]),
        )]),
    ),
]);
const MEASUREMENT: Schema = Read(|v| {
    Object(&[
        (
            "kind",
            Enum(&[
                "peak_memory",
                "peak_rss",
                "peak_working_set",
                "peak_job_commit",
                "cpu_time",
                "process_lifetime",
            ]),
        ),
        ("value", Nullable(&U64)),
        ("unit", Enum(&["bytes", "microseconds"])),
        (
            "scope",
            Enum(&["root", "root_and_waited_descendants", "job", "cgroup"]),
        ),
        (
            "aggregation",
            Enum(&["max_of_processes", "sum", "job_peak", "cgroup_peak"]),
        ),
        ("completeness", Enum(&["final", "partial"])),
        (
            "method",
            Read(|v| {
                if v.as_str() == Some("rusage_lifetime_max_phys_footprint") {
                    Ok(())
                } else {
                    TOKEN.validate(v)
                }
            }),
        ),
        (
            "reason",
            Nullable(&Enum(&[
                "unsupported_platform",
                "not_validated",
                "cleanup_not_confirmed",
                "accounting_failed",
                "not_delegated",
                "interface_unavailable",
                "sampled",
            ])),
        ),
    ])
    .validate(v)?;
    Nullable(&Object(&[
        ("interval_us", U64),
        ("samples", U64),
        ("incomplete_samples", U64),
    ]))
    .validate(member(v, "sampling")?)?;
    if v["sampling"].is_null()
        && matches!(
            v["method"].as_str(),
            Some("rusage_lifetime_max_phys_footprint" | "sampled_phys_footprint")
        )
    {
        return Err(Error("footprint measurement needs sampling counters"));
    }
    if !v["sampling"].is_null()
        && (v["kind"] != "peak_memory"
            || v["scope"] != "root"
            || v["aggregation"] != "max_of_processes"
            || v["unit"] != "bytes"
            || !matches!(
                v["method"].as_str(),
                Some("rusage_lifetime_max_phys_footprint" | "sampled_phys_footprint")
            )
            || read_u64(&v["sampling"]["interval_us"])? != 10_000
            || read_u64(&v["sampling"]["incomplete_samples"])?
                > read_u64(&v["sampling"]["samples"])?)
    {
        return Err(Error("invalid measurement sampling"));
    }
    if (v["value"].is_null() || v["completeness"] == "partial") && v["reason"].is_null() {
        return Err(Error("measurement needs reason"));
    }
    Ok(())
});
const NOTE: Schema = Read(|v| {
    if v.is_string() {
        if matches!(v.as_str(), Some("pids_limit_hit" | "oom_kill_observed")) {
            return Err(Error("evidence note needs structured counters"));
        }
        return TOKEN.validate(v);
    }
    if v["kind"] == "pids_limit_hit" {
        Object(&[
            ("kind", Enum(&["pids_limit_hit"])),
            ("count", U64),
            ("scope", Enum(&["local", "hierarchical"])),
            ("provisional", BOOL),
        ])
        .validate(v)?;
        if read_u64(&v["count"])? == 0 {
            return Err(Error("pids note needs positive count"));
        }
        return Ok(());
    }
    Object(&[
        ("kind", Enum(&["oom_kill_observed"])),
        ("count", U64),
        ("oom", U64),
    ])
    .validate(v)?;
    if read_u64(&v["count"])? == 0 {
        return Err(Error("OOM note needs a positive kill count"));
    }
    Ok(())
});
const SUMMARY: Schema = Read(|v| {
    Object(&[
        ("class", CLASS),
        (
            "cpu_limit",
            Read(|v| wire::run::read_cpu_evidence(v).map(|_| ())),
        ),
        (
            "execution",
            Variant(&[
                ("not_started", EMPTY),
                ("transferred", EMPTY),
                (
                    "started",
                    Object(&[
                        ("status", STATUS),
                        ("stop_trigger", Nullable(&TRIGGER)),
                        ("enforced_at_us", Nullable(&U64)),
                        ("violations", List(&VIOLATION, 3)),
                        ("cleanup", CLEANUP),
                        ("kill_attempts", U32),
                    ]),
                ),
            ]),
        ),
        (
            "timing",
            Object(&[
                ("setup_us", U64),
                ("wall_us", Nullable(&U64)),
                (
                    "observer",
                    Nullable(&Enum(&["pidfd", "kqueue", "polling", "process_handle"])),
                ),
            ]),
        ),
        ("deadline_us", U64),
        ("stdout", STREAM_CAPTURE),
        ("stderr", STREAM_CAPTURE),
        ("measurements", List(&MEASUREMENT, 6)),
        ("limits", List(&INSTALLED_LIMIT, 4)),
        (
            "supervisor_errors",
            List(&Read(token::<r::SupervisorErrorKind>), 8),
        ),
        ("notes", List(&NOTE, 16)),
        ("notes_dropped", U32),
        ("cwd_overflow_bytes", Nullable(&U64)),
    ])
    .validate(v)?;
    for name in ["measurements", "limits"] {
        let mut kinds = Vec::new();
        for value in v[name].as_array().ok_or(Error("expected array"))? {
            let kind = string(member(value, "kind")?)?;
            if kinds.contains(&kind) {
                return Err(Error("duplicate measurement or limit kind"));
            }
            kinds.push(kind);
        }
    }
    let evidence = v["notes"]
        .as_array()
        .ok_or(Error("expected notes"))?
        .iter()
        .filter(|note| {
            note["kind"] == "oom_kill_observed"
                || matches!(
                    note.as_str(),
                    Some("memory_events_unavailable" | "memory_events_unreadable")
                )
        })
        .count();
    let pids = v["notes"]
        .as_array()
        .ok_or(Error("expected notes"))?
        .iter()
        .filter(|note| note["kind"] == "pids_limit_hit")
        .count();
    if pids > 1 {
        return Err(Error("duplicate pids evidence notes"));
    }
    let cpu = wire::run::read_cpu_evidence(&v["cpu_limit"])?;
    if let Some(cpu) = cpu {
        if v["execution"]["status"]["kind"] != "signalled"
            || v["execution"]["status"]["signal"].as_i64() != Some(i64::from(cpu.signal))
            || !v["execution"]["stop_trigger"].is_null()
        {
            return Err(Error("inconsistent CPU evidence"));
        }
        let installed = v["limits"]
            .as_array()
            .ok_or(Error("expected limits"))?
            .iter()
            .find(|limit| limit["kind"] == "cpu_time" && !limit["installed"].is_null())
            .ok_or(Error("CPU evidence without installed limit"))?;
        let threshold = crate::supervisor::cpu_limit_threshold(
            read_u64(&installed["effective_soft"])?,
            cpu.signal,
        )
        .ok_or(Error("invalid CPU threshold"))?;
        if cpu.cpu_us < threshold {
            return Err(Error("CPU evidence below threshold"));
        }
    }
    if evidence > 1 {
        return Err(Error("duplicate memory evidence notes"));
    }
    Ok(())
});
const NOT_STARTED: Schema = Read(|v| {
    token::<r::NotStartedReason>(member(v, "kind")?)?;
    match string(member(v, "kind")?)? {
        "create_failed" => Object(&[("api", TOKEN), ("os_error", I32)]).validate(v),
        "limit" | "setup" => Object(&[("os_error", I32)]).validate(v),
        _ => Ok(()),
    }
});
const EXECUTION: Schema = Object(&[
    ("index", U32),
    ("stage", STAGE),
    ("role", ROLE),
    (
        "coverage",
        Variant(&[
            ("started", EMPTY),
            ("transferred", EMPTY),
            ("admitted", EMPTY),
            ("not_started", Object(&[("reason", NOT_STARTED)])),
            ("skipped", Object(&[("reason", SKIP)])),
        ]),
    ),
    ("run", Nullable(&RUN_ID)),
    ("program", Nullable(&Read(summary::<256>))),
    ("spec", Nullable(&REFERENCE)),
    ("record", Nullable(&REFERENCE)),
    ("summary", Nullable(&SUMMARY)),
    ("class", Nullable(&CLASS)),
    ("invariant", Nullable(&INVARIANT)),
]);
const ITEM: Schema = Object(&[
    ("offset", U64),
    ("line", U64),
    ("col", U64),
    (
        "excerpt",
        Read(|v| {
            let excerpt = string(v)?;
            (excerpt.is_ascii() && excerpt.len() <= 256)
                .then_some(())
                .ok_or(Error("invalid diagnostic excerpt"))
        }),
    ),
    ("truncated", BOOL),
]);
const FLOAT_BOUND: Schema = Read(|v| {
    let pair = v
        .as_array()
        .filter(|v| v.len() == 2)
        .ok_or(Error("expected float bound"))?;
    FLOAT.validate(&pair[0])?;
    BOOL.validate(&pair[1])
});
const DIAG: Schema = Variant(&[
    (
        "token_mismatch",
        Object(&[("index", U64), ("o", ITEM), ("a", ITEM)]),
    ),
    (
        "line_mismatch",
        Object(&[("line", U64), ("o", ITEM), ("a", ITEM)]),
    ),
    (
        "byte_mismatch",
        Object(&[
            ("offset", U64),
            ("o", Nullable(&BYTE)),
            ("a", Nullable(&BYTE)),
        ]),
    ),
    (
        "count_mismatch",
        Object(&[
            ("unit", Enum(&["tokens", "lines"])),
            ("o", U64),
            ("a", U64),
            ("first_extra", ITEM),
        ]),
    ),
    (
        "class_mismatch",
        Object(&[
            ("index", U64),
            ("o", ITEM),
            ("a", ITEM),
            (
                "expected",
                Enum(&["int", "dec", "special", "other", "numeric"]),
            ),
        ]),
    ),
    (
        "integer_mismatch",
        Object(&[("index", U64), ("o", ITEM), ("a", ITEM)]),
    ),
    (
        "tolerance",
        Object(&[
            ("index", U64),
            ("o", ITEM),
            ("a", ITEM),
            ("o_val", FLOAT),
            ("a_val", FLOAT),
            ("scale", FLOAT),
            ("diff_scaled", FLOAT),
            ("b_abs_scaled", Nullable(&FLOAT_BOUND)),
            ("b_rel_scaled", Nullable(&FLOAT_BOUND)),
            ("diff", Nullable(&FLOAT)),
        ]),
    ),
    (
        "ulp_excess",
        Object(&[
            ("index", U64),
            ("o", ITEM),
            ("a", ITEM),
            ("dist", U128),
            ("ulps", U64),
        ]),
    ),
    ("out_of_range", Object(&[("index", U64), ("o", ITEM)])),
    ("invalid_answer", Object(&[("index", U64), ("a", ITEM)])),
    ("incomplete_output", EMPTY),
]);
const BYTE: Schema = Read(|v| {
    v.as_u64()
        .filter(|v| *v <= 255)
        .map(|_| ())
        .ok_or(Error("invalid diagnostic byte"))
});
const U128: Schema = Read(|v| {
    let value = string(v)?;
    super::unsigned(value)?;
    value
        .parse::<u128>()
        .map(|_| ())
        .map_err(|_| Error("invalid diagnostic integer"))
});
const CHECK: Schema = Read(|v| match string(member(v, "kind")?)? {
    "passed" => Ok(()),
    "failed" if v.get("reason").and_then(Json::as_str) == Some("missing_output") => {
        Object(&[("fail", Enum(&["wrong_answer"])), ("diag", NULL)]).validate(v)
    }
    "failed" => Object(&[
        ("fail", Enum(&["wrong_answer"])),
        ("reason", Read(token::<r::ComparisonReason>)),
        ("diag", DIAG),
    ])
    .validate(v),
    "checker_failed" => Object(&[
        ("class", Enum(&["test_data_error"])),
        ("reason", Enum(&["invalid_answer"])),
        ("diag", DIAG),
    ])
    .validate(v),
    "check_error" => Object(&[("os_error", Nullable(&I32))]).validate(v),
    "not_admitted" => Object(&[("reason", Read(token::<r::CheckNotAdmitted>))]).validate(v),
    "unchecked" => match string(member(v, "reason")?)? {
        "no_answer" => Ok(()),
        _ => super::read_judged_check(v).map(|_| ()),
    },
    "internal_error" => Object(&[("invariant", INVARIANT)]).validate(v),
    "output_rejected" => super::read_output_rejected(v).map(|_| ()),
    _ => super::read_judged_check(v).map(|_| ()),
});
const TEST_VERDICT: Schema = Variant(&[
    ("memory_limit", EMPTY),
    ("cpu_time_limit", EMPTY),
    ("passed", EMPTY),
    ("wrong_answer", EMPTY),
    (
        "output_rejected",
        Object(&[("reason", Enum(&["output_too_large"]))]),
    ),
    ("unchecked", EMPTY),
    ("checker_failed", EMPTY),
    ("wall_deadline", EMPTY),
    ("output_budget", EMPTY),
    ("signal", EMPTY),
    ("nonzero_exit", EMPTY),
    ("cancelled", EMPTY),
    ("infrastructure", EMPTY),
    ("presentation_error", EMPTY),
    ("scored", EMPTY),
    ("session_limit", EMPTY),
    ("idle", EMPTY),
    ("not_run", Object(&[("reason", SKIP)])),
    ("internal_error", Object(&[("invariant", INVARIANT)])),
]);
const TEST: Schema = Object(&[
    ("solution", Nullable(&U32)),
    (
        "passes",
        Nullable(&Object(&[
            ("run1", U32),
            ("bridge", Nullable(&U32)),
            ("run2", U32),
        ])),
    ),
    ("id", IDENT),
    ("origin", Enum(&["sample", "custom", "stress", "imported"])),
    ("answer", Enum(&["absent", "empty", "present"])),
    ("input_sha256", HASH),
    ("answer_sha256", Nullable(&HASH)),
    ("executions", Object(&[("first", U32), ("count", U32)])),
    ("class", Nullable(&CLASS)),
    ("check", Nullable(&CHECK)),
    ("diagnostic", BOOL),
    ("verdict", Nullable(&TEST_VERDICT)),
    (
        "score",
        Nullable(&Read(|v| {
            serde_json::from_value::<r::Score>(v.clone())
                .map(|_| ())
                .map_err(|_| Error("invalid score"))
        })),
    ),
    (
        "validation",
        Nullable(&Read(|v| super::read_validation(v).map(|_| ()))),
    ),
    (
        "judges",
        List(&Read(|v| super::read_judge(v).map(|_| ())), 2),
    ),
    (
        "session",
        Nullable(&Read(|v| {
            // Finished reports require the amended member on every status.
            // The section reader also supports older diagnostic excerpts.
            member(member(v, "transcript")?, "format")?;
            super::read_session(v).map(|_| ())
        })),
    ),
    (
        "rerun",
        Nullable(&Read(|v| super::read_rerun(v).map(|_| ()))),
    ),
    (
        "check_override",
        Nullable(&Read(super::super::judging::read_override)),
    ),
    (
        "output_file",
        Nullable(&Read(|v| super::read_output_file(v).map(|_| ()))),
    ),
]);
const AGGREGATE: Schema = Object(&[
    ("test", Nullable(&IDENT)),
    ("iterations", U32),
    ("succeeded", U32),
    (
        "wall_us",
        Nullable(&Object(&[("min", U64), ("median", U64), ("max", U64)])),
    ),
]);
fn counts(v: &Json) -> Result<()> {
    fn walk(v: &Json, template: &Json) -> Result<()> {
        if let Some(fields) = template.as_object() {
            for (key, template) in fields {
                walk(member(v, key)?, template)?;
            }
            Ok(())
        } else {
            U32.validate(v)
        }
    }
    // Reuse the encoder's complete Counts inventory, including zero counters.
    let template = wire::schema::counts(r::Counts::default());
    walk(v, &super::read_json(&wire::value::encode(&template))?)
}
const RESULT: Schema = Object(&[
    ("verdict", Read(token::<r::JobVerdict>)),
    ("primary_verdict", Read(token::<r::JobVerdict>)),
    ("partial", BOOL),
    (
        "cancellation",
        Nullable(&Object(&[
            ("requested_at_us", U64),
            ("source", Enum(&["console", "terminate", "api"])),
            ("phase", PHASE),
        ])),
    ),
    (
        "pre_delivery_exit",
        Object(&[
            ("code", CODE),
            ("reraise", Nullable(&Enum(&["sigint", "sigterm"]))),
        ]),
    ),
    ("counts", Read(counts)),
    (
        "internal",
        Nullable(&Object(&[
            ("invariant", INVARIANT),
            ("message", TEXT),
            (
                "locus",
                Variant(&[
                    ("job", EMPTY),
                    ("build", EMPTY),
                    ("execution", Object(&[("index", U32)])),
                    ("test", Object(&[("test", IDENT)])),
                    ("phase", Object(&[("phase", TOKEN)])),
                ]),
            ),
        ])),
    ),
    (
        "score",
        Nullable(&Read(|v| super::read_aggregate_score(v).map(|_| ()))),
    ),
]);
const FACT_OUTCOME: Schema = Variant(&[
    ("published", EMPTY),
    ("superseded", EMPTY),
    (
        "not_published",
        Object(&[
            (
                "reason",
                Enum(&[
                    "sequence_unavailable",
                    "epoch_changed",
                    "fact_too_new",
                    "fact_unreadable",
                    "lock_busy",
                    "io",
                ]),
            ),
            ("message", Nullable(&TEXT)),
        ]),
    ),
    (
        "not_attempted",
        Object(&[("reason", Enum(&["cancelled", "not_completed"]))]),
    ),
]);
const FACT: Schema = Object(&[
    ("outcome", FACT_OUTCOME),
    (
        "warnings",
        List(&Enum(&["durability_uncertain", "cleanup_pending"]), 2),
    ),
]);
const HOOK_OUTCOME: Schema = Variant(&[
    ("succeeded", EMPTY),
    ("failed", Object(&[("class", CLASS_TOKEN)])),
    ("cancelled", EMPTY),
    ("skipped", Object(&[("reason", SKIP)])),
    (
        "not_planned",
        Object(&[(
            "reason",
            Enum(&["untrusted", "disabled", "config_override", "depth"]),
        )]),
    ),
    ("internal_error", Object(&[("invariant", INVARIANT)])),
]);
const HOOK: Schema = Object(&[
    ("name", IDENT),
    ("trigger", Enum(&["on_switch", "after_test"])),
    ("execution", Nullable(&U32)),
    ("outcome", HOOK_OUTCOME),
]);
const CLIPBOARD: Schema = Variant(&[
    ("not_requested", EMPTY),
    ("copied", EMPTY),
    (
        "skipped",
        Object(&[(
            "reason",
            Enum(&[
                "no_primary",
                "not_published",
                "too_large",
                "cancelled",
                "not_text",
            ]),
        )]),
    ),
    ("unavailable", Object(&[("reason", TOKEN)])),
    (
        "failed",
        Object(&[("reason", TOKEN), ("message", Nullable(&TEXT))]),
    ),
]);
const WARNING: Schema = Read(|v| {
    TEXT.validate(member(v, "message")?)?;
    Variant(&[
        (
            "prune",
            Object(&[
                ("job", Nullable(&JOB_ID)),
                (
                    "detail",
                    Enum(&[
                        "rename_failed",
                        "newer_schema",
                        "lease_unreadable",
                        "unmeasurable",
                        "measurement_incomplete",
                        "reclaim_leftover",
                        "reclaim_name_taken",
                        "test_dir_kept",
                        "test_dir_lost",
                    ]),
                ),
            ]),
        ),
        (
            "recovery",
            Object(&[("paths", U32), ("first", Nullable(&Read(summary::<128>)))]),
        ),
        (
            "persist",
            Object(&[
                ("artefact", Enum(&["spec", "record", "cleanup_log"])),
                ("run", WARNING_RUN_ID),
                ("error", PERSIST_ERROR),
            ]),
        ),
        (
            "durability",
            Object(&[
                ("artefact", TOKEN),
                ("detail", Enum(&["uncertain", "cleanup_pending"])),
            ]),
        ),
        (
            "retention",
            Object(&[
                ("detail", Enum(&["cwd_overflow", "workspace_over_target"])),
                ("run", Nullable(&WARNING_RUN_ID)),
                ("bytes", U64),
            ]),
        ),
        ("cleanup_unverified", Object(&[("runs", U32)])),
        ("shrink_original_not_saved", Object(&[])),
        ("fact", Object(&[("outcome", FACT_OUTCOME)])),
        (
            "hook",
            Object(&[("name", IDENT), ("outcome", HOOK_OUTCOME)]),
        ),
        ("hooks_disabled", Object(&[("reason", TOKEN)])),
        ("late_cancellation", Object(&[("phase", PHASE)])),
        ("progress_dropped", Object(&[("lines", U32)])),
        (
            "judge_scratch",
            Read(|v| super::read_judge_warning(v).map(|_| ())),
        ),
        (
            "testlib_header",
            Read(|v| super::read_judge_warning(v).map(|_| ())),
        ),
        ("tool_unpinned", EMPTY),
        ("submit_link", EMPTY),
        ("clipboard", Object(&[("outcome", CLIPBOARD)])),
        (
            "submit_test_dir",
            Object(&[("detail", Enum(&["leftover"]))]),
        ),
        (
            "io_scratch",
            Read(|v| super::read_io_scratch(v).map(|_| ())),
        ),
    ])
    .validate(v)
});
const SUBMISSION: Schema = Object(&[
    ("target_kind", Enum(&["program", "files"])),
    ("files_pattern", Nullable(&Read(summary::<1024>))),
    ("mode", Enum(&["stage", "source_copy"])),
    (
        "id",
        Nullable(&Read(|v| {
            crate::submit::valid_id(string(v)?)
                .then_some(())
                .ok_or(Error("invalid submission id"))
        })),
    ),
    (
        "publication",
        Read(|v| match string(member(v, "kind")?)? {
            "published" => Object(&[("current", BOOL)]).validate(v),
            "not_attempted" => Object(&[("reason", TOKEN)]).validate(v),
            "not_published" => {
                Object(&[("reason", TOKEN), ("message", Nullable(&TEXT))]).validate(v)
            }
            _ => Err(Error("unknown submission publication")),
        }),
    ),
    (
        "preparation",
        Variant(&[
            ("not_reached", EMPTY),
            ("selected", EMPTY),
            (
                "artifact_invalid",
                Object(&[("reason", TOKEN), ("path", Nullable(&Read(summary::<128>)))]),
            ),
        ]),
    ),
    ("path", Nullable(&Read(summary::<1024>))),
    ("primary", Nullable(&Read(summary::<128>))),
    (
        "files",
        List(
            &Object(&[
                ("path", Read(summary::<128>)),
                ("sha256", HASH),
                ("bytes", U64),
            ]),
            16,
        ),
    ),
    ("files_count", U32),
    ("bytes", U64),
    ("inputs_sha256", HASH),
    ("tested", BOOL),
    (
        "tool_version",
        Nullable(&Variant(&[
            ("unpinned", EMPTY),
            ("pinned", Object(&[("line", Read(summary::<256>))])),
            (
                "mismatch",
                Object(&[("line", Nullable(&Read(summary::<256>)))]),
            ),
        ])),
    ),
    ("judge", Nullable(&IDENT)),
    ("submit_url", Nullable(&Read(summary::<512>))),
    ("clipboard", CLIPBOARD),
    ("test_check", Nullable(&CAPTURE_CHECK)),
    (
        "external_dir",
        Nullable(&Object(&[
            ("path", Read(summary::<1024>)),
            ("state", Enum(&["removed", "leftover"])),
        ])),
    ),
]);
const FAILURE_ID: Schema = Read(|v| {
    crate::jobs::engine::stress::FailureId::parse(string(v)?)
        .map(|_| ())
        .map_err(|_| Error("invalid saved failure id"))
});
const ITERATION_CLASS: Schema = Enum(&[
    "passed",
    "generator_failure",
    "validator_failure",
    "oracle_failure",
    "judge_failure",
    "candidate_failure",
    "infrastructure",
    "cancelled",
]);
const STRESS_ROLE: Schema = Enum(&[
    "generator",
    "validator",
    "brute",
    "candidate",
    "checker",
    "brute_interactor",
    "brute_checker",
    "candidate_interactor",
    "candidate_checker",
    "brute_run1",
    "brute_bridge",
    "brute_run2",
    "candidate_run1",
    "candidate_bridge",
    "candidate_run2",
    "none",
]);
fn stress_run(v: &Json) -> Result<()> {
    Object(&[
        ("role", STRESS_ROLE),
        ("class", Nullable(&CLASS)),
        ("pass", Nullable(&U32)),
        ("record", Nullable(&REFERENCE)),
    ])
    .validate(v)?;
    let expected = match string(member(v, "role")?)? {
        "brute_run1" | "candidate_run1" => Some(1),
        "brute_run2" | "candidate_run2" => Some(2),
        _ => None,
    };
    if v["pass"].as_u64() != expected {
        return Err(Error("stress pass differs from run role"));
    }
    Ok(())
}

const SHRINK_TUPLE: Schema = Object(&[("seed", U64), ("size", U64), ("bytes", U64)]);
const NOT_SAVED_REASON: Schema = Enum(&[
    "replay",
    "resources_held",
    "io",
    "retention_budget",
    "manifest_too_large",
]);
const SHRINK_SAVED: Schema = Variant(&[
    (
        "promoted",
        Object(&[
            ("path", Read(relative::<168>)),
            ("binaries", Enum(&["all", "partial", "none"])),
        ]),
    ),
    (
        "not_promoted",
        Object(&[
            ("reason", TOKEN),
            ("path", Read(relative::<87>)),
            ("message", Nullable(&TEXT)),
        ]),
    ),
    ("not_saved", Object(&[("reason", NOT_SAVED_REASON)])),
]);
const SHRINK: Schema = Object(&[
    ("attempts", U32),
    (
        "budget",
        Object(&[("attempts", U32), ("time_us", U64), ("extra_seeds", U32)]),
    ),
    ("from", SHRINK_TUPLE),
    ("to", SHRINK_TUPLE),
    (
        "stop",
        Enum(&[
            "schedule_exhausted",
            "budget",
            "attempts",
            "cancelled",
            "infrastructure",
            "admission_closed",
            "cleanup_failed",
        ]),
    ),
    ("elapsed_us", U64),
    ("original", FAILURE_ID),
    ("saved", Nullable(&FAILURE_ID)),
    ("best_attempt", Nullable(&U32)),
    ("summaries", Enum(&["shrink/"])),
    ("publication", SHRINK_SAVED),
]);
const STRESS: Schema = Object(&[
    ("shrink", Nullable(&SHRINK)),
    (
        "mode",
        Enum(&["search", "replay", "replay_binaries", "replay_transcript"]),
    ),
    (
        "effective_judge",
        Object(&[
            ("kind", Enum(&["compare", "checker", "interactive"])),
            ("overrides_ignored", BOOL),
            ("groups_applicable", BOOL),
        ]),
    ),
    ("shape", Enum(&["batch", "interactive", "run_twice"])),
    ("seeds", Object(&[("start", U64), ("last", Nullable(&U64))])),
    (
        "budget",
        Nullable(&Object(&[("iterations", U64), ("time_us", U64)])),
    ),
    (
        "stop",
        Object(&[
            (
                "reason",
                Enum(&[
                    "cancelled",
                    "build_failed",
                    "failure",
                    "infrastructure",
                    "admission_closed",
                    "cleanup_failed",
                    "iterations",
                    "time_budget",
                    "counter_limit",
                    "replay",
                    "replay_transcript",
                ]),
            ),
            ("iteration", Nullable(&U64)),
        ]),
    ),
    (
        "iterations",
        Object(&[
            ("admitted", U64),
            ("retired", U64),
            ("saved", U32),
            ("promoted", U32),
            ("not_saved", U64),
        ]),
    ),
    ("runs", U64),
    ("captured_bytes", U64),
    ("binaries_bytes", U64),
    (
        "classes",
        List(
            &Object(&[
                ("class", ITERATION_CLASS),
                ("count", U64),
                ("first", Object(&[("iteration", U64), ("seed", U64)])),
                (
                    "diagnostics",
                    List(
                        &Object(&[
                            ("iteration", U64),
                            ("seed", U64),
                            ("role", STRESS_ROLE),
                            ("reason", TOKEN),
                            (
                                "source",
                                Enum(&["message", "stderr", "compare_diag", "none"]),
                            ),
                            ("text", Read(summary::<1024>)),
                        ]),
                        16,
                    ),
                ),
                ("diagnostics_dropped", U32),
            ]),
            8,
        ),
    ),
    (
        "failures",
        List(
            &Object(&[
                ("id", Nullable(&FAILURE_ID)),
                ("iteration", U64),
                ("seed", U64),
                ("class", ITERATION_CLASS),
                ("role", STRESS_ROLE),
                ("reason", TOKEN),
                (
                    "saved",
                    Variant(&[
                        (
                            "promoted",
                            Object(&[
                                ("path", Read(relative::<168>)),
                                ("binaries", Enum(&["all", "partial", "none"])),
                            ]),
                        ),
                        (
                            "not_promoted",
                            Object(&[
                                ("reason", TOKEN),
                                ("path", Read(relative::<87>)),
                                ("message", Nullable(&TEXT)),
                            ]),
                        ),
                        ("not_saved", Object(&[("reason", NOT_SAVED_REASON)])),
                    ]),
                ),
                ("runs", List(&Read(stress_run), 10)),
            ]),
            20,
        ),
    ),
    ("failures_dropped", U64),
    (
        "timing",
        List(
            &Object(&[
                ("role", STRESS_ROLE),
                ("runs", U64),
                (
                    "wall_us",
                    Nullable(&Object(&[("min", U64), ("max", U64), ("total", U64)])),
                ),
            ]),
            10,
        ),
    ),
    (
        "replay",
        Nullable(&Object(&[
            ("of", FAILURE_ID),
            ("requested", FAILURE_ID),
            ("resolved", FAILURE_ID),
            ("original_class", ITERATION_CLASS),
            ("reproduced", BOOL),
            ("from_input", BOOL),
            ("binaries", BOOL),
        ])),
    ),
    (
        "cleanup_failed",
        Nullable(&Object(&[
            ("paths", List(&Read(summary::<256>), 16)),
            ("paths_dropped", U32),
        ])),
    ),
]);
const REPORT: Schema = Object(&[
    (
        "schema",
        Read(|v| {
            matches!(v.as_u64(), Some(1..=4))
                .then_some(())
                .ok_or(Error("expected schema-1 through schema-4 job report"))
        }),
    ),
    ("document", Enum(&["job_report"])),
    ("platform", Enum(&["unix", "windows"])),
    ("outcome", Enum(&["finished"])),
    (
        "cpf_version",
        Read(|v| {
            let version = string(v)?;
            (version.is_ascii() && version.len() <= 32)
                .then_some(())
                .ok_or(Error("invalid cpf version"))
        }),
    ),
    (
        "command",
        Enum(&[
            "build",
            "test",
            "run",
            "cmd",
            "hook",
            "stress",
            "submit_prep",
        ]),
    ),
    (
        "job",
        Object(&[
            ("id", JOB_ID),
            ("dir", Read(relative::<50>)),
            (
                "sequence",
                Object(&[
                    (
                        "epoch",
                        Read(|v| {
                            crate::storage::job::Epoch::parse(string(v)?)
                                .map(|_| ())
                                .map_err(|_| Error("invalid job epoch"))
                        }),
                    ),
                    ("n", U64),
                ]),
            ),
            ("kind", Read(token::<r::JobKind>)),
        ]),
    ),
    ("workspace", Nullable(&Read(summary::<1024>))),
    (
        "problem",
        Nullable(&Object(&[
            (
                "identity",
                Read(|v| {
                    crate::names::ProblemIdentity::parse(string(v)?)
                        .map(|_| ())
                        .map_err(|_| Error("invalid problem identity"))
                }),
            ),
            ("name", IDENT),
            ("kind", TEXT),
            ("dir", Read(relative::<75>)),
        ])),
    ),
    ("target", Nullable(&TARGET)),
    ("capture", Nullable(&CAPTURE)),
    (
        "fingerprints",
        Nullable(&Object(&[
            ("source", Nullable(&HASH)),
            ("tests", HASH),
            ("judge", Nullable(&HASH)),
        ])),
    ),
    ("build", Nullable(&Read(wire::roles::validate_build))),
    (
        "roles",
        List(&Read(|v| wire::roles::read_role(v).map(|_| ())), 20),
    ),
    ("executions", List(&EXECUTION, 10_000)),
    ("tests", List(&TEST, 10_000)),
    ("aggregates", List(&AGGREGATE, 10_000)),
    ("result", RESULT),
    ("fact", Nullable(&FACT)),
    ("submission", Nullable(&SUBMISSION)),
    ("hooks", List(&HOOK, 32)),
    ("hooks_dropped", U32),
    ("warnings", List(&WARNING, 24)),
    ("warnings_dropped", U32),
    ("events", Object(&[("dropped", U64)])),
    ("timing", TIMING),
    ("refusal", NULL),
    ("stress", Nullable(&STRESS)),
    ("replay", Read(|_| Ok(()))),
]);

fn judge_observations(value: &Json, cap: usize) -> Result<()> {
    let over: Vec<crate::judge_limits::OverJudge> =
        serde_json::from_value(value.clone()).map_err(|_| Error("invalid judge observations"))?;
    wire::value::required(
        value,
        &serde_json::to_value(&over).map_err(|_| Error("invalid judge observations"))?,
    )?;
    if over.len() > cap {
        return Err(Error("too many judge observations"));
    }
    for observation in over {
        let measured = super::read_u64(&Json::String(observation.measured))?;
        let limit = super::read_u64(&Json::String(observation.limit))?;
        if measured <= limit
            || !matches!(observation.kind.as_str(), "time" | "memory")
            || (observation.kind == "time"
                && !matches!(observation.basis.as_str(), "cpu" | "wall_fallback"))
            || observation.basis.is_empty()
            || observation.basis.len() > 128
            || !observation
                .basis
                .bytes()
                .all(|b| b == b' ' || (b.is_ascii_graphic() && !matches!(b, b'"' | b'\\')))
        {
            return Err(Error("invalid judge observation"));
        }
    }
    Ok(())
}

pub(super) fn validate(v: &Json) -> Result<()> {
    REPORT.validate(v)?;
    if v["schema"] == 4 {
        if !v["target"].is_null() {
            let value = member(&v["target"], "judge_limits")?;
            if !value.is_null() {
                let policy: crate::config::judge_limits::Policy =
                    serde_json::from_value(value.clone())
                        .map_err(|_| Error("invalid judge limits"))?;
                wire::value::required(
                    value,
                    &serde_json::to_value(&policy).map_err(|_| Error("invalid judge limits"))?,
                )?;
                if policy
                    .time_ms
                    .is_some_and(|n| n == 0 || n > u64::from(u32::MAX))
                    || policy.memory_bytes == Some(0)
                    || policy.local_deadline_ms == Some(0)
                    || policy.time.source.len() > 512
                    || policy.memory.source.len() > 512
                    || policy
                        .explicit_memory_source
                        .as_ref()
                        .is_some_and(|s| s.len() > 512)
                    || !matches!(
                        policy.memory_mechanism.as_deref(),
                        None | Some("cgroup_memory" | "sampled_memory")
                    )
                    || (policy.debug
                        && (policy.enforced_deadline_ms.is_some()
                            || policy.enforced_memory_bytes.is_some()))
                {
                    return Err(Error("invalid judge policy evidence"));
                }
            }
        }
        let test_cap = if v["problem"]["kind"] == "run_twice" {
            4
        } else {
            2
        };
        for (field, cap) in [("tests", test_cap), ("executions", 2)] {
            for entry in v[field].as_array().ok_or(Error("expected run entries"))? {
                judge_observations(member(entry, "over_judge")?, cap)?;
            }
        }
        if !v["stress"].is_null() {
            let stress = &v["stress"];
            U64.validate(member(stress, "over_judge_runs")?)?;
            U64.validate(member(stress, "over_judge_dropped")?)?;
            let groups = member(stress, "over_judge")?
                .as_array()
                .ok_or(Error("expected judge groups"))?;
            if groups.len() > 16 {
                return Err(Error("too many judge groups"));
            }
            for group in groups {
                U64.validate(member(group, "iteration")?)?;
                Enum(&["candidate", "candidate_run1", "candidate_run2"])
                    .validate(member(group, "role")?)?;
                judge_observations(member(group, "over_judge")?, 2)?;
            }
            let count = super::read_u64(&stress["over_judge_runs"])?;
            if Some(count)
                != (groups.len() as u64)
                    .checked_add(super::read_u64(&stress["over_judge_dropped"])?)
            {
                return Err(Error("judge warning count mismatch"));
            }
        }
    }
    if v["schema"].as_u64().is_some_and(|s| s < 3) && v["target"].get("debug").is_some() {
        return Err(Error("schema-3 debug member in older report"));
    }
    if v["schema"].as_u64().is_some_and(|s| s >= 3) && !v["target"].is_null() {
        Nullable(&DEBUG).validate(member(&v["target"], "debug")?)?;
        if !v["target"]["debug"].is_null() && v["target"]["profile"] != "debug" {
            return Err(Error("debug evidence on another profile"));
        }
        if let Some(findings) = v["target"]["debug"]["findings"].as_array() {
            for finding in findings {
                if let Some(index) = finding["execution"].as_u64() {
                    if v["executions"]
                        .get(index as usize)
                        .is_none_or(|e| e["stage"] != "run")
                    {
                        return Err(Error("invalid debug execution locator"));
                    }
                } else if v["command"] != "stress" {
                    return Err(Error("stress finding on another command"));
                }
            }
        }
    }

    if !v["replay"].is_null() {
        wire::playback::read_version(&v["replay"], super::read_u32(&v["schema"])?)?;
    }
    wire::playback::envelope(v)?;
    if let Some(persistence) = v.get("persistence") {
        Object(&[
            (
                "report",
                Variant(&[
                    ("published", Object(&[("path", Read(relative::<60>))])),
                    ("failed", Object(&[("error", PERSIST_ERROR)])),
                ]),
            ),
            ("durability", Nullable(&Enum(&["ok", "uncertain"]))),
        ])
        .validate(persistence)?;
    }
    Ok(())
}

pub(in crate::report::wire) fn comparator(v: &serde_json::Value) -> Result<()> {
    COMPARATOR.validate(v)
}

// The UI consumes the same nested schemas as persisted reports. Keep this
// validator here so additions to RunSummary cannot drift between readers.
pub(crate) fn stream_event(v: &Json) -> Result<()> {
    let seeds = Object(&[("interactor", Nullable(&U64)), ("solution", Nullable(&U64))]);
    let budget = Object(&[("attempts", U32), ("time_us", U64), ("extra_seeds", U32)]);
    let schema = match string(member(v, "event")?)? {
        "job_started" => Object(&[
            ("job", JOB_ID),
            ("kind", Read(token::<r::JobKind>)),
            (
                "sequence",
                Object(&[
                    (
                        "epoch",
                        Read(|v| {
                            crate::storage::job::Epoch::parse(string(v)?)
                                .map(|_| ())
                                .map_err(|_| Error("invalid job epoch"))
                        }),
                    ),
                    ("n", U64),
                ]),
            ),
        ]),
        "run_started" => {
            Object(&[
                ("run", RUN_ID),
                ("execution", U32),
                ("stage", STAGE),
                ("role", ROLE),
                ("digest", HASH),
            ])
            .validate(v)?;
            wire::run::stage_role(
                super::read_stage(&v["stage"])?,
                &super::read_execution_role(&v["role"])?,
            )?;
            if let Some(persistent) = v.get("persistent") {
                Object(&[("position", U32), ("total", U32)]).validate(persistent)?;
                let position = super::read_u32(&persistent["position"])?;
                let total = super::read_u32(&persistent["total"])?;
                if position >= total || total > 1000 || v["role"]["kind"] != "interactor" {
                    return Err(Error("invalid persistent case position"));
                }
            }
            EMPTY
        }
        "run_finished" => Object(&[("run", RUN_ID), ("summary", SUMMARY)]),
        "progress" => Object(&[("done", U32), ("total", U32)]),
        "job_finished" => Object(&[
            ("job", JOB_ID),
            ("verdict", Read(token::<r::JobVerdict>)),
            (
                "report",
                Nullable(&Object(&[("path", Read(relative::<60>))])),
            ),
            ("dropped", U64),
        ]),
        "iteration_started" => {
            seeds.validate(member(v, "seeds")?)?;
            Object(&[("iteration", U64), ("seed", U64)])
        }
        "iteration_run_started" => Object(&[
            ("run", Read(iteration_run_id)),
            ("stage", STAGE),
            ("role", STRESS_ROLE),
            ("digest", HASH),
        ]),
        "iteration_run_finished" => {
            Object(&[("run", Read(iteration_run_id)), ("summary", SUMMARY)])
        }
        "iteration_finished" => Object(&[
            ("iteration", U64),
            ("class", ITERATION_CLASS),
            ("role", STRESS_ROLE),
            ("reason", TOKEN),
            ("saved", Nullable(&FAILURE_ID)),
        ]),
        "shrink_started" => {
            budget.validate(member(v, "budget")?)?;
            Object(&[("from", SHRINK_TUPLE)])
        }
        "shrink_attempt_started" => {
            seeds.validate(member(v, "seeds")?)?;
            Object(&[("attempt", U32), ("size", U64), ("seed", U64)])
        }
        "shrink_run_started" => Object(&[
            ("phase", Enum(&["shrink"])),
            ("attempt", U32),
            ("run", Read(iteration_run_id)),
            ("stage", STAGE),
            ("role", STRESS_ROLE),
            ("pass", Nullable(&U32)),
            ("digest", HASH),
        ]),
        "shrink_run_finished" => Object(&[
            ("phase", Enum(&["shrink"])),
            ("attempt", U32),
            ("run", Read(iteration_run_id)),
            ("stage", STAGE),
            ("role", STRESS_ROLE),
            ("pass", Nullable(&U32)),
            ("summary", SUMMARY),
        ]),
        "shrink_attempt_finished" => Object(&[
            ("attempt", U32),
            ("class", ITERATION_CLASS),
            ("candidate_verdict", Nullable(&TOKEN)),
            ("predicate", BOOL),
        ]),
        "shrink_finished" => Object(&[("shrink", SHRINK)]),
        "output_chunk" => {
            let bytes = member(v, "bytes")?;
            if wire::decode_base64(string(member(bytes, "bytes_b64")?)?)?.len() > 4096 {
                return Err(Error("output chunk exceeds bound"));
            }
            Object(&[
                ("run", WARNING_RUN_ID),
                ("phase", Nullable(&Enum(&["search", "shrink"]))),
                ("attempt", Nullable(&U32)),
                ("stream", STREAM),
            ])
        }
        _ => return Err(Error("unknown schema-1 event")),
    };
    U64.validate(member(v, "seq")?)?;
    schema.validate(v)
}

fn iteration_run_id(v: &Json) -> Result<()> {
    let run = string(v)?;
    let (iteration, role) = run
        .split_once('.')
        .ok_or(Error("invalid iteration run id"))?;
    super::unsigned(iteration)?;
    iteration
        .parse::<u64>()
        .map_err(|_| Error("iteration out of range"))?;
    STRESS_ROLE.validate(&Json::from(role))
}

#[cfg(test)]
mod tests;
