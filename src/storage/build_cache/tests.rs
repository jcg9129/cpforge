use super::*;
use crate::supervisor::CancelToken;
use serde_json::{Value as Json, json};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn unlimited_budget() -> std::sync::Arc<crate::storage::budget::JobBudget> {
    std::sync::Arc::new(crate::storage::budget::JobBudget::new(u64::MAX))
}

fn publish_fixture(f: &Fixture, manifest: &Manifest) {
    let guard = f
        .store
        .acquire(&manifest.key, Duration::ZERO, &CancelToken::new())
        .unwrap();
    assert_eq!(
        guard
            .publish(manifest, &f.source, &unlimited_budget())
            .unwrap(),
        Publication::Published
    );
}

fn salted_manifest(f: &Fixture, salt: &str) -> Manifest {
    let mut recipe = f.manifest.recipe.clone();
    recipe.salt = Native::new(salt);
    Manifest::new(
        recipe,
        f.manifest.source_job.clone(),
        f.manifest.created_at.clone(),
        f.manifest.artifact.clone(),
        f.manifest.tree.clone(),
    )
    .unwrap()
}

#[test]
fn maintenance_inventory_is_read_only_and_usage_falls_back_to_creation() {
    let f = Fixture::new(false);
    assert!(f.store.inventory().unwrap().entries.is_empty());
    assert!(!f.store.root().exists());
    publish_fixture(&f, &f.manifest);
    let inventory = f.store.inventory().unwrap();
    assert_eq!(inventory.entries.len(), 1);
    assert_eq!(inventory.entries[0].last_used_at, f.manifest.created_at);
    let usage_path = f.store.root().join(&f.manifest.key).join("usage.json");
    fs::write(&usage_path, b"bad usage").unwrap();
    assert_eq!(
        f.store.inventory().unwrap().entries[0].last_used_at,
        f.manifest.created_at
    );
    let guard = f.guard();
    guard.mark_used("2026-12-14T01:00:00.000Z".into()).unwrap();
    let expected = fs::metadata(f.entry().join("manifest.json")).unwrap().len()
        + 5
        + fs::metadata(usage_path).unwrap().len();
    let inventory = f.store.inventory().unwrap();
    assert_eq!(inventory.bytes, expected);
    assert_eq!(
        inventory.entries[0].last_used_at,
        "2026-12-14T01:00:00.000Z"
    );
}

#[test]
fn lru_uses_timestamp_then_key_bytes_and_skips_pins_without_waiting() {
    let f = Fixture::new(false);
    let second = salted_manifest(&f, "second");
    publish_fixture(&f, &f.manifest);
    publish_fixture(&f, &second);
    let inventory = f.store.inventory().unwrap();
    assert!(inventory.entries[0].key.as_bytes() < inventory.entries[1].key.as_bytes());
    let oldest = inventory.entries[0].key.clone();
    let newest = inventory.entries[1].key.clone();
    let store = Store::new(&f.root, inventory.bytes - inventory.entries[0].bytes).unwrap();
    let pin = f
        .store
        .acquire(&oldest, Duration::ZERO, &CancelToken::new())
        .unwrap();
    let start = Instant::now();
    let report = store.maintain(Maintenance::Evict, &CancelToken::new());
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!((report.busy, report.removed, report.errors), (1, 1, 0));
    assert!(store.root().join(&oldest).join("entry").exists());
    assert!(!store.root().join(&newest).exists());
    let report = store.maintain(Maintenance::Clear, &CancelToken::new());
    assert_eq!((report.busy, report.removed, report.errors), (1, 0, 0));
    drop(pin);
    let report = store.maintain(Maintenance::Clear, &CancelToken::new());
    assert_eq!((report.busy, report.removed, report.errors), (0, 1, 0));
}

#[test]
fn equal_timestamps_evict_by_key_and_recent_usage_overrides_creation() {
    for update_usage in [false, true] {
        let f = Fixture::new(false);
        let second = salted_manifest(&f, "second");
        publish_fixture(&f, &f.manifest);
        publish_fixture(&f, &second);
        let inventory = f.store.inventory().unwrap();
        let first = &inventory.entries[0];
        let second = &inventory.entries[1];
        if update_usage {
            f.store
                .acquire(&first.key, Duration::ZERO, &CancelToken::new())
                .unwrap()
                .mark_used("2026-12-15T00:00:00.000Z".into())
                .unwrap();
        }
        let inventory = f.store.inventory().unwrap();
        let cap = inventory.bytes - inventory.entries[0].bytes;
        let report = Store::new(&f.root, cap)
            .unwrap()
            .maintain(Maintenance::Evict, &CancelToken::new());
        assert_eq!((report.removed, report.errors), (1, 0));
        let removed = if update_usage {
            &second.key
        } else {
            &first.key
        };
        assert!(!f.store.root().join(removed).exists());
    }
}

#[test]
fn racing_clear_skips_a_same_key_miss_through_publication() {
    let f = Fixture::new(false);
    let guard = f.guard();
    let work = guard.fresh_work_tree().unwrap();
    fs::write(work.cwd().join("working"), b"still building").unwrap();
    let store = f.store.clone();
    let (sender, receiver) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        sender
            .send(store.maintain(Maintenance::Clear, &CancelToken::new()))
            .unwrap();
    });
    let report = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    worker.join().unwrap();
    assert_eq!((report.busy, report.removed, report.errors), (1, 0, 0));
    assert!(work.cwd().join("working").exists());
    assert_eq!(
        guard
            .publish(&f.manifest, &f.source, &unlimited_budget())
            .unwrap(),
        Publication::Published
    );
    work.finish().unwrap();
    drop(guard);
    let destination = f.root.join("copy");
    assert!(matches!(
        f.guard()
            .lookup(&f.manifest.recipe, &destination, u64::MAX, |_| Ok(()))
            .unwrap(),
        Lookup::Hit(_)
    ));
    let report = f.store.maintain(Maintenance::Clear, &CancelToken::new());
    assert_eq!((report.removed, report.errors), (1, 0));
    assert_eq!(fs::read(destination.join("a")).unwrap(), b"hello");
}

#[test]
fn crash_leftovers_require_their_key_lock_and_newer_manifests_are_kept() {
    let f = Fixture::new(false);
    publish_fixture(&f, &f.manifest);
    let key = &f.manifest.key;
    let staging = f
        .store
        .root()
        .join(format!(".staging-{key}-0123456789abcdef"));
    let reclaim = f
        .store
        .root()
        .join(format!(".reclaim-{key}-fedcba9876543210"));
    fs::create_dir(&staging).unwrap();
    fs::create_dir(&reclaim).unwrap();
    fs::write(staging.join("partial"), b"partial").unwrap();
    fs::write(reclaim.join("partial"), b"partial").unwrap();
    let pin = f.guard();
    let report = f.store.maintain(Maintenance::Clear, &CancelToken::new());
    assert_eq!(report.busy, 1);
    assert!(staging.exists() && reclaim.exists());
    drop(pin);
    fs::write(f.entry().join("manifest.json"), b"{\"schema\":2}").unwrap();
    let report = f.store.maintain(Maintenance::Evict, &CancelToken::new());
    assert_eq!((report.newer, report.errors, report.removed), (1, 0, 0));
    assert!(!staging.exists() && !reclaim.exists());
    let report = f.store.maintain(Maintenance::Clear, &CancelToken::new());
    assert_eq!((report.newer, report.errors, report.removed), (1, 1, 0));
    assert!(f.entry().exists());
    let staging = f
        .store
        .root()
        .join(format!(".staging-{key}-0123456789abcdef"));
    fs::create_dir(&staging).unwrap();
    fs::create_dir(staging.join("entry")).unwrap();
    fs::write(
        staging.join("entry").join("manifest.json"),
        b"{\"schema\":2}",
    )
    .unwrap();
    let report = f.store.maintain(Maintenance::Clear, &CancelToken::new());
    assert_eq!((report.newer, report.errors), (2, 2));
    assert!(staging.exists());
}

#[test]
fn fsck_checks_artifact_bytes_and_repairs_only_unlocked_supported_entries() {
    let f = Fixture::new(false);
    publish_fixture(&f, &f.manifest);
    fs::write(f.entry().join("artifact").join("a"), b"wrong").unwrap();
    let report = f.store.maintain(Maintenance::Inspect, &CancelToken::new());
    assert!(
        report
            .findings
            .iter()
            .any(|finding| finding.contains("corrupt build cache entry"))
    );
    assert!(f.entry().exists());
    let pin = f.guard();
    let report = f.store.maintain(Maintenance::Repair, &CancelToken::new());
    assert_eq!(report.busy, 1);
    assert!(f.entry().exists());
    drop(pin);
    let report = f.store.maintain(Maintenance::Repair, &CancelToken::new());
    assert_eq!((report.removed, report.errors), (1, 0));
}

#[test]
fn corrupt_entry_and_key_files_are_reported_and_removed_under_their_locks() {
    for key_file in [false, true] {
        let f = Fixture::new(false);
        drop(f.guard());
        let key_path = f.store.root().join(&f.manifest.key);
        let path = if key_file {
            super::store::remove_tree_if_present(&key_path).unwrap();
            key_path
        } else {
            key_path.join("entry")
        };
        fs::write(path, b"broken").unwrap();
        let report = f.store.maintain(Maintenance::Inspect, &CancelToken::new());
        assert_eq!(report.errors, 0);
        assert!(
            report
                .findings
                .iter()
                .any(|finding| finding.contains("corrupt build cache entry"))
        );
        let report = f.store.maintain(Maintenance::Repair, &CancelToken::new());
        assert_eq!((report.removed, report.errors, report.bytes), (1, 0, 6));
    }
}

#[cfg(unix)]
#[test]
fn corrupt_entry_link_is_repaired_without_following_it() {
    let f = Fixture::new(false);
    drop(f.guard());
    std::os::unix::fs::symlink(&f.source, f.entry()).unwrap();
    let report = f.store.maintain(Maintenance::Repair, &CancelToken::new());
    assert_eq!((report.removed, report.errors), (1, 0));
    assert_eq!(fs::read(f.source.join("a")).unwrap(), b"hello");
}

#[test]
fn ordinary_job_pruning_does_not_wait_for_or_remove_build_cache_entries() {
    let f = Fixture::new(false);
    publish_fixture(&f, &f.manifest);
    let pin = f.guard();
    let runs = f.root.join(".cpforge").join("runs");
    let job = runs.join("20261214000000000-0123456789abcdef");
    fs::create_dir_all(&job).unwrap();
    fs::write(job.join("payload"), b"disposable").unwrap();
    let root = f.root.clone();
    let (sender, receiver) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let lock = crate::storage::WorkspaceLock::new(&root).unwrap();
        let guard = lock.acquire("prune").unwrap();
        let selected = crate::storage::prune::select_and_rename(
            &guard,
            crate::storage::prune::PrunePolicy::zero(),
        );
        drop(guard);
        let reclaimed = crate::storage::prune::reclaim(&selected.runs_dir);
        sender.send((selected, reclaimed)).unwrap();
    });
    let (selected, reclaimed) = receiver.recv_timeout(Duration::from_secs(5)).unwrap();
    worker.join().unwrap();
    assert_eq!(selected.renamed.len(), 1);
    assert!(reclaimed.errors.is_empty() && reclaimed.walk.errors.is_empty());
    assert!(!job.exists());
    assert!(f.entry().exists());
    drop(pin);
}

#[test]
fn cancelled_maintenance_does_not_remove_entries() {
    let f = Fixture::new(false);
    publish_fixture(&f, &f.manifest);
    let cancel = CancelToken::new();
    cancel.cancel();
    let report = f.store.maintain(Maintenance::Clear, &cancel);
    assert!(report.cancelled);
    assert_eq!(report.removed, 0);
    assert!(f.entry().exists());
}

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
        profile: None,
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
    newer["key_version"] = json!("cpf-build-cache-v3");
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
        ("PWD".into(), "/build/cwd".into()),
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
    assert!(get("PWD").is_none());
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
        let store = Store::new(&root, u64::MAX).unwrap();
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
            pin.lookup(&f.manifest.recipe, &f.root.join("miss"), 5, |_| Ok(()))
                .unwrap(),
            Lookup::Miss(MissReason::Absent)
        ));
        assert_eq!(
            pin.publish(&f.manifest, &f.source, &unlimited_budget())
                .unwrap(),
            Publication::Published
        );
        assert_eq!(
            pin.publish(&f.manifest, &f.source, &unlimited_budget())
                .unwrap(),
            Publication::Existing
        );
        let result = pin
            .lookup(&f.manifest.recipe, &f.root.join("copy"), 5, |_| Ok(()))
            .unwrap();
        let Lookup::Hit(hit) = result else {
            panic!("expected hit");
        };
        assert_eq!(fs::read(hit.directory.join("a")).unwrap(), b"hello");
        if tree {
            assert!(hit.directory.join("empty").is_dir());
        }
        assert!(matches!(
            pin.lookup(&f.manifest.recipe, &f.root.join("too-small"), 4, |_| Ok(()))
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
        pin.publish(&f.manifest, &f.source, &unlimited_budget())
            .unwrap();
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
            pin.lookup(&f.manifest.recipe, &f.root.join("copy"), 5, |_| Ok(()))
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
    let store = Store::new(&alias, u64::MAX).unwrap();
    assert_eq!(store.root(), f.store.root());
    assert!(!store.root().exists());
    let guard = store
        .acquire(&f.manifest.key, Duration::ZERO, &CancelToken::new())
        .unwrap();
    guard
        .publish(&f.manifest, &f.source, &unlimited_budget())
        .unwrap();
    assert!(matches!(
        guard
            .lookup(&f.manifest.recipe, &f.root.join("copy"), 5, |_| Ok(()))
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
        pin.publish(&f.manifest, &f.source, &unlimited_budget())
            .unwrap();
        let path = if manifest_link {
            f.entry().join("manifest.json")
        } else {
            f.entry().join("artifact").join("a")
        };
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(f.source.join("a"), path).unwrap();
        assert!(matches!(
            pin.lookup(&f.manifest.recipe, &f.root.join("copy"), 5, |_| Ok(()))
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
                guard
                    .publish(&f.manifest, &f.source, &unlimited_budget())
                    .unwrap()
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
        pin.lookup(&f.manifest.recipe, &f.root.join("copy"), 5, |_| Ok(()))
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
        pin.lookup(&f.manifest.recipe, &f.root.join("copy"), 5, |_| Ok(()))
            .unwrap(),
        Lookup::Miss(MissReason::Absent)
    ));
    pin.publish(&f.manifest, &f.source, &unlimited_budget())
        .unwrap();
    assert!(matches!(
        pin.lookup(&f.manifest.recipe, &f.root.join("copy"), 5, |_| Ok(()))
            .unwrap(),
        Lookup::Hit(_)
    ));
}
#[test]
fn newer_entries_are_kept_and_destination_errors_are_not_corrupt_misses() {
    let f = Fixture::new(false);
    let pin = f.guard();
    pin.publish(&f.manifest, &f.source, &unlimited_budget())
        .unwrap();
    fs::create_dir(f.root.join("copy")).unwrap();
    assert!(matches!(
        pin.lookup(&f.manifest.recipe, &f.root.join("copy"), 5, |_| Ok(())),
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
        pin.lookup(&f.manifest.recipe, &f.root.join("newer"), 5, |_| Ok(()))
            .unwrap(),
        Lookup::Miss(MissReason::Newer)
    ));
    assert!(f.entry().exists());
    assert_eq!(
        pin.publish(&f.manifest, &f.source, &unlimited_budget())
            .unwrap(),
        Publication::Newer
    );
}

#[cfg(unix)]
#[test]
fn fixed_binary_key_and_tree_vectors() {
    // E §2 framing, expanded by hand: key has 1,576 bytes, with 38
    // fixed keyed names (all absent), one captured file and four input lists.
    // The 146-byte tree frame contains the root and one empty file.
    let mut recipe = recipe();
    recipe.os = "linux".into();
    recipe.arch = "x86_64".into();
    assert_eq!(
        recipe.key().unwrap(),
        "5a0a59c2567ab0e2947f041c33841371dc096e4d10a9572f6f509dc0a5804c75"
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
fn asset_byte_changes_miss_without_changing_source_inputs() {
    let mut original = recipe();
    original.lists.assets.push(Native::new("z_dictionary"));
    original.inputs.push(Input {
        path: Native::new("z_dictionary"),
        mode: 0o644,
        bytes: 3,
        sha256: sha256(b"old"),
    });
    let key = original.key().unwrap();
    let mut changed = original.clone();
    changed.inputs[1].sha256 = sha256(b"new");
    assert_ne!(changed.key().unwrap(), key);
    assert_eq!(changed.inputs[0], original.inputs[0]);
    assert_eq!(changed.lists, original.lists);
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
        guard
            .publish(&f.manifest, &f.source, &unlimited_budget())
            .unwrap();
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
    let path = Native(std::ffi::OsString::from_vec(vec![b'/', b'c', 0xff]));
    let mut m = manifest();
    m.recipe.program = path.clone();
    m.recipe.argv = vec![vec![Part::Literal { value: path }]];
    // Managed relative paths obey portable-component policy; native absolute
    // paths and literal values still retain their full lossless wire encoding.
    assert_eq!(
        super::codec::relative(
            &Native(std::ffi::OsString::from_vec(vec![b's', 0xff])),
            false
        ),
        Err(Invalid::Malformed)
    );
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
        ("/recipe/key_version", json!("cpf-build-cache-v3")),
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
    // Each value stays within the per-value bound on every native encoding
    // (UTF-16 doubles it on Windows); only the whole manifest is too large.
    let mut huge = m;
    huge.recipe.argv = (0..8)
        .map(|_| {
            vec![Part::Literal {
                value: Native::new("x".repeat(MANIFEST_LIMIT / 4)),
            }]
        })
        .collect();
    assert_eq!(huge.encode(), Err(Invalid::TooLarge));
}
#[test]
fn recipe_builder_uses_the_composed_stage_and_frozen_inputs() {
    use crate::config::{ConfigRequest, load_config};
    let f = Fixture::new(false);
    fs::write(f.root.join("cpforge.toml"), "schema=1\n").unwrap();
    let path = f.root.join("user.toml");
    fs::write(&path, "schema=1\n[build]\nenv={CHANGED='{source}/job-id',REMOVED=false}\nenv_remove=['ANOTHER_REMOVAL']\nstdout_cap=1234\n").unwrap();
    let loaded = load_config(&ConfigRequest {
        current_dir: f.root.clone(),
        workspace_root: Some(f.root.clone()),
        config_path: Some(path),
        profile: None,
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
        final_environment: vec![("CHANGED".into(), "{source}/job-id".into())],
        cache_env: vec!["SDK".into()],
        limits: Vec::new(),
        output_events: true,
        declaration: base.declaration,
        profile: None,
        language: base.language,
        entry: base.entry,
        lists: base.lists,
        inputs: vec![base.inputs[0].clone(), base.inputs[0].clone()],
    };
    let recipe = Recipe::from_stage(&stage, resolved).unwrap();
    assert_eq!(recipe.stdout.budget, 1234);
    assert!(recipe.stdout.events);
    assert_eq!(recipe.inputs.len(), 1);
    assert_eq!(
        recipe
            .env
            .iter()
            .find(|e| e.name.0 == "CHANGED")
            .unwrap()
            .value,
        Some(vec![Part::Literal {
            value: Native::new("{source}/job-id")
        }])
    );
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
    guard
        .publish(&f.manifest, &f.source, &unlimited_budget())
        .unwrap();
    cancel.cancel();
    assert!(matches!(
        guard.lookup(&f.manifest.recipe, &f.root.join("cancelled"), 5, |_| Ok(())),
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
    json["key_version"] = json!("cpf-build-cache-v3");
    assert_eq!(decode(&json, &m.key), Err(Invalid::Newer));
    json["key_version"] = json!(KEY_VERSION);
    assert_eq!(decode(&json, &m.key), Err(Invalid::Malformed));
}

#[test]
fn publication_rejects_and_evicts_a_corrupt_winner_without_overwriting_it() {
    for corrupt_manifest in [false, true] {
        let f = Fixture::new(false);
        let pin = f.guard();
        pin.publish(&f.manifest, &f.source, &unlimited_budget())
            .unwrap();
        if corrupt_manifest {
            fs::write(f.entry().join("manifest.json"), b"{}").unwrap();
        } else {
            fs::write(f.entry().join("artifact").join("a"), b"wrong").unwrap();
        }
        assert!(
            pin.publish(&f.manifest, &f.source, &unlimited_budget())
                .is_err()
        );
        assert!(!f.entry().exists());
        assert_eq!(
            pin.publish(&f.manifest, &f.source, &unlimited_budget())
                .unwrap(),
            Publication::Published
        );
    }
}

#[test]
fn every_managed_relative_component_uses_portable_name_rules() {
    use super::codec::{join_relative, relative};
    let base = if cfg!(windows) {
        PathBuf::from(r"C:\managed")
    } else {
        PathBuf::from("/managed")
    };
    for path in [
        "sub/D:payload.exe",
        "D:payload.exe",
        "D:/payload.exe",
        r"\\server\share\payload.exe",
        r"sub/\\server\share",
        r"\\?\C:\payload.exe",
        r"sub/\\?\C:\payload.exe",
        "a:b",
        "sub/a:b",
        "CON",
        "sub/nul.txt",
        "sub/COM¹.txt",
        "sub/CONOUT$",
        ".",
        "..",
        "sub/.",
        "sub/..",
        "sub/./a",
        "sub/../a",
        "",
        "/a",
        "a/",
        "a//b",
        "a///b",
        r"a\b",
        "sub/trailing.",
        "sub/trailing ",
        "sub/.CPF-temp",
        "sub/\0",
        "sub/\u{7f}",
    ] {
        let path = Native::new(path);
        assert_eq!(relative(&path, false), Err(Invalid::Malformed), "{path:?}");
        if !path.0.is_empty() {
            assert_eq!(
                join_relative(&base, &path),
                Err(Invalid::Malformed),
                "{path:?}"
            );
        }
        let mut recipe = recipe();
        recipe.argv = vec![vec![Part::Output { path: path.clone() }]];
        if !path.0.is_empty() {
            assert_eq!(recipe.key(), Err(Invalid::Malformed), "{path:?}");
            assert_eq!(
                recipe.render(&recipe.argv[0]),
                Err(Invalid::Malformed),
                "{path:?}"
            );
        }
    }
    assert_eq!(relative(&Native::new(""), true), Ok(()));
    assert_eq!(join_relative(&base, &Native::new("")), Ok(base.clone()));
    for path in ["sub/program.exe", "é/源.cpp", "COM10/a"] {
        let expected = path.split('/').fold(base.clone(), |mut p, c| {
            p.push(c);
            p
        });
        assert_eq!(join_relative(&base, &Native::new(path)), Ok(expected));
    }
    assert_eq!(
        relative(&Native::new(format!("sub/{}", "a".repeat(256))), false),
        Err(Invalid::Malformed)
    );
    let mut recipe = recipe();
    recipe.inputs.push(Input {
        path: Native::new("dir/É"),
        ..recipe.inputs[0].clone()
    });
    recipe.inputs.push(Input {
        path: Native::new("DIR/e\u{301}"),
        ..recipe.inputs[0].clone()
    });
    recipe
        .lists
        .sources
        .extend([Native::new("dir/É"), Native::new("DIR/e\u{301}")]);
    recipe
        .inputs
        .sort_by_key(|i| super::key::native_bytes(&i.path.0));
    assert_eq!(recipe.validate(), Err(Invalid::Malformed));
}

#[test]
fn publication_cap_includes_manifest_usage_and_logical_artifact_before_staging() {
    for tree in [false, true] {
        let f = Fixture::new(tree);
        let manifest_bytes = f.manifest.encode().unwrap().len() as u64;
        let usage_bytes = Usage::new(f.manifest.key.clone(), f.manifest.created_at.clone())
            .unwrap()
            .encode()
            .unwrap()
            .len() as u64;
        let total = manifest_bytes + usage_bytes + f.manifest.artifact.bytes();
        let store = Store::new(&f.root, total - 1).unwrap();
        let pin = store
            .acquire(&f.manifest.key, Duration::ZERO, &CancelToken::new())
            .unwrap();
        // Even a missing source cannot trigger staging or copying on refusal.
        assert_eq!(
            pin.publish(&f.manifest, &f.root.join("absent"), &unlimited_budget())
                .unwrap(),
            Publication::Uncacheable(UncacheableReason::CacheBytes)
        );
        assert!(!f.entry().exists());
        assert!(fs::read_dir(store.root()).unwrap().all(|e| {
            !e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".staging-")
        }));
        drop(pin);
        let store = Store::new(&f.root, total).unwrap();
        let pin = store
            .acquire(&f.manifest.key, Duration::ZERO, &CancelToken::new())
            .unwrap();
        assert_eq!(
            pin.publish(&f.manifest, &f.source, &unlimited_budget())
                .unwrap(),
            Publication::Published
        );
        pin.mark_used(f.manifest.created_at.clone()).unwrap();
        let stored = fs::read(f.entry().join("manifest.json")).unwrap().len() as u64
            + fs::read(store.root().join(&f.manifest.key).join("usage.json"))
                .unwrap()
                .len() as u64
            + f.manifest.artifact.bytes();
        assert_eq!(stored, total);
    }
    assert!(super::store::entry_fits(1, 2, u64::MAX - 3, u64::MAX));
    assert!(!super::store::entry_fits(1, 2, u64::MAX - 2, u64::MAX));
    assert!(!super::store::entry_fits(u64::MAX, 1, 0, u64::MAX));
}

#[test]
fn expired_lock_budget_never_attempts_an_available_retry() {
    let start = Instant::now();
    let mut attempts = 0;
    let result = super::store::wait_for_lock(Duration::from_millis(5), &CancelToken::new(), || {
        attempts += 1;
        // Model a key becoming available during the final sleep.
        Ok(attempts > 1)
    });
    assert!(matches!(result, Err(StoreError::CacheBusy)));
    assert_eq!(attempts, 1);
    assert!(start.elapsed() >= Duration::from_millis(5));
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(super::store::wait_for_lock(Duration::ZERO, &CancelToken::new(), || Ok(true)).is_ok());
}

#[test]
fn nested_tree_paths_keep_manifest_separators_and_copy_modes() {
    let mut f = Fixture::new(true);
    fs::create_dir(f.source.join("nested")).unwrap();
    fs::create_dir(f.source.join("nested").join("inner")).unwrap();
    fs::write(
        f.source.join("nested").join("inner").join("file"),
        b"nested",
    )
    .unwrap();
    let (artifact, tree) = describe_artifact(
        &f.source,
        &f.manifest.declaration,
        &[],
        11,
        &CancelToken::new(),
    )
    .unwrap();
    assert!(tree.iter().any(|row| row.path().0 == "nested/inner/file"));
    f.manifest = Manifest::new(
        f.manifest.recipe.clone(),
        f.manifest.source_job.clone(),
        f.manifest.created_at.clone(),
        artifact,
        tree,
    )
    .unwrap();
    assert_eq!(
        Manifest::decode(&f.manifest.encode().unwrap(), &f.manifest.key).unwrap(),
        f.manifest
    );
    let pin = f.guard();
    assert_eq!(
        pin.publish(&f.manifest, &f.source, &unlimited_budget())
            .unwrap(),
        Publication::Published
    );
    let copy = f.root.join("copy");
    assert!(matches!(
        pin.lookup(&f.manifest.recipe, &copy, 11, |_| Ok(()))
            .unwrap(),
        Lookup::Hit(_)
    ));
    assert_eq!(
        fs::read(copy.join("nested").join("inner").join("file")).unwrap(),
        b"nested"
    );
}

#[cfg(unix)]
#[test]
fn opened_storage_capability_cannot_be_redirected_by_an_ancestor_swap() {
    use crate::storage::StorageDirectory;
    use std::ffi::OsStr;
    use std::io::Write;
    let f = Fixture::new(false);
    let original = f.root.join("parent");
    let moved = f.root.join("moved");
    let outside = f.root.join("outside");
    fs::create_dir(&original).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("sentinel"), b"untouched").unwrap();
    let parent = StorageDirectory::open(&original).unwrap();
    // Deterministically arrange the interleaving between checking/opening the
    // parent and creating beneath it that a concurrent attacker can cause.
    fs::rename(&original, &moved).unwrap();
    std::os::unix::fs::symlink(&outside, &original).unwrap();
    let child = parent.create_directory(OsStr::new("child")).unwrap();
    child
        .create_file(OsStr::new("file"))
        .unwrap()
        .write_all(b"owned")
        .unwrap();
    let permissions = child.file.metadata().unwrap().permissions();
    child.set_permissions(permissions).unwrap();
    child
        .rename_to(OsStr::new("file"), &parent, OsStr::new("published"), false)
        .unwrap();
    assert_eq!(fs::read(moved.join("published")).unwrap(), b"owned");
    assert!(!outside.join("published").exists());
    assert!(!outside.join("child").exists());
    assert_eq!(fs::read(outside.join("sentinel")).unwrap(), b"untouched");
    assert!(StorageDirectory::create_all(&original.join("escape")).is_err());
    let pin = f.guard();
    assert!(matches!(
        pin.publish(&f.manifest, &original, &unlimited_budget()),
        Err(StoreError::Io(_))
    ));
    pin.publish(&f.manifest, &f.source, &unlimited_budget())
        .unwrap();
    assert!(matches!(
        pin.lookup(&f.manifest.recipe, &original.join("copy"), 5, |_| Ok(())),
        Err(StoreError::Destination(_))
    ));
    assert!(!outside.join("copy").exists());
    super::store::remove_tree_if_present(&original).unwrap();
    assert_eq!(fs::read(outside.join("sentinel")).unwrap(), b"untouched");
}

#[cfg(windows)]
#[test]
fn windows_absolute_roots_and_native_values_roundtrip_and_render() {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    for root in [
        r"C:\cache",
        r"C:/cache",
        r"\\server\share\cache",
        r"\\?\C:\cache",
        r"\\?\UNC\server\share\cache",
    ] {
        let mut recipe = recipe();
        recipe.cache_root = Native::new(root);
        let mut program: Vec<u16> = r"C:\compiler-".encode_utf16().collect();
        program.extend([0xd800, b'.' as u16, b'e' as u16, b'x' as u16, b'e' as u16]);
        recipe.program = Native(OsString::from_wide(&program));
        let literal = Native(OsString::from_wide(&[0xdc00, 0xd83d, 0xde00]));
        recipe.argv = vec![vec![Part::Literal {
            value: literal.clone(),
        }]];
        assert_eq!(
            super::key::native_bytes(&literal.0),
            [0x00, 0xdc, 0x3d, 0xd8, 0x00, 0xde]
        );
        let m = Manifest::new(
            recipe,
            "20261214000000000-0123456789abcdef".into(),
            "2026-12-14T00:00:00.000Z".into(),
            Artifact::File {
                mode: 0o644,
                bytes: 0,
                sha256: sha256(b""),
            },
            Vec::new(),
        )
        .unwrap();
        assert_eq!(Manifest::decode(&m.encode().unwrap(), &m.key).unwrap(), m);
        assert_eq!(
            m.recipe
                .render(&m.recipe.argv[0])
                .unwrap()
                .encode_wide()
                .collect::<Vec<_>>(),
            literal.0.encode_wide().collect::<Vec<_>>()
        );
        let output = m
            .recipe
            .render(&[Part::Output {
                path: Native::new("sub/program.exe"),
            }])
            .unwrap();
        let expected = PathBuf::from(root)
            .join("builds")
            .join(&m.key)
            .join("build")
            .join("output")
            .join("sub")
            .join("program.exe");
        assert_eq!(PathBuf::from(output), expected);
        let mut unsafe_recipe = m.recipe;
        unsafe_recipe.cache_root = Native::new(r"C:cache");
        assert_eq!(unsafe_recipe.validate(), Err(Invalid::Malformed));
    }
}

#[cfg(windows)]
#[test]
fn opened_storage_capability_pins_windows_ancestors() {
    use crate::storage::StorageDirectory;
    use std::ffi::OsStr;
    let f = Fixture::new(false);
    let parent = f.root.join("parent");
    fs::create_dir(&parent).unwrap();
    fs::create_dir(parent.join("child")).unwrap();
    let directory = StorageDirectory::open(&parent.join("child")).unwrap();
    assert!(fs::rename(&parent, f.root.join("moved")).is_err());
    directory.create_directory(OsStr::new("owned")).unwrap();
    assert!(parent.join("child").join("owned").is_dir());
    drop(directory);
    fs::rename(&parent, f.root.join("moved")).unwrap();
}

#[test]
fn lookup_reserves_only_a_verified_copys_actual_size() {
    use crate::storage::budget::{BudgetUsage, JobBudget};
    use std::sync::Arc;
    let f = Fixture::new(false);
    let pin = f.guard();
    let budget = Arc::new(JobBudget::new(5));
    assert!(matches!(
        pin.lookup(&f.manifest.recipe, &f.root.join("miss"), u64::MAX, |_| {
            panic!("a miss must not reserve copy bytes")
        })
        .unwrap(),
        Lookup::Miss(MissReason::Absent)
    ));
    pin.publish(&f.manifest, &f.source, &unlimited_budget())
        .unwrap();
    let mut charge = None;
    let destination = f.root.join("hit");
    assert!(matches!(
        pin.lookup(&f.manifest.recipe, &destination, u64::MAX, |bytes| {
            assert_eq!(bytes, 5);
            assert!(!destination.exists());
            charge = Some(budget.reserve(bytes).unwrap());
            Ok(())
        })
        .unwrap(),
        Lookup::Hit(_)
    ));
    assert_eq!(
        budget.usage(),
        BudgetUsage {
            retained: 0,
            reserved: 5
        }
    );
    charge.as_mut().unwrap().commit(5).unwrap();
    assert_eq!(
        budget.usage(),
        BudgetUsage {
            retained: 5,
            reserved: 0
        }
    );
    let refused = f.root.join("refused");
    assert!(matches!(
        pin.lookup(&f.manifest.recipe, &refused, u64::MAX, |bytes| {
            budget
                .reserve(bytes)
                .map(drop)
                .map_err(|error| StoreError::Destination(std::io::Error::other(error)))
        }),
        Err(StoreError::Destination(_))
    ));
    assert!(!refused.exists());
    assert!(f.entry().exists());
}

#[test]
fn publication_budget_refusal_keeps_job_copy_and_success_transfers_charge() {
    use crate::storage::budget::{BudgetUsage, JobBudget};
    use std::sync::Arc;
    let f = Fixture::new(false);
    let pin = f.guard();
    let bytes = f.manifest.artifact.bytes() + f.manifest.encode().unwrap().len() as u64;
    let budget = Arc::new(JobBudget::new(bytes - 1));
    assert!(matches!(
        pin.publish(&f.manifest, &f.source, &budget),
        Err(StoreError::Io(_))
    ));
    assert_eq!(fs::read(f.source.join("a")).unwrap(), b"hello");
    assert!(!f.entry().exists());
    assert!(!fs::read_dir(f.store.root()).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".staging-")
    }));
    assert_eq!(budget.usage(), BudgetUsage::default());
    let budget = Arc::new(JobBudget::new(bytes));
    assert_eq!(
        pin.publish(&f.manifest, &f.source, &budget).unwrap(),
        Publication::Published
    );
    assert_eq!(budget.usage(), BudgetUsage::default());
    assert_eq!(fs::read(f.source.join("a")).unwrap(), b"hello");
}

#[test]
fn os_tag_alone_changes_the_key() {
    let mut original = recipe();
    original.os = "linux".into();
    original.program = Native::new("/compiler");
    original.cache_root = Native::new("/cache");
    let mut changed = original.clone();
    changed.os = "macos".into();
    assert_ne!(original.key().unwrap(), changed.key().unwrap());
}

#[test]
fn debug_profile_separates_even_identical_build_recipes() {
    let normal = recipe();
    let mut debug = normal.clone();
    debug.profile = Some("debug".into());
    assert_ne!(normal.key().unwrap(), debug.key().unwrap());
    let encoded = serde_json::to_vec(&debug).unwrap();
    let decoded: Recipe = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(decoded.key().unwrap(), debug.key().unwrap());
    debug.profile = Some("Custom-Debug".into());
    assert!(debug.key().is_ok());
}
