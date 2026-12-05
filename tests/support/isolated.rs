//! Re-run pipe-closure scenarios without sibling test threads spawning children.
use std::process::{Command, Stdio};

pub fn run(name: &str) {
    // On macOS, std creates pipes and sets close-on-exec in separate calls.
    // A sibling spawn can inherit an end and postpone EOF or EPIPE after a drop.
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            name,
            "--test-threads=1",
            "--nocapture",
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    // An exact filter matching no tests also succeeds.
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}
