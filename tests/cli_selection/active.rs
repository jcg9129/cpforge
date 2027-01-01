use super::*;

fn configure(workspace: &Workspace, active: &str) {
    let quoted = serde_json::to_string(active).unwrap();
    fs::write(
        workspace.path("cpforge.toml"),
        format!("schema = 1\ndefault_language = 'python'\n[workspace]\nactive = {quoted}\n"),
    )
    .unwrap();
}

fn success(output: &Output) {
    assert_eq!(output.status.code(), Some(0), "{output:?}");
}

#[cfg(unix)]
#[test]
fn switch_creates_relative_link_and_parents_and_same_selection_repairs_only_link() {
    use std::os::unix::fs::{MetadataExt, symlink};
    let w = Workspace::new();
    w.problem("A");
    w.problem("B");
    configure(&w, "editor/active");
    selected(&w.run("", &["switch", "A"]), "A");
    assert_eq!(
        fs::read_link(w.path("editor/active")).unwrap(),
        Path::new("..").join("problems").join("A")
    );
    let state = fs::metadata(w.path(".cpforge/state.toml")).unwrap();
    fs::remove_file(w.path("editor/active")).unwrap();
    symlink(w.path("user"), w.path("editor/active")).unwrap();
    selected(&w.run("", &["switch", "A"]), "A");
    assert_eq!(
        state.ino(),
        fs::metadata(w.path(".cpforge/state.toml")).unwrap().ino()
    );
    assert_eq!(
        fs::canonicalize(w.path("editor/active")).unwrap(),
        w.path("problems/A")
    );
    fs::remove_file(w.path("editor/active")).unwrap();
    selected(&w.run("", &["switch", "A"]), "A");
    selected(&w.run("", &["switch", "B"]), "B");
    assert_eq!(
        fs::read_link(w.path("editor/active")).unwrap(),
        Path::new("..").join("problems").join("B")
    );
    assert_eq!(fs::read_dir(w.path("editor")).unwrap().count(), 1);
    let shown = w.run("", &["config", "show"]);
    success(&shown);
    assert!(
        String::from_utf8_lossy(&shown.stdout).contains("editor/active"),
        "{shown:?}"
    );
}

#[cfg(unix)]
#[test]
fn replacing_active_link_has_no_missing_window() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::{Duration, Instant};
    let w = Workspace::new();
    w.problem("A");
    w.problem("B");
    configure(&w, "active");
    selected(&w.run("", &["switch", "A"]), "A");
    let stop = Arc::new(AtomicBool::new(false));
    let reader_stop = Arc::clone(&stop);
    let path = w.path("active");
    let reader = std::thread::spawn(move || {
        let started = Instant::now();
        while !reader_stop.load(Ordering::Acquire) && started.elapsed() < Duration::from_secs(10) {
            match fs::read_link(&path) {
                Ok(target)
                    if target == Path::new("problems").join("A")
                        || target == Path::new("problems").join("B") => {}
                // macOS (APFS) can expose the entry mid-swap to readlink as
                // "not a link" (EINVAL); a wrong target or a missing link
                // still fails everywhere.
                Err(error)
                    if cfg!(target_os = "macos") && error.raw_os_error() == Some(libc::EINVAL) => {}
                other => return Err(format!("unexpected active link: {other:?}")),
            }
            std::thread::yield_now();
        }
        Ok(())
    });
    let outputs: Vec<_> = ["B", "A", "B", "A"]
        .iter()
        .map(|name| w.run("", &["switch", name]))
        .collect();
    stop.store(true, Ordering::Release);
    reader.join().unwrap().unwrap();
    for output in outputs {
        success(&output);
    }
}

#[cfg(unix)]
#[test]
fn real_file_or_directory_is_kept_and_selection_commits_with_warning() {
    for directory in [false, true] {
        let w = Workspace::new();
        w.problem("A");
        configure(&w, "active");
        if directory {
            fs::create_dir(w.path("active")).unwrap();
            fs::write(w.path("active/keep"), "precious").unwrap();
        } else {
            fs::write(w.path("active"), "precious").unwrap();
        }
        for _ in 0..2 {
            let output = w.run("", &["switch", "A"]);
            success(&output);
            let warning = String::from_utf8_lossy(&output.stderr);
            assert!(
                warning.contains("warning:")
                    && warning.contains("active")
                    && warning.contains("not a link cpf manages"),
                "{output:?}"
            );
            selected(&w.run("", &["current"]), "A");
        }
        assert_eq!(
            fs::read_to_string(w.path(if directory { "active/keep" } else { "active" })).unwrap(),
            "precious"
        );
        let fixed = w.run("", &["fsck", "--apply"]);
        success(&fixed);
        assert!(
            String::from_utf8_lossy(&fixed.stdout).contains("not a link cpf manages"),
            "{fixed:?}"
        );
        assert_eq!(
            fs::read_to_string(w.path(if directory { "active/keep" } else { "active" })).unwrap(),
            "precious"
        );
        let doctor = w.run("", &["doctor"]);
        assert!(
            String::from_utf8_lossy(&doctor.stdout).contains("active link: active: not a link"),
            "{doctor:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn permission_failure_warns_after_selection_commits() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid only reads the effective uid. Root bypasses directory modes.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let w = Workspace::new();
    w.problem("A");
    configure(&w, "editor/active");
    fs::create_dir(w.path("editor")).unwrap();
    let original = fs::metadata(w.path("editor")).unwrap().permissions();
    fs::set_permissions(w.path("editor"), fs::Permissions::from_mode(0o555)).unwrap();
    let output = w.run("", &["switch", "A"]);
    fs::set_permissions(w.path("editor"), original).unwrap();
    success(&output);
    let warning = String::from_utf8_lossy(&output.stderr);
    assert!(
        warning.contains("warning:") && warning.contains("editor/active"),
        "{output:?}"
    );
    selected(&w.run("", &["current"]), "A");
    assert!(!w.path("editor/active").exists());
}

#[cfg(unix)]
#[test]
fn physical_cwd_through_active_overrides_saved_selection_and_current_path_is_real() {
    let w = Workspace::new();
    w.problem("A");
    w.problem("B");
    configure(&w, "active");
    selected(&w.run("", &["switch", "A"]), "A");
    w.saved("B");
    selected(&w.run("active", &["current"]), "A");
    let output = w.run("active", &["current", "--path"]);
    success(&output);
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim_end(),
        fs::canonicalize(w.path("problems/A"))
            .unwrap()
            .to_str()
            .unwrap()
    );
    let resolved = selection::resolve(&w.0, &w.path("active"), None).unwrap();
    assert_eq!(resolved.source, Source::Cwd);
    assert_eq!(resolved.dir, w.path("problems/A"));
}

#[cfg(unix)]
#[test]
fn fsck_reports_and_repairs_missing_dangling_outside_and_wrong_selection() {
    use std::os::unix::fs::symlink;
    for (target, state) in [
        (None, "missing"),
        (Some("problems/gone"), "dangling"),
        (Some("user"), "outside problems/"),
        (Some("problems/B"), "ok -> problems/B"),
    ] {
        let w = Workspace::new();
        w.problem("A");
        w.problem("B");
        configure(&w, "active");
        w.saved("A");
        if let Some(target) = target {
            symlink(target, w.path("active")).unwrap();
        }
        let doctor = w.run("", &["doctor"]);
        assert!(
            String::from_utf8_lossy(&doctor.stdout).contains(state),
            "{doctor:?}"
        );
        let plan = w.run("", &["fsck"]);
        success(&plan);
        let text = String::from_utf8_lossy(&plan.stdout);
        assert!(
            text.contains(state) && text.contains("differs from saved selection"),
            "{plan:?}"
        );
        if let Some(target) = target {
            assert_eq!(fs::read_link(w.path("active")).unwrap(), Path::new(target));
        } else {
            assert!(fs::symlink_metadata(w.path("active")).is_err());
        }
        let fixed = w.run("", &["fsck", "--apply"]);
        success(&fixed);
        assert!(
            String::from_utf8_lossy(&fixed.stdout).contains("active link: repaired"),
            "{fixed:?}"
        );
        assert_eq!(
            fs::read_link(w.path("active")).unwrap(),
            Path::new("problems").join("A")
        );
        let doctor = w.run("", &["doctor"]);
        assert!(
            String::from_utf8_lossy(&doctor.stdout)
                .contains("active link: active: ok -> problems/A"),
            "{doctor:?}"
        );
        let clean = w.run("", &["fsck", "--apply"]);
        success(&clean);
        assert!(
            !String::from_utf8_lossy(&clean.stdout).contains("differs from saved selection"),
            "{clean:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn fsck_removes_only_links_without_a_valid_saved_selection() {
    use std::os::unix::fs::symlink;
    for saved in [
        "schema = 1\n",
        "schema = 1\ncurrent_problem = 'local:missing'\n",
        "schema = 2\n",
    ] {
        let w = Workspace::new();
        w.problem("A");
        configure(&w, "active");
        w.state(saved);
        symlink("problems/A", w.path("active")).unwrap();
        success(&w.run("", &["fsck", "--apply"]));
        assert!(fs::symlink_metadata(w.path("active")).is_err());
        fs::write(w.path("active"), "keep").unwrap();
        success(&w.run("", &["fsck", "--apply"]));
        assert_eq!(fs::read_to_string(w.path("active")).unwrap(), "keep");
    }
}

#[test]
fn doctor_and_gitignore_show_configuration_without_writing_a_link() {
    let w = Workspace::new();
    let off = w.run("", &["doctor"]);
    assert!(
        String::from_utf8_lossy(&off.stdout).contains("active link: off"),
        "{off:?}"
    );
    configure(&w, "editor/active");
    let missing = w.run("", &["doctor"]);
    assert!(
        String::from_utf8_lossy(&missing.stdout).contains("active link: editor/active: missing"),
        "{missing:?}"
    );
    let planned = w.run("", &["gitignore"]);
    success(&planned);
    assert!(
        String::from_utf8_lossy(&planned.stdout)
            .lines()
            .any(|line| line == "/editor/active"),
        "{planned:?}"
    );
    fs::write(w.path(".gitignore"), "keep\n").unwrap();
    success(&w.run("", &["gitignore", "--write"]));
    let first = fs::read(w.path(".gitignore")).unwrap();
    success(&w.run("", &["gitignore", "--write"]));
    assert_eq!(fs::read(w.path(".gitignore")).unwrap(), first);
    assert!(first.starts_with(b"keep\n# >>> cpforge\n"));
    assert!(String::from_utf8_lossy(&first).contains("\n/editor/active\n"));
    assert!(fs::symlink_metadata(w.path("editor/active")).is_err());
}

#[cfg(unix)]
#[test]
fn workspace_scans_ignore_the_active_link() {
    // contests/ and problems/ are refused by configuration validation.
    for active in ["active", "editor/active"] {
        let w = Workspace::new();
        w.problem("A");
        fs::write(w.path("problems/A/main.py"), "print('ok')\n").unwrap();
        w.metadata(
            "A",
            "schema=1\n[problem]\nid='local:A'\n[config]\nlanguage='python'\n",
        );
        configure(&w, active);
        selected(&w.run("", &["switch", "A"]), "A");
        for args in [
            vec!["ls"],
            vec!["ls", "--contests"],
            vec!["status", "--all"],
            vec!["fsck"],
        ] {
            let output = w.run("", &args);
            success(&output);
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(!stdout.contains("contests/active:"), "{output:?}");
            assert!(
                !stdout.contains("unexpected entry (expected directory, no links)"),
                "{output:?}"
            );
            assert!(output.stderr.is_empty(), "{output:?}");
        }
    }
}

#[cfg(windows)]
#[test]
fn windows_switch_notes_unsupported_link_and_succeeds() {
    let w = Workspace::new();
    w.problem("A");
    configure(&w, "editor/active");
    for _ in 0..2 {
        let output = w.run("", &["switch", "A"]);
        success(&output);
        let note = String::from_utf8_lossy(&output.stderr);
        assert_eq!(note.lines().count(), 1, "{output:?}");
        assert!(
            note.contains("active link is not supported on Windows yet"),
            "{output:?}"
        );
        assert!(fs::symlink_metadata(w.path("editor/active")).is_err());
        selected(&w.run("", &["current"]), "A");
    }
}

#[cfg(unix)]
#[test]
fn blocked_or_linked_parent_warns_without_following_it() {
    use std::os::unix::fs::symlink;
    for linked in [false, true] {
        let w = Workspace::new();
        w.problem("A");
        configure(&w, "editor/active");
        if linked {
            symlink("user", w.path("editor")).unwrap();
        } else {
            fs::write(w.path("editor"), "keep").unwrap();
        }
        let output = w.run("", &["switch", "A"]);
        success(&output);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("warning:"),
            "{output:?}"
        );
        selected(&w.run("", &["current"]), "A");
        assert!(fs::symlink_metadata(w.path("user/active")).is_err());
        if !linked {
            assert_eq!(fs::read_to_string(w.path("editor")).unwrap(), "keep");
        }
    }
}

#[test]
fn gitignore_escapes_literal_pattern_characters_and_updates_only_managed_block() {
    let w = Workspace::new();
    configure(&w, "editor/[active]* ?#!");
    let before = b"top\n# >>> cpforge\nold\n# <<< cpforge\nbottom\n";
    fs::write(w.path(".gitignore"), before).unwrap();
    success(&w.run("", &["gitignore", "--write"]));
    let text = fs::read_to_string(w.path(".gitignore")).unwrap();
    assert!(text.starts_with("top\n# >>> cpforge\n"));
    assert!(text.ends_with("# <<< cpforge\nbottom\n"));
    assert!(
        text.contains("\n/editor/\\[active\\]\\*\\ \\?\\#\\!\n"),
        "{text}"
    );
    configure(&w, "next");
    success(&w.run("", &["gitignore", "--write"]));
    let text = fs::read_to_string(w.path(".gitignore")).unwrap();
    assert!(text.contains("\n/next\n"));
    assert!(!text.contains("editor/"));
}

#[cfg(unix)]
#[test]
fn line_breaks_in_active_path_cannot_inject_gitignore_rules_or_doctor_lines() {
    let w = Workspace::new();
    configure(&w, "line\nbreak\rname");
    success(&w.run("", &["gitignore", "--write"]));
    let first = fs::read(w.path(".gitignore")).unwrap();
    let expected = b"/line[!\x01-\x09\x0b-\xff]break[!\x01-\x0c\x0e-\xff]name\n";
    assert!(
        first
            .windows(expected.len())
            .any(|window| window == expected)
    );
    success(&w.run("", &["gitignore", "--write"]));
    assert_eq!(fs::read(w.path(".gitignore")).unwrap(), first);
    let doctor = w.run("", &["doctor"]);
    let stdout = String::from_utf8_lossy(&doctor.stdout);
    let line = stdout
        .lines()
        .find(|line| line.starts_with("active link:"))
        .unwrap();
    assert_eq!(line, "active link: line\\nbreak\\rname: missing");
    assert!(!stdout.lines().any(|line| line.starts_with("break")));
}
