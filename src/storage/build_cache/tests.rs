use super::*;
use crate::supervisor::CancelToken;
use serde_json::{Value as Json, json};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn recipe() -> Recipe {
    Recipe {
        key_version: KEY_VERSION.into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        cache_root: Native::new(if cfg!(windows) { r"C:\cache" } else { "/cache" }),
        salt: Native::new(""),
        program: Native::new(if cfg!(windows) { r"C:\cc.exe" } else { "/cc" }),
        program_sha256: sha256(b""),
        argv: Vec::new(),
        cwd: vec![Part::Cwd],
        env: keyed_environment(&[], &[], &[]),
        stdin: Stdin::Null,
        stdout: Stream {
            sink: Sink::File,
            budget: 1,
            on_exceed: Exceed::Kill,
            events: false,
        },
        stderr: Stream {
            sink: Sink::File,
            budget: 1,
            on_exceed: Exceed::Discard,
            events: true,
        },
        wall_deadline_us: 1000,
        limits: Vec::new(),
        declaration: Declaration::File {
            name: Native::new("a"),
        },
        language: Native::new("c"),
        entry: None,
        lists: InputLists {
            sources: vec![Native::new("s")],
            ..InputLists::default()
        },
        inputs: vec![Input {
            path: Native::new("s"),
            mode: 0o644,
            bytes: 0,
            sha256: sha256(b""),
        }],
    }
}
fn manifest() -> Manifest {
    Manifest::new(
        recipe(),
        "20261214000000000-0123456789abcdef".into(),
        "2026-12-14T00:00:00.000Z".into(),
        Artifact::File {
            mode: 0o644,
            bytes: 5,
            sha256: sha256(b"hello"),
        },
        Vec::new(),
    )
    .unwrap()
}
fn tree_manifest() -> Manifest {
    let mut recipe = recipe();
    recipe.declaration = Declaration::Dir {
        required: vec![Native::new("a")],
    };
    let tree = vec![
        TreeEntry::Directory {
            path: Native::new(""),
            mode: 0o755,
        },
        TreeEntry::File {
            path: Native::new("a"),
            mode: 0o644,
            bytes: 5,
            sha256: sha256(b"hello"),
        },
        TreeEntry::Directory {
            path: Native::new("empty"),
            mode: 0o755,
        },
    ];
    Manifest::new(
        recipe,
        "20261214000000000-0123456789abcdef".into(),
        "2026-12-14T00:00:00.000Z".into(),
        Artifact::Tree {
            bytes: 5,
            sha256: tree_digest(&tree).unwrap(),
        },
        tree,
    )
    .unwrap()
}
fn decode(json: &Json, key: &str) -> Result<Manifest, Invalid> {
    Manifest::decode(&serde_json::to_vec(json).unwrap(), key)
}

fn full_manifest(mut m: Manifest) -> Manifest {
    m.recipe.argv = vec![
        vec![
            Part::Literal {
                value: Native::new("-I"),
            },
            Part::Source {
                path: Native::new("s"),
            },
            Part::Output {
                path: Native::new(""),
            },
            Part::Cwd,
            Part::WorkRoot,
            Part::Literal {
                value: Native::new("tail"),
            },
        ],
        Vec::new(),
    ];
    m.recipe.env = keyed_environment(&[("PATH".into(), "".into())], &["REMOVED".into()], &[]);
    m.recipe.entry = Some(Native::new("Main"));
    for path in ["asset", "header"] {
        m.recipe.inputs.push(Input {
            path: Native::new(path),
            mode: 0o644,
            bytes: 0,
            sha256: sha256(b""),
        });
    }
    m.recipe
        .inputs
        .sort_by_key(|i| super::key::native_bytes(&i.path.0));
    m.recipe.lists.assets = vec![Native::new("asset")];
    m.recipe.lists.support_files = vec![Native::new("header")];
    m.recipe.lists.solution_files = vec![Native::new("s"), Native::new("header")];
    m.recipe.limits = vec![Limit {
        kind: if cfg!(windows) {
            LimitKind::JobCommit
        } else {
            LimitKind::CpuTime
        },
        configured: if cfg!(windows) { 65536 } else { 1 },
        normalised: if cfg!(windows) { 65536 } else { 1 },
    }];
    Manifest::new(m.recipe, m.source_job, m.created_at, m.artifact, m.tree).unwrap()
}

#[test]
fn canonical_manifest_roundtrips_every_slot_and_empty_directory() {
    for m in [full_manifest(manifest()), full_manifest(tree_manifest())] {
        let encoded = m.encode().unwrap();
        assert_eq!(Manifest::decode(&encoded, &m.key).unwrap(), m);
        assert_eq!(
            Manifest::decode(&encoded, &m.key)
                .unwrap()
                .encode()
                .unwrap(),
            encoded
        );
        assert!(
            encoded
                .starts_with(b"{\"schema\":1,\"document\":\"build_cache_manifest\",\"platform\":")
        );
        let rendered = m.recipe.render(&m.recipe.argv[0]).unwrap();
        assert!(rendered.to_string_lossy().contains(&m.key));
        assert!(rendered.to_string_lossy().starts_with("-I"));
    }
}
#[test]
fn strict_schema_rejects_unknown_and_missing_members_at_every_object() {
    fn walk(value: &Json, path: &mut Vec<String>, all: &mut Vec<Vec<String>>) {
        match value {
            Json::Object(map) => {
                all.push(path.clone());
                for (key, value) in map {
                    path.push(key.clone());
                    walk(value, path, all);
                    path.pop();
                }
            }
            Json::Array(values) => {
                for (i, value) in values.iter().enumerate() {
                    path.push(i.to_string());
                    walk(value, path, all);
                    path.pop();
                }
            }
            _ => {}
        }
    }
    fn at<'a>(mut v: &'a mut Json, path: &[String]) -> &'a mut Json {
        for key in path {
            v = if v.is_array() {
                &mut v[key.parse::<usize>().unwrap()]
            } else {
                &mut v[key.as_str()]
            };
        }
        v
    }
    for m in [manifest(), tree_manifest(), full_manifest(tree_manifest())] {
        let original = serde_json::to_value(&m).unwrap();
        let mut paths = Vec::new();
        walk(&original, &mut Vec::new(), &mut paths);
        for path in paths {
            let mut changed = original.clone();
            at(&mut changed, &path)
                .as_object_mut()
                .unwrap()
                .insert("unknown".into(), json!(true));
            assert!(decode(&changed, &m.key).is_err(), "unknown at {path:?}");
            let mut original_copy = original.clone();
            let keys: Vec<_> = at(&mut original_copy, &path)
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect();
            for key in keys {
                let mut changed = original.clone();
                at(&mut changed, &path)
                    .as_object_mut()
                    .unwrap()
                    .remove(&key);
                assert!(decode(&changed, &m.key).is_err(), "missing {path:?}.{key}");
            }
        }
    }
}
#[test]
fn strict_schema_rejects_duplicates_types_ranges_and_mismatches() {
    let m = manifest();
    let good = String::from_utf8(m.encode().unwrap()).unwrap();
    for duplicate in [
        good.replacen("\"schema\":1", "\"schema\":1,\"schema\":1", 1),
        good.replacen("\"utf8\":\"a\"", "\"utf8\":\"a\",\"utf8\":\"a\"", 1),
    ] {
        assert!(Manifest::decode(duplicate.as_bytes(), &m.key).is_err());
    }
    for (pointer, value) in [
        ("/schema", json!(0)),
        ("/schema", json!("1")),
        ("/document", json!("other")),
        (
            "/platform",
            json!(if cfg!(windows) { "unix" } else { "windows" }),
        ),
        ("/recipe/argv", json!(null)),
        ("/recipe/cwd", json!([])),
        ("/recipe/stdin/kind", json!("file")),
        ("/recipe/stdout/budget", json!(1)),
        ("/recipe/stdout/budget", json!("0")),
        ("/recipe/stdout/budget", json!("1099511627777")),
        ("/recipe/stdout/budget", json!("01")),
        ("/recipe/stdout/events", json!("false")),
        ("/recipe/wall_deadline_us", json!("999")),
        ("/recipe/wall_deadline_us", json!("86400000001")),
        ("/inputs/0/bytes", json!("18446744073709551616")),
        ("/artifact/mode", json!(512)),
        ("/artifact/kind", json!("tree")),
        ("/artifact/sha256", json!("A".repeat(64))),
        ("/program_sha256", json!("1".repeat(64))),
        ("/salt_sha256", json!("1".repeat(64))),
        ("/recipe_sha256", json!("1".repeat(64))),
        ("/inputs/0/sha256", json!("1".repeat(64))),
        ("/declaration/name/utf8", json!("different")),
        ("/key", json!("0".repeat(64))),
        ("/source_job", json!("bad")),
        ("/created_at", json!("2026-02-30T00:00:00.000Z")),
    ] {
        let mut changed = serde_json::to_value(&m).unwrap();
        *changed.pointer_mut(pointer).unwrap() = value;
        assert!(decode(&changed, &m.key).is_err(), "{pointer}");
    }
    assert_eq!(
        Manifest::decode(&vec![b' '; MANIFEST_LIMIT + 1], &m.key),
        Err(Invalid::TooLarge)
    );
    let mut newer = serde_json::to_value(&m).unwrap();
    newer["schema"] = json!(2);
    assert_eq!(decode(&newer, &m.key), Err(Invalid::Newer));
    newer["schema"] = json!(1);
    newer["key_version"] = json!("cpf-build-cache-v2");
    assert_eq!(decode(&newer, &m.key), Err(Invalid::Newer));
}
#[test]
fn malformed_paths_collisions_parents_modes_and_tree_hashes_are_rejected() {
    let m = tree_manifest();
    for bad in [
        "../a",
        "/a",
        "a//b",
        "./a",
        "a/../b",
        "C:/a",
        r"\\server\a",
        "a/",
    ] {
        let mut changed = serde_json::to_value(&m).unwrap();
        changed["tree"][1]["path"] = json!({"utf8": bad});
        assert!(decode(&changed, &m.key).is_err(), "{bad}");
    }
    for tree in [
        json!([]),
        json!([{"kind":"file","path":{"utf8":""},"mode":420,"bytes":"5","sha256":sha256(b"hello")}]),
        json!([{"kind":"directory","path":{"utf8":""},"mode":493},{"kind":"directory","path":{"utf8":"missing/child"},"mode":493}]),
    ] {
        let mut changed = serde_json::to_value(&m).unwrap();
        changed["tree"] = tree;
        assert!(decode(&changed, &m.key).is_err());
    }
    for path in ["a", "A"] {
        let mut changed = serde_json::to_value(&m).unwrap();
        changed["tree"][2]["path"] = json!({"utf8":path});
        assert!(decode(&changed, &m.key).is_err());
    }
    let mut changed = serde_json::to_value(&m).unwrap();
    changed["tree"][1]["mode"] = json!(512);
    assert!(decode(&changed, &m.key).is_err());
    let mut changed = serde_json::to_value(&m).unwrap();
    changed["artifact"]["sha256"] = json!("0".repeat(64));
    assert!(decode(&changed, &m.key).is_err());
    let mut changed = serde_json::to_value(&m).unwrap();
    changed["tree"] = Json::Array(vec![changed["tree"][0].clone(); TREE_LIMIT + 1]);
    assert!(decode(&changed, &m.key).is_err());
}
#[test]
fn environment_allowlist_absence_removals_and_injected_names() {
    let final_env = [
        ("PATH".into(), "bin".into()),
        ("SHLVL".into(), "9".into()),
        ("LC_ALL".into(), "C".into()),
        ("GCC_TEST".into(), "yes".into()),
        ("EXTRA".into(), "".into()),
        ("CPF_JOB_ID".into(), "job".into()),
    ];
    let env = keyed_environment(
        &final_env,
        &["REMOVED".into(), "CPF_JOB_ID".into()],
        &["EXTRA".into()],
    );
    let get = |name: &str| env.iter().find(|e| e.name.0 == name);
    assert!(get("SHLVL").is_none());
    assert!(get("CPF_JOB_ID").is_none());
    assert_eq!(get("REMOVED").unwrap().value, None);
    assert_eq!(get("EXTRA").unwrap().value, Some(Vec::new()));
    assert!(get("LC_ALL").unwrap().value.is_some());
    assert!(get("GCC_TEST").unwrap().value.is_some());
    assert_eq!(get("RUSTC").unwrap().value, None);
    let mut a = recipe();
    a.env = env;
    let before = a.key().unwrap();
    a.env
        .iter_mut()
        .find(|e| e.name.0 == "REMOVED")
        .unwrap()
        .value = Some(Vec::new());
    assert_ne!(before, a.key().unwrap());
}

#[derive(Debug)]
struct Fixture {
    root: PathBuf,
    store: Store,
    manifest: Manifest,
    source: PathBuf,
}
impl Fixture {
    fn new(tree: bool) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = std::env::current_dir().unwrap().join(format!(
            ".build-cache-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let store = Store::new(&root).unwrap();
        let mut m = if tree { tree_manifest() } else { manifest() };
        m.recipe.cache_root = Native::new(store.cache_root());
        m = Manifest::new(m.recipe, m.source_job, m.created_at, m.artifact, m.tree).unwrap();
        let source = root.join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("a"), b"hello").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(source.join("a"), fs::Permissions::from_mode(0o644)).unwrap();
            fs::set_permissions(&source, fs::Permissions::from_mode(0o755)).unwrap();
        }
        if tree {
            fs::create_dir(source.join("empty")).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(source.join("empty"), fs::Permissions::from_mode(0o755))
                    .unwrap();
            }
        }
        Self {
            root,
            store,
            manifest: m,
            source,
        }
    }
    fn guard(&self) -> KeyGuard {
        self.store
            .acquire(
                &self.manifest.key,
                Duration::from_secs(1),
                &CancelToken::new(),
            )
            .unwrap()
    }
    fn entry(&self) -> PathBuf {
        self.store.root().join(&self.manifest.key).join("entry")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = super::store::remove_tree_if_present(&self.root);
    }
}
#[test]
fn complete_entries_copy_and_verify_with_current_bounds() {
    for tree in [false, true] {
        let f = Fixture::new(tree);
        assert!(!f.store.root().exists());
        let pin = f.guard();
        assert!(matches!(
            pin.lookup(&f.manifest.recipe, &f.root.join("miss"), 5)
                .unwrap(),
            Lookup::Miss(MissReason::Absent)
        ));
        assert_eq!(
            pin.publish(&f.manifest, &f.source).unwrap(),
            Publication::Published
        );
        assert_eq!(
            pin.publish(&f.manifest, &f.source).unwrap(),
            Publication::Existing
        );
        let result = pin
            .lookup(&f.manifest.recipe, &f.root.join("copy"), 5)
            .unwrap();
        let Lookup::Hit(hit) = result else {
            panic!("expected hit");
        };
        assert_eq!(fs::read(hit.directory.join("a")).unwrap(), b"hello");
        if tree {
            assert!(hit.directory.join("empty").is_dir());
        }
        assert!(matches!(
            pin.lookup(&f.manifest.recipe, &f.root.join("too-small"), 4)
                .unwrap(),
            Lookup::Miss(MissReason::BuildBytes)
        ));
        assert!(!f.entry().exists());
    }
}
#[test]
fn corrupt_content_mode_manifest_and_extra_paths_are_evicted() {
    for corruption in [
        "content",
        "manifest",
        "extra",
        "mode",
        "directory_mode",
        "escape",
    ] {
        let f = Fixture::new(true);
        let pin = f.guard();
        pin.publish(&f.manifest, &f.source).unwrap();
        match corruption {
            "content" => fs::write(f.entry().join("artifact").join("a"), b"wrong").unwrap(),
            "manifest" => fs::write(f.entry().join("manifest.json"), b"{}").unwrap(),
            "extra" => fs::write(f.entry().join("artifact").join("extra"), b"x").unwrap(),
            "escape" => {
                let mut v = serde_json::to_value(&f.manifest).unwrap();
                v["tree"][1]["path"] = json!({"utf8":"../outside"});
                fs::write(
                    f.entry().join("manifest.json"),
                    serde_json::to_vec(&v).unwrap(),
                )
                .unwrap();
            }
            "mode" | "directory_mode" => {
                let path = f.entry().join("artifact").join(if corruption == "mode" {
                    "a"
                } else {
                    "empty"
                });
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
                }
                #[cfg(windows)]
                {
                    let mut permissions = fs::metadata(&path).unwrap().permissions();
                    permissions.set_readonly(true);
                    fs::set_permissions(path, permissions).unwrap();
                }
            }
            _ => unreachable!(),
        }
        assert!(matches!(
            pin.lookup(&f.manifest.recipe, &f.root.join("copy"), 5)
                .unwrap(),
            Lookup::Miss(MissReason::Corrupt)
        ));
        assert!(!f.entry().exists());
        assert!(!f.root.join("copy").exists());
    }
}
#[cfg(unix)]
#[test]
fn workspace_aliases_locate_the_same_store_without_creating_it() {
    let f = Fixture::new(false);
    let alias = f.root.join("alias");
    std::os::unix::fs::symlink(&f.root, &alias).unwrap();
    let store = Store::new(&alias).unwrap();
    assert_eq!(store.root(), f.store.root());
    assert!(!store.root().exists());
    let guard = store
        .acquire(&f.manifest.key, Duration::ZERO, &CancelToken::new())
        .unwrap();
    guard.publish(&f.manifest, &f.source).unwrap();
    assert!(matches!(
        guard
            .lookup(&f.manifest.recipe, &f.root.join("copy"), 5)
            .unwrap(),
        Lookup::Hit(_)
    ));
}

#[cfg(unix)]
#[test]
fn links_in_artifacts_or_manifest_components_are_never_followed() {
    for manifest_link in [false, true] {
        let f = Fixture::new(false);
        let pin = f.guard();
        pin.publish(&f.manifest, &f.source).unwrap();
        let path = if manifest_link {
            f.entry().join("manifest.json")
        } else {
            f.entry().join("artifact").join("a")
        };
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(f.source.join("a"), path).unwrap();
        assert!(matches!(
            pin.lookup(&f.manifest.recipe, &f.root.join("copy"), 5)
                .unwrap(),
            Lookup::Miss(MissReason::Corrupt)
        ));
        assert_eq!(fs::read(f.source.join("a")).unwrap(), b"hello");
    }
}
#[test]
fn lock_waits_are_bounded_cancellable_and_pins_exclude_other_operations() {
    let f = Fixture::new(false);
    let pin = f.guard();
    let start = Instant::now();
    let result = f.store.acquire(
        &f.manifest.key,
        Duration::from_millis(50),
        &CancelToken::new(),
    );
    assert!(matches!(result, Err(StoreError::CacheBusy)));
    assert!(start.elapsed() >= Duration::from_millis(30));
    assert!(start.elapsed() < Duration::from_secs(2));
    let cancelled = CancelToken::new();
    cancelled.cancel();
    assert!(matches!(
        f.store
            .acquire(&f.manifest.key, Duration::from_secs(5), &cancelled),
        Err(StoreError::Cancelled)
    ));
    pin.unpin();
    assert!(
        f.store
            .acquire(&f.manifest.key, Duration::ZERO, &CancelToken::new())
            .is_ok()
    );
}
#[test]
fn same_key_races_publish_one_immutable_winner() {
    let f = Fixture::new(false);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    std::thread::scope(|scope| {
        let launch = |barrier: std::sync::Arc<std::sync::Barrier>| {
            let f = &f;
            move || {
                barrier.wait();
                let guard = f
                    .store
                    .acquire(&f.manifest.key, Duration::from_secs(2), &CancelToken::new())
                    .unwrap();
                guard.publish(&f.manifest, &f.source).unwrap()
            }
        };
        let a = scope.spawn(launch(barrier.clone()));
        let b = scope.spawn(launch(barrier));
        let outcomes = [a.join().unwrap(), b.join().unwrap()];
        assert_eq!(
            outcomes
                .iter()
                .filter(|p| **p == Publication::Published)
                .count(),
            1
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|p| **p == Publication::Existing)
                .count(),
            1
        );
    });
    let pin = f.guard();
    assert!(matches!(
        pin.lookup(&f.manifest.recipe, &f.root.join("copy"), 5)
            .unwrap(),
        Lookup::Hit(_)
    ));
}
#[test]
fn stale_work_and_incomplete_staging_are_never_hits() {
    let f = Fixture::new(false);
    let pin = f.guard();
    {
        let work = pin.fresh_work_tree().unwrap();
        fs::write(work.output().join("stale"), b"bad").unwrap();
    }
    let key_root = f.store.root().join(&f.manifest.key);
    let stale = key_root.join("build");
    fs::create_dir(&stale).unwrap();
    fs::write(stale.join("stale"), b"bad").unwrap();
    {
        let work = pin.fresh_work_tree().unwrap();
        assert!(!work.root().join("stale").exists());
    }
    assert!(!stale.exists());
    fs::create_dir(
        f.store
            .root()
            .join(format!(".staging-{}-crashed", f.manifest.key)),
    )
    .unwrap();
    assert!(matches!(
        pin.lookup(&f.manifest.recipe, &f.root.join("copy"), 5)
            .unwrap(),
        Lookup::Miss(MissReason::Absent)
    ));
    pin.publish(&f.manifest, &f.source).unwrap();
    assert!(matches!(
        pin.lookup(&f.manifest.recipe, &f.root.join("copy"), 5)
            .unwrap(),
        Lookup::Hit(_)
    ));
}
#[test]
fn newer_entries_are_kept_and_destination_errors_are_not_corrupt_misses() {
    let f = Fixture::new(false);
    let pin = f.guard();
    pin.publish(&f.manifest, &f.source).unwrap();
    fs::create_dir(f.root.join("copy")).unwrap();
    assert!(matches!(
        pin.lookup(&f.manifest.recipe, &f.root.join("copy"), 5),
        Err(StoreError::Destination(_))
    ));
    assert!(f.entry().exists());
    let mut v = serde_json::to_value(&f.manifest).unwrap();
    v["schema"] = json!(2);
    fs::write(
        f.entry().join("manifest.json"),
        serde_json::to_vec(&v).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        pin.lookup(&f.manifest.recipe, &f.root.join("newer"), 5)
            .unwrap(),
        Lookup::Miss(MissReason::Newer)
    ));
    assert!(f.entry().exists());
    assert_eq!(
        pin.publish(&f.manifest, &f.source).unwrap(),
        Publication::Newer
    );
}

#[cfg(unix)]
#[test]
fn fixed_binary_key_and_tree_vectors() {
    // E §2 framing, expanded by hand: key has 1,568 bytes, with 38
    // fixed keyed names (all absent), one captured file and four input lists.
    // The 146-byte tree frame contains the root and one empty file.
    let mut recipe = recipe();
    recipe.os = "linux".into();
    recipe.arch = "x86_64".into();
    assert_eq!(
        recipe.key().unwrap(),
        "e2c486a7e54462b965e045e8f18cd7d96094ad02a8d58cb0d6b1a83876b65a06"
    );
    let tree = [
        TreeEntry::Directory {
            path: Native::new(""),
            mode: 0o755,
        },
        TreeEntry::File {
            path: Native::new("a"),
            mode: 0o644,
            bytes: 0,
            sha256: sha256(b""),
        },
    ];
    assert_eq!(
        tree_digest(&tree).unwrap(),
        "2d691c56c0b1351c283ae6511c35c4819a22e82fb804e4e32ff440e84e30ad35"
    );
}
#[test]
fn covered_recipe_changes_change_keys_and_typed_literals_are_not_rewritten() {
    let original = recipe();
    let key = original.key().unwrap();
    let changes: [fn(&mut Recipe); 12] = [
        |r| {
            r.inputs[0].sha256 = sha256(b"changed");
            r.inputs[0].bytes = 7;
        },
        |r| r.inputs[0].mode = 0o755,
        |r| {
            r.inputs[0].path = Native::new("renamed");
            r.lists.sources[0] = Native::new("renamed");
        },
        |r| {
            r.argv.push(vec![Part::Literal {
                value: Native::new("-O3"),
            }])
        },
        |r| r.program_sha256 = sha256(b"compiler"),
        |r| {
            r.program = Native::new(if cfg!(windows) {
                r"C:\other.exe"
            } else {
                "/other"
            })
        },
        |r| r.salt = Native::new("new salt"),
        |r| {
            r.declaration = Declaration::File {
                name: Native::new("other"),
            }
        },
        |r| r.arch = "other_arch".into(),
        |r| r.entry = Some(Native::new("Main")),
        |r| r.lists.support_files.push(Native::new("s")),
        |r| r.env = keyed_environment(&[("PATH".into(), "different".into())], &[], &[]),
    ];
    for change in changes {
        let mut recipe = original.clone();
        change(&mut recipe);
        assert_ne!(recipe.key().unwrap(), key);
    }
    let literal = "job-id-unchanged";
    assert_eq!(
        original
            .render(&[Part::Literal {
                value: Native::new(literal)
            }])
            .unwrap(),
        literal
    );
    assert_eq!(
        original.render(&[Part::Source {
            path: Native::new("uncaptured")
        }]),
        Err(Invalid::Malformed)
    );
}
#[test]
fn every_limit_variant_and_typed_environment_value_roundtrips() {
    let kinds: &[LimitKind] = if cfg!(target_os = "linux") {
        &[
            LimitKind::AddressSpace,
            LimitKind::CgroupMemory,
            LimitKind::CgroupPids,
            LimitKind::CpuTime,
        ]
    } else if cfg!(target_os = "macos") {
        &[LimitKind::SampledMemory, LimitKind::CpuTime]
    } else {
        &[LimitKind::JobCommit]
    };
    for kind in kinds {
        let mut m = manifest();
        let value = if matches!(kind, LimitKind::CpuTime | LimitKind::CgroupPids) {
            1
        } else {
            65536
        };
        m.recipe.limits = vec![Limit {
            kind: *kind,
            configured: value,
            normalised: value,
        }];
        let m = Manifest::new(m.recipe, m.source_job, m.created_at, m.artifact, m.tree).unwrap();
        assert_eq!(Manifest::decode(&m.encode().unwrap(), &m.key).unwrap(), m);
    }
    let mut m = manifest();
    let index = m
        .recipe
        .env
        .iter()
        .position(|e| e.name.0 == "PATH")
        .unwrap();
    m.recipe.env[index].value = Some(vec![
        Part::Source {
            path: Native::new("s"),
        },
        Part::Literal {
            value: Native::new(":"),
        },
        Part::WorkRoot,
    ]);
    let m = Manifest::new(m.recipe, m.source_job, m.created_at, m.artifact, m.tree).unwrap();
    assert_eq!(Manifest::decode(&m.encode().unwrap(), &m.key).unwrap(), m);
}

#[test]
fn input_handle_modes_artifact_description_and_usage_roundtrip() {
    for tree in [false, true] {
        let f = Fixture::new(tree);
        let mut file = fs::File::open(f.source.join("a")).unwrap();
        let input =
            captured_input(Native::new("a"), &mut file, false, 5, &CancelToken::new()).unwrap();
        assert_eq!(input.bytes, 5);
        assert_eq!(input.sha256, sha256(b"hello"));
        assert_eq!(input.mode, 0o644);
        assert!(
            captured_input(Native::new("a"), &mut file, false, 4, &CancelToken::new()).is_err()
        );
        let (artifact, rows) = describe_artifact(
            &f.source,
            &f.manifest.declaration,
            &[],
            5,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(artifact, f.manifest.artifact);
        assert_eq!(rows, f.manifest.tree);
        assert!(
            describe_artifact(
                &f.source,
                &f.manifest.declaration,
                &[],
                4,
                &CancelToken::new()
            )
            .is_err()
        );
        let guard = f.guard();
        guard.publish(&f.manifest, &f.source).unwrap();
        guard.mark_used("2026-12-14T01:02:03.000Z".into()).unwrap();
        let usage = Usage::decode(
            &fs::read(f.store.root().join(&f.manifest.key).join("usage.json")).unwrap(),
            &f.manifest.key,
        )
        .unwrap();
        assert_eq!(
            Usage::decode(&usage.encode().unwrap(), &f.manifest.key).unwrap(),
            usage
        );
        let mut wrong = serde_json::to_value(&usage).unwrap();
        wrong["key"] = json!("0".repeat(64));
        assert!(Usage::decode(&serde_json::to_vec(&wrong).unwrap(), &f.manifest.key).is_err());
    }
}
#[cfg(target_os = "linux")]
#[test]
fn raw_native_paths_roundtrip_without_lossy_conversion() {
    use std::os::unix::ffi::OsStringExt;
    let path = Native(std::ffi::OsString::from_vec(vec![b's', 0xff]));
    let mut m = manifest();
    m.recipe.inputs[0].path = path.clone();
    m.recipe.lists.sources[0] = path.clone();
    m.recipe.argv = vec![vec![Part::Source { path }]];
    let m = Manifest::new(m.recipe, m.source_job, m.created_at, m.artifact, m.tree).unwrap();
    assert_eq!(Manifest::decode(&m.encode().unwrap(), &m.key).unwrap(), m);
    for native in [
        json!({"bytes_b64":"YQ=="}),
        json!({"bytes_b64":"/x=="}),
        json!({"utf8":"bad\n"}),
    ] {
        let mut changed = serde_json::to_value(&m).unwrap();
        changed["recipe"]["inputs"][0]["path"] = native;
        assert!(decode(&changed, &m.key).is_err());
    }
}
#[test]
fn malformed_recipe_limits_values_lists_and_salt_are_rejected() {
    let m = manifest();
    for (pointer, value) in [
        (
            "/recipe/limits",
            json!([{"kind":"cpu_time","configured":"0","normalised":"0"}]),
        ),
        (
            "/recipe/limits",
            json!([{"kind":"cpu_time","configured":"86401","normalised":"86401"}]),
        ),
        (
            "/recipe/limits",
            json!([{"kind":"cgroup_pids","configured":"4194305","normalised":"4194305"}]),
        ),
        (
            "/recipe/limits",
            json!([{"kind":"cpu_time","configured":"1","normalised":"2"}]),
        ),
        (
            "/recipe/limits",
            json!([{"kind":"unknown","configured":"1","normalised":"1"}]),
        ),
        ("/recipe/salt", json!({"utf8":"s".repeat(1025)})),
        ("/recipe/salt", json!({"bytes_b64":"AA=="})),
        (
            "/recipe/argv",
            json!([[{"kind":"literal","value":{"utf8":""}}]]),
        ),
        (
            "/recipe/argv",
            json!([[{"kind":"literal","value":{"utf8":"a"}},{"kind":"literal","value":{"utf8":"b"}}]]),
        ),
        (
            "/recipe/argv",
            json!([[{"kind":"source","path":{"utf8":"missing"}}]]),
        ),
        (
            "/recipe/argv",
            json!([[{"kind":"cwd","path":{"utf8":"bad"}}]]),
        ),
        ("/recipe/lists/sources", json!([])),
        ("/recipe/lists/assets", json!([{"utf8":"missing"}])),
        ("/recipe/env", json!([])),
        ("/recipe/key_version", json!("cpf-build-cache-v2")),
        ("/key_version", json!("garbage")),
    ] {
        let mut changed = serde_json::to_value(&m).unwrap();
        *changed.pointer_mut(pointer).unwrap() = value;
        assert_eq!(
            decode(&changed, &m.key),
            Err(Invalid::Malformed),
            "{pointer}"
        );
    }
    let mut huge = m;
    huge.recipe.argv = vec![vec![Part::Literal {
        value: Native::new("x".repeat(MANIFEST_LIMIT)),
    }]];
    assert_eq!(huge.encode(), Err(Invalid::TooLarge));
}
#[test]
fn recipe_builder_uses_the_composed_stage_and_frozen_inputs() {
    use crate::config::{ConfigRequest, load_config};
    let f = Fixture::new(false);
    fs::write(f.root.join("cpforge.toml"), "schema=1\n").unwrap();
    let path = f.root.join("user.toml");
    fs::write(&path, "schema=1\n[build]\nenv={CHANGED='yes',REMOVED=false}\nenv_remove=['ANOTHER_REMOVAL']\nstdout_cap=1234\n").unwrap();
    let loaded = load_config(&ConfigRequest {
        current_dir: f.root.clone(),
        workspace_root: Some(f.root.clone()),
        config_path: Some(path),
        language: Some("cpp".into()),
        ..ConfigRequest::default()
    });
    let target = loaded.target().unwrap();
    let stage = target.build.unwrap();
    let base = recipe();
    let resolved = ResolvedRecipeInputs {
        cache_root: base.cache_root,
        salt: "salt".into(),
        program: base.program,
        program_sha256: base.program_sha256,
        argv: vec![vec![Part::Source {
            path: Native::new("s"),
        }]],
        final_environment: vec![("CHANGED".into(), "yes".into())],
        cache_env: vec!["SDK".into()],
        limits: Vec::new(),
        output_events: true,
        declaration: base.declaration,
        language: base.language,
        entry: base.entry,
        lists: base.lists,
        inputs: vec![base.inputs[0].clone(), base.inputs[0].clone()],
    };
    let recipe = Recipe::from_stage(&stage, resolved).unwrap();
    assert_eq!(recipe.stdout.budget, 1234);
    assert!(recipe.stdout.events);
    assert_eq!(recipe.inputs.len(), 1);
    for name in ["REMOVED", "ANOTHER_REMOVAL", "SDK"] {
        assert_eq!(
            recipe.env.iter().find(|e| e.name.0 == name).unwrap().value,
            None
        );
    }
    assert!(recipe.key().is_ok());
}

#[test]
fn cancellation_preserves_committed_entries_and_never_returns_a_copy() {
    let f = Fixture::new(false);
    let cancel = CancelToken::new();
    let guard = f
        .store
        .acquire(&f.manifest.key, Duration::from_secs(1), &cancel)
        .unwrap();
    guard.publish(&f.manifest, &f.source).unwrap();
    cancel.cancel();
    assert!(matches!(
        guard.lookup(&f.manifest.recipe, &f.root.join("cancelled"), 5),
        Err(StoreError::Cancelled)
    ));
    assert!(f.entry().exists());
    assert!(!f.root.join("cancelled").exists());
    assert!(matches!(
        guard.fresh_work_tree(),
        Err(StoreError::Cancelled)
    ));
    assert!(matches!(
        describe_artifact(&f.source, &f.manifest.declaration, &[], 5, &cancel),
        Err(StoreError::Cancelled)
    ));
}

#[test]
fn unsupported_versions_are_kept_without_interpreting_future_body_fields() {
    let m = manifest();
    let mut json = serde_json::to_value(&m).unwrap();
    json["schema"] = json!(2);
    json["future"] = json!(1.5);
    assert_eq!(decode(&json, &m.key), Err(Invalid::Newer));
    json["key_version"] = json!({"future": true});
    assert_eq!(decode(&json, &m.key), Err(Invalid::Newer));
    json["schema"] = json!(1);
    json["key_version"] = json!("cpf-build-cache-v2");
    assert_eq!(decode(&json, &m.key), Err(Invalid::Newer));
    json["key_version"] = json!(KEY_VERSION);
    assert_eq!(decode(&json, &m.key), Err(Invalid::Malformed));
}

#[test]
fn publication_rejects_and_evicts_a_corrupt_winner_without_overwriting_it() {
    for corrupt_manifest in [false, true] {
        let f = Fixture::new(false);
        let pin = f.guard();
        pin.publish(&f.manifest, &f.source).unwrap();
        if corrupt_manifest {
            fs::write(f.entry().join("manifest.json"), b"{}").unwrap();
        } else {
            fs::write(f.entry().join("artifact").join("a"), b"wrong").unwrap();
        }
        assert!(pin.publish(&f.manifest, &f.source).is_err());
        assert!(!f.entry().exists());
        assert_eq!(
            pin.publish(&f.manifest, &f.source).unwrap(),
            Publication::Published
        );
    }
}
