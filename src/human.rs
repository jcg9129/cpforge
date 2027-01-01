//! Shared human presentation for the CLI and terminal UI. Wire formats stay separate.
use serde_json::Value;
use std::path::Path;

/// Display paths inside the workspace relative to its root; keep external paths intact.
/// This is presentation only: never use the result to open a file.
pub fn workspace_path(root: &Path, path: &Path) -> String {
    let path = path.strip_prefix(root).unwrap_or(path);
    if path.as_os_str().is_empty() {
        ".".into()
    } else {
        path.display().to_string()
    }
}
pub fn path(path: &Path) -> String {
    workspace_root().map_or_else(
        || path.display().to_string(),
        |root| workspace_path(&root, path),
    )
}
fn workspace_root() -> Option<std::path::PathBuf> {
    let cwd = std::env::current_dir().ok()?;
    crate::workspace::find_optional_root(&cwd).ok().flatten()
}
/// Relativize paths embedded in cpf's diagnostics, preserving filenames and user text.
pub fn diagnostic_paths(text: &str) -> String {
    workspace_root().map_or_else(|| text.into(), |root| replace_path_prefix(text, &root, ""))
}
/// A finding may have a wire classification followed by a path or user text.
/// Translate that classification alone so underscores in filenames survive.
pub fn finding(message: &str) -> String {
    let (kind, detail) = message.split_once(": ").unwrap_or((message, ""));
    let mut text =
        if kind.contains('_') && kind.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
            human(kind)
        } else {
            kind.to_owned()
        };
    if !detail.is_empty() {
        text.push_str(": ");
        text.push_str(detail);
    }
    diagnostic_paths(&text)
}
pub fn collision_reason(reason: crate::names::CollisionReason) -> &'static str {
    use crate::names::CollisionReason;
    match reason {
        CollisionReason::SeveralEntries => "several entries share this name",
        CollisionReason::DifferentSpelling => "names are case-sensitive",
        CollisionReason::LinkInPath => "the path contains a symbolic link",
        CollisionReason::NotADirectory => "the path is not a directory",
        CollisionReason::MetadataMissing => "problem.toml is missing",
        CollisionReason::MetadataUnreadable => "could not read problem.toml",
        CollisionReason::MetadataMalformed => "problem.toml is malformed",
        CollisionReason::MetadataTooNew => "problem.toml was written by a newer cpf",
        CollisionReason::IdentityMismatch => "the problem identity does not match its folder",
        CollisionReason::NativeExists => "an entry already exists at this path",
    }
}
pub fn skip_reason(reason: crate::storage::SkipReason) -> &'static str {
    match reason {
        crate::storage::SkipReason::DeviceBoundary => "another filesystem",
        crate::storage::SkipReason::MountPoint => "a mounted filesystem",
    }
}
pub fn process_exit(code: Option<i32>) -> String {
    code.map_or_else(
        || "was terminated".into(),
        |code| format!("exited with code {code}"),
    )
}
pub fn termination(status: &crate::supervisor::Termination) -> String {
    match status {
        crate::supervisor::Termination::Exited { code } => format!("exited with code {code}"),
        crate::supervisor::Termination::Signalled { signal, .. } => self::signal(*signal),
        _ => "stopped without an exit status".into(),
    }
}

pub fn clipboard(kind: &str, reason: Option<&str>, message: Option<&str>) -> Option<String> {
    match kind {
        "not_requested" => None,
        "copied" => Some("Clipboard: copied".into()),
        "failed" => Some(format!(
            "Clipboard: copy failed ({})",
            clipboard_message(message.unwrap_or("tool failed"))
        )),
        other => Some(format!(
            "Clipboard: {} ({})",
            human(other),
            human(reason.unwrap_or("unavailable"))
        )),
    }
}
pub fn clipboard_message(message: &str) -> String {
    // Older submission reports recorded Rust's exit enum; leave the stored text intact.
    if let Some(code) = message
        .strip_prefix("Exited { code: ")
        .and_then(|s| s.strip_suffix(" }"))
        .and_then(|s| s.parse::<i32>().ok())
    {
        return format!("tool exited with code {code}");
    }
    if let Some(number) = message
        .strip_prefix("Signalled { signal: ")
        .and_then(|s| s.split(',').next())
        .and_then(|s| s.parse::<i32>().ok())
    {
        return format!("clipboard tool: {}", signal(number));
    }
    if message.starts_with("NotStarted(") {
        return "could not start the clipboard tool".into();
    }
    if message.starts_with("2 s deadline;") {
        return "clipboard tool timed out after 2 s".into();
    }
    if message.contains("{ ") || message.contains("Some(") || message == "Unknown" {
        return "the clipboard tool did not finish cleanly; see the log".into();
    }
    message.into()
}
/// Compact UTC dates, shared by listings and status. Invalid recorded text is preserved.
pub fn date(text: &str) -> String {
    text.parse::<jiff::Timestamp>()
        .map(|t| t.strftime("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|_| text.into())
}
pub fn diagnostic(d: &crate::config::Diagnostic) -> String {
    diagnostic_text(d, true)
}
pub fn diagnostic_message(d: &crate::config::Diagnostic) -> String {
    diagnostic_text(d, false)
}
fn diagnostic_text(d: &crate::config::Diagnostic, include_severity: bool) -> String {
    let file = d.origin.file.to_string_lossy();
    let mut location = if file.starts_with('<') {
        String::new()
    } else {
        path(&d.origin.file)
    };
    if let Some(line) = d.origin.line {
        location.push_str(&format!(":{line}"));
        if let Some(col) = d.origin.col {
            location.push_str(&format!(":{col}"));
        }
    }
    let key = if d.origin.key_path.is_empty() || file.starts_with('<') {
        String::new()
    } else {
        format!("[{}] ", d.origin.key_path)
    };
    let severity = match d.severity {
        crate::config::Severity::Error => "error",
        crate::config::Severity::Warning => "warning",
    };
    let prefix = if location.is_empty() {
        String::new()
    } else {
        format!("{location}: ")
    };
    let severity = if include_severity || severity == "warning" {
        format!("{severity}: ")
    } else {
        String::new()
    };
    let mut text = format!("{severity}{prefix}{key}{}", diagnostic_paths(&d.message));
    if let Some(other) = &d.second_origin {
        text.push_str(&format!(" (defined in {}", path(&other.file)));
        if let Some(line) = other.line {
            text.push_str(&format!(":{line}"));
        }
        if !other.key_path.is_empty() {
            text.push_str(&format!(" [{}]", other.key_path));
        }
        text.push(')');
    }
    text
}
/// Exact source-root substitutions for captured compiler diagnostics only.
pub fn source_diagnostic(text: &str, captured: &Path, original: &Path, workspace: &Path) -> String {
    let replacement = format!(
        "{}{}",
        workspace_path(workspace, original),
        std::path::MAIN_SEPARATOR
    );
    replace_path_prefix(text, captured, &replacement)
}
fn replace_path_prefix(text: &str, root: &Path, replacement: &str) -> String {
    let prefix = format!("{}{}", root.display(), std::path::MAIN_SEPARATOR);
    let mut out = String::new();
    let mut rest = text;
    while let Some(index) = rest.find(&prefix) {
        let before = &rest[..index];
        out.push_str(before);
        // Avoid matching a root embedded in another filename.
        if before
            .chars()
            .last()
            .is_none_or(|c| c.is_whitespace() || matches!(c, '\'' | '"' | '(' | ':'))
        {
            out.push_str(replacement);
        } else {
            out.push_str(&prefix);
        }
        rest = &rest[index + prefix.len()..];
    }
    out.push_str(rest);
    out
}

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
        "signal" => "runtime error".into(),
        "wrong_answer" => "wrong answer".into(),
        "build_failed" => "compilation failed".into(),
        "source_copy" => "copy of source".into(),
        "stage" => "prepared by submission tool".into(),
        "PeakRss" => "peak resident memory".into(),
        "PeakWorkingSet" => "peak working set".into(),
        "PeakJobCommit" => "peak job memory".into(),
        "ProcessLifetime" => "process lifetime".into(),
        "CgroupPids" => "cgroup process count".into(),
        "JobCommit" => "job memory".into(),
        "PeakMemory" => "peak memory".into(),
        "CpuTime" => "CPU time".into(),
        "AddressSpace" => "address space".into(),
        "CgroupMemory" => "cgroup memory".into(),
        "SampledMemory" => "sampled memory".into(),
        "not_delegated" => "not available to this process".into(),
        "offline_miss" => {
            "this page is not in the cache and --offline is set; run again without --offline".into()
        }
        "root_not_in_roots" => "the destination is not listed in archive.roots".into(),
        "network_root" => "the archive folder is on a network filesystem".into(),
        "already_restored" => "already restored; nothing changed".into(),
        "plan_changed" => "the archive plan changed; review the new plan and apply it again".into(),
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
    fn finding_classification_does_not_rewrite_paths_or_user_text() {
        assert_eq!(
            finding("snapshot_invalid: /archive/my_folder/p-1: bad_key"),
            "snapshot invalid: /archive/my_folder/p-1: bad_key"
        );
        assert_eq!(
            finding("/archive/my_folder: not readable"),
            "/archive/my_folder: not readable"
        );
        assert_eq!(
            finding("already_restored"),
            "already restored; nothing changed"
        );
    }

    #[test]
    fn paths_are_relative_only_inside_the_workspace_and_source_mapping_is_exact() {
        let root = Path::new(std::path::MAIN_SEPARATOR_STR).join("work");
        let source = root.join("problems").join("a").join("main.cpp");
        let relative = Path::new("problems").join("a").join("main.cpp");
        assert_eq!(
            workspace_path(&root, &source),
            relative.display().to_string()
        );
        let external = Path::new(std::path::MAIN_SEPARATOR_STR)
            .join("else")
            .join("main.cpp");
        assert_eq!(
            workspace_path(&root, &external),
            external.display().to_string()
        );
        let captured = root
            .join(".cpforge")
            .join("runs")
            .join("job")
            .join("inputs")
            .join("src");
        let original = source.parent().unwrap();
        let captured_file = captured.join("main.cpp");
        let sibling = captured.with_file_name("src-other").join("file.cpp");
        let embedded = format!("prefix{}", captured_file.display());
        let input = format!(
            "{}:2: error\n{}:3\n{}:4",
            captured_file.display(),
            sibling.display(),
            embedded
        );
        let expected = format!(
            "{}:2: error\n{}:3\n{}:4",
            relative.display(),
            sibling.display(),
            embedded
        );
        assert_eq!(
            source_diagnostic(&input, &captured, original, &root),
            expected
        );
    }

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
