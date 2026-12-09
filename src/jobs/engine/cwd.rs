//! Bounded, diagnostic-only post-run working-directory retention.

use crate::report::RunNote;
use crate::storage::job::JobOwner;
use crate::supervisor::CancelToken;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// Policy deadline for the whole step, from its start (never scaled).
#[cfg(any(target_os = "linux", target_os = "macos"))]
const DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Marks the job's single outstanding walker; cleared when the walker's work
/// (or the refused attempt) is dropped, on whichever thread that happens.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) struct Walking(pub(super) Arc<AtomicBool>);

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for Walking {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn absent(error: &crate::storage::StorageError) -> bool {
    use crate::storage::ErrorKind;
    matches!(&error.kind, ErrorKind::Io { source, .. } if source.kind() == std::io::ErrorKind::NotFound)
}

// The two test-hook arguments exist only with the storage-test-hooks feature.
// The release callback tracks physical worker completion for stress retirement.
#[allow(clippy::too_many_arguments)]
pub(super) async fn finish(
    owner: JobOwner,
    path: PathBuf,
    limit: u64,
    excluded: u64,
    cancel: CancelToken,
    walking: &Arc<AtomicBool>,
    release: Option<super::stress::RunRelease>,
    #[cfg(any(target_os = "linux", target_os = "macos"))] io: Option<
        crate::supervisor::file_io::FileIoState,
    >,
    #[cfg(feature = "storage-test-hooks")] observation: Option<super::Observation>,
    #[cfg(feature = "storage-test-hooks")] execution: u32,
) -> Result<Option<u64>, RunNote> {
    let release = release.map(super::executor::PreparationRelease);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::sync::atomic::Ordering;

        // One policy deadline includes worker admission, measurement and clear.
        let deadline = tokio::time::Instant::now() + DEADLINE;
        // An earlier walker of this job is still blocked past its own deadline:
        // do not stack another credited thread on the same stalled filesystem.
        if walking
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(RunNote::CwdUnmeasuredTimeout);
        }
        let walking = Walking(walking.clone());
        let worker_cancel = cancel.clone();
        let worker_deadline = deadline.into_std();
        let work = move || {
            let _walking = walking;
            // Keep the lease (and its retained-byte accounting) with the actual
            // walker, including after timeout, cancellation or future drop.
            let guard = crate::storage::WorkspaceGuard::leased(&owner);
            // Checked only at walk boundaries; a started walk runs to its end
            // and a completed result is reported if anyone still waits.
            let check = || {
                if worker_cancel.is_cancelled() {
                    Err(RunNote::CwdUnmeasuredCancelled)
                } else if std::time::Instant::now() >= worker_deadline {
                    Err(RunNote::CwdUnmeasuredTimeout)
                } else {
                    Ok(())
                }
            };
            // File-based I/O (E §5.6): remove the I/O scratch through H first, and
            // measure only while cwd/ is still the directory H names. Without a
            // scratch (the run never started, or its output-file worker was
            // transferred and already warned) the step is skipped.
            let mut scratch = io.as_ref().and_then(|io| io.take());
            let excluded = if let Some(io) = &io {
                let Some(scratch) = &mut scratch else {
                    return Ok(None);
                };
                let (same, kept_input) = scratch.clear(&path, io);
                if !same {
                    return Ok(None);
                }
                excluded.saturating_add(kept_input)
            } else {
                excluded
            };
            check()?;
            #[cfg(not(feature = "storage-test-hooks"))]
            let measured = crate::storage::measure_tree(&guard, &path);
            #[cfg(feature = "storage-test-hooks")]
            let measured = crate::storage::measure_tree_observed(&guard, &path, &mut |entry| {
                if entry == path.as_path() {
                    if let Some(observer) = &observation {
                        (observer.0)(super::Point::BeforeCwdMeasure(execution));
                    }
                }
            });
            let measured = match measured {
                Ok(measured) => measured,
                // An absent cwd/ holds nothing to measure or clear.
                Err(error) if absent(&error) => return Ok(None),
                Err(_) => return Err(RunNote::CwdUnmeasuredIo),
            };
            if !measured.errors.is_empty() || !measured.skipped.is_empty() {
                return Err(RunNote::CwdUnmeasuredIo);
            }
            let bytes = measured.bytes.saturating_sub(excluded);
            if bytes <= limit {
                return Ok(None);
            }
            // Do not start a clear after the deadline or cancellation. A clear
            // that has started, or work whose waiter was dropped, completes.
            check()?;
            #[cfg(not(feature = "storage-test-hooks"))]
            let cleared =
                crate::storage::remove_tree(&guard, &path).map_err(|_| RunNote::CwdUnmeasuredIo)?;
            #[cfg(feature = "storage-test-hooks")]
            let cleared = crate::storage::remove_tree_observed(&guard, &path, &mut |entry| {
                if entry == path.as_path() {
                    if let Some(observer) = &observation {
                        (observer.0)(super::Point::BeforeCwdClear(execution));
                    }
                }
            })
            .map_err(|_| RunNote::CwdUnmeasuredIo)?;
            if !cleared.errors.is_empty() || !cleared.skipped.is_empty() {
                return Err(RunNote::CwdUnmeasuredIo);
            }
            Ok(Some(bytes))
        };
        match release {
            Some(release) => {
                crate::supervisor::post_run_observed(&cancel, deadline, work, move || drop(release))
                    .await?
            }
            None => crate::supervisor::post_run(&cancel, deadline, work).await?,
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        // Production refuses execution on these platforms before admission.
        let _ = (owner, path, limit, excluded, cancel, walking, release);
        #[cfg(feature = "storage-test-hooks")]
        let _ = (observation, execution);
        Err(RunNote::CwdUnmeasuredIo)
    }
}
