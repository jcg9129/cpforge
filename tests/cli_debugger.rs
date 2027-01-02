//! Foreground debugger contract: real builds, input selection and debugger status.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use clap::Parser;
use cpforge::cli::Cli;
use serde_json::Value;

struct Workspace(PathBuf);
impl Workspace {
    fn new(language: &str) -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "debugger-{}",
                cpforge::build::BuildId::generate().unwrap()
            ));
        fs::create_dir_all(&path).unwrap();
        let w = Self(fs::canonicalize(path).unwrap());
        w.write(
            "cpforge.toml",
            "schema=1\n[run]\ndeadline_s='1ms'\n[retention]\nkeep_jobs=1\n",
        );
        if cfg!(target_os = "linux") {
            w.write("cpforge.toml", "schema=1\n[run]\ndeadline_s='1ms'\n[run.limits]\naddress_space='1MiB'\ncpu_time=1\n[retention]\nkeep_jobs=1\n");
        }
        w.write("user.toml", "schema=1\n");
        w.problem(language, "batch");
        w.write("problems/a/main.cpp", "#include <iostream>\nint main() {\n  int value = 41;\n  std::cin >> value;\n  std::cout << value + 1 << '\\n';\n}\n");
        w.write(
            "problems/a/main.py",
            "value = int(input())\nprint(value + 1)\n",
        );
        w.write("problems/a/tests/sample-1.in", "41\n");
        w.write("problems/a/tests.toml", "schema=1\n[[test]]\nid='sample-1'\ninput='tests/sample-1.in'\norigin='sample'\nenabled=false\n");
        w.write("input with spaces.in", "99\n");
        w
    }
    fn problem(&self, language: &str, kind: &str) {
        self.write("problems/a/problem.toml", &format!("schema=1\n[problem]\nid='local:a'\nkind='{kind}'\n[config]\nlanguage='{language}'\n"));
    }
    fn write(&self, path: &str, content: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&self.0)
            .arg("--config")
            .arg(self.0.join("user.toml"))
            .args(["--problem", "a"])
            .args(args)
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
    fn run(&self, args: &[&str], stdin: &str, code: i32) -> Output {
        let mut child = self.command(args).spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        output
    }
    fn config_argv(&self, section: &str, argv: &[String]) {
        let array: toml_edit::Array = argv.iter().map(String::as_str).collect();
        self.write(
            "user.toml",
            &format!("schema=1\n[{section}]\nargv={array}\n"),
        );
    }
    fn capture(&self, with_input: bool, code: i32) {
        self.write("capture.py", &format!("import json, pathlib, sys, time\ntime.sleep(.08)\nartifact = pathlib.Path(sys.argv[1])\nassert artifact.is_file()\nprint(json.dumps(dict(argv=sys.argv[1:], content=pathlib.Path(sys.argv[2]).read_text() if len(sys.argv)>2 else None, exists=artifact.exists())))\nraise SystemExit({code})\n"));
        let mut args = vec![
            python().into(),
            self.0.join("capture.py").display().to_string(),
            "{artifact}".into(),
        ];
        if with_input {
            args.push("{input}".into());
        }
        self.config_argv("debugger", &args);
    }
    fn assert_clean(&self) {
        let directory = self.0.join(".cpforge/debugger");
        if directory.exists() {
            assert_eq!(fs::read_dir(directory).unwrap().count(), 0);
        }
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn python() -> &'static str {
    if cfg!(windows) { "python" } else { "python3" }
}
fn installed(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}
fn compiler() -> bool {
    if installed("g++") {
        true
    } else {
        eprintln!("SKIP: g++ is not installed");
        false
    }
}
fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn input_flags_conflict_and_debugger_has_no_judge_or_deadline_options() {
    for args in [
        vec!["debug", "--case", "a", "--input", "x"],
        vec!["debug", "--case", "a", "--stress-failure"],
        vec!["debug", "--input", "x", "--stress-failure"],
        vec!["debug", "--deadline", "1s"],
        vec!["debug", "--judge-limits", "on"],
        vec!["debug", "--debugger", "missing"],
    ] {
        assert!(Cli::try_parse_from(std::iter::once("cpf").chain(args)).is_err());
    }
}

#[test]
fn case_input_terminal_and_exit_status_without_limits_or_retention() {
    if !compiler() {
        return;
    }
    let w = Workspace::new("cpp");
    w.capture(true, 37);
    let output = w.run(&["debug", "--case", "sample-1"], "", 37);
    assert_eq!(json(&output)["content"], "41\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Debugging a with sample-1 as input. Set breakpoints (b main.cpp:14), then run (r). Quit with q."));
    w.assert_clean();
    let output = w.run(
        &["debug", "--input", "input with spaces.in", "--no-cache"],
        "",
        37,
    );
    assert_eq!(json(&output)["content"], "99\n");
    w.capture(false, 0);
    let output = w.run(&["debug"], "", 0);
    assert_eq!(json(&output)["content"], Value::Null);
    assert!(String::from_utf8_lossy(&output.stderr).contains("with terminal as input"));
    w.assert_clean();
}

#[test]
fn selection_refusals_missing_debugger_and_compile_failure() {
    let w = Workspace::new("python");
    w.run(&["debug", "--case", "missing"], "", 7);
    w.run(&["debug", "--input", "missing"], "", 7);
    let output = w.run(&["debug", "--submission"], "", 8);
    assert!(String::from_utf8_lossy(&output.stderr).contains("no submission yet"));
    let output = w.run(&["debug", "--stress-failure"], "", 7);
    assert!(String::from_utf8_lossy(&output.stderr).contains("no saved stress counterexample"));
    w.problem("python", "interactive");
    let output = w.run(&["debug"], "", 7);
    assert!(String::from_utf8_lossy(&output.stderr).contains("interactive problems"));
    w.problem("java", "batch");
    let output = w.run(&["debug"], "", 7);
    assert!(String::from_utf8_lossy(&output.stderr).contains("C++ (cpp) and Python (python)"));
    w.write(
        "problems/a/problem.toml",
        "schema=1\n[problem]\nid='local:a'\n[config]\nlanguage='cpp'\nsources=[]\n",
    );
    let output = w.run(&["debug"], "", 7);
    assert!(String::from_utf8_lossy(&output.stderr).contains("no solution source files to debug"));
    w.problem("python", "batch");
    w.config_argv(
        "debugger",
        &["cpf-missing-debugger-tool".into(), "{artifact}".into()],
    );
    let output = w.run(&["debug"], "", 10);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cpf-missing-debugger-tool") && stderr.contains("install"));
    w.assert_clean();
    if compiler() {
        w.problem("cpp", "batch");
        w.capture(false, 0);
        w.write("problems/a/main.cpp", "this does not compile\n");
        let output = w.run(&["debug"], "", 3);
        assert!(output.stdout.is_empty());
        w.assert_clean();
    }
}

#[test]
fn python_pdb_keeps_commands_on_terminal_and_file_on_program_stdin() {
    let w = Workspace::new("python");
    let output = w.run(
        &["debug", "--case", "sample-1"],
        "b 2\nc\np value\nc\nq\n",
        0,
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("41") && text.contains("42"), "{text}");
    assert!(
        text.contains(w.0.join("problems/a/main.py").to_str().unwrap()),
        "{text}"
    );
    let output = w.run(&["debug"], "q\n", 0);
    assert!(String::from_utf8_lossy(&output.stdout).contains("(Pdb)"));
    w.assert_clean();
}

#[test]
fn prepared_file_and_per_language_debugger_and_doctor() {
    let w = Workspace::new("python");
    w.capture(false, 0);
    w.run(&["submit-prep", "--source-copy", "--no-copy"], "", 0);
    let current = fs::read_to_string(w.0.join(".cpforge/submit/a/current")).unwrap();
    assert!(!current.is_empty());
    w.write(
        "problems/a/main.py",
        "raise Exception('working source must not be selected')\n",
    );
    let output = w.run(&["debug", "--submission"], "", 0);
    assert!(
        json(&output)["argv"][0]
            .as_str()
            .unwrap()
            .contains("submit")
    );
    w.config_argv(
        "languages.python.debugger",
        &[
            python().into(),
            "-c".into(),
            "print('language override')".into(),
        ],
    );
    let output = w.run(&["debug"], "", 0);
    assert!(String::from_utf8_lossy(&output.stdout).contains("language override"));
    let output = w.run(&["doctor"], "", 0);
    assert!(String::from_utf8_lossy(&output.stdout).contains(&format!("debugger: {}", python())));
}

#[cfg(target_os = "linux")]
#[test]
fn gdb_resolves_user_path_breakpoint_and_receives_sample_without_auto_run() {
    if !compiler() || !installed("gdb") {
        eprintln!("SKIP: gdb is not installed");
        return;
    }
    let w = Workspace::new("cpp");
    let source = w.0.join("problems/a/main.cpp");
    w.config_argv(
        "debugger",
        &[
            "gdb".into(),
            "--nx".into(),
            "--batch".into(),
            "-ex".into(),
            format!("break {}:3", source.display()),
            "-ex".into(),
            "info breakpoints".into(),
            "{artifact}".into(),
        ],
    );
    let output = w.run(&["debug"], "", 0);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("Breakpoint 1 at") && text.contains(source.to_str().unwrap()),
        "{text}"
    );
    assert!(!text.contains("Starting program:"), "{text}");
    // The actual default template leaves the inferior stopped until `r`.
    let output = w.run(
        &["debug", "--debugger", "gdb", "--case", "sample-1"],
        "b main.cpp:3\nr\np value\nc\nq\n",
        0,
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("Breakpoint 1,") && text.contains("42"),
        "{text}"
    );
    w.assert_clean();
}

#[test]
fn latest_stress_input_is_verified_and_selected() {
    use sha2::{Digest, Sha256};
    let w = Workspace::new("python");
    w.capture(true, 0);
    for (n, content, date) in [
        (1, "11\n", "2027-01-01T10:00:00.000Z"),
        (2, "22\n", "2027-01-02T10:00:00.000Z"),
    ] {
        let id = format!("f-0123456789abcdef0123456789abcdef-{n}-0");
        let directory = format!("problems/a/stress/failures/{id}");
        let digest = "0".repeat(64);
        let hash = format!("{:x}", Sha256::digest(content.as_bytes()));
        w.write(&format!("{directory}/failure.toml"), &format!(
            "schema=1\nid='{id}'\nproblem='local:a'\njob='20261124101500123-0123456789abcdef'\ncreated_at='{date}'\ncpf_version='0.3.0'\nos='linux'\narch='x86_64'\nshape='batch'\nclass='generator_failure'\nrole='generator'\nreason='nonzero_exit'\niteration='0'\nstart_seed='42'\ncheck_kind='compare'\nsource='{digest}'\n[seeds]\ngenerator='42'\n[[run]]\nrole='generator'\nstage='generator'\nargv=[{{utf8='/usr/bin/python3'}}]\nspec_sha256='{digest}'\nclass='nonzero_exit'\n[[build]]\nrole='candidate'\norigin='build_free'\ncontent_sha256='{digest}'\nomitted='too_large'\n[[build]]\nrole='generator'\norigin='build_free'\ncontent_sha256='{digest}'\nomitted='io'\n[[file]]\npath='input'\nbytes='{}'\nsha256='{hash}'\n", content.len()));
        w.write(&format!("{directory}/input"), content);
    }
    let output = w.run(&["debug", "--stress-failure"], "", 0);
    assert_eq!(json(&output)["content"], "22\n");
    w.write(
        "problems/a/stress/failures/f-0123456789abcdef0123456789abcdef-2-0/input",
        "corrupt",
    );
    w.run(&["debug", "--stress-failure"], "", 7);
    w.assert_clean();
}

#[test]
fn cpp_debugger_profile_overrides_keep_workspace_flags_and_add_prefix_maps() {
    if !compiler() {
        return;
    }
    let w = Workspace::new("cpp");
    w.capture(false, 0);
    w.write("compiler.py", "import json, pathlib, subprocess, sys\npathlib.Path('compiler-argv.json').write_text(json.dumps(sys.argv[1:]))\nraise SystemExit(subprocess.call(['g++', *sys.argv[1:]]))\n");
    let argv: toml_edit::Array = [
        python().to_owned(),
        w.0.join("compiler.py").display().to_string(),
        "-std=gnu++23".into(),
        "-O0".into(),
        "-g".into(),
        "-DWORKSPACE_FLAG=1".into(),
        "{sources}".into(),
        "-o".into(),
        "{artifact}".into(),
    ]
    .into_iter()
    .collect();
    let mut config = fs::read_to_string(w.0.join("user.toml")).unwrap();
    config += &format!(
        "\n[languages.cpp.profiles.debugger.build]\nargv={argv}\ncwd={{selector='problem'}}\n"
    );
    w.write("user.toml", &config);
    w.run(&["debug"], "", 0);
    let args: Vec<String> =
        serde_json::from_slice(&fs::read(w.0.join("problems/a/compiler-argv.json")).unwrap())
            .unwrap();
    for flag in ["-O0", "-g", "-DWORKSPACE_FLAG=1"] {
        assert!(args.iter().any(|arg| arg == flag));
    }
    for flag in ["-fdebug-prefix-map=", "-ffile-prefix-map="] {
        let map = args.iter().find(|a| a.starts_with(flag)).unwrap();
        assert!(map.ends_with(w.0.join("problems/a").to_str().unwrap()));
    }
    assert!(args.iter().all(|a| !a.contains("sanitize")));
    w.assert_clean();
}

#[cfg(unix)]
#[test]
fn control_c_reaches_foreground_debugger_and_cpf_keeps_session_alive() {
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};
    let w = Workspace::new("python");
    w.write("pause.py", "import pathlib, signal, sys\nsignal.signal(signal.SIGINT, lambda *_: pathlib.Path('paused').write_text('yes'))\npathlib.Path('ready').write_text('yes')\ninput()\n");
    w.config_argv(
        "debugger",
        &[
            python().into(),
            w.0.join("pause.py").display().to_string(),
            "{artifact}".into(),
        ],
    );
    let mut command = w.command(&["debug"]);
    command.process_group(0);
    let mut child = command.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !w.0.join("problems/a/ready").exists() {
        if child.try_wait().unwrap().is_some() {
            panic!("debugger exited before becoming ready");
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            panic!("debugger startup timed out");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    // SAFETY: this isolated process group contains only CPF and its debugger.
    assert_eq!(unsafe { libc::kill(-(child.id() as i32), libc::SIGINT) }, 0);
    while !w.0.join("problems/a/paused").exists() {
        assert!(Instant::now() < deadline, "debugger did not receive Ctrl-C");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(child.try_wait().unwrap().is_none());
    assert_eq!(
        fs::read_dir(w.0.join(".cpforge/debugger")).unwrap().count(),
        1
    );
    child.stdin.take().unwrap().write_all(b"q\n").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    w.assert_clean();
}

#[cfg(target_os = "linux")]
#[test]
fn lldb_template_loads_input_and_does_not_start_program() {
    if !compiler() || !installed("lldb") {
        return;
    }
    let w = Workspace::new("cpp");
    fs::create_dir_all(w.0.join("cache")).unwrap();
    let mut command = w.command(&["debug", "--debugger", "lldb", "--case", "sample-1"]);
    command
        .env("HOME", &w.0)
        .env("XDG_CACHE_HOME", w.0.join("cache"));
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"settings show target.input-path\nq\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("target.input-path") && text.contains(".cpforge/debugger"),
        "{text}"
    );
    assert!(
        !text.contains("Process ") || !text.contains("launched"),
        "{text}"
    );
    w.assert_clean();
}

#[test]
fn artifact_remains_available_during_explicit_pruning() {
    if !compiler() {
        return;
    }
    let w = Workspace::new("cpp");
    w.write("retention.py", "import pathlib, subprocess, sys\nartifact = pathlib.Path(sys.argv[1])\nassert artifact.is_file()\nresult = subprocess.run([sys.argv[2], '--config', sys.argv[3], 'prune'], capture_output=True)\nassert result.returncode == 0, result.stderr\nassert artifact.is_file()\nprint('artifact retained')\n");
    w.config_argv(
        "debugger",
        &[
            python().into(),
            w.0.join("retention.py").display().to_string(),
            "{artifact}".into(),
            env!("CARGO_BIN_EXE_cpf").into(),
            w.0.join("user.toml").display().to_string(),
        ],
    );
    let output = w.run(&["debug"], "", 0);
    assert!(String::from_utf8_lossy(&output.stdout).contains("artifact retained"));
    w.assert_clean();
}

#[cfg(target_os = "linux")]
#[test]
fn prepared_cpp_breakpoint_uses_prepared_path_even_if_sources_are_broken() {
    if !compiler() || !installed("gdb") {
        return;
    }
    let w = Workspace::new("cpp");
    w.run(&["submit-prep", "--source-copy", "--no-copy"], "", 0);
    let output = w.run(&["submit-prep", "--path"], "", 0);
    let prepared = String::from_utf8(output.stdout).unwrap().trim().to_owned();
    assert!(Path::new(&prepared).is_file(), "{prepared}");
    w.write("problems/a/main.cpp", "broken working source\n");
    w.config_argv(
        "debugger",
        &[
            "gdb".into(),
            "--nx".into(),
            "--batch".into(),
            "-ex".into(),
            format!("break {prepared}:3"),
            "{artifact}".into(),
        ],
    );
    let output = w.run(&["debug", "--submission"], "", 0);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("Breakpoint 1 at") && text.contains(&prepared),
        "{text}"
    );
    w.assert_clean();
}
