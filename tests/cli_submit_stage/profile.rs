//! A personal include path must not mask an incomplete submission artifact.
use super::tested::Tested;
use super::*;

#[test]
fn table_profile_tests_without_personal_library_and_cli_profile_overrides_it() {
    let t = Tested::new();
    let library = Directory::new();
    fs::write(
        library.path("lib.hpp"),
        "int answer(int x) { return x * 2; }\n",
    )
    .unwrap();
    let original = "#include <iostream>\n#include \"lib.hpp\"\nint main() { int x; std::cin >> x; std::cout << answer(x) << '\\n'; }\n";
    t.f.write("problems/p/main.cpp", original);
    t.problem("cpp", "sources=['main.cpp']\n", false);
    fs::write(library.path("inline.py"), "import os,sys\nfrom pathlib import Path\ntext=Path(sys.argv[2]).read_text()\nif os.environ.get('CPF_DISTILL_MODE') != 'leaky':\n    text=text.replace('#include \"lib.hpp\"', Path(sys.argv[3]).read_text())\nPath(sys.argv[1]).write_text(text)\n").unwrap();
    let include = toml_edit::Value::from(format!("-I{}", library.0.display()));
    let header = toml_edit::Value::from(library.path("lib.hpp").to_str().unwrap());
    let script = toml_edit::Value::from(library.path("inline.py").to_str().unwrap());
    t.config("cpp", "profile='judge'\n");
    let config = fs::read_to_string(t.f.path("cpforge.toml")).unwrap();
    let config = config
        .lines()
        .filter(|line| !line.starts_with("argv=") && !line.starts_with("version="))
        .collect::<Vec<_>>()
        .join("\n");
    t.f.write("cpforge.toml", format!("{config}\nargv=['python3',{script},'{{submit_file}}','{{source}}',{header}]\n[languages.cpp.build]\nargv=['g++','-std=c++17',{include},'{{sources}}','-o','{{artifact}}']\n[languages.cpp.profiles.judge.build]\nargv=['g++','-std=c++17','{{sources}}','-o','{{artifact}}']\n[languages.cpp.profiles.personal.build]\nargv=['g++','-std=c++17',{include},'{{sources}}','-o','{{artifact}}']\n"));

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

    let failed = t.report(&[("CPF_DISTILL_MODE", "leaky")], 3);
    assert_eq!(failed["target"]["profile"], "judge");
    assert_eq!(failed["result"]["verdict"], "build_failed");
    assert!(failed["submission"]["id"].is_null());
    let job =
        t.f.path(".cpforge/runs")
            .join(failed["job"]["id"].as_str().unwrap());
    assert!(
        fs::read_to_string(job.join("r00001/out/stderr"))
            .unwrap()
            .contains("lib.hpp")
    );

    let passed = t.report(&[], 0);
    assert_eq!(passed["target"]["profile"], "judge");
    assert_eq!(passed["submission"]["tested"], true);
    assert_eq!(t.f.manifest(&passed)["profile"].as_str(), Some("judge"));

    let output = t.f.run(
        &["--json", "--profile", "personal"],
        &[("CPF_DISTILL_MODE", "leaky")],
        0,
    );
    let overridden: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(overridden["target"]["profile"], "personal");
    assert_eq!(overridden["submission"]["tested"], true);
    assert_eq!(
        t.f.manifest(&overridden)["profile"].as_str(),
        Some("personal")
    );

    let output = t.f.run(&["--source-copy", "--json"], &[], 0);
    let copied: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(copied["submission"]["mode"], "source_copy");
    assert_eq!(copied["submission"]["tested"], false);
    assert_eq!(
        fs::read_to_string(t.f.path("problems/p/main.cpp")).unwrap(),
        original
    );
}

#[test]
fn submit_profile_also_selects_the_artifact_run_stage() {
    let t = Tested::new();
    t.problem("python", "sources=['main.py']\n", false);
    t.f.write("problems/p/main.py", "print(int(input()) * 2)\n");
    t.config("python", "profile='judge'\n[languages.python.run]\nargv=['cpf-run-must-not-be-resolved']\n[languages.python.profiles.judge.run]\nargv=['python3','{source}']\n[languages.python.profiles.wrongrun.run]\nargv=['python3','-c','print(-1)']\n");
    let passed = t.report(&[], 0);
    assert_eq!(passed["target"]["profile"], "judge");
    assert_eq!(passed["submission"]["tested"], true);
    let output = t.f.run(&["--json", "--profile", "wrongrun"], &[], 1);
    let failed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(failed["target"]["profile"], "wrongrun");
    assert_eq!(failed["result"]["verdict"], "wrong_answer");
    assert!(failed["submission"]["id"].is_null());
}
