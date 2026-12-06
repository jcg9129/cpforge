//! Root capabilities are exercised directly until the archive writer is available.
#[allow(dead_code)]
mod storage_support;
use cpforge::archive::{ArchiveRootLock, resolve_archive_root};
use cpforge::storage::{ErrorKind, LockOptions, WorkspaceLock};
use std::fs;
use std::time::{Duration, Instant};
use storage_support::Directory;
const SID: &str = "p-20261123T101500123Z-0123456789abcdef";

#[test]
fn overlap_refused_before_bootstrap_and_root_must_exist() {
    let workspace = Directory::new();
    let nested = workspace.path("nested");
    fs::create_dir(&nested).unwrap();
    for path in [
        workspace.0.as_path(),
        nested.as_path(),
        workspace.0.parent().unwrap(),
    ] {
        assert!(matches!(
            ArchiveRootLock::new(&workspace.0, path).unwrap_err().kind,
            ErrorKind::RootOverlap { .. }
        ));
    }
    assert!(!workspace.path(".cpforge-archive").exists());
    assert!(!nested.join(".cpforge-archive").exists());
    assert!(resolve_archive_root(&workspace.0, &workspace.path("absent")).is_err());
    assert!(!workspace.path("absent").exists());
    let root = Directory::new();
    fs::write(root.path("file"), b"not a directory").unwrap();
    assert!(matches!(
        resolve_archive_root(&workspace.0, &root.path("file"))
            .unwrap_err()
            .kind,
        ErrorKind::InvalidPath { .. }
    ));
    fs::create_dir(root.path("child")).unwrap();
    assert_eq!(
        resolve_archive_root(&workspace.0, &root.path("child/..")).unwrap(),
        root.0
    );
}

#[test]
fn marker_bootstrap_validation_and_too_new_are_read_only() {
    let workspace = Directory::new();
    let root = Directory::new();
    let lock = ArchiveRootLock::new(&workspace.0, &root.0).unwrap();
    assert!(fs::read_dir(&root.0).unwrap().next().is_none());
    {
        let guard = lock.acquire("initialize").unwrap();
        assert_eq!(
            fs::read(root.path(".cpforge-archive/root.toml")).unwrap(),
            b"schema = 1\n"
        );
        assert!(guard.staging().is_dir());
    }
    for bytes in [
        "schema=2\nfuture=true\n",
        "schema=1\nextra=true\n",
        "",
        "schema='1'\n",
    ] {
        fs::write(root.path(".cpforge-archive/root.toml"), bytes).unwrap();
        // Only the first pass finds a lock file left by the successful bootstrap.
        match fs::remove_file(root.path(".cpforge-archive/lock")) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => panic!("{e}"),
        }
        assert!(ArchiveRootLock::new(&workspace.0, &root.0).is_err());
        assert!(lock.acquire("invalid").is_err());
        assert_eq!(
            fs::read_to_string(root.path(".cpforge-archive/root.toml")).unwrap(),
            bytes
        );
        assert!(!root.path(".cpforge-archive/lock").exists());
    }
}

#[test]
fn recovery_only_removes_root_staging_and_publications_do_not_clobber() {
    let workspace = Directory::new();
    let root = Directory::new();
    let lock = ArchiveRootLock::new(&workspace.0, &root.0).unwrap();
    {
        let guard = lock.acquire("stage").unwrap();
        let path = guard.stage(SID).unwrap();
        fs::write(path.join("payload"), b"complete").unwrap();
        assert!(guard.publish_directory(SID, "local/p").unwrap().committed);
        let target = root.path("local/p").join(SID).join("manifest.json");
        assert!(
            guard
                .publish_file(&target, &mut &b"manifest"[..])
                .unwrap()
                .committed
        );
        assert!(matches!(
            guard
                .publish_file(&target, &mut &b"other"[..])
                .unwrap_err()
                .kind,
            ErrorKind::Exists { .. }
        ));
        let stage = guard.stage(SID).unwrap();
        fs::write(stage.join("unpublished"), b"discard").unwrap();
        assert!(matches!(
            guard.publish_directory(SID, "local/p").unwrap_err().kind,
            ErrorKind::Exists { .. }
        ));
        assert!(stage.exists());
        let aborted = "p-20261123T101500123Z-fedcba9876543210";
        fs::write(guard.stage(aborted).unwrap().join("copy"), b"abort").unwrap();
        let report = guard.discard_stage(aborted).unwrap();
        assert!(report.errors.is_empty() && report.skipped.is_empty());
        assert!(!guard.staging().join(aborted).exists());
        fs::write(root.path(".cpforge-archive/staging/stray"), b"remove").unwrap();
        fs::write(
            root.path(".cpf-tmp-00000000000000000000000000000000"),
            b"keep",
        )
        .unwrap();
    }
    let workspace_lock = WorkspaceLock::new(&workspace.0).unwrap();
    drop(workspace_lock.acquire("unrelated").unwrap());
    assert!(root.path(".cpforge-archive/staging").join(SID).exists());
    let guard = lock.acquire("recover").unwrap();
    assert!(guard.recovery_warning().is_none());
    assert!(fs::read_dir(guard.staging()).unwrap().next().is_none());
    assert_eq!(
        fs::read(root.path("local/p").join(SID).join("payload")).unwrap(),
        b"complete"
    );
    assert_eq!(
        fs::read(root.path("local/p").join(SID).join("manifest.json")).unwrap(),
        b"manifest"
    );
    assert!(
        root.path(".cpf-tmp-00000000000000000000000000000000")
            .exists()
    );
}

#[test]
fn lock_order_assertion_and_bounded_nonreentrant_acquisition() {
    let workspace = Directory::new();
    let root = Directory::new();
    let lock = ArchiveRootLock::new(&workspace.0, &root.0).unwrap();
    let guard = lock.acquire("hold").unwrap();
    let workspace_lock = WorkspaceLock::new(&workspace.0).unwrap();
    assert!(
        std::panic::catch_unwind(|| {
            let _guard = workspace_lock.acquire("wrong order");
        })
        .is_err()
    );
    assert!(!workspace.path(".cpforge").exists());
    let start = Instant::now();
    let options = LockOptions {
        timeout: Duration::from_millis(50),
        #[cfg(feature = "storage-test-hooks")]
        test_hooks: cpforge::storage::TestHooks::default(),
    };
    assert!(matches!(
        lock.acquire_with_options("recursive", options)
            .unwrap_err()
            .kind,
        ErrorKind::Busy { .. }
    ));
    assert!(start.elapsed() >= Duration::from_millis(50));
    assert!(start.elapsed() < Duration::from_secs(3));
    drop(guard);
    drop(workspace_lock.acquire("allowed after drop").unwrap());
}

#[cfg(unix)]
fn link(source: &std::path::Path, target: &std::path::Path) {
    std::os::unix::fs::symlink(source, target).unwrap();
}
#[cfg(windows)]
fn link(source: &std::path::Path, target: &std::path::Path) {
    // Junctions need no developer-mode symlink privilege on Windows CI.
    assert!(
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(target)
            .arg(source)
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn root_aliases_resolve_before_overlap_and_bootstrap() {
    let workspace = Directory::new();
    let root = Directory::new();
    let outside = Directory::new();
    let alias = workspace.path("alias");
    link(&root.0, &alias);
    assert_eq!(resolve_archive_root(&workspace.0, &alias).unwrap(), root.0);
    fs::create_dir(root.path("child")).unwrap();
    assert_eq!(
        resolve_archive_root(&workspace.0, &alias.join("child")).unwrap(),
        root.path("child")
    );
    let lock = ArchiveRootLock::new(&workspace.0, &alias).unwrap();
    assert!(!root.path(".cpforge-archive").exists());
    let guard = lock.acquire("canonical root").unwrap();
    assert_eq!(guard.root(), root.0);
    assert!(root.path(".cpforge-archive/root.toml").is_file());
    drop(guard);
    link(&workspace.0, &outside.path("workspace-alias"));
    fs::create_dir(workspace.path("nested")).unwrap();
    for path in [
        outside.path("workspace-alias"),
        outside.path("workspace-alias/nested"),
    ] {
        assert!(matches!(
            ArchiveRootLock::new(&workspace.0, &path).unwrap_err().kind,
            ErrorKind::RootOverlap { .. }
        ));
    }
    link(
        workspace.0.parent().unwrap(),
        &outside.path("ancestor-alias"),
    );
    assert!(matches!(
        ArchiveRootLock::new(&workspace.0, &outside.path("ancestor-alias"))
            .unwrap_err()
            .kind,
        ErrorKind::RootOverlap { .. }
    ));
    assert!(!workspace.path(".cpforge-archive").exists());
}

#[test]
fn links_below_roots_in_markers_layouts_and_staging_are_refused() {
    let workspace = Directory::new();
    let root = Directory::new();
    let outside = Directory::new();
    assert!(fs::read_dir(&root.0).unwrap().next().is_none());
    let lock = ArchiveRootLock::new(&workspace.0, &root.0).unwrap();
    let guard = lock.acquire("links").unwrap();
    link(&outside.0, &root.path("local"));
    assert!(
        guard
            .create_layout("local/p")
            .unwrap_err()
            .to_string()
            .contains("link_in_destination")
    );
    link(&outside.0, &guard.staging().join("leftover-link"));
    fs::write(outside.path("sentinel"), b"never follow").unwrap();
    drop(guard);
    drop(lock.acquire("recover link").unwrap());
    assert_eq!(fs::read(outside.path("sentinel")).unwrap(), b"never follow");
    assert!(!root.path(".cpforge-archive/staging/leftover-link").exists());
    let other = Directory::new();
    link(&outside.0, &other.path(".cpforge-archive"));
    assert!(ArchiveRootLock::new(&workspace.0, &other.0).is_err());
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn failed_root_recovery_is_a_warning_and_keeps_the_leftover() {
    use cpforge::storage::TestHooks;
    let workspace = Directory::new();
    let root = Directory::new();
    let lock = ArchiveRootLock::new(&workspace.0, &root.0).unwrap();
    let stage = {
        let guard = lock.acquire("stage").unwrap();
        guard.stage(SID).unwrap()
    };
    let options = LockOptions {
        test_hooks: TestHooks {
            recovery_remove_failure: Some(stage.clone()),
            ..TestHooks::default()
        },
        ..LockOptions::default()
    };
    let guard = lock
        .acquire_with_options("recover failure", options)
        .unwrap();
    assert_eq!(
        guard.recovery_warning().unwrap().paths.as_slice(),
        std::slice::from_ref(&stage)
    );
    assert!(stage.exists());
    drop(guard);
    drop(lock.acquire("retry").unwrap());
    assert!(!stage.exists());
}

fn wait_for(path: &std::path::Path) {
    let start = Instant::now();
    while !path.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "barrier timed out: {}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_child(child: &mut std::process::Child) -> std::process::ExitStatus {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if start.elapsed() > Duration::from_secs(15) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("root driver timed out");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn driver(
    workspace: &Directory,
    root: &Directory,
    controls: &Directory,
    mode: &str,
) -> std::process::Child {
    std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "root_driver", "--nocapture"])
        .env("CPF_ROOT_DRIVER_WORKSPACE", &workspace.0)
        .env("CPF_ROOT_DRIVER_ROOT", &root.0)
        .env("CPF_ROOT_DRIVER_CONTROLS", &controls.0)
        .env("CPF_ROOT_DRIVER_MODE", mode)
        .spawn()
        .unwrap()
}

#[test]
fn processes_serialize_and_only_recover_after_the_staging_owner_dies() {
    let workspace = Directory::new();
    let root = Directory::new();
    let controls = Directory::new();
    let mut owner = driver(&workspace, &root, &controls, "owner");
    wait_for(&controls.path("copied-2"));
    let staging = root.path(".cpforge-archive/staging").join(SID);
    assert_eq!(fs::read(staging.join("second")).unwrap(), b"second copy");
    let mut busy = driver(&workspace, &root, &controls, "busy");
    assert!(wait_child(&mut busy).success());
    let mut waiter = driver(&workspace, &root, &controls, "waiter");
    wait_for(&controls.path("waiting"));
    std::thread::sleep(Duration::from_millis(150));
    assert!(waiter.try_wait().unwrap().is_none());
    assert!(staging.exists());
    // An unrelated workspace mutation is possible during the bulk-copy barrier.
    let workspace_lock = WorkspaceLock::new(&workspace.0).unwrap();
    drop(workspace_lock.acquire("tag while copying").unwrap());
    assert!(staging.exists());
    owner.kill().unwrap();
    owner.wait().unwrap();
    assert!(wait_child(&mut waiter).success());
    assert!(!staging.exists());
    assert!(controls.path("recovered").exists());
}

#[test]
#[ignore = "subprocess-only root staging driver"]
fn root_driver() {
    let Some(workspace) = std::env::var_os("CPF_ROOT_DRIVER_WORKSPACE") else {
        return;
    };
    let root = std::path::PathBuf::from(std::env::var_os("CPF_ROOT_DRIVER_ROOT").unwrap());
    let controls = std::path::PathBuf::from(std::env::var_os("CPF_ROOT_DRIVER_CONTROLS").unwrap());
    let mode = std::env::var("CPF_ROOT_DRIVER_MODE").unwrap();
    let lock = ArchiveRootLock::new(std::path::Path::new(&workspace), &root).unwrap();
    if mode == "busy" {
        let start = Instant::now();
        let options = LockOptions {
            timeout: Duration::from_millis(100),
            #[cfg(feature = "storage-test-hooks")]
            test_hooks: cpforge::storage::TestHooks::default(),
        };
        assert!(matches!(
            lock.acquire_with_options("contender", options)
                .unwrap_err()
                .kind,
            ErrorKind::Busy { .. }
        ));
        assert!(start.elapsed() >= Duration::from_millis(100));
        return;
    }
    if mode == "waiter" {
        fs::write(controls.join("waiting"), b"").unwrap();
    }
    let guard = lock.acquire("root driver").unwrap();
    if mode == "owner" {
        let stage = guard.stage(SID).unwrap();
        fs::write(stage.join("first"), b"first copy").unwrap();
        fs::write(stage.join("second"), b"second copy").unwrap();
        // Test-only equivalent of the writer's archive.copied#2 barrier.
        fs::write(controls.join("copied-2"), b"").unwrap();
        wait_for(&controls.join("release-owner"));
    } else {
        assert!(fs::read_dir(guard.staging()).unwrap().next().is_none());
        fs::write(controls.join("recovered"), b"").unwrap();
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn independent_layout_creator_is_rechecked_for_directory_or_file() {
    let workspace = Directory::new();
    let root = Directory::new();
    let controls = Directory::new();
    for kind in ["directory", "file"] {
        let barriers = controls.path(kind);
        fs::create_dir(&barriers).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "layout_driver", "--nocapture"])
            .env("CPF_ROOT_DRIVER_WORKSPACE", &workspace.0)
            .env("CPF_ROOT_DRIVER_ROOT", &root.0)
            .env("CPF_ROOT_DRIVER_CONTROLS", &barriers)
            .env("CPF_ROOT_LAYOUT_KIND", kind)
            .env("CPF_STORAGE_PAUSE_AT", "archive.before_layout_create")
            .env("CPF_STORAGE_BARRIER_DIR", &barriers)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (ready, paused) = std::sync::mpsc::channel();
        let output = std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stdout).lines() {
                if line
                    .unwrap()
                    .contains("CPF-PAUSED archive.before_layout_create")
                {
                    ready.send(()).unwrap();
                }
            }
        });
        wait_for(&barriers.join("checked"));
        paused.recv_timeout(Duration::from_secs(15)).unwrap();
        if kind == "directory" {
            fs::create_dir(root.path(kind)).unwrap();
        } else {
            fs::write(root.path(kind), b"concurrent").unwrap();
        }
        fs::write(barriers.join("archive.before_layout_create.release"), b"").unwrap();
        assert!(wait_child(&mut child).success());
        output.join().unwrap();
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
fn pinned_creation_parents_cannot_redirect_staging_or_layout_outside_root() {
    use std::io::{BufRead, Write};
    use std::process::Stdio;

    for mode in ["stage", "layout"] {
        let workspace = Directory::new();
        let root = Directory::new();
        let outside = Directory::new();
        let controls = Directory::new();
        fs::create_dir(root.path("local")).unwrap();
        let point = if mode == "stage" {
            "archive.before_stage_create"
        } else {
            "archive.before_layout_create"
        };
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "creation_swap_driver",
                "--nocapture",
            ])
            .env("CPF_ROOT_DRIVER_WORKSPACE", &workspace.0)
            .env("CPF_ROOT_DRIVER_ROOT", &root.0)
            .env("CPF_ROOT_DRIVER_CONTROLS", &controls.0)
            .env("CPF_ROOT_DRIVER_MODE", mode)
            .env("CPF_STORAGE_PAUSE_AT", point)
            .env_remove("CPF_STORAGE_BARRIER_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (ready, paused) = std::sync::mpsc::channel();
        let output = std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines() {
                if line.unwrap().contains("CPF-PAUSED archive.") {
                    ready.send(()).unwrap();
                }
            }
        });
        paused.recv_timeout(Duration::from_secs(15)).unwrap();
        if mode == "layout" {
            // The first component opens local/; pause again with that parent
            // pinned immediately before creating its child p/.
            child.stdin.as_mut().unwrap().write_all(b"x").unwrap();
            paused.recv_timeout(Duration::from_secs(15)).unwrap();
        }
        let parent = if mode == "stage" {
            root.path(".cpforge-archive/staging")
        } else {
            root.path("local")
        };
        let moved = root.path("moved-parent");
        let swapped = match fs::rename(&parent, &moved) {
            Ok(()) => true,
            Err(error) => {
                #[cfg(unix)]
                panic!("swap pinned parent: {error}");
                #[cfg(windows)]
                {
                    // Windows denies replacement while the parent is pinned:
                    // access denied (5) or a sharing violation (32).
                    assert!(
                        error.kind() == std::io::ErrorKind::PermissionDenied
                            || matches!(error.raw_os_error(), Some(5 | 32)),
                        "{error:?}"
                    );
                    false
                }
            }
        };
        if swapped {
            link(&outside.0, &parent);
            fs::write(controls.path("swapped"), b"").unwrap();
        }
        child.stdin.as_mut().unwrap().write_all(b"x").unwrap();
        assert!(wait_child(&mut child).success());
        output.join().unwrap();
        assert!(fs::read_dir(&outside.0).unwrap().next().is_none());
        #[cfg(unix)]
        assert!(moved.join(if mode == "stage" { SID } else { "p" }).is_dir());
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
#[ignore = "subprocess-only pinned creation barrier driver"]
fn creation_swap_driver() {
    let Some(workspace) = std::env::var_os("CPF_ROOT_DRIVER_WORKSPACE") else {
        return;
    };
    let root = std::path::PathBuf::from(std::env::var_os("CPF_ROOT_DRIVER_ROOT").unwrap());
    let controls = std::path::PathBuf::from(std::env::var_os("CPF_ROOT_DRIVER_CONTROLS").unwrap());
    let mode = std::env::var("CPF_ROOT_DRIVER_MODE").unwrap();
    let lock = ArchiveRootLock::new(std::path::Path::new(&workspace), &root).unwrap();
    let guard = lock.acquire("pinned creation").unwrap();
    let result = if mode == "stage" {
        guard.stage(SID)
    } else {
        guard.create_layout("local/p")
    };
    if controls.join("swapped").exists() {
        let error = result.unwrap_err();
        if mode == "layout" {
            assert!(error.to_string().contains("link_in_destination"));
        }
    } else {
        assert!(result.unwrap().is_dir());
    }
}

#[cfg(feature = "storage-test-hooks")]
#[test]
#[ignore = "subprocess-only layout barrier driver"]
fn layout_driver() {
    let Some(workspace) = std::env::var_os("CPF_ROOT_DRIVER_WORKSPACE") else {
        return;
    };
    let root = std::path::PathBuf::from(std::env::var_os("CPF_ROOT_DRIVER_ROOT").unwrap());
    let controls = std::path::PathBuf::from(std::env::var_os("CPF_ROOT_DRIVER_CONTROLS").unwrap());
    let kind = std::env::var("CPF_ROOT_LAYOUT_KIND").unwrap();
    let lock = ArchiveRootLock::new(std::path::Path::new(&workspace), &root).unwrap();
    let guard = lock.acquire("concurrent creator").unwrap();
    guard.check_layout(&kind).unwrap();
    fs::write(controls.join("checked"), b"").unwrap();
    assert_eq!(guard.create_layout(&kind).is_ok(), kind == "directory");
}

#[test]
fn cached_root_handle_retries_when_the_lock_entry_is_replaced() {
    let workspace = Directory::new();
    let root = Directory::new();
    let lock = ArchiveRootLock::new(&workspace.0, &root.0).unwrap();
    drop(lock.acquire("initialize").unwrap());
    let path = root.path(".cpforge-archive/lock");
    fs::remove_file(&path).unwrap();
    fs::write(&path, b"dedicated lock; never read while held").unwrap();
    drop(lock.acquire("replacement").unwrap());
    assert_eq!(
        fs::read(&path).unwrap(),
        b"dedicated lock; never read while held"
    );
}
