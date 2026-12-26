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
use toml_edit::{DocumentMut, Item, value};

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
        io: Some(cpforge::report::FileIo::default()),
        identity: ID.into(),
        url: URL.into(),
        title: Some("New".into()),
        kind: None,
        time_ms: None,
        memory_bytes: None,
        checker: None,
        attachment: None,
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
    write(
        &root,
        &problem("src/main.cpp"),
        b"// edited solution\r\nint main() { return 42; }\r\n",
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    C,
    R,
    M,
    A,
    X,
}
impl Scenario {
    fn setting(self) -> &'static str {
        match self {
            Self::C => "C",
            Self::R => "R",
            Self::M => "M",
            Self::A => "A",
            Self::X => "X",
        }
    }
    fn fixture(self) -> Directory {
        let root = fixture();
        if self == Self::C {
            fs::remove_dir_all(root.path(format!("problems/{NAME}"))).unwrap();
        }
        if self == Self::A {
            fs::remove_file(root.path(problem("tests.toml"))).unwrap();
            fs::remove_dir_all(root.path(problem("tests"))).unwrap();
            let mut doc = document(&root, &problem("problem.toml"));
            doc["problem"]["title"] = value("New");
            write(&root, &problem("problem.toml"), doc.to_string());
        }
        root
    }
    fn parsed(self) -> Box<ParsedProblem> {
        let mut parsed = parsed();
        if self == Self::M {
            parsed.samples = (1..=2)
                .map(|k| {
                    [
                        format!("old input {k}\n").into_bytes(),
                        format!("old answer {k}\n").into_bytes(),
                    ]
                })
                .collect();
        }
        parsed
    }
    fn planned(self) -> &'static [&'static str] {
        match self {
            Self::M => &[],
            Self::C | Self::A => &[
                "sample-1.in",
                "sample-1.ans",
                "sample-2.in",
                "sample-2.ans",
                "sample-3.in",
                "sample-3.ans",
            ],
            Self::R | Self::X => &PLANNED,
        }
    }
    fn command(self, root: &Directory, txn: &str) -> Command {
        #[cfg(feature = "http-test-hooks")]
        if root.path("real-fetch").exists() {
            let mut cmd = command(root, false, txn);
            cmd.args(["--config", "user.toml", "fetch", URL, "--json"])
                .env("CPF_HTTP_REPLAY", root.path("replay.json"))
                .env("CPF_CACHE_DIR", root.path("permit"))
                .env("CPF_HTTP_FETCHED_AT_MS", "1795428900000");
            return cmd;
        }
        let mut cmd = command(root, true, txn);
        cmd.env("CPF_FETCH_SCENARIO", self.setting());
        cmd
    }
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
        .env("CPF_STORAGE_ORG_NOW", "2026-11-23T10:15:00.000Z")
        .env("HOME", &root.0)
        .env("USERPROFILE", &root.0)
        .env("XDG_CONFIG_HOME", &root.0)
        .env("APPDATA", &root.0)
        .env_remove("CPF_STORAGE_CRASH_AT")
        .env_remove("CPF_STORAGE_CRASH_FILE")
        .env_remove("CPF_STORAGE_PAUSE_AT")
        .env_remove("CPF_STORAGE_FSYNC_TRACE")
        .env_remove("CPF_FETCH_SCENARIO")
        .env_remove("CPF_STORAGE_FETCH_FAULTS")
        .env_remove("CPF_FETCH_LONG_TITLE")
        .env_remove("CPF_FETCH_EXPECT_OUTCOME")
        .env_remove("CPF_FETCH_EXPECT_FINDING")
        .env_remove("CPF_FETCH_EXPECT_FAILED")
        .env_remove("CPF_FETCH_EXPECT_REASON")
        .env_remove("CPF_FETCH_EXPECT_REFUSED")
        .env_remove("CPF_FETCH_EXPECT_CONFLICT")
        .env("CPF_STORAGE_BARRIER_DIR", &root.0)
        .stdin(Stdio::null());
    cmd
}
fn spawn(root: &Directory, cmd: &mut Command) -> Child {
    spawn_logged(root, cmd, "driver.log")
}
fn spawn_logged(root: &Directory, cmd: &mut Command, log: &str) -> Child {
    let log = fs::File::create(root.path(log)).unwrap();
    cmd.stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .unwrap()
}
fn wait(root: &Directory, child: Child, success: bool) {
    wait_logged(root, child, success, "driver.log");
}
fn wait_logged(root: &Directory, child: Child, success: bool, log: &str) {
    let status = wait_logged_status(child);
    assert_eq!(
        status.success(),
        success,
        "{}",
        fs::read_to_string(root.path(log)).unwrap()
    );
}
fn wait_logged_status(mut child: Child) -> std::process::ExitStatus {
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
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
    paused_logged(root, child, marker, "driver.log");
}
fn paused_logged(root: &Directory, child: &mut Child, marker: &str, log: &str) {
    let until = Instant::now() + Duration::from_secs(15);
    while !fs::read_to_string(root.path(log)).unwrap().contains(marker) {
        if child.try_wait().unwrap().is_some() || Instant::now() >= until {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "missing {marker}: {}",
                fs::read_to_string(root.path(log)).unwrap()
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
    let scenario = match std::env::var("CPF_FETCH_SCENARIO").as_deref() {
        Ok("C") => Scenario::C,
        Ok("M") => Scenario::M,
        Ok("A") => Scenario::A,
        Ok("X") => Scenario::X,
        _ => Scenario::R,
    };
    let attempt = Attempt::prepare(&lock, ID, TIME).unwrap();
    let mut parsed = scenario.parsed();
    if std::env::var("CPF_FETCH_LONG_TITLE").as_deref() == Ok("1") {
        parsed.title = Some("t".repeat(1024));
    }
    let outcome = attempt.finish(&lock, Ok(parsed), TIME);
    if let Ok(expected) = std::env::var("CPF_FETCH_EXPECT_OUTCOME") {
        assert_eq!(outcome.outcome, expected, "{outcome:?}");
        if let Ok(finding) = std::env::var("CPF_FETCH_EXPECT_FINDING") {
            assert!(
                outcome.findings.iter().any(|f| f == &finding),
                "{outcome:?}"
            );
        }
    } else if std::env::var_os("CPF_FETCH_EXPECT_REFUSED").is_some() {
        assert_eq!(outcome.outcome, "refused", "{outcome:?}");
        assert!(outcome.txn.is_none());
    } else if std::env::var_os("CPF_FETCH_EXPECT_FAILED").is_some()
        || std::env::var_os("CPF_FETCH_EXPECT_CONFLICT").is_some()
    {
        let expected = if std::env::var_os("CPF_FETCH_EXPECT_CONFLICT").is_some() {
            "conflict"
        } else {
            "failed"
        };
        assert_eq!(outcome.outcome, expected, "{outcome:?}");
        let reason =
            std::env::var("CPF_FETCH_EXPECT_REASON").unwrap_or_else(|_| "name_taken".into());
        assert!(outcome.findings.iter().any(|f| f == &reason), "{outcome:?}");
    } else {
        assert!(
            ["committed", "unchanged"].contains(&outcome.outcome.as_str()),
            "{outcome:?}"
        );
    }
    if let Ok(faults) = std::env::var("CPF_STORAGE_FETCH_FAULTS") {
        if faults.contains("uncertain") {
            assert_eq!(
                outcome
                    .warnings
                    .iter()
                    .filter(|w| w.starts_with("durability_uncertain:"))
                    .count(),
                1,
                "{outcome:?}"
            );
        }
        if faults == "status=io" {
            assert_eq!(
                outcome
                    .warnings
                    .iter()
                    .filter(|w| w.starts_with("status_not_written:"))
                    .count(),
                1,
                "{outcome:?}"
            );
            assert!(
                !outcome.findings.iter().any(|f| f.starts_with("status")),
                "{outcome:?}"
            );
        }
        if faults == "publish#1=link+cleanup" {
            assert_eq!(
                outcome
                    .warnings
                    .iter()
                    .filter(|w| w.starts_with("cleanup_pending:"))
                    .count(),
                1,
                "{outcome:?}"
            );
        }
    }
    assert!(
        outcome
            .warnings
            .iter()
            .all(|w| w.starts_with("edited_sample_kept:")
                || std::env::var_os("CPF_FETCH_EXPECT_OUTCOME").is_some()),
        "{outcome:?}"
    );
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
fn bytes(root: &Directory, path: &str) -> Option<Vec<u8>> {
    match fs::read(root.path(path)) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => panic!("read {path}: {error}"),
    }
}
fn assert_clean(root: &Directory) {
    assert!(!root.path(fetch("journal.toml")).exists());
    for parent in [".cpforge/downloads", ".cpforge/staging"] {
        match fs::read_dir(root.path(parent)) {
            Ok(entries) => assert_eq!(entries.count(), 0, "leftovers in {parent}"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("inspect {parent}: {error}"),
        }
    }
    // Exclude the lock: Windows forbids reading it while the fetch barrier holds it.
    for parent in ["problems", ".cpforge/fetch"] {
        assert!(
            tree(&root.path(parent))
                .keys()
                .all(|p| !p.split('/').any(|n| n.starts_with(".cpf-tmp-")))
        );
    }
}
fn recovered(
    root: &Directory,
    reference: &Directory,
    initial: &Directory,
    scenario: Scenario,
    cell: &Cell,
) {
    assert_clean(root);
    if scenario != Scenario::C {
        assert_eq!(
            bytes(root, &problem("src/main.cpp")),
            bytes(initial, &problem("src/main.cpp"))
        );
    }
    let expected = if cell.committed { reference } else { initial };
    assert_eq!(
        bytes(root, &problem("tests.toml")),
        bytes(expected, &problem("tests.toml"))
    );
    assert_eq!(
        bytes(root, &problem("problem.toml")),
        bytes(
            if cell.interrupted { initial } else { expected },
            &problem("problem.toml")
        )
    );
    for path in ["cpforge.toml", "user.toml"] {
        assert_eq!(bytes(root, path), bytes(initial, path));
    }
    let mut files = tree(&initial.path(problem("tests")));
    let upstream = tree(&reference.path(problem("tests")));
    for name in scenario.planned().iter().take(cell.files) {
        files.insert((*name).into(), upstream[*name].clone());
    }
    if cell.aborted {
        files.insert("sample-2.r2.ans".into(), b"user file".to_vec());
    }
    assert_eq!(tree(&root.path(problem("tests"))), files);
    let records = histories(root);
    if cell.committed || cell.aborted {
        assert_eq!(records, histories(reference));
    } else if cell.files == 0 {
        assert!(records.is_empty());
    } else {
        assert_eq!(records.len(), 1);
        let h = document(root, &fetch(&format!("txn-{TXN}.toml")));
        let reference = document(reference, &fetch(&format!("txn-{TXN}.toml")));
        assert_eq!(h["outcome"].as_str(), Some("rolled_back"));
        for key in ["schema", "txn", "identity", "fetched_at", "url", "pair"] {
            assert_eq!(
                h.get(key).map(ToString::to_string),
                reference.get(key).map(ToString::to_string)
            );
        }
        let files = h["file"].as_array_of_tables().unwrap();
        assert_eq!(files.len(), cell.files);
        for (file, name) in files.iter().zip(scenario.planned()) {
            assert_eq!(
                file["path"].as_str(),
                Some(format!("tests/{name}").as_str())
            );
            assert_eq!(
                file["sha256"].as_str(),
                Some(hash(&upstream[*name]).as_str())
            );
            assert_eq!(file["role"].as_str(), Some("unreferenced"));
            let original = reference["file"]
                .as_array_of_tables()
                .unwrap()
                .iter()
                .find(|f| f["path"].as_str() == file["path"].as_str())
                .unwrap();
            for key in ["side", "ordinal"] {
                assert_eq!(file[key].to_string(), original[key].to_string());
            }
        }
    }
    if cell.journal {
        let status = document(root, &fetch("status.toml"));
        assert_eq!(status["txn"].as_str(), Some(TXN));
        assert_eq!(
            status["outcome"].as_str(),
            Some(if cell.committed {
                "committed"
            } else {
                "rolled_back"
            })
        );
        assert_eq!(status["recovered"].as_bool(), Some(true));
        if cell.interrupted_finding {
            assert!(
                status
                    .get("finding")
                    .and_then(Item::as_array_of_tables)
                    .unwrap()
                    .iter()
                    .any(|f| f["kind"].as_str() == Some("metadata_not_applied:interrupted"))
            );
        }
    } else if !cell.committed {
        assert!(!root.path(fetch("status.toml")).exists());
    }
}

#[derive(Clone)]
struct Cell {
    point: String,
    files: usize,
    committed: bool,
    interrupted: bool,
    interrupted_finding: bool,
    journal: bool,
    aborted: bool,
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
            interrupted_finding: interrupted,
            journal,
            aborted: false,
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
fn cells_for(scenario: Scenario) -> Vec<Cell> {
    let mut cells = cells();
    match scenario {
        Scenario::C => {
            cells.retain(|cell| {
                [
                    "fetch.area_created",
                    "fetch.prepared",
                    "fetch.downloaded",
                    "fetch.revalidated",
                    "fetch.journal_published",
                    "fetch.history_published",
                    "fetch.status_replaced",
                    "fetch.journal_unlinked",
                    "fetch.journal_removed",
                    "fetch.area_renamed",
                ]
                .contains(&cell.point.as_str())
            });
            for (point, committed) in [
                ("fetch.staged", false),
                ("dir_noclobber.staging_synced", false),
                ("dir_noclobber.renamed", true),
                ("fetch.problem_published", true),
            ] {
                cells.push(Cell {
                    point: point.into(),
                    files: if committed { 6 } else { 0 },
                    committed,
                    interrupted: false,
                    interrupted_finding: false,
                    journal: true,
                    aborted: false,
                    recovery: if committed {
                        vec!["history_published"]
                    } else {
                        vec![]
                    },
                });
            }
        }
        Scenario::R => {}
        Scenario::M => {
            cells.retain(|c| !c.point.contains('#') && c.point != "fetch.files_published");
            for cell in &mut cells {
                cell.files = 0;
                if cell.point == "fetch.journal_published" {
                    cell.committed = true;
                    cell.recovery = vec![
                        "catalog_validated",
                        "catalog_committed",
                        "metadata_prepared",
                        "metadata_validated",
                        "metadata_committed",
                        "history_published",
                    ];
                }
            }
        }
        Scenario::A => {
            cells.retain(|c| {
                !c.point.starts_with("file_noclobber.") && !c.point.starts_with("fetch.metadata_")
            });
            for cell in &mut cells {
                cell.recovery.retain(|p| !p.starts_with("metadata_"));
                if cell.point == "fetch.file_published#6" || cell.point == "fetch.files_published" {
                    cell.recovery.insert(0, "catalog_created");
                }
            }
            let mut created = cells
                .iter()
                .find(|c| c.point == "fetch.catalog_validated")
                .unwrap()
                .clone();
            created.point = "fetch.catalog_created".into();
            cells.push(created);
        }
        Scenario::X => {
            cells.retain(|c| {
                [
                    "fetch.area_created",
                    "fetch.prepared",
                    "fetch.downloaded",
                    "fetch.revalidated",
                    "fetch.journal_published",
                ]
                .contains(&c.point.as_str())
                    || (1..=3).any(|i| {
                        c.point == format!("fetch.before_publish#{i}")
                            || c.point == format!("fetch.file_published#{i}")
                    })
            });
            cells.push(Cell {
                point: "fetch.abort_recorded".into(),
                files: 3,
                committed: false,
                interrupted: false,
                interrupted_finding: false,
                journal: true,
                aborted: true,
                recovery: vec![],
            });
        }
    }
    cells
}
fn collision(root: &Directory, crash: Option<&str>) {
    let mut cmd = Scenario::X.command(root, TXN);
    cmd.env("CPF_FETCH_EXPECT_FAILED", "1")
        .env("CPF_STORAGE_PAUSE_AT", "fetch.before_publish#4");
    if let Some(point) = crash {
        cmd.env("CPF_STORAGE_CRASH_AT", point);
    }
    let mut child = spawn(root, &mut cmd);
    paused(root, &mut child, "CPF-PAUSED fetch.before_publish#4");
    write(root, &problem("tests/sample-2.r2.ans"), b"user file");
    fs::write(root.path("fetch.before_publish#4.release"), b"release").unwrap();
    if crash.is_none() && root.path("real-fetch").exists() {
        // The CLI reports a failed transaction with the workspace exit code.
        let mut child = child;
        let until = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= until {
                let _ = child.kill();
                let _ = child.wait();
                panic!("real fetch abort watchdog");
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(status.code(), Some(8));
        let log = fs::read_to_string(root.path("driver.log")).unwrap();
        let doc: serde_json::Value =
            serde_json::from_str(log.lines().find(|line| line.starts_with('{')).unwrap()).unwrap();
        assert_eq!(doc["problems"][0]["outcome"], "failed");
    } else {
        wait(root, child, crash.is_none());
    }
}
fn killed_for(root: &Directory, scenario: Scenario, cell: &Cell) {
    if cell.aborted {
        collision(root, Some(&cell.point));
    } else {
        let child = spawn(
            root,
            scenario
                .command(root, TXN)
                .env("CPF_STORAGE_CRASH_AT", &cell.point),
        );
        wait(root, child, false);
    }
    assert!(
        fs::read_to_string(root.path("driver.log"))
            .unwrap()
            .contains(&format!("CPF-CRASH-AT {}", cell.point))
    );
}
fn killed(root: &Directory, cell: &Cell) {
    killed_for(root, Scenario::R, cell);
}

fn recover_via_fsck(root: &Directory) {
    // Clean reclaims scratch only; even a fully published transaction stays pending.
    let before = tree(&root.path(format!(".cpforge/fetch/{NAME}")));
    let catalog = bytes(root, &problem("tests.toml"));
    let metadata = bytes(root, &problem("problem.toml"));
    maintenance(root, &["clean", "--apply"]);
    assert_eq!(tree(&root.path(format!(".cpforge/fetch/{NAME}"))), before);
    assert_eq!(bytes(root, &problem("tests.toml")), catalog);
    assert_eq!(bytes(root, &problem("problem.toml")), metadata);
    assert!(tree(&root.path(".cpforge/downloads")).is_empty());
    maintenance(root, &["fsck", "--apply"]);
}
fn assert_idempotent_fsck(root: &Directory) {
    let before = tree(&root.path("problems"));
    let fetch_before = tree(&root.path(".cpforge/fetch"));
    maintenance(root, &["fsck", "--apply"]);
    assert_eq!(tree(&root.path("problems")), before);
    assert_eq!(tree(&root.path(".cpforge/fetch")), fetch_before);
    assert_clean(root);
}
// Copy only user state and fetch provenance. The paused source's lock must
// never be opened by the observer, especially on Windows.
fn next_fixture(root: &Directory) -> Directory {
    let next = Directory::new();
    for path in ["cpforge.toml", "user.toml"] {
        write(&next, path, bytes(root, path).unwrap());
    }
    for parent in ["problems", ".cpforge/fetch"] {
        for (path, bytes) in tree(&root.path(parent)) {
            write(&next, &format!("{parent}/{path}"), bytes);
        }
    }
    if root.path("real-fetch").exists() {
        for name in ["real-fetch", "replay.json"] {
            write(&next, name, bytes(root, name).unwrap());
        }
    }
    next
}
fn file_signatures(doc: &DocumentMut) -> Vec<(i64, String, String, String)> {
    doc.get("file")
        .and_then(Item::as_array_of_tables)
        .into_iter()
        .flatten()
        .map(|f| {
            (
                f["ordinal"].as_integer().unwrap(),
                f["side"].as_str().unwrap().into(),
                f["sha256"].as_str().unwrap().into(),
                f["role"].as_str().unwrap().into(),
            )
        })
        .collect()
}
#[allow(clippy::too_many_arguments)] // Independent before/after expectations share the paused child.
fn assert_followup(
    root: &Directory,
    scenario: Scenario,
    cell: &Cell,
    reference: &Directory,
    before: &BTreeMap<String, Vec<u8>>,
    history_before: &BTreeMap<String, Vec<u8>>,
    child: Child,
) {
    let next = next_fixture(root);
    let expected_child = spawn(&next, &mut scenario.command(&next, NEXT));
    wait(&next, expected_child, true);
    let old_tests = tree(&root.path(problem("tests")));
    fs::write(root.path("fetch.after_reconcile.release"), b"release").unwrap();
    wait(root, child, true);
    assert_clean(root);
    assert_eq!(tree(&root.path("problems")), tree(&next.path("problems")));
    assert_eq!(
        tree(&root.path(".cpforge/fetch")),
        tree(&next.path(".cpforge/fetch"))
    );
    for (name, bytes) in &old_tests {
        assert_eq!(
            fs::read(root.path(problem(&format!("tests/{name}")))).unwrap(),
            *bytes
        );
    }
    for (name, bytes) in history_before {
        assert_eq!(histories(root)[name], *bytes);
    }
    let status = document(root, &fetch("status.toml"));
    if cell.committed && !cell.interrupted {
        assert_eq!(status["outcome"].as_str(), Some("unchanged"));
        assert_eq!(tree(&root.path("problems")), *before);
        assert_eq!(histories(root), *history_before);
        return;
    }
    assert_eq!(status["outcome"].as_str(), Some("committed"));
    let history = document(root, &fetch(&format!("txn-{NEXT}.toml")));
    assert_eq!(history["outcome"].as_str(), Some("committed"));
    assert_eq!(history["identity"].as_str(), Some(ID));
    assert_eq!(history["fetched_at"].as_str(), Some(TIME));
    assert_eq!(history["url"].as_str(), Some(URL));
    assert_eq!(
        document(root, &problem("problem.toml"))["problem"]["title"].as_str(),
        Some("New")
    );
    if cell.interrupted || scenario == Scenario::M {
        // The next fetch repairs metadata without publishing any test side.
        assert_eq!(tree(&root.path(problem("tests"))), old_tests);
        assert!(file_signatures(&history).is_empty());
        let mut catalog = document(reference, &problem("tests.toml"));
        catalog["fetch"]["txn"] = value(NEXT);
        assert_eq!(
            document(root, &problem("tests.toml")).to_string(),
            catalog.to_string()
        );
        return;
    }
    let reference_history = document(reference, &fetch(&format!("txn-{TXN}.toml")));
    // Row 23's reference is failed; its successful pair/file reference is R.
    let successful = cell.aborted.then(|| {
        let successful = matrix_fixture(Scenario::R, root.path("real-fetch").exists());
        let child = spawn(&successful, &mut Scenario::R.command(&successful, TXN));
        wait(&successful, child, true);
        successful
    });
    let reference_history = if let Some(successful) = &successful {
        document(successful, &fetch(&format!("txn-{TXN}.toml")))
    } else {
        reference_history
    };
    assert_eq!(
        history.get("pair").map(ToString::to_string),
        reference_history.get("pair").map(ToString::to_string)
    );
    assert_eq!(
        file_signatures(&history),
        file_signatures(&reference_history)
    );
    // Choose names independently from the recovered directory: every leftover
    // side reserves the entire stem, including the injected user answer.
    let mut expected_files = old_tests.clone();
    let mut occupied = old_tests;
    let mut chosen = Vec::new();
    for pair in scenario.planned().as_chunks::<2>().0 {
        let ordinal = pair[0]
            .strip_prefix("sample-")
            .unwrap()
            .split('.')
            .next()
            .unwrap();
        let added = matches!(scenario, Scenario::C | Scenario::A) || ordinal == "3";
        let stem = (if added { 1 } else { 2 }..)
            .map(|r| {
                if r == 1 {
                    format!("sample-{ordinal}")
                } else {
                    format!("sample-{ordinal}.r{r}")
                }
            })
            .find(|s| {
                !occupied.contains_key(&format!("{s}.in"))
                    && !occupied.contains_key(&format!("{s}.ans"))
            })
            .unwrap();
        for ext in ["in", "ans"] {
            let name = format!("{stem}.{ext}");
            occupied.insert(name.clone(), Vec::new());
            chosen.push(format!("tests/{name}"));
        }
    }
    let published: Vec<_> = history["file"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .filter(|f| f["role"].as_str() != Some("superseded"))
        .map(|f| f["path"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(published, chosen);
    let parsed = scenario.parsed();
    for file in history["file"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .filter(|f| f["role"].as_str() != Some("superseded"))
    {
        let ordinal = file["ordinal"].as_integer().unwrap() as usize;
        let side = usize::from(file["side"].as_str() == Some("answer"));
        let path = file["path"]
            .as_str()
            .unwrap()
            .strip_prefix("tests/")
            .unwrap();
        expected_files.insert(path.into(), parsed.samples[ordinal - 1][side].clone());
    }
    assert_eq!(tree(&root.path(problem("tests"))), expected_files);
    let catalog = document(root, &problem("tests.toml"));
    let mut expected = if cell.aborted {
        document(successful.as_ref().unwrap(), &problem("tests.toml"))
    } else {
        document(reference, &problem("tests.toml"))
    };
    expected["fetch"]["txn"] = value(NEXT);
    for entry in expected["test"]
        .as_array_of_tables_mut()
        .unwrap()
        .iter_mut()
    {
        for side in ["input", "answer"] {
            let path = entry[side].as_str().unwrap();
            if let Some(index) = scenario
                .planned()
                .iter()
                .position(|name| path == format!("tests/{name}"))
            {
                if side == "input" && (matches!(scenario, Scenario::C | Scenario::A) || index == 4)
                {
                    entry["id"] = value(
                        chosen[index]
                            .strip_prefix("tests/")
                            .unwrap()
                            .strip_suffix(".in")
                            .unwrap(),
                    );
                }
                entry[side] = value(&chosen[index]);
            }
        }
        if entry["download"]["txn"].as_str() == Some(TXN) {
            entry["download"]["txn"] = value(NEXT);
        }
    }
    assert_eq!(catalog.to_string(), expected.to_string());
}
fn matrix_fixture(scenario: Scenario, real: bool) -> Directory {
    let root = scenario.fixture();
    if real {
        let parsed = scenario.parsed();
        let mut page = String::from(
            "<span class='h2'>A - New</span><p>Time Limit: 2 sec / Memory Limit: 1024 MB</p><div id='task-statement'><span class='lang-en'>",
        );
        use std::fmt::Write as _;
        for (index, pair) in parsed.samples.iter().enumerate() {
            let ordinal = index + 1;
            write!(page, "<section><h3>Sample Input {ordinal}</h3><pre>{}</pre></section><section><h3>Sample Output {ordinal}</h3><pre>{}</pre></section>", std::str::from_utf8(&pair[0]).unwrap(), std::str::from_utf8(&pair[1]).unwrap()).unwrap();
        }
        page.push_str("</span></div>");
        write(&root, "replay.json", serde_json::to_vec(&serde_json::json!([{"url":URL,"conditional":false,"status":200,"headers":[["content-type","text/html; charset=utf-8"]],"body":page}])).unwrap());
        write(&root, "real-fetch", b"real binary replay");
    }
    root
}

fn matrix(scenario: Scenario, real: bool) {
    matrix_part(scenario, real, 0, 1);
}

fn matrix_part(scenario: Scenario, real: bool, part: usize, parts: usize) {
    assert!(part < parts);
    let reference = matrix_fixture(scenario, real);
    if scenario == Scenario::X {
        collision(&reference, None);
    } else {
        let child = spawn(&reference, &mut scenario.command(&reference, TXN));
        wait(&reference, child, true);
    }
    let successful = matrix_fixture(Scenario::R, real);
    let child = spawn(&successful, &mut Scenario::R.command(&successful, TXN));
    wait(&successful, child, true);
    let initial = matrix_fixture(scenario, real);
    let cells = cells_for(scenario);
    let expected_counts = match scenario {
        Scenario::C => (14, 2),
        Scenario::R if cfg!(target_os = "linux") => (34, 46),
        Scenario::R => (28, 35),
        Scenario::M => (15, 19),
        Scenario::A => (26, 25),
        Scenario::X => (12, 5),
    };
    assert_eq!(
        (
            cells.len(),
            cells.iter().map(|c| c.recovery.len()).sum::<usize>()
        ),
        expected_counts
    );
    // Keep each cell's fetch/fsck and reconciliation kills together. The
    // strided slices cover the original ordered cell list exactly once.
    for cell in cells.into_iter().skip(part).step_by(parts) {
        // X's early cells have R's successful bytes; only row 23 has U and a failed record.
        let reference = if scenario == Scenario::X && !cell.aborted {
            &successful
        } else {
            &reference
        };
        for via_fetch in [true, false] {
            let root = matrix_fixture(scenario, real);
            killed_for(&root, scenario, &cell);
            if via_fetch {
                let mut child = spawn(
                    &root,
                    scenario
                        .command(&root, NEXT)
                        .env("CPF_STORAGE_PAUSE_AT", "fetch.after_reconcile"),
                );
                paused(&root, &mut child, "CPF-PAUSED fetch.after_reconcile");
                recovered(&root, reference, &initial, scenario, &cell);
                let before = tree(&root.path("problems"));
                let history_before = histories(&root);
                assert_followup(
                    &root,
                    scenario,
                    &cell,
                    reference,
                    &before,
                    &history_before,
                    child,
                );
            } else {
                recover_via_fsck(&root);
                recovered(&root, reference, &initial, scenario, &cell);
            }
            assert_idempotent_fsck(&root);
        }
        for point in &cell.recovery {
            let root = matrix_fixture(scenario, real);
            killed_for(&root, scenario, &cell);
            maintenance(&root, &["clean", "--apply"]);
            let child = spawn(
                &root,
                command(&root, false, NEXT)
                    .args(["--config", "user.toml", "fsck", "--apply"])
                    .env("CPF_STORAGE_CRASH_AT", format!("fetch_reconcile.{point}")),
            );
            wait(&root, child, false);
            assert!(
                fs::read_to_string(root.path("driver.log"))
                    .unwrap()
                    .contains(&format!("CPF-CRASH-AT fetch_reconcile.{point}"))
            );
            maintenance(&root, &["fsck", "--apply"]);
            let mut expected = cell.clone();
            expected.interrupted |= ["metadata_prepared", "metadata_validated"].contains(point);
            expected.interrupted_finding = expected.interrupted && *point != "history_published";
            expected.journal = true;
            recovered(&root, reference, &initial, scenario, &expected);
            assert_idempotent_fsck(&root);
        }
    }
}

#[test]
fn creation_crash_matrix_and_reconciliation_kills() {
    matrix(Scenario::C, false);
}
#[test]
fn refetch_crash_matrix_r_and_reconciliation_kills_part_1_of_4() {
    matrix_part(Scenario::R, false, 0, 4);
}
#[test]
fn refetch_crash_matrix_r_and_reconciliation_kills_part_2_of_4() {
    matrix_part(Scenario::R, false, 1, 4);
}
#[test]
fn refetch_crash_matrix_r_and_reconciliation_kills_part_3_of_4() {
    matrix_part(Scenario::R, false, 2, 4);
}
#[test]
fn refetch_crash_matrix_r_and_reconciliation_kills_part_4_of_4() {
    matrix_part(Scenario::R, false, 3, 4);
}
#[test]
fn metadata_crash_matrix_m_and_reconciliation_kills() {
    matrix(Scenario::M, false);
}
#[test]
fn missing_catalog_crash_matrix_a_and_reconciliation_kills_part_1_of_4() {
    matrix_part(Scenario::A, false, 0, 4);
}
#[test]
fn missing_catalog_crash_matrix_a_and_reconciliation_kills_part_2_of_4() {
    matrix_part(Scenario::A, false, 1, 4);
}
#[test]
fn missing_catalog_crash_matrix_a_and_reconciliation_kills_part_3_of_4() {
    matrix_part(Scenario::A, false, 2, 4);
}
#[test]
fn missing_catalog_crash_matrix_a_and_reconciliation_kills_part_4_of_4() {
    matrix_part(Scenario::A, false, 3, 4);
}
#[test]
fn collision_crash_matrix_x_and_reconciliation_kills() {
    matrix(Scenario::X, false);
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

#[path = "cli_fetch_transaction/maintenance.rs"]
mod maintenance_tests;

#[path = "cli_fetch_transaction/creation.rs"]
mod creation_tests;

#[path = "cli_fetch_transaction/refetch.rs"]
mod refetch_tests;

#[cfg(feature = "http-test-hooks")]
fn real_fetch_matrix_part(part: usize) {
    for scenario in [
        Scenario::C,
        Scenario::R,
        Scenario::M,
        Scenario::A,
        Scenario::X,
    ] {
        matrix_part(scenario, true, part, 4);
    }
}

#[cfg(feature = "http-test-hooks")]
#[test]
fn real_fetch_crash_matrix_matches_allowed_states_part_1_of_4() {
    real_fetch_matrix_part(0);
}
#[cfg(feature = "http-test-hooks")]
#[test]
fn real_fetch_crash_matrix_matches_allowed_states_part_2_of_4() {
    real_fetch_matrix_part(1);
}
#[cfg(feature = "http-test-hooks")]
#[test]
fn real_fetch_crash_matrix_matches_allowed_states_part_3_of_4() {
    real_fetch_matrix_part(2);
}
#[cfg(feature = "http-test-hooks")]
#[test]
fn real_fetch_crash_matrix_matches_allowed_states_part_4_of_4() {
    real_fetch_matrix_part(3);
}
