//! Process-crash points, enabled only by `storage-test-hooks`.
//!
//! Set `CPF_STORAGE_CRASH_AT=<operation>.<phase>[#<n>]` to abort at the
//! one-based occurrence (default 1), counted independently for each point in
//! this process. The marker is flushed to stderr before aborting.
//! Alternatively, `CPF_STORAGE_CRASH_FILE=<path>` reads the selector from a
//! file at each point (taking precedence over `CPF_STORAGE_CRASH_AT`). An
//! empty file disables crashes. This lets reference and interrupted jobs use
//! identical environments and execution-spec digests.
//!
//! Points: `atomic_replace.temp_synced`, `atomic_replace.renamed`,
//! `atomic_replace.directory_synced`; `file_noclobber.before_publish`,
//! `file_noclobber.after_publish`, `file_noclobber.directory_synced`,
//! `file_noclobber.linked` (Linux fallback,
//! before unlink); `dir_noclobber.staging_synced`, `dir_noclobber.renamed`,
//! `dir_noclobber.directories_synced`; `edit_toml.validated` (immediately
//! before each replacement attempt), `edit_toml.published`;
//! `lock.acquired` (before recovery), `lock.recovered`;
//! `init.locked` (after lock acquisition and recovery),
//! `init.job_seq_published` (after publishing a new initial job-seq),
//! `init.layout_published` (after publishing the initial site layout),
//! `layout.plan`, `layout.renamed` (first rename, before its directory
//! syncs), `layout.first_move` (before its progress record),
//! `layout.record`, `layout.before_remove` (roll-forward migration);
//! `init.config_published` (after publishing cpforge.toml);
//! `fact.before_replace`, `fact.after_replace` (fact commit boundaries);
//! `fsck.fact_removed`, `fsck.sequence_replaced` (record repair commits);
//! `gitignore.locked` (after recovery), `gitignore.published` (complete text
//! replacement or no-clobber creation);
//! `job.record_published` (after no-clobber publication of job.toml);
//! `admission.job_seq_replaced` (job-seq advanced, no job directory yet),
//! `admission.directory_created`, `admission.job_record_published`,
//! `admission.lease_created` (lease exists but has no lock),
//! `admission.lease_locked`, `admission.lock_released` (before reclaim);
//! `prune.before_rename`, `prune.after_rename` (each candidate's commit),
//! `prune.before_reclaim` (step 3 entry, after releasing the workspace guard);
//! `add.locked` (after recovery), `add.staged` (complete unpublished tree),
//! `add.published` (complete problem directory), `add.contest_created`
//! (schema-only contest file published), `add.member_added` (membership edit
//! completed, including an unchanged existing membership).
//! `test_add.locked` (after recovery), `test_add.input_published`,
//! `test_add.answer_published`, `test_add.registered` (catalog insertion).
//! Placeholder publication: `fetch.placeholder_staged`, `fetch.placeholder_published`.
//! Selection fetch: `fetch.member_finished#i` follows member i's completed
//! attempt; `fetch.contest_created` follows the bound contest's no-clobber
//! creation; `fetch.membership_edited` follows the replayable membership edit.
//! Organisation clock: `CPF_STORAGE_ORG_NOW=YYYY-MM-DDTHH:MM:SS.mmmZ`
//! overrides the single invocation clock sample for tag/untag/mark/add and
//! quarantine listing and purge selection. Quarantine purge crash points:
//! `purge.renamed` (entry renamed under the lock), `purge.deleting#i`
//! (after each non-directory removal by the no-follow walker, outside the lock).
//! Search bounds: `CPF_STORAGE_SEARCH_ENTRIES` and `CPF_STORAGE_SEARCH_BYTES`
//! lower E and B. `CPF_STORAGE_SEARCH_IO=<path>` records action number, call,
//! source path and bytes read as tab-separated rows. Only test builds inspect
//! these variables or open the recorder. Barriers can leave the read worker
//! stalled until process exit to exercise cancellation independently of I/O.
//! Organisation barriers: `org.after_resolve`, `org.before_validation`,
//! `notes.before_publish`, `org.read_partial` (after the first half of a
//! organisation metadata/notes read), `search.before_action#k` (before counted action k),
//! `search.read#k` (stall read k), `search.stdout` (stall delivery); crash points:
//! `org.edit_validated`,
//! `org.edit_committed` (rename complete, directory not yet synced),
//! `notes.before_publish`, `notes.published`.
//! Selecting `file_noclobber.linked` also forces the Linux link fallback in
//! test builds, so real command subprocesses can exercise that boundary.
//!
//! Pause barriers: set `CPF_STORAGE_PAUSE_AT=<name>` to print
//! `CPF-PAUSED <name>` to stdout and block until one byte arrives on stdin.
//! Snapshot crash points: `archive.root_staged`, `archive.copied#i` (files,
//! one-based), `archive.manifest_written` (staged tree synced), `archive.published`
//! (directory rename committed). `archive.copied#i` and `archive.published` are
//! also pause barriers. `CPF_STORAGE_ARCHIVE_FAULT=write|publish|uncertain`
//! injects disk full during staging or directory publication, or the existing
//! post-commit sync failure hook. Windows uses native ERROR_DISK_FULL.
//! `CPF_STORAGE_ARCHIVE_ENTRIES`, `CPF_STORAGE_ARCHIVE_FILE_BYTES` and
//! `CPF_STORAGE_ARCHIVE_TOTAL_BYTES` lower the shared payload bounds.
//! `CPF_STORAGE_FSYNC_TRACE` includes archive file_sync, manifest_write, rename
//! and (Unix only) dir_sync rows, recorded only after successful flushes/renames.
//! It also records job_lease_acquired after a budgeted job lease is locked;
//! transaction and download leases do not produce that row.
//! Root setup: `archive.root_locked` crashes after marker/lock creation, before
//! root.toml publication. `archive.before_stage_create` and
//! `archive.before_layout_create` pause after opening the creation parent.
//! Archive reader barrier: `archive.reader_readdir` stalls the lock-free
//! discovery worker before an enumeration; cancellation abandons that worker.
//! Restore crash points: `restore.journal`, `restore.staged`, `restore.published`,
//! `restore.fetch_published`, `restore.finished`. The next workspace lock rolls
//! unpublished restores back or publishes the verified history copy by object
//! identity. `restore.before_publish` and `restore.before_fetch_publish` pause
//! immediately before the final containment checks. `CPF_STORAGE_RESTORE_FAULT=history`
//! fails history publication after problem publication, leaving recovery work.
//! Contest retirement uses the same transaction and cleanup points for each
//! member and then the contest tree. `archive.contest_run` follows publication
//! of the run journal; `archive.member_retired#m` and `archive.contest_retired`
//! follow the respective commit B. `archive.before_member_retire#m` and
//! `archive.before_contest_retire` pause before the retirement binding checks.
//! Retirement crash points: `archive.txn_created`, `archive.plan_published`,
//! `archive.journal_published`, `archive.retired`, `archive.side_retired#k`,
//! `archive.selection_cleared`, `archive.facts_removed`, `archive.phase_retired`.
//! `archive.phase_retired` is also a pause barrier. Retirement fault injection:
//! `CPF_STORAGE_RETIRE_FAULT=rename|side|selection|journal` fails before the
//! selected mutation, leaving the same recovery state as a native I/O failure.
//! Cleanup points: `archive.cleanup_planned`, `archive.item_moved#i`,
//! `archive.delete_moved#i`, `archive.before_unlink#i`,
//! `archive.redirect_recorded#i`, `archive.redirected#i`,
//! `archive.delete_pruned#i`, `archive.sweep_planned#n`, `archive.swept`,
//! `archive.record_published`, `archive.finishing`, `archive.teardown#k`,
//! `archive.closing`, `archive.close_moved#k`. Item selectors use the item's
//! logical journal index, even when earlier items were skipped during replay.
//! Cleanup barriers include `archive.cleanup_record_temp_synced` (under the
//! record's workspace lock), `archive.cleanup_planned`,
//! `archive.before_item_move#i`, `archive.item_moved#i`,
//! `archive.before_delete_move#i` (identity checked, before delete or trash capture),
//! `archive.delete_moved#i`, `archive.before_unlink#i`, `archive.sweep_planned#n`.
//! Archive plan barriers: `archive.plan_unlocked` (locked records and source
//! identities captured, before inventory), `archive.plan_before_payload`
//! (inventory and classification complete, before reopening problem.toml).
//! Barriers: `inputs.source_copied` (after the first captured source copy),
//! `inputs.test_copied#i` (after both sides of the selected test are frozen),
//! `fact.cutoff`, `fact.after_cutoff`, `fact.after_replace`;
//! `atomic_replace.failed` (after a native failed replace, before retry);
//! Fetch observations: `fetch.network` (before revalidation),
//! `fetch.before_catalog_read` (before the expected-baseline read or creation),
//! `fetch.before_validation` (before each sample rehash), `fetch.after_rehash`
//! (the remaining editor race), `fetch.before_metadata` (before per-field edits),
//! `fetch.before_history` and `fetch.before_unlink` (while the commit lock is held).
//! Fetch primitive faults: `CPF_STORAGE_FETCH_FAULTS=step=fault+fault,...`
//! selects existing TestHooks for `journal`, `publish#i`, `catalog`, `metadata`,
//! `journal_metadata`, `history`, `status` or `unlink`. Faults are `write`
//! (disk full), `io` (permission denied), `sync` (pre-commit), `uncertain`
//! (post-commit), `cleanup`, `link` (Linux fallback), and `conflict` (editor save).
//! Unselected steps run without fault hooks; the real workspace guard retains
//! its lock throughout the attempt.
//! `command.between_iterations` (after the first command job execution);
//! `config.load`, `selection.resolve` (planning, before admission);
//! `supervisor.before_cancel_kill` (live root before orderly cancellation kill);
//! `supervisor.after_registration` (registered root before creation replies);
//! `helper.before_handoff` and `helper.handoff` (clipboard containment decision,
//! before commitment and after signalling authority is revoked, on stderr);
//! `job.after_delivery` (after the final summary, while signals remain installed),
//! `stderr.write` (before the first progress-writer write), `stderr.lock`
//! (inside the stderr queue lock, at every offer while selected),
//! `manifest.publish` (before publishing inputs/capture.json).
//! External scratch barriers: `submit.external_recorded` (before opening B),
//! `submit.external_base_opened` (before mkdirat), `submit.external_created`
//! (D opened, before its marker), `submit.external_marked` (before copying),
//! `submit.external_proven` (marker checked through D), and
//! `submit.external_walk_opened` (walker bound to that same D).
//! Multiple names may be selected with commas. With `CPF_STORAGE_BARRIER_DIR`,
//! each selected barrier awaits a file named `<name>.release` in that directory
//! instead of stdin (hard deadline: 20 s). This keeps independent threads and
//! raw console stdin from consuming one another's release bytes.
//! Set `CPF_STORAGE_PANIC_AT=hook.execute` to panic in the executor of an
//! admitted hook, before launching its child. Only test builds inspect it.
//! Fact warning injection: `CPF_STORAGE_FACT_TEST_HOOK=post_commit_sync_failure`
//! uses the guard's sync failure hook only during fact publication;
//! `cleanup_pending` injects that publication result flag for the report adapter
//! (successful atomic replacement itself leaves no temp). Set
//! `CPF_STORAGE_FACT_RECOVERY_REMOVE_FAILURE=<path>` to fail recovery of that
//! exact leftover only on the fact's lock acquisition.
//! Golden fact vectors: `CPF_STORAGE_FIXED_JOB_ID=<valid id>` overrides job-id
//! generation and `CPF_STORAGE_FIXED_FACT_TIME_MS=<Unix milliseconds>` supplies
//! the fact publication clock. Each fixed id still requires an exclusive directory.
//! `CPF_STORAGE_SIGNAL_READY=<path>` publishes a first-notification acknowledgement
//! from the control thread, for deterministic force-exit debounce tests.
//! `CPF_STORAGE_RUN_WAITING=<path>` publishes the pid when the executor starts
//! waiting for a root: fixture identity files alone do not establish this.
//! `CPF_STORAGE_STDERR_QUEUED=<path>` and `CPF_STORAGE_CONSOLE_DRAIN=<path>`
//! receive the wall-clock nanoseconds of the final stderr batch enqueue (t_q)
//! and of the raw console drain milestone, for subprocess timing fixtures.
//! `CPF_STORAGE_CONSOLE_FLUSH_CLOCK=<path>` and
//! `CPF_STORAGE_STDERR_FINAL_CLOCK=<path>` record the actual deadline budget
//! and elapsed monotonic time at console freeze and final stderr wait completion.
//! `CPF_STORAGE_PERSISTENCE_STATS=<path>` records queue credit wait, service
//! cycle samples and W-to-finished timing after the engine returns.
//! `delivery.failed` pauses after a machine-output failure is latched, before
//! the caller decides the exit status. Its pause marker goes to stderr because
//! stdout has already failed.
//! `persist.write` pauses the persistence worker before a write;
//! `persist.report` pauses report publication while its job lease is held.
//! Build-cache points: `build_cache.before_lookup` (before entry inspection),
//! `build_cache.build_finished` (stable compiler output,
//! before copying to the job), `build_cache.before_publish` (complete synced
//! staging), and `build_cache.after_publish` (no-clobber rename committed).
//! Saved-failure points: `stress.failure_staged`, `stress.failure_parents`,
//! `stress.failure_published`, and `stress.iteration_persisted`. The barrier
//! `stress.promote` pauses after staging and before lock acquisition.
//! `CPF_STORAGE_STRESS_FAULT` selects `stage` (ENOSPC on out/candidate),
//! `stage_eio`, `publish` (ENOSPC at the rename), `huge_argv`,
//! `cross_filesystem`, `unsupported`, or `uncertain` (post-commit sync).
//! `CPF_STORAGE_STRESS_TRACE=<path>` records save attempts, held queue sizes at
//! each iteration artefact enqueue, and retired job file/byte samples.
//! `judge.finish` pauses a judge run's evidence/scratch-removal work (on its
//! post-run worker, or on the creation thread when no credit was free).
//! `judge.before_test_verdict` pauses after all of a test's executions and
//! evidence extraction, before its verdict is derived. `CPF_STORAGE_JUDGE_FAULT`
//! selects `output_write` (ENOSPC after a partial checker output copy) or
//! `scratch_remove` (permission denied removing judge staging copies).
//! Submitted file captures also accept `submitted_permission`, `submitted_read`,
//! `submitted_write` and `submitted_reserve` at their corresponding boundaries.
//! File-I/O workers share this barrier protocol at `file_io.before_listing`,
//! `file_io.listing`, `file_io.listing.entry`, `file_io.type_check`,
//! `file_io.open`, `file_io.read`, `file_io.write`, `file_io.staging.write`,
//! `file_io.after_listing` and `file_io.extracted` (faults and stub controls
//! are documented in supervisor/file_io_hooks.rs). `judge.before_output_copy`
//! pauses after the solution's capture length is frozen; with
//! `CPF_FILE_IO_GROW_STDOUT=<suffix>` that source (the stdout capture or the
//! extracted `out/output`) grows before the checker copy.
//! `CPF_STORAGE_CREATION_SOCKET=<Unix socket path>` holds OS creation in
//! pre_exec: the child writes its native-endian i32 pid, then awaits one byte
//! from the harness; EOF instead fails pre_exec, so the child exits without exec.
//! The harness keeps it held across force exit, then closes its end.

#[cfg(all(feature = "storage-test-hooks", target_os = "linux"))]
pub(super) fn force_link_fallback() -> bool {
    std::env::var("CPF_STORAGE_CRASH_AT")
        .is_ok_and(|selected| selected.split('#').next() == Some("file_noclobber.linked"))
}

#[inline]
pub(crate) fn point(name: &'static str) {
    #[cfg(feature = "storage-test-hooks")]
    {
        use std::collections::HashMap;
        use std::io::Write;
        use std::sync::{Mutex, OnceLock};

        static COUNTS: OnceLock<Mutex<HashMap<&'static str, u64>>> = OnceLock::new();
        let setting = match std::env::var_os("CPF_STORAGE_CRASH_FILE") {
            Some(path) => std::fs::read_to_string(path),
            None => std::env::var("CPF_STORAGE_CRASH_AT").map_err(std::io::Error::other),
        };
        let Ok(setting) = setting else {
            return;
        };
        let setting = setting.trim();
        let (selected, occurrence) = match setting.rsplit_once('#') {
            Some((selected, count)) => match count.parse::<u64>() {
                Ok(count) if count > 0 => (selected, count),
                _ => return,
            },
            None => (setting, 1),
        };
        if selected != name {
            return;
        }
        let mut counts = COUNTS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let count = counts.entry(name).or_default();
        *count += 1;
        if *count == occurrence {
            let mut stderr = std::io::stderr().lock();
            // The bare point name stays the stable marker; a selector with an
            // occurrence suffix is printed as well for tests that match it.
            let _ = writeln!(stderr, "CPF-CRASH-AT {name}");
            if setting != name {
                let _ = writeln!(stderr, "CPF-CRASH-AT {setting}");
            }
            let _ = stderr.flush();
            std::process::abort();
        }
    }
    #[cfg(not(feature = "storage-test-hooks"))]
    let _ = name;
}

/// A named logical index (sweep passes are 2 and 3), rather than an occurrence
/// count. This keeps selectors stable when an earlier pass had no items.
#[inline]
pub(crate) fn indexed_point(name: &'static str, index: usize) {
    #[cfg(feature = "storage-test-hooks")]
    {
        use std::io::Write;
        let setting = match std::env::var_os("CPF_STORAGE_CRASH_FILE") {
            Some(path) => std::fs::read_to_string(path),
            None => std::env::var("CPF_STORAGE_CRASH_AT").map_err(std::io::Error::other),
        };
        if setting.is_ok_and(|selected| selected.trim() == format!("{name}#{index}")) {
            let mut stderr = std::io::stderr().lock();
            let _ = writeln!(stderr, "CPF-CRASH-AT {name}#{index}");
            let _ = stderr.flush();
            std::process::abort();
        }
    }
    #[cfg(not(feature = "storage-test-hooks"))]
    let _ = (name, index);
}

/// Feature-gated subprocess barrier after the first source has been copied.
/// Test drivers exchange one byte over their inherited stdin/stdout pipes;
/// production builds do not inspect this setting or perform pipe I/O.
#[inline]
pub(crate) fn barrier(name: &str) {
    pause(name, false);
}

/// A barrier usable after stdout has failed; shares the bounded release protocol.
#[inline]
pub(crate) fn stderr_barrier(name: &str) {
    pause(name, true);
}

#[inline]
fn pause(name: &str, stderr: bool) {
    #[cfg(feature = "storage-test-hooks")]
    {
        use std::io::{Read, Write};
        if std::env::var("CPF_STORAGE_PAUSE_AT")
            .is_ok_and(|value| value.split(',').any(|selected| selected == name))
        {
            if stderr {
                crate::stderrln!("CPF-PAUSED {name}");
                let _ = std::io::stderr().flush();
            } else {
                println!("CPF-PAUSED {name}");
                std::io::stdout().flush().expect("flush storage barrier");
            }
            if let Some(directory) = std::env::var_os("CPF_STORAGE_BARRIER_DIR") {
                let release = std::path::PathBuf::from(directory).join(format!("{name}.release"));
                let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
                while !release.exists() {
                    assert!(std::time::Instant::now() < until, "release barrier {name}");
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            } else {
                match std::io::stdin().read_exact(&mut [0_u8; 1]) {
                    Ok(()) => {}
                    // The driver closed its end without releasing: the paused
                    // thread stays paused, like a stalled system call, so a
                    // cancelled command abandons it instead of observing a
                    // panic. A driver that is gone ends the wait after 20 s.
                    Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                        std::thread::sleep(std::time::Duration::from_secs(20));
                        panic!("storage barrier {name} never released");
                    }
                    Err(error) => panic!("release storage barrier {name}: {error}"),
                }
            }
        }
    }
    #[cfg(not(feature = "storage-test-hooks"))]
    let _ = (name, stderr);
}

#[cfg(all(
    feature = "storage-test-hooks",
    any(target_os = "linux", target_os = "macos")
))]
pub(crate) fn run_waiting(pid: u32) {
    if let Some(path) = std::env::var_os("CPF_STORAGE_RUN_WAITING") {
        std::fs::write(path, pid.to_string()).expect("publish root wait readiness");
    }
}

/// Acknowledges a handled first signal on the control thread, never in the OS
/// handler. Tests start the debounce interval only after observing this file.
#[inline]
pub(crate) fn signal_observed() {
    #[cfg(feature = "storage-test-hooks")]
    if let Some(path) = std::env::var_os("CPF_STORAGE_SIGNAL_READY") {
        std::fs::write(path, b"signal observed\n").expect("publish signal readiness");
    }
}

/// Inject an unwind at a named job boundary, rather than aborting the process.
#[cfg(all(
    feature = "storage-test-hooks",
    any(target_os = "linux", target_os = "macos")
))]
pub(crate) fn panic_point(name: &'static str) {
    if std::env::var("CPF_STORAGE_PANIC_AT").is_ok_and(|value| value == name) {
        panic!("CPF-PANIC-AT {name}");
    }
}

/// Debug milestone recorded just after the final stderr batch enqueue (t_q).
/// It is outside the queue lock and never uses the human stderr sink.
#[cfg(feature = "storage-test-hooks")]
pub(crate) fn stderr_final_queued(queued_at: std::time::Instant) {
    timing_milestone("CPF_STORAGE_STDERR_QUEUED", queued_at);
}

/// Observe the deadline used by a clock, independently of subprocess startup,
/// report publication, and the scheduling of the test's pipe reader.
#[cfg(feature = "storage-test-hooks")]
pub(crate) fn clock_deadline(
    variable: &str,
    origin: std::time::Instant,
    deadline: std::time::Instant,
) {
    if let Some(path) = std::env::var_os(variable) {
        let budget = deadline.duration_since(origin).as_nanos();
        let elapsed = origin.elapsed().as_nanos();
        std::fs::write(
            path,
            format!("{{\"budget_ns\":\"{budget}\",\"elapsed_ns\":\"{elapsed}\"}}"),
        )
        .expect("publish clock deadline");
    }
}

/// Debug origin of the raw console's independent forwarding-flush clock.
#[cfg(all(
    feature = "storage-test-hooks",
    any(target_os = "linux", target_os = "macos")
))]
pub(crate) fn console_drain_started(at: std::time::Instant) {
    timing_milestone("CPF_STORAGE_CONSOLE_DRAIN", at);
}

#[cfg(feature = "storage-test-hooks")]
fn timing_milestone(variable: &str, at: std::time::Instant) {
    if let Some(path) = std::env::var_os(variable) {
        // Map the monotonic origin to wall time only for the subprocess
        // observer. Policy continues to use the original monotonic deadline.
        let wall = std::time::SystemTime::now() - at.elapsed();
        let nanos = wall
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::fs::write(path, nanos.to_string()).expect("publish stderr milestone");
    }
}

/// One append-only recorder for saved-failure resource assertions in real cpf.
#[cfg(feature = "storage-test-hooks")]
pub(crate) fn stress_trace(row: impl std::fmt::Display) {
    use std::io::Write;
    if let Some(path) = std::env::var_os("CPF_STORAGE_STRESS_TRACE") {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("stress trace");
        writeln!(file, "{row}").expect("stress trace row");
    }
}

#[cfg(feature = "storage-test-hooks")]
pub(crate) fn stress_retired(iteration: u64, job: &std::path::Path) {
    if std::env::var_os("CPF_STORAGE_STRESS_TRACE").is_none() {
        return;
    }
    fn measure(path: &std::path::Path) -> (u64, u64) {
        let m = std::fs::symlink_metadata(path).expect("stress sample metadata");
        if super::is_link(&m) {
            return (0, 0);
        }
        if m.is_file() {
            return (1, m.len());
        }
        if !m.is_dir() {
            return (0, 0);
        }
        std::fs::read_dir(path)
            .expect("stress sample directory")
            .map(|e| measure(&e.expect("stress sample entry").path()))
            .fold((0, 0), |(af, ab), (bf, bb)| (af + bf, ab + bb))
    }
    let (files, bytes) = measure(job);
    stress_trace(format_args!("retired {iteration} {files} {bytes}"));
}

/// Faults at judge-only I/O boundaries, including platforms without job execution.
#[cfg(feature = "storage-test-hooks")]
pub(crate) fn judge_fault(point: &str) -> std::io::Result<()> {
    if !std::env::var("CPF_STORAGE_JUDGE_FAULT").is_ok_and(|selected| selected == point) {
        return Ok(());
    }
    match point {
        "report_read" | "submitted_read" => {
            #[cfg(unix)]
            let code = libc::EIO;
            #[cfg(not(unix))]
            let code = 1117; // Windows ERROR_IO_DEVICE.
            Err(std::io::Error::from_raw_os_error(code))
        }
        "output_write"
        | "report_write"
        | "tout_write"
        | "tout_reserve"
        | "submitted_write"
        | "submitted_reserve"
        | "checker_report_write" => {
            #[cfg(unix)]
            let code = libc::ENOSPC;
            #[cfg(not(unix))]
            let code = 112; // Windows ERROR_DISK_FULL.
            Err(std::io::Error::from_raw_os_error(code))
        }
        "scratch_remove" | "submitted_permission" => Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "judge scratch removal fault",
        )),
        _ => Ok(()),
    }
}

/// Helper lifecycle recorder; never opened by normal builds.
pub(crate) fn clipboard_trace(row: impl std::fmt::Display) {
    #[cfg(feature = "storage-test-hooks")]
    {
        use std::io::Write;
        if let Some(path) = std::env::var_os("CPF_STORAGE_CLIPBOARD_TRACE") {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .expect("clipboard trace");
            writeln!(file, "{row}").expect("clipboard trace row");
        }
    }
    #[cfg(not(feature = "storage-test-hooks"))]
    let _ = row;
}

/// Storage §10 order recorder. Rows describe successful calls, not durability.
pub(crate) fn fsync_trace(operation: &str, path: &std::path::Path) {
    #[cfg(feature = "storage-test-hooks")]
    {
        use std::io::Write;
        if let Some(recorder) = std::env::var_os("CPF_STORAGE_FSYNC_TRACE") {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(recorder)
                .expect("fsync trace");
            writeln!(file, "{operation}\t{}", path.display()).expect("fsync trace row");
        }
    }
    #[cfg(not(feature = "storage-test-hooks"))]
    let _ = (operation, path);
}

/// Per-invocation creation count, including helpers, read by subprocess fixtures.
pub(crate) fn spawn_counter(increment: bool) {
    #[cfg(feature = "storage-test-hooks")]
    {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = if increment {
            COUNT.fetch_add(1, Ordering::Relaxed) + 1
        } else {
            COUNT.load(Ordering::Relaxed)
        };
        if let Some(path) = std::env::var_os("CPF_STORAGE_SPAWN_COUNTER") {
            std::fs::write(path, count.to_string()).expect("spawn counter");
        }
    }
    #[cfg(not(feature = "storage-test-hooks"))]
    let _ = increment;
}
