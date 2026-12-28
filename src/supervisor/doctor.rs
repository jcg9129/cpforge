//! Disposable helper host and normal containment for a doctor probe stage.
use super::{CancelToken, CreationError, NotStarted, ProgramSpec, RootOutcome};
use std::time::Duration;

pub(crate) const OUTPUT_BUDGET: u64 = 64 * 1024;

pub(crate) async fn doctor_probe(
    spec: ProgramSpec,
    wall_deadline: Duration,
    cancel: &CancelToken,
) -> Result<Box<RootOutcome>, CreationError> {
    if cancel.is_cancelled() {
        return Err(NotStarted::CancelledBeforeStart.into());
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use super::{
            Creator, Exceed, OutputSpec, RunControls, Sink, SpawnOptions, StdinSpec, StreamPolicy,
            admit, create_root, wait_root,
        };
        // One merged, bounded memory capture; its async reader needs no worker.
        if !matches!(spec.stdin, StdinSpec::Null)
            || !matches!(
                spec.stdout,
                OutputSpec::Capture(StreamPolicy {
                    sink: Sink::Memory,
                    budget: OUTPUT_BUDGET,
                    on_exceed: Exceed::Kill,
                    events: false,
                })
            )
            || !matches!(spec.stderr, OutputSpec::Null)
            || !spec.limits.is_empty()
            || !spec.measure.is_empty()
            || wall_deadline.is_zero()
        {
            return Err(NotStarted::Unsupported.into());
        }
        let creator = Creator::start()?;
        let admission = admit()?;
        let options = SpawnOptions {
            merge_output: true,
            // No persisted job or leased ownership marker exists for helpers.
            #[cfg(target_os = "linux")]
            cgroup_exempt: true,
            ..SpawnOptions::default()
        };
        let root = create_root(&creator, spec, admission, &options, cancel).await?;
        let outcome = Box::new(
            wait_root(
                root,
                RunControls {
                    wall_deadline,
                    cancel: cancel.clone(),
                    events: None,
                },
            )
            .await,
        );
        drop(creator);
        Ok(outcome)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        // Match the supervisor's current platform support; never bypass it.
        let _ = (spec, wall_deadline);
        Err(NotStarted::Unsupported.into())
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use crate::supervisor::{
        Cleanup, Exceed, OutputSpec, Sink, StdinSpec, StopTrigger, StreamPolicy, Termination,
    };
    use cpf_fixture::harness::{Identity, assert_all_gone, fixture_path};
    use std::{fs, path::PathBuf};

    struct Directory(PathBuf);
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn spec(args: &[String], cwd: &std::path::Path) -> ProgramSpec {
        ProgramSpec {
            program: fixture_path(),
            args: args.iter().map(Into::into).collect(),
            cwd: cwd.to_owned(),
            env: Vec::new(),
            stdin: StdinSpec::Null,
            stdout: OutputSpec::Capture(StreamPolicy {
                sink: Sink::Memory,
                budget: OUTPUT_BUDGET,
                on_exceed: Exceed::Kill,
                events: false,
            }),
            stderr: OutputSpec::Null,
            limits: Vec::new(),
            measure: Vec::new(),
        }
    }

    #[test]
    fn doctor_probe_contains_descendants_on_exit_and_deadline_and_bounds_output() {
        let _lock = crate::supervisor::root::unix::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::supervisor::init_process().unwrap();
        let directory = Directory(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!(
                    "doctor-helper-{}",
                    crate::build::BuildId::generate().unwrap()
                )),
        );
        fs::create_dir_all(&directory.0).unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                for deadline in [false, true] {
                    let identity_file =
                        directory
                            .0
                            .join(if deadline { "deadline.pid" } else { "exit.pid" });
                    let release_file = directory.0.join("release");
                    let args = vec![
                        format!(
                            "spawn:1:identity-file:{},sleep:10000",
                            identity_file.display()
                        ),
                        format!("wait-file:{}", release_file.display()),
                        if deadline { "sleep:10000" } else { "exit:0" }.into(),
                    ];
                    let cancel = CancelToken::new();
                    let run = doctor_probe(
                        spec(&args, &directory.0),
                        if deadline {
                            Duration::from_millis(200)
                        } else {
                            Duration::from_secs(2)
                        },
                        &cancel,
                    );
                    let observe = async {
                        let identity = tokio::time::timeout(Duration::from_secs(2), async {
                            loop {
                                if let Ok(identity) = Identity::from_file(&identity_file) {
                                    break identity;
                                }
                                tokio::time::sleep(Duration::from_millis(1)).await;
                            }
                        })
                        .await
                        .unwrap();
                        fs::write(&release_file, "").unwrap();
                        identity
                    };
                    let (outcome, identity) = tokio::join!(run, observe);
                    let outcome = outcome.unwrap();
                    assert_eq!(
                        outcome.stop_trigger,
                        deadline.then_some(StopTrigger::WallDeadline),
                        "{outcome:?}"
                    );
                    if !deadline {
                        assert_eq!(outcome.status, Termination::Exited { code: 0 });
                    } else {
                        assert!(
                            matches!(
                                outcome.status,
                                Termination::Signalled {
                                    signal: libc::SIGKILL,
                                    ..
                                }
                            ),
                            "{outcome:?}"
                        );
                    }
                    assert_eq!(
                        outcome.termination.cleanup,
                        Cleanup::Confirmed,
                        "{outcome:?}"
                    );
                    assert!(outcome.kill_attempts > 0);
                    assert_all_gone(&[identity], Duration::from_secs(1));
                    fs::remove_file(release_file).unwrap();
                }
                let cancel = CancelToken::new();
                let outcome = doctor_probe(
                    spec(
                        &["write:stdout:70000:A".into(), "sleep:10000".into()],
                        &directory.0,
                    ),
                    Duration::from_secs(2),
                    &cancel,
                )
                .await
                .unwrap();
                assert!(matches!(
                    outcome.stop_trigger,
                    Some(StopTrigger::OutputBudget(_))
                ));
                let capture = outcome.stdout.unwrap();
                assert_eq!(capture.retained.len(), OUTPUT_BUDGET as usize);
                assert_eq!(capture.stored, OUTPUT_BUDGET);
                assert!(outcome.stderr.is_none());
                assert_eq!(outcome.termination.cleanup, Cleanup::Confirmed);

                let mut missing = spec(&["exit:0".into()], &directory.0);
                missing.program = directory.0.join("no-such-compiler");
                assert!(matches!(
                    doctor_probe(missing, Duration::from_secs(1), &cancel).await,
                    Err(CreationError::NotStarted(NotStarted::CreateFailed { .. }))
                ));
            });
    }
}
