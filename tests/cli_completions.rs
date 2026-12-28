//! The real callbacks used by the pinned clap_complete shell registrations.
mod completion_support;
use completion_support::{Directory, SNAPSHOT, archived, workspace, write};
use std::process::{Command, Output};

fn command(dir: &Directory, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cpf"));
    cmd.current_dir(&dir.0)
        .args(args)
        .env("HOME", dir.path("user"))
        .env("USERPROFILE", dir.path("user"))
        .env("XDG_CONFIG_HOME", dir.path("user"))
        .env("APPDATA", dir.path("user"))
        .env_remove("COMPLETE")
        .env_remove("CPF_HOOK_DEPTH")
        .env_remove("CPF_STORAGE_CRASH_AT")
        .env_remove("CPF_STORAGE_PAUSE_AT");
    cmd
}

fn success(output: Output) -> String {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn complete(dir: &Directory, shell: &str, words: &[&str]) -> String {
    let mut cmd = command(dir, &["--"]);
    cmd.args(words).env("COMPLETE", shell);
    match shell {
        "bash" => {
            cmd.env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string())
                .env("_CLAP_COMPLETE_COMP_TYPE", "9")
                .env("_CLAP_COMPLETE_SPACE", "false")
                .env("_CLAP_IFS", "\n");
        }
        "zsh" => {
            cmd.env("_CLAP_COMPLETE_INDEX", (words.len() - 1).to_string())
                .env("_CLAP_IFS", "\n");
        }
        "fish" => {}
        _ => unreachable!(),
    }
    success(cmd.output().unwrap())
}

fn has(output: &str, shell: &str, candidate: &str) -> bool {
    output.lines().any(|line| match shell {
        "bash" => line == candidate,
        "fish" => line.split('\t').next() == Some(candidate),
        "zsh" => line.starts_with(&format!(
            "{}:",
            candidate.replace('\\', "\\\\").replace(':', "\\:")
        )),
        _ => false,
    })
}

#[test]
fn each_shell_completes_commands_flags_and_workspace_values() {
    let dir = workspace();
    for shell in ["bash", "zsh", "fish"] {
        let output = complete(&dir, shell, &["cpf", "sw"]);
        assert!(has(&output, shell, "switch"), "{shell}: {output}");
        let output = complete(&dir, shell, &["cpf", "test", "--pro"]);
        assert!(has(&output, shell, "--profile"), "{shell}: {output}");
        for words in [vec!["cpf", "switch", ""], vec!["cpf", "--problem", ""]] {
            let output = complete(&dir, shell, &words);
            for name in ["alpha", "local:alpha", "atcoder-abc300_a", "round/A"] {
                assert!(has(&output, shell, name), "{shell}: {words:?}: {output}");
            }
            if shell != "bash" {
                assert!(output.contains("Alpha title"), "{output}");
            }
        }
        let output = complete(&dir, shell, &["cpf", "switch", "al"]);
        assert!(
            has(&output, shell, "alpha") && !has(&output, shell, "round/A"),
            "{output}"
        );
        let output = complete(&dir, shell, &["cpf", "tag", "alpha", ""]);
        for tag in ["dp", "graphs", "math"] {
            assert!(has(&output, shell, tag), "{shell}: {output}");
        }
        let output = complete(&dir, shell, &["cpf", "test", "--profile", ""]);
        for profile in ["quick", "user-profile"] {
            assert!(has(&output, shell, profile), "{shell}: {output}");
        }
        assert!(!has(&output, shell, "python-only"), "{output}");
        for words in [
            vec!["cpf", "test", "--case", ""],
            vec!["cpf", "test", "disable", ""],
        ] {
            let output = complete(&dir, shell, &words);
            assert!(has(&output, shell, "sample-1"), "{shell}: {output}");
        }
        for words in [
            vec!["cpf", "tabs", "go", ""],
            vec!["cpf", "tabs", "move", "1", ""],
            vec!["cpf", "tabs", "rm", ""],
        ] {
            let output = complete(&dir, shell, &words);
            for n in ["1", "2"] {
                assert!(has(&output, shell, n), "{shell}: {output}");
            }
        }
        let output = complete(&dir, shell, &["cpf", "tabs", "add", "--contest", ""]);
        assert!(
            has(&output, shell, "round") && !has(&output, shell, "alpha"),
            "{shell}: {output}"
        );
        let output = complete(&dir, shell, &["cpf", "config", "show", "ui."]);
        for key in ["ui.keys", "ui.theme"] {
            assert!(has(&output, shell, key), "{shell}: {output}");
        }
    }
}

#[test]
fn registrations_match_complete_env_and_normal_parsing_is_unchanged() {
    let dir = Directory::new();
    for shell in ["bash", "zsh", "fish"] {
        let script = success(command(&dir, &["completions", shell]).output().unwrap());
        assert!(
            script.contains("cpf") && script.contains("COMPLETE"),
            "{script}"
        );
        let env_script = success(command(&dir, &[]).env("COMPLETE", shell).output().unwrap());
        assert_eq!(script, env_script);
    }
    let output = command(&dir, &["completions", "powershell"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Usage:"));
    assert!(
        success(command(&dir, &["--version"]).output().unwrap()).starts_with("cpforge 0.8.0")
            || success(command(&dir, &["--version"]).output().unwrap()).starts_with("cpf 0.8.0")
    );
    let dir = workspace();
    let before = command(&dir, &["--color", "never", "ls"]).output().unwrap();
    assert!(before.status.success(), "{before:?}");
    let after = command(&dir, &["ls", "--color", "never"]).output().unwrap();
    assert_eq!(before.stdout, after.stdout);
    assert_eq!(before.stderr, after.stderr);
    for disabled in ["", "0"] {
        let output = command(&dir, &["--version"])
            .env("COMPLETE", disabled)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("0.8.0"));
    }
    assert!(success(command(&dir, &["--help"]).output().unwrap()).contains("completions"));
}

#[test]
fn callbacks_are_silent_outside_and_on_malformed_records_and_do_not_write() {
    let outside = Directory::new();
    for shell in ["bash", "zsh", "fish"] {
        assert!(complete(&outside, shell, &["cpf", "switch", ""]).is_empty());
        assert!(complete(&outside, shell, &["cpf", "test", "--profile", ""]).is_empty());
    }
    let dir = workspace();
    write(&dir.0, "problems/broken/problem.toml", "schema=[");
    write(&dir.0, ".cpforge/tabs.toml", "version=[");
    for shell in ["bash", "zsh", "fish"] {
        assert!(complete(&dir, shell, &["cpf", "switch", "broken"]).is_empty());
        assert!(complete(&dir, shell, &["cpf", "tabs", "go", ""]).is_empty());
    }
    write(&dir.0, "cpforge.toml", "schema=[");
    for shell in ["bash", "zsh", "fish"] {
        assert!(complete(&dir, shell, &["cpf", "test", "--profile", ""]).is_empty());
    }
    assert!(!dir.path(".cpforge/lock").exists());
    assert!(!dir.path(".cpforge/runs").exists());
    // An unsupported completion request is also silent and successful.
    let output = command(&outside, &["--", "cpf", "switch", ""])
        .env("COMPLETE", "unknown-shell")
        .output()
        .unwrap();
    assert!(success(output).is_empty());
}

#[test]
fn archive_paths_with_spaces_remain_one_candidate_for_each_shell() {
    let dir = workspace();
    let path = archived(&dir);
    for shell in ["bash", "zsh", "fish"] {
        let output = complete(&dir, shell, &["cpf", "restore", &path]);
        assert!(has(&output, shell, &path), "{shell}: {output}");
        let output = complete(&dir, shell, &["cpf", "restore", "p-"]);
        assert!(has(&output, shell, SNAPSHOT), "{shell}: {output}");
        assert!(!complete(&dir, shell, &["cpf", "switch", ""]).contains("retired"));
    }
}

#[cfg(unix)]
#[test]
fn installed_shells_can_source_the_registration() {
    use std::io::Write;
    use std::process::Stdio;
    let dir = workspace();
    let archive_path = archived(&dir);
    for (shell, args) in [
        (
            "bash",
            vec![
                "--noprofile",
                "--norc",
                "-c",
                "source /dev/stdin; COMP_WORDS=(cpf switch al); COMP_CWORD=2; COMP_TYPE=9; _clap_complete_cpf cpf al switch; [[ ${COMPREPLY[0]} == alpha ]] || exit 1; COMP_WORDS=(cpf restore \"$ARCHIVE_PATH\"); _clap_complete_cpf cpf \"$ARCHIVE_PATH\" restore; [[ ${#COMPREPLY[@]} == 1 && ${COMPREPLY[0]} == \"$ARCHIVE_PATH\" ]]",
            ],
        ),
        (
            "zsh",
            vec![
                "-f",
                "-c",
                "autoload -Uz compinit; compinit -D; source /dev/stdin; whence _clap_dynamic_completer_cpf >/dev/null",
            ],
        ),
        (
            "fish",
            vec![
                "--no-config",
                "-c",
                "source /dev/stdin; complete -C 'cpf switch al' | string match -q 'alpha*'",
            ],
        ),
    ] {
        let script = success(command(&dir, &["completions", shell]).output().unwrap());
        let bin_dir = std::path::Path::new(env!("CARGO_BIN_EXE_cpf"))
            .parent()
            .unwrap();
        let path = std::env::join_paths(std::iter::once(bin_dir.to_owned()).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        let child = Command::new(shell)
            .args(args)
            .current_dir(&dir.0)
            .env("PATH", path)
            .env("ARCHIVE_PATH", &archive_path)
            .env("HOME", dir.path("user"))
            .env("XDG_CONFIG_HOME", dir.path("user"))
            .env_remove("COMPLETE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => panic!("{shell}: {error}"),
        };
        child
            .stdin
            .take()
            .unwrap()
            .write_all(script.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{shell}: {output:?}");
    }
}
