//! Portable maintenance commands do not admit or launch jobs.
use cpforge::report::wire;
use cpforge::storage::build_cache::Store;
use cpforge::supervisor::CancelToken;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::Duration;

struct Workspace(PathBuf);
impl Workspace {
    fn new(workspace: bool) -> Self {
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let root = std::env::current_dir().unwrap().join(format!(
            ".cache-maintenance-test-{:032x}",
            u128::from_le_bytes(random)
        ));
        fs::create_dir(&root).unwrap();
        let fixture = Self(cpforge::storage::paths::plain(
            &fs::canonicalize(root).unwrap(),
        ));
        fixture.write(&["user", "cpforge", "config.toml"], "schema=1\n");
        if workspace {
            fixture.write(&["cpforge.toml"], "schema=1\n");
        }
        fixture
    }
    fn path(&self, parts: &[&str]) -> PathBuf {
        parts
            .iter()
            .fold(self.0.clone(), |path, part| path.join(part))
    }
    fn write(&self, parts: &[&str], text: &str) {
        let path = self.path(parts);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
        command
            .current_dir(&self.0)
            .args(args)
            .env("HOME", self.path(&["user"]))
            .env("USERPROFILE", self.path(&["user"]))
            .env("XDG_CONFIG_HOME", self.path(&["user"]))
            .env("APPDATA", self.path(&["user"]))
            .env_remove("CPF_STORAGE_CRASH_AT")
            .env_remove("CPF_STORAGE_PAUSE_AT")
            .env_remove("CPF_STORAGE_DELIVERY_FAULT");
        command
    }
    fn run(&self, args: &[&str], expected: i32) -> Output {
        let output = self.command(args).output().unwrap();
        assert_eq!(output.status.code(), Some(expected), "{args:?}: {output:?}");
        output
    }
    fn entry(&self, key: &str, manifest: &str) {
        self.write(
            &[".cpforge", "cache", "builds", key, "entry", "manifest.json"],
            manifest,
        );
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn lines(bytes: &[u8]) -> Vec<&str> {
    std::str::from_utf8(bytes)
        .unwrap()
        .lines()
        .filter(|line| line.starts_with("build cache"))
        .collect()
}

#[test]
fn empty_clear_needs_no_problem_creates_no_job_and_has_exact_human_and_json_output() {
    let w = Workspace::new(true);
    let output = w.run(&["cache", "clear"], 0);
    assert_eq!(output.stdout, b"build cache: cleared 0 entries (0 bytes)\n");
    let output = w.run(&["cache", "clear", "--json"], 0);
    assert!(output.stdout.len() <= 257);
    let parsed = wire::read::read_cache_clear(output.stdout.strip_suffix(b"\n").unwrap()).unwrap();
    assert_eq!(parsed, wire::CacheClear::default());
    assert!(!w.path(&[".cpforge"]).exists());
    let outside = Workspace::new(false);
    outside.run(&["cache", "clear"], 8);
    outside.run(&["prune"], 8);
    let output = outside.run(&["cache", "clear", "--json"], 8);
    let document = wire::read::read_json(&output.stdout).unwrap();
    assert_eq!(document["document"], "error");
    assert_eq!(document["exit"], 8);
}

#[cfg(unix)]
#[test]
fn closed_json_stdout_is_delivery_failure_before_cache_mutation() {
    use std::os::unix::process::CommandExt;
    let w = Workspace::new(true);
    let key = "a".repeat(64);
    w.entry(&key, "broken");
    let mut command = w.command(&["cache", "clear", "--json"]);
    // SAFETY: close only the child's stdout before its startup probe.
    unsafe {
        command.pre_exec(|| {
            libc::close(1);
            Ok(())
        });
    }
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(11), "{output:?}");
    assert!(w.path(&[".cpforge", "cache", "builds", &key]).exists());
    assert!(output.stdout.is_empty());
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn failed_json_delivery_preserves_completed_cache_removal_and_exits_eleven() {
    let w = Workspace::new(true);
    let key = "a".repeat(64);
    w.entry(&key, "broken");
    let output = w
        .command(&["cache", "clear", "--json"])
        .env("CPF_STORAGE_DELIVERY_FAULT", "delivery.write")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(11), "{output:?}");
    assert!(!w.path(&[".cpforge", "cache", "builds", &key]).exists());
}

#[test]
fn unknown_cache_content_is_reported_without_blocking_clear_of_other_keys() {
    let w = Workspace::new(true);
    let key = "a".repeat(64);
    w.entry(&key, "broken");
    w.write(&[".cpforge", "cache", "builds", "unknown"], "keep");
    let output = w.run(&["doctor"], 0);
    assert_eq!(
        lines(&output.stdout)[2],
        "build cache size: unavailable (io)"
    );
    let output = w.run(&["cache", "clear", "--json"], 8);
    let report = wire::read::read_cache_clear(output.stdout.strip_suffix(b"\n").unwrap()).unwrap();
    assert_eq!((report.removed, report.errors, report.exit), (1, 1, 8));
    assert!(w.path(&[".cpforge", "cache", "builds", "unknown"]).exists());
}

#[test]
fn clear_removes_corruption_but_preserves_http_and_job_copies_even_when_disabled() {
    let w = Workspace::new(true);
    let key = "a".repeat(64);
    w.entry(&key, "broken");
    w.write(&[".cpforge", "cache", "http", "response"], "http sentinel");
    w.write(&[".cpforge", "runs", "copy"], "job sentinel");
    let output = w.run(&["cache", "clear", "--json"], 0);
    let parsed = wire::read::read_cache_clear(output.stdout.strip_suffix(b"\n").unwrap()).unwrap();
    assert_eq!(
        (
            parsed.removed,
            parsed.bytes,
            parsed.busy,
            parsed.errors,
            parsed.exit
        ),
        (1, 6, 0, 0, 0)
    );
    assert!(!w.path(&[".cpforge", "cache", "builds", &key]).exists());
    assert_eq!(
        fs::read(w.path(&[".cpforge", "cache", "http", "response"])).unwrap(),
        b"http sentinel"
    );
    assert_eq!(
        fs::read(w.path(&[".cpforge", "runs", "copy"])).unwrap(),
        b"job sentinel"
    );
    assert!(!w.path(&[".cpforge", "job-seq"]).exists());
    let output = w.run(&["cache", "clear"], 0);
    assert_eq!(output.stdout, b"build cache: cleared 0 entries (0 bytes)\n");
}

#[test]
fn prune_and_clear_keep_busy_and_newer_entries_with_distinct_exit_policy() {
    let w = Workspace::new(true);
    w.write(&["cpforge.toml"], "schema=1\n[build]\ncache_bytes=1\n");
    let busy = "a".repeat(64);
    let newer = "b".repeat(64);
    let store = Store::new(&w.0, 1).unwrap();
    let pin = store
        .acquire(&busy, Duration::ZERO, &CancelToken::new())
        .unwrap();
    w.entry(&busy, "broken");
    w.entry(&newer, "{\"schema\":2}");
    let output = w.run(&["prune"], 0);
    assert!(String::from_utf8_lossy(&output.stderr).contains("busy"));
    assert!(String::from_utf8_lossy(&output.stderr).contains("newer manifest kept"));
    let output = w.run(&["cache", "clear", "--json"], 8);
    let parsed = wire::read::read_cache_clear(output.stdout.strip_suffix(b"\n").unwrap()).unwrap();
    assert_eq!(
        (parsed.removed, parsed.busy, parsed.errors, parsed.exit),
        (0, 1, 1, 8)
    );
    let output = w.run(&["cache", "clear"], 8);
    assert_eq!(
        output.stdout,
        b"build cache: cleared 0 entries (0 bytes)\nbuild cache: busy 1 entries\n"
    );
    w.run(&["clean", "--apply"], 9); // Newer is kept; a busy key is skipped.
    assert!(store.root().join(&busy).join("entry").exists());
    assert!(store.root().join(&newer).join("entry").exists());
    drop(pin);
    let output = w.run(&["cache", "clear", "--json"], 8);
    assert_eq!(
        wire::read::read_cache_clear(output.stdout.strip_suffix(b"\n").unwrap())
            .unwrap()
            .removed,
        1
    );
    assert!(store.root().join(&newer).join("entry").exists());
}

#[test]
fn fsck_reports_and_repairs_corrupt_entries_and_crash_leftovers() {
    let w = Workspace::new(true);
    let key = "a".repeat(64);
    w.entry(&key, "broken");
    let leftover = format!(".staging-{key}-0123456789abcdef");
    w.write(
        &[".cpforge", "cache", "builds", &leftover, "partial"],
        "partial",
    );
    let output = w.run(&["fsck"], 0);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("corrupt build cache entry"), "{text}");
    assert!(text.contains("crash leftover"), "{text}");
    assert!(w.path(&[".cpforge", "cache", "builds", &key]).exists());
    assert!(w.path(&[".cpforge", "cache", "builds", &leftover]).exists());
    w.run(&["fsck", "--apply"], 0);
    assert!(!w.path(&[".cpforge", "cache", "builds", &key]).exists());
    assert!(!w.path(&[".cpforge", "cache", "builds", &leftover]).exists());
}

#[test]
fn maintenance_rejects_unsupported_options_and_validates_policy_without_removal() {
    let w = Workspace::new(true);
    for args in [
        vec!["cache", "clear", "--events"],
        vec!["cache", "clear", "--cache"],
        vec!["cache", "clear", "--no-cache"],
        vec!["cache", "clear", "/tmp/cache"],
        vec!["--problem", "local:A", "cache", "clear"],
        vec!["prune", "--json"],
        vec!["prune", "--events"],
        vec!["prune", "--apply"],
        vec!["prune", "--cache"],
        vec!["prune", "--no-cache"],
        vec!["--problem", "local:A", "prune"],
    ] {
        w.run(&args, 2);
    }
    let key = "a".repeat(64);
    w.entry(&key, "broken");
    w.write(&["cpforge.toml"], "schema=1\n[build]\ncache_bytes=0\n");
    w.run(&["cache", "clear"], 7);
    let output = w.run(&["cache", "clear", "--json"], 7);
    let document = wire::read::read_json(&output.stdout).unwrap();
    assert_eq!(document["document"], "error");
    assert_eq!(document["class"], "config");
    w.run(&["prune"], 7);
    assert!(w.path(&[".cpforge", "cache", "builds", &key]).exists());
}

#[test]
fn doctor_has_exact_missing_enabled_unavailable_and_no_workspace_cache_lines() {
    let w = Workspace::new(true);
    let output = w.run(&["doctor"], 0);
    let location = format!(
        "build cache location: {}",
        PathBuf::from(".cpforge")
            .join("cache")
            .join("builds")
            .display()
    );
    assert_eq!(
        lines(&output.stdout),
        [
            "build cache: opt-in (disabled)",
            &location,
            "build cache size: 0 bytes",
            "build cache entries: 0",
            "build cache cap: 1 GiB",
            "build cache eligibility: ineligible (no target)"
        ]
    );
    assert!(!w.path(&[".cpforge"]).exists());
    w.write(
        &["cpforge.toml"],
        "schema=1\n[build]\ncache=true\ncache_bytes=1234\n",
    );
    let output = w.run(&["doctor"], 0);
    assert_eq!(lines(&output.stdout)[0], "build cache: opt-in (enabled)");
    assert_eq!(lines(&output.stdout)[4], "build cache cap: 1.2 KiB");
    w.write(&[".cpforge", "cache", "builds"], "not a directory");
    let before = fs::read(w.path(&[".cpforge", "cache", "builds"])).unwrap();
    let output = w.run(&["doctor"], 0);
    assert_eq!(
        lines(&output.stdout)[2..4],
        [
            "build cache size: unavailable (io)",
            "build cache entries: unavailable (io)"
        ]
    );
    assert_eq!(
        fs::read(w.path(&[".cpforge", "cache", "builds"])).unwrap(),
        before
    );
    let output = w.run(&["cache", "clear", "--json"], 8);
    let report = wire::read::read_cache_clear(output.stdout.strip_suffix(b"\n").unwrap()).unwrap();
    assert_eq!((report.errors, report.exit), (1, 8));
    w.run(&["prune"], 8);
    let populated = Workspace::new(true);
    populated.entry(&"a".repeat(64), "broken");
    let output = populated.run(&["doctor"], 0);
    assert_eq!(
        lines(&output.stdout)[2..4],
        ["build cache size: 6 bytes", "build cache entries: 1"]
    );
    assert_eq!(
        populated.run(&["cache", "clear"], 0).stdout,
        b"build cache: cleared 1 entries (6 bytes)\n"
    );
    let outside = Workspace::new(false);
    let output = outside.run(&["doctor"], 0);
    assert_eq!(
        lines(&output.stdout)[1..4],
        [
            "build cache location: unavailable (outside a workspace)",
            "build cache size: unavailable (outside a workspace)",
            "build cache entries: unavailable (outside a workspace)"
        ]
    );
}

#[test]
fn doctor_reports_selected_target_eligibility_without_populating_cache() {
    let w = Workspace::new(true);
    w.write(
        &["problems", "A", "problem.toml"],
        "schema=1\n[problem]\nid='local:A'\n[config]\nlanguage='cpp'\n",
    );
    w.write(&["problems", "A", "main.cpp"], "int main() {}\n");
    let output = w.run(&["--problem", "local:A", "doctor"], 0);
    assert_eq!(
        lines(&output.stdout).last(),
        Some(&"build cache eligibility: eligible")
    );
    for (config, reason) in [
        (
            "[languages.cpp.build.shell]\ninterpreter=['sh','-c']\nscript='true'\n",
            "shell stage",
        ),
        ("[build.cwd]\nselector='problem'\n", "cwd"),
    ] {
        w.write(&["cpforge.toml"], &format!("schema=1\n{config}"));
        let output = w.run(&["--problem", "local:A", "doctor"], 0);
        assert_eq!(
            lines(&output.stdout).last().copied(),
            Some(format!("build cache eligibility: ineligible ({reason})").as_str())
        );
    }
    w.write(&["cpforge.toml"], "schema=1\n");
    w.write(
        &["problems", "A", "problem.toml"],
        "schema=1\n[problem]\nid='local:A'\n[config]\nlanguage='python'\n",
    );
    w.write(&["problems", "A", "main.py"], "pass\n");
    let output = w.run(&["--problem", "local:A", "doctor"], 0);
    assert_eq!(
        lines(&output.stdout).last(),
        Some(&"build cache eligibility: ineligible (build free)")
    );
    assert!(!w.path(&[".cpforge", "cache"]).exists());
}

#[test]
fn prune_uses_configured_job_retention_independently_of_cache() {
    let w = Workspace::new(true);
    w.write(&["cpforge.toml"], "schema=1\n[retention]\nkeep_jobs=1\n");
    let jobs = [
        "20261214000000000-0000000000000001",
        "20261214000000000-0000000000000002",
    ];
    for job in jobs {
        // Missing job metadata is disposable (§6.3), never a fabricated record.
        w.write(&[".cpforge", "runs", job, "payload"], "payload");
    }
    let key = "a".repeat(64);
    w.entry(&key, "broken");
    w.run(&["prune"], 0);
    assert!(!w.path(&[".cpforge", "runs", jobs[0]]).exists());
    assert!(w.path(&[".cpforge", "runs", jobs[1]]).exists());
    assert!(w.path(&[".cpforge", "cache", "builds", &key]).exists());
    assert!(!w.path(&[".cpforge", "job-seq"]).exists());
}
