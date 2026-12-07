#![cfg(feature = "storage-test-hooks")]
#[allow(dead_code)]
mod storage_support;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use cpforge::storage::fetch_test::{Attempt, ParsedProblem};
use sha2::{Digest, Sha256};
use storage_support::Directory;
use toml_edit::DocumentMut;

const ID: &str = "atcoder:abc400_a";
const NAME: &str = "atcoder-abc400_a";
const TXN: &str = "20261123101500123-0123456789abcdef";
const NEXT: &str = "20261123101500124-0123456789abcdef";
const OLD: &str = "20261122101500123-0123456789abcdef";
const TIME: &str = "2026-11-23T10:15:00Z";
const URL: &str = "https://atcoder.jp/contests/abc400/tasks/abc400_a";
const PLANNED: [&str; 6] = [
    "sample-1.r2.in",
    "sample-1.r2.ans",
    "sample-2.r2.in",
    "sample-2.r2.ans",
    "sample-3.in",
    "sample-3.ans",
];

fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn parsed() -> Box<ParsedProblem> {
    Box::new(ParsedProblem {
        identity: ID.into(),
        url: URL.into(),
        title: Some("New".into()),
        kind: None,
        time_ms: None,
        memory_bytes: None,
        fetched_at: TIME.into(),
        samples: (1..=3)
            .map(|k| {
                [
                    format!("new input {k}\n").into_bytes(),
                    format!("new answer {k}\n").into_bytes(),
                ]
            })
            .collect(),
    })
}
fn write(root: &Directory, path: &str, bytes: impl AsRef<[u8]>) {
    let path = root.path(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}
fn problem(path: &str) -> String {
    format!("problems/{NAME}/{path}")
}
fn fetch(path: &str) -> String {
    format!(".cpforge/fetch/{NAME}/{path}")
}
fn fixture() -> Directory {
    let root = Directory::new();
    write(&root, "cpforge.toml", "schema=1\n");
    write(&root, "user.toml", "schema=1\n");
    write(
        &root,
        &problem("problem.toml"),
        format!(
            "schema=1\n[problem]\nid='{ID}'\nurl='{URL}'\ntitle='Old' # retained\n[user]\nkeep=42\n"
        ),
    );
    let mut catalog = String::from("schema=1\n# user catalog\n");
    for k in 1..=2 {
        let input = format!("old input {k}\n");
        let answer = format!("old answer {k}\n");
        write(
            &root,
            &problem(&format!("tests/sample-{k}.in")),
            if k == 2 { "edited by user\n" } else { &input },
        );
        write(&root, &problem(&format!("tests/sample-{k}.ans")), &answer);
        catalog.push_str(&format!("[[test]]\nid='sample-{k}'\ninput='tests/sample-{k}.in'\nanswer='tests/sample-{k}.ans'\norigin='sample'\nenabled=false\nuser_key=42\n[test.download]\nordinal={k}\ninput_sha256='{}'\nanswer_sha256='{}'\nfetched_at='{TIME}'\ntxn='{OLD}'\n", hash(input.as_bytes()), hash(answer.as_bytes())));
    }
    catalog.push_str(&format!(
        "[fetch]\ntxn='{OLD}'\nupstream_samples=2\nmax_ordinal=2\n"
    ));
    write(&root, &problem("tests.toml"), catalog);
    root
}

fn command(root: &Directory, driver: bool, txn: &str) -> Command {
    let mut cmd = if driver {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "prepared_adapter_driver",
            "--nocapture",
            "--test-threads=1",
        ]);
        cmd
    } else {
        Command::new(env!("CARGO_BIN_EXE_cpf"))
    };
    cmd.current_dir(&root.0)
        .env("CPF_FETCH_DRIVER", &root.0)
        .env("CPF_STORAGE_FIXED_JOB_ID", txn)
        .env("HOME", &root.0)
        .env("USERPROFILE", &root.0)
        .env("XDG_CONFIG_HOME", &root.0)
        .env("APPDATA", &root.0)
        .env_remove("CPF_STORAGE_CRASH_AT")
        .env_remove("CPF_STORAGE_CRASH_FILE")
        .env_remove("CPF_STORAGE_PAUSE_AT")
        .env_remove("CPF_STORAGE_FSYNC_TRACE")
        .env_remove("CPF_FETCH_RECOVER_ONLY")
        .env_remove("CPF_FETCH_EXPECT_FAILED")
        .env("CPF_STORAGE_BARRIER_DIR", &root.0)
        .stdin(Stdio::null());
    cmd
}
fn spawn(root: &Directory, cmd: &mut Command) -> Child {
    let log = fs::File::create(root.path("driver.log")).unwrap();
    cmd.stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap()
}
fn wait(root: &Directory, mut child: Child, success: bool) {
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert_eq!(
                status.success(),
                success,
                "{}",
                fs::read_to_string(root.path("driver.log")).unwrap()
            );
            return;
        }
        if Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            panic!("fetch driver watchdog");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn paused(root: &Directory, child: &mut Child, marker: &str) {
    let until = Instant::now() + Duration::from_secs(15);
    while !fs::read_to_string(root.path("driver.log"))
        .unwrap()
        .contains(marker)
    {
        if child.try_wait().unwrap().is_some() || Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "missing {marker}: {}",
                fs::read_to_string(root.path("driver.log")).unwrap()
            );
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn maintenance(root: &Directory, args: &[&str]) {
    let mut cmd = command(root, false, NEXT);
    cmd.args(["--config", "user.toml"]).args(args);
    let child = spawn(root, &mut cmd);
    wait(root, child, true);
}
fn run(root: &Directory) {
    let child = spawn(root, &mut command(root, true, TXN));
    wait(root, child, true);
}

#[test]
fn prepared_adapter_driver() {
    let Some(root) = std::env::var_os("CPF_FETCH_DRIVER") else {
        return;
    };
    #[cfg(unix)]
    {
        let limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: disables core files only in this crash-test child.
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_CORE, &limit) }, 0);
    }
    #[cfg(windows)]
    // SAFETY: suppresses crash dialogs only in this crash-test child.
    unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::SetErrorMode(
            windows_sys::Win32::System::Diagnostics::Debug::SEM_NOGPFAULTERRORBOX,
        );
    }
    let lock = cpforge::storage::WorkspaceLock::new(root).unwrap();
    if std::env::var_os("CPF_FETCH_RECOVER_ONLY").is_some() {
        drop(lock.acquire("reconcile fixture").unwrap());
        return;
    }
    let attempt = Attempt::prepare(&lock, ID, TIME).unwrap();
    let outcome = attempt.finish(&lock, Ok(parsed()), TIME);
    if std::env::var_os("CPF_FETCH_EXPECT_FAILED").is_some() {
        assert_eq!(outcome.outcome, "failed", "{outcome:?}");
        assert!(outcome.findings.iter().any(|f| f == "name_taken"));
    } else {
        assert!(
            ["committed", "unchanged"].contains(&outcome.outcome.as_str()),
            "{outcome:?}"
        );
    }
    assert!(outcome.warnings.is_empty(), "{outcome:?}");
}

fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn visit(root: &Path, path: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
        if !path.exists() {
            return;
        }
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(root, &path, files);
            } else {
                files.insert(
                    path.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                    fs::read(path).unwrap(),
                );
            }
        }
    }
    let mut files = BTreeMap::new();
    visit(root, root, &mut files);
    files
}
fn document(root: &Directory, path: &str) -> DocumentMut {
    fs::read_to_string(root.path(path))
        .unwrap()
        .parse()
        .unwrap()
}
fn histories(root: &Directory) -> BTreeMap<String, Vec<u8>> {
    tree(&root.path(format!(".cpforge/fetch/{NAME}")))
        .into_iter()
        .filter(|(p, _)| p.starts_with("txn-"))
        .collect()
}
#[allow(clippy::too_many_arguments)] // Matrix expectations keep the independent crash-state dimensions explicit.
fn recovered(
    root: &Directory,
    reference: &Directory,
    initial: &Directory,
    count: usize,
    committed: bool,
    interrupted: bool,
    journal: bool,
) {
    assert!(!root.path(fetch("journal.toml")).exists());
    assert!(tree(&root.path(".cpforge/downloads")).is_empty());
    let expected = if committed { reference } else { initial };
    assert_eq!(
        fs::read(root.path(problem("tests.toml"))).unwrap(),
        fs::read(expected.path(problem("tests.toml"))).unwrap()
    );
    assert_eq!(
        fs::read(root.path(problem("problem.toml"))).unwrap(),
        fs::read(if interrupted { initial } else { expected }.path(problem("problem.toml")))
            .unwrap()
    );
    let mut files = tree(&initial.path(problem("tests")));
    let upstream = tree(&reference.path(problem("tests")));
    for name in PLANNED.iter().take(count) {
        files.insert((*name).into(), upstream[*name].clone());
    }
    assert_eq!(tree(&root.path(problem("tests"))), files);
    let records = histories(root);
    if committed {
        assert_eq!(records, histories(reference));
    } else if count == 0 {
        assert!(records.is_empty());
    } else {
        assert_eq!(records.len(), 1);
        let h = document(root, &fetch(&format!("txn-{TXN}.toml")));
        assert_eq!(h["outcome"].as_str(), Some("rolled_back"));
        let files = h["file"].as_array_of_tables().unwrap();
        assert_eq!(files.len(), count);
        for (file, name) in files.iter().zip(PLANNED) {
            assert_eq!(
                file["path"].as_str(),
                Some(format!("tests/{name}").as_str())
            );
            assert_eq!(
                file["sha256"].as_str(),
                Some(hash(&upstream[name]).as_str())
            );
            assert_eq!(file["role"].as_str(), Some("unreferenced"));
        }
    }
    if journal {
        let status = document(root, &fetch("status.toml"));
        assert_eq!(
            status["outcome"].as_str(),
            Some(if committed {
                "committed"
            } else {
                "rolled_back"
            })
        );
        assert_eq!(status["recovered"].as_bool(), Some(true));
    }
}

#[derive(Clone)]
struct Cell {
    point: String,
    files: usize,
    committed: bool,
    interrupted: bool,
    journal: bool,
    recovery: Vec<&'static str>,
}
fn cells() -> Vec<Cell> {
    let forward = vec![
        "catalog_validated",
        "catalog_committed",
        "metadata_prepared",
        "metadata_validated",
        "metadata_committed",
        "history_published",
    ];
    let mut cells = Vec::new();
    let mut add = |point: String, files, committed, interrupted, journal, recovery| {
        cells.push(Cell {
            point,
            files,
            committed,
            interrupted,
            journal,
            recovery,
        })
    };
    for point in ["area_created", "prepared", "downloaded", "revalidated"] {
        add(format!("fetch.{point}"), 0, false, false, false, vec![]);
    }
    add(
        "fetch.journal_published".into(),
        0,
        false,
        false,
        true,
        vec![],
    );
    for i in 1..=6 {
        add(
            format!("fetch.before_publish#{i}"),
            i - 1,
            false,
            false,
            true,
            if i > 1 {
                vec!["rolled_back_recorded"]
            } else {
                vec![]
            },
        );
        add(
            format!("fetch.file_published#{i}"),
            i,
            i == 6,
            false,
            true,
            if i == 6 {
                forward.clone()
            } else {
                vec!["rolled_back_recorded"]
            },
        );
        #[cfg(target_os = "linux")]
        add(
            format!("file_noclobber.linked#{}", i + 1),
            i,
            i == 6,
            false,
            true,
            if i == 6 {
                forward.clone()
            } else {
                vec!["rolled_back_recorded"]
            },
        );
    }
    for point in ["files_published", "catalog_validated"] {
        add(
            format!("fetch.{point}"),
            6,
            true,
            false,
            true,
            forward.clone(),
        );
    }
    add(
        "fetch.catalog_committed".into(),
        6,
        true,
        false,
        true,
        vec![
            "metadata_prepared",
            "metadata_validated",
            "metadata_committed",
            "history_published",
        ],
    );
    for point in [
        "metadata_prepared",
        "metadata_validated",
        "metadata_committed",
    ] {
        add(
            format!("fetch.{point}"),
            6,
            true,
            point != "metadata_committed",
            true,
            vec!["history_published"],
        );
    }
    for point in [
        "history_published",
        "status_replaced",
        "journal_unlinked",
        "journal_removed",
        "area_renamed",
    ] {
        add(
            format!("fetch.{point}"),
            6,
            true,
            false,
            point == "history_published" || point == "status_replaced",
            vec![],
        );
    }
    cells
}
fn killed(root: &Directory, cell: &Cell) {
    let child = spawn(
        root,
        command(root, true, TXN).env("CPF_STORAGE_CRASH_AT", &cell.point),
    );
    wait(root, child, false);
    assert!(
        fs::read_to_string(root.path("driver.log"))
            .unwrap()
            .contains(&format!("CPF-CRASH-AT {}", cell.point))
    );
}

#[test]
fn refetch_crash_matrix_r_and_reconciliation_kills() {
    let reference = fixture();
    run(&reference);
    let initial = fixture();
    for cell in cells() {
        for via_fetch in [true, false] {
            let root = fixture();
            killed(&root, &cell);
            if via_fetch {
                let release = root.path("fetch.after_reconcile.release");
                let mut child = spawn(
                    &root,
                    command(&root, true, NEXT).env("CPF_STORAGE_PAUSE_AT", "fetch.after_reconcile"),
                );
                paused(&root, &mut child, "CPF-PAUSED fetch.after_reconcile");
                recovered(
                    &root,
                    &reference,
                    &initial,
                    cell.files,
                    cell.committed,
                    cell.interrupted,
                    cell.journal,
                );
                fs::write(release, b"release").unwrap();
                wait(&root, child, true);
                assert!(!root.path(fetch("journal.toml")).exists());
                let catalog = document(&root, &problem("tests.toml"));
                assert_eq!(catalog["fetch"]["upstream_samples"].as_integer(), Some(3));
                assert_eq!(catalog["fetch"]["max_ordinal"].as_integer(), Some(3));
                assert_eq!(
                    document(&root, &problem("problem.toml"))["problem"]["title"].as_str(),
                    Some("New")
                );
                for entry in catalog["test"].as_array_of_tables().unwrap() {
                    for side in ["input", "answer"] {
                        assert!(root.path(problem(entry[side].as_str().unwrap())).is_file());
                    }
                }
            } else {
                maintenance(&root, &["clean", "--apply"]);
                maintenance(&root, &["fsck", "--apply"]);
                recovered(
                    &root,
                    &reference,
                    &initial,
                    cell.files,
                    cell.committed,
                    cell.interrupted,
                    cell.journal,
                );
            }
        }
        for point in &cell.recovery {
            let root = fixture();
            killed(&root, &cell);
            let child = spawn(
                &root,
                command(&root, true, NEXT)
                    .env("CPF_FETCH_RECOVER_ONLY", "1")
                    .env("CPF_STORAGE_CRASH_AT", format!("fetch_reconcile.{point}")),
            );
            wait(&root, child, false);
            assert!(
                fs::read_to_string(root.path("driver.log"))
                    .unwrap()
                    .contains(&format!("CPF-CRASH-AT fetch_reconcile.{point}"))
            );
            maintenance(&root, &["fsck", "--apply"]);
            recovered(
                &root,
                &reference,
                &initial,
                cell.files,
                cell.committed,
                cell.interrupted || ["metadata_prepared", "metadata_validated"].contains(point),
                true,
            );
        }
    }
}

#[test]
fn wrong_hash_planned_name_is_user_content_and_network_edit_conflicts() {
    let root = fixture();
    let cell = cells()
        .into_iter()
        .find(|c| c.point == "fetch.file_published#3")
        .unwrap();
    killed(&root, &cell);
    write(&root, &problem("tests/sample-1.r2.in"), b"user replacement");
    maintenance(&root, &["fsck", "--apply"]);
    assert_eq!(
        fs::read(root.path(problem("tests/sample-1.r2.in"))).unwrap(),
        b"user replacement"
    );
    let history = document(&root, &fetch(&format!("txn-{TXN}.toml")));
    let files = history["file"].as_array_of_tables().unwrap();
    assert_eq!(files.len(), 2);
    assert!(
        files
            .iter()
            .all(|f| f["path"].as_str() != Some("tests/sample-1.r2.in"))
    );
    let lock = root.lock();
    let attempt = Attempt::prepare(&lock, ID, TIME).unwrap();
    write(
        &root,
        &problem("tests/sample-1.in"),
        b"network phase editor save",
    );
    let out = attempt.finish(&lock, Ok(parsed()), TIME);
    assert_eq!(out.outcome, "conflict");
    assert!(out.findings.iter().any(|s| s == "base_changed"));
    assert!(!root.path(fetch("journal.toml")).exists());
}

#[test]
fn live_name_collision_aborts_without_registering_user_content() {
    let root = fixture();
    let initial_catalog = fs::read(root.path(problem("tests.toml"))).unwrap();
    let initial_problem = fs::read(root.path(problem("problem.toml"))).unwrap();
    let mut child = spawn(
        &root,
        command(&root, true, TXN)
            .env("CPF_FETCH_EXPECT_FAILED", "1")
            .env("CPF_STORAGE_PAUSE_AT", "fetch.before_publish#4"),
    );
    paused(&root, &mut child, "CPF-PAUSED fetch.before_publish#4");
    write(&root, &problem("tests/sample-2.r2.ans"), b"user file");
    fs::write(root.path("fetch.before_publish#4.release"), b"release").unwrap();
    wait(&root, child, true);
    assert_eq!(
        fs::read(root.path(problem("tests.toml"))).unwrap(),
        initial_catalog
    );
    assert_eq!(
        fs::read(root.path(problem("problem.toml"))).unwrap(),
        initial_problem
    );
    assert_eq!(
        fs::read(root.path(problem("tests/sample-2.r2.ans"))).unwrap(),
        b"user file"
    );
    let history = document(&root, &fetch(&format!("txn-{TXN}.toml")));
    assert_eq!(history["outcome"].as_str(), Some("failed"));
    let files = history["file"].as_array_of_tables().unwrap();
    assert_eq!(files.len(), 3);
    assert!(
        files
            .iter()
            .all(|f| f["role"].as_str() == Some("unreferenced")
                && f["path"].as_str() != Some("tests/sample-2.r2.ans"))
    );
    assert_eq!(
        document(&root, &fetch("status.toml"))["txn"].as_str(),
        Some(TXN)
    );
    assert!(!root.path(fetch("journal.toml")).exists());
    assert!(tree(&root.path(".cpforge/downloads")).is_empty());
}
