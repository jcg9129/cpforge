use super::*;
use crate::selection::{self, SelectionError, Source};
use crate::storage::{WorkspaceLock, fetch::engine::ParsedProblem};

#[derive(Debug)]
struct Directory(PathBuf);
impl Directory {
    fn new(layout: Layout) -> Self {
        let mut random = [0; 16];
        getrandom::fill(&mut random).unwrap();
        let path = std::env::temp_dir().join(format!(
            "cpforge-layout-{:032x}",
            u128::from_le_bytes(random)
        ));
        fs::create_dir(&path).unwrap();
        let directory = Self(storage::paths::plain(&fs::canonicalize(path).unwrap()));
        directory.write(Path::new("cpforge.toml"), "schema = 1\n");
        directory.write(
            &Path::new(".cpforge").join("layout.toml"),
            &format!("schema = 1\nlayout = '{}'\n", layout.as_str()),
        );
        directory
    }
    fn write(&self, relative: &Path, text: &str) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn problem(&self, layout: Layout, id: &str) -> PathBuf {
        let identity = ProblemIdentity::parse(id).unwrap();
        let path = problem_dir(&self.0, layout, &identity);
        self.write(
            &path.join("problem.toml"),
            &format!("schema=1\n[problem]\nid='{id}'\n"),
        );
        fs::create_dir(path.join("nested")).unwrap();
        path
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn mapping_and_inverse_preserve_keys() {
    for (text, flat, site) in [
        ("local:two-sum", "two-sum", ["local", "two-sum"]),
        (
            "local:atcoder-abc086_a",
            "atcoder-abc086_a",
            ["local", "atcoder-abc086_a"],
        ),
        (
            "atcoder:abc086_a",
            "atcoder-abc086_a",
            ["atcoder", "abc086_a"],
        ),
        ("cses:1068", "cses-1068", ["cses", "1068"]),
        ("kattis:pebbles", "kattis-pebbles", ["kattis", "pebbles"]),
        ("projecteuler:1", "projecteuler-1", ["projecteuler", "1"]),
        ("qoj:1", "qoj-1", ["qoj", "1"]),
        ("ucup:1", "ucup-1", ["ucup", "1"]),
        ("uoj:1", "uoj-1", ["uoj", "1"]),
        ("usaco:1", "usaco-1", ["usaco", "1"]),
        ("usaco:999999", "usaco-999999", ["usaco", "999999"]),
        ("loj:1", "loj-1", ["loj", "1"]),
        ("boj:1000", "boj-1000", ["boj", "1000"]),
        ("eolymp:73", "eolymp-73", ["eolymp", "73"]),
        (
            "ojuz:APIO14_lamps",
            "ojuz-APIO14_lamps",
            ["ojuz", "APIO14_lamps"],
        ),
        ("spoj:TEST", "spoj-TEST", ["spoj", "TEST"]),
        ("tioj:1001", "tioj-1001", ["tioj", "1001"]),
        ("ntucpc:1001", "ntucpc-1001", ["ntucpc", "1001"]),
        ("nthu:1001", "nthu-1001", ["nthu", "1001"]),
        (
            "toph:synthetic-edge",
            "toph-synthetic-edge",
            ["toph", "synthetic-edge"],
        ),
        ("matcom:17", "matcom-17", ["matcom", "17"]),
        ("nzoi:1040", "nzoi-1040", ["nzoi", "1040"]),
        (
            "codechef:SUMSTAR",
            "codechef-SUMSTAR",
            ["codechef", "SUMSTAR"],
        ),
        ("zerojudge:b321", "zerojudge-b321", ["zerojudge", "b321"]),
        ("informatics:1", "informatics-1", ["informatics", "1"]),
        ("szkopul:18l", "szkopul-18l", ["szkopul", "18l"]),
        ("szkopul:_", "szkopul-_", ["szkopul", "_"]),
        ("szkopul:-", "szkopul--", ["szkopul", "-"]),
        ("szkopul:Ab_-", "szkopul-Ab_-", ["szkopul", "Ab_-"]),
        ("luogu:P1001", "luogu-P1001", ["luogu", "P1001"]),
        ("quera:368743", "quera-368743", ["quera", "368743"]),
        ("quera:999999999", "quera-999999999", ["quera", "999999999"]),
        ("luogu:CF1A", "luogu-CF1A", ["luogu", "CF1A"]),
        (
            "luogu:AT_abc300_a",
            "luogu-AT_abc300_a",
            ["luogu", "AT_abc300_a"],
        ),
        ("aoj:ITP1_2_A", "aoj-ITP1_2_A", ["aoj", "ITP1_2_A"]),
        ("aoj:0002", "aoj-0002", ["aoj", "0002"]),
        ("qoj:9999999", "qoj-9999999", ["qoj", "9999999"]),
        ("ucup:9999999", "ucup-9999999", ["ucup", "9999999"]),
        ("uoj:9999999", "uoj-9999999", ["uoj", "9999999"]),
        ("loj:9999999", "loj-9999999", ["loj", "9999999"]),
        ("infoarena:suma", "infoarena-suma", ["infoarena", "suma"]),
        ("koistudy:1", "koistudy-1", ["koistudy", "1"]),
        ("jutge:P10047", "jutge-P10047", ["jutge", "P10047"]),
        ("dotcpp:1000", "dotcpp-1000", ["dotcpp", "1000"]),
        ("ecnu:1", "ecnu-1", ["ecnu", "1"]),
        (
            "aceptaelreto:100",
            "aceptaelreto-100",
            ["aceptaelreto", "100"],
        ),
        ("poj:1000", "poj-1000", ["poj", "1000"]),
        ("hackerrank:a-b", "hackerrank-a-b", ["hackerrank", "a-b"]),
        (
            "hackerrank:c.a-b",
            "hackerrank-c.a-b",
            ["hackerrank", "c.a-b"],
        ),
        (
            "hackerearth:synthetic-sum",
            "hackerearth-synthetic-sum",
            ["hackerearth", "synthetic-sum"],
        ),
        ("hackerearth:c.a", "hackerearth-c.a", ["hackerearth", "c.a"]),
        (
            "algotester:40500",
            "algotester-40500",
            ["algotester", "40500"],
        ),
        ("timus:1000", "timus-1000", ["timus", "1000"]),
        ("dmoj:sum1", "dmoj-sum1", ["dmoj", "sum1"]),
        ("mcpt:sum1", "mcpt-sum1", ["mcpt", "sum1"]),
        ("husc:sum1", "husc-sum1", ["husc", "sum1"]),
        (
            "laptrinhonline:sum1",
            "mcpt:sum1",
            "laptrinhonline-sum1",
            ["laptrinhonline", "sum1"],
        ),
        ("yukicoder:123", "yukicoder-123", ["yukicoder", "123"]),
        (
            "librarychecker:a_plus_b",
            "librarychecker-a_plus_b",
            ["librarychecker", "a_plus_b"],
        ),
        (
            "yukicoder:9999999",
            "yukicoder-9999999",
            ["yukicoder", "9999999"],
        ),
        ("cses:510-a", "cses-510-a", ["cses", "510-a"]),
        ("cses:510", "cses-510", ["cses", "510"]),
        (
            "codeforces:1950-a",
            "codeforces-1950-a",
            ["codeforces", "1950-a"],
        ),
        (
            "codeforces:gym100001-a",
            "codeforces-gym100001-a",
            ["codeforces", "gym100001-a"],
        ),
        ("codeforces:1950", "codeforces-1950", ["codeforces", "1950"]),
        (
            "codeforces:gym100001",
            "codeforces-gym100001",
            ["codeforces", "gym100001"],
        ),
    ] {
        let identity = ProblemIdentity::parse(text).unwrap();
        assert_eq!(identity.name().as_str(), flat);
        for layout in [Layout::Flat, Layout::Site] {
            let relative = if layout == Layout::Flat {
                PathBuf::from(flat)
            } else {
                site.iter().collect()
            };
            assert_eq!(
                problem_dir(Path::new("root"), layout, &identity),
                Path::new("root").join("problems").join(&relative)
            );
            assert_eq!(
                contest_dir(Path::new("root"), layout, &identity),
                Path::new("root").join("contests").join(&relative)
            );
            if layout == Layout::Site {
                assert_eq!(problem_at(layout, &relative), Some(identity.clone()));
            } else {
                assert_eq!(
                    problem_at(layout, &relative).unwrap().name(),
                    identity.name()
                );
            }
        }
    }
    for parts in [
        &[][..],
        &["local"][..],
        &["other", "p"][..],
        &["atcoder", "ABC086_A"][..],
        &["cses", "01"][..],
        &["cses", "510-A"][..],
        &["cses", "510-"][..],
        &["cses", "0-a"][..],
        &["cses", "510-abcde"][..],
        &["codeforces", "1950-A"][..],
        &["codeforces", "gym1-a"][..],
        &["yukicoder", "0"][..],
        &["yukicoder", "01"][..],
        &["yukicoder", "10000000"][..],
        &["qoj", "0"][..],
        &["ucup", "0"][..],
        &["uoj", "0"][..],
        &["boj", "0"][..],
        &["eolymp", "0"][..],
        &["eolymp", "073"][..],
        &["eolymp", "10000000"][..],
        &["spoj", "test"][..],
        &["spoj", "TOOLONG99"][..],
        &["boj", "01"][..],
        &["boj", "1000000"][..],
        &["usaco", "0"][..],
        &["usaco", "01"][..],
        &["usaco", "1000000"][..],
        &["loj", "0"][..],
        &["quera", "0"][..],
        &["quera", "01"][..],
        &["quera", "1000000000"][..],
        &["luogu", "p1001"][..],
        &["luogu", "P"][..],
        &["luogu", "P-1"][..],
        &["qoj", "01"][..],
        &["ucup", "01"][..],
        &["uoj", "01"][..],
        &["loj", "01"][..],
        &["qoj", "12345678"][..],
        &["ucup", "12345678"][..],
        &["uoj", "12345678"][..],
        &["loj", "12345678"][..],
        &["timus", "999"][..],
        &["timus", "10000"][..],
        &["timus", "0100"][..],
        &["dmoj", "Sum1"][..],
        &["dmoj", "a-b"][..],
        &["husc", "Sum1"][..],
        &["husc", "a-b"][..],
        &["husc", "abcdefghijklmnopqrstu"][..],
        &["mcpt", "Sum1"][..],
        &["mcpt", "a-b"][..],
        &["mcpt", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"][..],
        &["laptrinhonline", "Sum1"][..],
        &["laptrinhonline", "a-b"][..],
        &["kattis", "Pebbles"][..],
        &["kattis", "two-sum"][..],
        &["local", "p", "nested"][..],
        &["..", "p"][..],
    ] {
        let path = parts.iter().collect::<PathBuf>();
        assert!(problem_at(Layout::Site, &path).is_none(), "{path:?}");
    }
}

#[test]
fn binding_and_cwd_use_the_whole_location() {
    for layout in [Layout::Flat, Layout::Site] {
        let directory = Directory::new(layout);
        let root = &directory.0;
        let saved = directory.problem(layout, "local:saved");
        directory.write(
            &Path::new(".cpforge").join("state.toml"),
            "schema=1\ncurrent_problem='local:saved'\n",
        );
        for id in [
            "local:p",
            "atcoder:abc086_a",
            "cses:1068",
            "kattis:pebbles",
            "yukicoder:123",
            "dmoj:sum1",
            "laptrinhonline:sum1",
            "mcpt:sum1",
            "husc:sum1",
            "jutge:P10047",
            "timus:1000",
            "qoj:1",
            "ucup:1",
            "uoj:1",
            "usaco:1444",
            "loj:1",
            "luogu:P1001",
            "szkopul:Ab_-",
            "boj:1000",
            "eolymp:73",
            "ojuz:APIO14_lamps",
            "spoj:TEST",
            "tioj:1001",
            "ntucpc:1001",
            "nthu:1001",
            "toph:synthetic-edge",
            "matcom:17",
            "nzoi:1040",
            "codechef:SUMSTAR",
            "zerojudge:b321",
            "informatics:1",
            "luogu:CF1A",
            "aoj:ITP1_2_A",
            "librarychecker:a_plus_b",
            "projecteuler:1",
            "codeforces:1950-a",
            "codeforces:gym100001-a",
        ] {
            let path = directory.problem(layout, id);
            for cwd in [&path, &path.join("nested")] {
                let selected = selection::resolve(root, cwd, None).unwrap();
                assert_eq!(selected.identity.to_string(), id);
                assert_eq!(selected.dir, path);
                assert_eq!(selected.source, Source::Cwd);
            }
            let selected = selection::resolve(root, path.parent().unwrap(), None).unwrap();
            assert_eq!(selected.dir, saved);
            assert_eq!(selected.source, Source::Saved);
            let key = ProblemIdentity::parse(id).unwrap().name().to_string();
            assert_eq!(selection::lookup(root, &key).unwrap().dir, path);
            fs::write(path.join("problem.toml"), "[problem]\nid='local:wrong'\n").unwrap();
            assert!(matches!(
                selection::lookup(root, id),
                Err(SelectionError::Collision {
                    reason: crate::names::CollisionReason::IdentityMismatch,
                    ..
                })
            ));
        }
        for cwd in [root.clone(), root.join("problems")] {
            assert_eq!(
                selection::resolve(root, &cwd, None).unwrap().source,
                Source::Saved
            );
        }
    }
}

#[test]
fn a_group_alone_never_selects_a_problem_and_other_layouts_do_not_resolve() {
    let directory = Directory::new(Layout::Site);
    let root = &directory.0;
    fs::create_dir_all(root.join("problems").join("local")).unwrap();
    assert!(matches!(
        selection::resolve(root, &root.join("problems").join("local"), None),
        Err(SelectionError::NoSelection)
    ));
    let flat = directory.problem(Layout::Flat, "local:p");
    assert!(matches!(
        selection::lookup(root, "p"),
        Err(SelectionError::NotFound { .. })
    ));
    let (valid, findings) = crate::organisation_read::problems(root).unwrap();
    assert!(valid.is_empty());
    assert!(
        findings
            .iter()
            .any(|s| s.path == flat.strip_prefix(root).unwrap())
    );
    let directory = Directory::new(Layout::Flat);
    directory.problem(Layout::Site, "local:p");
    assert!(matches!(
        selection::lookup(&directory.0, "p"),
        Err(SelectionError::NotFound { .. })
    ));
    assert!(
        crate::organisation_read::problems(&directory.0)
            .unwrap()
            .0
            .is_empty()
    );
}

#[test]
fn inventories_scope_collisions_to_each_parent_and_keep_strays() {
    let directory = Directory::new(Layout::Site);
    directory.problem(Layout::Site, "local:abc086_a");
    directory.problem(Layout::Site, "atcoder:abc086_a");
    directory.problem(Layout::Site, "local:Case");
    directory.write(
        &Path::new("problems").join("stray").join("keep"),
        "user file",
    );
    let (valid, findings) = crate::organisation_read::problems(&directory.0).unwrap();
    assert_eq!(valid.len(), 3);
    assert_eq!(findings.len(), 1);
    assert!(findings[0].path.ends_with("stray"));
    assert!(selection::lookup(&directory.0, "local:abc086_a").is_ok());
    assert!(selection::lookup(&directory.0, "atcoder:abc086_a").is_ok());
    assert!(matches!(
        selection::lookup(&directory.0, "local:case"),
        Err(SelectionError::Collision {
            reason: crate::names::CollisionReason::DifferentSpelling,
            ..
        })
    ));
    let directory = Directory::new(Layout::Site);
    fs::create_dir_all(directory.0.join("problems").join("LOCAL")).unwrap();
    assert!(
        selection::lookup(&directory.0, "local:p")
            .unwrap_err()
            .to_string()
            .contains("group spelling collision")
    );
}

#[test]
fn layout_reader_ignores_unrelated_configuration_and_snapshots_once() {
    let directory = Directory::new(Layout::Site);
    directory.problem(Layout::Site, "local:p");
    directory.write(Path::new("cpforge.toml"), "[broken\n");
    assert!(selection::lookup(&directory.0, "local:p").is_ok());
    let record = Path::new(".cpforge").join("layout.toml");
    {
        let _scope = Scope::enter();
        assert_eq!(Layout::read(&directory.0).unwrap(), Layout::Site);
        directory.write(&record, "schema=1\nlayout='flat'\n");
        assert_eq!(Layout::read(&directory.0).unwrap(), Layout::Site);
    }
    assert_eq!(Layout::read(&directory.0).unwrap(), Layout::Flat);
    for text in [
        "schema=1\nlayout='other'\n",
        "schema=1\nlayout=1\n",
        "schema=1\nlayout=true\n",
        "schema=1\nlayout=[]\n",
        "schema=1\nlayout='site'\nunknown=true\n",
        "schema=1\n",
        "layout='site'\n",
        "schema=2\n",
        "[broken\n",
    ] {
        directory.write(&record, text);
        assert!(Layout::read(&directory.0).is_err(), "{text}");
        assert!(selection::resolve(&directory.0, &directory.0, None).is_err());
    }
    directory.write(&record, &"x".repeat(storage::RECORD_SIZE_LIMIT + 1));
    assert!(
        Layout::read(&directory.0)
            .unwrap_err()
            .to_string()
            .contains("size limit")
    );
    fs::remove_file(directory.0.join(&record)).unwrap();
    assert_eq!(Layout::read(&directory.0).unwrap(), Layout::Flat);
    fs::create_dir(directory.0.join(&record)).unwrap();
    assert!(Layout::read(&directory.0).is_err());
}

#[test]
fn layout_publication_preserves_user_configuration() {
    let directory = Directory::new(Layout::Flat);
    directory.write(Path::new("cpforge.toml"), "# user-owned\n[broken\n");
    let lock = WorkspaceLock::new(&directory.0).unwrap();
    let guard = lock.acquire("set layout").unwrap();
    Layout::Site.write(&guard).unwrap();
    assert_eq!(Layout::read(&directory.0).unwrap(), Layout::Site);
    assert_eq!(
        fs::read_to_string(directory.0.join("cpforge.toml")).unwrap(),
        "# user-owned\n[broken\n"
    );
}

#[test]
fn recovery_scans_both_layouts_without_reading_the_layout_record() {
    let oversized = "x".repeat(storage::RECORD_SIZE_LIMIT + 1);
    for contents in [
        None,
        Some("[broken\n"),
        Some("schema=2\n"),
        Some("schema=1\nlayout='other'\n"),
        Some(oversized.as_str()),
    ] {
        let directory = Directory::new(Layout::Flat);
        directory.write(Path::new("cpforge.toml"), "[broken\n");
        let record = directory.0.join(".cpforge").join("layout.toml");
        if let Some(contents) = contents {
            fs::write(&record, contents).unwrap();
        } else {
            fs::remove_file(&record).unwrap();
        }
        let temporary = format!(".cpf-tmp-{}", "a".repeat(32));
        let identity = ProblemIdentity::parse("local:p").unwrap();
        let mut locations = Vec::new();
        for layout in [Layout::Flat, Layout::Site] {
            let problem = problem_dir(&directory.0, layout, &identity);
            locations.push(problem.join("tests"));
            locations.push(problem);
            locations.push(contest_dir(&directory.0, layout, &identity));
        }
        for location in &locations {
            fs::create_dir_all(location).unwrap();
            fs::write(location.join(&temporary), b"leftover").unwrap();
            fs::write(location.join("keep"), b"user bytes").unwrap();
        }
        let lock = WorkspaceLock::new(&directory.0).unwrap();
        let guard = lock.acquire("recover both layouts").unwrap();
        assert!(
            guard.recovery_warning().is_none(),
            "{:?}",
            guard.recovery_warning()
        );
        for location in &locations {
            assert!(!location.join(&temporary).exists());
            assert_eq!(fs::read(location.join("keep")).unwrap(), b"user bytes");
        }
    }
}

#[test]
fn fetch_creation_refetch_and_temp_recovery_follow_layout() {
    for layout in [Layout::Flat, Layout::Site] {
        let directory = Directory::new(layout);
        let lock = WorkspaceLock::new(&directory.0).unwrap();
        let identity = ProblemIdentity::parse("cses:1068").unwrap();
        let target = problem_dir(&directory.0, layout, &identity);
        for _ in 0..2 {
            let attempt = storage::fetch::engine::Attempt::prepare(
                &lock,
                "cses:1068",
                "2026-11-23T10:15:00Z",
            )
            .unwrap();
            let out = attempt.finish(
                &lock,
                Ok(Box::new(ParsedProblem {
                    io: Some(crate::report::FileIo::default()),
                    identity: "cses:1068".into(),
                    url: "https://cses.fi/problemset/task/1068/".into(),
                    title: Some("Weird Algorithm".into()),
                    kind: Some("batch".into()),
                    time_ms: Some(1000),
                    memory_bytes: Some(512 << 20),
                    samples: vec![[b"3\n".to_vec(), b"3 10 5 16 8 4 2 1\n".to_vec()]],
                    checker: None,
                    attachment: None,
                    fetched_at: "2026-11-23T10:15:00Z".into(),
                })),
                "2026-11-23T10:15:00Z",
            );
            assert!(
                matches!(out.outcome.as_str(), "committed" | "unchanged"),
                "{out:?}"
            );
            assert!(target.join("problem.toml").is_file());
            assert!(target.join("tests").join("sample-1.ans").is_file());
            assert!(
                directory
                    .0
                    .join(".cpforge")
                    .join("fetch")
                    .join("cses-1068")
                    .is_dir()
            );
        }
        let temporary = format!(".cpf-tmp-{}", "a".repeat(32));
        fs::write(target.join(&temporary), b"leftover").unwrap();
        fs::write(target.join("tests").join(&temporary), b"leftover").unwrap();
        let guard = lock.acquire("recover layout temporaries").unwrap();
        assert!(
            guard.recovery_warning().is_none(),
            "{:?}",
            guard.recovery_warning()
        );
        assert!(!target.join(&temporary).exists());
        assert!(!target.join("tests").join(&temporary).exists());
    }
}

#[cfg(unix)]
#[test]
fn active_link_and_linked_group_use_mapped_paths() {
    for layout in [Layout::Flat, Layout::Site] {
        let directory = Directory::new(layout);
        let target = directory.problem(layout, "atcoder:abc086_a");
        directory.write(
            Path::new("cpforge.toml"),
            "[workspace]\nactive='editor/active'\n",
        );
        let lock = WorkspaceLock::new(&directory.0).unwrap();
        let guard = lock.acquire("point active link").unwrap();
        let identity = ProblemIdentity::parse("atcoder:abc086_a").unwrap();
        crate::active_link::switch(&guard, &identity);
        let link = directory.0.join("editor").join("active");
        let expected = Path::new("..").join(target.strip_prefix(&directory.0).unwrap());
        assert_eq!(fs::read_link(&link).unwrap(), expected);
        crate::active_link::remove_matching(&guard, &identity).unwrap();
        assert!(!link.exists());
    }
    let directory = Directory::new(Layout::Site);
    fs::create_dir(directory.0.join("problems")).unwrap();
    std::os::unix::fs::symlink("..", directory.0.join("problems").join("local")).unwrap();
    assert!(selection::lookup(&directory.0, "local:p").is_err());
    let (valid, findings) = crate::organisation_read::problems(&directory.0).unwrap();
    assert!(valid.is_empty());
    assert_eq!(findings.len(), 1);
}

#[test]
fn contest_binding_uses_layout_and_local_remote_shaped_keys_stay_local() {
    for layout in [Layout::Flat, Layout::Site] {
        let directory = Directory::new(layout);
        let problem = directory.problem(layout, "local:p");
        for id in ["local:round", "atcoder:abc086"] {
            let identity = ProblemIdentity::parse(id).unwrap();
            let target = contest_dir(&directory.0, layout, &identity);
            let header = match &identity {
                ProblemIdentity::Local(_) => String::new(),
                ProblemIdentity::Remote(_) => format!("[contest]\nid='{id}'\n"),
            };
            directory.write(
                &target.join("contest.toml"),
                &format!("schema=1\n{header}[[problem]]\nid='local:p'\nlabel='A'\n"),
            );
            assert_eq!(
                selection::lookup(&directory.0, &format!("{}/A", identity.name()))
                    .unwrap()
                    .dir,
                problem
            );
            let other = if layout == Layout::Flat {
                Layout::Site
            } else {
                Layout::Flat
            };
            assert!(
                selection::contest_binding_at(
                    &directory.0,
                    &contest_dir(&directory.0, other, &identity),
                    &selection::read_contest(&directory.0, identity.name().as_str()).unwrap()
                )
                .is_err()
            );
        }
    }
    let directory = Directory::new(Layout::Site);
    let identity = ProblemIdentity::parse("local:atcoder-abc086").unwrap();
    let target = contest_dir(&directory.0, Layout::Site, &identity);
    directory.write(&target.join("contest.toml"), "schema=1\n");
    assert_eq!(
        selection::lookup_contest(&directory.0, "atcoder-abc086")
            .unwrap()
            .0,
        target
    );
    let target = directory.problem(Layout::Site, "local:atcoder-abc086_a");
    assert_eq!(
        selection::lookup(&directory.0, "atcoder-abc086_a")
            .unwrap()
            .dir,
        target
    );
}

#[cfg(target_os = "linux")]
#[test]
fn invalid_native_cwd_name_does_not_fall_back_to_saved_selection() {
    use std::os::unix::ffi::OsStringExt;
    let directory = Directory::new(Layout::Site);
    directory.problem(Layout::Site, "local:saved");
    directory.write(
        &Path::new(".cpforge").join("state.toml"),
        "schema=1\ncurrent_problem='local:saved'\n",
    );
    let cwd = directory
        .0
        .join("problems")
        .join("local")
        .join(std::ffi::OsString::from_vec(vec![b'p', 0xff]));
    fs::create_dir(&cwd).unwrap();
    assert!(matches!(
        selection::resolve(&directory.0, &cwd, None),
        Err(SelectionError::Context {
            source: Source::Cwd,
            ..
        })
    ));
}

#[cfg(unix)]
#[test]
fn linked_workspace_marker_still_selects_the_layout() {
    let directory = Directory::new(Layout::Site);
    let target = directory.problem(Layout::Site, "local:p");
    fs::rename(
        directory.0.join("cpforge.toml"),
        directory.0.join("workspace-config.toml"),
    )
    .unwrap();
    std::os::unix::fs::symlink("workspace-config.toml", directory.0.join("cpforge.toml")).unwrap();
    assert_eq!(
        selection::lookup(&directory.0, "local:p").unwrap().dir,
        target
    );
}

#[test]
fn durable_keys_are_reserved_in_both_directions_for_both_trees_and_layouts() {
    for layout in [Layout::Flat, Layout::Site] {
        for tree in ["problems", "contests"] {
            let native = if tree == "problems" {
                "abc086_a"
            } else {
                "abc086"
            };
            let local = ProblemIdentity::parse(&format!("local:atcoder-{native}")).unwrap();
            let remote = ProblemIdentity::parse(&format!("atcoder:{native}")).unwrap();
            for (existing, requested) in [(&local, &remote), (&remote, &local)] {
                let directory = Directory::new(layout);
                let path = location(&directory.0, tree, layout, existing);
                let file = if tree == "problems" {
                    "problem.toml"
                } else {
                    "contest.toml"
                };
                let record = if tree == "contests" && matches!(existing, ProblemIdentity::Local(_))
                {
                    "schema=1\n".to_owned()
                } else {
                    format!(
                        "schema=1\n[{}]\nid='{existing}'\n",
                        if tree == "problems" {
                            "problem"
                        } else {
                            "contest"
                        }
                    )
                };
                directory.write(&path.join(file), &record);
                let error = check_creation_key(&directory.0, tree, requested)
                    .unwrap_err()
                    .to_string();
                assert!(error.contains(&existing.to_string()), "{error}");
                assert!(error.contains(&requested.to_string()), "{error}");
                assert!(check_key(&directory.0, tree, existing).is_ok());
            }
        }
    }
}

#[test]
fn alternate_locations_apply_spelling_collisions_in_both_directions() {
    for tree in ["problems", "contests"] {
        for (group, name, requested) in [
            ("local", "ATCODER-ABC086_A", "atcoder:abc086_a"),
            ("atcoder", "ABC086_A", "local:atcoder-abc086_a"),
            ("atcoder", "abc086_a", "local:ATCODER-ABC086_A"),
        ] {
            let directory = Directory::new(Layout::Site);
            let path = directory.0.join(tree).join(group).join(name);
            fs::create_dir_all(&path).unwrap();
            let requested = ProblemIdentity::parse(requested).unwrap();
            let error = check_key(&directory.0, tree, &requested)
                .unwrap_err()
                .to_string();
            assert!(error.contains("workspace key collision"), "{error}");
            assert!(error.contains(&path.display().to_string()), "{error}");
        }
    }
}

#[test]
fn fetch_refuses_local_key_before_writing_shared_history() {
    for layout in [Layout::Flat, Layout::Site] {
        let directory = Directory::new(layout);
        directory.problem(layout, "local:atcoder-abc086_a");
        let lock = WorkspaceLock::new(&directory.0).unwrap();
        let error = storage::fetch::engine::Attempt::prepare(
            &lock,
            "atcoder:abc086_a",
            "2026-11-23T10:15:00Z",
        )
        .unwrap_err();
        if layout == Layout::Site {
            assert!(error.contains("local:atcoder-abc086_a"), "{error}");
            assert!(error.contains("atcoder:abc086_a"), "{error}");
        } else {
            assert!(error.contains("problem name collision"), "{error}");
        }
        // Only the site preflight refuses before writing shared history;
        // the flat collision records its refused attempt as on main.
        if layout == Layout::Site {
            assert!(
                !directory
                    .0
                    .join(".cpforge")
                    .join("fetch")
                    .join("atcoder-abc086_a")
                    .exists()
            );
        }
    }
}

#[test]
fn fetch_rechecks_other_locations_after_network_before_status_or_commit() {
    let layout = Layout::Site;
    let directory = Directory::new(layout);
    let lock = WorkspaceLock::new(&directory.0).unwrap();
    let attempt =
        storage::fetch::engine::Attempt::prepare(&lock, "atcoder:abc086_a", "2026-11-23T10:15:00Z")
            .unwrap();
    directory.problem(layout, "local:atcoder-abc086_a");
    let out = attempt.finish(&lock, Err("adapter failed".into()), "2026-11-23T10:15:00Z");
    assert_eq!(out.outcome, "refused", "{out:?}");
    assert!(
        out.findings
            .iter()
            .any(|f| f.contains("local:atcoder-abc086_a") && f.contains("atcoder:abc086_a")),
        "{out:?}"
    );
    assert!(
        !directory
            .0
            .join(".cpforge")
            .join("fetch")
            .join("atcoder-abc086_a")
            .exists()
    );
}

#[cfg(unix)]
#[test]
fn linked_site_groups_are_findings_and_healthy_groups_continue() {
    let directory = Directory::new(Layout::Site);
    let target = directory.problem(Layout::Site, "local:p");
    let group = directory.0.join("problems").join("atcoder");
    std::os::unix::fs::symlink("..", &group).unwrap();
    let inventory = entries(&directory.0, "problems", Layout::Site);
    assert_eq!(inventory.paths, [target]);
    assert_eq!(inventory.findings.len(), 1);
    assert_eq!(inventory.findings[0].0, group);
    let (valid, findings) = crate::organisation_read::problems(&directory.0).unwrap();
    assert_eq!(valid.len(), 1);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, Path::new("problems").join("atcoder"));
    let lock = WorkspaceLock::new(&directory.0).unwrap();
    let guard = lock.acquire("recover linked group").unwrap();
    assert!(guard.recovery_warning().unwrap().paths.contains(&group));
}

#[test]
fn a_local_remote_shaped_key_keeps_its_own_spelling() {
    for layout in [Layout::Flat, Layout::Site] {
        let directory = Directory::new(layout);
        let target = directory.problem(layout, "local:ATCODER-ABC086_A");
        let identity = ProblemIdentity::parse("local:ATCODER-ABC086_A").unwrap();
        assert!(check_key(&directory.0, "problems", &identity).is_ok());
        assert_eq!(
            selection::lookup(&directory.0, &identity.to_string())
                .unwrap()
                .dir,
            target
        );
    }
}
