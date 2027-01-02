//! Run this binary in an exclusive, writable delegation (see the cgroup CI job).
#![cfg(all(target_os = "linux", feature = "storage-test-hooks"))]

use cpforge::report::{self as r, RunClass, RunInput};
use cpforge::storage::job::{JobLease, JobOwner};
use cpforge::supervisor::{self as s, session as c};
use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const LIMIT: u64 = 64 << 20;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "cpf-cgroup-{}",
            cpforge::build::BuildId::generate().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn path(&self, components: &[&str]) -> PathBuf {
        components
            .iter()
            .fold(self.0.clone(), |path, component| path.join(component))
    }
    fn owner(&self, name: &str) -> JobOwner {
        let path = self.path(&["jobs", name]);
        fs::create_dir_all(&path).unwrap();
        JobLease::create_and_lock(path).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn enabled() -> bool {
    if std::env::var_os("CPF_TEST_CGROUP").as_deref() == Some(std::ffi::OsStr::new("1")) {
        true
    } else {
        eprintln!(
            "skipped: cgroup suite requires CPF_TEST_CGROUP=1 and an exclusive delegated cgroup"
        );
        false
    }
}
fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("cgroup_memory.py")
}
fn program(f: &Fixture, mode: &str) -> s::ProgramSpec {
    s::ProgramSpec {
        program: PathBuf::from("/usr/bin/python3"),
        args: vec![
            script().into_os_string(),
            mode.into(),
            f.path(&["signal"]).into_os_string(),
        ],
        cwd: f.0.clone(),
        env: Vec::new(),
        stdin: s::StdinSpec::Null,
        stdout: s::OutputSpec::Null,
        stderr: s::OutputSpec::Null,
        limits: vec![s::LocalLimit::CgroupMemory { bytes: LIMIT }],
        measure: vec![s::MetricKind::PeakMemory, s::MetricKind::PeakRss],
    }
}
fn options(owner: &JobOwner) -> s::SpawnOptions {
    s::SpawnOptions {
        cgroup_owner: Some(owner.clone()),
        ..s::SpawnOptions::default()
    }
}
async fn run(spec: s::ProgramSpec, options: &s::SpawnOptions) -> s::RootOutcome {
    let creator = s::Creator::start().unwrap();
    let root = s::create_root(
        &creator,
        spec,
        s::admit().unwrap(),
        options,
        &s::CancelToken::new(),
    )
    .await
    .unwrap();
    s::wait_root(
        root,
        s::RunControls {
            wall_deadline: Duration::from_secs(10),
            cancel: s::CancelToken::new(),
            events: None,
        },
    )
    .await
}
async fn until(mut predicate: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !predicate() {
        assert!(Instant::now() < deadline, "cgroup condition timed out");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}
fn run_test<F: Future<Output = ()>>(test: impl FnOnce() -> F + Send + 'static) {
    let (send, receive) = std::sync::mpsc::channel();
    let worker = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                s::init_process().unwrap();
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(test());
            }));
            let _ = send.send(result);
        })
        .unwrap();
    match receive.recv_timeout(Duration::from_secs(300)) {
        Ok(Ok(())) => worker.join().unwrap(),
        Ok(Err(panic)) => std::panic::resume_unwind(panic),
        Err(_) => {
            eprintln!("real-time cgroup test watchdog expired");
            std::process::abort();
        }
    }
}
fn peak(outcome: &s::RootOutcome) -> &s::Measurement {
    outcome
        .measurements
        .iter()
        .find(|m| m.kind == s::MetricKind::PeakMemory)
        .unwrap_or_else(|| panic!("missing peak-memory measurement: {outcome:?}"))
}
fn class(outcome: &s::RootOutcome) -> RunClass {
    r::classify_run(&RunInput::from_root(
        outcome,
        false,
        [s::Exceed::Discard; 2],
    ))
}

async fn assert_process_gone(pid: &str) {
    let path = Path::new("/proc").join(pid.trim()).join("stat");
    let mut last_stat = String::new();
    let result = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let stat = match fs::read_to_string(&path) {
                Ok(stat) => stat,
                Err(error) if matches!(error.raw_os_error(), Some(libc::ENOENT | libc::ESRCH)) => {
                    return;
                }
                Err(error) => panic!("cannot read {}: {error}", path.display()),
            };
            if let Some((_, tail)) = stat.rsplit_once(')') {
                let fields: Vec<_> = tail.split_whitespace().collect();
                if fields.len() >= 50 {
                    // Match the production scan's dead states and Linux's
                    // reaping sentinel (pgrp is stat field 5).
                    assert!(
                        matches!(fields[0], "Z" | "X") || fields[2] == "-1",
                        "process {pid:?} survived cleanup: {stat:?}"
                    );
                    return;
                }
            }
            // A truncated read supplies no liveness evidence. Retry the
            // disappearing entry rather than panic or accept unknown state.
            last_stat = stat;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await;
    assert!(
        result.is_ok(),
        "{} remained partial while reaping: {result:?}; last stat={last_stat:?}",
        path.display(),
    );
}
fn clean(outcome: &s::RootOutcome) {
    assert!(outcome.errors.is_empty(), "{outcome:?}");
    assert_eq!(
        outcome.termination.cleanup,
        s::Cleanup::Confirmed,
        "{outcome:?}"
    );
}
fn owner_path(owner: &JobOwner) -> PathBuf {
    let marker: serde_json::Value =
        serde_json::from_slice(&fs::read(owner.directory().join("cgroup-owner.json")).unwrap())
            .unwrap();
    PathBuf::from(
        cpforge::report::wire::decode_native(&serde_json::to_vec(&marker["owner_path"]).unwrap())
            .unwrap(),
    )
}

// The driver itself is the sole process placed by CI. Initialize once, then
// launch each fault case in a new delegated child node, with no root privileges.
#[test]
fn delegated_cgroup_suite() {
    if !enabled() {
        return;
    }
    run_test(move || async move {
        assert_ne!(
            unsafe { libc::geteuid() },
            0,
            "the delegated suite must run as runner"
        );
        let f = Fixture::new();
        let owner = f.owner("driver");
        let base = own_path();
        for name in ["memory.max", "memory.oom.group"] {
            let path = base.join(name);
            assert_eq!(fs::metadata(&path).unwrap().uid(), 0);
            assert_eq!(
                OpenOptions::new()
                    .write(true)
                    .open(&path)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::PermissionDenied,
                "CI must leave manager-owned settings at {path:?}"
            );
        }
        for name in ["cgroup.procs", "cgroup.subtree_control"] {
            drop(
                OpenOptions::new()
                    .write(true)
                    .open(base.join(name))
                    .unwrap(),
            );
        }
        let controllers = fs::read_to_string(base.join("cgroup.subtree_control")).unwrap();
        let capabilities = s::capabilities();
        assert!(
            capabilities
                .limits
                .iter()
                .any(|c| c.kind == s::LimitKind::CgroupMemory && c.probe.is_ok())
        );
        assert!(
            capabilities
                .limits
                .iter()
                .any(|c| c.kind == s::LimitKind::CgroupPids && c.probe.is_ok())
        );
        assert!(
            capabilities
                .metrics
                .iter()
                .any(|c| c.kind == s::MetricKind::PeakMemory && c.probe.is_ok())
        );
        assert_eq!(
            controllers,
            fs::read_to_string(base.join("cgroup.subtree_control")).unwrap()
        );
        assert!(!base.join(format!("cpf-{}", std::process::id())).exists());
        let before = fs::read_to_string("/proc/self/cgroup").unwrap();
        let first = run(program(&f, "identity"), &options(&owner)).await;
        clean(&first);
        assert_eq!(first.limits[0].installed, Some(LIMIT));
        assert_eq!(peak(&first).completeness, s::Completeness::Final);
        assert!(peak(&first).value.is_some());
        assert_eq!(peak(&first).reason, None);
        let group = owner_path(&owner);
        let first_leaf = fs::read_to_string(f.path(&["signal"])).unwrap();
        assert_eq!(Path::new(&first_leaf).parent(), Some(group.as_path()));
        assert_eq!(
            fs::read_to_string(group.join("cgroup.procs"))
                .unwrap()
                .trim(),
            ""
        );
        assert_eq!(
            fs::read_to_string(group.parent().unwrap().join("cgroup.procs"))
                .unwrap()
                .trim(),
            ""
        );
        assert_eq!(
            fs::read_to_string(group.join("supervisor").join("cgroup.procs"))
                .unwrap()
                .trim(),
            std::process::id().to_string()
        );
        assert_ne!(before, fs::read_to_string("/proc/self/cgroup").unwrap());
        let mut ordinary = program(&f, "identity");
        ordinary.limits.clear();
        let second = run(ordinary, &options(&owner)).await;
        clean(&second);
        assert_eq!(peak(&second).completeness, s::Completeness::Final);
        assert!(peak(&second).value.is_some());
        assert_eq!(peak(&second).reason, None);
        assert_ne!(first_leaf, fs::read_to_string(f.path(&["signal"])).unwrap());
        until(|| !Path::new(&first_leaf).exists()).await;
        // Later planning must use the original delegation, not supervisor/.
        assert!(
            s::capabilities()
                .limits
                .iter()
                .any(|c| c.kind == s::LimitKind::CgroupMemory && c.probe.is_ok())
        );
        // The driver's memory-only run enabled only memory. Its child cases
        // need pids propagated through both empty internal nodes as well.
        for node in [&base, &group] {
            fs::write(node.join("cgroup.subtree_control"), "+memory +pids").unwrap();
            let controllers = fs::read_to_string(node.join("cgroup.subtree_control")).unwrap();
            for required in ["memory", "pids"] {
                assert!(
                    controllers
                        .split_whitespace()
                        .any(|value| value == required)
                );
            }
        }
        for (index, (case, fault)) in [
            ("pids_forks", ""),
            ("pids_threads", ""),
            ("pids_combined", ""),
            ("pids_forks", "probe_missing_memory"),
            ("pids_forks", "probe_missing_events"),
            ("pids_forks", "enable_memory"),
            ("pids_forks", "oom_group_write"),
            ("pids_forks", "readback"),
            ("pids_forks", "install_missing_events"),
            ("optional_then_pids", "probe_missing_memory"),
            ("optional_then_pids", "probe_missing_events"),
            ("optional_then_pids", "enable_memory"),
            ("pids_then_optional", "probe_missing_memory"),
            ("pids_then_optional", "probe_missing_events"),
            ("pids_then_optional", "enable_memory"),
            ("pids_memory_required", "enable_memory"),
            ("pids_memory_required", "enable_pids"),
            ("pids_memory_required", "oom_group_write"),
            ("pids_memory_required", "readback"),
            ("pids_memory_required", "install_missing_events"),
            ("pids_required_failure", "enable_pids"),
            ("pids_required_failure", "pids_max_write"),
            ("pids_required_failure", "pids_readback"),
            ("pids_refused", "probe_missing_pids"),
            ("peak", ""),
            ("limits", ""),
            ("limits", "swap_absent"),
            ("outer", ""),
            ("install", "swap_fail"),
            ("install", "migrate"),
            ("install", "owner_open"),
            ("install", "enable"),
            ("install", "leaf"),
            ("install", "leaf_open"),
            ("install", "readback"),
            ("install", "install_missing_events"),
            ("optional", "migrate"),
            ("optional", "owner_open"),
            ("optional", "enable"),
            ("optional", "leaf"),
            ("optional", "leaf_open"),
            ("optional", "readback"),
            ("optional", "install_missing_events"),
            ("placement", "placement"),
            ("placement", "short_placement"),
            ("optional_placement", "placement"),
            ("optional_placement", "short_placement"),
            ("accounting", "missing_peak"),
            ("accounting", "unreadable_peak"),
            ("events", "missing_events"),
            ("events", "unreadable_events"),
            ("counter_policy", "events_kill_only"),
            ("counter_policy", "events_oom_only"),
            ("counter_policy", "events_zero"),
            ("incomplete", "no_kill,no_kill_effect"),
            (
                "transfer",
                "cleanup_reap_timeout,partial_peak,events_kill_only",
            ),
            (
                "transfer",
                "cleanup_reap_timeout,partial_peak,events_kill_only,no_kill",
            ),
            ("session_stopped", ""),
            ("oom", ""),
            ("playback_oom", ""),
            ("stopped", ""),
            ("escape", ""),
            ("escape", "no_kill"),
            ("cancel_escape", ""),
            ("cancel_escape", "no_kill"),
            ("session_solution", ""),
            ("session_judge", ""),
            ("session_solution_direct", ""),
            ("session_judge_direct", ""),
            ("session_evidence", "events_kill_only"),
            ("session_evidence", "events_oom_only"),
            ("session_evidence", "events_zero"),
            ("session_evidence", "missing_events"),
            ("session_evidence", "unreadable_events"),
            ("session_evidence", "no_owner"),
            ("fallback", "probe_no_v2"),
            ("fallback", "probe_read_only"),
            ("fallback", "probe_missing_memory"),
            ("fallback", "probe_missing_events"),
            ("read_only", ""),
            ("missing_memory", ""),
            ("recovery", ""),
        ]
        .into_iter()
        .enumerate()
        {
            let node = group.join(format!("case-{index}"));
            fs::create_dir(&node).unwrap();
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "isolated_cgroup_case",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env("CPF_CGROUP_CASE", case)
                .env("CPF_STORAGE_CGROUP_FAULT", fault);
            let launcher = if case == "missing_memory" {
                let launcher = node.join("launcher");
                fs::create_dir(&launcher).unwrap();
                launcher
            } else {
                node.clone()
            };
            place(&mut command, &launcher);
            let status = bounded_status(&mut command, &node);
            assert!(
                status.success(),
                "case {case}, fault {fault:?}, observed status {status}"
            );
            remove_tree(&node);
        }
        let mut shared = Command::new(std::env::current_exe().unwrap());
        shared
            .args([
                "--exact",
                "isolated_cgroup_case",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("CPF_CGROUP_CASE", "shared")
            .env("CPF_STORAGE_CGROUP_FAULT", "");
        assert!(bounded_status(&mut shared, &group).success());
        cli_cases(&f, &group);
        judge_limit_cli_cases(&f, &group);
    });
}

fn place(command: &mut Command, node: &Path) {
    let file = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_CLOEXEC)
        .open(node.join("cgroup.procs"))
        .unwrap();
    // Move a dedicated child before exec; the driver/runner is never moved here.
    unsafe {
        command.pre_exec(move || {
            loop {
                let count = libc::write(file.as_raw_fd(), b"0".as_ptr().cast(), 1);
                if count == 1 {
                    return Ok(());
                }
                let error = if count >= 0 {
                    io::Error::from_raw_os_error(libc::EIO)
                } else {
                    io::Error::last_os_error()
                };
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        });
    }
}
fn bounded_status(command: &mut Command, node: &Path) -> ExitStatus {
    // Shared and recovery probes can pass an ancestor of the driver. A
    // watchdog must never kill that whole subtree, including its own process.
    let kill_subtree = !own_path().starts_with(node);
    let mut child = command.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() >= deadline {
            if kill_subtree {
                let _ = fs::write(node.join("cgroup.kill"), "1");
            }
            let _ = child.kill();
            let _ = child.wait();
            panic!("cgroup subprocess watchdog: {command:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn remove_tree(node: &Path) {
    if !fs::read_to_string(node.join("cgroup.events"))
        .unwrap()
        .lines()
        .any(|line| line == "populated 0")
    {
        fs::write(node.join("cgroup.kill"), "1").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !fs::read_to_string(node.join("cgroup.events"))
            .unwrap()
            .lines()
            .any(|line| line == "populated 0")
        {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(
        fs::read_to_string(node.join("cgroup.events"))
            .unwrap()
            .lines()
            .any(|line| line == "populated 0")
    );
    for entry in fs::read_dir(node).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            remove_tree(&entry.path());
        }
    }
    fs::remove_dir(node).unwrap();
}

#[test]
fn isolated_cgroup_case() {
    let Ok(case) = std::env::var("CPF_CGROUP_CASE") else {
        eprintln!("skipped: isolated cgroup cases are launched by delegated_cgroup_suite");
        return;
    };
    if !enabled() {
        return;
    }
    run_test(move || async move {
        let f = Fixture::new();
        let owner = f.owner("case");
        let opts = options(&owner);
        let fault = std::env::var("CPF_STORAGE_CGROUP_FAULT").unwrap_or_default();
        match case.as_str() {
            "optional_then_pids" | "pids_then_optional" => {
                let before = fs::read_to_string("/proc/self/cgroup").unwrap();
                let phases = if case == "optional_then_pids" {
                    ["optional", "pids", "optional", "memory", "pids"]
                } else {
                    ["pids", "optional", "memory", "pids", "optional"]
                };
                let expected_reason = if fault == "probe_missing_memory" {
                    "not_delegated"
                } else if fault == "probe_missing_events" {
                    "interface_unavailable"
                } else {
                    "accounting_failed"
                };
                let mut saved_migration = None;
                let mut saved_marker = None;
                for phase in phases {
                    let mut spec = program(
                        &f,
                        if phase == "pids" {
                            "pids_identity"
                        } else {
                            "exit"
                        },
                    );
                    spec.limits = match phase {
                        "pids" => vec![s::LocalLimit::CgroupPids { tasks: 4 }],
                        "memory" => vec![s::LocalLimit::CgroupMemory { bytes: LIMIT }],
                        _ => Vec::new(),
                    };
                    if phase == "memory" {
                        let creator = s::Creator::start().unwrap();
                        let result = s::create_root(
                            &creator,
                            spec,
                            s::admit().unwrap(),
                            &opts,
                            &s::CancelToken::new(),
                        )
                        .await;
                        assert!(
                            matches!(
                                result,
                                Err(s::CreationError::NotStarted(s::NotStarted::Limit(_)))
                            ),
                            "{result:?}"
                        );
                    } else {
                        let outcome = Box::new(run(spec, &opts).await);
                        clean(&outcome);
                        assert_eq!(class(&outcome), RunClass::ExitedZero, "{outcome:?}");
                        assert_eq!(peak(&outcome).value, None);
                        assert_eq!(peak(&outcome).reason.as_deref(), Some(expected_reason));
                        assert!(!outcome.notes.iter().any(|note| matches!(
                            note,
                            s::Note::OomKillObserved { .. }
                                | s::Note::MemoryEventsUnavailable
                                | s::Note::MemoryEventsUnreadable
                        )));
                        if phase == "pids" {
                            assert_eq!(outcome.limits[0].installed, Some(4));
                            // The child also reads pids.max in its own leaf before exiting.
                            let leaf =
                                PathBuf::from(fs::read_to_string(f.path(&["signal"])).unwrap());
                            assert_eq!(leaf.parent(), Some(owner_path(&owner).as_path()));
                        } else {
                            assert!(outcome.limits.is_empty());
                        }
                    }
                    let migration = fs::read_to_string("/proc/self/cgroup").unwrap();
                    assert_ne!(migration, before);
                    if let Some(saved) = &saved_migration {
                        assert_eq!(&migration, saved, "supervisor migrated again");
                    } else {
                        saved_migration = Some(migration);
                    }
                    let marker = fs::read(owner.directory().join("cgroup-owner.json")).unwrap();
                    if let Some(saved) = &saved_marker {
                        assert_eq!(&marker, saved, "owner marker was replaced");
                    } else {
                        saved_marker = Some(marker);
                    }
                    let group = owner_path(&owner);
                    assert_eq!(
                        fs::read_to_string(group.join("supervisor").join("cgroup.procs"))
                            .unwrap()
                            .trim(),
                        std::process::id().to_string()
                    );
                }
            }
            "pids_forks"
            | "pids_threads"
            | "pids_memory_required"
            | "pids_combined"
            | "pids_required_failure" => {
                let mut spec = program(&f, "exit");
                spec.program = std::env::current_exe().unwrap();
                spec.args = vec![
                    "--exact".into(),
                    "pids_fixture_entry".into(),
                    "--nocapture".into(),
                    "--test-threads=1".into(),
                ];
                spec.env.push((
                    "CPF_PIDS_FIXTURE".into(),
                    if case == "pids_threads" {
                        "threads"
                    } else {
                        "forks"
                    }
                    .into(),
                ));
                spec.limits = vec![s::LocalLimit::CgroupPids { tasks: 4 }];
                if case == "pids_combined" {
                    spec.limits.extend([
                        s::LocalLimit::CgroupMemory { bytes: LIMIT },
                        s::LocalLimit::AddressSpace { bytes: 512 << 20 },
                        s::LocalLimit::CpuTime { seconds: 2 },
                    ]);
                }
                if case == "pids_memory_required" {
                    spec.limits
                        .push(s::LocalLimit::CgroupMemory { bytes: LIMIT });
                }
                if matches!(
                    case.as_str(),
                    "pids_memory_required" | "pids_required_failure"
                ) {
                    let creator = s::Creator::start().unwrap();
                    assert!(matches!(
                        s::create_root(
                            &creator,
                            spec,
                            s::admit().unwrap(),
                            &opts,
                            &s::CancelToken::new()
                        )
                        .await,
                        Err(s::CreationError::NotStarted(s::NotStarted::Limit(_)))
                    ));
                } else {
                    let outcome = run(spec, &opts).await;
                    clean(&outcome);
                    assert_eq!(class(&outcome), RunClass::ExitedZero, "{outcome:?}");
                    assert_eq!(
                        outcome.limits.len(),
                        if case == "pids_combined" { 4 } else { 1 }
                    );
                    assert_eq!(outcome.limits[0].installed, Some(4));
                    assert!(
                        outcome.notes.iter().any(
                            |note| matches!(note, s::Note::PidsLimitHit { count, .. } if *count > 0)
                        ),
                        "{outcome:?}"
                    );
                    if !fault.is_empty() {
                        assert!(peak(&outcome).value.is_none());
                        assert!(peak(&outcome).reason.is_some());
                        if fault == "probe_missing_memory" {
                            assert_eq!(peak(&outcome).reason.as_deref(), Some("not_delegated"));
                        }
                        assert!(!outcome.notes.iter().any(|note| matches!(
                            note,
                            s::Note::OomKillObserved { .. }
                                | s::Note::MemoryEventsUnavailable
                                | s::Note::MemoryEventsUnreadable
                        )));
                    }
                }
            }
            "pids_refused" => {
                let before = fs::read_to_string("/proc/self/cgroup").unwrap();
                assert!(
                    s::capabilities()
                        .limits
                        .iter()
                        .any(|c| c.kind == s::LimitKind::CgroupPids && c.probe.is_err())
                );
                assert_eq!(before, fs::read_to_string("/proc/self/cgroup").unwrap());
                assert!(
                    !own_path()
                        .join(format!("cpf-{}", std::process::id()))
                        .exists()
                );
            }
            "peak" => {
                let mut spec = program(&f, "peak");
                spec.limits.clear();
                let outcome = run(spec, &opts).await;
                clean(&outcome);
                let metric = peak(&outcome);
                assert_eq!(metric.completeness, s::Completeness::Final);
                assert_eq!(metric.reason, None);
                assert!(metric.value.unwrap() >= 64 << 20);
                let rss = outcome
                    .measurements
                    .iter()
                    .find(|m| m.kind == s::MetricKind::PeakRss)
                    .unwrap()
                    .value
                    .unwrap();
                assert!(metric.value.unwrap() > rss + (16 << 20), "{outcome:?}");
            }
            "limits" => {
                let swap_available = own_path().join("memory.swap.max").exists();
                let mut spec = program(&f, "exit");
                spec.limits = vec![
                    s::LocalLimit::CgroupMemory { bytes: LIMIT + 1 },
                    s::LocalLimit::AddressSpace { bytes: 512 << 20 },
                ];
                let outcome = run(spec, &opts).await;
                clean(&outcome);
                let limit = &outcome.limits[0];
                let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64;
                assert_eq!(limit.normalised, LIMIT + page);
                assert_eq!(limit.installed, Some(LIMIT + page));
                assert_eq!(limit.outer, s::OuterRestriction::Unknown);
                assert!(outcome.limits.iter().any(|limit| matches!(
                    limit.configured,
                    s::LocalLimit::AddressSpace { .. }
                ) && limit.installed == Some(512 << 20)));
                assert_eq!(
                    limit.swap,
                    Some(if fault == "swap_absent" || !swap_available {
                        s::SwapLimit::NotLimited
                    } else {
                        s::SwapLimit::Zero
                    })
                );
            }
            "outer" => {
                fs::write(own_path().join("memory.max"), (128_u64 << 20).to_string()).unwrap();
                let mut spec = program(&f, "exit");
                spec.limits = vec![s::LocalLimit::CgroupMemory { bytes: 256 << 20 }];
                let outcome = run(spec, &opts).await;
                clean(&outcome);
                assert_eq!(outcome.limits[0].installed, Some(256 << 20));
                assert_eq!(outcome.limits[0].outer, s::OuterRestriction::Unknown);
            }
            "install" | "placement" | "optional_placement" => {
                let creator = s::Creator::start().unwrap();
                let mut spec = program(&f, "identity");
                if case == "optional_placement" {
                    spec.limits.clear();
                }
                let result = s::create_root(
                    &creator,
                    spec,
                    s::admit().unwrap(),
                    &opts,
                    &s::CancelToken::new(),
                )
                .await;
                let expected = if fault == "short_placement" {
                    libc::EIO
                } else if fault == "install_missing_events" {
                    libc::ENOENT
                } else if fault == "readback" {
                    libc::EIO
                } else {
                    libc::EPERM
                };
                assert!(
                    matches!(result, Err(s::CreationError::NotStarted(s::NotStarted::Limit(errno))) if errno == expected),
                    "{result:?}"
                );
                assert!(
                    !f.path(&["signal"]).exists(),
                    "user code ran after failed installation"
                );
            }
            "optional" => {
                let mut spec = program(&f, "exit");
                spec.limits.clear();
                let outcome = run(spec, &opts).await;
                assert_eq!(outcome.status, s::Termination::Exited { code: 0 });
                assert_eq!(peak(&outcome).value, None);
                assert_eq!(
                    peak(&outcome).reason.as_deref(),
                    Some(if fault == "install_missing_events" {
                        "interface_unavailable"
                    } else {
                        "accounting_failed"
                    })
                );
                assert!(outcome.notes.iter().all(|note| !matches!(
                    note,
                    s::Note::OomKillObserved { .. }
                        | s::Note::MemoryEventsUnavailable
                        | s::Note::MemoryEventsUnreadable
                )));
            }
            "accounting" => {
                let outcome = run(program(&f, "exit"), &opts).await;
                clean(&outcome);
                assert_eq!(peak(&outcome).value, None);
                assert_eq!(
                    peak(&outcome).reason.as_deref(),
                    Some(if fault == "missing_peak" {
                        "interface_unavailable"
                    } else {
                        "accounting_failed"
                    })
                );
                assert_eq!(class(&outcome), RunClass::ExitedZero);
            }
            "events" => {
                let outcome = run(program(&f, "child_oom"), &opts).await;
                clean(&outcome);
                assert_eq!(class(&outcome), RunClass::ExitedZero);
                assert!(outcome.notes.contains(&if fault == "missing_events" {
                    s::Note::MemoryEventsUnavailable
                } else {
                    s::Note::MemoryEventsUnreadable
                }));
            }
            "counter_policy" => {
                let outcome = run(program(&f, "exit"), &opts).await;
                clean(&outcome);
                assert_eq!(class(&outcome), RunClass::ExitedZero);
                let notes = outcome
                    .notes
                    .iter()
                    .any(|note| matches!(note, s::Note::OomKillObserved { .. }));
                assert_eq!(notes, fault == "events_kill_only");
            }
            "incomplete" => {
                let outcome = run(program(&f, "escape"), &opts).await;
                assert!(
                    matches!(outcome.termination.cleanup, s::Cleanup::Incomplete { survivors } if survivors > 0)
                );
                assert_eq!(peak(&outcome).completeness, s::Completeness::Partial);
                assert_eq!(
                    peak(&outcome).reason.as_deref(),
                    Some("cleanup_not_confirmed")
                );
                assert!(matches!(class(&outcome), RunClass::Infrastructure { .. }));
            }
            "transfer" => {
                let creator = s::Creator::start().unwrap();
                let root = s::create_root(
                    &creator,
                    program(&f, "identity"),
                    s::admit().unwrap(),
                    &opts,
                    &s::CancelToken::new(),
                )
                .await
                .unwrap();
                let ticket = root.ticket();
                let logical = s::wait_root(
                    root,
                    s::RunControls {
                        wall_deadline: Duration::from_secs(10),
                        cancel: s::CancelToken::new(),
                        events: None,
                    },
                )
                .await;
                assert_eq!(logical.status, s::Termination::Unknown);
                assert!(logical.errors.contains(&s::SupervisorError::ReapTimeout));
                assert!(logical.notes.contains(&s::Note::Transferred));
                assert_eq!(
                    logical.termination.cleanup,
                    s::Cleanup::Unverified {
                        reason: s::UnverifiedReason::ReapDeadline,
                    }
                );
                let partial = peak(&logical).clone();
                assert_eq!(partial.value, Some(1));
                assert_eq!(partial.completeness, s::Completeness::Partial);
                assert_eq!(partial.reason.as_deref(), Some("cleanup_not_confirmed"));
                let evidence = s::Note::OomKillObserved { count: 1, oom: 0 };
                assert!(logical.notes.contains(&evidence));

                let physical = tokio::time::timeout(Duration::from_secs(10), ticket.outcome())
                    .await
                    .expect("transferred root did not finish")
                    .unwrap();
                assert_eq!(physical.status, s::Termination::Exited { code: 0 });
                assert_eq!(physical.termination.cleanup, s::Cleanup::Confirmed);
                assert_eq!(peak(&physical).completeness, s::Completeness::Final);
                assert!(peak(&physical).value.unwrap() > partial.value.unwrap());
                assert_eq!(peak(&physical).reason, None);
                assert_eq!(physical.timing.exit_observed, logical.timing.exit_observed);
                assert_eq!(physical.notes, logical.notes);
                assert!(physical.notes.contains(&evidence));
                assert_eq!(physical.stop_trigger, logical.stop_trigger);
                assert_eq!(physical.violations, logical.violations);
                if fault.split(',').any(|part| part == "no_kill") {
                    assert!(logical.termination.attempts.iter().any(|attempt| {
                        attempt.method == "cgroup_recursive_kill"
                            && attempt.result == Err(libc::ETIMEDOUT)
                    }));
                    assert!(physical.termination.attempts.iter().any(|attempt| {
                        attempt.method == "cgroup_recursive_kill" && attempt.result.is_ok()
                    }));
                }
                let leaf = fs::read_to_string(f.path(&["signal"])).unwrap();
                // A final peak must have been read while the leaf still existed.
                until(|| !Path::new(&leaf).exists()).await;
                assert_eq!(peak(&logical), &partial);
                assert_eq!(logical.status, s::Termination::Unknown);
                assert_eq!(
                    logical.termination.cleanup,
                    s::Cleanup::Unverified {
                        reason: s::UnverifiedReason::ReapDeadline,
                    }
                );
            }
            "session_stopped" => {
                let mut spec = c::SessionSpec::new(
                    program(&f, "oom_then_hold"),
                    program(&f, "hold"),
                    Duration::from_secs(10),
                );
                spec.creator = Some(Arc::new(s::Creator::start().unwrap()));
                spec.owner = Some(owner.clone());
                let cancel = spec.cancel.clone();
                let running = tokio::spawn(c::run_session(spec));
                until(|| f.path(&["signal"]).exists()).await;
                cancel.cancel();
                let outcome = running.await.unwrap();
                assert!(
                    outcome.record.events().iter().any(|e| matches!(
                        e.fact,
                        c::Fact::RootExited {
                            role: c::Role::S,
                            provenance: c::Provenance::Stopped(_),
                            memory_limit: true,
                            cpu_limit: None,
                            ..
                        }
                    )),
                    "{outcome:?}"
                );
                assert!(
                    !outcome.record.events().iter().any(|event| matches!(
                        event.fact,
                        c::Fact::StopRequested {
                            cause: c::StopCause::Teardown(c::Teardown::PeerDecided),
                            ..
                        }
                    )),
                    "stopped memory evidence is not decisive: {outcome:?}"
                );
            }
            "oom" => {
                let outcome = run(program(&f, "child_oom"), &opts).await;
                clean(&outcome);
                assert_eq!(outcome.status, s::Termination::Exited { code: 0 });
                assert_eq!(class(&outcome), RunClass::MemoryLimit);
                assert!(outcome.notes.iter().any(|note| matches!(note, s::Note::OomKillObserved { count, oom } if *count > 0 && *oom > 0)));
            }
            "playback_oom" => playback_oom(&f, &owner).await,
            "stopped" => {
                let creator = s::Creator::start().unwrap();
                let cancel = s::CancelToken::new();
                let root = s::create_root(
                    &creator,
                    program(&f, "oom_then_hold"),
                    s::admit().unwrap(),
                    &opts,
                    &cancel,
                )
                .await
                .unwrap();
                until(|| f.path(&["signal"]).exists()).await;
                cancel.cancel();
                let outcome = s::wait_root(
                    root,
                    s::RunControls {
                        wall_deadline: Duration::from_secs(10),
                        cancel,
                        events: None,
                    },
                )
                .await;
                clean(&outcome);
                assert_eq!(outcome.stop_trigger, Some(s::StopTrigger::Cancelled));
                assert!(RunInput::from_root(&outcome, false, [s::Exceed::Discard; 2]).memory_limit);
                assert_eq!(class(&outcome), RunClass::Cancelled);
            }
            "cancel_escape" => {
                let creator = s::Creator::start().unwrap();
                let cancel = s::CancelToken::new();
                let root = s::create_root(
                    &creator,
                    program(&f, "escape_hold"),
                    s::admit().unwrap(),
                    &opts,
                    &cancel,
                )
                .await
                .unwrap();
                until(|| f.path(&["signal"]).exists()).await;
                cancel.cancel();
                let outcome = s::wait_root(
                    root,
                    s::RunControls {
                        wall_deadline: Duration::from_secs(10),
                        cancel,
                        events: None,
                    },
                )
                .await;
                clean(&outcome);
                assert_eq!(class(&outcome), RunClass::Cancelled);
                let pid = fs::read_to_string(f.path(&["signal"])).unwrap();
                assert_process_gone(&pid).await;
            }
            "escape" => {
                let has_kill = own_path().join("cgroup.kill").exists();
                let outcome = run(program(&f, "escape"), &opts).await;
                clean(&outcome);
                assert_eq!(outcome.status, s::Termination::Exited { code: 0 });
                let pid = fs::read_to_string(f.path(&["signal"])).unwrap();
                assert_process_gone(&pid).await;
                let method = if fault == "no_kill" || !has_kill {
                    "cgroup_recursive_kill"
                } else {
                    "cgroup_kill"
                };
                assert!(
                    outcome
                        .termination
                        .attempts
                        .iter()
                        .any(|a| a.method == method && a.result.is_ok())
                );
                if method == "cgroup_recursive_kill" {
                    assert_eq!(
                        outcome
                            .termination
                            .attempts
                            .iter()
                            .filter(|a| a.method == method)
                            .count(),
                        1
                    );
                }
            }
            "session_evidence" => {
                let mut solution = program(&f, "exit");
                let mut interactor = program(&f, "hold");
                if fault == "no_owner" {
                    solution.limits.clear();
                    interactor.limits.clear();
                }
                let mut spec = c::SessionSpec::new(solution, interactor, Duration::from_secs(10));
                spec.creator = Some(Arc::new(s::Creator::start().unwrap()));
                spec.owner = (fault != "no_owner").then(|| owner.clone());
                let outcome = Box::new(c::run_session(spec).await);
                assert!(
                    outcome.record.events().iter().any(|event| matches!(
                        event.fact,
                        c::Fact::RootExited {
                            role: c::Role::S,
                            memory_limit: false,
                            cpu_limit: None,
                            provenance: c::Provenance::Natural,
                            status: s::Termination::Exited { code: 0 }
                        }
                    )),
                    "{outcome:?}"
                );
                assert!(
                    !outcome.record.events().iter().any(|event| matches!(
                        event.fact,
                        c::Fact::StopRequested {
                            cause: c::StopCause::Teardown(c::Teardown::PeerDecided),
                            ..
                        }
                    )),
                    "missing memory evidence must not decide peer teardown: {outcome:?}"
                );
                let c::RunRecord::Started(root) = &outcome.solution else {
                    panic!("solution did not start: {outcome:?}");
                };
                assert!(!r::RunInput::from_root(root, false, [s::Exceed::Discard; 2]).memory_limit);
                match fault.as_str() {
                    "missing_events" => {
                        assert!(root.notes.contains(&s::Note::MemoryEventsUnavailable))
                    }
                    "unreadable_events" => {
                        assert!(root.notes.contains(&s::Note::MemoryEventsUnreadable))
                    }
                    "no_owner" => assert!(root.notes.iter().all(|note| !matches!(
                        note,
                        s::Note::OomKillObserved { .. }
                            | s::Note::MemoryEventsUnavailable
                            | s::Note::MemoryEventsUnreadable
                    ))),
                    _ => assert_eq!(
                        root.notes
                            .iter()
                            .any(|note| matches!(note, s::Note::OomKillObserved { .. })),
                        fault == "events_kill_only"
                    ),
                }
            }
            "session_solution"
            | "session_judge"
            | "session_solution_direct"
            | "session_judge_direct" => {
                session_case(
                    &f,
                    &owner,
                    case.starts_with("session_judge"),
                    case.ends_with("_direct"),
                )
                .await
            }
            "shared" | "read_only" | "missing_memory" => {
                let base = own_path();
                let permissions = fs::metadata(&base).unwrap().permissions();
                if case == "read_only" {
                    fs::set_permissions(&base, fs::Permissions::from_mode(0o555)).unwrap();
                }
                if case == "missing_memory" {
                    assert!(
                        !fs::read_to_string(base.join("cgroup.controllers"))
                            .unwrap()
                            .split_whitespace()
                            .any(|c| c == "memory")
                    );
                }
                let controls = fs::read_to_string(base.join("cgroup.subtree_control")).unwrap();
                assert!(
                    s::capabilities()
                        .limits
                        .iter()
                        .any(|c| c.kind == s::LimitKind::CgroupMemory && c.probe.is_err())
                );
                let mut spec = program(&f, "exit");
                spec.limits = vec![s::LocalLimit::AddressSpace { bytes: 256 << 20 }];
                let outcome = run(spec, &opts).await;
                assert_eq!(outcome.limits[0].installed, Some(256 << 20));
                assert_eq!(peak(&outcome).reason.as_deref(), Some("not_delegated"));
                assert_eq!(
                    controls,
                    fs::read_to_string(base.join("cgroup.subtree_control")).unwrap()
                );
                assert_eq!(
                    base.join(format!("cpf-{}", std::process::id())).exists(),
                    case == "missing_memory",
                    "only optional memory absence retains a migrated owner"
                );
                fs::set_permissions(&base, permissions).unwrap();
            }
            "fallback" => {
                assert!(
                    s::capabilities()
                        .limits
                        .iter()
                        .any(|c| c.kind == s::LimitKind::CgroupMemory && c.probe.is_err())
                );
                let mut spec = program(&f, "exit");
                spec.limits.clear();
                let outcome = run(spec, &opts).await;
                assert_eq!(outcome.status, s::Termination::Exited { code: 0 });
                assert_eq!(
                    peak(&outcome).reason.as_deref(),
                    Some(if fault == "probe_missing_events" {
                        "interface_unavailable"
                    } else {
                        "not_delegated"
                    })
                );
                assert_eq!(
                    owner.directory().join("cgroup-owner.json").exists(),
                    matches!(
                        fault.as_str(),
                        "probe_missing_memory" | "probe_missing_events"
                    ),
                    "memory-only probe failures retain ownership for later pids runs"
                );
            }
            "recovery" => recovery_case(&f, &owner).await,
            _ => panic!("unknown cgroup case: {case}"),
        }
        if fault == "leaf_open" {
            let group = owner_path(&owner);
            until(|| {
                !fs::read_dir(&group).unwrap().any(|entry| {
                    entry
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with("run-")
                })
            })
            .await;
        }
        until(|| {
            let counters = s::debug_counters();
            counters.slots_in_use == 0 && counters.service_pending == 0
        })
        .await;
    });
}

async fn playback_oom(f: &Fixture, owner: &JobOwner) {
    use c::playback::{Evidence, Outcome, PlaybackSpec, VerifiedTranscript, run_playback};
    let creator = Arc::new(s::Creator::start().unwrap());
    let source_program = || {
        let mut spec = program(f, "exit");
        spec.limits.clear();
        spec
    };
    let mut source_spec =
        c::SessionSpec::new(source_program(), source_program(), Duration::from_secs(30));
    source_spec.creator = Some(creator.clone());
    // cgroup preparation is attempted once per process; an ownerless first
    // attempt would leave the later playback without delegation.
    source_spec.owner = Some(owner.clone());
    source_spec.transcript = Some(f.path(&["source-transcript"]));
    let source_outcome = Box::new(c::run_session(source_spec).await);
    assert!(matches!(
        source_outcome.transcript.status,
        c::TranscriptStatus::Complete
    ));
    let source = Arc::new(
        VerifiedTranscript::open(&f.path(&["source-transcript"]), &Evidence::default()).unwrap(),
    );
    let budget = Arc::new(cpforge::storage::budget::JobBudget::new(128 << 20));
    let mut playback_program = program(f, "child_oom");
    let capture = s::StreamPolicy {
        sink: s::Sink::Memory,
        budget: 1024,
        on_exceed: s::Exceed::Discard,
        events: false,
    };
    playback_program.stdout = s::OutputSpec::Capture(capture.clone());
    playback_program.stderr = s::OutputSpec::Capture(capture);
    let outcome = run_playback(Box::new(PlaybackSpec {
        creator,
        program: playback_program,
        resources: c::SessionResources::new(owner.clone(), Arc::default()),
        owner: owner.clone(),
        budget: budget.clone(),
        source,
        eager: false,
        transcript: owner.directory().join("playback-transcript"),
        wall_deadline: Duration::from_secs(30),
        cancel: s::CancelToken::new(),
        events: None,
        spawn_options: options(owner),
        transcript_test: c::TranscriptTestOptions::default(),
    }))
    .await;
    let c::RunRecord::Started(root) = &outcome.execution else {
        panic!("{outcome:?}");
    };
    clean(root);
    assert_eq!(root.status, s::Termination::Exited { code: 0 });
    assert_eq!(class(root), RunClass::MemoryLimit);
    assert!(root.notes.iter().any(
        |note| matches!(note, s::Note::OomKillObserved { count, oom } if *count > 0 && *oom > 0)
    ));
    assert_eq!(outcome.diagnostic.unwrap().outcome, Outcome::Matched);
    until(|| budget.usage().reserved == 0).await;
}

async fn session_case(f: &Fixture, owner: &JobOwner, judge: bool, direct: bool) {
    let creator = Arc::new(s::Creator::start().unwrap());
    let mut spec = c::SessionSpec::new(
        program(f, if judge { "session_hold" } else { "session_oom" }),
        program(f, if judge { "session_oom" } else { "session_hold" }),
        Duration::from_secs(10),
    );
    spec.creator = Some(creator);
    spec.owner = Some(owner.clone());
    if direct {
        spec.mode = c::SessionMode::Direct;
    }
    let identities = [f.path(&["solution-leaf"]), f.path(&["interactor-leaf"])];
    spec.solution
        .args
        .extend(identities.iter().map(|path| path.as_os_str().to_owned()));
    spec.interactor.args.extend(
        identities
            .iter()
            .rev()
            .map(|path| path.as_os_str().to_owned()),
    );
    let outcome = Box::new(c::run_session(spec).await);
    let role = if judge { c::Role::I } else { c::Role::S };
    let peer = if judge { c::Role::S } else { c::Role::I };
    let index = outcome
        .record
        .events()
        .iter()
        .position(|event| {
            matches!(event.fact,
                c::Fact::RootExited {
                    role: exited,
                    provenance: c::Provenance::Natural,
                    memory_limit: true,
                    cpu_limit: None,
                    status: s::Termination::Exited { code: 0 },
                } if exited == role
            )
        })
        .unwrap_or_else(|| panic!("missing natural OOM exit for {role:?}: {outcome:?}"));
    let teardown = outcome
        .record
        .events()
        .iter()
        .position(|e| {
            matches!(
                e.fact,
                c::Fact::StopRequested {
                    role: stopped,
                    cause: c::StopCause::Teardown(c::Teardown::PeerDecided),
                } if stopped == peer
            )
        })
        .unwrap_or_else(|| panic!("missing peer teardown for {peer:?}: {outcome:?}"));
    assert!(index < teardown, "{outcome:?}");
    assert!(
        outcome
            .record
            .events()
            .iter()
            .any(|event| matches!(event.fact,
                c::Fact::RootExited {
                    role: exited,
                    provenance: c::Provenance::Stopped(seq),
                    memory_limit: false,
                    cpu_limit: None,
                    ..
                } if exited == peer && seq == outcome.record.events()[teardown].obs_seq
            )),
        "{outcome:?}"
    );
    assert!(
        !outcome
            .record
            .events()
            .iter()
            .any(|e| matches!(e.fact, c::Fact::AuthorityComplete { .. })),
        "{outcome:?}"
    );
    let group = owner_path(owner);
    let leaves = identities.map(|path| {
        PathBuf::from(fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!("missing session placement trace at {path:?}: {error}; {outcome:?}")
        }))
    });
    assert_ne!(
        leaves[0], leaves[1],
        "session roles shared a leaf: {outcome:?}"
    );
    for (run, leaf) in [&outcome.solution, &outcome.interactor]
        .into_iter()
        .zip(&leaves)
    {
        let c::RunRecord::Started(root) = run else {
            panic!("session role did not start: {outcome:?}");
        };
        clean(root);
        assert_eq!(
            root.limits.first().and_then(|limit| limit.installed),
            Some(LIMIT),
            "{outcome:?}"
        );
        assert_eq!(
            peak(root).completeness,
            s::Completeness::Final,
            "{outcome:?}"
        );
        assert_eq!(leaf.parent(), Some(group.as_path()), "{outcome:?}");
    }
    until(|| leaves.iter().all(|leaf| !leaf.exists())).await;
}

async fn recovery_case(f: &Fixture, owner: &JobOwner) {
    let base = own_path();
    let supervisor = base.join("recovery-supervisor");
    fs::create_dir(&supervisor).unwrap();
    fs::write(supervisor.join("cgroup.procs"), "0").unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args(["--exact", "crash_owner", "--nocapture", "--test-threads=1"])
        .env("CPF_CGROUP_RECOVERY_ROOT", &f.0)
        .env("CPF_STORAGE_CGROUP_FAULT", "remove_leaf");
    place(&mut child, &base);
    let status = bounded_status(&mut child, &base);
    assert_eq!(status.code(), Some(23));
    let stale = f.path(&["jobs", "stale", "cgroup-owner.json"]);
    let marker: serde_json::Value = serde_json::from_slice(&fs::read(&stale).unwrap()).unwrap();
    let path = PathBuf::from(
        r::wire::decode_native(&serde_json::to_vec(&marker["owner_path"]).unwrap()).unwrap(),
    );
    assert!(path.exists());
    assert!(
        path.join("run-1").exists(),
        "injected leaf-removal failure was not retained"
    );
    // A launcher can enter an internal node only with its controllers disabled.
    // Model that manager reset after the crashed process left the base empty.
    fs::write(path.join("cgroup.subtree_control"), "-memory").unwrap();
    fs::write(base.join("cgroup.subtree_control"), "-memory").unwrap();
    fs::write(base.join("cgroup.procs"), "0").unwrap();
    fs::remove_dir(supervisor).unwrap();
    let mut foreign = Vec::new();
    for (offset, variation) in [
        "uid",
        "mount",
        "mount_root",
        "live",
        "unmarked",
        "busy",
        "lease",
        "identity",
        "boot",
        "malformed",
        "oversize",
        "symlink",
        "fifo",
    ]
    .into_iter()
    .enumerate()
    {
        let pid = if variation == "live" {
            (unsafe { libc::getppid() }) as u32
        } else {
            4_000_000_000 + offset as u32
        };
        let node = base.join(format!("cpf-{pid}"));
        fs::create_dir(&node).unwrap();
        let job = f.owner(variation);
        if variation != "unmarked" {
            let mut record = marker.clone();
            record["pid"] = pid.into();
            record["owner_path"] =
                serde_json::from_slice(&r::wire::encode_native(node.as_os_str())).unwrap();
            match variation {
                "uid" => record["uid"] = (unsafe { libc::geteuid() } + 1).into(),
                "mount" => {
                    record["mount_id"] =
                        (record["mount_id"].as_str().unwrap().parse::<u64>().unwrap() + 1)
                            .to_string()
                            .into()
                }
                "mount_root" => {
                    record["mount_root"] = serde_json::json!({"utf8":"/different-mount-root"})
                }
                "live" => record["start_time_ticks"] = "0".into(),
                "identity" => record["start_time_ticks"] = "01".into(),
                "boot" => record["boot_id"] = "unknown".into(),
                _ => (),
            }
            let marker_path = job.directory().join("cgroup-owner.json");
            match variation {
                "malformed" => fs::write(&marker_path, b"{").unwrap(),
                "oversize" => fs::write(&marker_path, vec![b' '; 4097]).unwrap(),
                "symlink" => std::os::unix::fs::symlink(&stale, &marker_path).unwrap(),
                "fifo" => {
                    use std::os::unix::ffi::OsStrExt;
                    let path = std::ffi::CString::new(marker_path.as_os_str().as_bytes()).unwrap();
                    // SAFETY: path is NUL-terminated and mkfifo retains no pointer.
                    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
                }
                _ => fs::write(marker_path, serde_json::to_vec(&record).unwrap()).unwrap(),
            }
        }
        foreign.push((node, job, variation));
    }
    let busy = foreign
        .iter()
        .find(|(_, _, kind)| *kind == "busy")
        .unwrap()
        .0
        .clone();
    let mut command = Command::new("/bin/sleep");
    command.arg("30");
    place(&mut command, &busy);
    let mut busy_child = command.spawn().unwrap();
    // Release every lease except the explicit live-lease case before recovery.
    let keep_lease = foreign
        .iter()
        .find(|(_, _, kind)| *kind == "lease")
        .unwrap()
        .1
        .clone();
    let foreign: Vec<_> = foreign
        .into_iter()
        .map(|(node, job, kind)| {
            let marker = job.directory().join("cgroup-owner.json");
            drop(job);
            (node, marker, kind)
        })
        .collect();
    let old_boot_owner = f.owner("old-boot");
    let old_boot_pid = 3_999_999_999_u32;
    let old_boot_path = base.join(format!("cpf-{old_boot_pid}"));
    fs::create_dir(&old_boot_path).unwrap();
    let old_boot_marker = old_boot_owner.directory().join("cgroup-owner.json");
    let mut old_record = marker.clone();
    old_record["pid"] = old_boot_pid.into();
    old_record["owner_path"] =
        serde_json::from_slice(&r::wire::encode_native(old_boot_path.as_os_str())).unwrap();
    let mut old_boot = old_record["boot_id"].as_str().unwrap().to_owned();
    let replacement = if old_boot.starts_with('0') { "1" } else { "0" };
    old_boot.replace_range(..1, replacement);
    old_record["boot_id"] = old_boot.into();
    fs::write(&old_boot_marker, serde_json::to_vec(&old_record).unwrap()).unwrap();
    drop(old_boot_owner);
    let outcome = run(program(f, "exit"), &options(owner)).await;
    clean(&outcome);
    assert!(!path.exists(), "empty stale owned tree was not recovered");
    assert!(!stale.exists());
    assert!(!old_boot_path.exists());
    assert!(!old_boot_marker.exists());
    for (node, marker, kind) in &foreign {
        assert!(node.exists(), "foreign {kind} tree was removed");
        if *kind != "unmarked" {
            assert!(fs::symlink_metadata(marker).is_ok());
        }
    }
    busy_child.kill().unwrap();
    busy_child.wait().unwrap();
    drop(keep_lease);
}

fn own_path() -> PathBuf {
    let group = fs::read_to_string("/proc/self/cgroup")
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("0::").map(str::to_owned))
        .unwrap();
    for line in fs::read_to_string("/proc/self/mountinfo").unwrap().lines() {
        let Some((left, right)) = line.split_once(" - ") else {
            continue;
        };
        if right.split_whitespace().next() != Some("cgroup2") {
            continue;
        }
        let fields: Vec<_> = left.split_whitespace().collect();
        if let Ok(relative) = Path::new(&group).strip_prefix(fields[3]) {
            return relative
                .components()
                .fold(PathBuf::from(fields[4]), |path, part| path.join(part));
        }
    }
    panic!("no cgroup mount");
}

#[test]
fn crash_owner() {
    let Some(root) = std::env::var_os("CPF_CGROUP_RECOVERY_ROOT") else {
        return;
    };
    run_test(move || async move {
        let f = Fixture(PathBuf::from(root));
        let owner = f.owner("stale");
        let outcome = run(program(&f, "exit"), &options(&owner)).await;
        clean(&outcome);
        std::process::exit(23);
    });
}

fn cli_cases(f: &Fixture, group: &Path) {
    let mut sequence = 0;
    for role in ["solution", "interactor", "checker"] {
        for checking in ["interactor", "checker", "interactor+checker"] {
            if role == "checker" && checking == "interactor" {
                continue;
            }
            for profile in ["simple", "testlib"] {
                for unverified in [false, true] {
                    if role == "solution" && (profile == "simple" || unverified) {
                        continue;
                    }
                    sequence += 1;
                    let root = f.path(&[&format!("cli-{sequence}")]);
                    configure_cli(&root, role, checking, profile);
                    let node = group.join(format!("cli-{sequence}"));
                    fs::create_dir(&node).unwrap();
                    let mut command = cli(&root, &["test", "--json"]);
                    if unverified {
                        command.env(
                            "CPF_STORAGE_SESSION_FAULT",
                            if role == "interactor" {
                                "interactor_cleanup_unverified"
                            } else {
                                "checker_cleanup_unverified"
                            },
                        );
                    }
                    place(&mut command, &node);
                    let status = bounded_status(&mut command, &node);
                    let stdout = fs::read(root.join("stdout")).unwrap();
                    let stderr = fs::read(root.join("stderr")).unwrap();
                    assert_eq!(
                        status.code(),
                        Some(if role == "solution" { 1 } else { 5 }),
                        "{}",
                        String::from_utf8_lossy(&stderr)
                    );
                    let report = r::wire::read::read_json(&stdout).unwrap();
                    let test = &report["tests"][0];
                    assert_eq!(
                        test["verdict"]["kind"],
                        if role == "solution" {
                            "memory_limit"
                        } else {
                            "checker_failed"
                        },
                        "{report}"
                    );
                    let session = r::wire::read::read_session(&test["session"]).unwrap();
                    let memory_role = match role {
                        "solution" => c::Role::S,
                        "interactor" => c::Role::I,
                        _ => c::Role::Checker,
                    };
                    assert!(session.facts.iter().any(|e| matches!(e.fact, c::Fact::RootExited { role, memory_limit: true, provenance: c::Provenance::Natural, status: s::Termination::Exited { code: 0 }, .. } if role == memory_role)));
                    if role != "solution" {
                        assert!(session.facts.iter().any(|e| matches!(e.fact, c::Fact::ValidationDone { role, outcome: c::ValidationResult::NotRead } if role == memory_role)));
                        assert!(
                            !session
                                .facts
                                .iter()
                                .any(|e| matches!(e.fact, c::Fact::AuthorityComplete { .. }))
                        );
                        assert!(
                            !session
                                .facts
                                .iter()
                                .any(|e| matches!(e.fact, c::Fact::Infrastructure { .. }))
                        );
                        assert!(matches!(
                            session.verdict,
                            r::SessionVerdict::CheckerFailed {
                                class: r::JudgeFailClass::Crashed,
                                reason: r::JudgeReason::MemoryLimit,
                                ..
                            }
                        ));
                        if role == "interactor" {
                            assert!(!session.facts.iter().any(|e| matches!(
                                e.fact,
                                c::Fact::Started {
                                    role: c::Role::Checker
                                }
                            )));
                        }
                    }
                    let reduced = r::interactive::reduce(
                        &session.facts,
                        r::interactive::InteractiveAuthority {
                            checking: session.checking,
                            checker_profile: if profile == "simple" {
                                r::JudgeProfile::Simple
                            } else {
                                r::JudgeProfile::Testlib
                            },
                            early_reader_close: session.early_reader_close,
                        },
                        r::Scoring::PassFail,
                    );
                    assert_eq!(reduced.verdict, session.verdict);
                    assert_eq!(reduced.decided_by, session.decided_by);
                    remove_tree(&node);
                }
            }
        }
    }
    for fault in [
        "migrate",
        "enable",
        "leaf",
        "readback",
        "install_missing_events",
        "placement",
        "short_placement",
    ] {
        sequence += 1;
        let root = f.path(&[&format!("installation-{sequence}")]);
        configure_cli(&root, "solution", "interactor", "testlib");
        let node = group.join(format!("installation-{sequence}"));
        fs::create_dir(&node).unwrap();
        let mut command = cli(&root, &["test", "--json"]);
        command.env("CPF_STORAGE_CGROUP_FAULT", fault);
        place(&mut command, &node);
        assert_eq!(
            bounded_status(&mut command, &node).code(),
            Some(10),
            "{fault}: {}",
            fs::read_to_string(root.join("stderr")).unwrap()
        );
        assert!(root.join(".cpforge").join("runs").exists());
        let report = r::wire::read::read_json(&fs::read(root.join("stdout")).unwrap()).unwrap();
        let session = r::wire::read::read_session(&report["tests"][0]["session"]).unwrap();
        assert!(session.facts.iter().any(|event| matches!(event.fact,
            c::Fact::NotStarted { role: c::Role::S, ref reason } if reason.kind == c::StartFailureKind::Limit
        )), "{report}");
        remove_tree(&node);
    }
    // Phase 3 must refuse before admission and leave the delegated tree intact.
    for fault in [
        "probe_no_v2",
        "probe_read_only",
        "probe_missing_memory",
        "probe_missing_events",
        "probe_missing_pids",
    ] {
        sequence += 1;
        let root = f.path(&[&format!("refusal-{sequence}")]);
        configure_cli(&root, "solution", "interactor", "testlib");
        if fault == "probe_missing_pids" {
            let config = fs::read_to_string(root.join("cpforge.toml"))
                .unwrap()
                .replace(
                    format!("cgroup_memory = {LIMIT}").as_str(),
                    "cgroup_pids = 4",
                );
            fs::write(root.join("cpforge.toml"), config).unwrap();
        }
        let node = group.join(format!("refusal-{sequence}"));
        fs::create_dir(&node).unwrap();
        let controls = fs::read_to_string(node.join("cgroup.subtree_control")).unwrap();
        let mut command = cli(&root, &["test", "--json"]);
        command.env("CPF_STORAGE_CGROUP_FAULT", fault);
        place(&mut command, &node);
        assert_eq!(bounded_status(&mut command, &node).code(), Some(7));
        assert_eq!(
            controls,
            fs::read_to_string(node.join("cgroup.subtree_control")).unwrap()
        );
        assert!(!root.join(".cpforge").join("runs").exists());
        assert!(
            !fs::read_dir(&node)
                .unwrap()
                .any(|entry| entry.unwrap().file_type().unwrap().is_dir())
        );
        remove_tree(&node);
    }
    for pids in [false, true] {
        let root = f.path(&[if pids {
            "refusal-shared-pids"
        } else {
            "refusal-shared"
        }]);
        configure_cli(&root, "solution", "interactor", "testlib");
        if pids {
            let config = fs::read_to_string(root.join("cpforge.toml"))
                .unwrap()
                .replace(
                    format!("cgroup_memory = {LIMIT}").as_str(),
                    "cgroup_pids = 4",
                );
            fs::write(root.join("cpforge.toml"), config).unwrap();
        }
        let shared = group.join("supervisor");
        let before = fs::read_to_string(shared.join("cgroup.subtree_control")).unwrap();
        let mut command = cli(&root, &["test", "--json"]);
        assert_eq!(bounded_status(&mut command, group).code(), Some(7));
        assert_eq!(
            before,
            fs::read_to_string(shared.join("cgroup.subtree_control")).unwrap()
        );
        assert!(!root.join(".cpforge").join("runs").exists());
    }
    // Doctor probes are read-only and report the same real capability.
    let root = f.path(&["doctor"]);
    configure_cli(&root, "solution", "interactor", "testlib");
    let node = group.join("doctor");
    fs::create_dir(&node).unwrap();
    let controls = fs::read_to_string(node.join("cgroup.subtree_control")).unwrap();
    let mut command = cli(&root, &["doctor"]);
    place(&mut command, &node);
    assert!(bounded_status(&mut command, &node).success());
    let output = fs::read_to_string(root.join("stdout")).unwrap();
    assert!(
        output.contains("cgroup memory accounting: available"),
        "{output}"
    );
    assert!(
        output.contains("cgroup memory limit: available"),
        "{output}"
    );
    assert!(output.contains("cgroup pids limit: available"), "{output}");
    assert!(output.contains("cpu time limit: available"), "{output}");
    assert_eq!(
        controls,
        fs::read_to_string(node.join("cgroup.subtree_control")).unwrap()
    );
    for (fault, reason) in [
        ("probe_missing_memory", "not available to this process"),
        ("probe_missing_events", "interface unavailable"),
    ] {
        let mut command = cli(&root, &["doctor"]);
        command.env("CPF_STORAGE_CGROUP_FAULT", fault);
        place(&mut command, &node);
        assert!(bounded_status(&mut command, &node).success());
        let output = fs::read_to_string(root.join("stdout")).unwrap();
        for capability in ["cgroup memory accounting", "cgroup memory limit"] {
            assert!(
                output.contains(&format!("{capability}: unavailable ({reason})")),
                "{output}"
            );
        }
        assert_eq!(
            controls,
            fs::read_to_string(node.join("cgroup.subtree_control")).unwrap()
        );
        assert!(!root.join(".cpforge").join("runs").exists());
        assert!(
            !fs::read_dir(&node)
                .unwrap()
                .any(|entry| entry.unwrap().file_type().unwrap().is_dir())
        );
    }
    remove_tree(&node);
    for interactive in [false, true] {
        stress_cli(f, group, interactive);
    }
    stress_oom_admission_matrix(f, group);
    two_pass_oom_short_circuits(f, group);
    batch_oom_keeps_an_accepting_diagnostic_checker(f, group);
}

fn batch_oom_keeps_an_accepting_diagnostic_checker(f: &Fixture, group: &Path) {
    let root = f.path(&["batch-diagnostic-oom"]);
    configure_cli(&root, "solution", "checker", "testlib");
    write_file(
        &root,
        &["problems", "A", "checker.py"],
        "import pathlib,sys\npathlib.Path(sys.argv[4]).write_text(\"<result outcome='accepted'/>\")\n",
    );
    write_file(
        &root,
        &["problems", "A", "problem.toml"],
        "schema=1\n[problem]\nid='local:A'\nkind='batch'\n[config]\nlanguage='sol'\n[check]\nkind='checker'\nchecker={sources=['checker.py'],language='python',profile='testlib'}\nscoring={points=true,scale=100}\n",
    );
    let node = group.join("batch-diagnostic-oom");
    fs::create_dir(&node).unwrap();
    let mut command = cli(&root, &["test", "--json"]);
    place(&mut command, &node);
    assert_eq!(bounded_status(&mut command, &node).code(), Some(1));
    let report = r::wire::read::read_json(&fs::read(root.join("stdout")).unwrap()).unwrap();
    let test = &report["tests"][0];
    assert_eq!(test["verdict"]["kind"], "memory_limit");
    assert_eq!(test["check"]["kind"], "passed");
    assert_eq!(test["diagnostic"], true);
    assert_eq!(test["score"], "0");
    assert_eq!(report["result"]["pre_delivery_exit"]["code"], 1);
    assert_eq!(
        report["executions"][1]["summary"]["class"]["kind"],
        "exited_zero"
    );
    remove_tree(&node);
}

fn two_pass_oom_short_circuits(f: &Fixture, group: &Path) {
    for bridge in [false, true] {
        let name = if bridge {
            "two-pass-bridge-oom"
        } else {
            "two-pass-solution-oom"
        };
        let root = f.path(&[name]);
        configure_cli(&root, "solution", "interactor", "testlib");
        write_file(&root, &["problems", "A", "main.py"], "print('first')\n");
        let config = format!(
            "schema=1\n[problem]\nid='local:A'\nkind='run_twice'\n[config]\nlanguage='{}'\n[check.run_twice]\nbridge={{sources=['main.sol'],language='sol',profile='testlib'}}\n",
            if bridge { "python" } else { "sol" }
        );
        write_file(&root, &["problems", "A", "problem.toml"], &config);
        let node = group.join(name);
        fs::create_dir(&node).unwrap();
        let mut command = cli(&root, &["test", "--json"]);
        place(&mut command, &node);
        assert_eq!(
            bounded_status(&mut command, &node).code(),
            Some(if bridge { 5 } else { 1 }),
            "{}",
            fs::read_to_string(root.join("stderr")).unwrap()
        );
        let report = r::wire::read::read_json(&fs::read(root.join("stdout")).unwrap()).unwrap();
        assert_eq!(
            report["tests"][0]["verdict"]["kind"],
            if bridge {
                "checker_failed"
            } else {
                "memory_limit"
            }
        );
        if bridge {
            assert_eq!(report["tests"][0]["check"]["role"], "bridge");
            assert_eq!(report["tests"][0]["check"]["reason"], "memory_limit");
        }
        assert_eq!(
            report["executions"][2]["coverage"]["reason"],
            "not_eligible"
        );
        if !bridge {
            assert_eq!(
                report["executions"][1]["coverage"]["reason"],
                "not_eligible"
            );
        }
        remove_tree(&node);
    }
}

fn stress_oom_admission_matrix(f: &Fixture, group: &Path) {
    for checking in ["interactor", "checker", "interactor+checker"] {
        for failing in [
            "brute",
            "candidate",
            "brute_interactor",
            "candidate_interactor",
            "brute_checker",
            "candidate_checker",
        ] {
            if checking == "interactor" && failing.ends_with("_checker") {
                continue;
            }
            let name = format!("stress-oom-{checking}-{failing}");
            let root = f.path(&[&name]);
            configure_cli(&root, "checker", checking, "testlib");
            write_file(
                &root,
                &["cpforge.toml"],
                &format!("schema=1\n[languages.python.run]\nlimits={{cgroup_memory={LIMIT}}}\n"),
            );
            write_file(&root, &["problems", "A", "gen.py"], "print('input')\n");
            let fixture = script();
            // Started markers expose admissions; a peer of the failing
            // solution waits for coordinator teardown.
            for (source, role) in [
                ("brute.py", "brute"),
                ("main.py", "candidate"),
                ("int.py", "interactor"),
                ("check.py", "checker"),
            ] {
                let marker = root.join(format!("{role}-started"));
                let prefix = format!(
                    "import pathlib,sys,signal,runpy\npathlib.Path({:?}).write_text('started')\n",
                    marker.to_str().unwrap()
                );
                let is_failed = failing == role || failing.ends_with(&format!("_{role}"));
                // The report is iterations/0.<side>_<role>/cwd/report.
                // Compare the run directory exactly: the fixture root itself
                // contains the failing role, even in the other side's operands.
                let body = if matches!(role, "interactor" | "checker") {
                    let side = if failing.starts_with("brute") {
                        "brute"
                    } else {
                        "candidate"
                    };
                    let failure = if is_failed {
                        format!(
                            "if pathlib.Path(sys.argv[4]).parent.parent.name == '0.{side}_{role}':\n sys.argv=['fixture','child_oom']; runpy.run_path({:?},run_name='__main__'); sys.exit(0)\n",
                            fixture.to_str().unwrap()
                        )
                    } else {
                        String::new()
                    };
                    if role == "checker" {
                        format!(
                            "{failure}pathlib.Path(sys.argv[4]).write_text(\"<result outcome='accepted'/>\")\n"
                        )
                    } else {
                        let failed_side = if failing.starts_with("brute") {
                            "brute"
                        } else {
                            "candidate"
                        };
                        let hold = if failing == failed_side {
                            format!(
                                "if pathlib.Path(sys.argv[4]).parent.parent.name == '0.{failed_side}_interactor':\n while True: signal.pause()\n"
                            )
                        } else {
                            String::new()
                        };
                        format!(
                            "{failure}{hold}print('hello',flush=True)\nassert sys.stdin.readline()=='hello\\n'\npathlib.Path(sys.argv[2]).write_text('output')\npathlib.Path(sys.argv[4]).write_text(\"<result outcome='accepted'/>\")\n"
                        )
                    }
                } else if is_failed {
                    format!(
                        "sys.argv=['fixture','child_oom']; runpy.run_path({:?},run_name='__main__')\n",
                        fixture.to_str().unwrap()
                    )
                } else if failing == format!("{role}_interactor") {
                    "while True: signal.pause()\n".to_owned()
                } else {
                    "print(sys.stdin.readline(),end='',flush=True)\n".to_owned()
                };
                write_file(
                    &root,
                    &["problems", "A", source],
                    &format!("{prefix}{body}"),
                );
            }
            let checker = if checking == "interactor" {
                ""
            } else {
                "checker={sources=['check.py'],language='python',profile='testlib'}\n"
            };
            write_file(
                &root,
                &["problems", "A", "problem.toml"],
                &format!(
                    "schema=1\n[problem]\nid='local:A'\nkind='interactive'\n[config]\nlanguage='python'\n[check]\nkind='interactive'\nanswer='none'\n{checker}[check.interactive]\nchecking='{checking}'\ninteractor={{sources=['int.py'],language='python',profile='testlib'}}\n[stress]\ngenerator={{sources=['gen.py'],language='python'}}\nbrute={{sources=['brute.py'],language='python'}}\n"
                ),
            );
            let node = group.join(&name);
            fs::create_dir(&node).unwrap();
            let mut command = cli(
                &root,
                &[
                    "stress",
                    "--json",
                    "--iterations",
                    "1",
                    "--seed",
                    "0",
                    "--time",
                    "30s",
                ],
            );
            place(&mut command, &node);
            let status = bounded_status(&mut command, &node);
            assert_eq!(
                status.code(),
                Some(if failing == "candidate" { 1 } else { 5 }),
                "{}",
                fs::read_to_string(root.join("stderr")).unwrap()
            );
            let report = r::wire::read::read_json(&fs::read(root.join("stdout")).unwrap()).unwrap();
            let failure = &report["stress"]["failures"][0];
            let runs = failure["runs"].as_array().unwrap();
            let failing_roles: Vec<_> = runs
                .iter()
                .filter(|run| run["class"]["kind"] == "memory_limit")
                .map(|run| &run["role"])
                .collect();
            assert_eq!(
                failure["class"],
                if failing.contains('_') {
                    "judge_failure"
                } else if failing == "brute" {
                    "oracle_failure"
                } else {
                    "candidate_failure"
                },
                "{checking}/{failing}: failing roles={failing_roles:?}; stress failure={failure}"
            );
            assert_eq!(
                failure["role"], failing,
                "{checking}/{failing}: failing roles={failing_roles:?}; stress failure={failure}"
            );
            assert_eq!(
                failure["reason"], "memory_limit",
                "{checking}/{failing}: failing roles={failing_roles:?}; stress failure={failure}"
            );
            if failing.starts_with("brute") {
                assert!(
                    !runs
                        .iter()
                        .any(|run| run["role"].as_str().unwrap().starts_with("candidate"))
                );
                assert!(!root.join("candidate-started").exists());
            }
            if failing.ends_with("_interactor") {
                let side = failing.strip_suffix("_interactor").unwrap();
                assert!(
                    !runs
                        .iter()
                        .any(|run| run["role"] == format!("{side}_checker"))
                );
            }
            let failed = runs.iter().find(|run| run["role"] == failing).unwrap();
            assert_eq!(failed["class"]["kind"], "memory_limit");
            let job = root
                .join(".cpforge")
                .join("runs")
                .join(report["job"]["id"].as_str().unwrap());
            let record = failed["record"]["path"]
                .as_str()
                .unwrap()
                .split('/')
                .fold(job, |path, part| path.join(part));
            let record = r::wire::read::read_json(&fs::read(record).unwrap()).unwrap();
            assert_eq!(record["execution"]["status"]["kind"], "exited");
            assert_eq!(record["execution"]["status"]["code"], 0);

            assert!(
                record["notes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|note| note["kind"] == "oom_kill_observed"
                        && note["count"].as_str().unwrap().parse::<u64>().unwrap() > 0
                        && note["oom"].as_str().unwrap().parse::<u64>().unwrap() > 0)
            );
            remove_tree(&node);
        }
    }
}

fn write_file(root: &Path, components: &[&str], value: &str) {
    let path = components
        .iter()
        .fold(root.to_path_buf(), |path, component| path.join(component));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, value).unwrap();
}
fn configure_cli(root: &Path, role: &str, checking: &str, profile: &str) {
    write_file(root, &["user.toml"], "schema = 1\n");
    write_file(
        root,
        &[".cpforge", "job-seq"],
        "schema = 1\nepoch = '0123456789abcdef0123456789abcdef'\nnext = '0'\n",
    );
    let fixture = serde_json::to_string(&script().to_str().unwrap()).unwrap();
    let mut config = String::from("schema = 1\n");
    for (language, member) in [
        ("sol", "solution"),
        ("int", "interactor"),
        ("chk", "checker"),
    ] {
        let argv = if member == role {
            format!("['/usr/bin/python3', {fixture}, 'child_oom']")
        } else if role == "checker" {
            // Run the captured, declared source (storage §7), rather than a
            // literal operand pointing back into the workspace.
            "['/usr/bin/python3', '{source}']".to_owned()
        } else {
            format!("['/usr/bin/python3', {fixture}, 'hold']")
        };
        let source = match (role, member) {
            ("checker", "solution") => {
                "import sys\ns=sys.stdin.readline()\nprint(s, end='', flush=True)\n"
            }
            ("checker", "interactor") => {
                "import sys,pathlib\nprint('hello',flush=True)\nassert sys.stdin.readline()=='hello\\n'\npathlib.Path(sys.argv[2]).write_text('session-output\\n')\npathlib.Path(sys.argv[4]).write_text(\"<result outcome='accepted'/>\")\n"
            }
            _ => "source\n",
        };
        let sources = if member == "solution" {
            "sources = ['main.sol']\n"
        } else {
            ""
        };
        config.push_str(&format!("[languages.{language}]\nextensions = ['{language}']\n{sources}build = false\n[languages.{language}.run]\nargv = {argv}\ndeadline_s = 10\nlimits = {{ cgroup_memory = {LIMIT} }}\n"));
        write_file(
            root,
            &["problems", "A", &format!("main.{language}")],
            source,
        );
    }
    write_file(root, &["cpforge.toml"], &config);
    let checker = if checking == "interactor" {
        String::new()
    } else {
        format!("checker = {{ sources = ['main.chk'], language = 'chk', profile = '{profile}' }}\n")
    };
    write_file(
        root,
        &["problems", "A", "problem.toml"],
        &format!(
            "schema = 1\n[problem]\nid = 'local:A'\nkind = 'interactive'\n[config]\nlanguage = 'sol'\n[check]\nkind = 'interactive'\n{checker}[check.interactive]\nchecking = '{checking}'\ninteractor = {{ sources = ['main.int'], language = 'int', profile = 'testlib' }}\n"
        ),
    );
    write_file(
        root,
        &["problems", "A", "tests.toml"],
        "schema = 1\n[[test]]\nid = 'a'\ninput = 'tests/a.in'\nanswer = 'tests/a.ans'\norigin = 'custom'\nenabled = true\n",
    );
    write_file(root, &["problems", "A", "tests", "a.in"], "input\n");
    write_file(root, &["problems", "A", "tests", "a.ans"], "answer\n");
}
fn cli(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
    command
        .current_dir(root)
        .args(["--problem", "A", "--config"])
        .arg(root.join("user.toml"))
        .args(args)
        .env_remove("CPF_STORAGE_CGROUP_FAULT")
        .env_remove("CPF_STORAGE_SESSION_FAULT")
        .stdin(Stdio::null())
        .stdout(File::create(root.join("stdout")).unwrap())
        .stderr(File::create(root.join("stderr")).unwrap());
    command
}
fn stress_cli(f: &Fixture, group: &Path, interactive: bool) {
    let name = if interactive {
        "stress-interactive"
    } else {
        "stress-batch"
    };
    let root = f.path(&[name]);
    configure_cli(&root, "checker", "interactor", "testlib");
    let trace = root.join("trace");
    let prefix = format!(
        "import pathlib\nwith open({:?}, 'a') as f: f.write(pathlib.Path('/proc/self/cgroup').read_text().strip()+'\\n')\n",
        trace.to_str().unwrap()
    );
    write_file(
        &root,
        &["cpforge.toml"],
        &format!("schema = 1\n[languages.python.run]\nlimits = {{ cgroup_memory = {LIMIT} }}\n"),
    );
    write_file(
        &root,
        &["problems", "A", "gen.py"],
        &format!("{prefix}import sys\nprint(sys.argv[-1])\n"),
    );
    let solution = if interactive {
        "import sys\nprint(sys.stdin.readline(),end='',flush=True)\n"
    } else {
        "import sys\nsys.stdout.write(sys.stdin.read())\n"
    };
    for source in ["main.py", "brute.py"] {
        write_file(
            &root,
            &["problems", "A", source],
            &format!("{prefix}{solution}"),
        );
    }
    let check = if interactive {
        write_file(
            &root,
            &["problems", "A", "int.py"],
            &format!(
                "{prefix}import sys,pathlib\nprint('hello',flush=True)\nassert sys.stdin.readline()=='hello\\n'\npathlib.Path(sys.argv[2]).write_text('output\\n')\npathlib.Path(sys.argv[4]).write_text(\"<result outcome='accepted'/>\")\n"
            ),
        );
        "[check]\nkind = 'interactive'\nanswer = 'none'\n[check.interactive]\nchecking = 'interactor'\nsolution_seed = 'env'\ninteractor = { sources = ['int.py'], language = 'python', profile = 'testlib', seed = 'env' }\n"
    } else {
        ""
    };
    write_file(
        &root,
        &["problems", "A", "problem.toml"],
        &format!(
            "schema = 1\n[problem]\nid = 'local:A'\nkind = '{}'\n[config]\nlanguage = 'python'\n{check}[stress]\ngenerator = {{ sources = ['gen.py'], language = 'python' }}\nbrute = {{ sources = ['brute.py'], language = 'python' }}\n",
            if interactive { "interactive" } else { "batch" }
        ),
    );
    let node = group.join(name);
    fs::create_dir(&node).unwrap();
    let mut command = cli(
        &root,
        &[
            "stress",
            "--json",
            "--iterations",
            "2",
            "--seed",
            "0",
            "--time",
            "30s",
        ],
    );
    place(&mut command, &node);
    assert!(
        bounded_status(&mut command, &node).success(),
        "{}",
        fs::read_to_string(root.join("stderr")).unwrap()
    );
    let trace = fs::read_to_string(trace).unwrap();
    let leaves: std::collections::BTreeSet<_> = trace.lines().collect();
    assert_eq!(leaves.len(), if interactive { 10 } else { 6 }, "{trace}");
    assert!(leaves.iter().all(|path| {
        Path::new(path.trim_start_matches("0::"))
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("run-")
    }));
    remove_tree(&node);
}

#[test]
fn pids_fixture_entry() {
    if let Ok(mode) = std::env::var("CPF_PIDS_FIXTURE") {
        assert_eq!(cpf_fixture::run(&["limits".into(), mode]), 0);
    }
}

fn judge_limit_cli_cases(f: &Fixture, group: &Path) {
    for (label, judge, explicit, effective) in [
        ("judge-smaller", 32_u64 << 20, LIMIT, 32_u64 << 20),
        ("explicit-smaller", 128_u64 << 20, LIMIT, LIMIT),
    ] {
        let root = f.path(&[label]);
        configure_cli(&root, "solution", "interactor", "testlib");
        let config = fs::read_to_string(root.join("cpforge.toml"))
            .unwrap()
            .replace(&format!("limits = {{ cgroup_memory = {LIMIT} }}\n"), "");
        fs::write(
            root.join("cpforge.toml"),
            format!("{config}\n[languages.sol.run.limits]\ncgroup_memory={explicit}\n"),
        )
        .unwrap();
        let problem = fs::read_to_string(root.join("problems/A/problem.toml")).unwrap();
        fs::write(
            root.join("problems/A/problem.toml"),
            format!("{problem}\n[problem.limits]\nmemory_bytes={judge}\n"),
        )
        .unwrap();
        let node = group.join(label);
        fs::create_dir(&node).unwrap();
        let mut command = cli(
            &root,
            &[
                "test",
                "--judge-memory=enforce",
                "--judge-time=off",
                "--json",
            ],
        );
        place(&mut command, &node);
        assert_eq!(
            bounded_status(&mut command, &node).code(),
            Some(1),
            "{}",
            fs::read_to_string(root.join("stderr")).unwrap()
        );
        let bytes = fs::read(root.join("stdout")).unwrap();
        let report = r::wire::read::read_json(&bytes).unwrap();
        r::wire::read::read_job_report(
            &root
                .join(".cpforge/runs")
                .join(report["job"]["id"].as_str().unwrap())
                .join("report.json"),
        )
        .unwrap();
        assert_eq!(
            report["target"]["judge_limits"]["memory_bytes"],
            judge.to_string()
        );
        assert_eq!(
            report["target"]["judge_limits"]["explicit_memory_bytes"],
            explicit.to_string()
        );
        assert_eq!(
            report["target"]["judge_limits"]["enforced_memory_bytes"],
            effective.to_string()
        );
        assert_eq!(report["tests"][0]["verdict"]["kind"], "memory_limit");
        for execution in report["executions"].as_array().unwrap() {
            if execution["stage"] == "interactor" {
                assert_eq!(execution["summary"]["limits"], serde_json::json!([]));
            }
            if execution["stage"] == "run" {
                assert!(
                    execution["summary"]["limits"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|limit| limit["kind"] == "cgroup_memory"
                            && limit["configured"].as_str()
                                == Some(effective.to_string().as_str()))
                );
            }
        }
        remove_tree(&node);
    }
}
