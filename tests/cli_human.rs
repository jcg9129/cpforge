//! Human presentation guards; documents/events retain their wire vocabulary.
#[allow(dead_code)]
mod storage_support;
use std::{fs, process::Command};
use storage_support::Directory;

fn run(root: &std::path::Path, args: &[&str], expected: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_cpf"))
        .current_dir(root)
        .env("HOME", root.join("user"))
        .env("USERPROFILE", root.join("user"))
        .env("XDG_CONFIG_HOME", root.join("user"))
        .env("APPDATA", root.join("user"))
        .env("NO_COLOR", "1")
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
        "schema=1\ndefault_language='cpp'\n[languages.cpp.submit]\nargv=['cpf-w8d-missing-tool']\n",
    )
    .unwrap();
    let text = run(root, &["--problem", "sum", "submit-prep", "--no-test"], 7);
    assert!(text.contains("not found on PATH"), "{text}");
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
    let text = run(root, &["--problem", "sum", "test", "--case", "custom-1"], 8);
    assert!(
        text.contains("test custom-1: input file problems/sum/tests/custom-1.in is missing"),
        "{text}"
    );
    assert!(text.contains("cpf test disable custom-1"), "{text}");
    guard(&text);
    fs::write(root.join("problems/sum/tests/custom-1.in"), "1\n").unwrap();
    fs::remove_file(root.join("problems/sum/main.cpp")).unwrap();
    let text = run(root, &["--problem", "sum", "test", "--case", "custom-1"], 8);
    assert!(
        text.contains("source file problems/sum/main.cpp is missing; restore it"),
        "{text}"
    );
    guard(&text);
}
