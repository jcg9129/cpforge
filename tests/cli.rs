use std::process::{Command, Output};

fn cpf(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cpf"))
        .args(args)
        .output()
        .expect("cpf should launch")
}

#[test]
fn unknown_flags_keep_real_suggestions_and_name_the_subcommand_help() {
    for flag in ["--verbos", "--jsonn"] {
        let output = cpf(&["--color", "never", "test", flag]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(text.contains("'cpf test --help'"), "{text}");
        if flag == "--jsonn" {
            assert!(text.contains("similar argument exists: '--json'"), "{text}");
        }
        // cpf has no --verbose flag to suggest for --verbos.
        assert!(
            !text.contains("similar argument exists: '--verbose'"),
            "{text}"
        );
    }
}

#[test]
fn help_succeeds() {
    for flag in ["--help", "-h"] {
        let output = cpf(&[flag]);
        assert_eq!(output.status.code(), Some(0));
        assert!(String::from_utf8_lossy(&output.stdout).contains("cpf"));
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn version_matches_package() {
    let output = cpf(&["--version"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        concat!("cpf ", env!("CARGO_PKG_VERSION"))
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn missing_command_prints_help_to_stderr() {
    let output = cpf(&[]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Usage: cpf"));
    assert!(stderr.contains("--help"));
}

#[test]
fn unknown_flag_is_a_usage_error() {
    let output = cpf(&["--unknown"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.starts_with("cpf: error: "));
    assert!(stderr.contains("--unknown"));
}

#[test]
fn color_policies_are_accepted_but_still_require_a_command() {
    for color in ["auto", "always", "never"] {
        let output = cpf(&["--color", color]);
        assert_eq!(output.status.code(), Some(2));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("Usage:"));
        assert!(stderr.contains("cpf"));
        assert_eq!(stderr.contains('\x1b'), color == "always");
    }
}

#[test]
fn invalid_color_is_a_usage_error() {
    let output = cpf(&["--color", "invalid"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid value"));
}

#[test]
fn playback_modifiers_and_catalog_conflicts_are_usage_errors_before_workspace_lookup() {
    let selector = "00000000000000000-0000000000000000/a";
    for args in [
        &["test", "--eager"][..],
        &["stress", "--eager"][..],
        &["stress", "--replay-binaries"][..],
        &["test", "--replay-transcript", selector, "ls"][..],
        &["test", "--replay-transcript", selector, "--case", "a"][..],
        &[
            "test",
            "--replay-transcript",
            selector,
            "--replay-binaries",
            "--profile",
            "fast",
        ][..],
    ] {
        let output = cpf(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn application_usage_errors_show_the_invoked_subcommand() {
    use clap::CommandFactory;

    let mut command = cpforge::cli::Cli::command();
    command.build();
    for (args, path, message) in [
        (
            vec!["fetch", "one", "two"],
            vec!["fetch"],
            "fetch requires exactly one target",
        ),
        (
            vec![
                "test",
                "--rerun",
                "20260101000000000-0123456789abcdef",
                "--case",
                "a",
                "--case",
                "a",
            ],
            vec!["test"],
            "duplicate --case",
        ),
        (
            vec!["--problem", "x", "switch", "y"],
            vec!["switch"],
            "--problem cannot be used with switch",
        ),
        (
            vec!["--problem", "x", "status", "--all"],
            vec!["status"],
            "--problem cannot be combined",
        ),
        (
            vec!["--problem", "x", "fetch", "one"],
            vec!["fetch"],
            "--problem cannot be used with this command",
        ),
        (
            vec!["test", "add", "--input", "-", "--answer", "-"],
            vec!["test", "add"],
            "--input and --answer cannot both read stdin",
        ),
        (
            vec!["stress", "--replay-binaries"],
            vec!["stress"],
            "use valueless --replay-binaries",
        ),
        (
            vec!["switch"],
            vec!["switch"],
            "cpf switch needs a problem reference",
        ),
    ] {
        let output = cpf(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut selected = &command;
        for name in &path {
            selected = selected.find_subcommand(name).unwrap();
        }
        let bin = selected.get_bin_name().unwrap_or(selected.get_name());
        let missing = selected.clone().try_get_matches_from([bin]);
        let usage = match missing {
            Err(error) if error.kind() == clap::error::ErrorKind::MissingRequiredArgument => error
                .get(clap::error::ContextKind::Usage)
                .unwrap()
                .to_string(),
            _ => selected.clone().render_usage().to_string(),
        };
        assert!(stderr.contains(message), "{args:?}: {stderr}");
        assert!(stderr.contains(&usage), "expected {usage:?}: {stderr}");
        assert!(
            stderr.contains(&format!(
                "For more information, try 'cpf {} --help'.",
                path.join(" ")
            )),
            "{stderr}"
        );
        assert!(
            !stderr.contains("Usage: cpf [OPTIONS] [COMMAND]"),
            "{stderr}"
        );
    }
}

#[test]
fn usage_errors_keep_machine_output_and_raw_messages() {
    use cpforge::{error::FailureClass, report::wire};

    let output = cpf(&["fetch", "one", "two", "--json"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    // This is the pre-change raw-error representation used by JSON consumers.
    let legacy = cpforge::error::Error::from(clap::Error::raw(
        clap::error::ErrorKind::InvalidValue,
        "fetch requires exactly one target",
    ))
    .to_string();
    let mut expected = wire::encode_error(&wire::ErrorDocument {
        platform: cpforge::transport::platform(),
        command: "fetch".into(),
        class: FailureClass::Usage,
        exit: 2,
        error: wire::DocumentError {
            kind: "usage",
            message: legacy.clone(),
            path: None,
        },
        diagnostics: Vec::new(),
        diagnostics_dropped: 0,
    })
    .unwrap();
    expected.push(b'\n');
    assert_eq!(output.stdout, expected);
    assert_eq!(output.stderr, format!("cpf: error: {legacy}\n").as_bytes());

    for args in [
        vec![
            "test",
            "--rerun",
            "20260101000000000-0123456789abcdef",
            "--case",
            "a",
            "--case",
            "a",
            "--json",
        ],
        vec![
            "test",
            "--jobs",
            "2",
            "--replay-transcript",
            "20260101000000000-0123456789abcdef/a",
            "--json",
        ],
    ] {
        let output = cpf(&args);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!("Usage: cpf {} ", args[0])),
            "{stderr}"
        );
        assert!(
            stderr.contains(&format!("'cpf {} --help'", args[0])),
            "{stderr}"
        );
    }
}
