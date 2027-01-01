//! Portable read-only inspection fixtures. Tools are probed, never executed.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

struct Fixture(PathBuf);
impl Fixture {
    fn new(workspace: bool) -> Self {
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let root = std::env::temp_dir().join(format!(
            "cpforge-inspect-{:032x}",
            u128::from_le_bytes(random)
        ));
        fs::create_dir(&root).unwrap();
        let fixture = Self(cpforge::storage::paths::plain(
            &fs::canonicalize(root).unwrap(),
        ));
        fixture.write("user/cpforge/config.toml", "schema = 1\n");
        if workspace {
            fixture.write("cpforge.toml", "schema = 1\n");
        }
        fixture
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&self.0)
            .env("HOME", self.0.join("user"))
            .env("USERPROFILE", self.0.join("user"))
            .env("XDG_CONFIG_HOME", self.0.join("user"))
            .env("APPDATA", self.0.join("user"))
            .env("INSPECTION_INHERITED_SENTINEL", "never-display-this")
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_HOOK_DEPTH");
        command
    }
    fn run(&self, args: &[&str], status: i32) -> Output {
        let before = snapshot(&self.0);
        let output = self.command().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(status), "{output:?}");
        assert_eq!(
            before,
            snapshot(&self.0),
            "inspection changed workspace: {args:?}"
        );
        assert!(!under(&self.0, ".cpforge/lock").exists());
        output
    }
    fn problem(&self, name: &str, config: &str) {
        self.write(
            &format!("problems/{name}/problem.toml"),
            &format!(
                "schema=1\n[problem]\nid='local:{name}'\nkind='unknown-kind'\n[config]\n{config}"
            ),
        );
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn walk(root: &Path, directory: &Path, result: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                result.insert(path.strip_prefix(root).unwrap().to_owned(), None);
                walk(root, &path, result);
            } else {
                result.insert(
                    path.strip_prefix(root).unwrap().to_owned(),
                    Some(fs::read(path).unwrap()),
                );
            }
        }
    }
    let mut result = BTreeMap::new();
    walk(root, root, &mut result);
    result
}
fn json(output: &Output) -> Value {
    assert!(output.stdout.starts_with(b"{\"schema\":1,\"document\":\""));
    assert_eq!(output.stdout.last(), Some(&b'\n'));
    serde_json::from_slice(&output.stdout).unwrap()
}
fn text(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}
/// Join a `/`-separated fixture path per component, so Windows paths use the
/// native separator like the paths cpf reports.
fn under(root: &Path, relative: &str) -> std::path::PathBuf {
    relative
        .split('/')
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

fn native(path: &Path) -> Value {
    serde_json::from_slice(&cpforge::report::wire::encode_native(path.as_os_str())).unwrap()
}

#[test]
fn show_layers_profile_provenance_deferred_and_native_values() {
    let f = Fixture::new(true);
    f.write("user/cpforge/config.toml", "schema=1\ndefault_language='cpp'\n[languages.cpp.run]\nenv={USER_SET='one', REMOVE_ME='user'}\n[languages.cpp.profiles.fast.run]\ndeadline_s=3\n");
    f.write(
        "cpforge.toml",
        "schema=1\n[languages.cpp.run]\nenv={REMOVE_ME=false, WORKSPACE_SET='two'}\n",
    );
    f.problem(
        "A",
        "language='cpp'\n[config.run]\ndeadline_s=7\nenv={PROBLEM_SET='three'}\n",
    );
    let args = [
        "--problem",
        "A",
        "config",
        "show",
        "--profile",
        "fast",
        "--json",
        "--origin",
    ];
    let output = f.run(&args, 0);
    assert!(
        output
            .stdout
            .starts_with(b"{\"schema\":1,\"document\":\"config_show\",")
    );
    assert_eq!(output.stdout, f.run(&args, 0).stdout, "JSON must be stable");
    let doc = json(&output);
    assert_eq!(doc["config"]["target"]["run"]["deadline_s"], "7");
    assert_eq!(doc["config"]["target"]["profile"], "fast");
    assert_eq!(doc["config"]["target"]["run"]["env"]["REMOVE_ME"], false);
    assert_eq!(
        doc["config"]["target"]["run"]["env"]["USER_SET"]["utf8"],
        "one"
    );
    assert_eq!(
        doc["config"]["target"]["run"]["env"]["PROBLEM_SET"]["utf8"],
        "three"
    );
    for path in [
        under(&f.0, "user/cpforge/config.toml"),
        f.0.join("cpforge.toml"),
        under(&f.0, "problems/A/problem.toml"),
    ] {
        assert!(
            doc["origins"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["origin"]["path"] == native(&path) && o["origin"]["line"].is_u64()),
            "{path:?}: {doc}"
        );
    }
    assert!(
        doc["deferred"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["placeholder"] == "artifact")
    );
    assert!(
        doc["deferred"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["placeholder"] == "run_cwd")
    );
    assert!(
        doc["history"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["event"] == "delete")
    );
    let rendered = String::from_utf8(output.stdout).unwrap();
    assert!(!rendered.contains("INSPECTION_INHERITED_SENTINEL"));
    assert!(!rendered.contains("never-display-this"));
    let human = text(&f.run(
        &[
            "config",
            "show",
            "--origin",
            "--profile",
            "fast",
            "--problem",
            "A",
        ],
        0,
    ));
    for expected in [
        "artifact is filled in when the job runs",
        "problem.toml:",
        "config.toml:",
        "cpforge.toml:",
        "built-in",
        "profile",
        "capture check checked",
        "source paths are checked when the job starts",
    ] {
        assert!(human.contains(expected), "missing {expected}: {human}");
    }
}

#[test]
fn outside_workspace_uses_only_builtin_and_user_layers() {
    let f = Fixture::new(false);
    f.write(
        "user/cpforge/config.toml",
        "[languages.python.run]\nenv={ONLY_USER='yes'}\n",
    );
    let doc = json(&f.run(&["config", "show", "--json"], 0));
    assert_eq!(
        doc["config"]["languages"]["python"]["run"]["env"]["ONLY_USER"]["utf8"],
        "yes"
    );
    assert!(doc["config"].get("config").is_none());
    let paths = text(&f.run(&["config", "paths"], 0));
    assert_eq!(paths.lines().count(), 2);
    assert!(paths.contains("built-in:") && paths.contains("user:") && paths.contains("exists"));
    f.run(&["config", "check"], 0);
}

#[test]
fn check_collects_invalid_unused_layers_and_json_failure_has_error_document() {
    let f = Fixture::new(true);
    f.write(
        "user/cpforge/config.toml",
        "[languages.cpp]\nunknown_user_key = true\n",
    );
    f.write(
        "cpforge.toml",
        "[languages.python]\nunknown_workspace_key = true\n",
    );
    let output = f.run(&["config", "check"], 7);
    assert!(output.stdout.is_empty());
    let diagnostics = String::from_utf8(output.stderr).unwrap();
    for expected in [
        "config.toml:",
        "cpforge.toml:",
        "languages.cpp.unknown_user_key",
        "languages.python.unknown_workspace_key",
    ] {
        assert!(diagnostics.contains(expected), "{diagnostics}");
    }
    let output = f.run(&["config", "show", "--json"], 7);
    let doc = json(&output);
    assert_eq!(doc["document"], "error");
    assert_eq!(doc["class"], "config");
    assert_eq!(doc["exit"], 7);
    assert!(doc["diagnostics"].as_array().unwrap().len() >= 2);
    f.run(&["doctor"], 7);
    f.run(&["config", "paths"], 0);
}

#[test]
fn tools_report_found_missing_generated_and_unavailable_without_executing() {
    let f = Fixture::new(true);
    let executable = if cfg!(windows) { "probe.exe" } else { "probe" };
    let tools = f.0.join("tools");
    fs::create_dir(&tools).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_cpf"), tools.join(executable)).unwrap();
    let path = toml_edit::Value::from(tools.to_str().unwrap()).to_string();
    f.write(
        "cpforge.toml",
        &format!(
            "\
[commands.present]\nargv=['{executable}']\nenv={{PATH={path}}}\n\
[commands.missing]\nargv=['cpf-impossible-tool-4967']\nenv={{PATH={path}}}\n\
[commands.generated]\nargv=['{{artifact}}']\nneeds_build=true\n\
[commands.context]\nargv=['{{problem_dir}}/tool']\n\
[commands.tests]\nargv=['{executable}']\nfor_each_test=true\n\
[languages.cpp.profiles.fast.build]\nargv=['{executable}', '{{sources}}']\nenv={{PATH={path}}}\n"
        ),
    );
    let output = text(&f.run(&["config", "check", "--tools"], 0));
    assert!(output.contains("commands.present: found "), "{output}");
    assert!(output.contains("commands.missing: not found"), "{output}");
    assert!(
        output.contains("commands.context: not checkable here"),
        "{output}"
    );
    assert!(
        output.contains("commands.tests: not checkable here"),
        "{output}"
    );
    assert!(
        output.contains("languages.cpp.profiles.fast.build: found "),
        "{output}"
    );
    f.problem("A", "language='cpp'\n");
    let output = text(&f.run(&["--problem", "A", "config", "check", "--tools"], 0));
    assert!(
        output.contains("commands.generated: created when the job runs"),
        "{output}"
    );
    assert!(
        output.contains("languages.cpp.run: created when the job runs"),
        "{output}"
    );
}

#[test]
fn paths_report_selected_files_and_missing_user_file() {
    let f = Fixture::new(true);
    fs::remove_file(under(&f.0, "user/cpforge/config.toml")).unwrap();
    f.problem("B", "language='python'\n");
    let output = text(&f.run(&["--problem", "B", "config", "paths"], 0));
    assert_eq!(output.lines().count(), 4, "{output}");
    assert!(
        output
            .lines()
            .any(|l| l.starts_with("user:") && l.contains("missing"))
    );
    assert!(
        output
            .lines()
            .any(|l| l.starts_with("problem:") && l.contains("exists"))
    );
}

#[test]
fn doctor_is_informative_on_every_platform_and_reports_capture_plans() {
    let f = Fixture::new(true);
    f.write("cpforge.toml", "[languages.shelllang]\nextensions=['sl']\nsources=['main.sl']\nbuild=false\n[languages.shelllang.run]\nshell={interpreter=['sh','-c'], script='true'}\n");
    // Leftover recovery data must remain untouched, even without a lock file.
    f.write(".cpforge/staging/unrelated", "do not recover");
    let output = text(&f.run(&["doctor"], 0));
    let supervisor = if cfg!(any(target_os = "linux", target_os = "macos")) {
        "supervisor: supported"
    } else {
        "supervisor: unavailable"
    };
    for expected in [
        supervisor,
        "doctor: configuration valid",
        "languages.cpp.build:",
        "measurement peak resident memory:",
        "method=",
        "compiled=",
        "probe=",
        "limit address space:",
        "cleanup verification:",
        "collision key Unicode version: 16.0.0",
        "cgroup memory accounting: unavailable",
        "cgroup memory limit: unavailable",
        "cgroup pids limit: unavailable",
        if cfg!(target_os = "linux") {
            "cpu time limit: available"
        } else if cfg!(target_os = "macos") {
            "cpu time limit: unavailable (not validated)"
        } else {
            "cpu time limit: unavailable (unsupported platform)"
        },
        if cfg!(target_os = "macos") {
            "root physical footprint: available"
        } else {
            "root physical footprint: unavailable"
        },
        if cfg!(target_os = "macos") {
            "sampled memory limit: available"
        } else {
            "sampled memory limit: unavailable"
        },
        "capture check unchecked{shell_stage}",
        "informative only",
    ] {
        assert!(output.contains(expected), "missing {expected}: {output}");
    }
    let connected = if cfg!(any(target_os = "linux", target_os = "macos")) {
        "connected runs: compiled=true; probe=available"
    } else {
        "connected runs: compiled=false; probe=unsupported on this platform"
    };
    assert!(output.contains(connected), "{output}");
    // Schema 1 only defines a machine document for config show.
    f.run(&["doctor", "--json"], 2);
    f.run(&["config", "check", "--json"], 2);
}

#[test]
fn explicit_problem_overrides_cwd_and_unresolved_language_is_valid() {
    let f = Fixture::new(true);
    f.problem("A", "language='cpp'\n");
    f.problem("B", "language='python'\n");
    let output = f
        .command()
        .current_dir(under(&f.0, "problems/A"))
        .args(["--problem", "B", "config", "show", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(json(&output)["config"]["target"]["language"], "python");
    f.problem("Unresolved", "");
    f.run(&["--problem", "Unresolved", "config", "check"], 0);
    let doc = json(&f.run(&["--problem", "Unresolved", "config", "show", "--json"], 0));
    assert!(doc["config"].get("target").is_none());
    let doc = json(&f.run(&["--problem", "Missing", "config", "show", "--json"], 7));
    assert_eq!(doc["document"], "error");
}

#[test]
fn phase_two_checks_unused_profiles_and_commands() {
    let f = Fixture::new(true);
    f.write("cpforge.toml", "[languages.extra]\nextensions=['x']\nbuild=false\n[languages.extra.run]\nargv=['unused']\n[languages.extra.profiles.bad.run]\nshell={args=['partial']}\n[commands.incomplete]\ndeadline_s=2\n");
    let output = f.run(&["config", "check"], 7);
    let diagnostics = String::from_utf8(output.stderr).unwrap();
    assert!(
        diagnostics.contains("interpreter") && diagnostics.contains("script"),
        "{diagnostics}"
    );
    assert!(diagnostics.contains("incomplete"), "{diagnostics}");
}

#[test]
fn float_mapping_and_control_character_environment_values_use_canonical_forms() {
    let f = Fixture::new(true);
    f.write(
        "cpforge.toml",
        "[languages.cpp.run]\ndeadline_s=0.0005\nenv={CONTROL='''first\nsecond'''}\n",
    );
    let output = f.run(&["config", "show", "--json"], 0);
    let doc = json(&output);
    let duration = &doc["config"]["languages"]["cpp"]["run"]["deadline_s"];
    assert_eq!(duration["bits"], format!("{:016x}", 0.0005_f64.to_bits()));
    assert!(duration["text"].is_string());
    assert_eq!(
        doc["config"]["languages"]["cpp"]["run"]["env"]["CONTROL"]["bytes_b64"],
        "Zmlyc3QKc2Vjb25k"
    );
    assert!(
        !String::from_utf8(output.stdout)
            .unwrap()
            .contains(":0.0005")
    );
}

#[test]
fn check_reports_warnings_with_provenance_and_never_runs_trusted_hooks() {
    let f = Fixture::new(true);
    let workspace = toml_edit::Value::from(f.0.to_str().unwrap()).to_string();
    let missing =
        toml_edit::Value::from(f.0.join("missing-trusted-workspace").to_str().unwrap()).to_string();
    f.write("user/cpforge/config.toml", &format!("[hooks]\ntrusted_workspaces=[{workspace}, {missing}]\non_switch=['side_effect']\nafter_test=['side_effect']\n[commands.side_effect]\nargv=['cpf', 'init', 'unexpected']\n"));
    let output = f.run(&["config", "check"], 0);
    let diagnostics = String::from_utf8(output.stderr).unwrap();
    for expected in [
        "warning",
        "config.toml:",
        "hooks.trusted_workspaces",
        "cannot be canonicalised",
    ] {
        assert!(diagnostics.contains(expected), "{diagnostics}");
    }
    f.run(&["config", "show"], 0);
    f.run(&["doctor"], 0);
}

#[test]
fn override_config_does_not_read_default_user_and_paths_stay_informative() {
    let f = Fixture::new(true);
    f.write("user/cpforge/config.toml", "this is invalid TOML !");
    f.write(
        "replacement.toml",
        "[languages.cpp.run]\nenv={REPLACEMENT='yes'}\n",
    );
    let doc = json(&f.run(
        &["--config", "replacement.toml", "config", "show", "--json"],
        0,
    ));
    assert_eq!(doc["hooks_disabled_by_config_override"], true);
    assert_eq!(
        doc["config"]["languages"]["cpp"]["run"]["env"]["REPLACEMENT"]["utf8"],
        "yes"
    );
    let paths = text(&f.run(&["--config", "replacement.toml", "config", "paths"], 0));
    assert!(paths.contains("user (--config):") && paths.contains("replacement.toml"));
    f.run(&["--config", "missing.toml", "config", "check"], 7);
    let doc = json(&f.run(&["--config", "missing.toml", "config", "show", "--json"], 7));
    assert_eq!(doc["document"], "error");
    f.run(&["--problem", "Missing", "config", "paths"], 0);
}

#[test]
fn malformed_problem_does_not_hide_other_layer_errors() {
    let f = Fixture::new(true);
    f.write("user/cpforge/config.toml", "unknown_user_key=true\n");
    f.write("cpforge.toml", "unknown_workspace_key=true\n");
    f.write(
        "problems/A/problem.toml",
        "[problem]\nid='local:A'\n[config\n",
    );
    let output = f.run(&["--problem", "A", "config", "check"], 7);
    let diagnostics = String::from_utf8(output.stderr).unwrap();
    for expected in ["unknown_user_key", "unknown_workspace_key", "problem.toml"] {
        assert!(diagnostics.contains(expected), "{diagnostics}");
    }
    let doc = json(&f.run(&["--problem", "A", "config", "show", "--json"], 7));
    assert_eq!(doc["document"], "error");
    assert_eq!(doc["diagnostics"].as_array().unwrap().len(), 3, "{doc}");
    let paths = text(&f.run(&["--problem", "A", "config", "paths"], 0));
    assert!(
        paths
            .lines()
            .any(|line| line.starts_with("problem:") && line.contains("exists"))
    );
}

#[cfg(unix)]
#[test]
fn warning_with_broken_stderr_preserves_status_and_machine_output() {
    use std::os::unix::process::CommandExt;

    let w = Fixture::new(true);
    w.write(
        "problems/p/problem.toml",
        "schema = 1\n[problem]\nid = 'local:p'\ncreated_at = '2026-11-24T23:30:00.000Z'\n",
    );
    for args in [
        vec!["ls", "--created", "2026-11-24", "--json"],
        vec!["search", "p", "--created", "2026-11-24", "--json"],
    ] {
        let mut command = w.command();
        command.args(&args).env("TZ", "Nowhere/Invalid");
        let expected = command.output().unwrap();
        assert_eq!(expected.status.code(), Some(0), "{expected:?}");
        assert!(
            String::from_utf8_lossy(&expected.stderr)
                .contains("cpf: warning: time zone lookup failed:")
        );
        // Create the broken pipe only in the child, so no sibling spawn can
        // inherit its reader. Closing fd 2 alone would be repaired to /dev/null.
        // SAFETY: the callback uses only async-signal-safe descriptor operations.
        unsafe {
            command.pre_exec(|| {
                let mut fds = [-1; 2];
                if libc::pipe(fds.as_mut_ptr()) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                libc::close(fds[0]);
                if libc::dup2(fds[1], 2) < 0 {
                    let error = std::io::Error::last_os_error();
                    libc::close(fds[1]);
                    return Err(error);
                }
                libc::close(fds[1]);
                Ok(())
            });
        }
        let actual = command.output().unwrap();
        assert_eq!(actual.status, expected.status, "{actual:?}");
        assert_eq!(actual.stdout, expected.stdout);
        assert!(actual.stderr.is_empty(), "{actual:?}");
    }
}

#[test]
fn status_and_archive_effective_values_have_exact_origins() {
    let f = Fixture::new(true);
    f.write(
        "user/cpforge/config.toml",
        "schema=1\n[status]\nvalues=['wa']\n[archive]\ndiscard=['stress']\n",
    );
    for (workspace, statuses, discard, file, line) in [
        (
            "schema=1\n",
            serde_json::json!(["wa"]),
            serde_json::json!(["stress"]),
            "user/cpforge/config.toml",
            3,
        ),
        (
            "schema=1\n[status]\nvalues=['x']\n[archive]\ndiscard=['tests:sample']\n",
            serde_json::json!(["x"]),
            serde_json::json!(["tests:sample"]),
            "cpforge.toml",
            3,
        ),
        (
            "schema=1\n[status]\nvalues=[]\n[archive]\ndiscard=[]\n",
            serde_json::json!([]),
            serde_json::json!([]),
            "cpforge.toml",
            3,
        ),
    ] {
        f.write("cpforge.toml", workspace);
        let doc = json(&f.run(&["config", "show", "--json", "--origin"], 0));
        assert_eq!(doc["config"]["status"]["values"], statuses);
        assert_eq!(doc["config"]["archive"]["discard"], discard);
        for (path, expected_line) in [
            (serde_json::json!(["status", "values"]), line),
            (serde_json::json!(["archive", "discard"]), 5),
        ] {
            let origin = doc["origins"]
                .as_array()
                .unwrap()
                .iter()
                .find(|o| o["path"] == path)
                .unwrap();
            assert_eq!(origin["origin"]["kind"], "file");
            assert_eq!(origin["origin"]["path"], native(&under(&f.0, file)));
            assert_eq!(origin["origin"]["line"], expected_line);
        }
    }
    f.write("user/cpforge/config.toml", "schema=1\n");
    f.write("cpforge.toml", "schema=1\n");
    let doc = json(&f.run(&["config", "show", "--json", "--origin"], 0));
    assert_eq!(
        doc["config"]["archive"],
        serde_json::json!({
            "roots": [], "layout": "{site}/{problem_id}",
            "contest_layout": "{site}/contests/{contest_id}", "keep": [], "discard": [],
            "cleanup": "trash", "on_existing": "error", "quarantine": {"retention_days": "30"},
        })
    );
    for path in [
        vec!["archive", "roots"],
        vec!["archive", "layout"],
        vec!["archive", "contest_layout"],
        vec!["archive", "keep"],
        vec!["archive", "discard"],
        vec!["archive", "cleanup"],
        vec!["archive", "on_existing"],
        vec!["archive", "quarantine", "retention_days"],
    ] {
        let path = serde_json::json!(path);
        let origin = doc["origins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["path"] == path)
            .unwrap();
        assert_eq!(origin["origin"], serde_json::json!({"kind": "built_in"}));
    }
    for explicit in [false, true] {
        let root = under(&f.0, "archive-first");
        let other = under(&f.0, "archive-second");
        let roots = format!(
            "roots=[{}, {}]\n",
            serde_json::to_string(root.to_str().unwrap()).unwrap(),
            serde_json::to_string(other.to_str().unwrap()).unwrap()
        );
        let default = if explicit {
            format!(
                "default_root={}\n",
                serde_json::to_string(other.to_str().unwrap()).unwrap()
            )
        } else {
            String::new()
        };
        f.write(
            "cpforge.toml",
            &format!("schema=1\n[archive]\n{roots}{default}"),
        );
        let doc = json(&f.run(&["config", "show", "--json", "--origin"], 0));
        assert_eq!(
            doc["config"]["archive"]["default_root"],
            native(if explicit { &other } else { &root })
        );
        let origins = doc["origins"].as_array().unwrap();
        let origin = &origins
            .iter()
            .find(|o| o["path"] == serde_json::json!(["archive", "default_root"]))
            .unwrap()["origin"];
        if explicit {
            assert_eq!(origin["kind"], "file");
            assert_eq!(origin["path"], native(&under(&f.0, "cpforge.toml")));
            assert_eq!(origin["line"], 4);
        } else {
            let first_origin = &origins
                .iter()
                .find(|o| o["path"] == serde_json::json!(["archive", "roots", "0"]))
                .unwrap()["origin"];
            assert_eq!(
                origin,
                &serde_json::json!({"kind":"derived", "inputs":[first_origin]})
            );
        }
    }
}

#[test]
fn build_cache_policy_is_inspectable_and_check_never_creates_a_cache() {
    let f = Fixture::new(true);
    f.write("cpforge.toml", "schema=1\ndefault_language='cpp'\n[build]\ncache=true\ncache_salt='local'\ncache_bytes='2GiB'\ncache_env=['CUSTOM_SDK']\n");
    let doc = json(&f.run(&["config", "show", "--json", "--origin"], 0));
    assert_eq!(doc["config"]["build_cache"]["cache"], true);
    assert_eq!(doc["config"]["build_cache"]["cache_salt"], "local");
    assert!(doc["config"]["build_cache"]["cache_env"].is_array());
    assert_eq!(doc["config"]["build_cache"]["eligibility"], "eligible");
    assert!(doc["config"]["target"]["build"].get("cache").is_none());
    f.run(&["config", "check"], 0);
    assert!(!f.0.join(".cpforge").join("cache").exists());
    f.write(
        "cpforge.toml",
        "schema=1\n[build.windows]\ncache_salt=1\ncache_bytes=0\ncache_env=['CPF_JOB_ID']\n",
    );
    f.run(&["config", "check"], 7);
    assert!(!f.0.join(".cpforge").join("cache").exists());
}

#[test]
fn doctor_reports_tool_owned_layout_without_a_configuration_key() {
    let f = Fixture::new(true);
    let value = json(&f.run(&["config", "show", "--json"], 0));
    assert!(value["config"]["workspace"].get("layout").is_none());
    assert!(String::from_utf8_lossy(&f.run(&["doctor"], 0).stdout).contains("layout: flat"));
    for layout in ["site", "flat"] {
        f.write(
            ".cpforge/layout.toml",
            &format!("schema=1\nlayout='{layout}'\n"),
        );
        let value = json(&f.run(&["config", "show", "--json", "--origin"], 0));
        assert!(value["config"]["workspace"].get("layout").is_none());
        assert!(
            String::from_utf8_lossy(&f.run(&["doctor"], 0).stdout)
                .contains(&format!("layout: {layout}"))
        );
    }
    f.write(".cpforge/layout.toml", "schema=2\n");
    f.run(&["doctor"], 8);
    fs::remove_file(f.0.join(".cpforge").join("layout.toml")).unwrap();
    f.write("cpforge.toml", "[workspace]\nlayout='site'\n");
    f.run(&["config", "check"], 7);
}

#[test]
fn show_matched_site_and_site_profile_origins() {
    let f = Fixture::new(true);
    f.problem("A", "language='cpp'");
    f.write("user/cpforge/config.toml", "schema=1\n[sites.local.languages.cpp.build]\nargv=['site-compiler']\n[sites.local.languages.cpp.profiles.site_debug.build]\nargv=['site-debug-compiler']\n");
    let output = f.run(
        &[
            "--problem",
            "A",
            "config",
            "show",
            "--origin",
            "--profile",
            "site_debug",
            "--json",
        ],
        0,
    );
    let doc = json(&output);
    assert_eq!(doc["config"]["matched_site"], "local");
    assert_eq!(
        doc["config"]["target"]["build"]["argv"][0]["utf8"],
        "site-debug-compiler"
    );
    assert_eq!(
        doc["config"]["languages"]["cpp"]["profiles"]["site_debug"]["build"]["argv"][0]["utf8"],
        "site-debug-compiler"
    );
    let human = text(&f.run(
        &[
            "--problem",
            "A",
            "config",
            "show",
            "--origin",
            "--profile",
            "site_debug",
        ],
        0,
    ));
    assert!(human.contains("matched_site = \"local\""), "{human}");
    assert!(
        human.contains("sites.local.languages.cpp.profiles.site_debug.build.argv"),
        "{human}"
    );
}

#[test]
fn ui_keys_check_and_scoped_show_share_validation_and_origins() {
    let f = Fixture::new(true);
    f.write(
        "user/cpforge/config.toml",
        r#"
[commands.my-check]
argv = ["checker"]
[ui.keys]
leader = "ctrl-a"
[ui.keys.workspace]
"leader f" = "filter"
t = "none"
x = { command = "my-check" }
"ctrl-r" = { mode = "review" }
[ui.keys.mode.review]
j = "move_down"
"#,
    );
    let check = text(&f.run(&["config", "check"], 0));
    let show = text(&f.run(&["config", "show", "ui.keys"], 0));
    // `config check` lists only the user's own bindings; every line it prints
    // appears in `config show ui.keys`, which adds the defaults.
    assert!(!check.contains("# default"), "{check}");
    for line in check
        .lines()
        .filter(|line| !line.is_empty() && *line != "configuration: valid")
    {
        assert!(show.contains(line), "{line}\n{show}");
    }
    for value in [
        "ctrl-a f",
        "# user:",
        "[ui.keys.workspace]",
        "[ui.keys.mode.review]",
        "my-check",
    ] {
        assert!(check.contains(value), "{check}");
    }
    for value in [
        "ctrl-a f",
        "# user:",
        "# default",
        "[ui.keys.workspace]",
        "[ui.keys.mode.review]",
        "my-check",
    ] {
        assert!(show.contains(value), "{show}");
    }
    let doc = json(&f.run(&["config", "show", "ui.keys", "--json"], 0));
    assert!(
        doc["config"]["ui"]["keys"]["workspace"]
            .get("ctrl-a f")
            .is_some()
    );
    assert!(doc["config"]["ui"]["keys"]["workspace"].get("t").is_none());
    assert!(doc["origins"].is_array());
    assert_eq!(
        doc["config"]["ui"]["keys"]["workspace"]["ctrl-r"]["mode"],
        "review"
    );
    f.write(
        "user/cpforge/config.toml",
        "[ui.keys.workspace]\nx={command='missing'}",
    );
    for command in [&["config", "check"][..], &["config", "show", "ui.keys"][..]] {
        let output = f.run(command, 7);
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("ui.keys.workspace.x.command"), "{stderr}");
    }
}

#[test]
fn workspace_ui_keys_are_rejected_as_user_settings() {
    let f = Fixture::new(true);
    f.write("cpforge.toml", "[ui.keys.workspace]\nt='quit'");
    let output = f.run(&["config", "check"], 7);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ui.keys is a user setting"), "{stderr}");
}

#[test]
fn contest_refresh_default_and_workspace_override_are_visible() {
    let f = Fixture::new(true);
    let value = json(&f.run(&["config", "show", "--json"], 0));
    assert_eq!(value["config"]["contests"]["refresh_hours"], "6");
    f.write(
        "user/cpforge/config.toml",
        "schema=1\n[contests]\nrefresh_hours=0.5\n",
    );
    let value = json(&f.run(&["config", "show", "--json"], 0));
    assert_eq!(
        value["config"]["contests"]["refresh_hours"]["bits"],
        format!("{:016x}", 0.5_f64.to_bits())
    );
    f.write("cpforge.toml", "schema=1\n[contests]\nrefresh_hours=0\n");
    let value = json(&f.run(&["config", "show", "--json"], 0));
    assert_eq!(value["config"]["contests"]["refresh_hours"], "0");
}

#[test]
fn ui_theme_show_normalizes_styles_and_reports_origins_in_text_and_json() {
    let f = Fixture::new(true);
    f.write("theme.toml", "[ui.theme]\npreset='light'\n[ui.theme.styles]\nselection='ITALIC bg:#ABCDEF'\npassed='none'\n");
    let args = ["--config", "theme.toml", "config", "show", "ui.theme"];
    let mut command = f.command();
    let output = command.args(args).env_remove("COLORTERM").output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let output = text(&output);
    for expected in [
        "[ui.theme]",
        "preset = \"light\" # user:",
        "text = \"default\" # preset",
        "selection = \"bg:#abcdef italic\" # user:",
        "passed = \"none\" # user:",
        "dim = \"bright-black dim\" # preset",
    ] {
        assert!(output.contains(expected), "{output}");
    }
    let output = f
        .command()
        .args(args)
        .arg("--json")
        .env_remove("COLORTERM")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let doc = json(&output);
    assert_eq!(doc["config"]["ui"]["theme"]["preset"], "light");
    let styles = &doc["config"]["ui"]["theme"]["styles"];
    assert_eq!(styles.as_object().unwrap().len(), 20);
    assert_eq!(styles["selection"], "bg:#abcdef italic");
    assert_eq!(styles["passed"], "none");
    for (role, expected) in [
        ("text", "preset"),
        ("selection", "user"),
        ("passed", "user"),
    ] {
        let origin = doc["origins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["path"] == serde_json::json!(["ui", "theme", "styles", role]))
            .unwrap();
        assert_eq!(origin["origin"]["kind"], expected);
        if expected == "user" {
            assert_eq!(origin["origin"]["source"]["kind"], "file");
        }
    }
    // Inspection describes the configured palette even when CLI color is off.
    let output = f
        .command()
        .args(args)
        .args(["--color", "never"])
        .env("NO_COLOR", "1")
        .env_remove("COLORTERM")
        .output()
        .unwrap();
    assert_eq!(
        text(&output),
        text(
            &f.command()
                .args(args)
                .env_remove("COLORTERM")
                .output()
                .unwrap()
        )
    );
}

#[test]
fn ui_theme_defaults_show_every_role_with_preset_origins_and_terminal_capabilities() {
    let f = Fixture::new(false);
    for (colorterm, selection) in [("256color", "bg:bright-black"), ("24bit", "bg:#1e2830")] {
        let output = f
            .command()
            .args(["config", "show", "ui.theme", "--json"])
            .env("COLORTERM", colorterm)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let doc = json(&output);
        assert_eq!(doc["config"]["ui"]["theme"]["preset"], "dark");
        let styles = &doc["config"]["ui"]["theme"]["styles"];
        assert_eq!(styles.as_object().unwrap().len(), 20);
        assert_eq!(styles["selection"], selection);
        assert_eq!(styles["text"], "default");
        let origins = doc["origins"].as_array().unwrap();
        assert_eq!(origins.len(), 21);
        assert!(
            origins
                .iter()
                .all(|origin| origin["origin"]["kind"] == "preset")
        );
    }
}

#[test]
fn ui_theme_config_check_rejects_bad_styles_and_workspace_settings() {
    let f = Fixture::new(true);
    for (settings, path, message) in [
        ("[ui]\ntheme=5", "ui.theme", "theme table"),
        ("[ui.theme]\npreset=5", "ui.theme.preset", "preset string"),
        ("[ui.theme]\nstyles=[]", "ui.theme.styles", "styles table"),
        (
            "[ui.theme]\npreset='wat'",
            "ui.theme.preset",
            "unknown theme preset",
        ),
        (
            "[ui.theme.styles]\nacccent='red'",
            "ui.theme.styles.acccent",
            "did you mean",
        ),
        (
            "[ui.theme.styles]\ntext='blink'",
            "ui.theme.styles.text",
            "invalid color",
        ),
        (
            "[ui.theme.styles]\ntext='#12'",
            "ui.theme.styles.text",
            "invalid RGB",
        ),
        (
            "[ui.theme.styles]\ntext='256'",
            "ui.theme.styles.text",
            "0..=255",
        ),
        (
            "[ui.theme.styles]\ntext='red blue'",
            "ui.theme.styles.text",
            "duplicate foreground",
        ),
        (
            "[ui.theme.styles]\ntext='bg:red bg:blue'",
            "ui.theme.styles.text",
            "duplicate background",
        ),
        (
            "[ui.theme.styles]\ntext='bold BOLD'",
            "ui.theme.styles.text",
            "duplicate modifier",
        ),
        (
            "[ui.theme.styles]\ntext='none bold'",
            "ui.theme.styles.text",
            "stand alone",
        ),
        (
            "[ui.theme.styles]\ntext=''",
            "ui.theme.styles.text",
            "empty style",
        ),
        (
            "[ui.theme.styles]\ntext=42",
            "ui.theme.styles.text",
            "style string",
        ),
        (
            "[ui.theme]\nother=true",
            "ui.theme.other",
            "unknown UI theme setting",
        ),
    ] {
        f.write("user/cpforge/config.toml", settings);
        let output = f.run(&["config", "check"], 7);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(path) && stderr.contains(message),
            "{stderr}"
        );
        assert!(stderr.contains("config.toml:"), "{stderr}");
    }
    f.write("user/cpforge/config.toml", "");
    f.write("cpforge.toml", "[ui.theme]\npreset='light'");
    let output = f.run(&["config", "check"], 7);
    assert!(String::from_utf8_lossy(&output.stderr).contains("ui.keys is a user setting"));
    f.write("cpforge.toml", "schema=1\n");
    f.problem("A", "[config.ui.theme]\npreset='light'");
    let output = f.run(&["--problem", "A", "config", "check"], 7);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ui.keys is a user setting"), "{stderr}");
    assert!(stderr.contains("problem.toml:"), "{stderr}");
}

#[test]
fn ui_hyperlinks_boolean_is_user_only_and_checked() {
    let f = Fixture::new(true);
    for value in ["true", "false"] {
        f.write(
            "user/cpforge/config.toml",
            &format!("schema=1\n[ui]\nhyperlinks={value}\n"),
        );
        f.run(&["config", "check"], 0);
    }
    f.write(
        "user/cpforge/config.toml",
        "schema=1\n[ui]\nhyperlinks='yes'\n",
    );
    let output = f.run(&["config", "check"], 7);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ui.hyperlinks") && stderr.contains("boolean"),
        "{stderr}"
    );
    f.write("user/cpforge/config.toml", "schema=1\n");
    f.write("cpforge.toml", "schema=1\n[ui]\nhyperlinks=false\n");
    let output = f.run(&["config", "check"], 7);
    assert!(String::from_utf8_lossy(&output.stderr).contains("ui.keys is a user setting"));
}
