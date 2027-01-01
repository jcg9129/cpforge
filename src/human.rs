//! Shared human presentation for the CLI and terminal UI. Wire formats stay separate.
use serde_json::Value;

pub fn duration(us: Option<u64>) -> String {
    let Some(us) = us else { return "-".into() };
    if us < 1_000 {
        return if us == 0 {
            "0 ms".into()
        } else {
            "<1 ms".into()
        };
    }
    if us < 100_000 {
        return format!("{} ms", us / 1000);
    }
    if us < 60_000_000 {
        return format!("{:.2} s", us as f64 / 1_000_000.0);
    }
    format!("{}m {:02}s", us / 60_000_000, us / 1_000_000 % 60)
}
fn decimal(value: f64, precision: usize) -> String {
    format!("{value:.precision$}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}
pub fn cpu_time(us: u64) -> String {
    format!("{:.2} s CPU", us as f64 / 1_000_000.0)
}
pub fn time_limit(us: Option<u64>) -> String {
    us.map(|us| format!("{} s", decimal(us as f64 / 1_000_000.0, 3)))
        .unwrap_or_else(|| "-".into())
}
/// Render a binary size without exposing raw byte counts.
pub fn size(bytes: u64) -> String {
    // Small counts read best as bytes; "0.004 KiB" helps nobody.
    if bytes < 1024 {
        return if bytes == 1 {
            "1 byte".into()
        } else {
            format!("{bytes} bytes")
        };
    }
    let (unit, divisor) = if bytes >= 1_073_741_824 {
        ("GiB", 1_073_741_824.0)
    } else if bytes >= 1_048_576 {
        ("MiB", 1_048_576.0)
    } else {
        ("KiB", 1024.0)
    };
    format!("{} {unit}", decimal(bytes as f64 / divisor, 1))
}
pub fn memory_limit(bytes: Option<u64>) -> String {
    bytes.map(size).unwrap_or_else(|| "-".into())
}
pub fn memory(recorded: &str) -> String {
    memory_limit(
        recorded
            .split_whitespace()
            .next()
            .and_then(|s| s.parse().ok()),
    )
}
pub fn signal(number: i32) -> String {
    match number {
        2 => "interrupted (SIGINT)".into(),
        3 => "quit (SIGQUIT)".into(),
        4 => "illegal instruction (SIGILL)".into(),
        6 => "aborted (SIGABRT)".into(),
        8 => "arithmetic error (SIGFPE)".into(),
        9 => "killed (SIGKILL)".into(),
        11 => "segmentation fault (SIGSEGV)".into(),
        13 => "broken pipe (SIGPIPE)".into(),
        15 => "terminated (SIGTERM)".into(),
        24 => "CPU time limit (SIGXCPU)".into(),
        _ => format!("signal {number}"),
    }
}
pub fn exit(class: &str, recorded: &str) -> String {
    match class {
        "wall_deadline" | "cpu_time_limit" | "session_limit" => return "time limit".into(),
        "memory_limit" => return "memory limit".into(),
        _ => {}
    }
    let status: Value = serde_json::from_str(recorded).unwrap_or(Value::Null);
    match status["kind"].as_str() {
        Some("exited") => status["code"].as_i64().map(|n| format!("exit {n}")),
        Some("signalled") => status["signal"].as_i64().map(|n| signal(n as i32)),
        _ => None,
    }
    .unwrap_or_else(|| "-".into())
}
pub fn human(token: &str) -> String {
    match token {
        "exited_zero" | "passed" | "succeeded" => "passed".into(),
        "token_mismatch" => "different token".into(),
        "line_mismatch" => "different line".into(),
        "byte_mismatch" => "different byte".into(),
        "count_mismatch" => "different count".into(),
        "class_mismatch" => "unexpected value type".into(),
        "integer_mismatch" => "different integer".into(),
        "tolerance" | "ulp_excess" => "outside tolerance".into(),
        "wall_deadline" | "cpu_time_limit" | "session_limit" => "time limit".into(),
        "nonzero_exit" => "nonzero exit".into(),
        "candidate" => "your solution".into(),
        "oracle" | "brute" => "brute force".into(),
        "candidate_failure" => "your solution failed".into(),
        "oracle_failure" => "brute force failed".into(),
        "generator_failure" => "generator failed".into(),
        "validator_failure" => "validator failed".into(),
        "judge_failure" => "checker failed".into(),
        "iterations" => "iteration budget reached".into(),
        "time" | "time_budget" => "time budget reached".into(),
        "counter_limit" => "iteration counter limit reached".into(),
        "admission_closed" => "could not start another iteration".into(),
        "cleanup_failed" => "cleanup failed".into(),
        "schedule_exhausted" => "shrink search complete".into(),
        "new" | "unknown" => "todo".into(),
        _ => token
            .replace("candidate", "your solution")
            .replace("brute", "brute force")
            .replace("oracle", "brute force")
            .replace('_', " "),
    }
}
/// Render cpf's recorded persistent-boundary diagnostic without changing the
/// report message. Other judge and program text is preserved verbatim.
pub fn judge_message(message: &str) -> String {
    if let Some(bytes) = message
        .strip_prefix("solution wrote ")
        .and_then(|s| s.strip_suffix(" bytes after the case ended"))
        .and_then(|s| s.parse::<u64>().ok())
    {
        return format!("solution wrote {} after the case ended", size(bytes));
    }
    message.into()
}

/// The same verdict vocabulary for CLI labels and UI chips.
pub fn verdict(token: &str) -> &str {
    match token {
        "passed" | "succeeded" | "exited_zero" => "OK",
        "wrong_answer" => "WA",
        "wall_deadline" | "cpu_time_limit" | "session_limit" => "TLE",
        "memory_limit" => "MLE",
        "signal" | "nonzero_exit" => "RE",
        "build_failed" => "CE",
        "output_budget" => "OLE",
        "output_rejected" => "OUTPUT-REJECTED",
        "scored" | "SC" => "SCORE",
        "presentation_error" => "PE",
        "diagnostic" => "DIAGNOSTIC",
        "unchecked" => "UNCHECKED",
        "checker_failed" => "CHECKER-FAILED",
        "cancelled" => "CANCELLED",
        "infrastructure" => "INFRA",
        "internal_error" => "INTERNAL",
        "not_run" => "NOT RUN",
        "idle" => "IDLE",
        "no_tests" => "NO TESTS",
        "no_iterations" => "NO ITERATIONS",
        "refused" => "REFUSED",
        "" => "-",
        _ => token,
    }
}
pub fn chip(token: &str) -> &'static str {
    match verdict(token) {
        "OK" => " OK  ",
        "WA" => " WA  ",
        "TLE" => " TLE ",
        "MLE" => " MLE ",
        "RE" => " RE  ",
        "CE" => " CE  ",
        "OLE" | "OUTPUT-REJECTED" => " OLE ",
        "SCORE" => " SC  ",
        "PE" => " PE  ",
        "ERR" | "INFRA" | "INTERNAL" | "CHECKER-FAILED" | "REFUSED" => " ERR ",
        _ => " ··  ",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundary_diagnostics_use_sizes_and_other_judge_text_is_preserved() {
        assert_eq!(
            judge_message("solution wrote 4 bytes after the case ended"),
            "solution wrote 4 bytes after the case ended"
        );
        for text in [
            "checker received 4 bytes",
            "solution wrote text bytes after the case ended",
        ] {
            assert_eq!(judge_message(text), text);
        }
    }

    #[test]
    fn verdict_labels_and_chips_keep_failure_categories() {
        for (token, label, badge) in [
            ("exited_zero", "OK", " OK  "),
            ("checker_failed", "CHECKER-FAILED", " ERR "),
            ("infrastructure", "INFRA", " ERR "),
            ("internal_error", "INTERNAL", " ERR "),
            ("output_rejected", "OUTPUT-REJECTED", " OLE "),
            ("not_run", "NOT RUN", " ··  "),
            ("no_tests", "NO TESTS", " ··  "),
            ("", "-", " ··  "),
        ] {
            assert_eq!(verdict(token), label);
            assert_eq!(chip(token), badge);
        }
    }
}
