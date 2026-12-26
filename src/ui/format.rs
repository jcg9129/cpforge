//! Human-facing formatting shared by all terminal screens.
use serde_json::Value;

/// A cleaned durable key and optional listing title, clipped by terminal cells.
pub fn problem_label(
    identity: &str,
    problems: &[super::documents::Problem],
    width: usize,
    theme: super::theme::Theme,
) -> ratatui::text::Line<'static> {
    let key = identity
        .parse::<crate::names::ProblemIdentity>()
        .map(|id| id.name().to_string())
        .unwrap_or_else(|_| identity.into());
    let key = super::documents::clean(&key);
    let title = problems
        .iter()
        .find(|p| p.id == identity)
        .and_then(|p| p.title.as_deref())
        .map(super::documents::clean);
    let label = if let Some(title) = title {
        format!("{key} {} {title}", theme.glyphs().title_separator)
    } else {
        key
    };
    super::view::clipped_line(ratatui::text::Line::from(label), 0, width, theme)
}

pub fn duration(us: Option<u64>) -> String {
    let Some(us) = us else { return "-".into() };
    if us < 1_000 {
        return format!("{} ms", decimal(us as f64 / 1000.0, 3));
    }
    if us < 1_000_000 {
        return format!("{} ms", us / 1000);
    }
    if us < 60_000_000 {
        return format!("{} s", decimal(us as f64 / 1_000_000.0, 2));
    }
    format!("{}m {:02}s", us / 60_000_000, us / 1_000_000 % 60)
}
fn decimal(value: f64, precision: usize) -> String {
    format!("{value:.precision$}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}
pub fn time_limit(us: Option<u64>) -> String {
    us.map(|us| format!("{} s", decimal(us as f64 / 1_000_000.0, 3)))
        .unwrap_or_else(|| "-".into())
}
pub fn memory_limit(bytes: Option<u64>) -> String {
    bytes
        .map(|n| format!("{} MiB", decimal(n as f64 / 1_048_576.0, 2)))
        .unwrap_or_else(|| "-".into())
}
pub fn memory(recorded: &str) -> String {
    recorded
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .map(|n| format!("{:.1} MiB", n as f64 / 1_048_576.0))
        .unwrap_or_else(|| "-".into())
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
        Some("signalled") => status["signal"].as_i64().map(|n| {
            let name = match n {
                2 => "INT",
                3 => "QUIT",
                6 => "ABRT",
                9 => "KILL",
                11 => "SEGV",
                13 => "PIPE",
                15 => "TERM",
                24 => "XCPU",
                _ => "",
            };
            if name.is_empty() {
                format!("signal {n}")
            } else {
                format!("signal {n} ({name})")
            }
        }),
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
        "new" | "unknown" => "todo".into(),
        _ => token.replace('_', " "),
    }
}
pub fn chip(verdict: &str) -> &'static str {
    match verdict {
        "passed" | "succeeded" | "OK" => " OK  ",
        "wrong_answer" | "WA" => " WA  ",
        "wall_deadline" | "cpu_time_limit" | "session_limit" => " TLE ",
        "memory_limit" => " MLE ",
        "signal" | "nonzero_exit" => " RE  ",
        "build_failed" => " CE  ",
        "output_budget" | "output_rejected" => " OLE ",
        "scored" => " SC  ",
        "presentation_error" => " PE  ",
        "infrastructure" | "internal_error" | "checker_failed" | "refused" => " ERR ",
        _ => super::theme::Glyphs::UNICODE.pending,
    }
}
pub fn short_id(id: &str) -> String {
    id.chars()
        .skip(id.chars().count().saturating_sub(6))
        .collect()
}
pub fn name(name: &str) -> String {
    let name = [
        "local:",
        "atcoder:",
        "codeforces:",
        "cses:",
        "kattis:",
        "yukicoder:",
        "dmoj:",
        "timus:",
        "poj:",
        "hackerearth:",
        "hackerrank:",
        "algotester:",
        "informatics:",
        "infoarena:",
        "dotcpp:",
        "koistudy:",
        "ecnu:",
        "aceptaelreto:",
        "jutge:",
        "laptrinhonline:",
        "mcpt:",
        "husc:",
        "librarychecker:",
        "projecteuler:",
        "qoj:",
        "ucup:",
        "uoj:",
        "usaco:",
        "aoj:",
        "loj:",
        "luogu:",
        "quera:",
        "szkopul:",
        "boj:",
        "spoj:",
        "eolymp:",
        "ojuz:",
        "toph:",
        "matcom:",
        "nzoi:",
        "nthu:",
    ]
    .into_iter()
    .find_map(|prefix| name.strip_prefix(prefix))
    .unwrap_or(name);
    super::documents::clean(name)
}
pub fn relative(timestamp: &str, now: i64) -> String {
    let Ok(stamp) = timestamp.parse::<jiff::Timestamp>() else {
        return "-".into();
    };
    let seconds = now.saturating_sub(stamp.as_second()).max(0);
    match seconds {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", seconds / 60),
        3600..=86399 => format!("{} h ago", seconds / 3600),
        _ => format!("{} d ago", seconds / 86400),
    }
}
pub fn utf8_locale(locale: Option<&str>) -> bool {
    locale.is_some_and(|s| s.to_ascii_lowercase().replace('-', "").contains("utf8"))
}
pub fn unicode() -> bool {
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|value| value.to_string_lossy().into_owned())
        .find(|s| !s.is_empty());
    utf8_locale(locale.as_deref())
}
pub fn bar(wall: Option<u64>, limit: Option<u64>, unicode: bool) -> String {
    bar_width(wall, limit, unicode, 8)
}
pub fn bar_width(wall: Option<u64>, limit: Option<u64>, unicode: bool, width: usize) -> String {
    let used = match (wall, limit) {
        (Some(wall), Some(limit)) if limit > 0 => {
            let minimum = u128::from(wall > 0 && width > 0);
            (u128::from(wall) * width as u128 / u128::from(limit)).clamp(minimum, width as u128)
                as usize
        }
        _ => 0,
    };
    let glyphs = if unicode {
        super::theme::Glyphs::UNICODE
    } else {
        super::theme::Glyphs::ASCII
    };
    let (full, empty) = (glyphs.full, glyphs.empty);
    format!("{}{}", full.repeat(used), empty.repeat(width - used))
}
pub fn output_line(bytes: &[u8], whitespace: bool) -> String {
    output_line_with_glyphs(bytes, whitespace, super::theme::Glyphs::UNICODE)
}
pub fn output_line_with_glyphs(
    bytes: &[u8],
    whitespace: bool,
    glyphs: super::theme::Glyphs,
) -> String {
    super::details::escape_with_glyphs(
        bytes.strip_suffix(b"\n").unwrap_or(bytes),
        whitespace,
        glyphs,
    )
}
pub fn excerpt(s: &str) -> String {
    let escaped = super::details::escape(s.as_bytes(), false);
    let mut end = 0;
    for (i, c) in escaped.char_indices().take(20) {
        end = i + c.len_utf8();
    }
    format!(
        "{}{}",
        &escaped[..end],
        if end < escaped.len() { "..." } else { "" }
    )
}
fn scalar(v: &Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .or_else(|| v.as_u64().map(|n| n.to_string()))
        .unwrap_or_else(|| "end of output".into())
}
fn item(v: &Value) -> String {
    v.get("excerpt")
        .and_then(Value::as_str)
        .map(|s| {
            let text = excerpt(s);
            if v["truncated"].as_bool() == Some(true) && !text.ends_with("...") {
                format!("{text}...")
            } else {
                text
            }
        })
        .unwrap_or_else(|| scalar(v))
}
/// Diag's Item columns are byte columns; token indices are stream-wide.
pub fn diagnostic(diag: &Value, expected_line: Option<&[u8]>) -> String {
    let kind = diag["kind"].as_str().unwrap_or("");
    if kind.is_empty() {
        return String::new();
    }
    let location = diag["a"].get("line").or_else(|| diag["o"].get("line"));
    let position = if let Some(line) = diag.get("line") {
        format!("line {}: ", scalar(line))
    } else if let Some(offset) = diag.get("offset") {
        format!("byte {}: ", scalar(offset))
    } else if let Some(line) = location {
        let index = expected_line
            .and_then(|line| {
                let col = diag["a"]["col"]
                    .as_str()?
                    .parse::<usize>()
                    .ok()?
                    .saturating_sub(1)
                    .min(line.len());
                Some(
                    (line[..col]
                        .split(u8::is_ascii_whitespace)
                        .filter(|s| !s.is_empty())
                        .count()
                        + 1)
                    .to_string(),
                )
            })
            .unwrap_or_else(|| scalar(&diag["index"]));
        format!("line {}, token {index}: ", scalar(line))
    } else if let Some(index) = diag.get("index") {
        format!("token {}: ", scalar(index))
    } else if let Some(line) = diag["first_extra"].get("line") {
        format!("line {}: ", scalar(line))
    } else {
        String::new()
    };
    let body = match kind {
        "count_mismatch" => format!(
            "expected {} {}, got {}",
            scalar(&diag["a"]),
            diag["unit"].as_str().unwrap_or("items"),
            scalar(&diag["o"])
        ),
        "class_mismatch" => format!(
            "expected {}, got {}",
            match diag["expected"].as_str() {
                Some("int") => "integer",
                Some("dec") => "decimal",
                Some("numeric") => "number",
                Some("special") => "special value",
                Some("other") => "text",
                _ => "value",
            },
            item(&diag["o"])
        ),
        "out_of_range" => format!("{} is out of range", item(&diag["o"])),
        "invalid_answer" => format!("invalid answer: {}", item(&diag["a"])),
        "incomplete_output" => "incomplete output".into(),
        "tolerance" | "ulp_excess" => format!(
            "expected {}, got {} (outside tolerance)",
            item(&diag["a"]),
            item(&diag["o"])
        ),
        _ => format!("expected {}, got {}", item(&diag["a"]), item(&diag["o"])),
    };
    format!("{position}{body}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn durations_and_limits() {
        for (us, expected) in [
            (0, "0 ms"),
            (6_370, "6 ms"),
            (1_507_057, "1.51 s"),
            (59_000_000, "59 s"),
            (63_000_000, "1m 03s"),
            (2, "0.002 ms"),
        ] {
            assert_eq!(duration(Some(us)), expected);
        }
        assert_eq!(duration(None), "-");
        assert_eq!(time_limit(Some(10_000_000)), "10 s");
        assert_eq!(time_limit(Some(2_000_000)), "2 s");
        assert_eq!(time_limit(None), "-");
        assert_eq!(memory_limit(Some(268_435_456)), "256 MiB");
        assert_eq!(memory_limit(None), "-");
        assert_eq!(memory("3250585 bytes (process, complete)"), "3.1 MiB");
        assert_eq!(memory("unavailable"), "-");
    }
    #[test]
    fn exits_and_human_tokens() {
        for (class, status, expected) in [
            (
                "exited_zero",
                r#"{"kind":"exited","code":0,"ntstatus":null}"#,
                "exit 0",
            ),
            (
                "nonzero_exit",
                r#"{"kind":"exited","code":3,"ntstatus":null}"#,
                "exit 3",
            ),
            (
                "signal",
                r#"{"kind":"signalled","signal":9,"core_dumped":false}"#,
                "signal 9 (KILL)",
            ),
            (
                "signal",
                r#"{"kind":"signalled","signal":99,"core_dumped":false}"#,
                "signal 99",
            ),
            ("wall_deadline", "null", "time limit"),
            ("memory_limit", "null", "memory limit"),
            ("unknown", "null", "-"),
        ] {
            assert_eq!(exit(class, status), expected);
        }
        assert_eq!(human("token_mismatch"), "different token");
        assert_eq!(human("not_run"), "not run");
        assert_eq!(name("local:p"), "p");
        assert_eq!(name("atcoder:abc312_d"), "abc312_d");
        assert_eq!(name("yukicoder:123"), "123");
        assert_eq!(name("dmoj:sum1"), "sum1");
        assert_eq!(name("laptrinhonline:sum1"), "sum1");
        assert_eq!(name("mcpt:sum1"), "sum1");
        assert_eq!(name("husc:sum1"), "sum1");
        assert_eq!(name("timus:1000"), "1000");
        assert_eq!(name("hackerearth:synthetic-sum"), "synthetic-sum");
        assert_eq!(name("usaco:1444"), "1444");
        assert_eq!(name("luogu:CF1A"), "CF1A");
        assert_eq!(
            name("szkopul:kzUlU--NjB0KKAGvz2es62f8"),
            "kzUlU--NjB0KKAGvz2es62f8"
        );
        assert_eq!(name("projecteuler:1"), "1");
        assert_eq!(name("algotester:40500"), "40500");
        assert_eq!(name("informatics:1"), "1");
        assert_eq!(name("aoj:ITP1_2_A"), "ITP1_2_A");
        assert_eq!(name("Graph: Paths"), "Graph: Paths");
        assert_eq!(short_id("20260101000000000-0123456789abcdef"), "abcdef");
        assert_eq!(short_id("abc"), "abc");
        for verdict in [
            "passed",
            "wrong_answer",
            "wall_deadline",
            "memory_limit",
            "signal",
            "not_run",
            "scored",
            "infrastructure",
            "",
        ] {
            assert_eq!(chip(verdict).chars().count(), 5);
        }
        assert_eq!(chip("passed"), " OK  ");
        assert_eq!(chip("not_run"), " ··  ");
    }
    #[test]
    fn relative_dates_locales_and_bars() {
        let now = "2026-12-16T12:02:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_second();
        for (stamp, text) in [
            ("2026-12-16T12:00:00Z", "2 min ago"),
            ("2026-12-16T12:02:10Z", "just now"),
            ("2026-12-16T10:02:00Z", "2 h ago"),
            ("2026-12-14T12:02:00Z", "2 d ago"),
            ("", "-"),
        ] {
            assert_eq!(relative(stamp, now), text);
        }
        assert!(utf8_locale(Some("en_US.UTF-8")));
        assert!(utf8_locale(Some("C.utf8")));
        assert!(!utf8_locale(None));
        assert!(!utf8_locale(Some("C")));
        assert_eq!(bar(Some(5), Some(10), unicode()).chars().count(), 8);
        assert_eq!(bar(Some(5), Some(10), true), "▰▰▰▰▱▱▱▱");
        assert_eq!(bar(Some(12), Some(10), false), "########");
        assert_eq!(bar(None, None, false), "--------");
        assert_eq!(bar(Some(1), Some(0), false), "--------");
    }
    #[test]
    fn all_diagnostic_shapes_are_readable_and_bounded() {
        let a = json!({"offset":"14","line":"3","col":"1","excerpt":"12","truncated":false});
        let o = json!({"offset":"14","line":"3","col":"1","excerpt":"13","truncated":false});
        let token = json!({"kind":"token_mismatch","index":"8","a":a,"o":o});
        assert_eq!(
            diagnostic(&token, Some(b"12\n")),
            "line 3, token 1: expected 12, got 13"
        );
        assert_eq!(
            diagnostic(&token, None),
            "line 3, token 8: expected 12, got 13"
        );
        let mut second = token.clone();
        second["a"]["col"] = "3".into();
        assert_eq!(
            diagnostic(&second, Some(b"1 12\n")),
            "line 3, token 2: expected 12, got 13"
        );
        let class = json!({"offset":"14","line":"3","col":"1","excerpt":"abc","truncated":false});
        let overflow =
            json!({"offset":"14","line":"3","col":"1","excerpt":"1e999","truncated":false});
        let invalid = json!({"offset":"14","line":"3","col":"1","excerpt":"bad","truncated":false});
        for (diag, expected) in [
            (
                json!({"kind":"byte_mismatch","offset":"5","a":12,"o":13}),
                "byte 5: expected 12, got 13",
            ),
            (
                json!({"kind":"byte_mismatch","offset":"5","a":12,"o":null}),
                "byte 5: expected 12, got end of output",
            ),
            (
                json!({"kind":"line_mismatch","line":"3","a":a,"o":o}),
                "line 3: expected 12, got 13",
            ),
            (
                json!({"kind":"count_mismatch","unit":"tokens","a":"8","o":"7","first_extra":a}),
                "line 3: expected 8 tokens, got 7",
            ),
            (
                json!({"kind":"count_mismatch","unit":"lines","a":"3","o":"2","first_extra":a}),
                "line 3: expected 3 lines, got 2",
            ),
            (
                json!({"kind":"class_mismatch","index":"8","a":a,"o":class,"expected":"int"}),
                "line 3, token 8: expected integer, got abc",
            ),
            (
                json!({"kind":"integer_mismatch","index":"8","a":a,"o":o}),
                "line 3, token 8: expected 12, got 13",
            ),
            (
                json!({"kind":"out_of_range","index":"8","o":overflow}),
                "line 3, token 8: 1e999 is out of range",
            ),
            (
                json!({"kind":"invalid_answer","index":"8","a":invalid}),
                "line 3, token 8: invalid answer: bad",
            ),
            (json!({"kind":"incomplete_output"}), "incomplete output"),
        ] {
            assert_eq!(diagnostic(&diag, None), expected);
        }
        let float = json!({"text":"1e0","bits":"3ff0000000000000"});
        let tolerance = json!({"kind":"tolerance","index":"8","a":a,"o":o,"o_val":{"text":"1.3e1","bits":"402a000000000000"},"a_val":{"text":"1.2e1","bits":"4028000000000000"},"scale":float,"diff_scaled":float,"b_abs_scaled":[{"text":"0e0","bits":"0000000000000000"},false],"b_rel_scaled":null,"diff":float});
        let ulp = json!({"kind":"ulp_excess","index":"8","a":a,"o":o,"dist":"562949953421312","ulps":"1"});
        for diag in [tolerance, ulp] {
            assert_eq!(
                diagnostic(&diag, None),
                "line 3, token 8: expected 12, got 13 (outside tolerance)"
            );
        }
        let mut truncated = a;
        truncated["truncated"] = true.into();
        assert_eq!(item(&truncated), "12...");
        assert_eq!(diagnostic(&Value::Null, None), "");
        assert_eq!(scalar(&json!(42)), "42");
        assert_eq!(output_line(b"value\n", false), "value");
        assert_eq!(output_line(b"value\x00\n", false), r"value\x00");
        assert_eq!(output_line(b"a b", true), "a·b");
        assert_eq!(excerpt("a\x1b\n"), r"a\x1B\x0A");
        assert_eq!(
            excerpt("abcdefghijklmnopqrstuvwxyz"),
            "abcdefghijklmnopqrst..."
        );
    }
}
