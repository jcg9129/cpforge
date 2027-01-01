use super::*;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

struct Running(Option<Child>);
impl Running {
    fn start(command: &mut Command) -> Self {
        Self(Some(
            command
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        ))
    }
    fn finish(mut self, bound: Duration) -> Output {
        let deadline = Instant::now() + bound;
        loop {
            if self.0.as_mut().unwrap().try_wait().unwrap().is_some() {
                return self.0.take().unwrap().wait_with_output().unwrap();
            }
            assert!(
                Instant::now() < deadline,
                "clipboard command exceeded {bound:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
fn document(output: &Output, code: i32) -> Value {
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    if doc["document"] == "submit" {
        assert_eq!(doc["submission"]["publication"]["kind"], "published");
    }
    doc
}

#[cfg(unix)]
fn helper(f: &Fixture, script: &str) -> Command {
    use std::os::unix::fs::PermissionsExt;
    for name in ["pbcopy", "wl-copy", "xclip"] {
        let relative = format!("bin/{name}");
        f.write(&relative, format!("#!/bin/sh\n{script}\n"));
        fs::set_permissions(f.path(&relative), fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut cmd = f.command();
    cmd.args(["submit-prep", "--copy", "--json"])
        .env("PATH", f.path("bin"))
        .env("WAYLAND_DISPLAY", "wayland-test")
        .env_remove("DISPLAY");
    #[cfg(feature = "storage-test-hooks")]
    cmd.env("CPF_STORAGE_SPAWN_COUNTER", f.path("spawn-count"));
    cmd
}

#[cfg(unix)]
#[test]
fn helper_receives_the_exact_published_bytes_and_no_copy_overrides_config() {
    let f = Fixture::new("sources=['main.cpp']\n");
    let bytes = b"ASCII, \xce\xb1\xce\xb2\xce\xb3\n\xff\0";
    f.write("problems/p/main.cpp", bytes);
    let mut cmd = helper(
        &f,
        "/bin/cat > received; printf '%s\\n' \"$PWD\" > helper-cwd; printf '%s\\n' \"$@\" > helper-args",
    );
    let out = Running::start(&mut cmd).finish(Duration::from_secs(5));
    let doc = document(&out, 0);
    assert_eq!(doc["submission"]["clipboard"]["kind"], "copied");
    assert_eq!(doc["warnings"], serde_json::json!([]));
    assert_eq!(fs::read(f.path("received")).unwrap(), bytes);
    assert_eq!(
        fs::read_to_string(f.path("helper-cwd")).unwrap().trim(),
        f.0.0.to_str().unwrap()
    );
    #[cfg(target_os = "linux")]
    {
        let out = Running::start(cmd.env_remove("WAYLAND_DISPLAY").env("DISPLAY", ":test"))
            .finish(Duration::from_secs(5));
        assert_eq!(
            document(&out, 0)["submission"]["clipboard"]["kind"],
            "copied"
        );
        assert_eq!(
            fs::read_to_string(f.path("helper-args")).unwrap(),
            "-selection\nclipboard\n"
        );
    }
    f.write(
        "cpforge.toml",
        "schema=1\ndefault_language='cpp'\n[submit]\nclipboard=true\n",
    );
    fs::remove_file(f.path("received")).unwrap();
    let out = f.run(&["submit-prep", "--no-copy", "--json"], 0);
    assert_eq!(
        document(&out, 0)["submission"]["clipboard"]["kind"],
        "not_requested"
    );
    assert!(!f.path("received").exists());
    let _ = helper(&f, "/bin/cat > received");
    // The setting alone requests the helper.
    let mut cmd = {
        let mut from_setting = f.command();
        from_setting
            .args(["submit-prep", "--json"])
            .env("PATH", f.path("bin"))
            .env("WAYLAND_DISPLAY", "test");
        from_setting
    };
    let out = Running::start(&mut cmd).finish(Duration::from_secs(5));
    assert_eq!(
        document(&out, 0)["submission"]["clipboard"]["kind"],
        "copied"
    );
    assert_eq!(fs::read(f.path("received")).unwrap(), bytes);
}

#[cfg(unix)]
#[test]
fn platform_and_display_select_the_named_helper() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new("sources=['main.cpp']\n");
    let mut cmd = helper(&f, "");
    for name in ["pbcopy", "wl-copy", "xclip"] {
        f.write(&format!("bin/{name}"), format!("#!/bin/sh\nprintf '%s\\n' '{name}' > selected\nprintf '%s\\n' \"$@\" > arguments\n/bin/cat > received\n"));
        fs::set_permissions(
            f.path(&format!("bin/{name}")),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    for wayland in [true, false] {
        cmd.env("DISPLAY", ":test");
        if wayland {
            cmd.env("WAYLAND_DISPLAY", "wayland-test");
        } else {
            cmd.env_remove("WAYLAND_DISPLAY");
        }
        let out = Running::start(&mut cmd).finish(Duration::from_secs(5));
        assert_eq!(
            document(&out, 0)["submission"]["clipboard"]["kind"],
            "copied"
        );
        let expected = if cfg!(target_os = "macos") {
            "pbcopy"
        } else if wayland {
            "wl-copy"
        } else {
            "xclip"
        };
        assert_eq!(
            fs::read_to_string(f.path("selected")).unwrap(),
            format!("{expected}\n")
        );
        assert_eq!(fs::read(f.path("received")).unwrap(), b"int main() {}\n");
        assert_eq!(
            fs::read_to_string(f.path("arguments")).unwrap(),
            if expected == "xclip" {
                "-selection\nclipboard\n"
            } else {
                "\n"
            }
        );
    }
}

#[cfg(unix)]
#[test]
fn missing_helper_and_absent_display_are_warnings() {
    let f = Fixture::new("sources=['main.cpp']\n");
    fs::create_dir(f.path("empty-bin")).unwrap();
    let mut cmd = f.command();
    cmd.args(["submit-prep", "--copy", "--json"])
        .env("PATH", f.path("empty-bin"))
        .env("WAYLAND_DISPLAY", "test")
        .env_remove("DISPLAY");
    let out = Running::start(&mut cmd).finish(Duration::from_secs(5));
    let doc = document(&out, 0);
    let clipboard = serde_json::json!({"kind":"unavailable", "reason":"tool_missing"});
    assert_eq!(doc["submission"]["clipboard"], clipboard);
    assert_eq!(
        doc["warnings"],
        serde_json::json!([{
            "kind":"clipboard",
            "outcome":clipboard,
            "message":"not copied to the clipboard: tool missing. Open the file above and copy it manually."
        }])
    );
    #[cfg(target_os = "linux")]
    {
        let out = Running::start(cmd.env("WAYLAND_DISPLAY", "").env("DISPLAY", ""))
            .finish(Duration::from_secs(5));
        assert_eq!(
            document(&out, 0)["submission"]["clipboard"],
            serde_json::json!({"kind":"unavailable", "reason":"no_display"})
        );
    }
}

#[cfg(unix)]
#[test]
fn no_primary_and_large_primary_skip_the_helper() {
    let f = Fixture::new("sources=['main.cpp']\nsupport_files=['header.h']\n");
    f.write("problems/p/header.h", "header");
    for (settings, reason) in [
        (
            "sources=['main.cpp']\nsupport_files=['header.h']\n",
            "no_primary",
        ),
        ("sources=['main.cpp']\n", "too_large"),
    ] {
        f.problem(settings);
        if reason == "too_large" {
            f.write("problems/p/main.cpp", vec![b'x'; 5 * 1024 * 1024]);
        }
        let mut cmd = helper(&f, "printf called > called");
        let out = Running::start(&mut cmd).finish(Duration::from_secs(5));
        assert_eq!(
            document(&out, 0)["submission"]["clipboard"],
            serde_json::json!({"kind":"skipped", "reason":reason})
        );
        assert!(!f.path("called").exists());
        #[cfg(feature = "storage-test-hooks")]
        assert_eq!(fs::read_to_string(f.path("spawn-count")).unwrap(), "0");
    }
}

#[cfg(unix)]
#[test]
fn helper_exit_signal_and_blocked_reader_leave_publication_successful() {
    for (script, reason) in [
        ("exit 1", "exit"),
        ("kill -TERM $$", "exit"),
        ("exec /bin/sleep 10", "timeout"),
    ] {
        let f = Fixture::new("sources=['main.cpp']\n");
        // Larger than pipe capacity: stdin must be File, never a cpf write loop.
        f.write("problems/p/main.cpp", vec![b'x'; 1024 * 1024]);
        let mut cmd = helper(&f, script);
        #[cfg(feature = "storage-test-hooks")]
        cmd.env("CPF_STORAGE_CLIPBOARD_TRACE", f.path("trace"));
        let out = Running::start(&mut cmd).finish(Duration::from_secs(5));
        let doc = document(&out, 0);
        assert_eq!(doc["submission"]["clipboard"]["kind"], "failed");
        assert_eq!(doc["submission"]["clipboard"]["reason"], reason);
        if script == "exit 1" {
            assert_eq!(
                doc["submission"]["clipboard"]["message"],
                "Exited { code: 1 }"
            );
            assert!(String::from_utf8_lossy(&out.stderr).contains("tool exited with code 1"));
        }
        for forbidden in ["Exited {", "Some(", "Signalled {", "Confirmed", "Released"] {
            assert!(
                !String::from_utf8_lossy(&out.stderr).contains(forbidden),
                "{out:?}"
            );
        }
        assert!(f.version(id(&doc)).exists());
        #[cfg(feature = "storage-test-hooks")]
        {
            let trace = fs::read_to_string(f.path("trace")).unwrap();
            assert!(trace.contains("helper.reaped"), "{trace}");
            assert!(!out.stdout.windows(7).any(|bytes| bytes == b"Unknown"));
            assert!(
                trace.contains(if reason == "timeout" {
                    "Confirmed"
                } else {
                    "Released"
                }),
                "{trace}"
            );
        }
    }
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
fn wait_file(path: &Path) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fs::metadata(path).is_ok_and(|metadata| metadata.len() != 0) {
        assert!(Instant::now() < deadline, "missing {}", path.display());
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn clipboard_rereads_the_primary_after_unlock_and_rejects_corruption() {
    let f = Fixture::new("sources=['main.cpp']\n");
    let mut cmd = helper(&f, "printf called > called");
    cmd.env("CPF_STORAGE_PAUSE_AT", "submit.clipboard")
        .env("CPF_STORAGE_BARRIER_DIR", &f.0.0)
        .env("CPF_STORAGE_CLIPBOARD_TRACE", f.path("trace"));
    let child = Running::start(&mut cmd);
    wait_file(&f.path("trace"));
    // The source-copy transaction has released the lock by this barrier.
    let lock = f.0.lock();
    let guard = lock.acquire("clipboard test").unwrap();
    let current = f.current();
    fs::write(
        f.version(&current).join("files").join("main.cpp"),
        "changed",
    )
    .unwrap();
    drop(guard);
    fs::write(f.path("submit.clipboard.release"), "release").unwrap();
    let doc = document(&child.finish(Duration::from_secs(5)), 0);
    assert_eq!(doc["submission"]["clipboard"]["reason"], "io");
    assert!(!f.path("called").exists());
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn publication_failure_and_thread_exhaustion_create_no_helper() {
    let f = Fixture::new("sources=['main.cpp']\n");
    let mut cmd = helper(&f, "printf called > called");
    cmd.env("CPF_STORAGE_HELPER_NO_CREDITS", "1")
        .env("CPF_STORAGE_CLIPBOARD_TRACE", f.path("trace"));
    let out = Running::start(&mut cmd).finish(Duration::from_secs(5));
    let doc = document(&out, 0);
    assert_eq!(doc["submission"]["clipboard"]["reason"], "helper");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("could not start the clipboard tool"),
        "{stderr}"
    );
    assert!(!stderr.contains("Worker"), "{stderr}");
    assert!(
        doc["submission"]["clipboard"]["message"]
            .as_str()
            .unwrap()
            .contains("Worker")
    );
    assert!(!f.path("called").exists());
    assert_eq!(fs::read_to_string(f.path("spawn-count")).unwrap(), "0");
    assert!(
        !fs::read_to_string(f.path("trace"))
            .unwrap()
            .contains("helper.created")
    );
    f.write(".cpforge/submit/p/current", "schema=2\n");
    let out = Running::start(cmd.env_remove("CPF_STORAGE_HELPER_NO_CREDITS"))
        .finish(Duration::from_secs(5));
    assert_eq!(document(&out, 8)["document"], "error");
    assert!(!f.path("called").exists());
    assert_eq!(fs::read_to_string(f.path("spawn-count")).unwrap(), "0");
    // Commit point 1 suffices even if replacing current fails: clipboard work
    // must neither hide the published file nor replace the partial status.
    f.write(
        ".cpforge/submit/p/current",
        format!("schema=1\nversion='{}'\n", id(&doc)),
    );
    let out = Running::start(cmd.env("CPF_STORAGE_SUBMIT_FAULT", "current"))
        .finish(Duration::from_secs(5));
    assert_eq!(document(&out, 9)["document"], "error");
    assert!(f.path("called").exists());
    assert_eq!(fs::read_to_string(f.path("spawn-count")).unwrap(), "1");
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
struct Descendant(Option<i32>);
#[cfg(all(unix, feature = "storage-test-hooks"))]
impl Drop for Descendant {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            unsafe {
                libc::kill(pid, libc::SIGKILL);
            }
        }
    }
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn success_hands_off_the_selection_server_and_stop_triggers_kill_it() {
    #[cfg(target_os = "linux")]
    {
        // Subreaper state belongs to this isolated runner only. It never waits
        // for an arbitrary child: each adopted descendant is reaped by pid.
        if std::env::var_os("CPF_CLIPBOARD_SUBREAPER_CHILD").is_none() {
            let mut cmd = Command::new(std::env::current_exe().unwrap());
            cmd.args([
                "--exact",
                "clipboard::success_hands_off_the_selection_server_and_stop_triggers_kill_it",
                "--test-threads=1",
            ])
            .env("CPF_CLIPBOARD_SUBREAPER_CHILD", "1");
            let out = Running::start(&mut cmd).finish(Duration::from_secs(15));
            assert!(out.status.success(), "{out:?}");
            return;
        }
        assert_eq!(
            unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) },
            0
        );
    }
    for mode in [
        "release",
        "timeout",
        "cancel",
        "handoff_cancel",
        "released_cancel",
    ] {
        let hands_off = matches!(mode, "release" | "handoff_cancel" | "released_cancel");
        let cancelled = matches!(mode, "cancel" | "handoff_cancel" | "released_cancel");
        let f = Fixture::new("sources=['main.cpp']\n");
        let script = format!(
            "/bin/sleep 30 &\nprintf '%s' \"$!\" > descendant\n{}",
            if hands_off {
                "exit 0"
            } else {
                "exec /bin/sleep 10"
            }
        );
        let mut cmd = helper(&f, &script);
        cmd.env("CPF_STORAGE_CLIPBOARD_TRACE", f.path("trace"))
            .env("CPF_STORAGE_RUN_WAITING", f.path("waiting"))
            .env("CPF_STORAGE_SIGNAL_READY", f.path("signal-ready"));
        let handoff_barrier = match mode {
            "handoff_cancel" => Some("helper.before_handoff"),
            "released_cancel" => Some("helper.handoff"),
            _ => None,
        };
        if let Some(barrier) = handoff_barrier {
            cmd.env("CPF_STORAGE_PAUSE_AT", barrier)
                .env("CPF_STORAGE_BARRIER_DIR", &f.0.0);
        }
        let child = Running::start(&mut cmd);
        wait_file(&f.path("waiting"));
        wait_file(&f.path("descendant"));
        let pid: i32 = fs::read_to_string(f.path("descendant"))
            .unwrap()
            .parse()
            .unwrap();
        let mut descendant = Descendant(Some(pid));
        let started = Instant::now();
        if let Some(barrier) = handoff_barrier {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !fs::read_to_string(f.path("trace"))
                .unwrap()
                .lines()
                .any(|line| line == barrier)
            {
                assert!(Instant::now() < deadline, "handoff barrier {barrier}");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        if cancelled {
            assert_eq!(
                unsafe { libc::kill(child.0.as_ref().unwrap().id() as i32, libc::SIGINT) },
                0
            );
            wait_file(&f.path("signal-ready"));
        }
        if let Some(barrier) = handoff_barrier {
            fs::write(f.path(&format!("{barrier}.release")), "release").unwrap();
        }
        let out = child.finish(Duration::from_secs(5));
        if cancelled {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(out.status.signal(), Some(libc::SIGINT), "{out:?}");
        } else {
            assert_eq!(out.status.code(), Some(0), "{out:?}");
        }
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(f.version(id(&doc)).exists());
        let trace = fs::read_to_string(f.path("trace")).unwrap();
        assert_eq!(fs::read_to_string(f.path("spawn-count")).unwrap(), "1");
        assert!(trace.contains("helper.reaped"), "{trace}");
        if matches!(mode, "release" | "released_cancel") {
            assert_eq!(doc["submission"]["clipboard"]["kind"], "copied");
            assert!(trace.contains("Released"), "{trace}");
            assert!(started.elapsed() < Duration::from_secs(1));
            assert_eq!(
                unsafe { libc::kill(pid, 0) },
                0,
                "selection server was killed"
            );
        } else {
            assert_eq!(
                doc["submission"]["clipboard"]["reason"],
                if cancelled { "cancelled" } else { "timeout" }
            );
            assert!(
                trace.contains("Confirmed") && !trace.contains("Released"),
                "{trace}"
            );
            let deadline = Instant::now() + Duration::from_secs(1);
            loop {
                // A zombie has no live identity; its entry need not disappear.
                let gone = unsafe { libc::kill(pid, 0) } != 0;
                #[cfg(target_os = "linux")]
                let zombie = fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                    stat.rsplit_once(')')
                        .unwrap()
                        .1
                        .trim_start()
                        .starts_with('Z')
                });
                #[cfg(target_os = "macos")]
                let zombie = {
                    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
                    let size = size_of::<libc::proc_bsdinfo>() as i32;
                    let read = unsafe {
                        libc::proc_pidinfo(
                            pid,
                            libc::PROC_PIDTBSDINFO,
                            1,
                            (&mut info as *mut libc::proc_bsdinfo).cast(),
                            size,
                        )
                    };
                    read == size && info.pbi_status == libc::SZOMB
                };
                if gone || zombie {
                    #[cfg(target_os = "macos")]
                    descendant.0.take();
                    break;
                }
                assert!(Instant::now() < deadline, "descendant {pid} still live");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        #[cfg(target_os = "linux")]
        {
            // After cpf exits this runner owns the adopted process. Reap only
            // this pid, then assert disappearance on Linux, never on macOS.
            if matches!(mode, "release" | "released_cancel") {
                assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let result = unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
                if result == pid {
                    break;
                }
                assert_eq!(result, 0, "{}", std::io::Error::last_os_error());
                assert!(Instant::now() < deadline, "descendant reap deadline");
                std::thread::sleep(Duration::from_millis(5));
            }
            descendant.0.take();
            assert!(!Path::new(&format!("/proc/{pid}")).exists());
        }
    }
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn intent_before_host_creation_skips_clipboard_and_preserves_the_version() {
    use std::os::unix::process::ExitStatusExt;
    let f = Fixture::new("sources=['main.cpp']\n");
    let mut cmd = helper(&f, "printf called > called");
    cmd.env("CPF_STORAGE_PAUSE_AT", "submit.clipboard")
        .env("CPF_STORAGE_BARRIER_DIR", &f.0.0)
        .env("CPF_STORAGE_SIGNAL_READY", f.path("signal-ready"))
        .env("CPF_STORAGE_CLIPBOARD_TRACE", f.path("trace"));
    let child = Running::start(&mut cmd);
    wait_file(&f.path("trace"));
    assert_eq!(
        unsafe { libc::kill(child.0.as_ref().unwrap().id() as i32, libc::SIGINT) },
        0
    );
    // The control thread polls intent before acknowledging the first signal;
    // no verdict lock is held at the publication barrier.
    wait_file(&f.path("signal-ready"));
    fs::write(f.path("submit.clipboard.release"), "release").unwrap();
    let out = child.finish(Duration::from_secs(5));
    assert_eq!(out.status.signal(), Some(libc::SIGINT), "{out:?}");
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(doc["submission"]["clipboard"]["reason"], "cancelled");
    assert!(f.version(id(&doc)).exists());
    assert!(!f.path("called").exists());
    assert_eq!(fs::read_to_string(f.path("spawn-count")).unwrap(), "0");
    assert!(
        !fs::read_to_string(f.path("trace"))
            .unwrap()
            .contains("helper.created")
    );
}

#[cfg(windows)]
#[path = "clipboard_windows.rs"]
mod windows;

#[cfg(unix)]
fn stage(f: &Fixture, clipboard: bool, tested: bool) {
    f.write(
        ".cpforge/job-seq",
        "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
    );
    f.write("cpforge.toml", format!(
        "schema=1\ndefault_language='cpp'\n[submit]\nclipboard={clipboard}\n[languages.cpp]\nbuild=false\n[languages.cpp.run]\nargv=['/bin/sh','-c','printf wrong']\n[languages.cpp.submit]\nargv=['/bin/sh','-c','/bin/cp \"$1\" \"$2\"','sh','{{solution_sources}}','{{submit_file}}']\ntest={tested}\n"
    ));
}

#[cfg(unix)]
#[test]
fn stage_clipboard_uses_published_bytes_and_is_persisted() {
    for configured in [false, true] {
        let f = Fixture::new("sources=['main.cpp']\n");
        let bytes = b"stage bytes, \xce\xb1\n\xff\0";
        f.write("problems/p/main.cpp", bytes);
        stage(&f, configured, false);
        let mut cmd = helper(&f, "/bin/cat > received");
        if configured {
            // Request through configuration alone.
            cmd = f.command();
            cmd.args(["submit-prep", "--json"])
                .env("PATH", f.path("bin"))
                .env("WAYLAND_DISPLAY", "test");
        }
        let out = Running::start(&mut cmd).finish(Duration::from_secs(10));
        let doc = document(&out, 0);
        assert_eq!(doc["submission"]["clipboard"]["kind"], "copied");
        assert!(doc["result"]["internal"].is_null());
        let published = f.version(id(&doc)).join("files/main.cpp");
        assert_eq!(fs::read(&published).unwrap(), bytes);
        assert_eq!(
            fs::read(f.path("received")).unwrap(),
            fs::read(published).unwrap()
        );
        let report = f
            .path(".cpforge/runs")
            .join(doc["job"]["id"].as_str().unwrap())
            .join("report.json");
        let persisted: Value = serde_json::from_slice(&fs::read(report).unwrap()).unwrap();
        assert_eq!(
            persisted["submission"]["clipboard"],
            doc["submission"]["clipboard"]
        );
        assert_eq!(
            doc["submission"]["publication"],
            serde_json::json!({"kind":"published","current":true})
        );
    }
}

#[cfg(unix)]
#[test]
fn stage_no_copy_and_helper_failure_leave_successful_publication() {
    let f = Fixture::new("sources=['main.cpp']\n");
    stage(&f, true, false);
    let _ = helper(&f, "printf called > called; exit 1");
    let mut cmd = f.command();
    cmd.args(["submit-prep", "--no-copy", "--json"])
        .env("PATH", f.path("bin"))
        .env("WAYLAND_DISPLAY", "test")
        .env_remove("DISPLAY");
    let out = Running::start(&mut cmd).finish(Duration::from_secs(10));
    assert_eq!(
        document(&out, 0)["submission"]["clipboard"]["kind"],
        "not_requested"
    );
    assert!(!f.path("called").exists());
    let mut cmd = helper(&f, "printf called > called; exit 1");
    let out = Running::start(&mut cmd).finish(Duration::from_secs(10));
    let doc = document(&out, 0);
    assert_eq!(doc["submission"]["clipboard"]["reason"], "exit");
    assert_eq!(doc["submission"]["clipboard"]["kind"], "failed");
    assert!(f.version(id(&doc)).exists());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not copied to the clipboard:"));
}

#[cfg(unix)]
#[test]
fn stage_failed_artifact_test_warns_that_nothing_was_copied() {
    let f = Fixture::new("sources=['main.cpp']\n");
    stage(&f, false, true);
    f.write("problems/p/tests/a.in", "");
    f.write("problems/p/tests/a.ans", "correct\n");
    f.write("problems/p/tests.toml", "schema=1\n[[test]]\nid='a'\ninput='tests/a.in'\nanswer='tests/a.ans'\norigin='custom'\nenabled=true\n");
    let mut cmd = helper(&f, "printf called > called");
    let out = Running::start(&mut cmd).finish(Duration::from_secs(10));
    let doc = document(&out, 1);
    assert_eq!(
        doc["submission"]["clipboard"],
        serde_json::json!({"kind":"skipped","reason":"not_published"})
    );
    assert!(!f.path("called").exists());
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("clipboard: nothing copied (no version was published)")
    );
}

#[cfg(all(unix, feature = "storage-test-hooks"))]
#[test]
fn stage_clipboard_verifies_the_published_primary_after_unlock() {
    let f = Fixture::new("sources=['main.cpp']\n");
    stage(&f, false, false);
    let mut cmd = helper(&f, "printf called > called");
    cmd.env("CPF_STORAGE_PAUSE_AT", "submit.clipboard")
        .env("CPF_STORAGE_BARRIER_DIR", &f.0.0)
        .env("CPF_STORAGE_CLIPBOARD_TRACE", f.path("trace"));
    let child = Running::start(&mut cmd);
    wait_file(&f.path("trace"));
    let lock = f.0.lock();
    let guard = lock.acquire("stage clipboard test").unwrap();
    let current = f.current();
    fs::write(f.version(&current).join("files/main.cpp"), "changed").unwrap();
    drop(guard);
    fs::write(f.path("submit.clipboard.release"), "release").unwrap();
    let doc = document(&child.finish(Duration::from_secs(10)), 0);
    assert_eq!(doc["submission"]["clipboard"]["reason"], "io");
    assert!(!f.path("called").exists());
}
