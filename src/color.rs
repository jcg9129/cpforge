//! Process-wide stderr styling. Documents and persisted values never pass here.
use crate::cli::{Cli, Color};
use clap::{CommandFactory, FromArgMatches};
use std::borrow::Cow;
use std::ffi::{OsStr, OsString};
use std::io::{IsTerminal, Write};
use std::sync::OnceLock;

static ENABLED: OnceLock<bool> = OnceLock::new();

fn resolve(choice: Color, terminal: bool, no_color: Option<&OsStr>, term: Option<&OsStr>) -> bool {
    match choice {
        Color::Always => true,
        Color::Never => false,
        Color::Auto => {
            terminal && no_color.is_none_or(OsStr::is_empty) && term != Some(OsStr::new("dumb"))
        }
    }
}

/// Probe with help/version as ordinary flags, then parse with the resolved
/// ColorChoice. This lets global --color work on either side of a subcommand,
/// even when clap would otherwise stop immediately at --help.
pub fn parse() -> Result<Cli, clap::Error> {
    let args: Vec<OsString> = std::env::args_os().collect();
    let probe = Cli::command()
        .disable_help_flag(true)
        .disable_help_subcommand(true)
        .disable_version_flag(true)
        .arg(
            clap::Arg::new("color_help")
                .long("help")
                .short('h')
                .global(true)
                .action(clap::ArgAction::SetTrue),
        )
        .arg(
            clap::Arg::new("color_version")
                .long("version")
                .short('V')
                .global(true)
                .action(clap::ArgAction::SetTrue),
        )
        .ignore_errors(true)
        .try_get_matches_from(&args)?;
    let choice = probe
        .get_one::<Color>("color")
        .copied()
        .unwrap_or(Color::Auto);
    ENABLED.get_or_init(|| {
        resolve(
            choice,
            std::io::stderr().is_terminal(),
            std::env::var_os("NO_COLOR").as_deref(),
            std::env::var_os("TERM").as_deref(),
        )
    });
    let matches = clap_command().try_get_matches_from(args)?;
    Cli::from_arg_matches(&matches)
}

#[cfg(feature = "ui")]
pub(crate) fn enabled() -> bool {
    ENABLED.get().copied().unwrap_or(false)
}

pub fn clap_command() -> clap::Command {
    Cli::command().color(if ENABLED.get().copied().unwrap_or(false) {
        clap::ColorChoice::Always
    } else {
        clap::ColorChoice::Never
    })
}

pub fn missing_command_help() -> String {
    let help = clap_command().render_help();
    if ENABLED.get().copied().unwrap_or(false) {
        help.ansi().to_string()
    } else {
        help.to_string()
    }
}

fn span(line: &str, job: bool) -> Option<(usize, usize, &'static str)> {
    for (prefix, code) in [("cpf: error:", "31"), ("cpf: warning:", "33")] {
        if line.starts_with(prefix) {
            return Some((0, prefix.len(), code));
        }
    }
    if !job {
        return None;
    }
    // Labels begin a summary, follow a test id and two spaces, or follow a
    // build/stress heading. Qualifiers and arbitrary diagnostic text stay plain.
    for start in std::iter::once(0)
        .chain(
            line.match_indices("  ")
                .map(|(n, _)| line.len() - line[n + 2..].trim_start().len()),
        )
        .chain(line.match_indices(": ").map(|(n, _)| n + 2))
    {
        let tail = &line[start..];
        let end = tail
            .find(|c: char| c.is_whitespace() || c == ':')
            .unwrap_or(tail.len());
        let token = &tail[..end];
        let code = match token {
            "OK" | "passed" | "accepted" | "succeeded" => "32",
            "CANCELLED" | "UNCHECKED" | "DIAGNOSTIC" | "SCORE" | "cancelled" | "skipped"
            | "unchecked" | "diagnostic" | "no_tests" | "no_iterations" | "scored" => "33",
            "NOT" if tail.starts_with("NOT RUN") => return Some((start, start + 7, "33")),
            "WA"
            | "OUTPUT-REJECTED"
            | "CHECKER-FAILED"
            | "TLE"
            | "OLE"
            | "MLE"
            | "RE"
            | "INFRA"
            | "INTERNAL"
            | "CE"
            | "PE"
            | "IDLE"
            | "build_failed"
            | "infrastructure"
            | "internal_error"
            | "submit_version_mismatch"
            | "submit_failed"
            | "stress_cleanup_failed"
            | "candidate_failure"
            | "judge_failure"
            | "oracle_failure"
            | "validator_failure"
            | "generator_failure"
            | "wall_deadline"
            | "output_budget"
            | "memory_limit"
            | "cpu_time_limit"
            | "signal"
            | "nonzero_exit"
            | "checker_failed"
            | "output_rejected"
            | "wrong_answer"
            | "presentation_error"
            | "session_limit"
            | "idle" => "31",
            _ => {
                // Count summaries: "3/4 passed (...)" or "2 unchecked (...)".
                if start == 0
                    && !token.is_empty()
                    && token.chars().all(|c| c.is_ascii_digit() || c == '/')
                {
                    if let Some(rest) = tail.get(end + 1..) {
                        for (word, code) in [("passed", "32"), ("unchecked", "33")] {
                            if rest
                                .strip_prefix(word)
                                .is_some_and(|suffix| suffix.starts_with(char::is_whitespace))
                            {
                                return Some((end + 1, end + 1 + word.len(), code));
                            }
                        }
                    }
                }
                continue;
            }
        };
        return Some((start, start + end, code));
    }
    None
}

fn paint(line: &str, job: bool, enabled: bool) -> Cow<'_, str> {
    if !enabled {
        return Cow::Borrowed(line);
    }
    if let Some((start, end, code)) = span(line, job) {
        return Cow::Owned(format!(
            "{}\x1b[{code}m{}\x1b[0m{}",
            &line[..start],
            &line[start..end],
            &line[end..]
        ));
    }
    Cow::Borrowed(line)
}

pub fn diagnostic(line: &str) -> Cow<'_, str> {
    paint(line, false, ENABLED.get().copied().unwrap_or(false))
}

/// Format raw usage errors against the same built command as clap's parser.
/// Deferring this until stderr keeps raw message bytes unchanged in JSON.
fn format_clap_error(
    error: clap::Error,
    args: impl IntoIterator<Item = OsString>,
) -> (clap::Error, Option<String>) {
    use clap::error::{ContextKind, ContextValue, ErrorKind};

    let mut command = clap_command();
    // Keep the parser's usage and suggestions, but qualify its help footer
    // with the selected subcommand, including for an unknown flag.
    let parser_context = error.context().next().is_some();
    command.build();
    let matches = command
        .clone()
        .ignore_errors(true)
        .try_get_matches_from(args);
    let mut selected = &mut command;
    let mut is_subcommand = false;
    if let Ok(matches) = &matches {
        let mut matches = matches;
        while let Some((name, child)) = matches.subcommand() {
            selected = selected
                .find_subcommand_mut(name)
                .expect("parsed subcommand belongs to the command tree");
            matches = child;
            is_subcommand = true;
        }
    }
    let bin = selected
        .get_bin_name()
        .unwrap_or(selected.get_name())
        .to_owned();
    let hint = is_subcommand.then(|| format!("{bin} --help"));
    if parser_context {
        return (error.format(&mut command), hint);
    }
    // render_usage alone treats conditional requirements as optional. Use the
    // parser's missing-argument usage, including requirements such as fetch's
    // reference (required unless --history), when the command has any.
    if let Err(missing) = selected.clone().try_get_matches_from([bin]) {
        if missing.kind() == ErrorKind::MissingRequiredArgument {
            if let Some(ContextValue::StyledStr(usage)) = missing.get(ContextKind::Usage) {
                if let Some(usage) = usage.to_string().strip_prefix("Usage: ") {
                    *selected = selected.clone().override_usage(usage.to_owned());
                }
            }
        }
    }
    (error.format(selected), hint)
}

fn render_clap_error(error: &clap::Error, hint: Option<&str>) -> String {
    let rendered = error.render();
    let mut message = if ENABLED.get().copied().unwrap_or(false) {
        rendered.ansi().to_string()
    } else {
        rendered.to_string()
    };
    // clap 4.6 renders a bare --help even for a built subcommand. Qualify only
    // the footer's flag, preserving its styles and any --help in the message.
    if let Some(hint) = hint {
        if let Some(footer) = message.rfind("\nFor more information, try '") {
            if let Some(flag) = message[footer..].find("--help") {
                let start = footer + flag;
                message.replace_range(start..start + "--help".len(), hint);
            }
        }
    }
    message.replacen("error:", "cpf: error:", 1)
}

/// Keep clap's help destinations and rich usage/error styling, and extend its
/// error prefix inside the existing style so the entire prefix is red.
pub fn print_clap_error(error: clap::Error) -> std::io::Result<()> {
    use clap::error::ErrorKind;
    let (error, hint) = format_clap_error(error, std::env::args_os());
    if matches!(
        error.kind(),
        ErrorKind::DisplayHelp
            | ErrorKind::DisplayVersion
            | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    ) {
        return error.print();
    }
    std::io::stderr()
        .lock()
        .write_all(render_clap_error(&error, hint.as_deref()).as_bytes())
}

pub(crate) fn human_line(line: &str, cap: usize) -> Cow<'_, str> {
    paint_bounded(line, cap, ENABLED.get().copied().unwrap_or(false))
}

fn paint_bounded(line: &str, cap: usize, enabled: bool) -> Cow<'_, str> {
    if !enabled || span(line, true).is_none() {
        return Cow::Borrowed(line);
    }
    // Layout, sanitization and queue charging used plain text. Keep SGR bytes
    // inside the transport's byte cap, with complete reset and line feed.
    let mut plain = Cow::Borrowed(line);
    if line.len() + 9 > cap {
        let mut end = cap.saturating_sub(9 + "…\n".len());
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        plain = Cow::Owned(format!("{}…\n", &line[..end]));
    }
    Cow::Owned(paint(&plain, true, true).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_usage_errors_match_clap_context_and_preserve_kind() {
        let kind = clap::error::ErrorKind::InvalidValue;
        let raw = crate::cli::usage_error(kind, "bad target; see --help");
        let legacy: clap::Error = clap::Error::raw(kind, "bad target; see --help");
        assert_eq!(raw.to_string(), legacy.to_string());
        let (actual, hint) = format_clap_error(raw, ["cpf", "fetch", "one"].map(OsString::from));
        let native = clap_command()
            .try_get_matches_from(["cpf", "fetch"])
            .unwrap_err();
        assert_eq!(actual.kind(), kind);
        assert_eq!(actual.exit_code(), 2);
        assert!(actual.use_stderr());
        let actual_usage = actual.to_string();
        let native_usage = native.to_string();
        assert_eq!(
            actual_usage.split_once("Usage:").unwrap().1.lines().next(),
            native_usage.split_once("Usage:").unwrap().1.lines().next(),
        );
        let rendered = render_clap_error(&actual, hint.as_deref());
        assert!(rendered.contains("bad target; see --help"));
        assert!(rendered.contains("For more information, try 'cpf fetch --help'."));
        let (top, hint) = format_clap_error(
            crate::cli::usage_error(kind, "bad invocation"),
            ["cpf"].map(OsString::from),
        );
        assert_eq!(top.kind(), kind);
        assert_eq!(top.exit_code(), 2);
        assert!(top.use_stderr());
        assert!(hint.is_none());
        assert!(top.to_string().contains("Usage: cpf [OPTIONS] [COMMAND]"));
    }

    #[test]
    fn resolution_obeys_choice_terminal_and_environment() {
        for terminal in [false, true] {
            for no_color in [None, Some(OsStr::new("")), Some(OsStr::new("1"))] {
                for term in [None, Some(OsStr::new("xterm")), Some(OsStr::new("dumb"))] {
                    assert!(resolve(Color::Always, terminal, no_color, term));
                    assert!(!resolve(Color::Never, terminal, no_color, term));
                    assert_eq!(
                        resolve(Color::Auto, terminal, no_color, term),
                        terminal
                            && no_color != Some(OsStr::new("1"))
                            && term != Some(OsStr::new("dumb"))
                    );
                }
            }
        }
    }

    #[test]
    fn only_prefixes_and_verdict_tokens_are_styled_after_layout() {
        for (plain, styled) in [
            ("cpf: error: bad", "\x1b[31mcpf: error:\x1b[0m bad"),
            ("cpf: warning: bad", "\x1b[33mcpf: warning:\x1b[0m bad"),
            ("case  WA  differs", "case  \x1b[31mWA\x1b[0m  differs"),
            (
                "1/2 passed (tokens comparison)",
                "1/2 \x1b[32mpassed\x1b[0m (tokens comparison)",
            ),
            (
                "case  NOT RUN  cancelled",
                "case  \x1b[33mNOT RUN\x1b[0m  cancelled",
            ),
            ("WA  wrong answer", "\x1b[31mWA\x1b[0m  wrong answer"),
            (
                "stress: candidate_failure",
                "stress: \x1b[31mcandidate_failure\x1b[0m",
            ),
        ] {
            assert_eq!(paint(plain, true, true), styled);
            assert_eq!(paint(plain, true, false), plain);
        }
    }

    #[test]
    fn sgr_preserves_alignment_and_fits_the_encoded_line_cap() {
        let line = "a       WA  tokens comparison\n";
        let styled = paint_bounded(line, 512, true);
        assert_eq!(styled.replace("\x1b[31m", "").replace("\x1b[0m", ""), line);
        let long = format!("a  WA  {}\n", "é".repeat(252));
        let styled = paint_bounded(&long, 512, true);
        assert!(styled.len() <= 512);
        assert!(styled.ends_with("…\n"));
        assert!(styled.contains("\x1b[31mWA\x1b[0m"));
    }
}
