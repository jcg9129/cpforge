//! Real CLI coverage for submit jobs on both execution OSes.
#![cfg(any(target_os = "linux", target_os = "macos"))]
#[allow(dead_code)]
mod storage_support;

use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;
use storage_support::Directory;

struct Fixture(Directory);
impl Fixture {
    fn new() -> Self {
        let f = Self(Directory::new());
        f.write("user.toml", "schema=1\n");
        f.write(
            ".cpforge/job-seq",
            "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
        );
        f.write("problems/p/problem.toml", "schema=1\n[problem]\nid='local:p'\nkind='batch'\n[config]\nlanguage='cpp'\nsources=['main.cpp']\nsupport_files=['lib.h']\n");
        f.write(
            "problems/p/main.cpp",
            "#include \"lib.h\"\nint main() { return answer; }\n",
        );
        f.write("problems/p/lib.h", "const int answer = 0;\n");
        f.stage(true, "");
        f
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.path(name)
    }
    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn stage(&self, probe: bool, settings: &str) {
        let program =
            toml_edit::Value::from(cpf_fixture::harness::fixture_path().to_str().unwrap());
        let version = if probe {
            format!(
                "version={{argv=[{program},'distill','--version'],expect='^distill 1\\.4\\.'}}\n"
            )
        } else {
            String::new()
        };
        self.write("cpforge.toml", format!("schema=1\ndefault_language='cpp'\n[languages.cpp.build]\nargv=['cpf-build-must-not-be-resolved']\n[languages.cpp.submit]\nargv=[{program},'distill','-o','{{submit_file}}','{{solution_sources}}']\n{version}{settings}"));
    }
    fn command(&self, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&self.0.0)
            .arg("--config")
            .arg(self.path("user.toml"))
            .args(["--problem", "p", "submit-prep"])
            .args(args)
            .env_remove("CPF_DISTILL_MODE")
            .env_remove("CPF_DISTILL_PROBE")
            .env_remove("CPF_DISTILL_VERSION")
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_CRASH_FILE")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .env_remove("CPF_STORAGE_SUBMIT_FAULT")
            .env_remove("CPF_STORAGE_SUBMIT_EXISTS")
            .envs(env.iter().copied());
        command
    }
    fn run(&self, args: &[&str], env: &[(&str, &str)], code: i32) -> Output {
        let child = self
            .command(args, env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let output = Self::finish(child);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        output
    }
    fn finish(mut child: std::process::Child) -> Output {
        let mut stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let out = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes).unwrap();
            bytes
        });
        let err = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            stderr.read_to_end(&mut bytes).unwrap();
            bytes
        });
        let until = Instant::now() + Duration::from_secs(60);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                panic!("submit command exceeded real-time watchdog");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        Output {
            status,
            stdout: out.join().unwrap(),
            stderr: err.join().unwrap(),
        }
    }
    fn json(&self, env: &[(&str, &str)], code: i32) -> Value {
        let output = self.run(&["--no-test", "--json"], env, code);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["document"], "job_report");
        assert_eq!(report["command"], "submit_prep");
        assert!(report["fact"].is_null());
        assert_eq!(report["hooks"], serde_json::json!([]));
        assert_eq!(report["submission"]["tested"], false);
        report
    }
    fn manifest(&self, report: &Value) -> toml_edit::DocumentMut {
        let version = report["submission"]["id"].as_str().unwrap();
        fs::read_to_string(
            self.path(".cpforge/submit/p")
                .join(version)
                .join("manifest.toml"),
        )
        .unwrap()
        .parse()
        .unwrap()
    }
}

#[cfg(feature = "storage-test-hooks")]
fn paused(f: &Fixture, point: &str, env: &[(&str, &str)]) -> std::process::Child {
    paused_args(f, point, env, &["--no-test", "--json"])
}

#[cfg(feature = "storage-test-hooks")]
fn paused_args(
    f: &Fixture,
    point: &str,
    env: &[(&str, &str)],
    args: &[&str],
) -> std::process::Child {
    let barriers = f.path("barriers");
    fs::create_dir_all(&barriers).unwrap();
    let mut child = f
        .command(args, env)
        .env("CPF_STORAGE_PAUSE_AT", point)
        .env("CPF_STORAGE_BARRIER_DIR", barriers)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut line = Vec::new();
        loop {
            let mut byte = [0];
            stdout.read_exact(&mut byte).unwrap();
            line.push(byte[0]);
            if byte[0] == b'\n' {
                break;
            }
        }
        tx.send((stdout, line)).unwrap();
    });
    let result = rx.recv_timeout(Duration::from_secs(20));
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let (stdout, line) = result.expect("bounded pause notification");
    reader.join().unwrap();
    assert_eq!(
        String::from_utf8(line).unwrap().trim(),
        format!("CPF-PAUSED {point}")
    );
    child.stdout = Some(stdout);
    child
}

#[cfg(feature = "storage-test-hooks")]
fn release(f: &Fixture, point: &str) {
    fs::write(f.path("barriers").join(format!("{point}.release")), "").unwrap();
}

fn assert_manifest_hashes(f: &Fixture, report: &Value) {
    use sha2::{Digest, Sha256};
    let manifest = f.manifest(report);
    let job = f
        .path(".cpforge/runs")
        .join(report["job"]["id"].as_str().unwrap());
    let version = f
        .path(".cpforge/submit/p")
        .join(report["submission"]["id"].as_str().unwrap());
    for (key, base) in [
        ("input", job.join("inputs").join("src")),
        ("file", version.join("files")),
    ] {
        let entries = manifest[key].as_array_of_tables().unwrap();
        assert_eq!(entries.len(), if key == "input" { 2 } else { 1 });
        for entry in entries {
            let path = entry["path"]
                .as_str()
                .unwrap()
                .split('/')
                .fold(base.clone(), |p, c| p.join(c));
            let bytes = fs::read(path).unwrap();
            assert_eq!(entry["bytes"].as_integer(), Some(bytes.len() as i64));
            assert_eq!(
                entry["sha256"].as_str(),
                Some(format!("{:x}", Sha256::digest(&bytes)).as_str())
            );
        }
    }
    assert_eq!(
        manifest["tested"].as_bool(),
        report["submission"]["tested"].as_bool()
    );
    assert_ne!(
        fs::read(job.join("inputs").join("src").join("main.cpp")).unwrap(),
        fs::read(version.join("files").join("main.cpp")).unwrap()
    );
}

#[test]
fn pinned_job_captures_inputs_inlines_and_publishes_without_builds() {
    let f = Fixture::new();
    let report = f.json(&[], 0);
    assert_manifest_hashes(&f, &report);
    assert_eq!(report["result"]["verdict"], "succeeded");
    assert_eq!(report["executions"].as_array().unwrap().len(), 2);
    assert_eq!(report["executions"][0]["stage"], "submit_probe");
    assert_eq!(report["executions"][1]["stage"], "submit");
    for execution in report["executions"].as_array().unwrap() {
        assert_eq!(execution["coverage"]["kind"], "started");
        assert!(execution["spec"]["path"].is_string());
        assert!(execution["record"]["path"].is_string());
    }
    assert_eq!(fs::read_dir(f.path(".cpforge/staging")).unwrap().count(), 0);
    let manifest = f.manifest(&report);
    assert_eq!(manifest["mode"].as_str(), Some("stage"));
    assert_eq!(manifest["tested"].as_bool(), Some(false));
    assert_eq!(manifest["tool"]["version"].as_str(), Some("distill 1.4.2"));
    assert_eq!(
        manifest["tool"]["spec_sha256"].as_str(),
        report["executions"][1]["spec"]["digest"].as_str()
    );
    assert!(manifest.get("test").is_none());
    assert_eq!(manifest["input"].as_array_of_tables().unwrap().len(), 2);
    assert_eq!(manifest["solution"].as_array_of_tables().unwrap().len(), 2);
    let path = report["submission"]["path"]["head"]["utf8"]
        .as_str()
        .unwrap();
    assert!(!fs::read_to_string(path).unwrap().contains("#include"));
    let job = report["job"]["id"].as_str().unwrap();
    assert!(
        f.path(".cpforge/runs")
            .join(job)
            .join("inputs")
            .join("src")
            .join("lib.h")
            .is_file()
    );
    assert!(
        !f.path(".cpforge/runs")
            .join(job)
            .join("submit")
            .join("external.toml")
            .exists()
    );
}

#[test]
fn unpinned_and_test_false_keep_the_wire_warning_and_human_confirmation() {
    let f = Fixture::new();
    f.stage(false, "test=false\n");
    let output = f.run(&["--json"], &[], 0);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["executions"].as_array().unwrap().len(), 1);
    assert_eq!(
        f.manifest(&report)["tool"]["version"].as_str(),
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
    assert!(
        String::from_utf8_lossy(&output.stderr).starts_with("Prepared local:p (submission tool,")
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("(submission tool, untested;"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("version probe"));
}

#[test]
fn probe_mismatches_and_failure_skip_submit_and_never_publish() {
    for (mode, code, verdict) in [
        ("empty", 7, "submit_version_mismatch"),
        ("long", 7, "submit_version_mismatch"),
        ("invalid", 7, "submit_version_mismatch"),
        ("exit", 3, "submit_failed"),
    ] {
        let f = Fixture::new();
        let report = f.json(&[("CPF_DISTILL_PROBE", mode)], code);
        assert_eq!(report["result"]["verdict"], verdict);
        assert_eq!(
            report["executions"][1]["coverage"]["reason"],
            "submit_not_succeeded"
        );
        assert_eq!(report["submission"]["preparation"]["kind"], "not_reached");
        assert!(!f.path(".cpforge/submit/p/current").exists());
    }
}

#[test]
fn artifact_selection_rejects_unsafe_empty_and_missing_outputs() {
    for (mode, reason) in [
        ("link", "not_regular"),
        ("badname", "name"),
        ("empty", "empty"),
        ("many", "too_many"),
        ("renamed", "submit_file_missing"),
    ] {
        let f = Fixture::new();
        let report = f.json(&[("CPF_DISTILL_MODE", mode)], 3);
        assert_eq!(report["result"]["verdict"], "submit_failed");
        assert_eq!(report["submission"]["preparation"]["reason"], reason);
        let path = report["submission"]["path"]["head"]["utf8"]
            .as_str()
            .unwrap();
        assert!(std::path::Path::new(path).is_dir());
        assert!(!f.path(".cpforge/submit/p/current").exists());
    }
}

#[test]
fn submit_exit_and_deadline_keep_out_without_publication() {
    for mode in ["exit", "sleep"] {
        let t = tested::Tested::new();
        t.config("cpp", "deadline_s=1\n");
        let report = t.report(&[("CPF_DISTILL_MODE", mode)], 3);
        assert_eq!(report["result"]["verdict"], "submit_failed");
        let job =
            t.f.path(".cpforge/runs")
                .join(report["job"]["id"].as_str().unwrap());
        assert_eq!(
            fs::read(job.join("submit").join("out").join("sentinel")).unwrap(),
            b"retained submit output\n"
        );
        assert!(!t.f.path(".cpforge/submit/p").exists());
        let executions = report["executions"].as_array().unwrap();
        assert_eq!(executions.len(), 10);
        assert_eq!(executions[0]["coverage"]["kind"], "started");
        assert_eq!(executions[1]["coverage"]["kind"], "started");
        assert_eq!(executions[1]["stage"], "submit");
        for execution in &executions[2..] {
            assert_eq!(
                execution["coverage"],
                serde_json::json!({"kind":"skipped", "reason":"submit_not_succeeded"})
            );
        }
        let tests = report["tests"].as_array().unwrap();
        assert_eq!(tests.len(), 3);
        for test in tests {
            assert_eq!(test["verdict"]["kind"], "not_run");
        }
    }
}

#[test]
fn removed_output_directory_is_not_named_in_the_final_report() {
    let f = Fixture::new();
    let report = f.json(&[("CPF_DISTILL_MODE", "remove_out")], 3);
    assert_eq!(report["result"]["verdict"], "submit_failed");
    assert_eq!(report["submission"]["preparation"]["kind"], "not_reached");
    assert!(report["submission"]["path"].is_null());
    assert!(!f.path(".cpforge/submit/p/current").exists());
    let job = f
        .path(".cpforge/runs")
        .join(report["job"]["id"].as_str().unwrap());
    assert!(!job.join("submit").join("out").exists());
    let persisted: Value =
        serde_json::from_slice(&fs::read(job.join("report.json")).unwrap()).unwrap();
    assert!(persisted["submission"]["path"].is_null());
}

#[cfg(target_os = "linux")]
#[test]
fn invalid_native_artifact_name_is_preserved_in_the_report() {
    use sha2::{Digest, Sha256};

    let f = Fixture::new();
    let report = f.json(&[("CPF_DISTILL_MODE", "badbytes")], 3);
    assert_eq!(report["result"]["verdict"], "submit_failed");
    let preparation = &report["submission"]["preparation"];
    assert_eq!(preparation["kind"], "artifact_invalid");
    assert_eq!(preparation["reason"], "name");
    assert_eq!(preparation["path"]["head"]["bytes_b64"], "Yf8=");
    assert_eq!(preparation["path"]["len"], "2");
    assert_eq!(preparation["path"]["truncated"], false);
    assert_eq!(
        preparation["path"]["sha256"],
        format!("{:x}", Sha256::digest(b"a\xff"))
    );
    let out = report["submission"]["path"]["head"]["utf8"]
        .as_str()
        .unwrap();
    assert!(std::path::Path::new(out).is_dir());
    assert!(!f.path(".cpforge/submit/p/current").exists());
}

#[test]
fn missing_build_program_and_newer_current_refuse_without_admission() {
    let f = Fixture::new();
    let output = f.run(&["--json"], &[], 7);
    let refusal: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(refusal["document"], "job_report");
    assert_eq!(refusal["outcome"], "refused");
    assert!(refusal["submission"].is_null());
    assert!(!f.path(".cpforge/runs").exists());
    f.write(".cpforge/submit/p/current", "schema=2\n");
    f.run(&["--no-test", "--json"], &[], 8);
    assert!(!f.path(".cpforge/runs").exists());
}

#[test]
fn stage_reports_use_events_and_solution_list_staleness() {
    let f = Fixture::new();
    let output = f.run(&["--no-test", "--events"], &[], 0);
    let lines: Vec<Value> = output
        .stdout
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice(l).unwrap())
        .collect();
    assert_eq!(lines[0]["command"], "submit_prep");
    assert!(lines.iter().any(|l| l["event"] == "job_finished"));
    let path = f.path("problems/p/problem.toml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(path, format!("{text}solution_files=['main.cpp']\n")).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_cpf"))
        .current_dir(&f.0.0)
        .arg("--config")
        .arg(f.path("user.toml"))
        .args(["--problem", "p", "status", "--json"])
        .output()
        .unwrap();
    assert!(status.status.success(), "{status:?}");
    let status: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status["problems"][0]["submit"]["state"], "stale");
    assert!(
        status["problems"][0]["diagnostics"]
            .to_string()
            .contains("solution_files")
    );
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn current_replace_failure_and_collision_retries_preserve_artifact_paths() {
    let f = Fixture::new();
    let report = f.json(&[("CPF_STORAGE_SUBMIT_FAULT", "current")], 9);
    assert_eq!(report["result"]["pre_delivery_exit"]["code"], 9);
    assert_eq!(report["submission"]["publication"]["current"], false);
    assert!(
        std::path::Path::new(
            report["submission"]["path"]["head"]["utf8"]
                .as_str()
                .unwrap()
        )
        .is_file()
    );
    assert_eq!(
        f.json(&[("CPF_STORAGE_SUBMIT_EXISTS", "2")], 0)["submission"]["publication"]["current"],
        true
    );
    let report = f.json(&[("CPF_STORAGE_SUBMIT_EXISTS", "3")], 8);
    assert_eq!(report["submission"]["publication"]["kind"], "not_published");
    assert_eq!(report["submission"]["publication"]["reason"], "exists");
    let staged = f
        .path(".cpforge/runs")
        .join(report["job"]["id"].as_str().unwrap())
        .join("submit")
        .join("version");
    assert!(staged.join("files").join("main.cpp").is_file());
    assert!(staged.join("manifest.toml").is_file());
    assert_eq!(fs::read_dir(f.path(".cpforge/staging")).unwrap().count(), 0);
    assert!(
        std::path::Path::new(
            report["submission"]["path"]["head"]["utf8"]
                .as_str()
                .unwrap()
        )
        .is_dir()
    );
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn busy_publication_preserves_the_complete_staged_version() {
    let f = Fixture::new();
    let point = "submit.before_publication";
    let child = paused(&f, point, &[]);
    let lock = f.0.lock();
    let guard = lock.acquire("held publication fixture").unwrap();
    release(&f, point);
    let output = Fixture::finish(child);
    drop(guard);
    assert_eq!(output.status.code(), Some(8), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["submission"]["publication"]["reason"], "lock_busy");
    let path = std::path::Path::new(
        report["submission"]["path"]["head"]["utf8"]
            .as_str()
            .unwrap(),
    );
    assert!(path.ends_with(std::path::Path::new("version").join("files")));
    assert!(path.join("main.cpp").is_file());
    assert!(!f.path(".cpforge/submit/p/current").exists());
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn publication_hands_the_complete_version_to_workspace_staging() {
    let f = Fixture::new();
    let point = "submit.publication_staged";
    let child = paused(&f, point, &[]);
    let handoffs: Vec<_> = fs::read_dir(f.path(".cpforge/staging"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(handoffs.len(), 1);
    let version = &handoffs[0];
    assert!(version.join("files").join("main.cpp").is_file());
    assert!(version.join("manifest.toml").is_file());
    assert!(!f.path(".cpforge/submit/p/current").exists());
    release(&f, point);
    let output = Fixture::finish(child);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["submission"]["publication"]["current"], true);
    assert_eq!(fs::read_dir(f.path(".cpforge/staging")).unwrap().count(), 0);
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn phase_three_program_choice_survives_removal_before_registration() {
    for pinned in [false, true] {
        for fallback in [false, true] {
            let f = Fixture::new();
            f.stage(pinned, "");
            let tools = Directory::new();
            let first = tools.path("first");
            let second = tools.path("second");
            fs::create_dir(&first).unwrap();
            fs::create_dir(&second).unwrap();
            let chosen = first.join("distill-choice");
            fs::copy(cpf_fixture::harness::fixture_path(), &chosen).unwrap();
            if fallback {
                fs::copy(
                    cpf_fixture::harness::fixture_path(),
                    second.join("distill-choice"),
                )
                .unwrap();
            }
            let config = fs::read_to_string(f.path("cpforge.toml")).unwrap().replace(
                &toml_edit::Value::from(cpf_fixture::harness::fixture_path().to_str().unwrap())
                    .to_string(),
                &toml_edit::Value::from("distill-choice").to_string(),
            );
            f.write("cpforge.toml", config);
            let path = std::env::join_paths([&first, &second]).unwrap();
            let point = "submit.after_preflight";
            let child = paused(&f, point, &[("PATH", path.to_str().unwrap())]);
            assert!(!f.path(".cpforge/runs").exists());
            fs::remove_file(chosen).unwrap();
            release(&f, point);
            let output = Fixture::finish(child);
            assert_eq!(output.status.code(), Some(10), "{output:?}");
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["outcome"], "finished");
            assert_eq!(report["result"]["verdict"], "infrastructure");
            assert_eq!(report["executions"][0]["coverage"]["kind"], "not_started");
            assert_eq!(
                report["executions"][0]["coverage"]["reason"]["kind"],
                "setup"
            );
            assert_eq!(
                report["executions"][0]["coverage"]["reason"]["os_error"],
                libc::ENOENT
            );
            if pinned {
                assert_eq!(
                    report["executions"][1]["coverage"]["reason"],
                    "submit_not_succeeded"
                );
            }
            assert!(report["submission"]["id"].is_null());
            assert!(!f.path(".cpforge/submit/p/current").exists());
        }
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn removed_probe_is_infrastructure_and_cancellation_beats_the_probe_gate() {
    use std::os::unix::process::ExitStatusExt;
    let f = Fixture::new();
    // The submit argv also names this executable; keep it outside the workspace
    // so the required source-capture guard permits the command.
    let tools = Directory::new();
    let probe = tools.path("probe");
    fs::copy(cpf_fixture::harness::fixture_path(), &probe).unwrap();
    let config = fs::read_to_string(f.path("cpforge.toml")).unwrap().replace(
        &toml_edit::Value::from(cpf_fixture::harness::fixture_path().to_str().unwrap()).to_string(),
        &toml_edit::Value::from(probe.to_str().unwrap()).to_string(),
    );
    f.write("cpforge.toml", config);
    let child = paused(&f, "submit.before_probe", &[]);
    fs::remove_file(probe).unwrap();
    release(&f, "submit.before_probe");
    let output = Fixture::finish(child);
    assert_eq!(output.status.code(), Some(10), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["result"]["verdict"], "infrastructure");
    assert_eq!(report["executions"][0]["coverage"]["kind"], "not_started");
    assert_eq!(
        report["executions"][0]["coverage"]["reason"]["kind"],
        "setup"
    );
    assert_eq!(
        report["executions"][0]["coverage"]["reason"]["os_error"],
        libc::ENOENT
    );
    assert_eq!(
        report["executions"][1]["coverage"]["reason"],
        "submit_not_succeeded"
    );

    let f = Fixture::new();
    let ack = f.path("signal-ready");
    let child = paused(
        &f,
        "submit.before_stage",
        &[
            ("CPF_DISTILL_PROBE", "empty"),
            ("CPF_STORAGE_SIGNAL_READY", ack.to_str().unwrap()),
        ],
    );
    // The control thread acknowledges intent before the admission barrier opens.
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    let until = Instant::now() + Duration::from_secs(5);
    while !ack.exists() {
        assert!(Instant::now() < until, "signal acknowledgement watchdog");
        std::thread::sleep(Duration::from_millis(2));
    }
    release(&f, "submit.before_stage");
    let output = Fixture::finish(child);
    assert_eq!(output.status.signal(), Some(libc::SIGINT), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["result"]["verdict"], "cancelled");
    assert_eq!(report["executions"][1]["coverage"]["reason"], "cancelled");
    assert_eq!(report["submission"]["preparation"]["kind"], "not_reached");
    assert!(!f.path(".cpforge/submit/p/current").exists());
}

#[path = "cli_submit_stage/tested.rs"]
mod tested;

#[cfg(feature = "storage-test-hooks")]
#[path = "cli_submit_stage/recovery.rs"]
mod recovery;

#[path = "cli_submit_stage/profile.rs"]
mod profile;

#[test]
fn failed_tool_and_version_probe_explain_why_nothing_was_published() {
    for (env, code, expected) in [
        (
            vec![("CPF_DISTILL_MODE", "exit")],
            3,
            "the submission tool exited with code 2.",
        ),
        (
            vec![("CPF_DISTILL_PROBE", "exit")],
            3,
            "the submission tool version probe exited with code 1.",
        ),
        (
            vec![("CPF_DISTILL_VERSION", "distill 2.0\n")],
            7,
            "the submission tool version does not match the configured expectation.",
        ),
    ] {
        let f = Fixture::new();
        let output = f.run(&["--no-test"], &env, code);
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(
            text.contains(&format!("submit-prep: not published: {expected}")),
            "{text}"
        );
        assert!(!text.lines().any(|l| l.starts_with("path:")), "{text}");
        if env[0].0 != "CPF_DISTILL_MODE" {
            assert!(
                text.contains("expected:")
                    && text.contains("distill 1")
                    && text.contains("cpforge.toml:"),
                "{text}"
            );
        }
        if env[0].0 == "CPF_DISTILL_VERSION" {
            assert!(text.contains("printed: distill 2.0"), "{text}");
        }
    }
}

#[test]
fn failed_tool_stderr_is_bounded_and_escaped() {
    let f = Fixture::new();
    let script = toml_edit::Value::from(
        "printf 'oops\\033[31m\\n' >&2; i=0; while [ $i -lt 30 ]; do echo detail >&2; i=$((i+1)); done; exit 3",
    );
    f.write(
        "cpforge.toml",
        format!(
            "schema=1\n[languages.cpp.submit]\nshell={{interpreter=['sh','-c'],script={script}}}\n"
        ),
    );
    let output = f.run(&["--no-test"], &[], 3);
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(
        text.contains("not published: the submission tool exited with code 3."),
        "{text}"
    );
    assert!(text.contains("oops\\u{1b}[31m"), "{text}");
    assert!(!text.contains('\u{1b}'), "{text}");
    assert!(text.contains("[output truncated]"), "{text}");
    assert!(text.matches("detail").count() <= 19, "{text}");
}

#[test]
fn missing_submit_tool_uses_the_shared_program_lookup_message() {
    let f = Fixture::new();
    f.write(
        "cpforge.toml",
        "schema=1\n[languages.cpp.submit]\nargv=['cpf-no-such-submit-w8b']\n",
    );
    let output = f.run(&["--no-test"], &[], 7);
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(
        text.contains("program \"cpf-no-such-submit-w8b\" not found on PATH ("),
        "{text}"
    );
    assert!(
        text.contains("cpforge.toml:3:")
            && text.contains("languages.cpp.submit.argv[0]")
            && text.contains("cpf doctor"),
        "{text}"
    );
    assert!(!text.contains("ResolveError"), "{text}");
}
