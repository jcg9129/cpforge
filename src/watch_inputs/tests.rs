use super::*;
use crate::config::{ConfigRequest, Environment, Platform};
use crate::storage::facts::fingerprint::current_judge_fingerprint;
use std::fs;

struct Fixture(PathBuf);
impl Fixture {
    fn new(check: &str) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "watch-inputs-{}",
                crate::build::BuildId::generate().unwrap()
            ));
        fs::create_dir_all(&root).unwrap();
        let fixture = Self(storage::paths::plain(&fs::canonicalize(root).unwrap()));
        fixture.write("user.toml", "schema = 1\n");
        fixture.write("cpforge.toml", "schema = 1\n");
        let kind = if check.contains("kind = 'interactive'") {
            "kind = 'interactive'\n"
        } else {
            ""
        };
        fixture.write("problems/p/problem.toml", &format!("schema = 1\n[problem]\nid = 'local:p'\n{kind}[config]\nlanguage = 'python'\nsources = ['solution/custom.py']\nsupport_files = ['support/data']\n{check}"));
        for path in [
            "solution/custom.py",
            "support/data",
            "tests/input",
            "tests/answer",
            "tests/disabled.in",
            "tests/disabled.ans",
            "judge/code.py",
            "judge/helper",
            "judge/asset",
            "validator/code.py",
            "untracked",
        ] {
            fixture.write(&format!("problems/p/{path}"), "initial\n");
        }
        fixture.write("problems/p/tests.toml", "schema = 1\n[[test]]\nid = 'a'\ninput = 'tests/input'\nanswer = 'tests/answer'\norigin = 'custom'\nenabled = true\n[[test]]\nid = 'disabled'\ninput = 'tests/disabled.in'\nanswer = 'tests/disabled.ans'\norigin = 'custom'\nenabled = false\n");
        fixture
    }
    fn path(&self, path: &str) -> PathBuf {
        path.split('/')
            .fold(self.0.clone(), |root, part| root.join(part))
    }
    fn write(&self, path: &str, text: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn problem(&self) -> crate::selection::Problem {
        crate::selection::Problem {
            dir: self.path("problems/p"),
            identity: crate::names::ProblemIdentity::parse("local:p").unwrap(),
        }
    }
    fn config(&self) -> config::LoadedConfig {
        config::load_config(&ConfigRequest {
            environment: Environment::default(),
            platform: Platform::host(),
            current_dir: self.0.clone(),
            config_path: Some(self.path("user.toml")),
            workspace_root: Some(self.0.clone()),
            problem_file: Some(self.path("problems/p/problem.toml")),
            ..ConfigRequest::default()
        })
    }
    fn inputs(&self) -> WatchSet {
        load(
            &self.0,
            &self.0,
            &self.problem(),
            None,
            Some(self.path("user.toml")),
        )
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn watch_inputs_equal_status_fingerprint_inputs_for_custom_sources_tests_and_roles() {
    for role in [
        "kind = 'checker'\nchecker = { sources = ['judge/code.py'], support_files = ['judge/helper'], assets = ['judge/asset'], language = 'python', profile = 'simple' }",
        "kind = 'interactive'\n[check.interactive]\nchecking = 'interactor'\ninteractor = { sources = ['judge/code.py'], support_files = ['judge/helper'], assets = ['judge/asset'], language = 'python', profile = 'testlib' }",
    ] {
        let f = Fixture::new(&format!(
            "[check]\nvalidator = {{ sources = ['validator/code.py'], language = 'python', profile = 'simple' }}\n{role}\n"
        ));
        let loaded = f.config();
        let target = loaded.target().unwrap();
        let check = loaded.judging().unwrap().unwrap();
        let inputs = f.inputs();
        assert!(inputs.complete);
        let content = [
            "solution/custom.py",
            "support/data",
            "tests/input",
            "tests/answer",
            "judge/code.py",
            "judge/helper",
            "judge/asset",
            "validator/code.py",
        ];
        let mut expected: BTreeSet<_> = content
            .iter()
            .map(|path| storage::outputs::relative(&f.problem().dir, path))
            .collect();
        expected.extend([
            f.path("user.toml"),
            f.path("cpforge.toml"),
            f.path("problems/p/problem.toml"),
            f.path("problems/p/tests.toml"),
        ]);
        assert_eq!(inputs.paths, expected);
        let dir = f.problem().dir;
        let fingerprints = || {
            (
                crate::status::current_fingerprints(&dir, &target, &TestStore::new(dir.clone()))
                    .unwrap(),
                current_judge_fingerprint(Some(check), &dir, &target.compare.value).unwrap(),
            )
        };
        let baseline = fingerprints();
        for path in &content {
            let path = storage::outputs::relative(&dir, path);
            fs::write(&path, "changed bytes\n").unwrap();
            assert_ne!(
                fingerprints(),
                baseline,
                "{} must affect status",
                path.display()
            );
            fs::write(path, "initial\n").unwrap();
        }
        for ignored in ["untracked", "tests/disabled.in", "tests/disabled.ans"] {
            f.write(&format!("problems/p/{ignored}"), "ignored change\n");
            assert_eq!(fingerprints(), baseline);
        }
        f.write("problems/p/extra.py", "new source\n");
        let document = fs::read_to_string(f.path("problems/p/problem.toml"))
            .unwrap()
            .replace(
                "sources = ['solution/custom.py']",
                "sources = ['solution/custom.py', 'extra.py']",
            );
        f.write("problems/p/problem.toml", &document);
        assert!(f.inputs().paths.contains(&f.path("problems/p/extra.py")));
    }
}

#[test]
fn output_only_watches_mapped_outputs_and_configuration_cache_is_excluded() {
    let f = Fixture::new("");
    f.write("problems/p/problem.toml", "schema = 1\n[problem]\nid = 'local:p'\nkind = 'output_only'\n[output_only]\nfiles = 'answers/{test}.out'\n");
    let cache = f.path("cache");
    let cache = cache.to_str().unwrap().replace('\\', "/");
    f.write(
        "user.toml",
        &format!("schema = 1\n[http]\ncache_dir = '{cache}'\n"),
    );
    let inputs = f.inputs();
    assert!(inputs.complete);
    assert!(inputs.paths.contains(&f.path("problems/p/answers/a.out")));
    assert!(
        !inputs
            .paths
            .contains(&f.path("problems/p/answers/disabled.out"))
    );
    assert!(inputs.exclude.contains(&f.path("cache")));
    assert!(inputs.exclude.contains(&f.path(".cpforge")));
}

#[cfg(unix)]
#[test]
fn active_link_never_enters_watch_inputs_or_problem_fingerprints() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new("");
    f.write("cpforge.toml", "schema=1\n[workspace]\nactive='active'\n");
    f.write(
        "problems/q/problem.toml",
        "schema=1\n[problem]\nid='local:q'\n",
    );
    f.write("problems/q/main.py", "other problem\n");
    symlink(Path::new("problems").join("p"), f.path("active")).unwrap();
    let target = f.config().target().unwrap();
    let fingerprints = || {
        crate::status::current_fingerprints(
            &f.problem().dir,
            &target,
            &TestStore::new(f.problem().dir),
        )
        .unwrap()
    };
    let baseline = fingerprints();
    let watched = f.inputs();
    assert!(watched.complete);
    assert!(
        !watched
            .paths
            .iter()
            .any(|p| p.starts_with(f.path("active")))
    );
    let captured = storage::inputs::CapturedSource::from_target(&target);
    assert!(
        captured
            .iter()
            .all(|file| !file.problem_path.components().iter().any(|c| c == "active"))
    );
    fs::remove_file(f.path("active")).unwrap();
    symlink(Path::new("problems").join("q"), f.path("active")).unwrap();
    f.write("active/main.py", "changed other problem\n");
    assert_eq!(f.inputs().paths, watched.paths);
    assert_eq!(fingerprints(), baseline);
    assert_eq!(
        storage::inputs::CapturedSource::from_target(&f.config().target().unwrap()),
        captured
    );
}
