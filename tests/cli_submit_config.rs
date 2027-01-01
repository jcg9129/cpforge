//! Submission configuration and preflight never admit a job or take the lock.
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use cpforge::config::{self, ConfigRequest, Environment, SubmitMode};
use serde_json::Value;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let mut bits = [0; 16];
        getrandom::fill(&mut bits).unwrap();
        let path = std::env::temp_dir().join(format!(
            "cpforge-submit-config-{:032x}",
            u128::from_le_bytes(bits)
        ));
        fs::create_dir(&path).unwrap();
        let fixture = Self(cpforge::storage::paths::plain(
            &fs::canonicalize(path).unwrap(),
        ));
        fixture.write("user/config.toml", "schema=1\n");
        fixture.workspace("");
        fixture.write(
            ".cpforge/job-seq",
            "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
        );
        fixture.problem("batch", "sources=['main.cpp']\n");
        fixture.write("problems/p/main.cpp", "int main() {}\n");
        fixture
    }
    fn path(&self, path: &str) -> PathBuf {
        path.split('/')
            .fold(self.0.clone(), |base, part| base.join(part))
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn workspace(&self, settings: &str) {
        self.write(
            "cpforge.toml",
            &format!("schema=1\ndefault_language='cpp'\n{settings}"),
        );
    }
    fn problem(&self, kind: &str, settings: &str) {
        self.write("problems/p/problem.toml", &format!("schema=1\n[problem]\nid='local:p'\nkind='{kind}'\n[config]\nlanguage='cpp'\n{settings}"));
    }
    fn stage(&self, arguments: &[&str], settings: &str) {
        let program = toml_edit::Value::from(env!("CARGO_BIN_EXE_cpf"));
        let arguments = arguments
            .iter()
            .map(|arg| toml_edit::Value::from(*arg).to_string())
            .collect::<Vec<_>>()
            .join(",");
        let comma = if arguments.is_empty() { "" } else { "," };
        self.workspace(&format!(
            "[languages.cpp.submit]\nargv=[{program}{comma}{arguments}]\n{settings}"
        ));
    }
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&self.0)
            .arg("--config")
            .arg(self.path("user/config.toml"))
            .args(["--problem", "p"])
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT");
        command
    }
    #[cfg(not(windows))]
    fn execute(&self, args: &[&str], expected: i32) -> Output {
        let output = self.command().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(expected), "{args:?}: {output:?}");
        output
    }
    fn run(&self, args: &[&str], expected: i32) -> Output {
        let before = tree(&self.0);
        let output = self.command().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(expected), "{args:?}: {output:?}");
        assert_eq!(
            tree(&self.0),
            before,
            "read-only preflight mutated the workspace"
        );
        assert!(!self.path(".cpforge/lock").exists());
        output
    }
    fn loaded(&self) -> config::LoadedConfig {
        config::load_config(&ConfigRequest {
            environment: Environment::default(),
            config_path: Some(self.path("user/config.toml")),
            current_dir: self.0.clone(),
            workspace_root: Some(self.0.clone()),
            problem_file: Some(self.path("problems/p/problem.toml")),
            ..ConfigRequest::default()
        })
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn tree(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn walk(root: &Path, at: &Path, result: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in fs::read_dir(at).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let relative = path.strip_prefix(root).unwrap().to_owned();
            if entry.file_type().unwrap().is_symlink() {
                result.insert(
                    relative,
                    Some(
                        fs::read_link(path)
                            .unwrap()
                            .as_os_str()
                            .as_encoded_bytes()
                            .to_vec(),
                    ),
                );
            } else if entry.file_type().unwrap().is_dir() {
                result.insert(relative, None);
                walk(root, &path, result);
            } else {
                result.insert(relative, Some(fs::read(path).unwrap()));
            }
        }
    }
    let mut result = BTreeMap::new();
    walk(root, root, &mut result);
    result
}
fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

#[test]
fn show_submission_mode_typed_values_and_key_provenance() {
    let f = Fixture::new();
    f.stage(
        &["{judge}", "{submit_file}", "{solution_sources}"],
        "judge='atcoder'\ndeadline_s=3\n",
    );
    let output = f.run(&["config", "show", "--json", "--origin"], 0);
    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(document["document"], "config_show");
    let show = String::from_utf8(output.stdout).unwrap();
    assert!(show.contains("submit_mode") && show.contains("stage"));
    assert!(show.contains("submit_file") && show.contains("solution_sources"));
    assert!(show.contains("cpforge.toml"));
    let output = f.run(&["config", "show", "--origin"], 0);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("target.submit_mode = \"stage\""), "{text}");
    assert!(text.contains("target.submit.deadline_s = 3"), "{text}");
    assert!(
        text.contains("target.submit.argv")
            && text.contains("submit_file is filled in when the job runs")
    );
    let loaded = f.loaded();
    assert_eq!(loaded.submit_mode(false).unwrap(), SubmitMode::Stage);
    assert_eq!(loaded.submit_mode(true).unwrap(), SubmitMode::SourceCopy);
    assert_eq!(
        loaded
            .submit()
            .unwrap()
            .unwrap()
            .stage
            .deadline
            .milliseconds
            .value,
        3000
    );
    f.workspace("");
    assert_eq!(
        f.loaded().submit_mode(false).unwrap(),
        SubmitMode::SourceCopy
    );
}

#[test]
fn probe_has_fixed_limits_and_uses_submit_environment() {
    let f = Fixture::new();
    let program = toml_edit::Value::from(env!("CARGO_BIN_EXE_cpf"));
    f.stage(&[], &format!("deadline_s=90\nstdout_cap=1234\nstderr_cap=5678\nenv={{SUBMIT_PROBE_SENTINEL='literal {{judge}}'}}\nenv_remove=['REMOVE_ME']\nversion={{argv=[{program},'--version'],expect='version'}}\n"));
    let loaded = f.loaded();
    let submit = loaded.submit().unwrap().unwrap();
    let probe = submit.version.as_ref().unwrap();
    assert_eq!(probe.stage.kind, config::StageKind::SubmitProbe);
    assert_eq!(probe.stage.deadline.milliseconds.value, 10_000);
    assert_eq!(probe.stage.stdout.bytes.value, 64 << 10);
    assert_eq!(probe.stage.stderr.bytes.value, 64 << 10);
    assert_eq!(probe.stage.stdout.policy, config::CapPolicy::Kill);
    assert_eq!(probe.stage.stderr.policy, config::CapPolicy::Discard);
    assert_eq!(probe.stage.cwd.value, config::Cwd::Run);
    assert_eq!(probe.stage.environment, submit.stage.environment);
    assert!(probe.stage.deferred.is_empty());
    let output = f.run(&["config", "check", "--tools"], 0);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("target.submit: found"), "{text}");
    assert!(text.contains("target.submit.version: found"), "{text}");
    if cfg!(windows) {
        let output = f.run(&["submit-prep", "--no-test"], 10);
        assert!(stderr(&output).contains("unsupported on Windows"));
    }
}

#[test]
fn mode_combinations_and_configuration_precede_kind_and_storage() {
    use clap::CommandFactory;

    let f = Fixture::new();
    let mut command = cpforge::cli::Cli::command();
    command.build();
    let usage = command
        .find_subcommand("submit-prep")
        .unwrap()
        .clone()
        .render_usage()
        .to_string();
    for arguments in [
        vec!["submit-prep", "--events"],
        vec!["submit-prep", "--profile", "missing"],
        vec!["submit-prep", "--profile", "missing", "--json"],
        vec!["submit", "--profile", "missing"],
        vec!["submit-prep", "--judge", "atcoder"],
        vec!["submit-prep", "--source-copy", "--events"],
        vec!["submit-prep", "--source-copy", "--profile", "missing"],
        vec!["submit-prep", "--source-copy", "--judge", "atcoder"],
    ] {
        let output = f.run(&arguments, 2);
        let message = stderr(&output);
        assert!(!message.contains("not available yet"));
        assert!(output.stdout.is_empty(), "{output:?}");
        if !arguments.contains(&"--source-copy") {
            assert!(
                message.contains("source-copy mode does not accept"),
                "{message}"
            );
            assert!(message.contains(&usage), "{message}");
            assert!(
                message.contains("For more information, try 'cpf submit-prep --help'."),
                "{message}"
            );
            assert!(
                !message.contains("Usage: cpf [OPTIONS] [COMMAND]"),
                "{message}"
            );
        }
    }
    f.problem("answer", "sources=['main.cpp']\n");
    let output = f.run(&["submit-prep", "--source-copy"], 7);
    assert!(stderr(&output).contains("unsupported in this version"));
    f.workspace("[languages.cpp.submit]\ntest=false\n");
    let output = f.run(&["submit-prep", "--source-copy", "--json"], 7);
    assert!(stderr(&output).contains("submit stage has no command"));
    let document: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(document["document"], "error");
    assert_eq!(document["command"], "submit_prep");
    assert_eq!(document["exit"], 7);
    f.workspace("");
    f.problem("batch", "sources=['main.cpp']\nsolution_files=[]\n");
    let output = f.run(&["submit-prep", "--source-copy"], 7);
    assert!(stderr(&output).contains("nothing to submit"));
}

#[cfg(not(windows))]
#[test]
fn selected_submission_placeholders_are_checked_before_any_tool_or_job() {
    let f = Fixture::new();
    f.problem("batch", "sources=['main.cpp','grader.cpp']\n");
    f.write("problems/p/grader.cpp", "int grader;\n");
    f.stage(&["{submit_file}", "{judge}"], "");
    let output = f.run(&["submit-prep", "--no-test"], 7);
    let text = stderr(&output);
    assert!(
        text.contains("{submit_file}") && text.contains("exactly one solution source"),
        "{text}"
    );
    assert!(
        text.contains("{judge}") && text.contains("remote site"),
        "{text}"
    );
    f.problem(
        "batch",
        "sources=['main.cpp','grader.cpp']\nsolution_files=['main.cpp']\n",
    );
    let output = f.execute(
        &["submit-prep", "--no-test", "--judge", "atcoder", "--json"],
        3,
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"]["verdict"],
        "submit_failed"
    );
    f.stage(&["{submit_file}", "{judge}"], "judge='cses'\n");
    let output = f.execute(&["submit-prep", "--no-test", "--json"], 3);
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["result"]["verdict"],
        "submit_failed"
    );
}

#[cfg(not(windows))]
#[test]
fn artifact_test_base_is_checked_only_when_an_artifact_test_is_planned() {
    let f = Fixture::new();
    for path in [f.0.clone(), f.path("problems"), f.path("missing")] {
        let path = toml_edit::Value::from(path.to_str().unwrap());
        f.stage(&[], "");
        let document = fs::read_to_string(f.path("cpforge.toml")).unwrap();
        f.write(
            "cpforge.toml",
            &format!("{document}\n[submit]\ntest_dir={path}\n"),
        );
        let output = f.run(&["submit-prep"], 7);
        assert!(stderr(&output).contains("test directory base"));
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&f.0, f.path("linked-workspace")).unwrap();
        let path = toml_edit::Value::from(f.path("linked-workspace").to_str().unwrap());
        f.workspace(&format!(
            "[submit]\ntest_dir={path}\n[languages.cpp.submit]\nargv=['unused']\n"
        ));
        let output = f.run(&["submit-prep"], 7);
        assert!(stderr(&output).contains("outside the workspace"));
    }
}

#[cfg(not(windows))]
#[test]
fn submit_guard_and_tool_resolution_never_launch_or_admit() {
    let f = Fixture::new();
    f.stage(&["-I{problem_dir}"], "");
    let output = f.run(&["submit-prep", "--no-test"], 7);
    assert!(stderr(&output).contains("{problem_dir}"));
    f.stage(&[], "cwd={selector='problem'}\n");
    let output = f.run(&["submit-prep", "--no-test"], 7);
    assert!(stderr(&output).contains("accident guard"));
    f.workspace("[languages.cpp.submit]\nargv=['cpf-missing-submit-tool-36acb081']\n");
    let output = f.run(&["submit-prep", "--no-test"], 7);
    assert!(stderr(&output).contains("cpf-missing-submit-tool-36acb081"));
    f.stage(
        &[],
        "version={argv=['cpf-missing-probe-36acb081'],expect='x'}\n",
    );
    let output = f.run(&["submit-prep", "--no-test"], 7);
    assert!(stderr(&output).contains("cpf-missing-probe-36acb081"));
}

#[test]
fn source_copy_preflight_reads_only_solution_files_and_rejects_reserved_inputs() {
    let f = Fixture::new();
    f.problem(
        "batch",
        "sources=['main.cpp']\nsupport_files=['missing.h']\nsolution_files=['main.cpp']\n",
    );
    let output = f
        .command()
        .args(["submit-prep", "--source-copy", "--no-test"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(stderr(&output).contains("copy of source, not tested"));
    fs::remove_dir_all(f.path(".cpforge")).unwrap();
    for directory in ["submit", "downloads", "fetch", "archive", "quarantine"] {
        f.write(
            &format!("problems/p/.cpforge/{directory}/input.cpp"),
            "source\n",
        );
        f.problem(
            "batch",
            &format!("sources=['.cpforge/{directory}/input.cpp']\n"),
        );
        let output = f.run(&["submit-prep", "--source-copy"], 7);
        assert!(stderr(&output).contains("reserved storage"));
    }
}

#[test]
fn submit_expansion_keeps_tool_inputs_and_solution_sources_distinct() {
    use cpforge::exec::{
        self, Context, InvocationDirs, ProblemBinding, SubmitBindings, TargetBindings,
    };
    let f = Fixture::new();
    f.problem("batch", "sources=['solution.cpp','grader.cpp']\nsupport_files=['grader.h']\nsolution_files=['solution.cpp']\n");
    f.stage(
        &[
            "{sources}",
            "{solution_sources}",
            "{submit_dir}",
            "{submit_file}",
            "{judge}",
        ],
        "",
    );
    let loaded = f.loaded();
    let target = loaded.target().unwrap();
    let submit = loaded.submit().unwrap().unwrap();
    let source = f.path("capture/solution.cpp");
    let grader = f.path("capture/grader.cpp");
    let out = f.path("job/submit/out");
    let primary = out.join("solution.cpp");
    let dirs = InvocationDirs {
        run_cwd: f.path("job/submit/cwd"),
        problem: Some(ProblemBinding {
            dir: f.path("problems/p"),
            id: "local:p".into(),
        }),
        workspace: Some(f.0.clone()),
    };
    let bindings = SubmitBindings {
        target: TargetBindings {
            sources: vec![source.clone(), grader.clone()],
            artifact: None,
            artifact_dir: None,
            entry: None,
        },
        solution_sources: vec![source.clone()],
        submit_dir: out.clone(),
        submit_file: Some(primary.clone()),
        judge: Some("atcoder".into()),
    };
    let context = Context::submit(&submit, &target, dirs.clone(), bindings.clone()).unwrap();
    let prepared = exec::prepare(
        &submit.stage,
        &context,
        &exec::Baseline::default(),
        config::Platform::host(),
        &[],
    )
    .unwrap();
    let exec::PreparedCommand::Argv { args, .. } = prepared.command else {
        panic!("argv");
    };
    let expected: Vec<_> = [source.clone(), grader, source, out, primary]
        .into_iter()
        .map(PathBuf::into_os_string)
        .chain(["atcoder".into()])
        .collect();
    assert_eq!(args, expected);
    assert_eq!(prepared.cwd, f.path("job/submit/cwd"));
    let mut unavailable = bindings;
    unavailable.submit_file = None;
    unavailable.judge = None;
    let context = Context::submit(&submit, &target, dirs, unavailable).unwrap();
    let errors = exec::prepare(
        &submit.stage,
        &context,
        &exec::Baseline::default(),
        config::Platform::host(),
        &[],
    )
    .unwrap_err();
    assert_eq!(
        errors
            .errors
            .iter()
            .filter_map(|error| error.placeholder)
            .collect::<Vec<_>>(),
        [config::Placeholder::SubmitFile, config::Placeholder::Judge]
    );
}

#[test]
fn version_matching_uses_the_first_line_and_explicit_anchors() {
    let f = Fixture::new();
    f.stage(
        &["--version"],
        "version={argv=['cpf','--version'],expect='distill 1\\.4\\.'}\n",
    );
    let loaded = f.loaded();
    let probe = loaded.submit().unwrap().unwrap().version.unwrap();
    assert!(probe.matches_version(b"prefix distill 1.4.2\r\nignored"));
    assert!(!probe.matches_version(b"another tool\ndistill 1.4.2"));
    assert!(!probe.matches_version(b""));
    assert!(!probe.matches_version(b"\xffdistill 1.4.2\n"));
    let long = format!("distill 1.4.{}\n", "x".repeat(245));
    assert!(!probe.matches_version(long.as_bytes()));
    f.stage(
        &["--version"],
        "version={argv=['cpf','--version'],expect='^distill 1\\.4\\.'}\n",
    );
    let probe = f.loaded().submit().unwrap().unwrap().version.unwrap();
    assert!(probe.matches_version(b"distill 1.4.2\n"));
    assert!(!probe.matches_version(b"prefix distill 1.4.2\n"));
}

#[cfg(windows)]
#[test]
fn windows_stage_refusal_follows_configuration_and_precedes_phase_three() {
    let f = Fixture::new();
    f.workspace("[languages.cpp.submit]\nargv=['cpf-missing-submit-tool']\nversion={argv=['cpf-missing-probe'],expect='x'}\n[submit]\ntest_dir='missing'\n");
    fs::remove_file(f.path("problems/p/main.cpp")).unwrap();
    let out = f.run(&["submit-prep", "--json"], 10);
    assert!(stderr(&out).contains("unsupported on Windows"));
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["exit"], 10);
    f.workspace("[languages.cpp.submit]\ntest=false\n");
    let out = f.run(&["submit-prep"], 7);
    assert!(stderr(&out).contains("submit stage has no command"));
    f.workspace("[languages.cpp.submit]\nargv=['unused']\nversion={argv=['unused'],expect='('}\n");
    let out = f.run(&["submit-prep"], 7);
    assert!(stderr(&out).contains("invalid version expect"));
}

#[test]
fn workspace_and_selection_errors_precede_configuration() {
    let f = Fixture::new();
    f.write("user/config.toml", "this is not TOML [");
    fs::remove_file(f.path("cpforge.toml")).unwrap();
    let out = f.run(&["submit-prep", "--source-copy"], 8);
    assert!(stderr(&out).contains("workspace"), "{out:?}");
    f.workspace("");
    fs::remove_file(f.path("problems/p/problem.toml")).unwrap();
    let out = f.run(&["submit-prep", "--source-copy"], 8);
    assert!(stderr(&out).contains("problem"), "{out:?}");
}

#[test]
fn multi_file_and_unknown_kinds_refuse_before_storage() {
    let f = Fixture::new();
    for kind in ["multi-file", "unrecognized-kind"] {
        f.problem(kind, "sources=['main.cpp']\n");
        for stage in [false, true] {
            if stage {
                f.stage(&["{submit_file}"], "");
            } else {
                f.workspace("");
            }
            let out = f.run(&["submit-prep"], 7);
            assert!(
                stderr(&out).contains("unsupported in this version"),
                "{kind}: {out:?}"
            );
            assert!(stderr(&out).contains(kind), "{out:?}");
            assert!(!f.path(".cpforge/runs").exists());
        }
    }
}

#[test]
fn site_submit_reset_reports_source_copy_and_its_origin_without_affecting_other_sites() {
    let f = Fixture::new();
    f.workspace(
        "[languages.cpp.submit]\nargv=['inline']\n[sites.local.languages.cpp]\nsubmit=false\n",
    );
    let output = f.run(&["config", "show", "--origin"], 0);
    let text = String::from_utf8(output.stdout).unwrap();
    let mode = text
        .lines()
        .find(|line| line.starts_with("target.submit_mode ="))
        .unwrap();
    assert!(
        mode.contains("source_copy")
            && mode.contains("cpforge.toml")
            && mode.contains("sites.local.languages.cpp.submit"),
        "{text}"
    );
    assert!(text.contains("target.submit = false"), "{text}");
    assert_eq!(
        f.loaded().submit_mode(false).unwrap(),
        SubmitMode::SourceCopy
    );
    let identity = cpforge::names::ProblemIdentity::parse("atcoder:abc086_a").unwrap();
    let remote = format!("problems/{}/problem.toml", identity.name());
    f.write(&remote, "schema=1\n[problem]\nid='atcoder:abc086_a'\nkind='batch'\n[config]\nlanguage='cpp'\nsources=['main.cpp']\n");
    let before = tree(&f.0);
    let output = Command::new(env!("CARGO_BIN_EXE_cpf"))
        .current_dir(&f.0)
        .arg("--config")
        .arg(f.path("user/config.toml"))
        .args([
            "--problem",
            "atcoder:abc086_a",
            "config",
            "show",
            "--origin",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("target.submit_mode = \"stage\""), "{text}");
    assert_eq!(tree(&f.0), before);
    let loaded = config::load_config(&ConfigRequest {
        environment: Environment::default(),
        config_path: Some(f.path("user/config.toml")),
        current_dir: f.0.clone(),
        workspace_root: Some(f.0.clone()),
        problem_file: Some(f.path(&remote)),
        ..ConfigRequest::default()
    });
    assert_eq!(loaded.submit_mode(false).unwrap(), SubmitMode::Stage);
}

#[test]
fn unknown_submit_profile_is_a_phase_two_error_with_suggestion_before_admission() {
    let f = Fixture::new();
    f.stage(
        &[],
        "profile='judg'\n[languages.cpp.profiles.judge.build]\nargv=['cc']\n",
    );
    let output = f.run(&["submit-prep", "--json"], 7);
    let text = stderr(&output);
    assert!(
        text.contains("languages.cpp.submit.profile") && text.contains("did you mean \"judge\""),
        "{text}"
    );
    assert!(f.loaded().merged().diagnostics.is_empty());
}
