//! The positive and negative cases traverse the same real engine and checker.
use super::*;
use std::path::Path;

#[cfg(feature = "storage-test-hooks")]
fn wait_until(child: &mut std::process::Child, seconds: u64, ready: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(seconds);
    while !ready() {
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            panic!("submit observation exceeded real-time watchdog");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(super) struct Tested {
    pub(super) f: Fixture,
    pub(super) base: Directory,
}
impl Tested {
    pub(super) fn new() -> Self {
        let t = Self {
            f: Fixture::new(),
            base: Directory::new(),
        };
        t.f.write("problems/p/main.cpp", "#include <iostream>\n#include \"lib.h\"\nint main() { int x; std::cin >> x; std::cout << answer(x) << '\\n'; }\n");
        t.f.write("problems/p/lib.h", "int answer(int x) { return x * 2; }\n");
        t.f.write("problems/p/checker.cpp", "#include <fstream>\nint main(int n, char** a) { if(n != 4) return 3; int x,y; std::ifstream(a[2]) >> x; std::ifstream(a[3]) >> y; return x == y ? 0 : 1; }\n");
        t.config("cpp", "");
        t.problem(
            "cpp",
            "sources=['main.cpp']\nsupport_files=['lib.h']\n",
            true,
        );
        let mut catalog = String::from("schema=1\n");
        for i in 1..=3 {
            catalog.push_str(&format!("[[test]]\nid='t{i}'\ninput='tests/t{i}.in'\nanswer='tests/t{i}.ans'\norigin='custom'\nenabled=true\n"));
            t.f.write(&format!("problems/p/tests/t{i}.in"), format!("{i}\n"));
            t.f.write(
                &format!("problems/p/tests/t{i}.ans"),
                format!("{}\n", i * 2),
            );
        }
        t.f.write("problems/p/tests.toml", catalog);
        t
    }
    pub(super) fn config(&self, language: &str, settings: &str) {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("submit")
            .join("distill.py");
        let script = toml_edit::Value::from(script.to_str().unwrap());
        let base = toml_edit::Value::from(self.base.0.to_str().unwrap());
        self.f.write("cpforge.toml", format!("schema=1\ndefault_language='{language}'\n[submit]\ntest_dir={base}\n[languages.{language}.submit]\nargv=['python3',{script},'-o','{{submit_file}}','{{solution_sources}}']\nversion={{argv=['python3',{script},'--version'],expect='^distill 1\\.4\\.'}}\n{settings}"));
    }
    pub(super) fn problem(&self, language: &str, settings: &str, checker: bool) {
        let check = if checker {
            "[check]\nkind='checker'\nchecker={sources=['checker.cpp'],language='cpp',profile='simple'}\n"
        } else {
            ""
        };
        self.f.write("problems/p/problem.toml", format!("schema=1\n[problem]\nid='local:p'\nkind='batch'\n{check}[config]\nlanguage='{language}'\n{settings}"));
    }
    pub(super) fn report(&self, settings: &[(&str, &str)], code: i32) -> Value {
        let output = self.f.run(&["--json"], settings, code);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["document"], "job_report");
        assert!(report["fact"].is_null());
        assert_eq!(report["hooks"], serde_json::json!([]));
        report
    }
    fn removed(&self, report: &Value) {
        assert_eq!(report["submission"]["external_dir"]["state"], "removed");
        assert_eq!(fs::read_dir(&self.base.0).unwrap().count(), 0);
        let job = self
            .f
            .path(".cpforge/runs")
            .join(report["job"]["id"].as_str().unwrap());
        assert!(!job.join("submit").join("external.toml").exists());
    }
    fn tests(&self, report: &Value, expected: &str) {
        assert_eq!(report["tests"].as_array().unwrap().len(), 3);
        for test in report["tests"].as_array().unwrap() {
            assert_eq!(test["verdict"]["kind"], expected, "{test}");
        }
    }
}

#[test]
fn second_output_is_listed_after_the_tested_primary_without_another_build() {
    let t = Tested::new();
    let output = t.f.run(&["--json"], &[("CPF_DISTILL_MODE", "second")], 0);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let submission = &report["submission"];
    let id = submission["id"].as_str().unwrap();
    let files = t.f.path(".cpforge/submit/p").join(id).join("files");
    let main_bytes = fs::read(files.join("main.cpp")).unwrap().len();
    let full_bytes = fs::read(files.join("full.cpp")).unwrap().len();
    assert!(main_bytes < 1024 && full_bytes < 1024);
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        format!(
            "Prepared local:p (submission tool, tested; version {id})\npath: {} ({main_bytes} bytes)\nalso: {} ({full_bytes} bytes)\n",
            files
                .join("main.cpp")
                .strip_prefix(&t.f.0.0)
                .unwrap()
                .display(),
            files
                .join("full.cpp")
                .strip_prefix(&t.f.0.0)
                .unwrap()
                .display(),
        )
    );
    assert_eq!(submission["tested"], true);
    assert_eq!(submission["files_count"], 2);
    assert_eq!(submission["files"][0]["path"]["head"]["utf8"], "full.cpp");
    assert_eq!(submission["files"][1]["path"]["head"]["utf8"], "main.cpp");
    assert_eq!(submission["files"][0]["bytes"], full_bytes.to_string());
    assert_eq!(submission["files"][1]["bytes"], main_bytes.to_string());
    let manifest = t.f.manifest(&report);
    let artifacts = manifest["file"].as_array_of_tables().unwrap();
    assert_eq!(artifacts.len(), 2);
    assert_eq!(artifacts.get(0).unwrap()["path"].as_str(), Some("full.cpp"));
    assert_eq!(artifacts.get(1).unwrap()["path"].as_str(), Some("main.cpp"));
    assert!(
        fs::read_to_string(files.join("full.cpp"))
            .unwrap()
            .contains("#error")
    );
    assert_eq!(report["executions"].as_array().unwrap().len(), 10);
    assert_eq!(
        report["executions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|execution| execution["stage"] == "build")
            .count(),
        2 // One solution build and one checker build, as with a single output.
    );
    t.tests(&report, "passed");
    t.removed(&report);
}

#[test]
fn several_stage_outputs_without_a_primary_only_print_the_files_directory() {
    let t = Tested::new();
    let config = fs::read_to_string(t.f.path("cpforge.toml"))
        .unwrap()
        .replace("{submit_file}", "{submit_dir}/main.cpp");
    t.f.write("cpforge.toml", config);
    let output = t.f.run(
        &["--no-test", "--json"],
        &[("CPF_DISTILL_MODE", "second")],
        0,
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let id = report["submission"]["id"].as_str().unwrap();
    let files = t.f.path(".cpforge/submit/p").join(id).join("files");
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        format!(
            "Prepared local:p (submission tool, untested; version {id})\npath: {}\n",
            files.strip_prefix(&t.f.0.0).unwrap().display()
        )
    );
    assert!(report["submission"]["primary"].is_null());
    assert_eq!(report["submission"]["files_count"], 2);
    assert_eq!(report["executions"].as_array().unwrap().len(), 2);
}

#[test]
fn other_stage_files_are_bounded_and_follow_relative_path_byte_order() {
    let t = Tested::new();
    t.f.write("problems/p/main.cpp", "x".repeat(42183));
    let output = t.f.run(
        &["--no-test", "--json"],
        &[("CPF_DISTILL_MODE", "extras")],
        0,
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let id = report["submission"]["id"].as_str().unwrap();
    let files = t.f.path(".cpforge/submit/p").join(id).join("files");
    let mut expected = format!(
        "Prepared local:p (submission tool, untested; version {id})\npath: {} (42183 bytes, 41.2 KiB)\n",
        files
            .join("main.cpp")
            .strip_prefix(&t.f.0.0)
            .unwrap()
            .display()
    );
    assert_eq!(fs::read(files.join("main.cpp")).unwrap().len(), 42183);
    for index in 0..16 {
        expected.push_str(&format!(
            "also: {} (42183 bytes, 41.2 KiB)\n",
            files
                .join("extra")
                .join(format!("f{index:02}.cpp"))
                .strip_prefix(&t.f.0.0)
                .unwrap()
                .display()
        ));
        assert_eq!(
            fs::read(files.join("extra").join(format!("f{index:02}.cpp")))
                .unwrap()
                .len(),
            42183
        );
        assert_eq!(report["submission"]["files"][index]["bytes"], "42183");
    }
    expected.push_str(&format!(
        "also: … and 4 more files in {}\n",
        files.strip_prefix(&t.f.0.0).unwrap().display()
    ));
    assert_eq!(String::from_utf8(output.stderr).unwrap(), expected);
    assert_eq!(report["submission"]["files_count"], 21);
    assert_eq!(
        t.f.manifest(&report)["file"]
            .as_array_of_tables()
            .unwrap()
            .len(),
        21
    );
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn unpublished_outputs_do_not_get_also_lines() {
    let t = Tested::new();
    let output = t.f.run(
        &["--no-test", "--json"],
        &[
            ("CPF_DISTILL_MODE", "second"),
            ("CPF_STORAGE_SUBMIT_EXISTS", "3"),
        ],
        8,
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["submission"]["publication"]["kind"], "not_published");
    assert_eq!(report["submission"]["files_count"], 2);
    let path = report["submission"]["path"]["head"]["utf8"]
        .as_str()
        .unwrap();
    assert!(Path::new(path).is_dir());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .lines()
            .any(|line| line
                == format!(
                    "rejected file: {}",
                    Path::new(path).strip_prefix(&t.f.0.0).unwrap().display()
                ))
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("also:"));
}

#[test]
fn inline_artifact_passes_checker_and_leaky_artifact_fails_at_the_seam() {
    let t = Tested::new();
    let report = t.report(&[], 0);
    assert_eq!(report["result"]["verdict"], "passed");
    assert_eq!(report["executions"].as_array().unwrap().len(), 10);
    assert_eq!(report["result"]["counts"]["primary"]["started"], 10);
    let stages: Vec<_> = report["executions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|execution| execution["stage"].as_str().unwrap())
        .collect();
    assert_eq!(
        stages,
        [
            "submit_probe",
            "submit",
            "build",
            "build",
            "run",
            "checker",
            "run",
            "checker",
            "run",
            "checker"
        ]
    );
    t.tests(&report, "passed");
    assert_eq!(report["submission"]["tested"], true);
    assert_eq!(report["submission"]["test_check"]["kind"], "checked");
    assert_manifest_hashes(&t.f, &report);
    let manifest = t.f.manifest(&report);
    assert_eq!(manifest["test"]["verdict"].as_str(), Some("passed"));
    assert_eq!(manifest["test"]["tests"].as_integer(), Some(3));
    assert_eq!(manifest["tested"].as_bool(), Some(true));
    assert!(
        !fs::read_to_string(
            report["submission"]["path"]["head"]["utf8"]
                .as_str()
                .unwrap()
        )
        .unwrap()
        .contains("#include \"lib.h\"")
    );
    t.removed(&report);
    let current = fs::read(t.f.path(".cpforge/submit/p/current")).unwrap();
    let failed = t.report(&[("CPF_DISTILL_MODE", "leaky")], 3);
    assert_eq!(failed["result"]["verdict"], "build_failed");
    assert_eq!(
        failed["roles"][0]["build"]["result"]["reason"],
        "build_not_succeeded"
    );
    assert_eq!(
        fs::read(t.f.path(".cpforge/submit/p/current")).unwrap(),
        current
    );
    let job =
        t.f.path(".cpforge/runs")
            .join(failed["job"]["id"].as_str().unwrap());
    assert!(job.join("inputs").join("src").join("lib.h").is_file());
    assert!(
        fs::read_to_string(job.join("r00002").join("out").join("stderr"))
            .unwrap()
            .contains("lib.h")
    );
    t.removed(&failed);
    // The original source remains usable with exactly the same checker.
    let mut control = Command::new(env!("CARGO_BIN_EXE_cpf"));
    control
        .current_dir(&t.f.0.0)
        .arg("--config")
        .arg(t.f.path("user.toml"))
        .args(["--problem", "p", "test", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = Fixture::finish(control.spawn().unwrap());
    assert!(output.status.success(), "{output:?}");
    let control: Value = serde_json::from_slice(&output.stdout).unwrap();
    t.tests(&control, "passed");
}

#[test]
fn two_pass_artifact_testing_builds_once_and_preserves_bridge_and_passes() {
    let t = Tested::new();
    t.f.write("problems/p/main.cpp", "#include <cstdlib>\n#include <fstream>\n#include <iostream>\n#include <string>\n#include \"lib.h\"\nint main() { const char* run = std::getenv(\"CPF_RUN\"); if (!run) return 7; int x; if (!(std::cin >> x)) return 8; if (std::string(run) == \"1\") { std::ofstream(\"scratch\") << x; std::cout << answer(x) << '\\n'; } else { if (std::ifstream(\"scratch\").good()) return 9; std::cout << x << '\\n'; } }\n");
    t.f.write("problems/p/bridge.py", "import os, pathlib, sys\nassert 'CPF_RUN' not in os.environ\nassert len(sys.argv) == 6 and sys.argv[5] == '-appes'\nassert pathlib.Path(sys.argv[3]).read_bytes() == b''\nsys.stdout.buffer.write(pathlib.Path(sys.argv[2]).read_bytes())\npathlib.Path(sys.argv[4]).write_text('<result outcome=\"accepted\"/>')\n");
    t.f.write("problems/p/checker.cpp", "#include <fstream>\nint main(int n, char** a) { if(n != 5) return 3; int x,y,z; std::ifstream(a[2]) >> x; std::ifstream(a[3]) >> y; std::ifstream(a[4]) >> z; return x == y && y == z ? 0 : 1; }\n");
    let config = fs::read_to_string(t.f.path("problems/p/problem.toml"))
        .unwrap()
        .replace("kind='batch'", "kind='run_twice'");
    t.f.write("problems/p/problem.toml", format!("{config}\n[check.run_twice]\nbridge={{sources=['bridge.py'],language='python',profile='testlib'}}\nchecker_run1=true\n"));
    let report = t.report(&[], 0);
    cpforge::report::wire::read::read_document_kind(&serde_json::to_vec(&report).unwrap()).unwrap();
    assert_eq!(report["submission"]["tested"], true);
    assert_eq!(report["problem"]["kind"], "run_twice");
    assert_eq!(
        report["executions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["role"]["kind"] == "build")
            .count(),
        1
    );
    for test in report["tests"].as_array().unwrap() {
        assert_eq!(test["verdict"]["kind"], "passed");
        assert!(test["solution"].is_null());
        assert_eq!(test["judges"][0]["role"], "bridge");
        assert_eq!(test["judges"][1]["role"], "checker");
        for (key, pass) in [("run1", 1), ("run2", 2)] {
            let index = test["passes"][key].as_u64().unwrap() as usize;
            assert_eq!(report["executions"][index]["role"]["pass"], pass);
        }
    }
    t.removed(&report);
}

#[test]
fn probe_and_selection_failures_skip_the_entire_test_plan() {
    let t = Tested::new();
    let config = fs::read_to_string(t.f.path("cpforge.toml"))
        .unwrap()
        .replace("^distill 1", "^distill 2");
    t.f.write("cpforge.toml", config);
    let mismatch = t.report(&[], 7);
    assert_eq!(mismatch["result"]["verdict"], "submit_version_mismatch");
    assert_eq!(mismatch["result"]["counts"]["primary"]["started"], 1);
    assert_eq!(mismatch["result"]["counts"]["primary"]["skipped"], 9);
    t.tests(&mismatch, "not_run");
    for (probe, code, verdict) in [
        ("empty", 7, "submit_version_mismatch"),
        ("long", 7, "submit_version_mismatch"),
        ("invalid", 7, "submit_version_mismatch"),
        ("exit", 3, "submit_failed"),
    ] {
        let t = Tested::new();
        let report = t.report(&[("CPF_DISTILL_PROBE", probe)], code);
        assert_eq!(report["result"]["verdict"], verdict);
        assert_eq!(report["build"]["result"]["reason"], "submit_not_succeeded");
        assert_eq!(
            report["roles"][0]["build"]["result"]["reason"],
            "submit_not_succeeded"
        );
        for execution in &report["executions"].as_array().unwrap()[1..] {
            assert_eq!(execution["coverage"]["reason"], "submit_not_succeeded");
        }
        t.tests(&report, "not_run");
        assert!(report["submission"]["external_dir"].is_null());
        assert_eq!(fs::read_dir(&t.base.0).unwrap().count(), 0);
    }
    for (mode, reason) in [
        ("empty", "empty"),
        ("link", "not_regular"),
        ("badname", "name"),
        ("many", "too_many"),
        ("renamed", "submit_file_missing"),
    ] {
        let t = Tested::new();
        let report = t.report(&[("CPF_DISTILL_MODE", mode)], 3);
        assert_eq!(report["result"]["verdict"], "submit_failed");
        assert_eq!(report["submission"]["preparation"]["reason"], reason);
        t.tests(&report, "not_run");
        assert!(report["submission"]["external_dir"].is_null());
    }
    for (mode, reason) in [
        ("renamed", "source_missing"),
        ("collision", "provided_collision"),
    ] {
        let t = Tested::new();
        t.problem("cpp", "sources=['solution.cpp','grader.cpp']\nsupport_files=['grader.h']\nsolution_files=['solution.cpp']\n", true);
        t.f.write(
            "problems/p/solution.cpp",
            "int answer(int x) { return x*2; }\n",
        );
        t.f.write("problems/p/grader.cpp", "int main() {}\n");
        t.f.write("problems/p/grader.h", "int answer(int);\n");
        // Without submit_file, a renamed source reaches source_missing.
        let config = fs::read_to_string(t.f.path("cpforge.toml"))
            .unwrap()
            .replace("{submit_file}", "{submit_dir}/solution.cpp");
        t.f.write("cpforge.toml", config);
        let report = t.report(&[("CPF_DISTILL_MODE", mode)], 3);
        assert_eq!(report["submission"]["preparation"]["reason"], reason);
        assert!(report["submission"]["external_dir"].is_null());
        t.tests(&report, "not_run");
    }
}

#[test]
fn wrong_answer_and_no_tests_never_replace_current() {
    let t = Tested::new();
    let passed = t.report(&[], 0);
    let current = fs::read(t.f.path(".cpforge/submit/p/current")).unwrap();
    t.f.write("problems/p/main.cpp", "#include <iostream>\n#include \"lib.h\"\nint main() { int x; std::cin >> x; std::cout << (answer(x) + (x == 2 ? 1 : 0)) << '\\n'; }\n");
    let report = t.report(&[], 1);
    assert_eq!(report["result"]["verdict"], "wrong_answer");
    let path = t.f.run(&["--path"], &[], 0);
    let expected = Path::new(
        passed["submission"]["path"]["head"]["utf8"]
            .as_str()
            .unwrap(),
    );
    assert_eq!(
        String::from_utf8_lossy(&path.stdout).trim(),
        expected.to_str().unwrap()
    );
    assert!(
        String::from_utf8_lossy(&path.stderr).contains(
            "cpf: warning: sources changed since this version was prepared; run cpf submit-prep"
        ),
        "{path:?}"
    );

    for (index, verdict) in ["passed", "wrong_answer", "passed"].iter().enumerate() {
        assert_eq!(report["tests"][index]["verdict"]["kind"], *verdict);
    }
    assert!(report["submission"]["id"].is_null());
    assert_eq!(
        fs::read(t.f.path(".cpforge/submit/p/current")).unwrap(),
        current
    );
    t.removed(&report);
    t.f.write("problems/p/tests.toml", "schema=1\n");
    let report = t.report(&[], 4);
    assert_eq!(report["result"]["verdict"], "no_tests");
    assert!(report["submission"]["id"].is_null());
    assert_eq!(
        fs::read(t.f.path(".cpforge/submit/p/current")).unwrap(),
        current
    );
    assert_ne!(passed["submission"]["id"], Value::Null);
}

#[test]
fn grader_and_build_free_python_supply_only_provided_files() {
    let t = Tested::new();
    t.problem("cpp", "sources=['solution.cpp','grader.cpp']\nsupport_files=['grader.h']\nsolution_files=['solution.cpp']\n", true);
    t.f.write(
        "problems/p/solution.cpp",
        "int answer(int x) { return x*2; }\n",
    );
    t.f.write("problems/p/grader.cpp", "#include <iostream>\n#include \"grader.h\"\nint main() { int x; std::cin >> x; std::cout << answer(x) << '\\n'; }\n");
    t.f.write("problems/p/grader.h", "int answer(int);\n");
    let report = t.report(&[], 0);
    t.tests(&report, "passed");
    assert_eq!(
        t.f.manifest(&report)["file"]
            .as_array_of_tables()
            .unwrap()
            .len(),
        1
    );
    t.removed(&report);
    let t = Tested::new();
    t.config("python", "");
    t.problem(
        "python",
        "sources=['main.py']\nsupport_files=['helper.py']\n",
        false,
    );
    t.f.write(
        "problems/p/main.py",
        "import helper\nprint(helper.answer(int(input())))\n",
    );
    t.f.write("problems/p/helper.py", "def answer(x): return x*2\n");
    let report = t.report(&[], 0);
    assert!(report["build"].is_null());
    t.tests(&report, "passed");
    t.removed(&report);
    let failed = t.report(&[("CPF_DISTILL_MODE", "leaky")], 1);
    assert_eq!(failed["result"]["verdict"], "nonzero_exit");
    for execution in failed["executions"].as_array().unwrap().iter().skip(2) {
        assert_eq!(execution["summary"]["class"]["kind"], "nonzero_exit");
    }
    let job =
        t.f.path(".cpforge/runs")
            .join(failed["job"]["id"].as_str().unwrap());
    for i in 2..5 {
        assert!(
            fs::read_to_string(job.join(format!("r{i:05}")).join("out").join("stderr"))
                .unwrap()
                .contains("ModuleNotFoundError")
        );
    }
    t.removed(&failed);
}

#[test]
fn operand_and_cwd_guards_refuse_before_admission_but_absolute_include_is_documented() {
    for build in [
        "argv=['g++','-I{problem_dir}','{sources}','-o','{artifact}']",
        "argv=['g++','{sources}','-o','{artifact}']\ncwd={selector='problem'}",
    ] {
        let t = Tested::new();
        let config = fs::read_to_string(t.f.path("cpforge.toml")).unwrap();
        t.f.write(
            "cpforge.toml",
            format!("{config}\n[languages.cpp.build]\n{build}\n"),
        );
        t.f.run(&["--json"], &[], 7);
        assert!(!t.f.path(".cpforge/runs").exists());
    }
    for run in [true, false] {
        let t = Tested::new();
        let config = fs::read_to_string(t.f.path("cpforge.toml")).unwrap();
        let extra = if run {
            "[languages.cpp.run]\ncwd={selector='problem'}\n".to_owned()
        } else {
            let captured = t.f.path(".cpforge/runs/.cpf-submit-plan/inputs/src");
            let operand = toml_edit::Value::from(format!("-I{}", captured.display()));
            format!(
                "[languages.cpp.build]\nargv=['g++',{operand},'{{sources}}','-o','{{artifact}}']\n"
            )
        };
        t.f.write("cpforge.toml", format!("{config}\n{extra}"));
        t.f.run(&["--json"], &[], 7);
        assert!(!t.f.path(".cpforge/runs").exists());
    }
    let t = Tested::new();
    t.f.write("problems/p/main.cpp", format!("#include <iostream>\n#include \"{}\"\nint main() {{ int x; std::cin >> x; std::cout << answer(x) << '\\n'; }}\n", t.f.path("problems/p/lib.h").display()));
    let report = t.report(&[], 0);
    assert_eq!(report["submission"]["tested"], true);
    t.removed(&report);
}

#[test]
fn artifact_runs_apply_file_io_with_the_selected_checker() {
    let t = Tested::new();
    t.config("python", "");
    t.problem(
        "python",
        "sources=['main.py']\nio={input='task.in',output='task.out'}\n",
        true,
    );
    t.f.write("problems/p/main.py", "from pathlib import Path\nPath('task.out').write_text(str(int(Path('task.in').read_text())*2)+'\\n')\n");
    let report = t.report(&[], 0);
    assert_eq!(report["target"]["io"]["input"], "task.in");
    assert_eq!(report["target"]["io"]["output"], "task.out");
    t.tests(&report, "passed");
    assert_eq!(report["submission"]["tested"], true);
    t.removed(&report);
}

#[test]
fn testlib_works_and_full_scores_alone_are_publishable() {
    for (points, full, code) in [(false, true, 0), (true, true, 0), (true, false, 1)] {
        let t = Tested::new();
        let points_config = if points {
            "scoring={points=true,scale=100}\n"
        } else {
            ""
        };
        t.f.write("problems/p/problem.toml", format!("schema=1\n[problem]\nid='local:p'\nkind='batch'\n[check]\nkind='checker'\nchecker={{sources=['checker.py'],language='python',profile='testlib'}}\n{points_config}[config]\nlanguage='cpp'\nsources=['main.cpp']\nsupport_files=['lib.h']\n"));
        let xml = if points {
            if full {
                "<result outcome='points' points='100'/>"
            } else {
                "<result outcome='points' points='50'/>"
            }
        } else {
            "<result outcome='accepted'/>"
        };
        let exit = if points { 7 } else { 0 };
        t.f.write("problems/p/checker.py", format!("import pathlib,sys\nassert sys.argv[5] == '-appes'\npathlib.Path(sys.argv[4]).write_text(\"{xml}\")\nsys.exit({exit})\n"));
        let report = t.report(&[], code);
        assert_eq!(
            report["result"]["verdict"],
            if points { "scored" } else { "passed" }
        );
        assert_eq!(report["submission"]["tested"], full);
        assert_eq!(report["submission"]["id"].is_string(), full);
        if points && full {
            assert_eq!(t.f.manifest(&report)["test"]["score"].as_str(), Some("300"));
        }
        t.removed(&report);
        let output = t.f.run(&["--json", "--no-test"], &[], 0);
        let untested: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(untested["submission"]["tested"], false);
        assert!(untested["submission"]["id"].is_string());
        assert!(untested["tests"].as_array().unwrap().is_empty());
        assert!(t.f.manifest(&untested).get("test").is_none());
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn external_seam_keeps_only_artifact_and_provided_files_and_preserves_job_evidence() {
    for grader in [false, true] {
        let t = Tested::new();
        if grader {
            t.problem("cpp", "sources=['solution.cpp','grader.cpp']\nsupport_files=['grader.h']\nsolution_files=['solution.cpp']\n", true);
            t.f.write(
                "problems/p/solution.cpp",
                "int answer(int x) { return x*2; }\n",
            );
            t.f.write("problems/p/grader.h", "int answer(int);\n");
            t.f.write("problems/p/grader.cpp", "#include <iostream>\n#include \"grader.h\"\nint main() { int x; std::cin >> x; std::cout << answer(x) << '\\n'; }\n");
        }
        let mut child = paused_args(&t.f, "submit.test_started#1", &[], &["--json"]);
        let external = fs::read_dir(&t.base.0)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut names: Vec<_> = fs::read_dir(&external)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            if grader {
                vec![".cpforge-submit", "grader.cpp", "grader.h", "solution.cpp"]
            } else {
                vec![".cpforge-submit", "main.cpp"]
            }
        );
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&external).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let job = fs::read_dir(t.f.path(".cpforge/runs"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        wait_until(&mut child, 5, || {
            (0..4).all(|i| {
                let run = job.join(format!("r{i:05}"));
                run.join("record.json").is_file() && run.join("spec.json").is_file()
            })
        });
        assert!(job.join("builds").join("b00000").is_dir());
        assert!(
            job.join("inputs")
                .join("src")
                .join(if grader { "solution.cpp" } else { "lib.h" })
                .is_file()
        );
        if grader {
            for name in ["grader.cpp", "grader.h"] {
                assert_eq!(
                    fs::read(external.join(name)).unwrap(),
                    fs::read(job.join("inputs").join("src").join(name)).unwrap()
                );
            }
        }
        release(&t.f, "submit.test_started#1");
        let output = Fixture::finish(child);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        t.removed(&serde_json::from_slice(&output.stdout).unwrap());
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn artifact_run_setup_failure_keeps_normal_test_admission() {
    let t = Tested::new();
    let child = paused_args(&t.f, "submit.test_started#1", &[], &["--json"]);
    let job = fs::read_dir(t.f.path(".cpforge/runs"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::remove_file(job.join("builds").join("b00000").join("main")).unwrap();
    release(&t.f, "submit.test_started#1");
    let output = Fixture::finish(child);
    assert_eq!(output.status.code(), Some(10), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["result"]["verdict"], "infrastructure");
    t.tests(&report, "infrastructure");
    for index in [4, 6, 8] {
        assert_eq!(
            report["executions"][index]["coverage"]["kind"],
            "not_started"
        );
    }
    assert!(!t.f.path(".cpforge/submit/p/current").exists());
    t.removed(&report);
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn cancellation_during_test_submit_and_before_publication_preserves_current() {
    use std::os::unix::process::ExitStatusExt;
    for point in ["submit.test_started#1", "submit.before_publication"] {
        let t = Tested::new();
        let ack = t.f.path("signal-ready");
        let mut child = paused_args(
            &t.f,
            point,
            &[("CPF_STORAGE_SIGNAL_READY", ack.to_str().unwrap())],
            &["--json"],
        );
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
        wait_until(&mut child, 5, || ack.exists());
        release(&t.f, point);
        let output = Fixture::finish(child);
        assert_eq!(output.status.signal(), Some(libc::SIGINT), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        if point == "submit.before_publication" {
            assert_eq!(report["submission"]["publication"]["reason"], "cancelled");
        } else {
            assert_eq!(report["result"]["verdict"], "cancelled");
        }
        assert!(!t.f.path(".cpforge/submit/p/current").exists());
        t.removed(&report);
    }
    for submit in [true, false] {
        let t = Tested::new();
        if !submit {
            t.config("python", "");
            t.problem("python", "sources=['main.py']\n", false);
            t.f.write("problems/p/main.py", "import os,pathlib,time\npathlib.Path(os.environ['CPF_ARTIFACT_READY']).write_text('ready')\ntime.sleep(30)\n");
        }
        let marker = t.f.path("live-stage");
        let settings = if submit {
            vec![
                ("CPF_DISTILL_MODE", "sleep"),
                ("CPF_DISTILL_READY", marker.to_str().unwrap()),
            ]
        } else {
            vec![("CPF_ARTIFACT_READY", marker.to_str().unwrap())]
        };
        let args = if submit {
            vec!["--no-test", "--json"]
        } else {
            vec!["--json"]
        };
        let mut child =
            t.f.command(&args, &settings)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
        wait_until(&mut child, 20, || marker.exists());
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
        let output = Fixture::finish(child);
        assert_eq!(output.status.signal(), Some(libc::SIGINT), "{output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["result"]["verdict"], "cancelled");
        assert!(!t.f.path(".cpforge/submit/p/current").exists());
        if submit {
            assert_eq!(report["submission"]["preparation"]["kind"], "not_reached");
        } else {
            t.removed(&report);
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn manifest_cap_rejects_exact_long_path_population_in_copy_and_stage_modes() {
    let t = Tested::new();
    assert!(t.f.0.0.as_os_str().len() <= 200);
    let directories = (0..9)
        .map(|k| format!("d{k}{}", "x".repeat(238)))
        .collect::<Vec<_>>()
        .join("/");
    let paths: Vec<_> = (0..256)
        .map(|i| format!("{directories}/f{i:03}{}", "y".repeat(247)))
        .collect();
    for path in &paths {
        assert_eq!(path.len(), 2420);
        t.f.write(&format!("problems/p/{path}"), "x");
    }
    let quoted: Vec<_> = paths
        .iter()
        .map(|s| toml_edit::Value::from(s.as_str()).to_string())
        .collect();
    t.problem(
        "cpp",
        &format!(
            "sources=[{}]\nsupport_files=[{}]\n",
            quoted[0],
            quoted[1..].join(",")
        ),
        false,
    );
    let config = fs::read_to_string(t.f.path("cpforge.toml"))
        .unwrap()
        .replace("{submit_file}", "{submit_dir}");
    t.f.write("cpforge.toml", config);
    let output = t.f.run(&["--source-copy", "--json"], &[], 7);
    assert!(String::from_utf8_lossy(&output.stderr).contains("submission manifest too large"));
    let report = t.report(&[("CPF_DISTILL_MODE", "copy-tree")], 3);
    assert_eq!(
        report["submission"]["preparation"]["reason"],
        "manifest_too_large"
    );
    assert!(!t.f.path(".cpforge/submit/p/current").exists());
    assert_eq!(
        fs::read_dir(t.f.path(".cpforge/staging")).unwrap().count(),
        0
    );
    assert_eq!(fs::read_dir(&t.base.0).unwrap().count(), 0);
}

#[test]
fn tested_unpinned_stage_records_one_warning_and_no_probe() {
    let t = Tested::new();
    let config = fs::read_to_string(t.f.path("cpforge.toml")).unwrap();
    let config = config
        .lines()
        .filter(|line| !line.starts_with("version="))
        .collect::<Vec<_>>()
        .join("\n");
    t.f.write("cpforge.toml", config);
    let report = t.report(&[], 0);
    assert_eq!(report["executions"].as_array().unwrap().len(), 9);
    assert_eq!(
        t.f.manifest(&report)["tool"]["version"].as_str(),
        Some("unpinned")
    );
    assert_eq!(
        report["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|w| w["kind"] == "tool_unpinned")
            .count(),
        1
    );
    t.removed(&report);
}

#[test]
fn build_free_artifact_cannot_publish_output_it_rewrites_during_tests() {
    let t = Tested::new();
    t.config("python", "");
    t.problem("python", "sources=['main.py']\n", false);
    t.f.write("problems/p/main.py", "print(int(input()) * 2)\n");
    let initial = t.report(&[], 0);
    let current = fs::read(t.f.path(".cpforge/submit/p/current")).unwrap();
    let version =
        t.f.path(".cpforge/submit/p")
            .join(initial["submission"]["id"].as_str().unwrap());
    let old_manifest = fs::read(version.join("manifest.toml")).unwrap();
    let old_artifact = fs::read(version.join("files").join("main.py")).unwrap();
    t.f.write("problems/p/main.py", "from pathlib import Path\nPath('../../submit/out/main.py').write_text('print(0)\\n')\nprint(int(input()) * 2)\n");
    let report = t.report(&[], 8);
    assert_eq!(report["result"]["verdict"], "passed");
    t.tests(&report, "passed");
    assert_eq!(report["submission"]["tested"], true);
    assert_eq!(report["submission"]["publication"]["kind"], "not_published");
    assert_eq!(report["submission"]["publication"]["reason"], "io");
    assert!(report["submission"]["id"].is_null());
    let job =
        t.f.path(".cpforge/runs")
            .join(report["job"]["id"].as_str().unwrap());
    assert_eq!(
        fs::read(job.join("submit").join("out").join("main.py")).unwrap(),
        b"print(0)\n"
    );
    assert_eq!(
        fs::read(t.f.path(".cpforge/submit/p/current")).unwrap(),
        current
    );
    assert_eq!(
        fs::read(version.join("manifest.toml")).unwrap(),
        old_manifest
    );
    assert_eq!(
        fs::read(version.join("files").join("main.py")).unwrap(),
        old_artifact
    );
    t.removed(&report);
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn publication_rechecks_the_complete_selected_file_set() {
    for change in ["edit", "add", "remove", "link", "nested_link"] {
        let t = Tested::new();
        t.config("python", "");
        t.problem("python", "sources=['main.py']\n", false);
        t.f.write("problems/p/main.py", "print(int(input()) * 2)\n");
        let point = "submit.before_publication";
        let child = paused_args(&t.f, point, &[], &["--json"]);
        let job = fs::read_dir(t.f.path(".cpforge/runs"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let out = job.join("submit").join("out");
        match change {
            "edit" => fs::write(out.join("main.py"), "print(0)\n").unwrap(),
            "add" => {
                fs::create_dir(out.join("extra")).unwrap();
                fs::write(out.join("extra").join("new.py"), "print(0)\n").unwrap();
            }
            "remove" => fs::remove_file(out.join("main.py")).unwrap(),
            "link" => {
                fs::remove_file(out.join("main.py")).unwrap();
                std::os::unix::fs::symlink(t.f.path("problems/p/main.py"), out.join("main.py"))
                    .unwrap();
            }
            "nested_link" => {
                std::os::unix::fs::symlink(t.f.path("problems/p"), out.join("extra")).unwrap()
            }
            _ => unreachable!(),
        }
        release(&t.f, point);
        let output = Fixture::finish(child);
        assert_eq!(output.status.code(), Some(8), "{change}: {output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["result"]["verdict"], "passed");
        assert_eq!(report["submission"]["publication"]["kind"], "not_published");
        assert_eq!(report["submission"]["publication"]["reason"], "io");
        assert!(!t.f.path(".cpforge/submit/p/current").exists());
        assert!(!job.join("submit").join("version").exists());
        t.removed(&report);
    }
}

#[test]
fn sb_s14_interactive_artifact_test_runs_passing_and_failing_sessions() {
    for (checking, accepted) in [
        ("interactor", true),
        ("interactor", false),
        ("checker", true),
        ("checker", false),
        ("interactor+checker", true),
        ("interactor+checker", false),
    ] {
        let t = Tested::new();
        t.config("python", "");
        t.problem("python", "sources=['main.py']\n", false);
        let problem = fs::read_to_string(t.f.path("problems/p/problem.toml"))
            .unwrap()
            .replace("kind='batch'", "kind='interactive'");
        let checker = if checking == "interactor" {
            ""
        } else {
            "checker={sources=['follow.py'],language='python',profile='testlib'}\n"
        };
        t.f.write("problems/p/follow.py", format!("import pathlib,sys\npathlib.Path(sys.argv[4]).write_text(\"<result outcome='{}'/>\")\nsys.exit({})\n", if accepted { "accepted" } else { "wrong-answer" }, if accepted { 0 } else { 1 }));
        t.f.write("problems/p/problem.toml", format!("{problem}\n[check]\nkind='interactive'\nanswer='none'\n{checker}[check.interactive]\nchecking='{checking}'\ninteractor={{sources=['int.py'],language='python',profile='testlib'}}\n"));
        t.f.write(
            "problems/p/main.py",
            if accepted || checking != "interactor" {
                "x=int(input())\nprint(x*2,flush=True)\n"
            } else {
                "input()\nprint(-1,flush=True)\n"
            },
        );
        t.f.write("problems/p/int.py", "import pathlib,sys\nx=int(pathlib.Path(sys.argv[1]).read_text())\npathlib.Path(sys.argv[2]).write_text(str(x))\nprint(x,flush=True)\nline=sys.stdin.readline()\nok=line.strip()==str(x*2)\npathlib.Path(sys.argv[4]).write_text(\"<result outcome='\" + ('accepted' if ok else 'wrong-answer') + \"'/>\")\nsys.exit(0 if ok else 1)\n");
        let report = t.report(&[], if accepted { 0 } else { 1 });
        assert_eq!(report["executions"][1]["stage"], "submit");
        assert_eq!(
            report["executions"][1]["summary"]["class"]["kind"],
            "exited_zero"
        );
        assert_eq!(report["submission"]["preparation"]["kind"], "selected");
        assert_eq!(report["submission"]["tested"], accepted);
        assert_eq!(report["submission"]["id"].is_string(), accepted);
        assert_eq!(report["tests"].as_array().unwrap().len(), 3);
        for test in report["tests"].as_array().unwrap() {
            assert_eq!(test["session"]["policy"], "interactive_v7");
            assert_eq!(
                test["session"]["verdict"]["kind"],
                if accepted { "passed" } else { "rejected" }
            );
        }
        if checking != "interactor" {
            let checkers: Vec<_> = report["executions"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|execution| execution["stage"] == "checker")
                .collect();
            assert_eq!(checkers.len(), 3);
            assert!(
                checkers
                    .iter()
                    .all(|execution| execution["coverage"]["kind"] == "started")
            );
        }
        t.removed(&report);
        let untested = t.f.run(&["--json", "--no-test"], &[], 0);
        let report: Value = serde_json::from_slice(&untested.stdout).unwrap();
        assert_eq!(report["submission"]["tested"], false);
        assert!(report["submission"]["id"].is_string());
        assert!(report["tests"].as_array().unwrap().is_empty());
    }
}

#[test]
fn submit_artifact_build_stays_uncached_while_judge_build_hits() {
    let t = Tested::new();
    for hit in [false, true] {
        let output = t.f.run(&["--cache", "--json"], &[], 0);
        cpforge::report::wire::read::read_document_kind(&output.stdout).unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(report["build"]["cache"].is_null());
        assert_eq!(report["build"]["build_id"], "b00000");
        assert!(report["build"]["execution"].is_u64());
        let checker = report["roles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|role| role["role"] == "checker")
            .unwrap();
        assert_eq!(checker["build"]["cache"]["hit"], hit);
        assert_eq!(checker["build"]["execution"].is_null(), hit);
        assert!(
            report["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|warning| warning["kind"] == "build_cache"
                    && warning["message"]
                        .as_str()
                        .is_some_and(|message| message.contains("external_artifact")))
        );
        t.tests(&report, "passed");
        t.removed(&report);
    }
}

#[test]
fn rejected_artifact_names_failed_test_and_shows_compiler_or_no_tests_diagnostics() {
    let t = Tested::new();
    t.problem(
        "cpp",
        "sources=['main.cpp']\nsupport_files=['lib.h']\n",
        false,
    );
    t.f.write("problems/p/tests/t2.ans", "99\n");
    let output = t.f.run(&[], &[], 1);
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(
        text.contains("not published: the prepared file failed test t2 (WA"),
        "{text}"
    );
    assert!(text.contains("99") && text.contains("4"), "{text}");
    assert!(text.contains("rejected file:"), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("path:")), "{text}");

    t.f.write("problems/p/tests.toml", "schema=1\n");
    let output = t.f.run(&[], &[], 4);
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(
        text.contains("not published: there are no tests to check the prepared file."),
        "{text}"
    );
    assert!(
        text.contains("cpf test add --input <file> --answer <file>") && text.contains("--no-test"),
        "{text}"
    );

    let t = Tested::new();
    let output = t.f.run(&[], &[("CPF_DISTILL_MODE", "leaky")], 3);
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(
        text.contains("not published:") && text.contains("does not compile."),
        "{text}"
    );
    assert!(
        text.contains("fatal error:") && text.contains("lib.h"),
        "{text}"
    );
    assert!(!text.lines().any(|l| l.starts_with("path:")), "{text}");
}

#[test]
fn explicit_test_option_overrides_a_disabled_configured_artifact_test() {
    let t = Tested::new();
    t.config("cpp", "test=false\n");
    let output = t.f.run(&["--test", "--json"], &[], 0);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["submission"]["tested"], true);
    t.tests(&report, "passed");
    let invalid = t.f.command(&["--test", "--no-test"], &[]).output().unwrap();
    assert_eq!(invalid.status.code(), Some(2));
}
