//! Terminal admission stays ahead of the process supervisor and workspace I/O.
use std::process::{Command, Stdio};

#[test]
fn ui_without_terminal_is_a_usage_error_and_keeps_stdout_empty() {
    let output = Command::new(env!("CARGO_BIN_EXE_cpf"))
        .arg("ui")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    #[cfg(feature = "ui")]
    assert!(String::from_utf8_lossy(&output.stderr).contains("stdin and stderr"));
    #[cfg(not(feature = "ui"))]
    assert!(String::from_utf8_lossy(&output.stderr).contains("unrecognized subcommand"));
}

#[test]
fn ui_command_availability_follows_the_feature() {
    let output = Command::new(env!("CARGO_BIN_EXE_cpf"))
        .args(["ui", "--help"])
        .output()
        .unwrap();
    #[cfg(feature = "ui")]
    {
        assert!(output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .contains("Open the full-screen terminal interface")
        );
    }
    #[cfg(not(feature = "ui"))]
    assert_eq!(output.status.code(), Some(2));
}
