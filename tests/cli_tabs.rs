//! W5a workspace record and CLI conformance (no judge traffic or compilation).
#[allow(dead_code)]
mod storage_support;
use cpforge::storage::tabs::{self, Entry, Kind, Tabs, Target};
use serde_json::Value;
use std::{
    fs,
    process::{Command, Output},
};
use storage_support::Directory;

struct Fixture(Directory);
impl Fixture {
    fn new() -> Self {
        let f = Self(Directory::new());
        f.write("cpforge.toml", "schema=1\n[workspace]\nactive='active'\n");
        f.write(".cpforge/layout.toml", "schema=1\nlayout='flat'\n");
        f.write("user/cpforge/config.toml", "schema=1\n");
        for name in ["A", "B", "C", "2"] {
            f.problem(name);
        }
        f.write("contests/round/contest.toml", "schema=1\n[[problem]]\nid='local:A'\nlabel='a'\n[[problem]]\nid='local:B'\nlabel='b'\n");
        f
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.0.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn problem(&self, name: &str) {
        self.write(
            &format!("problems/{name}/problem.toml"),
            &format!("schema=1\n[problem]\nid='local:{name}'\n"),
        );
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&self.0.0)
            .args(args)
            .env("HOME", self.0.path("user"))
            .env("USERPROFILE", self.0.path("user"))
            .env("XDG_CONFIG_HOME", self.0.path("user"))
            .env("APPDATA", self.0.path("user"))
            .env_remove("CPF_HOOK_DEPTH")
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT");
        command
    }
    fn run(&self, args: &[&str], code: i32) -> Output {
        let output = self.command(args).output().unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        output
    }
    fn json(&self) -> Value {
        let output = self.run(&["tabs", "--json"], 0);
        cpforge::report::wire::read::read_tabs(&output.stdout).unwrap();
        serde_json::from_slice(&output.stdout).unwrap()
    }
    fn record(&self) -> Tabs {
        tabs::load(&self.0.0).unwrap()
    }
}
fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn every_subcommand_preserves_order_current_and_numeric_problem_names() {
    let f = Fixture::new();
    assert_eq!(text(&f.run(&["tabs"], 0)), "no tabs (cpf tabs add)\n");
    assert_eq!(f.json()["current"], Value::Null);
    assert!(!f.0.path(tabs::PATH).exists());
    f.run(&["switch", "A"], 0);
    assert_eq!(text(&f.run(&["tabs", "add"], 0)), "tab 1: problem A\n");
    assert_eq!(
        text(&f.run(&["tabs", "add", "round/b", "C"], 0)),
        "tab 2: problem B\ntab 3: problem C\n"
    );
    assert_eq!(
        text(&f.run(&["tabs", "add", "local:B"], 0)),
        "already tab 2\n"
    );
    assert_eq!(f.record().current(), Some(1));
    assert_eq!(text(&f.run(&["tabs", "go", "2"], 0)), "local:B\n");
    assert_eq!(text(&f.run(&["current"], 0)), "local:A\n");
    assert_eq!(f.record().current(), Some(2));
    f.run(&["tabs", "move", "2", "3"], 0);
    assert_eq!(f.record().current(), Some(3));
    assert_eq!(f.record().entry(3).unwrap().reference, "local:B");
    f.run(&["tabs", "rm", "3"], 0);
    assert_eq!(f.record().current(), Some(2));
    f.run(&["tabs", "rm", "local:A"], 0);
    assert_eq!(f.record().current(), Some(1));
    f.run(&["tabs", "add", "A", "B"], 0);
    f.run(&["tabs", "rm", "1", "3"], 0); // Numbers refer to the original listing.
    assert_eq!(f.record().entries().len(), 1);
    assert_eq!(f.record().entry(1).unwrap().reference, "local:A");
    f.run(&["switch", "2"], 0); // Never means tab 2.
    assert_eq!(f.record().current(), Some(1));
    assert!(text(&f.run(&["current"], 0)).contains("local:2"));
    f.run(&["tabs", "clear"], 0);
    assert_eq!(f.record(), Tabs::default());
}

#[test]
fn contest_tabs_ambiguity_member_view_and_stale_targets() {
    let f = Fixture::new();
    f.problem("round");
    let output = f.run(&["tabs", "add", "round"], 2);
    assert!(String::from_utf8_lossy(&output.stderr).contains("--contest"));
    assert!(!f.0.path(tabs::PATH).exists());
    f.run(&["tabs", "add", "round", "--contest"], 0);
    f.run(&["tabs", "add", "A"], 0);
    f.run(&["switch", "A"], 0);
    assert_eq!(f.record().current(), Some(2));
    let members = text(&f.run(&["tabs", "go", "1"], 0));
    assert!(members.contains("local:A") && members.contains("local:B"));
    assert_eq!(members, text(&f.run(&["ls", "--contest", "round"], 0)));
    assert_eq!(f.record().current(), Some(1));
    assert_eq!(text(&f.run(&["current"], 0)), "local:A\n");
    fs::remove_dir_all(f.0.path("contests/round")).unwrap();
    fs::remove_dir_all(f.0.path("problems/A")).unwrap();
    let bytes = fs::read(f.0.path(tabs::PATH)).unwrap();
    let json = f.json();
    assert_eq!(json["tabs"][0]["missing"], true);
    assert_eq!(json["tabs"][1]["missing"], true);
    assert_eq!(json["tabs"][1]["status"], Value::Null);
    assert!(text(&f.run(&["tabs"], 0)).contains("missing"));
    f.run(&["tabs", "go", "1"], 8);
    f.run(&["tabs", "go", "2"], 8);
    let fsck = text(&f.run(&["fsck"], 0));
    assert!(fsck.contains("warning: tab 1") && fsck.contains("cpf tabs rm 2"));
    f.run(&["switch", "B"], 0);
    assert_eq!(fs::read(f.0.path(tabs::PATH)).unwrap(), bytes);
    f.run(&["fsck", "--apply"], 0);
    assert_eq!(fs::read(f.0.path(tabs::PATH)).unwrap(), bytes);
    f.run(&["tabs", "rm", "contest:round", "local:A"], 0);
    assert!(f.record().entries().is_empty());
}

#[test]
fn add_is_atomic_at_nine_and_errors_never_rewrite_malformed_records() {
    let f = Fixture::new();
    for i in 1..=10 {
        f.problem(&format!("p{i}"));
    }
    f.run(
        &[
            "tabs", "add", "p1", "p2", "p3", "p4", "p5", "p6", "p7", "p8",
        ],
        0,
    );
    let before = fs::read(f.0.path(tabs::PATH)).unwrap();
    let output = f.run(&["tabs", "add", "p9", "p10"], 2);
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("limit is 9"));
    assert_eq!(fs::read(f.0.path(tabs::PATH)).unwrap(), before);
    f.run(&["tabs", "add", "p9"], 0);
    f.run(&["tabs", "add", "p9"], 0);
    assert_eq!(f.record().entries().len(), 9);
    for bad in [
        "version=99\ntab=7\n",
        "version=1\n[[tab]\n",
        "version=1\ncurrent=1\n",
    ] {
        f.write(tabs::PATH, bad);
        for args in [
            vec!["tabs"],
            vec!["tabs", "add", "A"],
            vec!["tabs", "rm", "1"],
            vec!["tabs", "move", "1", "2"],
            vec!["tabs", "go", "1"],
        ] {
            let output = f.run(&args, 8);
            assert!(String::from_utf8_lossy(&output.stderr).contains("tabs.toml"));
            assert_eq!(fs::read_to_string(f.0.path(tabs::PATH)).unwrap(), bad);
        }
        f.run(&["switch", "B"], 8);
        assert_eq!(fs::read_to_string(f.0.path(tabs::PATH)).unwrap(), bad);
        f.run(&["tabs", "clear"], 0);
        assert_eq!(f.record(), Tabs::default());
    }
}

#[test]
fn json_matches_status_and_outside_workspace_errors() {
    let f = Fixture::new();
    f.write(
        "problems/A/problem.toml",
        "schema=1\n[problem]\nid='local:A'\nstatus='attempted'\n",
    );
    f.run(&["tabs", "add", "A", "round"], 0);
    let json = f.json();
    assert_eq!(json["document"], "tabs");
    assert_eq!(json["schema"], 1);
    assert_eq!(json["tabs"][0]["ref"], "local:A");
    let output = f.run(&["status", "A", "--json"], 0);
    let status: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        json["tabs"][0]["status"],
        status["problems"][0]["user_status"]
    );
    assert_eq!(json["tabs"][1]["status"], Value::Null);
    fs::remove_file(f.0.path("cpforge.toml")).unwrap();
    for args in [
        vec!["tabs"],
        vec!["tabs", "add"],
        vec!["tabs", "rm", "1"],
        vec!["tabs", "move", "1", "2"],
        vec!["tabs", "go", "1"],
        vec!["tabs", "clear"],
    ] {
        let output = f.run(&args, 8);
        assert!(String::from_utf8_lossy(&output.stderr).contains("outside a workspace"));
    }
    let output = f.run(&["tabs", "--json"], 8);
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["document"], "error");
    assert_eq!(json["command"], "tabs");
}

#[test]
fn record_round_trip_atomic_replacement_and_missing_resolution() {
    let f = Fixture::new();
    let lock = f.0.lock();
    let guard = lock.acquire("tabs-test").unwrap();
    let mut record = Tabs::default();
    record
        .add(Entry {
            kind: Kind::Problem,
            reference: "local:A".into(),
        })
        .unwrap();
    tabs::save(&guard, &record).unwrap();
    assert_eq!(tabs::load(&f.0.0).unwrap(), record);
    assert!(matches!(
        tabs::resolve(&f.0.0, record.entry(1).unwrap()),
        Target::Problem(_)
    ));
    #[cfg(unix)]
    {
        // An open reader keeps the complete old inode across publication.
        use std::io::Read;
        let mut old = fs::File::open(f.0.path(tabs::PATH)).unwrap();
        let before = fs::read(f.0.path(tabs::PATH)).unwrap();
        tabs::save(&guard, &Tabs::default()).unwrap();
        let mut bytes = Vec::new();
        old.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, before);
        assert_eq!(tabs::load(&f.0.0).unwrap(), Tabs::default());
    }
    fs::remove_dir_all(f.0.path("problems/A")).unwrap();
    assert_eq!(
        tabs::resolve(&f.0.0, record.entry(1).unwrap()),
        Target::Missing
    );
    storage_support::assert_no_temps(&f.0.path(".cpforge"));
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn failed_atomic_write_keeps_the_old_record() {
    use cpforge::storage::{LockOptions, TestHooks};
    let f = Fixture::new();
    f.run(&["tabs", "add", "A"], 0);
    let before = fs::read(f.0.path(tabs::PATH)).unwrap();
    let lock = f.0.lock();
    let guard = lock
        .acquire_with_options(
            "tabs-test",
            LockOptions {
                test_hooks: TestHooks {
                    fail_pre_commit_sync: true,
                    ..TestHooks::default()
                },
                ..LockOptions::default()
            },
        )
        .unwrap();
    assert!(tabs::save(&guard, &Tabs::default()).is_err());
    assert_eq!(fs::read(f.0.path(tabs::PATH)).unwrap(), before);
    storage_support::assert_no_temps(&f.0.path(".cpforge"));
}

#[test]
fn switch_reference_forms_are_canonical_and_dot_obeys_cwd_selection() {
    let f = Fixture::new();
    f.write(
        "problems/atcoder-abc400_a/problem.toml",
        "schema=1\n[problem]\nid='atcoder:abc400_a'\n",
    );
    for alias in [
        "atcoder-abc400_a",
        "atcoder:abc400_a",
        "abc400_a",
        "https://atcoder.jp/contests/abc400/tasks/abc400_a",
    ] {
        f.run(&["tabs", "add", alias], 0);
        assert_eq!(f.record().entries().len(), 1);
        assert_eq!(f.record().entry(1).unwrap().reference, "atcoder:abc400_a");
    }
    f.run(&["switch", "A"], 0);
    let output = f
        .command(&["tabs", "add"])
        .current_dir(f.0.path("problems/B"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(f.record().entry(2).unwrap().reference, "local:B");
    f.run(&["tabs", "rm", "abc400_a"], 0);
    assert_eq!(f.record().entries().len(), 1);
    f.run(&["tabs", "add", "round"], 0);
    f.problem("round");
    f.run(&["tabs", "rm", "round"], 2);
    f.run(&["tabs", "rm", "contest:round"], 0);
}

#[test]
fn invalid_positions_and_unknown_batch_operands_never_change_the_record() {
    let f = Fixture::new();
    f.run(&["tabs", "add", "A", "B"], 0);
    let before = fs::read(f.0.path(tabs::PATH)).unwrap();
    for args in [
        vec!["tabs", "rm", "1", "3"],
        vec!["tabs", "rm", "0"],
        vec!["tabs", "move", "0", "1"],
        vec!["tabs", "move", "1", "3"],
        vec!["tabs", "go", "3"],
        vec!["tabs", "add", "--contest"],
    ] {
        f.run(&args, 2);
        assert_eq!(fs::read(f.0.path(tabs::PATH)).unwrap(), before);
    }
    f.run(&["tabs", "add", "C", "no-such-problem"], 8);
    assert_eq!(fs::read(f.0.path(tabs::PATH)).unwrap(), before);
    f.run(&["tabs", "--json", "clear"], 2);
    assert_eq!(fs::read(f.0.path(tabs::PATH)).unwrap(), before);
    let json = f.json();
    assert_eq!(json["current"], 1);
    let listing = text(&f.run(&["tabs"], 0));
    assert!(listing.contains("1 * problem A new"));
}
