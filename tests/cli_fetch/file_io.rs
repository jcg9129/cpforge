//! Site I/O declarations survive creation, cache replay and user-owned config edits.
use super::*;

fn fixture(site: &str, name: &str) -> (String, String, String) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/sites")
        .join(site)
        .join(name);
    let case: toml_edit::DocumentMut = fs::read_to_string(root.join("case.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let url = case["input"].as_str().unwrap().to_owned();
    let key = if site == "codeforces" {
        "codeforces-1950-a"
    } else {
        "usaco-1444"
    };
    (
        url,
        key.into(),
        fs::read_to_string(root.join("body-0.html")).unwrap(),
    )
}
fn has_warning(report: &Value, kind: &str) -> bool {
    report["problems"][0]["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w["kind"] == kind)
}
fn config_text(bytes: &str) -> &str {
    bytes
        .split_once("[config]")
        .map_or("", |(_, config)| config)
}

#[test]
fn file_io_creation_and_refetch_preserve_user_config() {
    for site in ["codeforces", "usaco"] {
        for name in ["file-input", "file-output", "file-both"] {
            let f = Fixture::new();
            let (url, key, body) = fixture(site, name);
            f.replay(&[exchange(&url, 200, &body)]);
            let first = f.json(&["fetch", &url, "--json"], 0);
            assert_eq!(first["schema"], 4);
            assert!(has_warning(&first, "file_io_recorded"));
            assert!(!has_warning(&first, "file_io_changed"));
            let path = f.path(&format!("problems/{key}/problem.toml"));
            let original = fs::read_to_string(&path).unwrap();
            let record: toml_edit::DocumentMut = original.parse().unwrap();
            for side in ["input", "output"] {
                assert_eq!(
                    record["config"]["io"]
                        .get(side)
                        .and_then(toml_edit::Item::as_str),
                    first["problems"][0]["io"][side].as_str()
                );
            }
            f.replay(&[]);
            let cached = f.json(&["fetch", &key, "--offline", "--json"], 0);
            assert_eq!(cached["problems"][0]["io"], first["problems"][0]["io"]);
            assert!(!has_warning(&cached, "file_io_recorded"));
            assert!(!has_warning(&cached, "file_io_changed"));
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
            for config in [
                "# user removed io\nlanguage = 'cpp'\n",
                "# user's spelling\nio = { input = 'mine.in' }\n",
            ] {
                let mut document: toml_edit::DocumentMut = original.parse().unwrap();
                document.as_table_mut().remove("config");
                let edited = format!("{document}\n[config]\n{config}");
                fs::write(&path, &edited).unwrap();
                let refetched = f.json(&["fetch", &key, "--offline", "--json"], 0);
                assert!(has_warning(&refetched, "file_io_changed"));
                assert!(!has_warning(&refetched, "file_io_recorded"));
                let detail = refetched["problems"][0]["warnings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|w| w["kind"] == "file_io_changed")
                    .unwrap()["detail"]
                    .as_str()
                    .unwrap();
                assert!(detail.contains("site reads ") && detail.contains("problem.toml reads "));
                assert!(detail.contains("set [config] io in problem.toml"));
                assert_eq!(fs::read_to_string(&path).unwrap(), edited);
            }
            fs::write(&path, &original).unwrap();
            let changed = body
                .replace("input.txt", "new.in")
                .replace("paint.in", "new.in")
                .replace("output.txt", "new.out")
                .replace("paint.out", "new.out");
            f.write("changed.html", changed);
            let changed = f.json(&["fetch", &key, "--from-html", "changed.html", "--json"], 0);
            assert!(has_warning(&changed, "file_io_changed"));
            assert_eq!(
                config_text(&fs::read_to_string(&path).unwrap()),
                config_text(&original)
            );
            // File -> standard is a change too.
            let (_, _, ordinary) = fixture(site, "ordinary");
            f.write("changed.html", ordinary);
            let changed = f.json(&["fetch", &key, "--from-html", "changed.html", "--json"], 0);
            assert!(has_warning(&changed, "file_io_changed"));
            assert_eq!(
                config_text(&fs::read_to_string(&path).unwrap()),
                config_text(&original)
            );
        }
    }
}

#[test]
fn invalid_site_io_never_publishes_a_problem() {
    for site in ["codeforces", "usaco"] {
        for name in ["file-parent", "file-path", "file-same", "file-caseless"] {
            let f = Fixture::new();
            let (url, key, body) = fixture(site, name);
            f.replay(&[exchange(&url, 200, &body)]);
            let report = f.json(&["fetch", &url, "--json"], 12);
            assert_eq!(report["problems"][0]["failure"]["reason"], "file_io");
            assert!(report["problems"][0].get("io").is_none());
            assert!(!f.path(&format!("problems/{key}")).exists());
        }
    }
}

#[test]
fn filling_a_placeholder_warns_without_recording_io() {
    let f = Fixture::new();
    let (url, key, body) = fixture("usaco", "file-both");
    f.replay(&[exchange(&url, 403, "")]);
    let failed = f.json(&["fetch", &url, "--create-on-failure", "--json"], 9);
    assert_eq!(failed["problems"][0]["placeholder"], "created");
    assert!(failed["problems"][0].get("io").is_none());
    let path = f.path(&format!("problems/{key}/problem.toml"));
    let original = fs::read_to_string(&path).unwrap();
    assert!(!original.contains("io ="));
    f.write("saved.html", body);
    let mut command = f.command(&["fetch", ".", "--from-html", "../../saved.html", "--json"]);
    command.current_dir(path.parent().unwrap());
    let output = f.run_command(command, &["fetch", "."], 0);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(has_warning(&report, "file_io_changed"));
    assert!(!has_warning(&report, "file_io_recorded"));
    assert_eq!(
        config_text(&fs::read_to_string(path).unwrap()),
        config_text(&original)
    );
}

#[test]
fn contest_records_io_for_each_new_member() {
    let f = Fixture::new();
    let contest = "https://codeforces.com/contest/1950";
    let (url, _, body) = fixture("codeforces", "file-both");
    f.replay(&[
        exchange(contest, 200, &codeforces_fixture("contest")),
        exchange(&url, 200, &body),
    ]);
    let first = f.json(&["fetch", contest, "--only", "A", "--json"], 0);
    assert!(has_warning(&first, "file_io_recorded"));
    let before = fs::read(f.path("problems/codeforces-1950-a/problem.toml")).unwrap();
    f.replay(&[]);
    let cached = f.json(
        &[
            "fetch",
            "contest:codeforces-1950",
            "--only",
            "A",
            "--offline",
            "--json",
        ],
        0,
    );
    assert!(!has_warning(&cached, "file_io_changed"));
    assert_eq!(
        fs::read(f.path("problems/codeforces-1950-a/problem.toml")).unwrap(),
        before
    );
}

#[cfg(unix)]
#[test]
fn test_uses_the_recorded_input_and_output_files() {
    if Command::new("python3").arg("--version").output().is_err() {
        return;
    }
    let f = Fixture::new();
    f.write("user.toml", "schema=1\ndefault_language='python'\n");
    let (url, key, body) = fixture("usaco", "file-both");
    f.replay(&[exchange(&url, 200, &body)]);
    let fetched = f.run(&["fetch", &url], 0);
    assert!(
        String::from_utf8_lossy(&fetched.stderr)
            .contains("file I/O: reads paint.in, writes paint.out (recorded in problem.toml)")
    );
    f.write(&format!("problems/{key}/main.py"), "from pathlib import Path\nnums = map(int, Path('paint.in').read_text().split())\nPath('paint.out').write_text(str(sum(nums)) + '\\n')\n");
    // Job commands need the workspace job sequence; fetch alone never creates it.
    f.write(
        ".cpforge/job-seq",
        "schema = 1\nepoch = '0123456789abcdef0123456789abcdef'\nnext = '0'\n",
    );
    let report = f.json(&["--problem", &key, "test", "--json"], 0);
    let io = report["target"]["io"].to_string();
    assert!(io.contains("paint.in") && io.contains("paint.out"), "{io}");
    assert!(!report["tests"].as_array().unwrap().is_empty());
    for test in report["tests"].as_array().unwrap() {
        assert_eq!(test["verdict"]["kind"], "passed");
    }
}
