//! Bounded, diagnostic-only post-run working-directory retention.

use crate::report::RunNote;
use crate::storage::job::JobOwner;
use crate::supervisor::CancelToken;
use std::path::PathBuf;
use std::sync::Arc;

/// Sequential jobs preserve the existing stalled-walker refusal. Throughput
/// jobs queue behind the physical worker, even when its waiter timed out.
#[derive(Debug, Default)]
pub(super) struct Walker {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    busy: std::sync::atomic::AtomicBool,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    queue: Option<Arc<tokio::sync::Mutex<()>>>,
}
impl Walker {
    pub(super) fn parallel() -> Self {
        Self {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            queue: Some(Arc::default()),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            busy: std::sync::atomic::AtomicBool::new(false),
        }
    }
    #[cfg(all(
        test,
        feature = "storage-test-hooks",
        any(target_os = "linux", target_os = "macos")
    ))]
    pub(super) fn load(&self, ordering: std::sync::atomic::Ordering) -> bool {
        self.busy.load(ordering)
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) async fn extraction(self: &Arc<Self>) -> Option<Walking> {
        self.queue.as_ref()?;
        Some(self.enter().await.expect("queued walker is exclusive"))
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) async fn enter(self: &Arc<Self>) -> Result<Walking, RunNote> {
        use std::sync::atomic::Ordering;
        let guard = match &self.queue {
            Some(queue) => Some(queue.clone().lock_owned().await),
            None => None,
        };
        self.busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| RunNote::CwdUnmeasuredTimeout)?;
        Ok(Walking {
            walker: self.clone(),
            _guard: guard,
        })
    }
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) struct Walking {
    walker: Arc<Walker>,
    _guard: Option<tokio::sync::OwnedMutexGuard<()>>,
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for Walking {
    fn drop(&mut self) {
        self.walker
            .busy
            .store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Policy deadline for the whole step, from its start (never scaled).
#[cfg(any(target_os = "linux", target_os = "macos"))]
const DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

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
    walking: &Arc<Walker>,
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
        let walking = walking.enter().await?;
        // Queueing behind another walk does not consume this step's deadline.
        let deadline = tokio::time::Instant::now() + DEADLINE;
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
