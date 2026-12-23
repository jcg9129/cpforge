//! C48: switching reuses selection publication after a usable fetch.
use super::*;

fn saved(f: &Fixture) -> Option<String> {
    let text = fs::read_to_string(f.path(".cpforge/state.toml")).ok()?;
    let document: toml_edit::DocumentMut = text.parse().unwrap();
    document.get("current_problem")?.as_str().map(str::to_owned)
}

#[test]
fn single_fetch_refetch_and_saved_page_switch_with_the_active_link() {
    let f = Fixture::new();
    f.write("cpforge.toml", "schema=1\n[workspace]\nactive='active'\n");
    for _ in 0..2 {
        f.replay(&[exchange(URL, 200, &body("atcoder"))]);
        let doc = f.json(&["fetch", URL, "--switch", "--json"], 0);
        assert_eq!(doc["problems"][0]["identity"], ID);
        assert_eq!(saved(&f).as_deref(), Some(ID));
        #[cfg(unix)]
        assert_eq!(fs::read_link(f.path("active")).unwrap(), PathBuf::from(DIR));
    }
    fs::remove_file(f.path(".cpforge/state.toml")).unwrap();
    f.replay(&[]);
    f.write("saved.html", body("atcoder"));
    f.json(
        &[
            "fetch",
            URL,
            "--from-html",
            "saved.html",
            "--switch",
            "--json",
        ],
        0,
    );
    assert_eq!(saved(&f).as_deref(), Some(ID));
}

#[test]
fn config_default_and_one_call_override_apply_in_both_layers() {
    for user in [false, true] {
        let f = Fixture::new();
        f.write(
            if user { "user.toml" } else { "cpforge.toml" },
            "schema=1\n[fetch]\nswitch=true\n",
        );
        f.replay(&[exchange(URL, 200, &body("atcoder"))]);
        f.json(&["fetch", URL, "--no-switch", "--json"], 0);
        assert_eq!(saved(&f), None);
        f.replay(&[exchange(URL, 200, &body("atcoder"))]);
        f.json(&["fetch", URL, "--json"], 0);
        assert_eq!(saved(&f).as_deref(), Some(ID));
    }
}

#[test]
fn failed_fetch_keeps_selection_but_created_placeholder_is_selected() {
    let f = Fixture::new();
    f.write(
        "problems/old/problem.toml",
        "schema=1\n[problem]\nid='local:old'\n",
    );
    f.write(
        ".cpforge/state.toml",
        "schema=1\ncurrent_problem='local:old'\n",
    );
    // Recognised-only URLs fail without HTTP and are eligible for placeholders.
    let url = "https://acm.hdu.edu.cn/showproblem.php?pid=1000";
    f.json(&["fetch", url, "--switch", "--json"], 12);
    assert_eq!(saved(&f).as_deref(), Some("local:old"));
    f.json(
        &["fetch", url, "--switch", "--create-on-failure", "--json"],
        9,
    );
    assert_eq!(saved(&f).as_deref(), Some("hdu:1000"));
    // A failed refetch of an existing problem also preserves another selection.
    f.write(
        ".cpforge/state.toml",
        "schema=1\ncurrent_problem='local:old'\n",
    );
    f.json(&["fetch", url, "--switch", "--json"], 12);
    assert_eq!(saved(&f).as_deref(), Some("local:old"));
}

#[test]
fn contest_switch_requires_exactly_one_selected_member_before_publication() {
    let f = Fixture::new();
    let url = "https://atcoder.jp/contests/abc400/tasks";
    let listing = "<a class='contest-title'>Contest</a><div class='table-responsive'><table><thead><tr><th>Task</th></tr></thead><tbody><tr><td><a href='/contests/abc400/tasks/abc400_a'>A</a></td></tr><tr><td><a href='/contests/abc400/tasks/abc400_b'>B</a></td></tr></tbody></table></div>";
    f.replay(&[exchange(url, 200, listing)]);
    let doc = f.json(&["fetch", url, "--switch", "--json"], 2);
    assert_eq!(doc["class"], "usage");
    assert_eq!(saved(&f), None);
    assert!(!f.path(DIR).exists());
    f.replay(&[
        exchange(url, 200, listing),
        exchange(URL, 200, &body("atcoder")),
    ]);
    f.json(&["fetch", url, "--only", "A", "--switch", "--json"], 0);
    assert_eq!(saved(&f).as_deref(), Some(ID));
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn switch_on_fetch_runs_the_usual_trusted_hook_with_its_own_signal_listener() {
    let f = Fixture::new();
    // Fetch's minimal fixture skips init, but switch hooks need job admission.
    f.write(
        ".cpforge/job-seq",
        "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
    );
    let root = serde_json::to_string(f.0.0.to_str().unwrap()).unwrap();
    f.write(
        "cpforge/config.toml",
        format!("schema=1\n[hooks]\ntrusted_workspaces=[{root}]\n"),
    );
    f.write("cpforge.toml", "schema=1\n[commands.selected]\nargv=['/bin/sh', '{workspace}/hook.sh', '{problem_id}', '{workspace}']\n[hooks]\non_switch=['selected']\n");
    f.write(
        "hook.sh",
        "printf '%s\\n' \"$1\" > \"$2/selected-by-hook\"\necho hook-out\necho hook-err >&2\n",
    );
    for args in [
        &["fetch", URL, "--switch", "--json"][..],
        &["fetch", URL, "--switch"][..],
        &["switch", ID][..],
    ] {
        if args[0] == "fetch" {
            f.replay(&[exchange(URL, 200, &body("atcoder"))]);
        }
        let mut command = f.command_with_config(args, false);
        command.env_remove("CPF_HOOK_DEPTH");
        let output = f.run_command(command, args, 0);
        if args.contains(&"--json") {
            let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(doc["problems"][0]["identity"], ID);
        } else {
            assert_eq!(output.stdout, format!("{ID}\n").as_bytes());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        for text in ["hook-out", "hook-err", "cpf: switch hooks: succeeded"] {
            assert!(stderr.contains(text), "{args:?}: {stderr}");
        }
        assert_eq!(
            fs::read_to_string(f.path("selected-by-hook"))
                .unwrap_or_else(|error| panic!("{args:?}: {error}; {stderr}")),
            format!("{ID}\n")
        );
        assert_eq!(saved(&f).as_deref(), Some(ID));
        fs::remove_file(f.path("selected-by-hook")).unwrap();
    }
}

#[test]
fn switch_flags_are_mutually_exclusive_and_unavailable_for_history() {
    let f = Fixture::new();
    for args in [
        vec!["fetch", URL, "--switch", "--no-switch"],
        vec!["fetch", "--history", "--switch"],
        vec!["fetch", "--history", "--no-switch"],
    ] {
        f.run(&args, 2);
        assert_eq!(saved(&f), None);
        assert!(!f.path(DIR).exists());
    }
}

#[test]
fn configured_switch_ignores_bulk_fetches_and_explicit_switch_accepts_one_member_contests() {
    let url = "https://atcoder.jp/contests/abc400/tasks";
    let a = "<tr><td><a href='/contests/abc400/tasks/abc400_a'>A</a></td></tr>";
    let b = "<tr><td><a href='/contests/abc400/tasks/abc400_b'>B</a></td></tr>";
    let listing = |rows: &str| {
        format!(
            "<a class='contest-title'>Contest</a><div class='table-responsive'><table><thead><tr><th>Task</th></tr></thead><tbody>{rows}</tbody></table></div>"
        )
    };
    let f = Fixture::new();
    f.write("cpforge.toml", "schema=1\n[fetch]\nswitch=true\n");
    f.replay(&[
        exchange(url, 200, &listing(&format!("{a}{b}"))),
        exchange(URL, 200, &body("atcoder")),
        exchange(
            "https://atcoder.jp/contests/abc400/tasks/abc400_b",
            200,
            &body("atcoder").replace("abc400_a", "abc400_b"),
        ),
    ]);
    f.json(&["fetch", url, "--json"], 0);
    assert_eq!(saved(&f), None);
    let single = Fixture::new();
    single.replay(&[
        exchange(url, 200, &listing(a)),
        exchange(URL, 200, &body("atcoder")),
    ]);
    single.json(&["fetch", url, "--switch", "--json"], 0);
    assert_eq!(saved(&single).as_deref(), Some(ID));
}
