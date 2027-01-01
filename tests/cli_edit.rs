//! Portable solution editing, including the foreground process boundary.
#[allow(dead_code)] // Shared storage harness includes helpers used by other suites.
mod storage_support;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use storage_support::Directory;

struct Fixture(Directory);

impl Fixture {
    fn new(settings: &str) -> Self {
        let fixture = Self(Directory::new());
        fixture.write("cpforge.toml", "schema=1\ndefault_language='cpp'\n");
        fixture.write("user/cpforge/config.toml", "schema=1\n");
        fixture.problem("p", "local:p", settings);
        fixture.write("elsewhere/deep folder/keep", "unchanged\n");
        let tools = fixture.path("editor tools");
        fs::create_dir(&tools).unwrap();
        fs::copy(
            cpf_fixture::harness::fixture_path(),
            tools.join(Self::editor_name()),
        )
        .unwrap();
        fixture
    }

    fn editor_name() -> String {
        format!("cpf-editor{}", std::env::consts::EXE_SUFFIX)
    }

    fn editor_value(tag: &str) -> String {
        format!("{} editor {tag}", Self::editor_name())
    }

    fn path(&self, relative: impl AsRef<Path>) -> PathBuf {
        self.0.path(relative)
    }

    /// Join `/`-separated literals component by component, as `cpf edit` does,
    /// so expected paths use the platform separator.
    fn joined(&self, relative: &str) -> PathBuf {
        relative
            .split('/')
            .fold(self.0.0.clone(), |path, component| path.join(component))
    }

    fn write(&self, relative: &str, bytes: impl AsRef<[u8]>) {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn problem(&self, name: &str, identity: &str, settings: &str) {
        self.write(
            &format!("problems/{name}/problem.toml"),
            format!(
                "schema=1\n[problem]\nid='{identity}'\nkind='batch'\n[config]\nlanguage='cpp'\n{settings}"
            ),
        );
        fs::create_dir_all(self.path(format!("problems/{name}/nested"))).unwrap();
    }

    fn command(&self) -> Command {
        let mut paths = vec![self.path("editor tools")];
        if let Some(inherited) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&inherited));
        }
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&self.0.0)
            .args(["--color", "never"])
            .env("HOME", self.path("user"))
            .env("USERPROFILE", self.path("user"))
            .env("XDG_CONFIG_HOME", self.path("user"))
            .env("APPDATA", self.path("user"))
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env_remove("VISUAL")
            .env("EDITOR", Self::editor_value("editor --wait"))
            .env("CPF_EDITOR_RECORD", self.path("editor-record"))
            .env_remove("CPF_EDITOR_EXIT")
            .env_remove("CPF_EDITOR_STDIO")
            .env_remove("CPF_FIXTURE_CTRL")
            .env_remove("CPF_FIXTURE_ACK")
            .env_remove("CPF_FIXTURE_GATE")
            .env_remove("CPF_HOOK_DEPTH")
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .env_remove("CPF_STORAGE_PANIC_AT");
        command
    }

    fn run(&self, args: &[&str], code: i32) -> Output {
        self.output(self.command().args(args), code)
    }

    fn switch(&self, problem: &str) {
        let output = self.command().args(["switch", problem]).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{output:?}");
    }

    fn output(&self, command: &mut Command, code: i32) -> Output {
        let before = snapshot(&self.0.0);
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert_eq!(before, snapshot(&self.0.0), "edit changed the workspace");
        output
    }

    fn record(&self, cwd: &Path, args: &[&str], files: &[&str]) {
        let record = fs::read_to_string(self.path("editor-record")).unwrap();
        let mut lines = record.lines();
        // Canonicalisation accepts macOS /var spelling and Windows prefixes.
        assert_eq!(
            fs::canonicalize(lines.next().unwrap()).unwrap(),
            fs::canonicalize(cwd).unwrap()
        );
        let mut expected: Vec<String> = args.iter().map(|arg| (*arg).into()).collect();
        expected.extend(files.iter().map(|file| {
            let path = self.joined(file);
            assert!(path.is_absolute());
            path.to_str().unwrap().to_owned()
        }));
        assert_eq!(lines.collect::<Vec<_>>(), expected);
    }

    fn paths(&self, output: &Output, files: &[&str]) {
        assert!(output.stderr.is_empty(), "{output:?}");
        let mut expected = String::new();
        for file in files {
            expected.push_str(
                self.joined(file)
                    .strip_prefix(&self.0.0)
                    .unwrap()
                    .to_str()
                    .unwrap(),
            );
            expected.push('\n');
        }
        assert_eq!(output.stdout, expected.as_bytes());
        assert!(!self.path("editor-record").exists());
    }
}

// Editor output is the only expected write. Do not open a held lock on Windows.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn walk(root: &Path, at: &Path, entries: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in fs::read_dir(at).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let relative = path.strip_prefix(root).unwrap();
            if relative == Path::new("editor-record") {
                continue;
            }
            if entry.file_type().unwrap().is_dir() {
                entries.insert(relative.to_owned(), None);
                walk(root, &path, entries);
            } else if relative == Path::new(".cpforge/lock") {
                entries.insert(relative.to_owned(), None);
            } else {
                entries.insert(relative.to_owned(), Some(fs::read(&path).unwrap()));
            }
        }
    }
    let mut entries = BTreeMap::new();
    walk(root, root, &mut entries);
    entries
}

#[test]
fn editor_receives_all_sources_in_order_and_preserves_cwd_and_literal_arguments() {
    let fixture = Fixture::new(
        "sources=['src/second file.cpp','first.cpp']\nsupport_files=['header.h']\n\
         [check]\nkind='checker'\n\
         checker={sources=['judge.cpp'],support_files=['judge.h'],language='cpp',profile='simple'}\n",
    );
    fixture.write("problems/p/first.cpp", "int main() {}\n");
    fixture.write("problems/p/tests/a.in", "1\n");
    fixture.write("problems/p/tests/a.ans", "1\n");
    fixture.write(
        "problems/p/tests.toml",
        "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\nanswer='tests/a.ans'\norigin='custom'\nenabled=true\n",
    );
    let cwd = fixture.path("elsewhere/deep folder");
    let output = fixture.output(
        fixture
            .command()
            .current_dir(&cwd)
            .env("EDITOR", Fixture::editor_value("--wait ; echo $HOME"))
            .args(["edit", "p"]),
        0,
    );
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty(), "{output:?}");
    fixture.record(
        &cwd,
        &["--wait", ";", "echo", "$HOME"],
        &["problems/p/src/second file.cpp", "problems/p/first.cpp"],
    );
    assert!(!fixture.path("problems/p/src").exists());
    assert!(!fixture.path(".cpforge").exists());
}

#[test]
fn explicit_solution_files_override_sources_in_their_own_order() {
    let fixture = Fixture::new(
        "sources=['grader.cpp','solution.cpp']\nsupport_files=['include/solution.h','provided.h']\n\
         solution_files=['include/solution.h','solution.cpp']\n",
    );
    fixture.run(&["edit", "local:p"], 0);
    fixture.record(
        &fixture.0.0,
        &["editor", "--wait"],
        &["problems/p/include/solution.h", "problems/p/solution.cpp"],
    );
    assert!(!fixture.path("problems/p/include").exists());
    assert!(!fixture.path("problems/p/solution.cpp").exists());
}

#[test]
fn visual_precedes_editor_and_empty_or_whitespace_visual_is_skipped() {
    let fixture = Fixture::new("");
    for (visual, expected) in [
        (Fixture::editor_value("visual -w"), ["visual", "-w"]),
        (String::new(), ["editor", "--wait"]),
        (" \t\n ".into(), ["editor", "--wait"]),
    ] {
        fixture.output(
            fixture.command().env("VISUAL", visual).args(["edit", "p"]),
            0,
        );
        fixture.record(&fixture.0.0, &expected, &["problems/p/main.cpp"]);
    }
}

#[test]
fn path_prints_absolute_paths_without_spawning_or_creating_files() {
    let fixture = Fixture::new("sources=['nested/new.cpp','other.cpp']\n");
    let output = fixture.output(
        fixture
            .command()
            .env("VISUAL", "cpf-no-such-editor")
            .env("EDITOR", "cpf-no-such-editor-either")
            .args(["edit", "p", "--path"]),
        0,
    );
    fixture.paths(
        &output,
        &["problems/p/nested/new.cpp", "problems/p/other.cpp"],
    );
    assert!(!fixture.path("problems/p/nested/new.cpp").exists());
    assert!(!fixture.path(".cpforge").exists());
}

#[test]
fn path_honors_solution_files_override() {
    let fixture = Fixture::new(
        "sources=['a.cpp','b.cpp']\nsupport_files=['header.h']\nsolution_files=['header.h','a.cpp']\n",
    );
    fixture.paths(
        &fixture.run(&["edit", "p", "--path"], 0),
        &["problems/p/header.h", "problems/p/a.cpp"],
    );
}

#[test]
fn files_use_effective_configuration_including_global_config_override() {
    let fixture = Fixture::new("");
    fixture.write(
        "user/cpforge/config.toml",
        "schema=1\n[languages.cpp]\nsources=['user/second.cpp','user/first.cpp']\n",
    );
    fixture.paths(
        &fixture.run(&["edit", "p", "--path"], 0),
        &["problems/p/user/second.cpp", "problems/p/user/first.cpp"],
    );
    fixture.write(
        "alternate.toml",
        "schema=1\n[languages.cpp]\nsources=['override.cpp']\n",
    );
    fixture.paths(
        &fixture.run(&["edit", "p", "--path", "--config", "alternate.toml"], 0),
        &["problems/p/override.cpp"],
    );
    fixture.write(
        "cpforge.toml",
        "schema=1\ndefault_language='cpp'\n[languages.cpp]\nsources=['workspace.cpp']\n",
    );
    fixture.paths(
        &fixture.run(&["edit", "p", "--path", "--config", "alternate.toml"], 0),
        &["problems/p/workspace.cpp"],
    );
}

#[test]
fn operand_and_global_flag_override_cwd_which_overrides_saved_switch() {
    let fixture = Fixture::new("");
    fixture.problem("q", "local:q", "sources=['q.cpp']\n");
    fixture.switch("p");
    // A switch selects p from a directory unrelated to either problem.
    let elsewhere = fixture.path("elsewhere/deep folder");
    let output = fixture.output(
        fixture
            .command()
            .current_dir(&elsewhere)
            .args(["edit", "--path"]),
        0,
    );
    fixture.paths(&output, &["problems/p/main.cpp"]);
    for (cwd, args, expected) in [
        (
            "problems/q/nested",
            vec!["edit", "--path"],
            "problems/q/q.cpp",
        ),
        (
            "problems/p",
            vec!["edit", "q", "--path"],
            "problems/q/q.cpp",
        ),
        (
            "problems/p",
            vec!["--problem", "local:q", "edit", "--path"],
            "problems/q/q.cpp",
        ),
        (
            "problems/p",
            vec!["edit", "--path", "--problem", "q"],
            "problems/q/q.cpp",
        ),
    ] {
        let output = fixture.output(
            fixture.command().current_dir(fixture.path(cwd)).args(args),
            0,
        );
        fixture.paths(&output, &[expected]);
    }
    let output = fixture.run(&["current"], 0);
    assert_eq!(output.stdout, b"local:p\n");
}

#[test]
fn operand_and_global_flag_use_remote_and_contest_reference_grammar() {
    let fixture = Fixture::new("");
    fixture.problem("atcoder-abc400_a", "atcoder:abc400_a", "");
    fixture.write(
        "contests/c/contest.toml",
        "schema=1\n[[problem]]\nid='local:p'\nlabel='A'\n",
    );
    for (reference, file) in [
        ("p", "problems/p/main.cpp"),
        ("local:p", "problems/p/main.cpp"),
        ("c/A", "problems/p/main.cpp"),
        ("atcoder:abc400_a", "problems/atcoder-abc400_a/main.cpp"),
    ] {
        for args in [
            vec!["edit", reference, "--path"],
            vec!["edit", "--problem", reference, "--path"],
        ] {
            fixture.paths(&fixture.run(&args, 0), &[file]);
        }
    }
}

#[test]
fn operand_and_global_flag_conflict_before_selection_or_configuration() {
    let fixture = Fixture::new("sources=17\n");
    for args in [
        vec!["--problem", "missing", "edit", "p"],
        vec!["edit", "p", "--problem", "missing", "--path"],
    ] {
        let output = fixture.run(&args, 2);
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("cannot be combined"));
    }
    assert!(!fixture.path("editor-record").exists());
}

#[test]
fn missing_selection_and_invalid_winning_selection_keep_existing_errors() {
    let fixture = Fixture::new("");
    for args in [vec!["edit"], vec!["edit", "--path"]] {
        let output = fixture.run(&args, 8);
        assert!(String::from_utf8_lossy(&output.stderr).contains("no problem selected"));
    }
    fixture.switch("p");
    for args in [
        vec!["edit", "missing", "--path"],
        vec!["edit", "--problem", "missing"],
    ] {
        let output = fixture.run(&args, 8);
        assert!(String::from_utf8_lossy(&output.stderr).contains("no problem"));
    }
    assert!(!fixture.path("editor-record").exists());
}

#[test]
fn explicitly_empty_solution_files_are_refused_before_any_spawn() {
    let fixture = Fixture::new("solution_files=[]\n");
    for args in [vec!["edit", "p"], vec!["edit", "p", "--path"]] {
        let output = fixture.run(&args, 7);
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, b"cpf: error: no solution files to edit\n");
    }
    assert!(!fixture.path("editor-record").exists());
}

#[test]
fn configuration_errors_match_config_show_exactly() {
    let fixture = Fixture::new("");
    for settings in [
        "sources=17\n",
        "sources=['../outside.cpp']\n",
        "solution_files=['not-captured.cpp']\n",
        "unknown_setting=true\n",
    ] {
        fixture.problem("p", "local:p", settings);
        let show = fixture.run(&["--problem", "p", "config", "show"], 7);
        for args in [vec!["edit", "p"], vec!["edit", "p", "--path"]] {
            let edit = fixture.run(&args, 7);
            assert_eq!(edit.stderr, show.stderr);
            assert!(edit.stdout.is_empty());
        }
    }
    assert!(!fixture.path("editor-record").exists());
}

#[test]
fn editor_failure_and_missing_program_exit_ten_and_spawn_error_names_program() {
    let fixture = Fixture::new("");
    let output = fixture.output(
        fixture
            .command()
            .env("CPF_EDITOR_EXIT", "23")
            .args(["edit", "p"]),
        10,
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("editor failed"));
    fixture.record(
        &fixture.0.0,
        &["editor", "--wait"],
        &["problems/p/main.cpp"],
    );
    fs::remove_file(fixture.path("editor-record")).unwrap();
    let output = fixture.output(
        fixture
            .command()
            .env("EDITOR", "cpf-no-such-editor --wait")
            .args(["edit", "p"]),
        10,
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains(
        "no editor found: \"cpf-no-such-editor\" is not installed; set $VISUAL or $EDITOR"
    ));
    assert!(!fixture.path("editor-record").exists());
}

#[test]
fn editor_inherits_all_three_standard_streams() {
    let fixture = Fixture::new("");
    let before = snapshot(&fixture.0.0);
    let mut child = fixture
        .command()
        .env("CPF_EDITOR_STDIO", "1")
        .args(["edit", "p"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"hello").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, b"editor stdout\n");
    assert_eq!(output.stderr, b"editor stderr\n");
    fixture.record(
        &fixture.0.0,
        &["editor", "--wait"],
        &["problems/p/main.cpp"],
    );
    assert_eq!(before, snapshot(&fixture.0.0));
}

#[test]
fn edit_ignores_held_workspace_lock_recovery_and_trusted_hooks() {
    let fixture = Fixture::new("");
    fixture.write(
        "cpforge.toml",
        "schema=1\ndefault_language='cpp'\n[commands.h]\nargv=['cpf-no-such-hook']\n\
         [hooks]\non_switch=['h']\nafter_test=['h']\n",
    );
    let root = serde_json::to_string(fixture.0.0.to_str().unwrap()).unwrap();
    fixture.write(
        "user/cpforge/config.toml",
        format!("schema=1\n[hooks]\ntrusted_workspaces=[{root}]\nenabled=true\n"),
    );
    let lock = fixture.0.lock();
    let _guard = lock.acquire("edit fixture").unwrap();
    fixture.write(
        ".cpforge/staging/unrelated/keep",
        "recovery must not touch this\n",
    );
    fixture.run(&["edit", "p"], 0);
    fixture.record(
        &fixture.0.0,
        &["editor", "--wait"],
        &["problems/p/main.cpp"],
    );
    fs::remove_file(fixture.path("editor-record")).unwrap();
    fixture.paths(
        &fixture.run(&["edit", "p", "--path"], 0),
        &["problems/p/main.cpp"],
    );
    assert!(!fixture.path(".cpforge/jobs").exists());
    assert!(!fixture.path(".cpforge/runs").exists());
}
