//! Real search programs; Windows exercises the same command lines at its gate.
#[path = "support/execution_diagnostics.rs"]
mod execution_diagnostics;
#[path = "support/spec_digest.rs"]
mod spec_digest;

use cpforge::report::wire;
use serde_json::Value;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "cli-stress-{}",
                cpforge::build::BuildId::generate().unwrap()
            ));
        fs::create_dir_all(&root).unwrap();
        let f = Self(cpforge::storage::paths::plain(
            &fs::canonicalize(root).unwrap(),
        ));
        f.write("cpforge.toml", "schema = 1\n");
        f.write("user.toml", "schema = 1\n");
        #[cfg(target_os = "macos")]
        f.write("user.toml", "schema = 1\n[languages.cpp.build]\nargv = ['g++-14', '-std=gnu++23', '-O2', '-Wall', '{sources}', '-o', '{artifact}']\n");
        f.write(
            ".cpforge/job-seq",
            "schema = 1\nepoch = '0123456789abcdef0123456789abcdef'\nnext = '0'\n",
        );
        f.problem("", "", "");
        f.program("gen.py", "import sys\nprint(sys.argv[-1])\n");
        f.program(
            "brute.py",
            "import sys\nsys.stdout.write(sys.stdin.read())\n",
        );
        f.program(
            "main.py",
            "import sys\nsys.stdout.write(sys.stdin.read())\n",
        );
        f
    }
    fn path(&self, relative: &str) -> PathBuf {
        relative.split('/').fold(self.0.clone(), |p, c| p.join(c))
    }
    fn write(&self, relative: &str, text: &str) {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn program(&self, name: &str, text: &str) {
        self.write(&format!("problems/A/{name}"), text);
    }
    fn problem(&self, config: &str, check: &str, stress: &str) {
        self.write("problems/A/problem.toml", &format!("schema = 1\n[problem]\nid = 'local:A'\n[config]\nlanguage = 'python'\n{config}\n{check}\n[stress]\ngenerator = {{ sources = ['gen.py'], language = 'python' }}\nbrute = {{ sources = ['brute.py'], language = 'python' }}\n{stress}\n"));
    }
    fn start(&self, args: &[&str], env: &[(&str, &str)]) -> std::process::Child {
        self.start_for_problem("A", args, env)
    }
    fn start_for_problem(
        &self,
        problem: &str,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> std::process::Child {
        Command::new(env!("CARGO_BIN_EXE_cpf"))
            .current_dir(&self.0)
            .args(["--problem", problem, "--config"])
            .arg(self.path("user.toml"))
            .args(args)
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PANIC_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .env_remove("CPF_STORAGE_STRESS_FAULT")
            .env_remove("CPF_HOOK_DEPTH")
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }
    fn run(&self, args: &[&str], code: i32) -> Output {
        self.finish(self.start(args, &[]), args, code)
    }
    fn finish(&self, child: std::process::Child, args: &[&str], code: i32) -> Output {
        let output = Self::finish_output(child);
        assert_eq!(
            output.status.code(),
            Some(code),
            "{args:?}: status={}\nstderr: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr),
            execution_diagnostics::output(&self.0, &output.stdout),
        );
        output
    }
    fn finish_output(mut child: std::process::Child) -> Output {
        let mut stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let out = std::thread::spawn(move || {
            let mut b = Vec::new();
            stdout.read_to_end(&mut b).unwrap();
            b
        });
        let err = std::thread::spawn(move || {
            let mut b = Vec::new();
            stderr.read_to_end(&mut b).unwrap();
            b
        });
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if start.elapsed() > Duration::from_secs(180) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("stress CLI watchdog expired");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        Output {
            status,
            stdout: out.join().unwrap(),
            stderr: err.join().unwrap(),
        }
    }
    fn jobs(&self) -> Vec<PathBuf> {
        fs::read_dir(self.path(".cpforge/runs"))
            .map(|d| d.map(|e| e.unwrap().path()).collect())
            .unwrap_or_default()
    }
    fn unchanged(&self, seq: &[u8]) {
        assert!(self.jobs().is_empty());
        assert_eq!(fs::read(self.path(".cpforge/job-seq")).unwrap(), seq);
    }
    fn search(&self, args: &[&str], code: i32) -> Option<Value> {
        self.search_with_time(args, code, "30s")
    }
    fn search_iterations(&self, args: &[&str], code: i32) -> Option<Value> {
        // The CLI contract requires a finite wall budget. Put it beyond the
        // unchanged 180 s process watchdog so only iterations can end this
        // search successfully, regardless of runner speed.
        let doc = self.search_with_time(args, code, "1440m")?;
        assert_eq!(doc["stress"]["stop"]["reason"], "iterations", "{doc}");
        Some(doc)
    }
    fn search_with_time(&self, args: &[&str], code: i32, time: &str) -> Option<Value> {
        let mut command = vec!["stress", "--json", "--time", time];
        command.extend_from_slice(args);
        let code = if cfg!(windows) { 10 } else { code };
        let seq = fs::read(self.path(".cpforge/job-seq")).unwrap();
        let output = self.run(&command, code);
        let doc = wire::read::read_json(&output.stdout).unwrap();
        if cfg!(windows) {
            self.unchanged(&seq);
            return None;
        }
        assert_eq!(doc["command"], "stress");
        assert_eq!(doc["tests"], serde_json::json!([]));
        assert_eq!(doc["aggregates"], serde_json::json!([]));
        assert!(output.stdout.len() <= 1024 * 1024);
        assert!(String::from_utf8_lossy(&output.stderr).contains(&format!(
            "stress start seed: {}",
            doc["stress"]["seeds"]["start"].as_str().unwrap()
        )));
        Some(doc)
    }
    fn trace(&self) {
        self.program("gen.py", &format!("import sys\nwith open({:?}, 'a') as f: f.write(' '.join(sys.argv[1:]) + '\\n')\nprint(sys.argv[-1])\n", self.path("trace").to_str().unwrap()));
    }
    fn class(doc: &Value, class: &str, reason: &str) {
        assert_eq!(doc["result"]["primary_verdict"], class, "{doc}");
        let row = doc["stress"]["classes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["class"] == class)
            .unwrap();
        assert_eq!(row["diagnostics"][0]["reason"], reason, "{doc}");
    }
}

#[test]
fn stress_uses_own_comparison_and_ignores_catalog_groups_and_overrides() {
    let f = Fixture::new();
    let check = "[check]\nscoring={groups=true}\n[[check.groups]]\nname='g'\npoints=10\ntests=['*']\n[check.checkers.unused]\nprogram='missing-checker'\nprofile='simple'\n";
    f.problem("", check, "");
    f.write("problems/A/tests.toml", "schema=1\n[[test]]\nid='catalog'\ninput='tests/catalog.in'\norigin='custom'\nenabled=false\ncheck={checker='unknown'}\n");
    let Some(doc) = f.search(&["--seed", "0", "--iterations", "1"], 0) else {
        return;
    };
    assert_eq!(
        doc["stress"]["effective_judge"],
        serde_json::json!({"kind":"compare","overrides_ignored":true,"groups_applicable":false})
    );
    assert_eq!(doc["target"]["check"]["scoring"]["kind"], "pass_fail");
    assert!(doc["result"]["score"].is_null());
    assert!(
        doc["roles"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["name"].is_null() && r["role"] != "checker")
    );
    let human = f.run(&["stress", "--seed", "0", "--iterations", "1"], 0);
    let human = String::from_utf8_lossy(&human.stderr);
    assert!(
        human.contains("overrides ignored") && human.contains("groups not applicable"),
        "{human}"
    );
    // Saved failures can be assigned explicitly when imported into the catalog.
    f.program("main.py", "print('wrong')\n");
    let saved = f.search(&["--seed", "0", "--iterations", "1"], 1).unwrap();
    let id = saved["stress"]["failures"][0]["id"].as_str().unwrap();
    f.problem("", &check.replace("tests=['*']", "tests=[]"), "");
    f.run(&["test", "add", "--from-stress", id, "--group", "g"], 0);
    let catalog = fs::read_to_string(f.path("problems/A/tests.toml")).unwrap();
    let catalog: toml_edit::DocumentMut = catalog.parse().unwrap();
    let entry = catalog["test"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .find(|entry| entry["origin"].as_str() == Some("stress"))
        .unwrap();
    assert_eq!(entry["group"].as_str(), Some("g"));
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn interactive_search_and_replay_ignore_catalog_judges_and_dependent_groups() {
    let f = Fixture::new();
    f.program(
        "main.py",
        "import sys\nprint(sys.stdin.readline(),end='',flush=True)\n",
    );
    f.program(
        "brute.py",
        "import sys\nprint(sys.stdin.readline(),end='',flush=True)\n",
    );
    f.program("int.py", "import sys,pathlib\nprint('hello',flush=True)\nassert sys.stdin.readline()=='hello\\n'\npathlib.Path(sys.argv[2]).write_text('output')\nscore=100 if 'brute_interactor' in sys.argv[2] else 50\npathlib.Path(sys.argv[4]).write_text(f'<result outcome=\"points\" points=\"{score}\"/>')\nsys.exit(7)\n");
    let check = "[check]\nkind='interactive'\nanswer='none'\nscoring={points=true,scale=100,aggregation='groups'}\n[[check.groups]]\nname='base'\npoints=10\ntests=['compare']\n[[check.groups]]\nname='dependent'\npoints=20\ntests=['named']\nrequires=['base']\n[check.checkers.unused]\nsources=['missing.cpp']\nlanguage='cpp'\nprofile='testlib'\n[check.interactive]\nchecking='interactor'\ninteractor={sources=['int.py'],language='python',profile='testlib'}\n";
    let interactive = |stress: &str| {
        f.problem("", check, stress);
        let path = f.path("problems/A/problem.toml");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(
            path,
            text.replace("id = 'local:A'", "id = 'local:A'\nkind='interactive'"),
        )
        .unwrap();
    };
    interactive("min_score='51'");
    f.write("problems/A/tests.toml", "schema=1\n[[test]]\nid='compare'\ninput='tests/compare.in'\nanswer='tests/compare.ans'\norigin='custom'\nenabled=true\ncheck={compare={exact=true}}\n[[test]]\nid='named'\ninput='tests/named.in'\nanswer='tests/named.ans'\norigin='custom'\nenabled=true\ncheck={checker='unused'}\n");
    for name in ["compare", "named"] {
        f.write(&format!("problems/A/tests/{name}.in"), "catalog input");
        f.write(&format!("problems/A/tests/{name}.ans"), "catalog answer");
    }
    let Some(search) = f.search(&["--seed", "0", "--iterations", "1"], 1) else {
        return;
    };
    Fixture::class(&search, "candidate_failure", "score_below_threshold");
    let id = search["stress"]["failures"][0]["id"].as_str().unwrap();
    interactive("min_score='50'");
    let replay = replay::replay(&f, id, false, 0);
    for report in [&search, &replay] {
        assert_eq!(
            report["stress"]["effective_judge"],
            serde_json::json!({"kind":"interactive","overrides_ignored":true,"groups_applicable":false})
        );
        assert!(report["result"]["score"].is_null());
        assert!(
            report["roles"]
                .as_array()
                .unwrap()
                .iter()
                .all(|role| role["name"].is_null())
        );
        assert!(
            report["roles"]
                .as_array()
                .unwrap()
                .iter()
                .all(|role| role["role"] != "checker")
        );
    }
    assert_eq!(replay["stress"]["classes"][0]["class"], "passed");
    assert_eq!(replay["stress"]["classes"][0]["count"], "1");
}

#[test]
fn st_r01_generator_seed_is_last_argument_and_increases() {
    let f = Fixture::new();
    f.trace();
    f.write(
        "cpforge.toml",
        "schema = 1\n[languages.python.run]\nargv = ['python3', '-B', '{source}', 'prefix']\n",
    );
    if let Some(doc) = f.search(&["--seed", "5", "--iterations", "4"], 0) {
        assert_eq!(doc["stress"]["seeds"]["start"], "5");
        assert_eq!(
            fs::read_to_string(f.path("trace")).unwrap(),
            "prefix 5\nprefix 6\nprefix 7\nprefix 8\n"
        );
        assert_eq!(doc["stress"]["runs"], "12");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn iteration_progress_can_be_disabled_without_changing_search_results() {
    let f = Fixture::new();
    // Iteration notices are timer-driven, so only their absence is guaranteed.
    f.program("main.py", "print('different')\n");
    for disabled in [false, true] {
        let mut args = vec!["stress", "--json", "--seed", "0", "--iterations", "1"];
        if disabled {
            args.push("--no-iteration-progress");
        }
        let output = f.run(&args, 1);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if disabled {
            assert!(!stderr.contains("iteration 0:"), "{stderr}");
        }
        assert!(stderr.contains("stress start seed: 0"), "{stderr}");
        assert!(stderr.contains("1 iterations from seed 0"), "{stderr}");
        let doc = wire::read::read_json(&output.stdout).unwrap();
        assert_eq!(doc["stress"]["iterations"]["retired"], "1");
        assert_eq!(doc["stress"]["classes"][0]["class"], "candidate_failure");
        assert_eq!(doc["stress"]["classes"][0]["count"], "1");
    }
}

#[test]
fn st_r02_seed_boundary_and_wrapping_refusal_before_admission() {
    let f = Fixture::new();
    f.trace();
    if let Some(doc) = f.search(&["--seed", "18446744073709551614", "--iterations", "2"], 0) {
        assert_eq!(doc["stress"]["seeds"]["last"], "18446744073709551615");
        assert_eq!(
            fs::read_to_string(f.path("trace")).unwrap(),
            "18446744073709551614\n18446744073709551615\n"
        );
    }
    let f = Fixture::new();
    let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
    let output = f.run(
        &[
            "stress",
            "--seed",
            "18446744073709551614",
            "--iterations",
            "3",
        ],
        if cfg!(windows) { 10 } else { 7 },
    );
    if !cfg!(windows) {
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(err.contains("18446744073709551614") && err.contains("3") && err.contains("wrap"));
    }
    f.unchanged(&seq);
}

#[test]
fn st_r03_os_seed_is_reported_printed_and_repeatable() {
    let f = Fixture::new();
    f.trace();
    if let Some(doc) = f.search(&["--iterations", "2"], 0) {
        let seed = doc["stress"]["seeds"]["start"].as_str().unwrap();
        assert!(seed.parse::<u64>().unwrap() <= i64::MAX as u64);
        let original = fs::read(f.path("trace")).unwrap();
        fs::remove_file(f.path("trace")).unwrap();
        f.search(&["--seed", seed, "--iterations", "2"], 0).unwrap();
        assert_eq!(fs::read(f.path("trace")).unwrap(), original);
    }
}

#[test]
fn st_r04_all_applicable_roles_build_once_in_contract_order() {
    let f = Fixture::new();
    f.write("problems/A/problem.toml", "schema = 1\n[problem]\nid = 'local:A'\n[config]\nlanguage = 'cpp'\n[check]\nkind = 'checker'\nchecker = { sources = ['check.cpp'], language = 'cpp', profile = 'simple' }\nvalidator = { sources = ['val.cpp'], language = 'cpp', profile = 'simple' }\n[stress]\ngenerator = { sources = ['gen.cpp'], language = 'cpp' }\nbrute = { sources = ['brute.cpp'], language = 'cpp' }\n");
    f.program(
        "gen.cpp",
        "#include <iostream>\nint main(int n,char**v){std::cout<<v[n-1]<<'\\n';}\n",
    );
    for name in ["brute.cpp", "main.cpp"] {
        f.program(
            name,
            "#include <iostream>\nint main(){std::cout<<std::cin.rdbuf();}\n",
        );
    }
    for name in ["check.cpp", "val.cpp"] {
        f.program(name, "int main(){return 0;}\n");
    }
    if let Some(doc) = f.search(&["--seed", "0", "--iterations", "3"], 0) {
        // Batch has five roles; the sixth build in §3.1 is the parked interactor.
        assert_eq!(doc["executions"].as_array().unwrap().len(), 5);
        let roles: Vec<_> = doc["roles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["checker", "validator", "generator", "brute"]);
        let indices: Vec<_> = doc["roles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["build"]["execution"].clone())
            .collect();
        assert_eq!(
            indices,
            serde_json::json!([1, 2, 3, 4]).as_array().unwrap().clone()
        );
        assert_eq!(doc["stress"]["runs"], "15");
        wire::read::read_roles(&doc["roles"], true).unwrap();
        assert_eq!(doc["fingerprints"]["judge"].as_str().unwrap().len(), 64);
    }
}

#[test]
fn failed_generator_build_skips_later_brute_build() {
    let f = Fixture::new();
    f.program("gen.cpp", "this is a syntax error\n");
    f.program("brute.cpp", "int main() { return 0; }\n");
    f.problem("", "", "");
    let problem = fs::read_to_string(f.path("problems/A/problem.toml"))
        .unwrap()
        .replace(
            "sources = ['gen.py'], language = 'python'",
            "sources = ['gen.cpp'], language = 'cpp'",
        )
        .replace(
            "sources = ['brute.py'], language = 'python'",
            "sources = ['brute.cpp'], language = 'cpp'",
        );
    f.write("problems/A/problem.toml", &problem);
    if let Some(doc) = f.search(&["--seed", "1", "--iterations", "2"], 3) {
        assert_eq!(doc["result"]["primary_verdict"], "build_failed");
        assert_eq!(doc["stress"]["iterations"]["admitted"], "0");
        assert_eq!(doc["stress"]["stop"]["reason"], "build_failed");
        assert_eq!(doc["stress"]["runs"], "0");
        assert_eq!(doc["executions"].as_array().unwrap().len(), 2);
        assert_eq!(doc["executions"][0]["coverage"]["kind"], "started");
        assert_eq!(
            doc["executions"][1]["coverage"],
            serde_json::json!({"kind":"skipped", "reason":"build_not_succeeded"})
        );
        assert_eq!(doc["roles"][0]["role"], "generator");
        assert_eq!(doc["roles"][0]["build"]["result"]["kind"], "failed");
        assert_eq!(doc["roles"][1]["role"], "brute");
        assert_eq!(
            doc["roles"][1]["build"]["result"],
            serde_json::json!({"kind":"skipped", "reason":"build_not_succeeded"})
        );
        assert!(!f.jobs()[0].join("r00001").join("spec.json").exists());
    }
}

#[test]
fn st_r06_generator_exit_signal_cap_and_deadline() {
    for (source, reason, limits) in [
        ("raise SystemExit(1)\n", "nonzero_exit", ""),
        (
            "import os,signal\nos.kill(os.getpid(),signal.SIGTERM)\n",
            "signal",
            "",
        ),
        (
            "import sys\nsys.stdout.write('x'*4097)\n",
            "output_budget",
            ", stdout_cap = 4096",
        ),
        (
            "import time\ntime.sleep(10)\n",
            "wall_deadline",
            ", deadline_s = '20ms'",
        ),
    ] {
        let f = Fixture::new();
        f.program("gen.py", source);
        let p = fs::read_to_string(f.path("problems/A/problem.toml"))
            .unwrap()
            .replace(
                "sources = ['gen.py'], language = 'python'",
                &format!("sources = ['gen.py'], language = 'python'{limits}"),
            );
        f.write("problems/A/problem.toml", &p);
        if let Some(doc) = f.search(&["--seed", "1", "--iterations", "1"], 5) {
            Fixture::class(&doc, "generator_failure", reason);
            assert_eq!(doc["stress"]["runs"], "1");
        }
    }
}

#[test]
fn st_r07_validator_profiles_keep_invalid_data_separate() {
    for (profile, code, reason) in [
        ("simple", 1, "invalid_input"),
        ("testlib", 3, "validation_failed"),
    ] {
        let f = Fixture::new();
        f.program(
            "val.py",
            // A wrongly delivered input exits 0 (valid), so the job would pass.
            &format!(
                "import sys\nok = sys.stdin.read() == '5\\n'\nif {simple}:\n    ok = ok and len(sys.argv) == 2 and open(sys.argv[1]).read() == '5\\n'\nelse:\n    ok = ok and len(sys.argv) == 1\nraise SystemExit({code} if ok else 0)\n",
                simple = if profile == "simple" { "True" } else { "False" }
            ),
        );
        f.problem("", &format!("[check]\nvalidator = {{ sources = ['val.py'], language = 'python', profile = '{profile}' }}"), "");
        if let Some(doc) = f.search(&["--seed", "5", "--iterations", "1"], 5) {
            Fixture::class(&doc, "validator_failure", reason);
            assert_eq!(doc["stress"]["runs"], "2");
        }
    }
}

#[test]
fn st_r08_brute_exit_and_invalid_float_answer_skip_candidate() {
    for (source, config, reason) in [
        ("raise SystemExit(1)\n", "", "nonzero_exit"),
        (
            // Compare spec §5.5: a `special` token is an invalid float answer.
            "print('nan')\n",
            "compare = { float = { abs = 0.0001, rel = 0.0001 } }",
            "invalid_answer",
        ),
    ] {
        let f = Fixture::new();
        f.program("brute.py", source);
        f.problem(config, "", "");
        if let Some(doc) = f.search(&["--seed", "0", "--iterations", "1"], 5) {
            Fixture::class(&doc, "oracle_failure", reason);
            assert_eq!(doc["stress"]["runs"], "2");
        }
    }
}

fn testlib(f: &Fixture, outcome: &str, code: i32) {
    f.program("check.py", &format!("import sys\nassert len(sys.argv) == 6 and sys.argv[-1] == '-appes'\nopen(sys.argv[4], 'w').write('<result outcome=\"{outcome}\"></result>')\nraise SystemExit({code})\n"));
    f.problem("", "[check]\nkind = 'checker'\nchecker = { sources = ['check.py'], language = 'python', profile = 'testlib' }", "");
}

#[test]
fn st_r09_checker_declared_fail_and_signal() {
    for signal in [false, true] {
        let f = Fixture::new();
        testlib(&f, "fail", 3);
        if signal {
            f.program(
                "check.py",
                "import os,signal\nos.kill(os.getpid(),signal.SIGTERM)\n",
            );
        }
        if let Some(doc) = f.search(&["--seed", "0", "--iterations", "1"], 5) {
            Fixture::class(
                &doc,
                "judge_failure",
                if signal { "signal" } else { "declared_fail" },
            );
        }
    }
}

#[test]
fn st_r10_candidate_mismatch_deadline_wa_pe_and_score() {
    let f = Fixture::new();
    f.program("main.py", "s=input()\nprint('wrong' if s == '3' else s)\n");
    if let Some(doc) = f.search(&["--seed", "0", "--iterations", "6"], 1) {
        Fixture::class(&doc, "candidate_failure", "token_mismatch");
        assert_eq!(doc["stress"]["iterations"]["retired"], "4");
        assert_eq!(doc["stress"]["classes"][1]["first"]["seed"], "3");
        assert_eq!(doc["stress"]["stop"]["reason"], "failure");
    }
    let f = Fixture::new();
    f.program("main.py", "import time\ntime.sleep(10)\n");
    if let Some(doc) = f.search(
        &["--seed", "0", "--iterations", "1", "--deadline", "20ms"],
        1,
    ) {
        Fixture::class(&doc, "candidate_failure", "wall_deadline");
    }
    for (outcome, code, reason) in [
        ("wrong-answer", 1, "wrong_answer"),
        ("presentation-error", 2, "presentation_error"),
        ("points\" points=\"50", 7, "score_below_threshold"),
    ] {
        let f = Fixture::new();
        testlib(&f, outcome, code);
        if code == 7 {
            let p = fs::read_to_string(f.path("problems/A/problem.toml"))
                .unwrap()
                .replace(
                    "kind = 'checker'",
                    "kind = 'checker'\nscoring = { points = true, scale = 100 }",
                );
            f.write("problems/A/problem.toml", &(p + "min_score = '60'\n"));
        }
        if let Some(doc) = f.search(&["--seed", "0", "--iterations", "1"], 1) {
            Fixture::class(&doc, "candidate_failure", reason);
        }
    }
}

#[test]
fn st_r11_constructive_checker_gets_empty_answer() {
    for fail in [false, true] {
        let f = Fixture::new();
        f.program(
            "check.py",
            &format!(
                // A non-empty answer inverts the outcome, so either case fails.
                "import sys\nok = len(sys.argv) == 4 and open(sys.argv[3], 'rb').read() == b''\nraise SystemExit({0} if ok else 1 - {0})\n",
                i32::from(fail)
            ),
        );
        f.problem("", "[check]\nkind = 'checker'\nanswer = 'none'\nchecker = { sources = ['check.py'], language = 'python', profile = 'simple' }", "");
        let p = fs::read_to_string(f.path("problems/A/problem.toml"))
            .unwrap()
            .replace(
                "brute = { sources = ['brute.py'], language = 'python' }\n",
                "",
            );
        f.write("problems/A/problem.toml", &p);
        if let Some(doc) = f.search(&["--seed", "0", "--iterations", "1"], i32::from(fail)) {
            assert_eq!(doc["stress"]["runs"], "3");
            assert_eq!(
                doc["result"]["primary_verdict"],
                if fail { "candidate_failure" } else { "passed" }
            );
        }
    }
}

#[test]
fn st_r12_validation_gates_brute_and_answer_bytes_are_preserved() {
    for valid in [false, true] {
        let f = Fixture::new();
        f.program(
            "val.py",
            &format!("raise SystemExit({})\n", i32::from(!valid)),
        );
        f.program(
            "brute.py",
            "import sys\nsys.stdout.buffer.write(b'00\\n\\x00\\xff')\n",
        );
        f.program(
            "check.py",
            "import sys\nassert open(sys.argv[3], 'rb').read() == b'00\\n\\x00\\xff'\nraise SystemExit(1)\n",
        );
        f.problem("", "[check]\nkind = 'checker'\nvalidator = { sources = ['val.py'], language = 'python', profile = 'simple' }\nchecker = { sources = ['check.py'], language = 'python', profile = 'simple' }", "");
        if let Some(doc) = f.search(
            &["--seed", "0", "--iterations", "1"],
            if valid { 1 } else { 5 },
        ) {
            assert_eq!(doc["stress"]["runs"], if valid { "5" } else { "2" });
            let saved = failure_path(&f, &doc, 0);
            let manifest = failure_manifest(&saved);
            if valid {
                assert_eq!(manifest["answer"].as_str(), Some("out/brute"));
                assert_eq!(
                    fs::read(saved.join("out").join("brute")).unwrap(),
                    b"00\n\x00\xff"
                );
            } else {
                assert!(manifest.get("answer").is_none());
                assert!(!saved.join("out").join("brute").exists());
            }
        }
    }
}

#[test]
fn st_r13_stop_on_failure_and_keep_going_exact_counts() {
    for keep in [false, true] {
        let f = Fixture::new();
        f.program(
            "main.py",
            "s=input()\nprint('wrong' if s in ['4','9'] else s)\n",
        );
        let mut args = vec!["--seed", "0", "--iterations", "30"];
        if keep {
            args.push("--keep-going");
        }
        if let Some(doc) = f.search(&args, 1) {
            let s = &doc["stress"];
            assert_eq!(s["iterations"]["retired"], if keep { "30" } else { "5" });
            assert_eq!(s["iterations"]["saved"], if keep { 2 } else { 1 });
            assert_eq!(s["iterations"]["promoted"], if keep { 2 } else { 1 });
            assert_eq!(s["iterations"]["not_saved"], "0");
            assert_eq!(s["failures_dropped"], "0");
            assert_eq!(
                s["failures"].as_array().unwrap().len(),
                if keep { 2 } else { 1 }
            );
            assert_eq!(s["classes"][0]["class"], "passed");
            assert_eq!(s["classes"][0]["count"], if keep { "28" } else { "4" });
            assert_eq!(s["classes"][1]["class"], "candidate_failure");
            assert_eq!(s["classes"][1]["count"], if keep { "2" } else { "1" });
            assert_eq!(
                s["stop"]["reason"],
                if keep { "iterations" } else { "failure" }
            );
            let saved: &[u64] = if keep { &[4, 9] } else { &[4] };
            for (index, k) in saved.iter().enumerate() {
                assert_eq!(s["failures"][index]["iteration"], k.to_string());
                assert_eq!(s["failures"][index]["saved"]["kind"], "promoted");
                let path = failure_path(&f, &doc, index);
                assert_eq!(
                    fs::read(path.join("input")).unwrap(),
                    format!("{k}\n").as_bytes()
                );
                assert!(path.join("out").join("candidate").is_file());
                let run = f.jobs()[0]
                    .join("iterations")
                    .join(format!("{k}.candidate"));
                assert!(!run.join("out").exists());
                assert!(run.join("record.json").is_file());
            }
        }
    }
}

#[test]
fn st_r14_two_hundred_passes_leave_no_iteration_entry() {
    let f = Fixture::new();
    if let Some(doc) = f.search_iterations(&["--seed", "0", "--iterations", "200"], 0) {
        assert_eq!(doc["result"]["primary_verdict"], "passed");
        assert_eq!(doc["stress"]["iterations"]["retired"], "200");
        assert_eq!(
            fs::read_dir(f.jobs()[0].join("iterations"))
                .unwrap()
                .count(),
            0
        );
        assert!(!f.path("problems/A/stress/failures").exists());
    }
}

#[test]
fn st_r15_time_budget_finishes_the_live_iteration() {
    let f = Fixture::new();
    f.program(
        "brute.py",
        "import sys,time\ntime.sleep(.3)\nsys.stdout.write(sys.stdin.read())\n",
    );
    let before = Instant::now();
    let args = [
        "stress",
        "--json",
        "--seed",
        "0",
        "--iterations",
        "100",
        "--time",
        "1s",
    ];
    let out = f.run(&args, if cfg!(windows) { 10 } else { 0 });
    if cfg!(windows) {
        assert!(f.jobs().is_empty());
        return;
    }
    let doc = wire::read::read_json(&out.stdout).unwrap();
    assert_eq!(doc["stress"]["stop"]["reason"], "time_budget");
    assert!(
        doc["stress"]["iterations"]["retired"]
            .as_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            >= 1
    );
    assert!(before.elapsed() < Duration::from_secs(7));
}

#[test]
fn st_r18_file_io_refuses_before_admission() {
    let f = Fixture::new();
    f.problem("io = { input = 'input.txt' }", "", "");
    let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
    let out = f.run(&["stress"], 7);
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("stress with file-based I/O is unsupported in this version")
    );
    f.unchanged(&seq);
}

#[test]
fn st_r19_stress_diagnostics_and_inspection_are_consumer_specific() {
    for (change, key) in [
        ("missing", "generator"),
        ("profile", "generator.profile"),
        ("seed", "brute.seed"),
        ("iterations = 0", "iterations"),
        ("time_s = 0", "time_s"),
        ("unknown = true", "unknown"),
        ("no-brute", "brute"),
        ("min_score = '60'", "min_score"),
        ("over-scale", "min_score"),
    ] {
        let f = Fixture::new();
        f.problem("", "", if change.contains('=') { change } else { "" });
        let mut p = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
        p = match change {
            "missing" => p.replace("generator = { sources = ['gen.py'], language = 'python' }\n", ""),
            "profile" => p.replace("sources = ['gen.py'], language = 'python'", "sources = ['gen.py'], language = 'python', profile = 'simple'"),
            "seed" => p.replace("sources = ['brute.py'], language = 'python'", "sources = ['brute.py'], language = 'python', seed = 'env'"),
            "no-brute" => p.replace("brute = { sources = ['brute.py'], language = 'python' }\n", ""),
            "over-scale" => p.replace("[stress]", "[check]\nkind = 'checker'\nscoring = { points = true, scale = 100 }\nchecker = { sources = ['check.py'], language = 'python', profile = 'simple' }\n[stress]") + "min_score = '101'\n",
            _ => p,
        };
        f.write("problems/A/problem.toml", &p);
        let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
        for args in [
            vec!["stress"],
            vec!["config", "check"],
            vec!["config", "show", "--json"],
        ] {
            let output = f.run(&args, 7);
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(&format!("stress.{key}")),
                "{change}: {output:?}"
            );
            f.unchanged(&seq);
        }
        f.program("check.py", "raise SystemExit(0)\n");
        f.program("tests/a.in", "7\n");
        f.program("tests/a.ans", "7\n");
        f.program("tests.toml", "schema = 1\n[[test]]\nid = 'a'\ninput = 'tests/a.in'\nanswer = 'tests/a.ans'\norigin = 'custom'\nenabled = true\n");
        f.run(&["test"], if cfg!(windows) { 10 } else { 0 });
    }
    let f = Fixture::new();
    let out = f.run(&["config", "show", "--origin"], 0);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("stress")
            && text.contains("10000")
            && text.contains("gen.py")
            && text.contains("problem.toml")
    );
    assert!(f.jobs().is_empty());
}

#[test]
fn st_r20_default_candidate_cap_and_exact_generator_cap() {
    let f = Fixture::new();
    f.program(
        "main.py",
        "import sys\nsys.stdout.buffer.write(b'x' * (64*1024*1024+1))\n",
    );
    if let Some(doc) = f.search(&["--seed", "0", "--iterations", "1"], 1) {
        Fixture::class(&doc, "candidate_failure", "output_budget");
    }
    let f = Fixture::new();
    f.program(
        "gen.py",
        "import sys\nsys.stdout.buffer.write(b'x' * (64*1024*1024))\n",
    );
    if let Some(doc) = f.search(&["--seed", "0", "--iterations", "1"], 0) {
        assert_eq!(
            doc["stress"]["captured_bytes"],
            (3u64 * 64 * 1024 * 1024).to_string()
        );
    }
}

#[test]
fn st_p14_usage_errors_allocate_nothing() {
    let f = Fixture::new();
    let id = "f-0123456789abcdef0123456789abcdef-0-0";
    let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
    for args in [
        vec!["--iterations", "0"],
        vec!["--iterations", "x"],
        vec!["--seed", "18446744073709551616"],
        vec!["--time", "0"],
        vec!["--json", "--events"],
        vec!["--replay", id, "--seed", "1"],
        vec!["--replay", id, "--iterations", "5"],
        vec!["--replay-binaries", id, "--keep-going"],
        vec!["--replay", id, "--replay-binaries", id],
        vec!["--replay", "f-ABC"],
        vec!["--replay-binaries", "nope"],
    ] {
        let mut command = vec!["stress"];
        command.extend(args);
        f.run(&command, 2);
        f.unchanged(&seq);
    }
}

#[test]
fn stress_events_use_iteration_identities_and_end_with_the_report() {
    let f = Fixture::new();
    let out = f.run(
        &[
            "stress",
            "--seed",
            "5",
            "--iterations",
            "2",
            "--events=output",
        ],
        if cfg!(windows) { 10 } else { 0 },
    );
    let lines: Vec<Value> = out
        .stdout
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| wire::read::read_json(l).unwrap())
        .collect();
    assert_eq!(lines[0]["document"], "event_stream");
    assert_eq!(lines.last().unwrap()["event"], "report");
    let mut previous = None;
    for line in &lines {
        if let Some(seq) = line["seq"].as_str() {
            let seq = seq.parse::<u64>().unwrap();
            assert!(previous.is_none_or(|p| p < seq));
            previous = Some(seq);
        }
    }
    if cfg!(windows) {
        assert!(f.jobs().is_empty());
        return;
    }
    assert!(
        lines
            .iter()
            .any(|l| l["event"] == "iteration_run_started" && l["run"] == "1.candidate")
    );
    assert!(
        lines
            .iter()
            .filter(|l| l["event"] == "iteration_run_started")
            .all(|l| !l["run"].as_str().unwrap().starts_with('r'))
    );
    assert_eq!(
        lines.last().unwrap()["report"]["stress"]["seeds"]["start"],
        "5"
    );
}

#[test]
fn stress_shell_role_assets_prebuilt_brute_and_config_budgets() {
    let f = Fixture::new();
    f.write("cpforge.toml", r#"schema = 1
[languages.generator]
sources = ["gen.py"]
build = false
[languages.generator.run]
shell = { interpreter = ["sh", "-c"], script = 'test "$0" = cpf || exit 9; cat words; printf "%s\n" "$2"', args = ["{source}"] }
"#);
    f.program("words", "prefix\n");
    f.program("brute.sh", "#!/bin/sh\ncat\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            f.path("problems/A/brute.sh"),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
    }
    f.write("problems/A/problem.toml", "schema = 1\n[problem]\nid = 'local:A'\n[config]\nlanguage = 'python'\n[stress]\ngenerator = { sources = ['gen.py'], language = 'generator', assets = ['words'] }\nbrute = { program = 'brute.sh' }\niterations = 2\ntime_s = '5s'\n");
    if let Some(doc) = f.search(&["--seed", "9"], 0) {
        assert_eq!(doc["stress"]["iterations"]["retired"], "2");
        assert_eq!(doc["stress"]["budget"]["iterations"], "2");
        assert!(doc["fingerprints"]["judge"].is_null());
    }
}

#[cfg(windows)]
#[test]
fn st_r16_real_batch_plateau_is_refused_before_admission() {
    let f = Fixture::new();
    f.search(&["--iterations", "2000", "--seed", "0"], 0);
}

#[cfg(windows)]
#[test]
fn st_r17_blocked_delivery_search_is_refused_before_admission() {
    let f = Fixture::new();
    f.search(&["--iterations", "2000", "--seed", "19", "--keep-going"], 0);
}

#[test]
fn stress_role_plan_errors_precede_admission_but_follow_the_platform_gate() {
    for case in ["missing", "guard", "limit"] {
        let f = Fixture::new();
        if case == "missing" {
            fs::remove_file(f.path("problems/A/gen.py")).unwrap();
        }
        if case == "guard" {
            f.write("cpforge.toml", "schema = 1\n[languages.generator]\nsources = ['gen.py']\nbuild = false\n[languages.generator.run]\nargv = ['python3', '-B', '{source}', '../../../../../../outside']\n");
        }
        if case == "limit" {
            f.write("cpforge.toml", "schema = 1\n[languages.generator]\nsources = ['gen.py']\nbuild = false\n[languages.generator.run]\nargv = ['python3', '-B', '{source}']\nlimits = { job_commit = '1GiB' }\n");
        }
        if case != "missing" {
            let p = fs::read_to_string(f.path("problems/A/problem.toml"))
                .unwrap()
                .replace(
                    "sources = ['gen.py'], language = 'python'",
                    "sources = ['gen.py'], language = 'generator'",
                );
            f.write("problems/A/problem.toml", &p);
        }
        let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
        f.run(
            &["stress", "--seed", "0", "--iterations", "1"],
            if cfg!(windows) { 10 } else { 7 },
        );
        f.unchanged(&seq);
    }
}

fn failure_path(f: &Fixture, report: &Value, index: usize) -> PathBuf {
    let path = report["stress"]["failures"][index]["saved"]["path"]
        .as_str()
        .unwrap();
    f.path(path)
}
fn failure_manifest(path: &Path) -> toml_edit::DocumentMut {
    fs::read_to_string(path.join("failure.toml"))
        .unwrap()
        .parse()
        .unwrap()
}
fn verify_failure(path: &Path) -> toml_edit::DocumentMut {
    use sha2::{Digest, Sha256};
    let manifest = failure_manifest(path);
    assert_eq!(manifest["schema"].as_integer(), Some(1));
    assert_eq!(
        manifest["id"].as_str(),
        path.file_name().and_then(|n| n.to_str())
    );
    fn files(base: &Path, directory: &Path, result: &mut Vec<String>) {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                files(base, &entry.path(), result);
            } else {
                let relative = entry
                    .path()
                    .strip_prefix(base)
                    .unwrap()
                    .components()
                    .map(|c| c.as_os_str().to_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                if relative != "failure.toml" {
                    result.push(relative);
                }
            }
        }
    }
    let mut actual = Vec::new();
    files(path, path, &mut actual);
    actual.sort();
    let listed: Vec<_> = manifest["file"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap())
        .collect();
    assert_eq!(actual, listed);
    let mut previous = String::new();
    for file in manifest["file"].as_array_of_tables().unwrap() {
        let name = file["path"].as_str().unwrap();
        assert!(previous.as_str() < name);
        previous = name.to_owned();
        let file_path = name.split('/').fold(path.to_owned(), |p, c| p.join(c));
        let bytes = fs::read(file_path).unwrap();
        assert_eq!(file["bytes"].as_str().unwrap(), bytes.len().to_string());
        assert_eq!(
            file["sha256"].as_str().unwrap(),
            format!("{:x}", Sha256::digest(&bytes))
        );
    }
    manifest
}
fn always_fails(f: &Fixture) {
    f.program("main.py", "print('wrong')\n");
}
fn saved_count(f: &Fixture) -> usize {
    fs::read_dir(f.path("problems/A/stress/failures")).map_or(0, |d| d.count())
}

#[test]
fn st_f01_saved_checker_failure_layout_manifest_and_metadata() {
    let f = Fixture::new();
    always_fails(&f);
    f.program("val.py", "import sys\nsys.stderr.write('validator')\n");
    f.program("check.py", "open('report', 'w').write(\"<result outcome='wrong-answer'>wrong</result>\")\nraise SystemExit(1)\n");
    f.problem("", "[check]\nkind = 'checker'\nvalidator = { sources = ['val.py'], language = 'python', profile = 'simple' }\nchecker = { sources = ['check.py'], language = 'python', profile = 'testlib' }", "");
    if let Some(doc) = f.search(&["--seed", "42", "--iterations", "1"], 1) {
        let path = failure_path(&f, &doc, 0);
        let manifest = verify_failure(&path);
        assert_eq!(manifest["seeds"]["generator"].as_str(), Some("42"));
        assert_eq!(manifest["answer"].as_str(), Some("out/brute"));
        assert_eq!(manifest["problem"].as_str(), Some("local:A"));
        assert_eq!(manifest["class"].as_str(), Some("candidate_failure"));
        assert_eq!(manifest["role"].as_str(), Some("checker"));
        assert_eq!(manifest["run"].as_array_of_tables().unwrap().len(), 5);
        assert_eq!(manifest["build"].as_array_of_tables().unwrap().len(), 5);
        assert_eq!(doc["stress"]["iterations"]["saved"], 1);
        assert_eq!(doc["stress"]["iterations"]["promoted"], 1);
        assert_eq!(doc["stress"]["failures"][0]["saved"]["binaries"], "all");
        assert_eq!(fs::read(path.join("input")).unwrap(), b"42\n");
        assert_eq!(fs::read(path.join("out").join("brute")).unwrap(), b"42\n");
        assert_eq!(
            fs::read(path.join("out").join("candidate")).unwrap(),
            b"wrong\n"
        );
        assert!(path.join("judge").join("checker").join("report").is_file());
        for role in ["generator", "validator", "brute", "candidate", "checker"] {
            assert!(path.join("err").join(role).is_file());
            assert!(path.join("bin").join(role).is_dir());
            let run = f.jobs()[0].join("iterations").join(format!("0.{role}"));
            let mut names = fs::read_dir(run)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect::<Vec<_>>();
            names.sort();
            assert_eq!(
                names,
                ["cleanup.log", "record.json", "spec.json"].map(std::ffi::OsString::from)
            );
        }
        assert_eq!(
            fs::read_dir(f.jobs()[0].join("failures")).unwrap().count(),
            0
        );
    }
}

#[cfg(unix)]
#[test]
fn st_f03_concurrent_jobs_allocate_distinct_failure_ids() {
    let f = Fixture::new();
    always_fails(&f);
    let args = [
        "stress",
        "--json",
        "--seed",
        "0",
        "--iterations",
        "2",
        "--keep-going",
    ];
    let first = f.start(&args, &[]);
    let second = f.start(&args, &[]);
    let first = wire::read::read_json(&f.finish(first, &args, 1).stdout).unwrap();
    let second = wire::read::read_json(&f.finish(second, &args, 1).stdout).unwrap();
    let mut ids = std::collections::HashSet::new();
    for doc in [&first, &second] {
        assert_eq!(doc["stress"]["iterations"]["promoted"], 2);
        for failure in doc["stress"]["failures"].as_array().unwrap() {
            assert_eq!(failure["saved"]["kind"], "promoted");
            assert!(ids.insert(failure["id"].as_str().unwrap()));
        }
    }
    assert_ne!(
        first["job"]["sequence"]["n"],
        second["job"]["sequence"]["n"]
    );
    assert_eq!(saved_count(&f), 4);
}

#[test]
fn st_f05_existing_failure_is_unchanged_and_staging_is_named() {
    let f = Fixture::new();
    always_fails(&f);
    let id = "f-0123456789abcdef0123456789abcdef-0-0";
    f.write(
        &format!("problems/A/stress/failures/{id}/sentinel"),
        "existing",
    );
    if let Some(doc) = f.search(&["--seed", "0", "--iterations", "1"], 1) {
        let outcome = &doc["stress"]["failures"][0]["saved"];
        assert_eq!(outcome["kind"], "not_promoted");
        assert_eq!(outcome["reason"], "exists");
        let staged = outcome["path"]
            .as_str()
            .unwrap()
            .split('/')
            .fold(f.jobs()[0].clone(), |p, c| p.join(c));
        verify_failure(&staged);
        assert_eq!(
            fs::read(f.path(&format!("problems/A/stress/failures/{id}/sentinel"))).unwrap(),
            b"existing"
        );
        assert_eq!(doc["stress"]["iterations"]["saved"], 1);
        assert_eq!(doc["stress"]["iterations"]["promoted"], 0);
    }
}

#[test]
fn st_f06_first_twenty_failures_are_saved_and_rest_counted() {
    let f = Fixture::new();
    always_fails(&f);
    if let Some(doc) = f.search(&["--seed", "0", "--iterations", "25", "--keep-going"], 1) {
        assert_eq!(doc["stress"]["iterations"]["saved"], 20);
        assert_eq!(doc["stress"]["iterations"]["promoted"], 20);
        assert_eq!(doc["stress"]["iterations"]["not_saved"], "5");
        assert_eq!(doc["stress"]["failures_dropped"], "5");
        assert_eq!(doc["stress"]["failures"].as_array().unwrap().len(), 20);
        assert_eq!(saved_count(&f), 20);
        for (k, failure) in doc["stress"]["failures"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            assert_eq!(failure["iteration"], k.to_string());
            verify_failure(&failure_path(&f, &doc, k));
        }
        assert_eq!(
            fs::read_dir(f.jobs()[0].join("iterations"))
                .unwrap()
                .count(),
            60
        );
        assert_eq!(
            fs::read_dir(f.jobs()[0].join("failures")).unwrap().count(),
            0
        );
    }
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
fn fault_report(f: &Fixture, fault: &str, count: &str) -> Value {
    let args = [
        "stress",
        "--json",
        "--seed",
        "0",
        "--iterations",
        count,
        "--keep-going",
    ];
    let output = f.finish(
        f.start(&args, &[("CPF_STORAGE_STRESS_FAULT", fault)]),
        &args,
        1,
    );
    wire::read::read_json(&output.stdout).unwrap()
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn st_f09_enospc_during_staging_and_publication() {
    for fault in ["stage", "publish"] {
        let f = Fixture::new();
        always_fails(&f);
        let doc = fault_report(&f, fault, "1");
        let outcome = &doc["stress"]["failures"][0]["saved"];
        assert_eq!(
            outcome["kind"],
            if fault == "stage" {
                "not_saved"
            } else {
                "not_promoted"
            }
        );
        assert_eq!(outcome["reason"], "io");
        assert_eq!(saved_count(&f), 0);
        let staged = fs::read_dir(f.jobs()[0].join("failures")).unwrap().count();
        assert_eq!(staged, usize::from(fault == "publish"));
        if fault == "publish" {
            let path = f.jobs()[0]
                .join("failures")
                .join(doc["stress"]["failures"][0]["id"].as_str().unwrap());
            verify_failure(&path);
        }
    }
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
fn at_promotion(f: &Fixture, action: impl FnOnce(), hold: Option<Duration>) -> Value {
    let barrier = f.path("barrier");
    fs::create_dir(&barrier).unwrap();
    let args = ["stress", "--json", "--seed", "0", "--iterations", "1"];
    let mut child = f.start(
        &args,
        &[
            ("CPF_STORAGE_PAUSE_AT", "stress.promote"),
            ("CPF_STORAGE_BARRIER_DIR", barrier.to_str().unwrap()),
        ],
    );
    wait_marker(&mut child, "stress.promote");
    action();
    fs::write(barrier.join("stress.promote.release"), b"").unwrap();
    if let Some(duration) = hold {
        std::thread::sleep(duration);
    }
    let output = f.finish(child, &args, 1);
    wire::read::read_json(&output.stdout).unwrap()
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn st_f10_workspace_lock_timeout_keeps_staged_failure() {
    let f = Fixture::new();
    always_fails(&f);
    let lock = cpforge::storage::WorkspaceLock::new(&f.0).unwrap();
    let mut guard = None;
    let doc = at_promotion(
        &f,
        || {
            guard = Some(lock.acquire("held fixture").unwrap());
        },
        Some(Duration::from_secs(11)),
    );
    drop(guard);
    assert_eq!(doc["stress"]["failures"][0]["saved"]["reason"], "lock_busy");
    assert_eq!(doc["stress"]["iterations"]["saved"], 1);
    assert_eq!(doc["stress"]["iterations"]["promoted"], 0);
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn st_f11_removed_problem_is_not_recreated() {
    let f = Fixture::new();
    always_fails(&f);
    let doc = at_promotion(
        &f,
        || fs::remove_dir_all(f.path("problems/A")).unwrap(),
        None,
    );
    assert_eq!(
        doc["stress"]["failures"][0]["saved"]["reason"],
        "problem_changed"
    );
    assert!(!f.path("problems/A").exists());
}

#[test]
fn st_f12_blocked_stress_path_is_preserved() {
    for link in [false, true] {
        let f = Fixture::new();
        always_fails(&f);
        #[cfg(unix)]
        if link {
            std::os::unix::fs::symlink("missing", f.path("problems/A/stress")).unwrap();
        }
        if !link {
            f.write("problems/A/stress", "blocked");
        }
        if let Some(doc) = f.search(&["--seed", "0", "--iterations", "1"], 1) {
            assert_eq!(
                doc["stress"]["failures"][0]["saved"]["reason"],
                "path_blocked"
            );
            if link {
                assert_eq!(
                    fs::read_link(f.path("problems/A/stress")).unwrap(),
                    Path::new("missing")
                );
            } else {
                assert_eq!(fs::read(f.path("problems/A/stress")).unwrap(), b"blocked");
            }
        }
    }
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn st_f15_manifest_limit_is_checked_before_writing() {
    let f = Fixture::new();
    always_fails(&f);
    let doc = fault_report(&f, "huge_argv", "1");
    assert_eq!(doc["stress"]["failures"][0]["saved"]["kind"], "not_saved");
    assert_eq!(
        doc["stress"]["failures"][0]["saved"]["reason"],
        "manifest_too_large"
    );
    assert_eq!(doc["stress"]["iterations"]["saved"], 0);
    assert_eq!(doc["stress"]["iterations"]["not_saved"], "1");
    assert_eq!(
        fs::read_dir(f.jobs()[0].join("failures")).unwrap().count(),
        0
    );
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn st_f16_twenty_failed_staging_attempts_then_count_only() {
    let f = Fixture::new();
    always_fails(&f);
    f.program("val.py", "pass\n");
    f.program("check.py", "raise SystemExit(1)\n");
    f.problem("", "[check]\nkind = 'checker'\nvalidator = { sources = ['val.py'], language = 'python', profile = 'simple' }\nchecker = { sources = ['check.py'], language = 'python', profile = 'simple' }", "");
    let trace = f.path("stress-trace");
    let args = [
        "stress",
        "--json",
        "--seed",
        "0",
        "--iterations",
        "25",
        "--keep-going",
    ];
    let output = f.finish(
        f.start(
            &args,
            &[
                ("CPF_STORAGE_STRESS_FAULT", "stage_eio"),
                ("CPF_STORAGE_STRESS_TRACE", trace.to_str().unwrap()),
            ],
        ),
        &args,
        1,
    );
    let doc = wire::read::read_json(&output.stdout).unwrap();
    let trace = fs::read_to_string(trace).unwrap();
    let mut attempts = Vec::new();
    let mut enqueued = std::collections::BTreeSet::new();
    let mut samples = std::collections::BTreeMap::new();
    for row in trace.lines() {
        let fields = row.split_whitespace().collect::<Vec<_>>();
        match fields.as_slice() {
            ["attempt", k] => attempts.push(k.parse::<u64>().unwrap()),
            ["enqueue", run, artefact, queued] => {
                let (iteration, _) = run.split_once('.').unwrap();
                assert!(
                    iteration.parse::<u64>().unwrap() < 20,
                    "counted iteration enqueued: {row}"
                );
                assert!(
                    queued.parse::<usize>().unwrap() <= 15,
                    "more than one iteration queued: {row}"
                );
                assert!(enqueued.insert(((*run).to_owned(), (*artefact).to_owned())));
            }
            ["retired", k, files, bytes] => {
                samples.insert(
                    k.parse::<u64>().unwrap(),
                    (files.parse::<u64>().unwrap(), bytes.parse::<u64>().unwrap()),
                );
            }
            _ => panic!("unknown trace row: {row}"),
        }
    }
    assert_eq!(attempts, (0..20).collect::<Vec<_>>());
    assert_eq!(enqueued.len(), 20 * 5 * 3);
    assert_eq!(samples.len(), 25);
    for k in 20..25 {
        assert_eq!(samples[&19], samples[&k]);
    }
    let stress = &doc["stress"];
    assert_eq!(stress["iterations"]["saved"], 0);
    assert_eq!(stress["iterations"]["not_saved"], "25");
    assert_eq!(stress["failures"].as_array().unwrap().len(), 20);
    assert_eq!(stress["failures_dropped"], "5");
    for (k, failure) in stress["failures"].as_array().unwrap().iter().enumerate() {
        assert_eq!(failure["saved"]["kind"], "not_saved");
        assert_eq!(failure["saved"]["reason"], "io");
        assert_eq!(failure["runs"].as_array().unwrap().len(), 5);
        assert_eq!(failure["iteration"], k.to_string());
        for run in failure["runs"].as_array().unwrap() {
            let relative = format!(
                "iterations/{k}.{}/record.json",
                run["role"].as_str().unwrap()
            );
            assert_eq!(run["record"]["path"], relative);
            let path = relative
                .split('/')
                .fold(f.jobs()[0].clone(), |p, c| p.join(c));
            assert!(path.is_file());
        }
    }
    let job = &f.jobs()[0];
    let dirs = fs::read_dir(job.join("iterations"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(dirs.len(), 100);
    for dir in dirs {
        let name = dir.file_name().unwrap().to_str().unwrap();
        let (iteration, _) = name.split_once('.').unwrap();
        assert!(iteration.parse::<u64>().unwrap() < 20);
        let mut files = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect::<Vec<_>>();
        files.sort();
        assert_eq!(
            files,
            ["cleanup.log", "record.json", "spec.json"].map(std::ffi::OsString::from)
        );
    }
    assert_eq!(fs::read_dir(job.join("failures")).unwrap().count(), 0);
}

#[cfg(unix)]
fn padded_candidate(f: &Fixture, bytes: u64) {
    f.program("main.py", "printf 'wrong\\n'\nexit 0\n");
    fs::OpenOptions::new()
        .write(true)
        .open(f.path("problems/A/main.py"))
        .unwrap()
        .set_len(bytes)
        .unwrap();
    f.problem("run = { argv = ['/bin/sh', '{source}'] }", "", "");
}

#[cfg(unix)]
#[test]
fn st_f07_program_over_role_cap_is_omitted() {
    let f = Fixture::new();
    padded_candidate(&f, (64 << 20) + 1);
    let doc = f.search(&["--seed", "0", "--iterations", "1"], 1).unwrap();
    let manifest = verify_failure(&failure_path(&f, &doc, 0));
    let candidate = &manifest["build"]
        .as_array_of_tables()
        .unwrap()
        .get(0)
        .unwrap();
    assert_eq!(candidate["role"].as_str(), Some("candidate"));
    assert_eq!(candidate["omitted"].as_str(), Some("too_large"));
    assert!(candidate.get("program").is_none());
    assert_eq!(doc["stress"]["failures"][0]["saved"]["binaries"], "partial");
    let listed = wire::read::read_json(&f.run(&["stress", "ls", "--json"], 0).stdout).unwrap();
    assert_eq!(listed["entries"][0]["state"], "valid");
    assert_eq!(listed["entries"][0]["binaries"], "partial");
    f.run(
        &[
            "stress",
            "--replay-binaries",
            doc["stress"]["failures"][0]["id"].as_str().unwrap(),
        ],
        7,
    );
}

#[cfg(unix)]
#[test]
fn st_f08_program_copies_obey_the_job_cap_in_save_order() {
    let f = Fixture::new();
    padded_candidate(&f, 60 << 20);
    let doc = f
        .search_iterations(&["--seed", "0", "--iterations", "5", "--keep-going"], 1)
        .unwrap();
    assert_eq!(doc["stress"]["iterations"]["promoted"], 5);
    for index in 0..5 {
        let path = failure_path(&f, &doc, index);
        let manifest = failure_manifest(&path);
        let candidate = manifest["build"]
            .as_array_of_tables()
            .unwrap()
            .get(0)
            .unwrap();
        if index < 4 {
            assert!(candidate.get("omitted").is_none());
            assert_eq!(
                fs::metadata(path.join("bin").join("candidate").join("main.py"))
                    .unwrap()
                    .len(),
                60 << 20
            );
            assert_eq!(doc["stress"]["failures"][index]["saved"]["binaries"], "all");
        } else {
            assert_eq!(candidate["omitted"].as_str(), Some("job_cap"));
            assert_eq!(
                doc["stress"]["failures"][index]["saved"]["binaries"],
                "partial"
            );
        }
    }
    let copied = doc["stress"]["binaries_bytes"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert!(((240 << 20)..=(256 << 20)).contains(&copied));
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
fn wait_marker(child: &mut std::process::Child, name: &str) {
    use std::io::BufRead;
    let stdout = child.stdout.take().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(stdout);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let _ = send.send((reader.into_inner(), line));
    });
    let (stdout, line) = receive
        .recv_timeout(Duration::from_secs(120))
        .unwrap_or_else(|e| {
            let _ = child.kill();
            let _ = child.wait();
            panic!("barrier {name}: {e}");
        });
    child.stdout = Some(stdout);
    assert_eq!(line.trim(), format!("CPF-PAUSED {name}"));
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn st_f09_lease_protects_staging_until_report_publication() {
    for fault in ["stage", "publish"] {
        let f = Fixture::new();
        always_fails(&f);
        let barrier = f.path("barrier");
        fs::create_dir(&barrier).unwrap();
        let args = ["stress", "--json", "--seed", "0", "--iterations", "1"];
        let mut child = f.start(
            &args,
            &[
                ("CPF_STORAGE_STRESS_FAULT", fault),
                ("CPF_STORAGE_PAUSE_AT", "persist.report"),
                ("CPF_STORAGE_BARRIER_DIR", barrier.to_str().unwrap()),
            ],
        );
        wait_marker(&mut child, "persist.report");
        let job = f.jobs().pop().unwrap();
        assert!(!job.join("report.json").exists());
        let clean = f.run(&["clean", "--apply"], 0);
        assert!(String::from_utf8_lossy(&clean.stdout).contains(": active"));
        assert!(job.exists());
        fs::write(barrier.join("persist.report.release"), b"").unwrap();
        let output = f.finish(child, &args, 1);
        wire::read::read_json(&output.stdout).unwrap();
        assert!(job.join("report.json").is_file());
    }
}

#[cfg(unix)]
#[test]
fn st_f04_sequence_repair_preserves_old_failures_and_uses_a_new_epoch() {
    let f = Fixture::new();
    always_fails(&f);
    f.write(
        ".cpforge/job-seq",
        "schema = 1\nepoch = '0123456789abcdef0123456789abcdef'\nnext = '3'\n",
    );
    let mut old = Vec::new();
    for sequence in [3, 4] {
        let doc = f.search(&["--seed", "0", "--iterations", "1"], 1).unwrap();
        let path = failure_path(&f, &doc, 0);
        assert_eq!(
            path.file_name().unwrap().to_str().unwrap(),
            format!("f-0123456789abcdef0123456789abcdef-{sequence}-0")
        );
        old.push((path.clone(), fs::read(path.join("failure.toml")).unwrap()));
    }
    fs::remove_file(f.path(".cpforge/job-seq")).unwrap();
    f.run(&["fsck", "--apply"], 0);
    let repaired: toml_edit::DocumentMut = fs::read_to_string(f.path(".cpforge/job-seq"))
        .unwrap()
        .parse()
        .unwrap();
    let epoch = repaired["epoch"].as_str().unwrap();
    assert_ne!(epoch, "0123456789abcdef0123456789abcdef");
    assert_eq!(repaired["next"].as_str(), Some("0"));
    let doc = f.search(&["--seed", "0", "--iterations", "1"], 1).unwrap();
    assert_eq!(doc["stress"]["failures"][0]["id"], format!("f-{epoch}-0-0"));
    for (path, bytes) in old {
        assert_eq!(fs::read(path.join("failure.toml")).unwrap(), bytes);
        verify_failure(&path);
    }
    assert_eq!(saved_count(&f), 3);
    let listed = wire::read::read_json(&f.run(&["stress", "ls", "--json"], 0).stdout).unwrap();
    let entries = listed["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert!(entries.iter().all(|entry| entry["state"] == "valid"));
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn promotion_reports_native_refusals_and_post_commit_durability() {
    for fault in ["cross_filesystem", "unsupported", "uncertain"] {
        let f = Fixture::new();
        always_fails(&f);
        let doc = fault_report(&f, fault, "1");
        if fault == "uncertain" {
            assert_eq!(doc["stress"]["failures"][0]["saved"]["kind"], "promoted");
            assert!(
                doc["warnings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|w| w["kind"] == "durability")
            );
            verify_failure(&failure_path(&f, &doc, 0));
        } else {
            assert_eq!(
                doc["stress"]["failures"][0]["saved"]["kind"],
                "not_promoted"
            );
            assert_eq!(doc["stress"]["failures"][0]["saved"]["reason"], fault);
            let staged = doc["stress"]["failures"][0]["saved"]["path"]
                .as_str()
                .unwrap()
                .split('/')
                .fold(f.jobs()[0].clone(), |p, c| p.join(c));
            verify_failure(&staged);
        }
    }
}

#[path = "cli_stress/replay.rs"]
mod replay;

#[test]
fn st_i06_interactive_stress_requires_brute_and_no_answer() {
    let f = Fixture::new();
    f.problem("", "[check]\nkind='interactive'\nanswer='none'\n[check.interactive]\nchecking='interactor'\ninteractor={sources=['int.py'],language='python',profile='testlib'}", "");
    let valid = fs::read_to_string(f.path("problems/A/problem.toml")).unwrap();
    let seq = fs::read(f.path(".cpforge/job-seq")).unwrap();
    for (document, diagnostic) in [
        (
            valid.replace(
                "brute = { sources = ['brute.py'], language = 'python' }",
                "",
            ),
            "stress.brute",
        ),
        (valid.replace("answer='none'", "answer='file'"), "answer"),
    ] {
        f.write("problems/A/problem.toml", &document);
        let out = f.run(&["stress"], 7);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(diagnostic), "{stderr}");
        if diagnostic == "answer" {
            assert!(stderr.contains("none"), "{stderr}");
        }
        f.unchanged(&seq);
    }
}

#[test]
fn oracle_and_judge_failures_preserve_payloads() {
    for judge in [false, true] {
        let f = Fixture::new();
        f.program("gen.py", "import sys\nsys.stdout.buffer.write(b'input payload\\n')\nsys.stderr.write('generator stderr')\n");
        f.program("brute.py", if judge {
            "import sys\nsys.stdout.write('brute payload\\n')\nsys.stderr.write('brute stderr')\n"
        } else {
            "import sys\nsys.stdout.write('brute payload\\n')\nsys.stderr.write('brute stderr')\nraise SystemExit(2)\n"
        });
        if judge {
            f.program("main.py", "import sys\nsys.stdout.write('candidate payload\\n')\nsys.stderr.write('candidate stderr')\n");
            f.program("check.py", "import sys\nsys.stderr.write('checker stderr')\nopen(sys.argv[4], 'w').write('<result outcome=\"fail\">judge payload</result>')\nraise SystemExit(3)\n");
            f.problem("", "[check]\nkind='checker'\nchecker={sources=['check.py'],language='python',profile='testlib'}", "");
        }
        if let Some(doc) = f.search(&["--seed", "37", "--iterations", "1"], 5) {
            Fixture::class(
                &doc,
                if judge {
                    "judge_failure"
                } else {
                    "oracle_failure"
                },
                if judge {
                    "declared_fail"
                } else {
                    "nonzero_exit"
                },
            );
            let path = failure_path(&f, &doc, 0);
            let manifest = verify_failure(&path);
            assert_eq!(
                manifest["class"].as_str(),
                Some(if judge {
                    "judge_failure"
                } else {
                    "oracle_failure"
                })
            );
            assert_eq!(fs::read(path.join("input")).unwrap(), b"input payload\n");
            assert_eq!(
                fs::read(path.join("out").join("brute")).unwrap(),
                b"brute payload\n"
            );
            assert_eq!(
                fs::read(path.join("err").join("generator")).unwrap(),
                b"generator stderr"
            );
            assert_eq!(
                fs::read(path.join("err").join("brute")).unwrap(),
                b"brute stderr"
            );
            assert_eq!(doc["stress"]["runs"], if judge { "4" } else { "2" });
            if judge {
                assert_eq!(manifest["answer"].as_str(), Some("out/brute"));
                assert_eq!(
                    fs::read(path.join("out").join("candidate")).unwrap(),
                    b"candidate payload\n"
                );
                assert_eq!(
                    fs::read(path.join("err").join("candidate")).unwrap(),
                    b"candidate stderr"
                );
                assert_eq!(
                    fs::read(path.join("err").join("checker")).unwrap(),
                    b"checker stderr"
                );
                assert_eq!(
                    fs::read(path.join("judge").join("checker").join("report")).unwrap(),
                    b"<result outcome=\"fail\">judge payload</result>"
                );
            } else {
                assert!(manifest.get("answer").is_none());
                assert!(!path.join("out").join("candidate").exists());
                assert!(!path.join("err").join("checker").exists());
            }
        }
    }
}

#[test]
fn brute_default_cap_kills_overflow_before_candidate() {
    let f = Fixture::new();
    f.program(
        "brute.py",
        "import sys\nsys.stdout.buffer.write(b'x' * (64*1024*1024+1))\n",
    );
    f.program(
        "main.py",
        &format!(
            "open({:?}, 'w').write('ran')\n",
            f.path("candidate-started").to_str().unwrap()
        ),
    );
    if let Some(doc) = f.search(&["--seed", "0", "--iterations", "1"], 5) {
        Fixture::class(&doc, "oracle_failure", "output_budget");
        assert_eq!(doc["stress"]["runs"], "2");
        assert!(!f.path("candidate-started").exists());
        let path = failure_path(&f, &doc, 0);
        let manifest = verify_failure(&path);
        assert!(manifest.get("answer").is_none());
        assert_eq!(
            fs::metadata(path.join("out").join("brute")).unwrap().len(),
            67_108_864
        );
        let spec: Value = serde_json::from_slice(
            &fs::read(
                f.jobs()[0]
                    .join("iterations")
                    .join("0.brute")
                    .join("spec.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(spec["stdout"]["budget"], "67108864");
        assert_eq!(spec["stdout"]["on_exceed"], "kill");
    }
}

#[test]
fn saved_argv_and_build_identities_match_frozen_specs() {
    use sha2::{Digest, Sha256};
    let f = Fixture::new();
    f.program(
        "main.cpp",
        "#include <iostream>\nint main() { std::cout << \"wrong\\n\"; }\n",
    );
    f.program("brute.sh", "#!/bin/sh\ncat\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            f.path("problems/A/brute.sh"),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
    }
    f.write("problems/A/problem.toml", "schema=1\n[problem]\nid='local:A'\n[config]\nlanguage='cpp'\n[stress]\ngenerator={sources=['gen.py'],language='python'}\nbrute={program='brute.sh'}\n");
    let config = fs::read_to_string(f.path("user.toml")).unwrap();
    f.write("user.toml", &format!("{config}\n[languages.cpp.run]\nargv=['{{artifact}}','candidate argument with spaces','--literal=42']\n[languages.python.run]\nargv=['python3','-B','{{source}}','role argument with spaces']\n"));
    if let Some(doc) = f.search(&["--seed", "43", "--iterations", "1"], 1) {
        let manifest = verify_failure(&failure_path(&f, &doc, 0));
        let job = &f.jobs()[0];
        let runs = manifest["run"].as_array_of_tables().unwrap();
        assert_eq!(runs.len(), 3);
        for run in runs {
            let role = run["role"].as_str().unwrap();
            let spec: Value = serde_json::from_slice(
                &fs::read(
                    job.join("iterations")
                        .join(format!("0.{role}"))
                        .join("spec.json"),
                )
                .unwrap(),
            )
            .unwrap();
            let expected: Vec<_> = std::iter::once(&spec["program"])
                .chain(spec["args"].as_array().unwrap())
                .map(|v| wire::decode_native(&serde_json::to_vec(v).unwrap()).unwrap())
                .collect();
            let actual: Vec<_> = run["argv"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| {
                    let native = v.as_inline_table().unwrap();
                    std::ffi::OsString::from(native.get("utf8").unwrap().as_str().unwrap())
                })
                .collect();
            assert_eq!(actual, expected);
            assert_eq!(
                run["spec_sha256"].as_str(),
                Some(spec_digest::published_spec_digest(&spec).as_str())
            );
            if role == "brute" {
                assert_eq!(actual.len(), 1);
            } else {
                assert!(actual.iter().any(|arg| arg
                    == if role == "candidate" {
                        "candidate argument with spaces"
                    } else {
                        "role argument with spaces"
                    }));
            }
        }
        let builds = manifest["build"].as_array_of_tables().unwrap();
        assert_eq!(builds.len(), 3);
        for (index, (role, name)) in [
            ("candidate", "main.cpp"),
            ("generator", "gen.py"),
            ("brute", "brute.sh"),
        ]
        .into_iter()
        .enumerate()
        {
            let build = builds.get(index).unwrap();
            assert_eq!(build["role"].as_str(), Some(role));
            let base = if role == "candidate" {
                job.join("inputs").join("src")
            } else {
                job.join("inputs").join("roles").join(role)
            };
            let bytes = fs::read(base.join(name)).unwrap();
            let mut hash = Sha256::new();
            hash.update(1_u64.to_le_bytes());
            hash.update((name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(&bytes);
            assert_eq!(
                build["content_sha256"].as_str(),
                Some(format!("{:x}", hash.finalize()).as_str())
            );
            if role == "candidate" {
                assert_eq!(build["origin"].as_str(), Some("built"));
                let spec: Value = serde_json::from_slice(
                    &fs::read(job.join("r00000").join("spec.json")).unwrap(),
                )
                .unwrap();
                let digest = spec_digest::published_spec_digest(&spec);
                assert_eq!(build["spec_sha256"].as_str(), Some(digest.as_str()));
                assert_eq!(doc["executions"][0]["spec"]["digest"], digest);
                assert_eq!(doc["build"]["result"]["kind"], "succeeded");
            } else {
                assert_eq!(
                    build["origin"].as_str(),
                    Some(if role == "brute" {
                        "prebuilt"
                    } else {
                        "build_free"
                    })
                );
                assert!(build.get("spec_sha256").is_none());
                let evidence = doc["roles"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|r| r["role"] == role)
                    .unwrap();
                assert_eq!(
                    evidence["capture"]["content_sha256"].as_str(),
                    build["content_sha256"].as_str()
                );
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn cached_solution_generator_and_brute_keep_iteration_indices_independent() {
    let f = Fixture::new();
    f.write("cpforge.toml", "schema=1\n[languages.python]\nartifacts={file='program.py'}\n[languages.python.build]\nargv=['cp','{source}','{artifact}']\n[languages.python.run]\nargv=['python3','-B','{artifact}']\n");
    for hit in [false, true] {
        let report = f
            .search(&["--cache", "--seed", "0", "--iterations", "1"], 0)
            .unwrap();
        assert_eq!(report["build"]["cache"]["hit"], hit);
        for role in report["roles"].as_array().unwrap() {
            assert_eq!(role["build"]["cache"]["hit"], hit);
        }
        if hit {
            assert!(report["executions"].as_array().unwrap().is_empty());
        }
        assert_eq!(report["result"]["verdict"], "passed");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn cached_builds_save_failures_with_cache_keys_and_are_listed() {
    let f = Fixture::new();
    f.write("cpforge.toml", "schema=1\n[languages.python]\nartifacts={file='program.py'}\n[languages.python.build]\nargv=['cp','{source}','{artifact}']\n[languages.python.run]\nargv=['python3','-B','{artifact}']\n");
    f.program("main.py", "print('wrong')\n");
    for hit in [false, true] {
        let report = f
            .search(&["--cache", "--seed", "0", "--iterations", "1"], 1)
            .unwrap();
        assert_eq!(report["build"]["cache"]["hit"], hit);
        assert_eq!(report["stress"]["failures"][0]["saved"]["kind"], "promoted");
        let manifest = verify_failure(&failure_path(&f, &report, 0));
        for build in manifest["build"].as_array_of_tables().unwrap() {
            assert_eq!(build["origin"].as_str(), Some("built"));
            if hit {
                let cache = if build["role"].as_str() == Some("candidate") {
                    &report["build"]["cache"]
                } else {
                    &report["roles"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|role| role["role"].as_str() == build["role"].as_str())
                        .unwrap()["build"]["cache"]
                };
                assert_eq!(build["cache_key"].as_str(), cache["key"].as_str());
                assert!(build.get("spec_sha256").is_none());
            } else {
                assert!(build.get("cache_key").is_none());
                assert_eq!(build["spec_sha256"].as_str().unwrap().len(), 64);
            }
        }
        if hit {
            assert!(report["executions"].as_array().unwrap().is_empty());
        }
        let listed = wire::read::read_json(&f.run(&["stress", "ls", "--json"], 0).stdout).unwrap();
        assert!(
            listed["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["id"] == report["stress"]["failures"][0]["id"]
                    && entry["state"] == "valid")
        );
    }
}

#[path = "cli_stress/interactive.rs"]
mod interactive;

#[path = "cli_stress/shrink.rs"]
mod shrink;

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn stress_build_failures_name_role_source_and_diagnostics_without_success() {
    for (source, expected) in [
        ("main.py", "solution"),
        ("gen.py", "generator"),
        ("brute.py", "brute"),
    ] {
        let f = Fixture::new();
        f.program("gen.py", "print(1)\n");
        f.program("brute.py", "print(1)\n");
        f.problem("", "", "");
        f.write("cpforge.toml", &format!("schema=1\n[languages.python]\nartifacts={{file='main'}}\n[languages.python.build]\nargv=['sh','-c','case \"$1\" in *{source}) echo \"{source}: compiler diagnostic\" >&2; exit 1;; *) cp \"$1\" \"$2\";; esac','sh','{{source}}','{{artifact}}']\n[languages.python.run]\nargv=['python3','{{artifact}}']\n"));
        let output = f.run(&["stress", "--seed", "1", "--iterations", "2"], 3);
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(
            text.contains(&format!("could not build the {expected}")),
            "{text}"
        );
        assert!(
            text.contains(source) && text.contains("compiler diagnostic"),
            "{text}"
        );
        assert!(text.contains("no iterations ran."), "{text}");
        assert!(!text.contains("OK | artifacts:"), "{text}");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn missing_helper_uses_the_shared_program_lookup_message() {
    let f = Fixture::new();
    f.problem("", "", "");
    let problem = fs::read_to_string(f.path("problems/A/problem.toml"))
        .unwrap()
        .replace(
            "sources = ['gen.py'], language = 'python'",
            "sources = ['gen.py'], language = 'generator'",
        );
    f.write("problems/A/problem.toml", &problem);
    f.write(
        "cpforge.toml",
        "schema=1\n[languages.generator]\nsources=['gen.py']\nbuild=false\n[languages.generator.run]\nargv=['cpf-no-such-helper-w8b','{source}']\n",
    );
    let output = f.run(&["stress", "--seed", "1", "--iterations", "1"], 7);
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(
        text.contains("program \"cpf-no-such-helper-w8b\" not found on PATH ("),
        "{text}"
    );
    assert!(
        text.contains("cpforge.toml:6:")
            && text.contains("languages.generator.run.argv[0]")
            && text.contains("cpf doctor"),
        "{text}"
    );
    assert!(!text.contains("ResolveError"), "{text}");
}
