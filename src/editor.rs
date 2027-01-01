//! Shared foreground editor boundary, independent of the terminal UI.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

/// Resolve only the editor variables; whitespace splitting never invokes a shell.
pub(crate) fn editor_argv(
    visual: Option<&str>,
    editor: Option<&str>,
    windows: bool,
) -> Vec<OsString> {
    visual
        .filter(|s| !s.trim().is_empty())
        .or_else(|| editor.filter(|s| !s.trim().is_empty()))
        .unwrap_or(if windows { "notepad" } else { "vi" })
        .split_whitespace()
        .map(OsString::from)
        .collect()
}

/// Inherit the foreground terminal and wait for this one editor child. CLI
/// callers preserve their cwd; the UI supplies its invocation directory after
/// restoring the terminal. No supervisor or process group is created here.
pub(crate) fn run(
    paths: impl IntoIterator<Item = impl AsRef<OsStr>>,
    cwd: Option<&Path>,
) -> io::Result<ExitStatus> {
    let visual = std::env::var("VISUAL").ok();
    let editor = std::env::var("EDITOR").ok();
    let argv = editor_argv(visual.as_deref(), editor.as_deref(), cfg!(windows));
    let mut command = Command::new(&argv[0]);
    command.args(&argv[1..]).args(paths);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
        #[cfg(unix)]
        command.env("PWD", std::path::absolute(cwd)?);
    }
    command
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                if error.kind() == io::ErrorKind::NotFound {
                    format!(
                        "no editor found: {:?} is not installed; set $VISUAL or $EDITOR",
                        argv[0]
                    )
                } else {
                    format!("editor {}: {error}", argv[0].to_string_lossy())
                },
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_priority_fallback_arguments_and_literal_shell_characters() {
        for (visual, editor, windows, expected) in [
            (Some("code -w"), Some("ignored"), false, vec!["code", "-w"]),
            (Some("  \t"), Some("vim -f"), false, vec!["vim", "-f"]),
            (Some(""), Some(""), false, vec!["vi"]),
            (Some(" \t"), Some(" \n"), false, vec!["vi"]),
            (None, None, false, vec!["vi"]),
            (None, Some(" \t"), true, vec!["notepad"]),
            (None, None, true, vec!["notepad"]),
            (
                Some("editor ; echo"),
                None,
                false,
                vec!["editor", ";", "echo"],
            ),
        ] {
            assert_eq!(
                editor_argv(visual, editor, windows),
                expected.into_iter().map(OsString::from).collect::<Vec<_>>()
            );
        }
    }
}
