//! Judge preparation, bounded extraction and frozen capture diagnostics.
//! Evidence leaves cwd before scratch removal and measurement.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use super::ExecutionRecord;
use crate::jobs::roles::StagedFile;
use crate::report::{JudgeText, RunNote};
use crate::storage::budget::{JobBudget, Reservation};
use crate::storage::job::JobOwner;
use crate::supervisor::CancelToken;

#[derive(Debug)]
struct StagedCopy {
    path: std::path::PathBuf,
    // Judge scratch lives in cwd; a pass-2 stdin copy lives beside cwd.
    in_cwd: bool,
    // Keep the original containing directory even if the judge renames cwd.
    #[cfg(unix)]
    parent: File,
    reservation: Reservation,
    bytes: u64,
    removed: bool,
}
impl StagedCopy {
    fn remove(&self) -> io::Result<()> {
        #[cfg(feature = "storage-test-hooks")]
        crate::storage::crash::judge_fault("scratch_remove")?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            use std::os::unix::ffi::OsStrExt;
            let name =
                std::ffi::CString::new(self.path.file_name().expect("staged name").as_bytes())?;
            // SAFETY: the directory descriptor and NUL-terminated basename are
            // live. unlinkat never follows the final entry, including a link.
            if unsafe { libc::unlinkat(self.parent.as_raw_fd(), name.as_ptr(), 0) } == 0 {
                return Ok(());
            }
            Err(io::Error::last_os_error())
        }
        #[cfg(not(unix))]
        fs::remove_file(&self.path)
    }
}
impl Drop for StagedCopy {
    fn drop(&mut self) {
        // A refused/stalled cleanup still retains its tool-created bytes.
        let _ = self.reservation.commit(self.bytes);
    }
}

#[derive(Debug)]
pub(super) struct Scratch {
    copies: Vec<StagedCopy>,
    _owner: JobOwner,
    release: super::stress::RunRelease,
    extracted: Arc<std::sync::atomic::AtomicU64>,
    #[cfg(test)]
    pub(super) staging_cancel: Option<Arc<std::sync::Barrier>>,
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let bytes = self.bytes() + self.extracted.load(std::sync::atomic::Ordering::Acquire);
        // Commit each surviving copy before publishing its release milestone.
        self.copies.clear();
        self.release.released(bytes);
    }
}
impl Scratch {
    pub(super) fn new(owner: JobOwner) -> Self {
        Self {
            copies: Vec::new(),
            _owner: owner,
            release: super::stress::RunRelease::default(),
            extracted: Arc::default(),
            #[cfg(test)]
            staging_cancel: None,
        }
    }

    pub(super) fn extracted_counter(&self) -> Arc<std::sync::atomic::AtomicU64> {
        self.extracted.clone()
    }

    pub(super) fn release(&self) -> super::stress::RunRelease {
        self.release.clone()
    }

    pub(super) fn stage(
        &mut self,
        files: &[StagedFile],
        budget: &Arc<JobBudget>,
        cancel: Option<&CancelToken>,
    ) -> io::Result<()> {
        for staged in files {
            if cancel.is_some_and(CancelToken::is_cancelled) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "staging cancelled",
                ));
            }
            #[cfg(feature = "storage-test-hooks")]
            if staged.bytes.is_some() {
                crate::storage::crash::barrier("judge.before_output_copy");
                if let (Some(source), Ok(suffix)) =
                    (&staged.source, std::env::var("CPF_FILE_IO_GROW_STDOUT"))
                {
                    OpenOptions::new()
                        .append(true)
                        .open(source)?
                        .write_all(suffix.as_bytes())?;
                }
            }
            let mut source = staged.source.as_deref().map(open_regular).transpose()?;
            let bytes = staged.bytes.map(Ok).unwrap_or_else(|| {
                source
                    .as_ref()
                    .map(|f| f.metadata().map(|m| m.len()))
                    .transpose()
                    .map(|n| n.unwrap_or(0))
            })?;
            let reservation = budget.reserve(bytes).map_err(io::Error::other)?;
            let parent = staged.destination.parent().expect("staged parent");
            let in_cwd = staged
                .destination
                .strip_prefix(self._owner.directory())
                .expect("staged copy under job directory")
                .components()
                .any(|part| part.as_os_str() == "cwd");
            fs::create_dir_all(parent)?;
            #[cfg(unix)]
            let parent = {
                use std::os::unix::fs::OpenOptionsExt;
                OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC)
                    .open(parent)?
            };
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staged.destination)?;
            // Register the partial copy before writing; every error keeps exact
            // accounting and allows post-run scratch cleanup.
            self.copies.push(StagedCopy {
                path: staged.destination.clone(),
                in_cwd,
                #[cfg(unix)]
                parent,
                reservation,
                bytes: 0,
                removed: false,
            });
            #[cfg(test)]
            if let Some(gate) = self.staging_cancel.take() {
                cancel.expect("staging cancellation token").cancel();
                gate.wait();
            }
            let copy = self.copies.last_mut().expect("registered copy");
            if let Some(source) = &mut source {
                let mut remaining = bytes;
                let mut buffer = [0; 64 * 1024];
                while remaining != 0 {
                    if cancel.is_some_and(CancelToken::is_cancelled) {
                        return Err(io::Error::new(
                            io::ErrorKind::Interrupted,
                            "staging cancelled",
                        ));
                    }
                    let len = remaining.min(buffer.len() as u64) as usize;
                    source.read_exact(&mut buffer[..len])?;
                    let mut pending = &buffer[..len];
                    while !pending.is_empty() {
                        let n = output.write(pending)?;
                        if n == 0 {
                            return Err(io::ErrorKind::WriteZero.into());
                        }
                        copy.bytes += n as u64;
                        #[cfg(feature = "storage-test-hooks")]
                        if staged.bytes.is_some()
                            && staged.destination.file_name().is_some_and(|name| {
                                name == "output" || name == "run1" || (name == "input" && !in_cwd)
                            })
                        {
                            crate::storage::crash::judge_fault("output_write")?;
                        }
                        pending = &pending[n..];
                    }
                    remaining -= len as u64;
                }
            }
        }
        Ok(())
    }

    fn bytes(&self) -> u64 {
        self.copies.iter().map(|c| c.bytes).sum()
    }

    fn cwd_bytes(&self) -> u64 {
        self.copies
            .iter()
            .filter(|c| c.in_cwd)
            .map(|c| c.bytes)
            .sum()
    }

    /// Remove every staged copy still present; returns the bytes kept in cwd. A copy
    /// already gone (removed earlier or by the judge) is released.
    pub(super) fn clear(&mut self) -> u64 {
        let mut kept = 0;
        for copy in self.copies.iter_mut().filter(|c| !c.removed) {
            match copy.remove() {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    if copy.in_cwd {
                        kept += copy.bytes;
                    }
                }
                _ => {
                    copy.bytes = 0;
                    copy.removed = true;
                }
            }
        }
        kept
    }
}

fn open_regular(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "staged file is not regular",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o444 == 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(file)
}

/// The frozen stderr head as `nsum(1024)`: a bounded read of the capture.
pub(super) fn diagnostic(record: Option<&ExecutionRecord>) -> io::Result<Option<JudgeText>> {
    use sha2::{Digest, Sha256};
    let Some(ExecutionRecord::Started(root)) = record else {
        return Ok(None);
    };
    let Some(capture) = root.stderr.as_ref().filter(|c| c.stored != 0) else {
        return Ok(None);
    };
    let Some(path) = &capture.sink else {
        return Ok(Some(JudgeText::new(&capture.retained, 1024)));
    };
    let mut file = open_regular(path)?.take(capture.stored);
    let mut hash = Sha256::new();
    let mut head = Vec::new();
    let mut len = 0;
    let mut utf8 = Vec::new();
    let mut eligible = true;
    let mut buffer = [0; 64 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        if eligible {
            utf8.extend_from_slice(&buffer[..n]);
            let end = match std::str::from_utf8(&utf8) {
                Ok(_) => utf8.len(),
                Err(error) if error.error_len().is_none() => error.valid_up_to(),
                Err(_) => {
                    eligible = false;
                    0
                }
            };
            if eligible {
                eligible = !utf8[..end].iter().any(|b| *b <= 0x1f || *b == 0x7f);
                drop(utf8.drain(..end));
            }
        }
        head.extend_from_slice(&buffer[..n.min(1024 - head.len())]);
        len += n as u64;
    }
    if eligible && utf8.is_empty() {
        while std::str::from_utf8(&head).is_err() {
            let _ = head.pop();
        }
    }
    let mut text = JudgeText::new(&head, 1024);
    text.len = len;
    text.sha256 = hash.finalize().into();
    Ok(Some(text))
}

/// Only testlib checkers request an APPES report. Validators read status only.
#[derive(Debug)]
pub(super) struct ReportRequest {
    pub(super) directory: std::path::PathBuf,
    pub(super) budget: Arc<JobBudget>,
    pub(super) scoring: crate::report::Scoring,
    pub(super) policies: [crate::supervisor::Exceed; 2],
    pub(super) retained: Option<Arc<std::sync::atomic::AtomicU64>>,
}
impl ReportRequest {
    fn eligible(&self, record: Option<&ExecutionRecord>) -> bool {
        let Some(record) = record else { return false };
        let input = record.input(false, self.policies);
        matches!(
            crate::report::classify_run(&input),
            crate::report::RunClass::ExitedZero | crate::report::RunClass::NonzeroExit { .. }
        ) && !matches!(input.cleanup, crate::supervisor::Cleanup::Unverified { .. })
    }

    pub(super) fn extract(&self) -> Box<super::JudgeEvidence> {
        use crate::report::{JudgeRead, JudgeReason as R, JudgeReport};
        let mut evidence = Box::new(super::JudgeEvidence {
            read: JudgeRead::Io { os_error: None },
            report: JudgeReport {
                path: None,
                bytes: 0,
                encoding: None,
            },
            message: None,
        });
        let path = self.directory.join("cwd").join("report");
        let mut bytes = Vec::new();
        let read = open_regular(&path).and_then(|file| {
            #[cfg(feature = "storage-test-hooks")]
            crate::storage::crash::judge_fault("report_read")?;
            file.take(65_537).read_to_end(&mut bytes)
        });
        evidence.report.bytes = bytes.len() as u64;
        if let Err(error) = read {
            evidence.read = rejected(&error, false).map_or(
                JudgeRead::Io {
                    os_error: error.raw_os_error(),
                },
                JudgeRead::Invalid,
            );
            return evidence;
        }
        if bytes.len() > 65_536 {
            evidence.read = JudgeRead::Invalid(R::ReportTooLarge);
            return evidence;
        }
        // Reservation survives every partial write, including a failed copy.
        let Ok(reservation) = self.budget.reserve(bytes.len() as u64) else {
            return evidence;
        };
        let mut retained = RetainedReport {
            reservation,
            bytes: 0,
            retained: self.retained.clone(),
        };
        let extracted = retain_file(
            &self.directory.join("judge"),
            "report",
            &bytes,
            &mut retained.bytes,
        );
        match extracted {
            Err(error) => {
                evidence.read = JudgeRead::Io {
                    os_error: error.raw_os_error(),
                }
            }
            Ok(frozen) => {
                let run = self
                    .directory
                    .file_name()
                    .expect("run directory")
                    .to_string_lossy();
                evidence.report.path = Some(format!("{run}/judge/report"));
                let (read, encoding, message) = super::testlib::parse(&frozen, self.scoring);
                evidence.read = read;
                evidence.report.encoding = encoding;
                evidence.message = message;
            }
        }
        evidence
    }
}
/// The same bounded opening rules apply to both judge-owned artefacts.
fn rejected(error: &io::Error, tout: bool) -> Option<crate::report::JudgeReason> {
    use crate::report::JudgeReason as R;
    let reason = match error.kind() {
        io::ErrorKind::NotFound => R::ReportMissing,
        io::ErrorKind::PermissionDenied => R::ReportUnreadable,
        io::ErrorKind::InvalidInput if error.raw_os_error().is_none() => R::ReportNotRegular,
        #[cfg(unix)]
        _ if matches!(error.raw_os_error(), Some(libc::ELOOP | libc::ENXIO)) => R::ReportNotRegular,
        #[cfg(target_os = "macos")]
        _ if error.raw_os_error() == Some(libc::EOPNOTSUPP) => R::ReportNotRegular,
        _ => return None,
    };
    Some(if tout {
        match reason {
            R::ReportMissing => R::ToutMissing,
            R::ReportUnreadable => R::ToutUnreadable,
            _ => R::ToutNotRegular,
        }
    } else {
        reason
    })
}

/// A rejection belongs to I; an extraction error belongs to cpf.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(Debug)]
pub(super) enum ToutError {
    Invalid(crate::report::JudgeReason),
    Extraction,
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
impl ReportRequest {
    pub(super) fn extract_tout(&self) -> Result<std::path::PathBuf, ToutError> {
        const CAP: u64 = 64 * 1024 * 1024;
        let mut bytes = Vec::new();
        open_regular(&self.directory.join("cwd").join("tout"))
            .and_then(|file| file.take(CAP + 1).read_to_end(&mut bytes))
            .map_err(|error| {
                rejected(&error, true).map_or(ToutError::Extraction, ToutError::Invalid)
            })?;
        if bytes.len() as u64 > CAP {
            return Err(ToutError::Invalid(crate::report::JudgeReason::ToutTooLarge));
        }
        #[cfg(feature = "storage-test-hooks")]
        crate::storage::crash::judge_fault("tout_reserve").map_err(|_| ToutError::Extraction)?;
        let reservation = self
            .budget
            .reserve(bytes.len() as u64)
            .map_err(|_| ToutError::Extraction)?;
        let mut retained = RetainedReport {
            reservation,
            bytes: 0,
            retained: self.retained.clone(),
        };
        retain_file(
            &self.directory.join("judge"),
            "tout",
            &bytes,
            &mut retained.bytes,
        )
        .map_err(|_| ToutError::Extraction)?;
        Ok(self.directory.join("judge").join("tout"))
    }
}

/// Publish the extracted copy by exclusive creation, counting every byte
/// written, and return the bytes read back from it.
fn retain_file(judge: &Path, name: &str, bytes: &[u8], written: &mut u64) -> io::Result<Vec<u8>> {
    fs::create_dir_all(judge)?;
    let mut output = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(judge.join(name))?;
    #[cfg(feature = "storage-test-hooks")]
    crate::storage::crash::judge_fault(if name == "tout" {
        "tout_write"
    } else {
        "report_write"
    })?;
    let mut pending = bytes;
    while !pending.is_empty() {
        let n = output.write(pending)?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        *written += n as u64;
        pending = &pending[n..];
    }
    // All interpretation uses the retained copy, never cwd again.
    output.rewind()?;
    let mut frozen = Vec::new();
    output
        .take(bytes.len() as u64 + 1)
        .read_to_end(&mut frozen)?;
    Ok(frozen)
}
struct RetainedReport {
    reservation: Reservation,
    bytes: u64,
    retained: Option<Arc<std::sync::atomic::AtomicU64>>,
}
impl Drop for RetainedReport {
    fn drop(&mut self) {
        if self.reservation.commit(self.bytes).is_ok() {
            if let Some(retained) = &self.retained {
                retained.fetch_add(self.bytes, std::sync::atomic::Ordering::Release);
            }
        }
    }
}

/// Judge evidence and scratch outcome of one finished run.
#[derive(Debug)]
pub(super) struct Finished {
    pub(super) evidence: Option<Box<super::JudgeEvidence>>,
    pub(super) stderr: Option<JudgeText>,
    /// Staged bytes still in `cwd/`, excluded from its measurement.
    pub(super) kept_bytes: u64,
    /// Some staged copy could not be confirmed removed (`judge_scratch`).
    pub(super) kept: bool,
    /// `Err` while a scratch worker may still own `cwd/` paths: the cwd step
    /// must not start a competing measurement or removal.
    pub(super) cwd: Result<(), RunNote>,
}

/// Work for steps (1)-(2); whoever takes it from the shared slot runs it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
type Work = Box<dyn FnOnce() + Send>;

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn take(slot: &std::sync::Mutex<Option<Work>>) -> Option<Work> {
    slot.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

/// Execution §2.1 steps (1)–(2), after cleanup: extract eligible APPES
/// reports, read frozen diagnostics and remove staged copies on a credited
/// worker within the post-run step's 5 s deadline. The caller then measures
/// `cwd/` (step 3).
pub(super) async fn finish(
    owner: JobOwner,
    record: Option<Arc<ExecutionRecord>>,
    scratch: Option<Scratch>,
    walking: &Arc<AtomicBool>,
    executor: &mut dyn super::Executor,
    request: Option<Box<ReportRequest>>,
    release: Option<super::stress::RunRelease>,
) -> Finished {
    let release = release.map(super::executor::PreparationRelease);
    let eligible = request
        .as_ref()
        .is_some_and(|r| r.eligible(record.as_deref()));
    let bytes = scratch.as_ref().map_or(0, Scratch::cwd_bytes);
    let staged = scratch.as_ref().is_some_and(|s| !s.copies.is_empty());
    #[cfg(test)]
    if executor.inline_judge() {
        let evidence = request.filter(|_| eligible).map(|r| r.extract());
        let stderr = diagnostic(record.as_deref()).ok().flatten();
        let mut scratch = scratch;
        let kept_bytes = scratch.as_mut().map_or(0, Scratch::clear);
        let kept = scratch.is_some_and(|s| s.copies.iter().any(|c| !c.removed));
        return Finished {
            evidence,
            stderr,
            kept_bytes,
            kept,
            cwd: Ok(()),
        };
    }
    let unfinished = |note| Finished {
        evidence: eligible.then(|| {
            Box::new(super::JudgeEvidence {
                read: crate::report::JudgeRead::Io { os_error: None },
                report: crate::report::JudgeReport {
                    path: None,
                    bytes: 0,
                    encoding: None,
                },
                message: None,
            })
        }),
        stderr: None,
        kept_bytes: bytes,
        kept: staged,
        cwd: Err(note),
    };
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::sync::atomic::Ordering;
        // An earlier post-run worker of this job is blocked past its deadline:
        // never stack another thread on the same stalled filesystem. The
        // scratch is then dropped here without I/O and stays accounted.
        if walking
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return unfinished(RunNote::CwdUnmeasuredTimeout);
        }
        let walking = super::cwd::Walking(walking.clone());
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        let (send, receive) = std::sync::mpsc::channel();
        // The work owns the walker mark, the lease and the reservations, so a
        // thread that outlives the deadline keeps them until it returns.
        let slot = Arc::new(std::sync::Mutex::new(Some(Box::new(move || {
            #[cfg(feature = "storage-test-hooks")]
            crate::storage::crash::barrier("judge.finish");
            let _owner = owner;
            let evidence = request.filter(|_| eligible).map(|r| r.extract());
            let stderr = diagnostic(record.as_deref()).ok().flatten();
            let mut scratch = scratch;
            let kept_bytes = scratch.as_mut().map_or(0, Scratch::clear);
            let kept = scratch.is_some_and(|s| s.copies.iter().any(|c| !c.removed));
            // Clear the walker mark before publishing, so the caller's cwd step
            // never sees this finished work as a still running walker.
            drop(walking);
            let _ = send.send(Finished {
                evidence,
                stderr,
                kept_bytes,
                kept,
                cwd: Ok(()),
            });
        }) as Work)));
        let worker = slot.clone();
        // Removal is attempted even after cancellation: the wait uses its own
        // token, bounded by the deadline.
        let work = move || {
            if let Some(work) = take(&worker) {
                work();
            }
        };
        let cancel = CancelToken::new();
        let result = match release {
            Some(release) => {
                crate::supervisor::post_run_observed(&cancel, deadline, work, move || drop(release))
                    .await
            }
            None => crate::supervisor::post_run(&cancel, deadline, work).await,
        };
        let note = match result {
            Ok(()) => RunNote::CwdUnmeasuredIo,
            Err(note) => note,
        };
        if let Ok(finished) = receive.try_recv() {
            return finished;
        }
        match take(&slot) {
            // No worker took the work: its credit or thread was refused (a
            // panic takes it first). Evidence and removal are required (E
            // §2.1) and must not turn into a removal failure or a lost
            // diagnostic, so the job's creation thread does them, under the
            // same deadline and with the same timeout outcome.
            Some(work) if note == RunNote::CwdUnmeasuredIo => {
                match executor.finish_judge(work, deadline).await {
                    Ok(()) => receive
                        .try_recv()
                        .unwrap_or_else(|_| unfinished(RunNote::CwdUnmeasuredIo)),
                    Err(note) => unfinished(note),
                }
            }
            // Never started by the deadline: drop it here without I/O.
            Some(work) => {
                drop(work);
                unfinished(note)
            }
            None => unfinished(note),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        // Production refuses judged execution on these platforms; inline
        // executors can still exercise the evidence adapters.
        let _ = (owner, walking, executor, unfinished, release);
        let evidence = request.filter(|_| eligible).map(|r| r.extract());
        let stderr = diagnostic(record.as_deref()).ok().flatten();
        let mut scratch = scratch;
        let kept_bytes = scratch.as_mut().map_or(0, Scratch::clear);
        let kept = scratch.is_some_and(|s| s.copies.iter().any(|c| !c.removed));
        Finished {
            evidence,
            stderr,
            kept_bytes,
            kept,
            cwd: Ok(()),
        }
    }
}
