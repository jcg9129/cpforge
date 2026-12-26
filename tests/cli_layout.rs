//! Workspace layout plans, publication, refusal aggregation and roll-forward recovery.
mod layout_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[derive(Debug)]
struct Fixture(PathBuf);

impl Fixture {
    fn new(layout: &str) -> Self {
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("layout-fixtures")
            .join(format!("{:032x}", u128::from_le_bytes(random)));
        fs::create_dir_all(&root).unwrap();
        let fixture = Self(cpforge::storage::paths::plain(
            &fs::canonicalize(root).unwrap(),
        ));
        fixture.write("user/cpforge/config.toml", "schema=1\n");
        fixture.ok(&["init"]);
        if layout == "flat" {
            layout_support::flat(&fixture.0);
        }
        fixture
    }

    fn raw(&self, relative: &str) -> PathBuf {
        relative
            .split('/')
            .fold(self.0.clone(), |p, part| p.join(part))
    }

    fn path(&self, relative: &str) -> PathBuf {
        layout_support::path(&self.0, relative)
    }

    fn write(&self, relative: &str, bytes: impl AsRef<[u8]>) {
        let path = self.raw(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&self.0)
            .args(args)
            .env("HOME", self.raw("user"))
            .env("USERPROFILE", self.raw("user"))
            .env("XDG_CONFIG_HOME", self.raw("user"))
            .env("APPDATA", self.raw("user"))
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_CRASH_FILE")
            .env_remove("CPF_STORAGE_PAUSE_AT");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
        assert!(out.stderr.is_empty(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn problem(&self, key: &str, id: &str) {
        let path = self.path(&format!("problems/{key}"));
        fs::create_dir_all(path.join("tests")).unwrap();
        fs::write(
            path.join("problem.toml"),
            format!("schema=1\n[problem]\nid='{id}'\n"),
        )
        .unwrap();
        fs::write(path.join("keep.txt"), b"user bytes\n").unwrap();
        fs::write(path.join("tests").join("one.in"), b"1\n").unwrap();
        fs::write(path.join("tests").join("one.ans"), b"1\n").unwrap();
        fs::write(path.join("tests.toml"), "schema=1\n[[test]]\nid='one'\ninput='tests/one.in'\nanswer='tests/one.ans'\norigin='custom'\nenabled=true\n").unwrap();
    }

    fn populated(&self) {
        self.problem("z", "local:z");
        self.problem("atcoder-abc086_a", "atcoder:abc086_a");
        self.problem("cses-1083", "cses:1083");
        for (key, record) in [
            ("round", "schema=1\n[[problem]]\nid='local:z'\nlabel='A'\n"),
            (
                "atcoder-abc086",
                "schema=1\n[contest]\nid='atcoder:abc086'\n[[problem]]\nid='atcoder:abc086_a'\nlabel='A'\n",
            ),
        ] {
            let path = self.path(&format!("contests/{key}"));
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("contest.toml"), record).unwrap();
        }
    }

    fn no_journals(&self) {
        let parent = self.raw(".cpforge/layout");
        assert!(!parent.exists() || fs::read_dir(parent).unwrap().next().is_none());
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn refused(out: &Output, contains: &[&str]) {
    assert_eq!(out.status.code(), Some(8), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    for text in contains {
        assert!(stderr.contains(text), "missing {text}: {out:?}");
    }
}

fn moves(site: bool) -> String {
    let paths = [
        ("problems/atcoder-abc086_a", "problems/atcoder/abc086_a"),
        ("problems/cses-1083", "problems/cses/1083"),
        ("problems/z", "problems/local/z"),
        ("contests/atcoder-abc086", "contests/atcoder/abc086"),
        ("contests/round", "contests/local/round"),
    ];
    paths
        .iter()
        .fold(String::new(), |mut output, (flat, grouped)| {
            use std::fmt::Write;
            let (from, to) = if site {
                (flat, grouped)
            } else {
                (grouped, flat)
            };
            writeln!(output, "{from} -> {to}").unwrap();
            output
        })
}

#[test]
fn dry_run_and_apply_both_directions_preserve_keys_bytes_and_selection() {
    for (from, to) in [("flat", "site"), ("site", "flat")] {
        let f = Fixture::new(from);
        f.populated();
        #[cfg(unix)]
        f.write(
            "cpforge.toml",
            "schema=1\n[workspace]\nactive='editor/nested/current'\n",
        );
        f.ok(&["switch", "atcoder:abc086_a"]);
        let marker = fs::read(f.raw("cpforge.toml")).unwrap();
        let state = fs::read(f.raw(".cpforge/state.toml")).unwrap();
        let metadata = fs::read(f.path("problems/atcoder-abc086_a/problem.toml")).unwrap();
        let contest = fs::read(f.path("contests/atcoder-abc086/contest.toml")).unwrap();
        let record = fs::read(f.raw(".cpforge/layout.toml")).unwrap();
        let expected = moves(to == "site");
        assert_eq!(f.ok(&["layout", to]), expected);
        assert_eq!(fs::read(f.raw(".cpforge/layout.toml")).unwrap(), record);
        f.no_journals();
        assert_eq!(
            f.ok(&["layout", to, "--apply"]),
            format!("{expected}layout: {to}\n")
        );
        assert_eq!(f.ok(&["layout"]), format!("layout: {to}\n"));
        assert_eq!(fs::read(f.raw("cpforge.toml")).unwrap(), marker);
        assert_eq!(fs::read(f.raw(".cpforge/state.toml")).unwrap(), state);
        assert_eq!(
            fs::read(f.path("problems/atcoder-abc086_a/problem.toml")).unwrap(),
            metadata
        );
        assert_eq!(
            fs::read(f.path("contests/atcoder-abc086/contest.toml")).unwrap(),
            contest
        );
        for key in ["z", "atcoder-abc086_a", "cses-1083"] {
            assert_eq!(
                fs::read(f.path(&format!("problems/{key}/keep.txt"))).unwrap(),
                b"user bytes\n"
            );
            assert_eq!(
                fs::read(f.path(&format!("problems/{key}/tests/one.ans"))).unwrap(),
                b"1\n"
            );
        }
        assert_eq!(f.ok(&["current"]), "atcoder:abc086_a\n");
        assert_eq!(
            f.ok(&["layout", to]),
            format!("layout: {to} (nothing to do)\n")
        );
        assert_eq!(
            f.ok(&["layout", to, "--apply"]),
            format!("layout: {to} (nothing to do)\n")
        );
        #[cfg(unix)]
        {
            let relative = if to == "site" {
                "../../problems/atcoder/abc086_a"
            } else {
                "../../problems/atcoder-abc086_a"
            };
            assert_eq!(
                fs::read_link(f.raw("editor/nested/current")).unwrap(),
                PathBuf::from(relative)
            );
            assert_eq!(
                cpforge::storage::paths::plain(
                    &fs::canonicalize(f.raw("editor/nested/current")).unwrap()
                ),
                f.path("problems/atcoder-abc086_a")
            );
        }
        if to == "flat" {
            for tree in ["problems", "contests"] {
                for group in [
                    "local",
                    "atcoder",
                    "cses",
                    "codeforces",
                    "kattis",
                    "yukicoder",
                    "dmoj",
                    "timus",
                    "poj",
                    "hackerearth",
                    "hackerrank",
                    "algotester",
                    "infoarena",
                    "dotcpp",
                    "koistudy",
                    "ecnu",
                    "aceptaelreto",
                    "jutge",
                    "laptrinhonline",
                    "mcpt",
                    "husc",
                    "librarychecker",
                    "projecteuler",
                    "qoj",
                    "ucup",
                    "uoj",
                    "usaco",
                    "aoj",
                    "loj",
                    "luogu",
                    "quera",
                    "szkopul",
                    "boj",
                    "spoj",
                    "tioj",
                    "ntucpc",
                    "nthu",
                    "toph",
                    "matcom",
                    "nzoi",
                    "codechef",
                    "zerojudge",
                    "informatics",
                    "eolymp",
                ] {
                    assert!(!f.raw(&format!("{tree}/{group}")).exists());
                }
            }
        }
        f.no_journals();
    }
}

#[test]
fn equal_native_components_in_different_groups_do_not_collide() {
    let f = Fixture::new("flat");
    f.problem("abc086_a", "local:abc086_a");
    f.problem("atcoder-abc086_a", "atcoder:abc086_a");
    f.ok(&["layout", "site", "--apply"]);
    assert!(f.raw("problems/local/abc086_a/problem.toml").is_file());
    assert!(f.raw("problems/atcoder/abc086_a/problem.toml").is_file());
    f.ok(&["layout", "flat", "--apply"]);
    assert!(f.raw("problems/abc086_a/problem.toml").is_file());
    assert!(f.raw("problems/atcoder-abc086_a/problem.toml").is_file());
}

#[test]
fn init_defaults_to_site_and_never_changes_existing_flat_workspaces() {
    let f = Fixture::new("site");
    assert_eq!(f.ok(&["layout"]), "layout: site\n");
    assert!(f.ok(&["doctor"]).contains("layout: site\n"));
    f.ok(&["add", "p", "--contest", "round"]);
    assert!(f.raw("problems/local/p/problem.toml").is_file());
    assert!(f.raw("contests/local/round/contest.toml").is_file());
    let flat = Fixture::new("flat");
    let record = fs::read(flat.raw(".cpforge/layout.toml")).unwrap();
    flat.ok(&["init"]);
    assert_eq!(fs::read(flat.raw(".cpforge/layout.toml")).unwrap(), record);
    assert!(flat.ok(&["doctor"]).contains("layout: flat\n"));
    fs::remove_file(flat.raw(".cpforge/layout.toml")).unwrap();
    flat.ok(&["init"]);
    assert!(!flat.raw(".cpforge/layout.toml").exists());
    assert_eq!(flat.ok(&["layout"]), "layout: flat\n");
}

#[test]
fn empty_workspace_migration_and_layout_reads_ignore_unrelated_configuration() {
    let f = Fixture::new("flat");
    f.write("cpforge.toml", "[broken\n");
    assert_eq!(f.ok(&["layout"]), "layout: flat\n");
    assert_eq!(f.ok(&["layout", "site"]), "");
    assert_eq!(f.ok(&["layout", "site", "--apply"]), "layout: site\n");
    assert_eq!(f.ok(&["layout", "flat", "--apply"]), "layout: flat\n");
    assert_eq!(
        fs::read_to_string(f.raw("cpforge.toml")).unwrap(),
        "[broken\n"
    );
    f.no_journals();
}

#[test]
fn layout_usage_is_validated() {
    let f = Fixture::new("flat");
    for args in [
        vec!["layout", "--apply"],
        vec!["layout", "other"],
        vec!["layout", "site", "extra"],
    ] {
        assert_eq!(f.run(&args).status.code(), Some(2));
    }
}

#[test]
fn unbound_missing_metadata_files_and_strays_are_individual_and_aggregate_refusals() {
    for kind in ["unbound", "missing", "file", "stray", "combined"] {
        let site = kind == "stray";
        let f = Fixture::new(if site { "site" } else { "flat" });
        f.problem("p", "local:p");
        if kind == "unbound" || kind == "combined" {
            f.write(
                "problems/p/problem.toml",
                "schema=1\n[problem]\nid='local:q'\n",
            );
        }
        if kind == "missing" || kind == "combined" {
            fs::create_dir_all(f.raw("contests/missing")).unwrap();
        }
        if kind == "file" || kind == "combined" {
            f.write("problems/file", b"user data");
        }
        if site {
            f.write("problems/unknown/keep", b"user data");
        }
        let target = if site { "flat" } else { "site" };
        let record = fs::read(f.raw(".cpforge/layout.toml")).unwrap();
        let expected: &[&str] = match kind {
            "unbound" => &["IdentityMismatch"],
            "missing" => &["unbound", "Missing"],
            "file" => &["real directory"],
            "stray" => &["stray"],
            _ => &["IdentityMismatch", "Missing", "real directory"],
        };
        for apply in [false, true] {
            let mut args = vec!["layout", target];
            if apply {
                args.push("--apply");
            }
            refused(&f.run(&args), expected);
            assert_eq!(fs::read(f.raw(".cpforge/layout.toml")).unwrap(), record);
            assert!(f.path("problems/p/problem.toml").exists());
            f.no_journals();
        }
    }
}

#[test]
fn occupied_targets_parent_sources_and_spelling_collisions_refuse_before_moves() {
    for kind in [
        "occupied",
        "inside_source",
        "source_spelling",
        "group_spelling",
        "flat_target",
        "key_collision",
    ] {
        let site = matches!(kind, "flat_target" | "key_collision");
        let f = Fixture::new(if site { "site" } else { "flat" });
        f.problem("p", "local:p");
        match kind {
            "occupied" => f.write("problems/local/p/keep", b"occupied"),
            "inside_source" => f.problem("local", "local:local"),
            "source_spelling" => f.problem("P", "local:P"),
            "group_spelling" => f.write("problems/Local/keep", b"occupied"),
            "flat_target" => f.write("problems/P", b"occupied"),
            _ => {
                f.problem("atcoder-abc086_a", "atcoder:abc086_a");
                f.write(
                    "problems/local/atcoder-abc086_a/problem.toml",
                    "schema=1\n[problem]\nid='local:atcoder-abc086_a'\n",
                );
            }
        }
        // Two differently cased sources can coexist only on a case-sensitive
        // filesystem; the other scenarios exercise collisions on every host.
        if kind == "source_spelling" && fs::read_dir(f.raw("problems")).unwrap().count() < 2 {
            continue;
        }
        let target = if site { "flat" } else { "site" };
        for apply in [false, true] {
            let mut args = vec!["layout", target];
            if apply {
                args.push("--apply");
            }
            refused(
                &f.run(&args),
                &[if kind == "inside_source" {
                    "occupied target inside"
                } else {
                    "collision"
                }],
            );
            assert!(f.path("problems/p/problem.toml").exists());
            f.no_journals();
        }
    }
}

#[test]
fn site_group_files_and_over_sixty_byte_local_names_refuse() {
    let f = Fixture::new("site");
    f.write("problems/local", b"user data");
    f.write("contests/atcoder", b"user data");
    refused(
        &f.run(&["layout", "flat", "--apply"]),
        &["group must be a real directory", "problems", "contests"],
    );
    let f = Fixture::new("flat");
    let name = "a".repeat(61);
    f.problem(&name, &format!("local:{name}"));
    f.write(&format!("contests/{name}/contest.toml"), "schema=1\n");
    refused(
        &f.run(&["layout", "site", "--apply"]),
        &["60 bytes", "problems", "contests"],
    );
    assert!(f.path(&format!("problems/{name}/problem.toml")).exists());
    f.no_journals();
}

#[test]
fn unfinished_transactions_and_running_jobs_refuse_individually_and_together() {
    const TXN: &str = "20261123101500123-0123456789abcdef";
    for kind in [
        "fetch",
        "download",
        "archive",
        "layout",
        "job",
        "failed_probe",
        "combined",
    ] {
        let f = Fixture::new("flat");
        f.problem("p", "local:p");
        // Use a held lease for archive initialization so recovery correctly
        // leaves these live transactions entirely to their owner.
        let mut owners = Vec::new();
        if kind == "fetch" || kind == "combined" {
            // Crash after journal publication creates a contract-shaped fetch
            // journal in fetch tests; a malformed record must also block layout.
            f.write(".cpforge/fetch/p/journal.toml", "schema=99\n");
        }
        if matches!(kind, "archive" | "combined") {
            let path = f.raw(&format!(".cpforge/archive/{TXN}"));
            fs::create_dir_all(&path).unwrap();
            owners.push(cpforge::storage::job::JobLease::create_and_lock(&path).unwrap());
        }
        if kind == "download" || kind == "combined" {
            let path = f.raw(&format!(".cpforge/downloads/{TXN}"));
            fs::create_dir_all(&path).unwrap();
            owners.push(cpforge::storage::job::JobLease::create_and_lock(&path).unwrap());
        }
        if kind == "failed_probe" {
            fs::create_dir_all(f.raw(&format!(".cpforge/runs/{TXN}/lease"))).unwrap();
        }
        if kind == "layout" || kind == "combined" {
            // A too-new record is preserved for a compatible future binary.
            f.write(&format!(".cpforge/layout/{TXN}/plan.toml"), "schema=99\n");
        }
        if kind == "job" || kind == "combined" {
            let path = f.raw(&format!(".cpforge/runs/{TXN}"));
            fs::create_dir_all(&path).unwrap();
            owners.push(cpforge::storage::job::JobLease::create_and_lock(&path).unwrap());
        }
        let expected: &[&str] = match kind {
            "fetch" | "download" => &["fetch_incomplete"],
            "failed_probe" => &["lease probe failed"],
            "archive" => &["archive_incomplete"],
            "layout" => &["layout_incomplete"],
            "job" => &["lease_held"],
            _ => &[
                "fetch_incomplete",
                "archive_incomplete",
                "layout_incomplete",
                "lease_held",
            ],
        };
        refused(&f.run(&["layout", "site"]), expected);
        refused(&f.run(&["layout", "site", "--apply"]), expected);
        assert!(f.raw("problems/p/problem.toml").is_file());
        assert_eq!(f.ok(&["layout"]), "layout: flat\n");
        drop(owners);
    }
}

#[test]
fn recovery_removes_incomplete_initialization_but_preserves_unknown_journal_contents() {
    const TXN: &str = "20261123101500123-0123456789abcdef";
    // Death before the atomic plan publication leaves no plan: removed.
    {
        let f = Fixture::new("flat");
        f.problem("p", "local:p");
        fs::create_dir_all(f.raw(&format!(".cpforge/layout/{TXN}"))).unwrap();
        f.ok(&["init"]);
        f.no_journals();
        assert_eq!(f.ok(&["layout"]), "layout: flat\n");
        assert!(f.raw("problems/p/problem.toml").is_file());
    }
    // A damaged plan may follow moves, so recovery keeps it and reports it.
    for contents in ["[broken\n", "schema=1\nfrom='flat'\nto='wrong'\n"] {
        let f = Fixture::new("flat");
        f.problem("p", "local:p");
        let plan = f.raw(&format!(".cpforge/layout/{TXN}/plan.toml"));
        fs::create_dir_all(plan.parent().unwrap()).unwrap();
        fs::write(&plan, contents).unwrap();
        let out = f.run(&["init"]);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("leftover recovery incomplete"),
            "{out:?}"
        );
        assert_eq!(fs::read(&plan).unwrap(), contents.as_bytes());
        assert!(f.raw("problems/p/problem.toml").is_file());
    }
    let f = Fixture::new("flat");
    f.write(&format!(".cpforge/layout/{TXN}/user-file"), b"kept");
    let out = f.run(&["init"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("leftover recovery incomplete"),
        "{out:?}"
    );
    assert_eq!(
        fs::read(f.raw(&format!(".cpforge/layout/{TXN}/user-file"))).unwrap(),
        b"kept"
    );
}

#[cfg(unix)]
#[test]
fn linked_entries_and_groups_refuse_and_missing_or_dangling_active_links_stay_so() {
    use std::os::unix::fs::symlink;
    for (layout, relative) in [
        ("flat", "problems/link"),
        ("flat", "contests/link"),
        ("site", "problems/local/link"),
        ("site", "contests/local/link"),
        ("site", "problems/local"),
        ("site", "contests/atcoder"),
    ] {
        let f = Fixture::new(layout);
        f.write("outside/keep", b"user data");
        fs::create_dir_all(f.raw(relative).parent().unwrap()).unwrap();
        symlink(f.raw("outside"), f.raw(relative)).unwrap();
        refused(
            &f.run(&[
                "layout",
                if layout == "flat" { "site" } else { "flat" },
                "--apply",
            ]),
            &["link"],
        );
        assert_eq!(fs::read(f.raw("outside/keep")).unwrap(), b"user data");
        assert!(
            fs::symlink_metadata(f.raw(relative))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
    for dangling in [false, true] {
        let f = Fixture::new("flat");
        f.problem("p", "local:p");
        f.write("cpforge.toml", "schema=1\n[workspace]\nactive='current'\n");
        if dangling {
            symlink("problems/absent", f.raw("current")).unwrap();
        }
        f.ok(&["layout", "site", "--apply"]);
        if dangling {
            assert_eq!(
                fs::read_link(f.raw("current")).unwrap(),
                PathBuf::from("problems/absent")
            );
        } else {
            assert!(fs::symlink_metadata(f.raw("current")).is_err());
        }
    }
}

#[cfg(feature = "storage-test-hooks")]
mod crashes {
    use super::*;

    fn crash(f: &Fixture, to: &str, point: &str) {
        let mut command = f.command(&["layout", to, "--apply"]);
        command.env("CPF_STORAGE_CRASH_AT", point);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: setrlimit is async-signal-safe and takes no Rust locks.
            unsafe {
                command.pre_exec(|| {
                    let limit = libc::rlimit {
                        rlim_cur: 0,
                        rlim_max: 0,
                    };
                    if libc::setrlimit(libc::RLIMIT_CORE, &limit) == 0 {
                        Ok(())
                    } else {
                        Err(std::io::Error::last_os_error())
                    }
                });
            }
        }
        #[cfg(windows)]
        {
            static ERROR_MODE: std::sync::Once = std::sync::Once::new();
            ERROR_MODE.call_once(|| {
                // SAFETY: children inherit this test process's error mode.
                unsafe {
                    windows_sys::Win32::System::Diagnostics::Debug::SetErrorMode(
                        windows_sys::Win32::System::Diagnostics::Debug::SEM_NOGPFAULTERRORBOX,
                    );
                }
            });
        }
        let out = command.output().unwrap();
        assert!(!out.status.success(), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(&format!("CPF-CRASH-AT {point}")),
            "{out:?}"
        );
    }

    #[test]
    fn each_crash_boundary_rolls_forward_both_directions() {
        for (from, to) in [("flat", "site"), ("site", "flat")] {
            for point in [
                "layout.plan",
                "layout.renamed",
                "layout.first_move",
                "layout.record",
                "layout.before_remove",
            ] {
                let f = Fixture::new(from);
                f.populated();
                #[cfg(unix)]
                f.write(
                    "cpforge.toml",
                    "schema=1\n[workspace]\nactive='editor/current'\n",
                );
                f.ok(&["switch", "atcoder:abc086_a"]);
                let state = fs::read(f.raw(".cpforge/state.toml")).unwrap();
                crash(&f, to, point);
                // Any locked command recovers, even with an invalid layout
                // record: the durable plan carries all required locations.
                f.write(".cpforge/layout.toml", "[broken\n");
                f.ok(&["init"]);
                assert_eq!(f.ok(&["layout"]), format!("layout: {to}\n"));
                assert_eq!(fs::read(f.raw(".cpforge/state.toml")).unwrap(), state);
                for key in ["z", "atcoder-abc086_a", "cses-1083"] {
                    assert_eq!(
                        fs::read(f.path(&format!("problems/{key}/keep.txt"))).unwrap(),
                        b"user bytes\n"
                    );
                }
                assert!(f.path("contests/round/contest.toml").is_file());
                #[cfg(unix)]
                assert_eq!(
                    cpforge::storage::paths::plain(
                        &fs::canonicalize(f.raw("editor/current")).unwrap()
                    ),
                    f.path("problems/atcoder-abc086_a")
                );
                f.no_journals();
            }
        }
    }

    #[test]
    fn recovery_preserves_an_occupied_target_and_changed_source() {
        for kind in ["occupied", "changed", "link"] {
            let f = Fixture::new("flat");
            f.problem("p", "local:p");
            crash(&f, "site", "layout.plan");
            match kind {
                "occupied" => f.write("problems/local/p/keep", b"occupant"),
                "changed" => f.write(
                    "problems/p/problem.toml",
                    "schema=1\n[problem]\nid='local:q'\n",
                ),
                _ => {
                    #[cfg(unix)]
                    {
                        fs::rename(f.raw("problems/p"), f.raw("saved")).unwrap();
                        std::os::unix::fs::symlink(f.raw("saved"), f.raw("problems/p")).unwrap();
                    }
                    #[cfg(not(unix))]
                    continue;
                }
            }
            let out = f.run(&["init"]);
            assert_eq!(out.status.code(), Some(0), "{out:?}");
            assert!(
                String::from_utf8_lossy(&out.stderr).contains("leftover recovery incomplete"),
                "{out:?}"
            );
            assert_eq!(f.ok(&["layout"]), "layout: flat\n");
            let entries = fs::read_dir(f.raw(".cpforge/layout"))
                .unwrap()
                .collect::<Vec<_>>();
            assert_eq!(entries.len(), 1);
            let fsck = f.run(&["fsck"]);
            assert!(
                String::from_utf8_lossy(&fsck.stdout).contains("layout_incomplete"),
                "{fsck:?}"
            );
            if kind == "occupied" {
                assert_eq!(
                    fs::read(f.raw("problems/local/p/keep")).unwrap(),
                    b"occupant"
                );
                fs::remove_file(f.raw("problems/local/p/keep")).unwrap();
                fs::remove_dir(f.raw("problems/local/p")).unwrap();
                f.ok(&["init"]);
                assert_eq!(f.ok(&["layout"]), "layout: site\n");
                assert_eq!(
                    fs::read(f.path("problems/p/keep.txt")).unwrap(),
                    b"user bytes\n"
                );
                f.no_journals();
            }
        }
    }

    #[test]
    fn unfinished_plan_publication_is_removed_without_moving_sources() {
        let f = Fixture::new("flat");
        f.problem("p", "local:p");
        // Layout's plan is the first no-clobber publication of this command.
        crash(&f, "site", "file_noclobber.before_publish");
        f.ok(&["init"]);
        assert_eq!(f.ok(&["layout"]), "layout: flat\n");
        assert!(f.raw("problems/p/problem.toml").is_file());
        f.no_journals();
    }
}
