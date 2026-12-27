//! Terminal admission stays ahead of the process supervisor and workspace I/O.
use std::process::{Command, Stdio};

#[test]
fn ui_without_terminal_is_a_usage_error_and_keeps_stdout_empty() {
    let output = Command::new(env!("CARGO_BIN_EXE_cpf"))
        .arg("ui")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    #[cfg(feature = "ui")]
    assert!(String::from_utf8_lossy(&output.stderr).contains("stdin and stderr"));
    #[cfg(not(feature = "ui"))]
    assert!(String::from_utf8_lossy(&output.stderr).contains("unrecognized subcommand"));
}

#[test]
fn ui_command_availability_follows_the_feature() {
    let output = Command::new(env!("CARGO_BIN_EXE_cpf"))
        .args(["ui", "--help"])
        .output()
        .unwrap();
    #[cfg(feature = "ui")]
    {
        assert!(output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stdout)
                .contains("Open the full-screen terminal interface")
        );
    }
    #[cfg(not(feature = "ui"))]
    assert_eq!(output.status.code(), Some(2));
}

#[test]
fn switch_without_terminal_lists_reference_forms_before_workspace_io() {
    let output = Command::new(env!("CARGO_BIN_EXE_cpf"))
        .arg("switch")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    for text in [
        "cpf switch needs a problem reference",
        "identity",
        "URL",
        "short name",
        "<contest>/<label>",
    ] {
        assert!(stderr.contains(text), "{stderr}");
    }
}

#[cfg(all(feature = "ui", any(target_os = "linux", target_os = "macos")))]
#[test]
fn configured_command_key_executes_for_the_selected_problem_in_a_terminal() {
    use std::{
        fs,
        io::{Read, Write},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::process::CommandExt,
        },
        path::PathBuf,
        process::Child,
        time::{Duration, Instant},
    };
    struct Fixture {
        root: PathBuf,
        child: Option<Child>,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Some(child) = &mut self.child {
                let _ = child.kill();
                let _ = child.wait();
            }
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    let mut random = [0; 16];
    getrandom::fill(&mut random).unwrap();
    let mut fixture = Fixture {
        root: std::env::temp_dir()
            .join(format!("cpf-ui-keys-{:032x}", u128::from_le_bytes(random))),
        child: None,
    };
    fs::create_dir_all(fixture.root.join("problems/A")).unwrap();
    // Configured commands use normal job admission, which requires an
    // initialized workspace sequence even when the UI itself is read-only.
    fs::create_dir_all(fixture.root.join(".cpforge")).unwrap();
    fs::write(
        fixture.root.join(".cpforge/job-seq"),
        "schema=1\nepoch='0123456789abcdef0123456789abcdef'\nnext='0'\n",
    )
    .unwrap();
    fs::write(
        fixture.root.join("cpforge.toml"),
        r#"
schema = 1
[languages.fixture]
extensions = ["sh"]
sources = ["main.sh"]
build = false
[languages.fixture.run]
argv = ["/bin/sh", "{source}"]
[commands.my-check]
argv = ["/bin/sh", "{workspace}/bound.sh", "{problem_dir}/bound-marker"]
"#,
    )
    .unwrap();
    fs::write(
        fixture.root.join("keys.toml"),
        "[ui.keys.problem]\n'ctrl-x'={command='my-check'}\n",
    )
    .unwrap();
    fs::write(fixture.root.join("bound.sh"), "printf ran > \"$1\"\n").unwrap();
    fs::write(fixture.root.join("problems/A/main.sh"), "exit 0\n").unwrap();
    fs::write(
        fixture.root.join("problems/A/problem.toml"),
        "schema=1\n[problem]\nid='local:A'\n[config]\nlanguage='fixture'\n",
    )
    .unwrap();
    let mut master = -1;
    let mut slave = -1;
    let mut size = libc::winsize {
        ws_row: 30,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // Own both PTY descriptors after openpty succeeds; the child gets its own
    // session and controlling terminal, just as an interactive invocation does.
    assert_eq!(
        unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::addr_of_mut!(size),
            )
        },
        0
    );
    let mut master = unsafe { fs::File::from_raw_fd(master) };
    let slave = unsafe { fs::File::from_raw_fd(slave) };
    let flags = unsafe { libc::fcntl(master.as_raw_fd(), libc::F_GETFL) };
    assert!(flags >= 0);
    assert_eq!(
        unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) },
        0
    );
    let mut command = Command::new(env!("CARGO_BIN_EXE_cpf"));
    command
        .current_dir(&fixture.root)
        .args(["--config", "keys.toml", "--problem", "local:A", "ui"])
        .env("TERM", "xterm-256color")
        .env("HOME", &fixture.root)
        .env("XDG_CONFIG_HOME", &fixture.root)
        .env_remove("CPF_STORAGE_CRASH_AT")
        .env_remove("CPF_STORAGE_PANIC_AT")
        .env_remove("CPF_STORAGE_PAUSE_AT")
        .env_remove("CPF_HOOK_DEPTH")
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave))
        .stdout(Stdio::piped());
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 || libc::ioctl(libc::STDIN_FILENO, TIOCSCTTY, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    fixture.child = Some(command.spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut screen = Vec::new();
    let mut sent = false;
    let marker = fixture.root.join("problems/A/bound-marker");
    while !marker.is_file() {
        let mut bytes = [0; 8192];
        loop {
            match master.read(&mut bytes) {
                Ok(0) => break,
                Ok(count) => screen.extend_from_slice(&bytes[..count]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => panic!(
                    "terminal read: {error}; {}",
                    String::from_utf8_lossy(&screen)
                ),
            }
        }
        if !sent && String::from_utf8_lossy(&screen).contains("ctrl-x") {
            master.write_all(&[0x18]).unwrap();
            sent = true;
        }
        assert!(
            fixture
                .child
                .as_mut()
                .unwrap()
                .try_wait()
                .unwrap()
                .is_none(),
            "UI exited: {}",
            String::from_utf8_lossy(&screen)
        );
        assert!(
            Instant::now() < deadline,
            "command key timed out: {}",
            String::from_utf8_lossy(&screen)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(sent);
    assert_eq!(fs::read_to_string(marker).unwrap(), "ran");
    master.write_all(b"q").unwrap();
    while fixture
        .child
        .as_mut()
        .unwrap()
        .try_wait()
        .unwrap()
        .is_none()
    {
        // Keep the terminal writable while the UI restores and joins workers.
        let mut bytes = [0; 8192];
        let _ = master.read(&mut bytes);
        assert!(Instant::now() < deadline, "UI did not exit after q");
        std::thread::sleep(Duration::from_millis(10));
    }
}

// macOS declares TIOCSCTTY as u32 while ioctl takes an unsigned long request;
// Linux already uses the request type.
#[cfg(target_os = "macos")]
const TIOCSCTTY: libc::c_ulong = libc::TIOCSCTTY as libc::c_ulong;
#[cfg(all(unix, not(target_os = "macos")))]
const TIOCSCTTY: libc::c_ulong = libc::TIOCSCTTY;
