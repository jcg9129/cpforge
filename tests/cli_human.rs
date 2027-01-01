//! Human presentation guards; documents/events retain their wire vocabulary.
#[allow(dead_code)]
mod storage_support;
use std::{fs, process::Command};
use storage_support::Directory;

fn run(root: &std::path::Path, args: &[&str], expected: i32) -> String {
    run_env(root, args, expected, &[])
}
fn run_env(root: &std::path::Path, args: &[&str], expected: i32, env: &[(&str, &str)]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_cpf"))
        .current_dir(root)
        .env("HOME", root.join("user"))
        .env("USERPROFILE", root.join("user"))
        .env("XDG_CONFIG_HOME", root.join("user"))
        .env("APPDATA", root.join("user"))
        .env("NO_COLOR", "1")
        .envs(env.iter().copied())
        .args(args)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(expected), "{args:?}: {text}");
    text
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn failed_preparations_keep_wire_words_in_documents_only() {
    let dir = Directory::new();
    let root = &dir.0;
    fs::create_dir_all(root.join(".cpforge")).unwrap();
    fs::create_dir_all(root.join("problems/p/tests")).unwrap();
    fs::create_dir_all(root.join("user")).unwrap();
    fs::write(
        root.join(".cpforge/job-seq"),
        "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
    )
    .unwrap();
    let program = toml_edit::Value::from(cpf_fixture::harness::fixture_path().to_str().unwrap());
    fs::write(root.join("cpforge.toml"), format!("schema=1\ndefault_language='python'\n[languages.python.submit]\nargv=[{program},'distill','-o','{{submit_file}}','{{solution_sources}}']\n")).unwrap();
    fs::write(
        root.join("problems/p/problem.toml"),
        "schema=1\n[problem]\nid='local:p'\n[config]\nlanguage='python'\n",
    )
    .unwrap();
    fs::write(root.join("problems/p/main.py"), "print(0)\n").unwrap();
    let args = ["--problem", "p", "submit-prep"];
    let text = run_env(root, &args, 3, &[("CPF_DISTILL_MODE", "exit")]);
    assert!(
        text.contains("not published: the submission tool exited with code 2"),
        "{text}"
    );
    guard(&text);
    let text = run(root, &args, 4);
    assert!(
        text.contains("there are no tests to check the prepared file"),
        "{text}"
    );
    guard(&text);
    fs::write(root.join("problems/p/tests.toml"), "schema=1\n[[test]]\nid='custom-1'\ninput='tests/custom-1.in'\nanswer='tests/custom-1.ans'\norigin='custom'\nenabled=true\n").unwrap();
    fs::write(root.join("problems/p/tests/custom-1.in"), "1\n").unwrap();
    fs::write(root.join("problems/p/tests/custom-1.ans"), "1\n").unwrap();
    let text = run(root, &args, 1);
    assert!(text.contains("failed test custom-1 (WA"), "{text}");
    assert!(
        !text.lines().any(|line| line.starts_with("path:")),
        "{text}"
    );
    guard(&text);
    let text = run(root, &["status", "p"], 0);
    guard(&text);
}
fn guard(text: &str) {
    // Config keys, placeholders and runnable config snippets are deliberate user syntax.
    let text = text
        .replace("default_language", "language")
        .replace("generator = {...}", "generator command")
        .replace(
            "version = { argv = [...], expect = \"...\" }",
            "version settings",
        );
    for forbidden in ["{ ", "Some(", "None", "Exited {"] {
        assert!(!text.contains(forbidden), "{forbidden:?}: {text}");
    }
    let units = regex::Regex::new(r"\b[0-9]+(?:\.[0-9]+)?\s*(?:ns|us)\b").unwrap();
    assert!(!units.is_match(&text), "raw duration: {text}");
    let token = regex::Regex::new(r"\b[a-z]+(?:_[a-z]+)+\b").unwrap();
    assert!(!token.is_match(&text), "wire token in: {text}");
}
#[test]
fn everyday_human_output_has_no_wire_tokens_or_debug_values() {
    let dir = Directory::new();
    let root = &dir.0;
    fs::create_dir_all(root.join("problems/sum/tests")).unwrap();
    fs::create_dir_all(root.join(".cpforge")).unwrap();
    fs::write(
        root.join(".cpforge/job-seq"),
        "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
    )
    .unwrap();
    let archive_dir = Directory::new();
    fs::create_dir_all(root.join("user")).unwrap();
    fs::write(
        root.join("cpforge.toml"),
        "schema=1\ndefault_language='cpp'\n",
    )
    .unwrap();
    fs::write(
        root.join("problems/sum/problem.toml"),
        "schema=1\n[problem]\nid='local:sum'\n[config]\nlanguage='cpp'\n",
    )
    .unwrap();
    fs::write(root.join("problems/sum/main.cpp"), "int main() {}\n").unwrap();
    let archive = archive_dir.0.clone();
    let archive = archive.to_str().unwrap();
    for (args, exit, expected) in [
        (vec!["status", "sum"], 0, "never tested"),
        (
            vec!["archive", "sum", "--to", archive],
            0,
            "Apply with: cpf archive",
        ),
        (vec!["clean"], 0, "run cpf clean --apply"),
        (
            vec!["archive", "missing"],
            8,
            "to archive a contest use contest:missing",
        ),
        (
            vec!["fetch", "missing", "--offline"],
            8,
            "not a URL or an existing problem",
        ),
        (
            vec!["--problem", "sum", "config", "check"],
            0,
            "configuration: valid",
        ),
        (
            vec!["--problem", "sum", "stress", "--iterations", "1"],
            7,
            "stress needs a generator",
        ),
        (
            vec!["--problem", "sum", "submit-prep", "--path"],
            8,
            "no submission yet; run cpf submit-prep",
        ),
        (
            vec!["--problem", "sum", "doctor"],
            0,
            "doctor: configuration valid",
        ),
    ] {
        let text = run(root, &args, exit);
        assert!(text.contains(expected), "{args:?}: {text}");
        guard(&text);
        // --to requires an absolute path; the copyable apply command preserves it.
        assert!(
            !text
                .lines()
                .filter(|line| !line.starts_with("Apply with:"))
                .any(|line| line.contains(&root.display().to_string())),
            "workspace path leaked: {text}"
        );
    }
    guard(&run(root, &["doctor"], 0));
    guard(&run(&archive_dir.0, &["doctor"], 0));
    fs::write(
        root.join("cpforge.toml"),
        "schema=1\ndefault_language=123\n",
    )
    .unwrap();
    let text = run(root, &["--problem", "sum", "config", "check"], 7);
    assert!(text.contains("cpforge.toml:"), "{text}");
    assert!(!text.contains("cpf: error: error:"), "{text}");
    assert!(!text.contains(&root.display().to_string()), "{text}");
    guard(&text);
    fs::write(
        root.join("cpforge.toml"),
        "schema=1\ndefault_language='cpp'\n[languages.cpp.submit]\nargv=['cpf-w8d-missing-tool']\n",
    )
    .unwrap();
    let (exit, expected) = if cfg!(windows) {
        (10, "submit-prep stage mode is unsupported on Windows")
    } else {
        (7, "not found on PATH")
    };
    let text = run(
        root,
        &["--problem", "sum", "submit-prep", "--no-test"],
        exit,
    );
    assert!(text.contains(expected), "{text}");
    guard(&text);
    let text = run(root, &["--problem", "sum", "doctor"], 0);
    assert_eq!(
        text.matches("submission tool version is not checked")
            .count(),
        1,
        "{text}"
    );
    assert!(text.contains("under [languages.cpp.submit]"), "{text}");
    guard(&text);
    fs::write(
        root.join("cpforge.toml"),
        "schema=1\ndefault_language='cpp'\n",
    )
    .unwrap();
    fs::write(root.join("input"), "1\n").unwrap();
    fs::write(root.join("answer"), "1\n").unwrap();
    run(
        root,
        &[
            "--problem",
            "sum",
            "test",
            "add",
            "--input",
            "input",
            "--answer",
            "answer",
        ],
        0,
    );
    let text = run(root, &["--problem", "sum", "test", "disable", "typo"], 8);
    assert!(text.contains("no test \"typo\"; tests: custom-1"), "{text}");
    guard(&text);
    fs::remove_file(root.join("problems/sum/tests/custom-1.in")).unwrap();
    // Windows refuses execution during planning, before opening test/source files.
    let exit = if cfg!(windows) { 10 } else { 8 };
    let text = run(
        root,
        &["--problem", "sum", "test", "--case", "custom-1"],
        exit,
    );
    if cfg!(windows) {
        assert!(text.contains("unsupported platform"), "{text}");
    } else {
        assert!(
            text.contains(&format!(
                "test custom-1: input file {} is missing",
                std::path::Path::new("problems")
                    .join("sum")
                    .join("tests")
                    .join("custom-1.in")
                    .display()
            )),
            "{text}"
        );
        assert!(text.contains("cpf test disable custom-1"), "{text}");
    }
    guard(&text);
    fs::write(root.join("problems/sum/tests/custom-1.in"), "1\n").unwrap();
    let text = run(
        root,
        &[
            "archive",
            "sum",
            "--to",
            archive,
            "--cleanup",
            "keep",
            "--apply",
        ],
        0,
    );
    assert!(text.contains("Archived local:sum"), "{text}");
    guard(&text);
    let snapshot = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("snapshot: "))
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let args = ["restore", snapshot, "--into", "restored-sum"];
    let restored = run(root, &args, 0);
    assert!(
        restored.contains("Restored local:restored-sum"),
        "{restored}"
    );
    guard(&restored);
    let restored = run(root, &args, 0);
    assert!(
        restored.contains("already restored; nothing changed"),
        "{restored}"
    );
    guard(&restored);
    fs::remove_file(root.join("problems/sum/main.cpp")).unwrap();
    let text = run(
        root,
        &["--problem", "sum", "test", "--case", "custom-1"],
        exit,
    );
    if cfg!(windows) {
        assert!(text.contains("unsupported platform"), "{text}");
    } else {
        assert!(
            text.contains(&format!(
                "source file {} is missing; restore it",
                std::path::Path::new("problems")
                    .join("sum")
                    .join("main.cpp")
                    .display()
            )),
            "{text}"
        );
    }
    guard(&text);
}
