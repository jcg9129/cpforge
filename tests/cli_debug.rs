use clap::Parser;
use cpforge::cli::Cli;

#[test]
fn debug_is_accepted_everywhere_a_solution_profile_is_accepted_and_conflicts() {
    for tail in [
        vec!["build"],
        vec!["test"],
        vec!["test", "--watch"],
        vec!["run"],
        vec!["stress"],
        vec!["cmd", "x"],
        vec!["interactor-test"],
        vec!["submit-prep"],
        vec!["config", "show"],
    ] {
        let mut args = vec!["cpf"];
        args.extend(tail);
        args.push("--debug");
        let mut cli = Cli::try_parse_from(&args).unwrap();
        cli.resolve_debug();
        assert!(format!("{cli:?}").contains("Some(\"debug\")"));
        args.extend(["--profile", "debug"]);
        assert_eq!(Cli::try_parse_from(&args).unwrap_err().exit_code(), 2);
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod cpp {
    use serde_json::Value;
    use std::{
        fs,
        path::{Path, PathBuf},
        process::{Command, Output, Stdio},
    };
    struct Workspace(PathBuf);
    impl Workspace {
        fn new() -> Self {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!(
                    "debug-{}",
                    cpforge::build::BuildId::generate().unwrap()
                ));
            fs::create_dir_all(&root).unwrap();
            let f = Self(fs::canonicalize(root).unwrap());
            f.write(
                ".cpforge/job-seq",
                "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
            );
            let limits = if cfg!(target_os = "linux") {
                "[run.limits]\naddress_space='128MiB'\ncpu_time=1\n"
            } else {
                ""
            };
            f.write(
                "cpforge.toml",
                &format!("schema=1\n[run]\ndeadline_s='100ms'\n{limits}"),
            );
            f.write("user.toml", "schema=1\n");
            f.write(
                "problems/a/problem.toml",
                "schema=1\n[problem]\nid='local:a'\n[config]\nlanguage='cpp'\n",
            );
            f.write("problems/a/tests.toml", "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\nanswer='tests/a.out'\norigin='custom'\nenabled=true\n");
            f.write("problems/a/tests/a.in", "");
            f.write("problems/a/tests/a.out", "0\n");
            f
        }
        fn write(&self, name: &str, text: &str) {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        fn run(&self, args: &[&str]) -> Output {
            Command::new(env!("CARGO_BIN_EXE_cpf"))
                .current_dir(self.0.join("problems/a"))
                .arg("--config")
                .arg(self.0.join("user.toml"))
                .env_remove("ASAN_OPTIONS")
                .env_remove("UBSAN_OPTIONS")
                .args(args)
                .stdin(Stdio::null())
                .output()
                .unwrap()
        }
        fn debug_available(&self) -> bool {
            self.write(
                "problems/a/main.cpp",
                "#include <iostream>\nint main(){std::cout << 0 << '\\n';}\n",
            );
            let result = self.run(&["test", "--debug", "--json"]);
            if !result.status.success() {
                let report: Value =
                    serde_json::from_slice(&result.stdout).expect("a machine report");
                assert_ne!(
                    report["outcome"],
                    "refused",
                    "{}",
                    String::from_utf8_lossy(&result.stdout)
                );
                assert!(
                    matches!(
                        report["result"]["verdict"].as_str(),
                        Some("build_failed" | "signal" | "nonzero_exit")
                    ),
                    "{report}"
                );
                eprintln!(
                    "SKIP sanitizer integration: effective C++ debug toolchain/runtime unavailable: {} {}",
                    String::from_utf8_lossy(&result.stdout),
                    String::from_utf8_lossy(&result.stderr)
                );
                return false;
            }
            let report: Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(report["target"]["debug"]["safety_deadline"], true);
            assert_eq!(report["target"]["run_deadline"]["us"], "60000000");
            assert_eq!(report["target"]["local_limits"], serde_json::json!([]));
            true
        }
    }
    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn vector_out_of_bounds_passes_normally_and_debug_reports_library_or_asan() {
        let f = Workspace::new();
        if !f.debug_available() {
            return;
        }
        f.write("problems/a/main.cpp", "#include <vector>\n#include <iostream>\nint main(){std::vector<int> v(1); volatile unsigned i=3; volatile int bad=v[i]; (void)bad; std::cout << 0 << '\\n';}\n");
        let normal = f.run(&["test", "--json", "--deadline", "2s"]);
        assert!(
            normal.status.success(),
            "{} {}",
            String::from_utf8_lossy(&normal.stdout),
            String::from_utf8_lossy(&normal.stderr)
        );
        let debug = f.run(&["test", "--debug", "--json"]);
        assert_eq!(debug.status.code(), Some(1));
        let report: Value = serde_json::from_slice(&debug.stdout).unwrap();
        assert_eq!(report["schema"], 3);
        let finding = &report["target"]["debug"]["findings"][0];
        assert!(
            matches!(
                finding["sanitizer"].as_str(),
                Some("libstdcxx" | "libcxx" | "address_sanitizer")
            ),
            "{report}"
        );
        assert!(
            finding["message"]
                .as_str()
                .unwrap()
                .contains("out-of-bounds")
                || finding["message"]
                    .as_str()
                    .unwrap()
                    .contains("buffer-overflow")
                || finding["message"]
                    .as_str()
                    .unwrap()
                    .contains("index out of bounds"),
            "{report}"
        );
        if finding["sanitizer"] == "libstdcxx" {
            assert!(
                finding["message"]
                    .as_str()
                    .unwrap()
                    .contains("container only holds 1 elements.")
            );
        }
        let human = f.run(&["test", "--debug"]);
        let stderr = String::from_utf8_lossy(&human.stderr);
        assert!(
            stderr.contains("debug build:")
                && (stderr.contains("libstdc++ debug")
                    || stderr.contains("libc++ hardening")
                    || stderr.contains("AddressSanitizer")),
            "{stderr}"
        );
        assert!(
            stderr.lines().any(|line| line == "RE  0/1 passed"),
            "{stderr}"
        );
        cpforge::report::wire::read::read_document_kind(&debug.stdout).unwrap();
    }

    #[test]
    fn human_runtime_failure_summary_changes_only_when_debug_explains_it() {
        let f = Workspace::new();
        f.write(
            "problems/a/problem.toml",
            "schema=1\n[problem]\nid='local:a'\n[config]\nlanguage='python'\n",
        );
        f.write("problems/a/main.py", "import sys\nprint('main.py:2:1: runtime error: illustrative diagnostic', file=sys.stderr)\nsys.exit(1)\n");
        let normal = f.run(&["test", "--deadline", "2s"]);
        let stderr = String::from_utf8_lossy(&normal.stderr);
        assert_eq!(normal.status.code(), Some(1));
        assert!(stderr.contains("exit code 1"), "{stderr}");
        assert!(
            stderr.lines().any(|line| line == "RE  0/1 passed"),
            "{stderr}"
        );
        assert!(!stderr.contains("debug build:"), "{stderr}");

        let debug = f.run(&["test", "--debug"]);
        let stderr = String::from_utf8_lossy(&debug.stderr);
        assert_eq!(debug.status.code(), Some(1));
        assert!(
            stderr.contains("RE  illustrative diagnostic (UBSan) at main.py:2:1"),
            "{stderr}"
        );
        assert!(
            stderr.lines().any(|line| line == "RE  0/1 passed"),
            "{stderr}"
        );
        assert!(
            stderr.contains("debug build: time and memory limits are off"),
            "{stderr}"
        );
        assert!(stderr.contains("0/1 passed"), "{stderr}");

        f.write("problems/a/main.py", "raise SystemExit(1)\n");
        let unexplained = f.run(&["test", "--debug"]);
        let stderr = String::from_utf8_lossy(&unexplained.stderr);
        assert_eq!(unexplained.status.code(), Some(1));
        assert!(
            stderr.lines().any(|line| line == "RE  0/1 passed"),
            "{stderr}"
        );
    }

    #[test]
    fn advisory_finding_does_not_change_a_wrong_answer_verdict() {
        let f = Workspace::new();
        f.write(
            "problems/a/problem.toml",
            "schema=1\n[problem]\nid='local:a'\n[config]\nlanguage='python'\n",
        );
        f.write("problems/a/main.py", "import sys\nprint('main.py:2:1: runtime error: illustrative diagnostic', file=sys.stderr)\nprint(7)\n");
        let result = f.run(&["test", "--debug", "--json"]);
        assert_eq!(result.status.code(), Some(1));
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["tests"][0]["verdict"]["kind"], "wrong_answer");
        assert_eq!(
            report["target"]["debug"]["findings"][0]["message"],
            "illustrative diagnostic"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn explicit_debug_profile_limits_are_installed() {
        let f = Workspace::new();
        f.write(
            "problems/a/problem.toml",
            "schema=1\n[problem]\nid='local:a'\n[config]\nlanguage='python'\n",
        );
        f.write("problems/a/main.py", "print(0)\n");
        f.write("user.toml", "schema=1\n[languages.python.profiles.debug.run]\nlimits={address_space='512MiB',cpu_time=4}\n");
        let result = f.run(&["test", "--debug", "--json"]);
        assert!(
            result.status.success(),
            "{} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        let limits = report["target"]["local_limits"].as_array().unwrap();
        assert!(
            limits
                .iter()
                .any(|l| l["kind"] == "address_space" && l["installed"] == "536870912")
        );
        assert!(
            limits
                .iter()
                .any(|l| l["kind"] == "cpu_time" && l["installed"] == "4")
        );
    }

    #[test]
    fn doctor_reports_effective_profile_success_and_failure() {
        let f = Workspace::new();
        if !f.debug_available() {
            return;
        }
        let ok = f.run(&["doctor"]);
        assert!(ok.status.success());
        assert!(
            String::from_utf8_lossy(&ok.stdout).contains("cpp debug: OK"),
            "{}",
            String::from_utf8_lossy(&ok.stdout)
        );
        f.write("user.toml", "schema=1\n[languages.cpp.profiles.debug.build]\nargv=['cpf-no-such-debug-compiler','{sources}','-o','{artifact}']\n");
        let failed = f.run(&["doctor"]);
        assert!(failed.status.success());
        assert!(String::from_utf8_lossy(&failed.stdout).contains("cpp debug: failed"));
        f.write("user.toml", "schema=1\n[sites.local.languages.cpp.profiles.debug.build]\nargv=['cpf-no-such-site-debug-compiler','{sources}','-o','{artifact}']\n");
        let site = f.run(&["doctor"]);
        assert!(site.status.success());
        let site = String::from_utf8_lossy(&site.stdout);
        assert!(
            site.contains("cpp debug: failed") && site.contains("cpf-no-such-site-debug-compiler"),
            "{site}"
        );
        assert!(!fs::read_dir(&f.0).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".cpf-doctor-debug-")
        }));
    }

    #[test]
    fn stress_debug_findings_keep_the_iteration() {
        let f = Workspace::new();
        if !f.debug_available() {
            return;
        }
        f.write("problems/a/problem.toml", "schema=1\n[problem]\nid='local:a'\n[config]\nlanguage='cpp'\n[stress]\ngenerator={sources=['gen.py'],language='python'}\nbrute={sources=['brute.py'],language='python'}\n");
        f.write("problems/a/gen.py", "print(0)\n");
        f.write("problems/a/brute.py", "print(0)\n");
        f.write(
            "problems/a/main.cpp",
            "#include <climits>\nint main(){volatile int a=INT_MAX; return a+1;}\n",
        );
        let result = f.run(&[
            "stress",
            "--debug",
            "--iterations",
            "1",
            "--seed",
            "42",
            "--json",
        ]);
        assert_eq!(
            result.status.code(),
            Some(1),
            "{} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        let finding = &report["target"]["debug"]["findings"][0];
        assert_eq!(finding["iteration"], "0");
        assert!(finding["execution"].is_null());
        assert_eq!(finding["sanitizer"], "undefined_behavior_sanitizer");
    }

    #[test]
    fn signed_overflow_is_reported_by_ubsan_and_cli_deadline_wins() {
        let f = Workspace::new();
        if !f.debug_available() {
            return;
        }
        f.write("problems/a/main.cpp", "#include <climits>\n#include <iostream>\nint main(){volatile int a=INT_MAX; std::cout << (a+1) << '\\n';}\n");
        let debug = f.run(&["test", "--profile", "debug", "--deadline", "3s", "--json"]);
        assert_eq!(debug.status.code(), Some(1));
        let report: Value = serde_json::from_slice(&debug.stdout).unwrap();
        assert_eq!(report["target"]["run_deadline"]["us"], "3000000");
        assert_eq!(
            report["target"]["debug"]["findings"][0]["sanitizer"],
            "undefined_behavior_sanitizer"
        );
        assert!(
            report["target"]["debug"]["findings"][0]["message"]
                .as_str()
                .unwrap()
                .contains("signed integer overflow")
        );
        assert_eq!(
            report["target"]["debug"]["findings"][0]["location"]
                .as_str()
                .unwrap()
                .split(':')
                .next(),
            Some("main.cpp")
        );
    }
}
